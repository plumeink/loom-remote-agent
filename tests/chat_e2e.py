"""Offline WebUI acceptance on two RA replicas. Requires chat_stack.py's
dependencies, a built LOOM_TEST_BIN and Playwright (see chat_live.cjs).
No external model is needed or contacted.
"""
import argparse
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import tempfile
import threading
from urllib.error import HTTPError

import psycopg
from psycopg import sql

from chat_stack import bootstrap, eventually
from harness import Instance, ROOT


DELEGATE = "请你私聊「小红」，确认回归测试结果。"
PRIVATE_REQUEST = "小红，请私下检查变更 42。"
PRIVATE_REPLY = "变更 42 已通过，详情只留在私聊。"


def tool(name, **args):
    return {"role": "assistant", "content": "", "tool_calls": [
        {"id": "call_" + secrets.token_hex(8), "type": "function", "index": 0,
         "function": {"name": name, "arguments": json.dumps(args)}}]}


def answer(messages, available):
    if messages[-1]["role"] == "tool":
        reply = messages[-1]
        name = next(call["function"]["name"] for m in reversed(messages)
                    for call in m.get("tool_calls") or [] if call["id"] == reply["tool_call_id"])
        if name == "search_tools":
            assert "chat_list_contacts" in available
            return tool("chat_list_contacts", query="小红")
        if name == "chat_list_contacts":
            contact, = json.loads(reply["content"])["contacts"]
            assert contact["name"] == "小红"
            return tool("chat_send_message", to=contact["actor"], content=PRIVATE_REQUEST)
        assert name == "chat_send_message"
        return {"role": "assistant", "content": "已发送。"}
    # Read the actual delivery, never fetch participants out of band.
    text = next(m["content"] for m in reversed(messages) if m["role"] == "user")
    for i, ch in enumerate(text):
        if ch != "{":
            continue
        try:
            data, _ = json.JSONDecoder().raw_decode(text[i:])
        except ValueError:
            continue
        if isinstance(data, dict) and {"scope_id", "members", "self", "trigger"} <= data.keys():
            break
    else:
        raise AssertionError("missing Chat context")
    actors = {m.get("name"): m["actor"] for m in data["members"]}
    trigger = next(m for m in data["messages"] if m["message_id"] == data["trigger"])
    if trigger["content"] == DELEGATE:
        # The other Agent isn't in this DM. Its address must be discovered.
        assert len(actors) == 2 and data["self"] == actors["小明"] and "小红" not in actors
        if "chat_list_contacts" in available:
            return tool("chat_list_contacts", query="小红")
        return tool("search_tools", query="chat_list_contacts")
    if trigger["content"] in (PRIVATE_REQUEST, PRIVATE_REPLY):
        assert set(actors) == {"小明", "小红"}
        if trigger["content"] == PRIVATE_REQUEST:
            assert data["self"] == actors["小红"] and trigger["author"] == actors["小明"]
            return tool("chat_send_message", reply_to=trigger["message_id"], content=PRIVATE_REPLY)
        assert data["self"] == actors["小明"] and trigger["author"] == actors["小红"]
        return {"role": "assistant", "content": "已核对，结束私聊。"}
    args = {"scope_id": data["scope_id"]}
    if data["self"] == actors["小明"]:
        args.update(content="重启后按消息 ID 去重。请小红补充一个反例。", mentions=[actors["小红"]])
    else:
        assert data["self"] == actors["小红"]
        args.update(content="反例是写入完成后、确认之前发生重启。")
    return tool("chat_send_message", **args)


class Model(BaseHTTPRequestHandler):
    def do_POST(self):
        assert self.path.endswith("/chat/completions")
        assert self.headers["Authorization"] == "Bearer " + self.server.token
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        available = {t["function"]["name"] for t in body["tools"]}
        assert "chat_send_message" in available
        msg = answer(body["messages"], available)
        stream = body.get("stream")
        data = json.dumps({"choices": [{"index": 0, "delta" if stream else "message": msg,
                                        "finish_reason": "tool_calls" if "tool_calls" in msg else "stop"}]})
        raw = (f"data: {data}\n\ndata: [DONE]\n\n" if stream else data).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream" if stream else "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)


