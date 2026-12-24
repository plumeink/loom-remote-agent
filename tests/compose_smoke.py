"""Exercise a scratch RA + OI Compose project with the local fixture model.

Inside the ra container, set LOOM_DEFAULT_MODEL=fixture and LOOM_MODEL_ROUTES
to {"fixture":{"model":"test","base_url":"http://127.0.0.1:17777"}} before startup.
"""

import argparse
import json
import threading
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from time import monotonic, sleep
from urllib.request import Request, urlopen


# The default server permits a terminal. Its filesystem instance is explicitly
# read-only, and directory_info belongs to the workspace manager.
SERVER_ACTIONS = {
    "list_directory", "find_files", "search_content", "read_file", "view_image",
    "exec_command", "write_stdin", "list_skills", "read_skill", "directory_info",
}


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        msg = {"role": "assistant"}
        messages = payload["messages"]
        idx = max(i for i, m in enumerate(messages) if m["role"] == "user")
        name, args = json.loads(messages[idx]["content"])
        steps = args if name == "steps" else [(name, args)]
        step = sum(m["role"] == "tool" for m in messages[idx + 1 :])
        if step < len(steps):
            name, args = steps[step]
            assert name in {row["function"]["name"] for row in payload["tools"]}
            msg["tool_calls"] = [
                {
                    "id": uuid.uuid4().hex,
                    "type": "function",
                    "function": {"name": name, "arguments": json.dumps(args)},
                }
            ]
            finish = "tool_calls"
        else:
            msg["content"] = "done"
            finish = "stop"
        body = json.dumps(
            {"choices": [{"message": msg, "finish_reason": finish}]}
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def api(path, body=None, method=None):
    token = Path("/var/loom/ra/admin-token").read_text().strip()
    req = Request(
        "http://127.0.0.1:7331/api/" + path,
        method=method,
        data=json.dumps(body).encode() if body is not None else None,
        headers={
            "Content-Type": "application/json",
            "Authorization": "Bearer " + token,
            "Idempotency-Key": uuid.uuid4().hex,
        },
    )
    with urlopen(req, timeout=50) as response:
        return json.load(response)


def invoke(session, name, args):
    event = api("events", {"content": json.dumps([name, args])})
    rid = api(
        "events/" + event["id"] + "/deliveries",
        {"target": {"session_id": session}, "action": "start_run"},
    )["run_id"]
    until = monotonic() + 420
    while monotonic() < until:
        run = api("runs/" + rid)
        if run["status"] in ("failed", "completed", "cancelled"):
            break
        sleep(1)
    calls = api("runs/" + rid + "/tool-calls")
    print(
        name,
        rid,
        run["status"],
        [(c["tool_id"], c["status"], c.get("error")) for c in calls],
    )
    assert run["status"] == "completed", run.get("error")
    assert calls and all(c["status"] == "completed" for c in calls)
    assert any(c.get("external_dispatch", {}).get("transport") == "core" for c in calls)
    return calls


def check_both_hosts():
    managers = {m["host"]: m for m in api("workspace-managers")}
    assert (
        len(
            {
                m.get("instance_ref")
                for m in managers.values()
                if m.get("instance_ref") and m["ready"]
            }
        )
        >= 2
    ), list(managers)
    available = api("agents/assistant/workspaces")
    targets = {p["alias"]: p["target"] for p in available}
    projects = {
        p["alias"]: {"ref": p["ref"]}
        for p in available
    }
    assert {"local", "windows"} <= projects.keys(), list(projects)
    sid = api(
        "sessions",
        {
            "agent_id": "assistant",
            "selection": [projects["local"], projects["windows"]],
        },
    )["id"]
    proof = uuid.uuid4().hex
    filename = f"mixed-{proof}.txt"
    args = {"path": filename}
    steps = [
        ("exec_command", {"target": targets["local"], "cmd": f"printf linux-{proof} > {filename}"}),
        (
            "exec_command",
            {
                "target": targets["windows"],
                "cmd": f"[IO.File]::WriteAllText((Join-Path $PWD '{filename}'), 'win-{proof}')"
            },
        ),
        ("read_file", {**args, "target": targets["windows"]}),
        ("read_file", {**args, "target": targets["local"]}),
        ("search_tools", {"query": "read_file"}),
        (
            "code_exec",
            {
                "code": "return tools.call('read_file',{target=" + json.dumps(targets["windows"]) + ",path='"
                + filename
                + "'}).structuredContent.text"
            },
        ),
    ]
    calls = invoke(sid, "steps", steps)
    reads = [x for x in calls if x["tool_id"].endswith(".read_file")]
    expected = {"win-" + proof, "linux-" + proof}
    assert (
        len(reads) == 3
        and {x["result"]["structuredContent"]["text"] for x in reads} == expected
    )
    assert len({x["tool_id"] for x in reads}) == 2
    search = next(x for x in calls if x["tool_id"] == "search_tools")
    assert targets["windows"] in str(search["result"])
    code = next(x for x in calls if x["tool_id"] == "code_exec")
    assert "win-" + proof in str(code["result"])
    api("sessions/" + sid, {"selection": [projects["local"]],
                            "expected_revision": api("sessions/" + sid)["revision"]}, method="PATCH")
    current = invoke(
        sid,
        "steps",
        [("search_tools", {"query": "read_file"}), ("read_file", {**args, "target": targets["local"]})],
    )
    assert targets["windows"] not in str(
        next(x for x in current if x["tool_id"] == "search_tools")["result"]
    )
    assert "linux-" + proof in str(current)
    assert "win-" + proof in str(api("runs/" + code["run_id"] + "/tool-calls"))
    print("Original Run kept both bindings, next Run narrowed to Linux", sid, filename)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--mixed",
        action="store_true",
        help="Also requires a second, Windows OIC publishing the windows workspace on the same OIS",
    )
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 17777), Model) as model:
        threading.Thread(target=model.serve_forever, daemon=True).start()
        if args.mixed:
            check_both_hosts()
            raise SystemExit(0)
        local = next(
            p for p in api("agents/assistant/workspaces") if p["alias"] == "local"
        )
        assert set(local["actions"]) == SERVER_ACTIONS, local["actions"]
        sid = api(
            "sessions",
            {
                "agent_id": "assistant",
                "selection": [{"ref": local["ref"]}],
            },
        )["id"]
        proof = uuid.uuid4().hex
        filename = f"compose-{proof}.txt"
        written = invoke(
            sid, "exec_command", {"cmd": f"printf {proof} > {filename}"}
        )
        assert written[-1]["result"]["structuredContent"]["exit_code"] == 0
        direct = invoke(sid, "read_file", {"path": filename})
        assert direct[-1]["result"]["structuredContent"]["text"] == proof
        delegated = invoke(
            sid,
            "code_exec",
            {
                "code": "return tools.call('read_file',{path='"
                + filename
                + "'}).structuredContent.text"
            },
        )
        parent = next(x for x in delegated if x["tool_id"] == "code_exec")
        assert proof in str(parent["result"]), str(parent["result"])[:100]
        print("Workspace direct shell, read and Code Mode verified", sid)
