"""Deliver replies to ordinary OI App Actions, including a portless worker.

Set LOOM_TEST_OIS_BIN and LOOM_TEST_OIC_BIN to exercise the real OI processes.
Only the model and a small stdio connector are fixtures in that test.
"""

from contextlib import ExitStack
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import threading
import unittest
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from acceptance_context import Provider, answer
from acceptance_oi_connect import Ois
from harness import Instance, free_port
from oi_workspace_e2e import eventually, launch, write


TEXT = "收到，明早再联系。"


def schema(*fields):
    return {"type": "object", "properties": {f: {"type": "string"} for f in fields},
            "required": list(fields), "additionalProperties": False}


SEND = schema("delivery_id", "content")
LOOKUP = schema("delivery_id")


def source(action):
    return {"channel": "host", "app": "connector", "action": action}


class ReplyOis(Ois):
    def do_GET(self):
        if self.path != "/api/v1/consumer/instances":
            return super().do_GET()
        instances = []
        for name, app in (("mail", "connector"), ("other", "aux-connector")):
            actions = [{"name": op, "description": op, "inputSchema": inputs,
                        "source": dict(source(op), app=app)}
                       for op, inputs in [("send", SEND), ("lookup", LOOKUP), ("wrong", schema("x"))]]
            instances.append({"id": name, "host": "host", "channel": "host", "app": app,
                              "ready": True, "actions": actions})
        self.reply(200, {"requires_pairing": False, "instance_id": self.server.identity,
                         "instances": instances})

    def do_POST(self):
        if self.path != "/api/v1/exec":
            return self.reply(404, {})
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append((self.headers.get("Idempotency-Key"), body))
        if self.server.drop_first and len(self.server.calls) == 1:
            # The receiver may already have committed before the ack was lost.
            return self.reply(503, {"error": {"code": "UNAVAILABLE", "message": "no ack"}})
        result = self.server.lookup if body["action"] == "lookup" else {"confirmed": True}
        self.reply(200, {"call_id": "call-" + str(len(self.server.calls)), "result": result})


