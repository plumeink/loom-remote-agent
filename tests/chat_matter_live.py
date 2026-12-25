"""Three Agents, two groups, all three private pairs, no UI quotes.

Use chat_stack.py's --pg-bin, --oi-bin, --chat and optional --miniredis.
Set LOOM_TEST_BIN to a local RA build. Offline by default. Pass --live to
use DeepSeek (DEEPSEEK_API_KEY). With --unaddressed, the human's short answers
also omit mentions, after opting in to expected replies. Add --free-text to
ask an open-ended follow-up after the original schedule is settled. All
conversations are synthetic. We only observe the two fresh databases.
All messages go through real RA and OI.
"""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import tempfile
from urllib.parse import urlsplit

import psycopg
from psycopg import sql

from acceptance_context import Provider, answer, tool
from chat_stack import bootstrap, eventually
from harness import Instance, ROOT

NAMES = ("产品", "开发", "测试")
MIDS = ("start_matter", "forward_to_matter")
SYSTEM = """用简体中文参与团队讨论。只处理当前触发的消息。每个明确要独立跟进的新排期，
先用 start_matter 在当前接待中认领，标题要有事项名，placement=current，evidence_refs=[]。
排期提问用 chat_send_message 发到当前群，mentions 提及提问者，expected_answers 登记精确选项。
收到选项时，若有两件事都能对上，先询问对方指哪一件。否则说明自己确认的是哪件事和什么时间。
私聊任务优先用 to_name 指定群成员名，或使用成员 actor 作为 to，本轮模拟中各项复核均已完成且通过。每一项独立的复核询问都在原私聊答一次，严格只发三个字「已通过」，不加事项名。收到结果就停止该项交流。
一律普通发言，不引用气泡，不传 reply_to，不在其它聊天里透露私聊。每个要求只执行一次。"""
CHOICES = {"登录": ["今晚", "明早"], "支付": ["今晚", "周五"]}
FOLLOWUP = "登录验收再往后顺延一天，之前我们定的是什么时候？"
# Distinguish two identical answers to independent requests in the same DM.
PAIRS = [
    ("产品", "开发", "文案"), ("开发", "测试", "权限"),
    ("测试", "产品", "图标"), ("开发", "测试", "账单"),
]


def objects(text):
    for i, char in enumerate(text):
        if char != "{":
            continue
        try:
            ctx, _ = json.JSONDecoder().raw_decode(text[i:])
        except ValueError:
            continue
        if isinstance(ctx, dict):
            yield ctx


def fake(payload):
    """Offline deterministic model. Only the actual prompt supplies IDs and context."""
    messages = payload["messages"]
    user = next(m for m in reversed(messages) if m["role"] == "user")
    text = user["content"]
    if messages[-1]["role"] == "tool":
        previous = next(call for m in reversed(messages) for call in m.get("tool_calls") or []
                        if call["id"] == messages[-1]["tool_call_id"])
        if previous["function"]["name"] in ("chat_send_message", "forward_to_matter"):
            return answer("已处理。")
        assert previous["function"]["name"] == "start_matter"
    if "[Internal transfer]" in text:
        address = next(row for row in objects(text) if {"author","scope_id","message_id"} <= row.keys())
        # Read the original human's choice from the receiving Matter's context.
        prior = [row["content"] for m in messages[:-1] if m["role"] == "user"
                 for row in objects(m["content"]) if row.get("author") == address["author"]
                 and row.get("content") in CHOICES["登录"]]
        assert prior
        return tool("chat_send_message", dict(scope_id=address["scope_id"],
                                                content=f"登录验收原定{prior[-1]}，现往后顺延一天。"))
    ctx = next(row for row in objects(text) if {"scope_id","messages","members","trigger"} <= row.keys())
    msg = next(m for m in ctx["messages"] if m["message_id"] == ctx["trigger"])
    raw = msg["content"]
    members = {m.get("name"): m["actor"] for m in ctx["members"]}
    if raw == FOLLOWUP:
        target = next(o["matter_id"] for o in objects(text)
                      if "matter_id" in o and "登录" in o.get("title",""))
        eid = re.search(r"evt_[0-9a-f]+", text).group()
        return tool("forward_to_matter", dict(matter_id=target, event_id=eid,
                    instruction=raw + " 请你直接回到原群确认旧安排和新安排。"))
    send = {"scope_id": ctx["scope_id"]}
    if raw == "已通过":
        return answer("已收到。")
    if raw.startswith("请私聊"):
        _, peer, item = next(row for row in PAIRS if row[2] in raw)
        send = dict(to=members[peer], content=f"{item}复核好了吗？")
    elif len(ctx["members"]) == 2:
        send["content"] = "已通过"
    elif raw.startswith("请独立跟进"):
        topic = next(t for t in CHOICES if t in raw)
        if messages[-1]["role"] != "tool":
            return tool("start_matter", dict(placement="current", title=topic, goal=raw, evidence_refs=[]))
        options = CHOICES[topic]
        send.update(mentions=[msg["author"]], content=f"{topic}你选{'还是'.join(options)}？",
                    expected_answers=options)
    elif raw == "今晚":
        send["content"] = "请问你指的是登录还是支付？"
    else:
        # There must be a matching earlier question *in this model context*.
        history = json.dumps(messages[:-1], ensure_ascii=False)
        topic = next(t for t in CHOICES if t in history and raw in CHOICES[t])
        send["content"] = f"{topic}确认{raw}。"
    return tool("chat_send_message", send)