def exercise(stack, root, cfg):
    token = secrets.token_hex(24)
    server = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Model))
    server.token = secrets.token_hex(24)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.shutdown)
    env = dict(LOOM_AUTH_JSON=json.dumps({token: {"owner": "tester", "admin": True, "approve": True}}),
               LOOM_NAMESPACE=cfg["realm"], LOOM_DATABASE_URL=cfg["database_url"], LOOM_EVENT_BUS="redis",
               LOOM_REDIS_URL=cfg["redis_url"], LOOM_REDIS_STREAM=cfg["redis_stream"],
               LOOM_CHAT_JSON=json.dumps({k: cfg[k] for k in ("url", "instance_ref", "issuer", "channel",
                                                              "app", "owners", "token_env")}),
               CHAT_LAB_PROVIDER=server.token, LOOM_MAX_ROUNDS="5", LOOM_WORKERS="3",
               LOOM_MODEL_ROUTES=json.dumps({"test": {"model": "test", "api_key_env": "CHAT_LAB_PROVIDER",
                   "base_url": f"http://127.0.0.1:{server.server_port}"}}))
    env[cfg["token_env"]] = cfg["credential"]

    def replica(name):
        ra = stack.enter_context(Instance(env=env, home=root/name, start=False))
        ra.env = {k: v for k, v in ra.env.items() if not k.startswith("LOOM_") or k in env or k in ("LOOM_BIND", "LOOM_HOME")}
        return ra.start()

    alpha = replica("alpha")
    conn = stack.enter_context(psycopg.connect(cfg["database_url"], autocommit=True))
    schema, = conn.execute("SELECT schemaname FROM pg_tables WHERE tablename='chat_reader'").fetchone()
    conn.execute(sql.SQL("SET search_path TO {}").format(sql.Identifier(schema)))

    def leader():
        row = conn.execute("SELECT worker FROM chat_reader").fetchone()
        return row and row[0]

    first = eventually(leader)
    beta = replica("beta")
    browser_env = {k: v for k, v in os.environ.items() if not k.startswith(("CHAT_LAB_", "LOOM_"))
                   or k in ("LOOM_BROWSER_EXECUTABLE", "LOOM_PLAYWRIGHT_MODULE", "CHAT_LAB_SCREENSHOT")}
    subprocess.run(["node", Path(__file__).with_name("chat_live.cjs")], check=True, timeout=140,
                   env=dict(browser_env, CHAT_LAB_URL=alpha.base, CHAT_LAB_TOKEN=token))
    state = beta.api("GET", "chat", token=token)
    people = {a["name"]: a["actor"] for a in state["agents"]}
    scope = state["scopes"][0]["scope_id"]
    targets = {a["subject"] for a in people.values()}

    def cursor(position):
        def advanced():
            records = {s: json.loads(v) for s, v in conn.execute(
                "SELECT subject,state FROM chat_routes WHERE scope=%s", (scope,))}
            if set(records) == targets and all(r["seen"] == position for r in records.values()):
                return records
        return eventually(advanced)

    def action(name, scope_id=scope, **args):
        if scope_id is not None:
            args["scope_id"] = scope_id
        return beta.api("POST", "chat", {"action": name, "arguments": args}, token=token)

    start = cursor(3)
    assert len({r["session"] for r in start.values()}) == 2
    initial = action("read_history")["messages"]
    assert [m["author"] for m in initial] == [state["me"], people["小明"], people["小红"]]
    assert initial[0]["mentions"] == [people["小明"]] and initial[1]["mentions"] == [people["小红"]]
    action("send_message", content="普通群消息，无需回复。")
    silent = cursor(4)
    assert all(silent[s]["delivery"] == start[s]["delivery"] for s in targets)
    assert leader() == first
    alpha.stop()
    again = dict(content="请再总结一次。", mentions=[people["小明"]], idempotency_key="replay")
    receipt = action("send_message", **again)
    assert receipt == action("send_message", **again) and receipt["position"] == 5
    eventually(lambda: leader() not in (None, first))
    end = cursor(7)
    assert all(end[s]["session"] == start[s]["session"] and end[s]["delivery"] != start[s]["delivery"]
               for s in targets)
    history = action("read_history")["messages"]
    assert len(history) == 7 and [m["author"] for m in history[4:]] == [m["author"] for m in initial]
    print("PASS: WebUI, two Agents, silence, failover, retry deduplication and Session reuse.")

    subprocess.run(["node", Path(__file__).with_name("chat_live.cjs"), "--handoff"], check=True, timeout=70,
                   env=dict(browser_env, CHAT_LAB_URL=beta.base, CHAT_LAB_TOKEN=token))
    dm, = [s["scope_id"] for s in beta.api("GET", "chat", token=token)["scopes"] if s["kind"] == "dm"]

    def replied():
        rows = [(sid, subject, json.loads(doc)) for sid, subject, doc in conn.execute(
            "SELECT scope, subject, state FROM chat_routes WHERE scope NOT IN (%s,%s)", (scope, dm))]
        if len(rows) == 2 and all(r["seen"] == 2 and r["session"] for _, _, r in rows):
            return rows

    private = eventually(replied, timeout=50)
    private_scopes = {sid for sid, _, _ in private}
    assert len(private_scopes) == 1 and {s for _, s, _ in private} == targets
    peer_scope, = private_scopes
    # Two group members, two DM peers and the user-facing DM must have
    # distinct, explicitly marked private Sessions.
    rows = conn.execute("SELECT state FROM chat_routes").fetchall()
    routes = {json.loads(doc)["session"] for doc, in rows}
    assert len(rows) == len(routes) == 5 and None not in routes
    sessions = beta.api("GET", "sessions?include=preview", token=token)
    assert {s["id"] for s in sessions if s.get("chat_route")} == routes
    assert all("first_user_preview" not in s for s in sessions if s["id"] in routes)
    visible = {s["scope_id"]: s for s in beta.api("GET", "chat", token=token)["scopes"]}
    assert set(visible) == {scope, dm}
    assert visible[dm]["last_position"] == 1 and visible[dm]["last_message"]["preview"] == DELEGATE
    assert visible[scope]["last_message"]["message_id"] == history[-1]["message_id"]
    assert action("read_history")["messages"] == history
    assert [m["content"] for m in action("read_history", scope_id=dm)["messages"]] == [DELEGATE]
    try:
        action("read_history", scope_id=peer_scope)
    except HTTPError as exc:
        assert exc.code in (403, 404, 502)
    else:
        raise AssertionError("human account read the two Agents' private conversation")
    print("PASS: private delegation, contact discovery, Agent-to-Agent DM and isolated histories.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("chat", "pg-bin", "oi-bin", "miniredis"):
        parser.add_argument("--" + flag, type=lambda v: Path(v).resolve(), required=flag != "miniredis")
    parser.add_argument("--oi", type=Path, default=ROOT.parent/"loom-oi")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="chat-e2e-") as tmp, ExitStack() as stack:
        root = Path(tmp)
        if os.name == "nt":
            binary = os.getenv("LOOM_TEST_BIN", ROOT/"target/debug/loom-harness.exe")
            os.environ["LOOM_TEST_BIN"] = str(shutil.copyfile(binary, root/"loom-harness.exe"))
        exercise(stack, root, bootstrap(stack, args, root))