class OiReply(unittest.TestCase):
    def setUp(self):
        self.stack = ExitStack()
        self.addCleanup(self.stack.close)
        self.model = Provider()
        self.model.respond = lambda _: answer(TEXT)
        self.stack.callback(self.model.stop)

    def fixture(self, lookup=None, drop_first=True, schedule=()):
        peer = ThreadingHTTPServer(("127.0.0.1", 0), ReplyOis)
        peer.identity, peer.product = "reply-oi", "loom-oi"
        peer.calls, peer.requests, peer.lookup = [], [], lookup
        peer.drop_first = drop_first
        t = threading.Thread(target=peer.serve_forever, daemon=True)
        t.start()
        self.stack.callback(t.join)
        self.stack.callback(peer.server_close)
        self.stack.callback(peer.shutdown)
        self.bind(f"http://127.0.0.1:{peer.server_port}", both=True, schedule=schedule)
        return peer.calls

    def bind(self, url, both=False, schedule=(), local=None):
        self.ra = self.stack.enter_context(Instance({
            **(local or {}),
            "LOOM_MODEL_ROUTES": json.dumps({"fixture": {
                "base_url": f"http://127.0.0.1:{self.model.http.server_port}/v1",
                "model": "fixture"}}),
            "LOOM_DEFAULT_MODEL": "fixture",
            "LOOM_NOTIFICATION_TARGETS": "[]",
            "LOOM_NOTIFICATION_RETRY_SECONDS": json.dumps(schedule),
        }))
        self.api = self.ra.api
        if not local:
            self.api("POST", "oi/connect", {"url": url}, token="admin-token")
        self.api("POST", "agents", {"id": "agent"})
        rows = eventually(lambda: self.api("GET", "agents/agent/capabilities?all=true",
                                          token="admin-token"), timeout=10)
        main = next(r for r in rows if r["app"] == "connector")
        self.mail = main["instance"] + "." + main["instance_ref"]
        self.other = main["instance"] + ".other"
        self.mail_choice = {"ref": main["ref"]}
        chosen = [{"ref": r["ref"]} for r in rows if r == main or both]
        self.api("PATCH", "agents/agent", {"allowed_selection": chosen}, token="admin-token")
        self.sid = self.api("POST", "sessions", {"agent_id": "agent", "selection": chosen})["id"]
        self.sender = self.mail + ".send"
        self.query = self.mail + ".lookup"

    def send(self, sid, tool_id, capability="idempotent", query=None):
        target = {"tool_id": tool_id}
        if query:
            target["query_tool_id"] = query
        return self.ra.send(sid, "reply", delivery_contract={
            "target": target, "capability": capability,
        })["run_id"]

    def initial_attempt(self, query=False):
        self.run_id = (self.send(self.sid, self.sender, "query_by_key", self.query)
                       if query else self.send(self.sid, self.sender))
        run = self.ra.wait(self.run_id, ("waiting_delivery",), timeout=8)
        self.reply_id = run["reply_id"]
        self.path = "replies/" + self.reply_id
        eventually(lambda: self.api("GET", self.path)["status"] == "unknown", timeout=8)

    def retry(self, expected="confirmed"):
        self.api("POST", self.path + "/retry", {}, token="admin-token", key="manual")

        def done():
            reply = self.api("GET", self.path)
            return reply["attempt"] >= 2 and reply["status"] == expected

        eventually(done, timeout=8)
        self.assertEqual(len(self.model.calls), 1)
        if expected == "confirmed":
            self.assertEqual(self.ra.wait(self.run_id, timeout=5)["status"], "completed")
            items = self.api("GET", f"sessions/{self.sid}/context/items")
            self.assertEqual([x["content"] for x in items if x["role"] == "assistant"], [TEXT])

    def test_immediate_confirmation(self):
        calls = self.fixture(drop_first=False)
        run = self.ra.wait(self.send(self.sid, self.sender), timeout=8)
        self.assertEqual(run["status"], "completed")
        self.assertEqual(run["delivery_status"], "confirmed")
        self.assertEqual(run["result"], TEXT)
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0][0], run["reply_id"])

    def test_auto_retry_does_not_invoke_the_model_again(self):
        calls = self.fixture(schedule=[1])
        run = self.ra.wait(self.send(self.sid, self.sender), timeout=8)
        self.assertEqual(run["status"], "completed")
        self.assertEqual(len(self.model.calls), 1)
        self.assertEqual(len(calls), 2)
        self.assertEqual(calls[0], calls[1])

    def test_revocation_before_retry_prevents_another_send(self):
        calls = self.fixture()
        self.initial_attempt()
        self.api("PATCH", "agents/agent", {"allowed_selection": []}, token="admin-token")
        self.retry("failed")
        self.assertEqual(len(calls), 1)
        self.assertEqual(self.ra.wait(self.run_id, timeout=5)["status"], "failed")

    def test_repeated_delivery_preserves_http_key_source_and_content(self):
        calls = self.fixture()
        self.initial_attempt()
        self.ra.stop()
        self.ra.start()
        self.retry()
        self.assertEqual(len(calls), 2)
        for header, body in calls:
            self.assertEqual(header, self.reply_id)
            self.assertEqual(body["idempotency_key"], self.reply_id)
            self.assertEqual(body["instance_ref"], "mail")
            self.assertEqual(body["action"], "send")
            self.assertEqual(body["expected_source"], source("send"))
            self.assertEqual(body["arguments"], {"delivery_id": self.reply_id, "content": TEXT})

    def test_query_before_retry(self):
        calls = self.fixture({"confirmed": True})
        self.initial_attempt(query=True)
        self.retry()
        self.assertEqual([body["action"] for _, body in calls], ["send", "lookup"])
        self.assertEqual(calls[1][1]["arguments"], {"delivery_id": self.reply_id})
        self.assertNotEqual(calls[1][0], self.reply_id)

    def test_only_explicit_negative_allows_resend(self):
        calls = self.fixture({"found": False})
        self.initial_attempt(query=True)
        self.retry()
        self.assertEqual([body["action"] for _, body in calls], ["send", "lookup", "send"])
        self.assertEqual(calls[0], calls[2])

    def test_ambiguous_lookup_does_not_resend(self):
        calls = self.fixture({})
        self.initial_attempt(query=True)
        self.retry("unknown")
        self.assertEqual([body["action"] for _, body in calls], ["send", "lookup"])

    def test_target_requires_selected_authorized_matching_actions(self):
        calls = self.fixture()
        empty = self.api("POST", "sessions", {"agent_id": "agent", "selection": []})["id"]
        self.assertEqual(self.api("GET", f"sessions/{empty}")["selection"], [])
        self.api("POST", "agents", {"id": "unprivileged"})
        with self.assertRaises(HTTPError) as denied_set:
            self.api("POST", "sessions", {"agent_id": "unprivileged", "selection": [self.mail_choice]})
        self.assertEqual(denied_set.exception.code, 403)
        self.assertIn(self.mail_choice["ref"], json.load(denied_set.exception)["error"])
        denied_set.exception.close()
        denied = self.api("POST", "sessions", {"agent_id": "unprivileged"})["id"]
        for args in [
            (empty, self.sender), (denied, self.sender),
            (self.sid, self.mail + ".wrong"), (self.sid, "read_note"),
            (self.sid, self.sender, "query_by_key"),
            (self.sid, self.sender, "query_by_key", self.other + ".lookup"),
        ]:
            with self.subTest(args=args):
                with self.assertRaises(HTTPError) as refused:
                    self.send(*args)
                self.assertEqual(refused.exception.code, 400)
                refused.exception.close()
        self.assertEqual(self.api("GET", "runs"), [])
        self.assertFalse(self.model.calls)
        self.assertFalse(calls)

    @unittest.skipUnless(os.getenv("LOOM_TEST_OIS_BIN") and os.getenv("LOOM_TEST_OIC_BIN"),
                         "requires built ois and oic executables")
    def test_worker_restart_reuses_durable_delivery_id(self):
        root = Path(self.stack.enter_context(tempfile.TemporaryDirectory()))
        ois = Path(os.environ["LOOM_TEST_OIS_BIN"]).resolve()
        oic = Path(os.environ["LOOM_TEST_OIC_BIN"]).resolve()
        url = f"http://127.0.0.1:{free_port()}"
        env = dict(os.environ, CLIENT_SECRET=secrets.token_hex(24), CHANNEL_SECRET=secrets.token_hex(24), ADMIN_SECRET=secrets.token_hex(24))
        write(root / "ois.yaml", {
            "version": 1, "state_dir": "./server",
            "server": {"listen": url.split("//")[1], "public_url": url, "data_file": "./server/config.json"},
            "channels": {"host": {"expected_host_id": "host", "credential_env": "CHANNEL_SECRET"}},
            "admin": {"token_env": "ADMIN_SECRET"},
            "instance_grants": [{"channel": "host", "app": "connector", "actions": ["send"],
                                 "access": {"credential_env": "CLIENT_SECRET"}}]
        })
        write(root / "oic.yaml", {
            "version": 1, "state_dir": "./host", "channel": {"id": "host"},
            "host": {"id": "host", "name": "host"},
            "ois": {"url": url, "credential_env": "CHANNEL_SECRET"},
        })
        write(root / "app.yaml", {
            "version": 1, "app": {"code": "connector"},
            "runtime": {"command": [sys.executable, "-u", "connector.py"]},
            "actions": {"send": {"description": "send", "input_schema": SEND}},
        })
        (root / "connector.py").write_text(WORKER, encoding="utf-8")
        launch(self.stack, ois, root / "ois.yaml", env, root)
        def ready():
            with urlopen(url + "/.well-known/loom-oi", timeout=2) as response:
                return json.load(response)["product"] == "loom-oi"

        eventually(ready, timeout=8)
        launch(self.stack, oic, root / "oic.yaml", env, root)

        def cli(*args):
            result = subprocess.run([str(oic), "--config", str(root / "oic.yaml"), *args],
                                    cwd=root, env=env, capture_output=True, timeout=8)
            if args == ("status",):
                return result.returncode == 0 and json.loads(result.stdout)["running"]
            self.assertEqual(result.returncode, 0, result.stderr)

        def online():
            req = Request(url + "/api/v1/consumer/instances",
                          headers={"Authorization": "Bearer " + env["CLIENT_SECRET"]})
            with urlopen(req, timeout=2) as response:
                return any(s["app"] == "connector" and s["ready"] and s["actions"]
                           for s in json.load(response)["instances"])

        eventually(lambda: cli("status"), timeout=8)
        cli("load", str(root / "app.yaml"))
        eventually(online, timeout=8)
        with urlopen(url + "/.well-known/loom-oi", timeout=2) as response:
            identity = json.load(response)["instance_id"]
        self.bind(url, local={"LOOM_OI_LOCAL_URL": url, "LOOM_OI_LOCAL_INSTANCE_ID": identity,
                              "LOOM_OI_LOCAL_OWNER": "qa",
                              "LOOM_OI_LOCAL_WORKSPACE_TOKEN": env["CLIENT_SECRET"]})
        self.initial_attempt()
        cli("reload", "connector")
        eventually(online, timeout=8)
        self.retry()
        attempts = [json.loads(line) for line in (root / "attempts").read_text().splitlines()]
        self.assertEqual(len(attempts), 2)
        self.assertNotEqual(attempts[0]["process"], attempts[1]["process"])
        self.assertTrue(attempts[0]["key"])
        self.assertEqual(attempts[0]["key"], attempts[1]["key"])
        self.assertEqual([a["delivery_id"] for a in attempts], [self.reply_id] * 2)
        self.assertEqual((root / "sent").read_text(encoding="utf-8"), TEXT)


# No HTTP listener. OIC owns stdin/stdout and restarts the process. The first
# delivery is committed locally, but only its replay returns confirmation.
WORKER = r'''
import json, os, sys
from pathlib import Path
for line in sys.stdin.buffer:
    frame = json.loads(line)
    if frame["type"] == "start":
        print(json.dumps({"type":"ready","protocol":frame["protocol"],"handlers":["send"]}))
    elif frame["type"] == "invoke":
        data = frame["input"]
        delivery_id = data["delivery_id"]
        with open("attempts", "a") as f:
            print(json.dumps({"process":os.getpid(),"delivery_id":delivery_id,
                              "key":frame["context"].get("idempotency_key")}), file=f)
        seen = Path("ledger")
        repeat = seen.exists() and seen.read_text() == delivery_id
        if not repeat:
            with open("sent","a",encoding="utf-8") as f:
                f.write(data["content"])
            seen.write_text(delivery_id)
        print(json.dumps({"type":"result","call_id":frame["call_id"],"result":{"confirmed":repeat}}))
    elif frame["type"] == "stop":
        break
'''


if __name__ == "__main__":
    unittest.main(verbosity=2)