def start(stack, root, cfg, live):
    token = secrets.token_hex(24)
    if live:
        route = dict(base_url="https://api.deepseek.com", model="deepseek-flash",
                     api_key_env="DEEPSEEK_API_KEY", replay_reasoning=True)
    else:
        provider = Provider()
        stack.callback(provider.stop)
        provider.respond = fake
        route = dict(base_url=f"http://127.0.0.1:{provider.http.server_port}/v1", model="fixture")
    env = dict(LOOM_AUTH_JSON=json.dumps({token: {"owner": "tester", "admin": True}}),
               LOOM_NAMESPACE=cfg["realm"], LOOM_DATABASE_URL=cfg["database_url"], LOOM_EVENT_BUS="redis",
               LOOM_REDIS_URL=cfg["redis_url"], LOOM_REDIS_STREAM=cfg["redis_stream"],
               LOOM_CHAT_JSON=json.dumps({k: cfg[k] for k in ("url", "instance_ref", "issuer", "channel",
                                                              "app", "owners", "token_env")}),
               LOOM_ALLOWED_BUILTINS_JSON=json.dumps({"tester": MIDS}),
               LOOM_MAX_ROUNDS="5", LOOM_WORKERS="4", LOOM_MODEL_ROUTES=json.dumps({"eval": route}))
    env[cfg["token_env"]] = cfg["credential"]
    ra = Instance(env=env, home=root/"ra", start=False)
    ra.env = {k: v for k,v in ra.env.items() if k in env or k in ("LOOM_BIND", "LOOM_HOME")
              or (live and k == "DEEPSEEK_API_KEY") or not k.startswith(("LOOM_", "OI_", "DEEPSEEK_"))}
    stack.enter_context(ra.start())

    def api(method, path, data=None):
        return ra.api(method, path, data, token=token)

    for key, name in zip(("pm", "dev", "qa"), NAMES):
        api("POST", "agents", dict(id=key, name=name, model="eval", system_prompt=SYSTEM))
    return api


def isolated_db(stack, url):
    assert urlsplit(url).hostname == "127.0.0.1"
    db = stack.enter_context(psycopg.connect(url, autocommit=True))
    db.read_only = True
    return db


def exercise(api, db, chat, live, unaddressed=False, free_text=False):
    timeout = 95 if live else 24
    state = api("GET", "chat")
    assert state["enabled"] and not state["scopes"]
    agents = {a["name"]: a["actor"] for a in state["agents"]}
    assert set(agents) == set(NAMES)

    def action(name, **params):
        return api("POST", "chat", {"action": name, "arguments": params})

    def group(title):
        return action("create_group", title=title, members=list(agents.values()))["scope_id"]

    product, tech = group("产品排期"), group("技术讨论")
    if unaddressed:
        action("set_policy", agent_id="pm", policy="default", expected_replies=True)

    def ask(scope, who, text):
        # No reply_to or continuation_of from the human, not even for a short answer.
        if unaddressed and text in ("今晚", "明早", "周五"):
            return action("send_message", content=text, scope_id=scope)["message_id"]
        return action("send_message", content=text, scope_id=scope,
                      mentions=[agents[who]])["message_id"]

    def product_request(topic):
        return ask(product, "产品", f"请独立跟进{topic}验收排期，问我选{'还是'.join(CHOICES[topic])}。")

    def delegate(pair):
        who, peer, topic = pair
        ask(tech, who, f"请私聊{peer}，只问「{topic}复核好了吗？」。对方确认后不用再回复。群里不用答。")

    def history():
        return [json.loads(doc) for doc, in chat.execute("SELECT doc FROM messages ORDER BY scope,position")]

    def group_answer(after):
        def find():
            h = [m for m in history() if m["scope_id"] == product]
            start_pos = next(m["position"] for m in h if m["message_id"] == after)
            return next((m for m in h if m["position"] > start_pos and m["author"] == agents["产品"]), None)
        msg = eventually(find, timeout=timeout)
        print("产品群", msg["content"], flush=True)
        return msg

    def receipt(who, message, expected=None):
        row = eventually(lambda: db.execute(
            "SELECT mid,reason FROM chat_receipts WHERE subject=%s AND message=%s",
            (agents[who]["subject"], message)).fetchone(), timeout=timeout)
        print("收件", who, message, *row, flush=True)
        if expected:
            assert row[1] == expected, ("unexpected route", row[1], expected)
        return row[0]

    roots = []
    for topic, pair in zip(CHOICES, PAIRS):
        req = product_request(topic)
        delegate(pair)
        sent = group_answer(req)
        assert sent.get("continuation_of") == req, ("group did not continue the input", sent)
        mid = receipt("产品", req)
        assert db.execute("SELECT reception FROM chat_matters WHERE mid=%s", (mid,)).fetchone() == (0,)
        roots.append(mid)
    assert len(set(roots)) == 2, "independent schedules collapsed into one Matter"
    for pair in PAIRS[2:]:
        delegate(pair)

    unclear = ask(product, "产品", "今晚")
    response = group_answer(unclear)["content"]
    assert receipt("产品", unclear) not in roots, "ambiguous answer reached a confirmed Matter"
    assert any(s in response for s in ["哪", "还是", "？", "?"]), response
    for mid, (topic, options) in zip(roots, CHOICES.items()):
        req = ask(product, "产品", options[1])
        assert receipt("产品", req, "matched") == mid, "unquoted selection reached the wrong Matter"
        content = group_answer(req)["content"]
        assert topic in content and options[1] in content, content
        assert not any(other in content for other in CHOICES if other != topic), content
        assert not re.search(r"[？?]|哪一|哪件|哪项", content), ("unresolved unique answer", content)

    def complete():
        messages = history()
        private = [m for m in messages if m["scope_id"] not in (product, tech)]
        assert len(private) <= 2 * len(PAIRS), "extra DM or private echo loop"
        return private if len(private) == 2 * len(PAIRS) else None

    private = eventually(complete, timeout=timeout)
    assert len({m["scope_id"] for m in private}) == 3
    replies = []
    return_routes = set()
    for sender, recipient, topic in PAIRS:
        question, = [m for m in private if m["author"] == agents[sender] and topic in m["content"]]
        assert "continuation_of" not in question, "new private topic inherited another exchange"
        reply, = [m for m in private if m.get("continuation_of") == question["message_id"]]
        assert reply["author"] == agents[recipient] and reply["scope_id"] == question["scope_id"]
        replies.append(reply["content"].strip(" 。！!"))
        receipt(recipient, question["message_id"])
        return_to = receipt(sender, reply["message_id"], "bound")
        sent_to = db.execute("SELECT doc::jsonb->>'mid' FROM chat_outgoing WHERE subject=%s AND "
                             "scope=%s AND doc::jsonb->>'message'=%s",
                             (agents[sender]["subject"], question["scope_id"], question["message_id"])).fetchone()
        assert sent_to == (return_to,) and return_to not in roots
        assert return_to not in return_routes, "independent private assignments collapsed"
        return_routes.add(return_to)
        print("私聊", sender, recipient, topic, "→", reply["content"], flush=True)
    assert {r["scope_id"] for r in api("GET","chat")["scopes"]} == {product, tech}

    def done():
        runs = api("GET", "runs")
        return runs if runs and all(r["status"] in ("completed", "failed", "cancelled") for r in runs) else None

    runs = eventually(done, timeout=timeout)
    if free_text:
        # No hidden address, answer choice, reminder or original time in the prompt.
        follow = ask(product, "产品", FOLLOWUP)
        start = receipt("产品", follow, "unknown")
        assert start not in roots
        result = group_answer(follow)
        runs = eventually(done, timeout=timeout)
        eid, = db.execute("SELECT eid FROM chat_receipts WHERE message=%s", (follow,)).fetchone()
        # The original input goes to reception once, then exactly one real handoff.
        targets = dict(db.execute("SELECT mid,doc::jsonb->>'run_id' FROM matter_inbox WHERE eid=%s",
                                  (eid,)).fetchall())
        assert set(targets) == {start, roots[0]}, ("missing or wrong handoff", targets)
        forwarded, = [t for t in api("GET", f"runs/{targets[start]}/tool-calls")
                      if t["tool_id"] == "forward_to_matter" and t["status"] == "completed"]
        assert forwarded["arguments"]["matter_id"] == roots[0] and forwarded["arguments"]["event_id"] == eid
        sends = api("GET", f"runs/{targets[roots[0]]}/tool-calls")
        assert [t["result"]["message_id"] for t in sends if t["tool_id"] == "chat_send_message"
                and t["status"] == "completed"] == [result["message_id"]]
        assert re.search(r"明早|明[日天](?:的)?(?:一早|早[上晨]?|上午)", result["content"]), result
        assert "登录" in result["content"] and "周五" not in result["content"]
        print("PASS: unquoted free text reached reception, then the original login Matter answered.", flush=True)
    messages = history()
    assert all("reply_to_message_id" not in m for m in messages)
    assert len(messages) == len(PAIRS)*3 + 10 + 2*free_text, ("unexpected number of messages",len(messages))
    assert all("continuation_of" not in m for m in messages if m["author"] == state["me"])
    assert all(r["status"] == "completed" for r in runs)
    models = [m for r in runs for m in api("GET", f"runs/{r['id']}/model-calls")]
    tools = [t for r in runs for t in api("GET", f"runs/{r['id']}/tool-calls")]
    assert models and all(m.get("provider_model") == ("deepseek-flash" if live else "fixture") for m in models)
    failed = [t["tool_id"] for t in tools if t["status"] != "completed"]
    print("Chat routing facts", [(position, reasoning) for position, reasoning in db.execute(
        "SELECT reason,COUNT(*) FROM chat_receipts GROUP BY reason ORDER BY reason")])
    print("Model:", "DeepSeek" if live else "offline fixture", "Messages:",len(messages), "Runs:", len(runs),
          "Model calls:",len(models), "Tool calls:",len(tools), "Failed tools:", failed, flush=True)
    for call in tools:
        if call["status"] != "completed":
            print("Failed",call["tool_id"],call.get("arguments"),str(call.get("error",""))[:240],flush=True)
    assert not failed
    assert replies == ["已通过"] * len(PAIRS), ("non-verbatim private result", replies)
    print("PASS: 3 Agents, 2 groups, 3 DM pairs, 2 parallel Matters, ambiguous and exact unquoted answers.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("chat", "pg-bin", "oi-bin", "miniredis"):
        parser.add_argument("--" + flag, type=lambda v: Path(v).resolve(), required=flag != "miniredis")
    parser.add_argument("--oi", type=Path, default=ROOT.parent/"loom-oi")
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--unaddressed", action="store_true")
    parser.add_argument("--free-text", action="store_true")
    args = parser.parse_args()
    if args.live and not os.getenv("DEEPSEEK_API_KEY"):
        parser.error("--live requires DEEPSEEK_API_KEY")
    with tempfile.TemporaryDirectory(prefix="chat-matter-") as tmp, ExitStack() as stack:
        root = Path(tmp)
        if os.name == "nt":
            binary = os.getenv("LOOM_TEST_BIN", ROOT/"target/debug/loom-harness.exe")
            os.environ["LOOM_TEST_BIN"] = str(shutil.copyfile(binary, root/"loom-harness.exe"))
        cfg = bootstrap(stack, args, root)
        api = start(stack, root, cfg, args.live)
        chat = isolated_db(stack, (root/"chat.pg").read_text(encoding="ascii"))
        db = isolated_db(stack, cfg["database_url"])
        schema, = db.execute("SELECT schemaname FROM pg_tables WHERE tablename='chat_reader'").fetchone()
        db.execute(sql.SQL("SET search_path TO {}").format(sql.Identifier(schema)))
        try:
            exercise(api, db, chat, args.live, args.unaddressed, args.free_text)
        except Exception:
            for scope, pos, body in chat.execute("SELECT scope,position,doc FROM messages ORDER BY scope,position"):
                m = json.loads(body)
                print("Message", scope, pos, m["author"]["subject"], m["content"][:200],
                      "continued", m.get("continuation_of"), flush=True)
            for run in api("GET", "runs"):
                invocations = api("GET", f"runs/{run['id']}/tool-calls")
                for failed in invocations:
                    if failed["status"] != "completed":
                        print("Tool diagnostic",failed["tool_id"],failed.get("arguments"),str(failed.get("error",""))[:240])
                print("Run", run["agent_id"], run["status"],
                      [(t["tool_id"], t["status"]) for t in invocations], flush=True)
            raise


if __name__ == "__main__":
    main()
