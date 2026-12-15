"""A real harness, local host plugin and fixture model. No external dependencies."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import tempfile
from threading import Thread
import unittest

from acceptance_context import Provider, answer, tool
from harness import Instance


class HostTools(unittest.TestCase):
    def setUp(self):
        self.provider = Provider()
        self.addCleanup(self.provider.stop)
        self.requests = []
        self.secret = "fixture-host-secret"
        self.respond = lambda n: (200, {"message": "confirmed"})
        host = self

        class Endpoint(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                host.requests.append((self.path, self.headers.get("Authorization"),
                                      self.headers.get("Idempotency-Key"), data))
                code, result = host.respond(len(host.requests))
                body = json.dumps(result).encode()
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        server = ThreadingHTTPServer(("127.0.0.1", 0), Endpoint)
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.url = f"http://127.0.0.1:{server.server_port}/internal/tools"
        self.group = [{
            "id":f"device.item_{i:02}", "deferred":True,
            "toolset":f"devices{i // 6}", "toolset_description":"模拟设备",
            "description":f"选择第 {i} 个设备",
            "input_schema":{"type":"object","properties":{"mode":{"type":"string"}}},
        } for i in range(54)]
        self.app = Instance({
            "LOOM_DEFAULT_MODEL": "fixture",
            "LOOM_MODEL_ROUTES": json.dumps({"fixture": {
                "model": "fixture",
                "base_url": f"http://127.0.0.1:{self.provider.http.server_port}/v1",
            }}),
            "FIXTURE_HOST_AUTH": self.secret,
            "LOOM_HOST_TOOLS_JSON": json.dumps([{
                "url": self.url, "token_env": "FIXTURE_HOST_AUTH", "owner": "qa",
                "tools": [{
                    "id": "send_main_message", "description": "Send a message",
                    "input_schema": {
                        "type": "object", "required": ["text"],
                        "properties": {"text": {"type": "string"}},
                        "additionalProperties": False,
                    },
                }, *self.group],
            }]),
        })
        self.addCleanup(self.app.__exit__, None, None, None)
        self.api = self.app.api
        self.api("POST", "agents", {"id": "main", "tools": [{"tool":"send_main_message"}]})
        self.sid = self.api("POST", "sessions", {"agent_id": "main"})["id"]

    def no_secrets(self, value):
        text = json.dumps(value)
        for secret in (self.secret, "FIXTURE_HOST_AUTH", self.url):
            self.assertNotIn(secret, text)

    def invoke(self, **kwargs):
        responses = iter([tool("send_umain_umessage", kwargs), answer("done")])
        self.provider.respond = lambda _: next(responses)
        self.rid = self.app.send(self.sid, "invoke")["run_id"]
        self.assertEqual(self.app.wait(self.rid, timeout=15)["status"], "completed")
        call, = self.api("GET", f"runs/{self.rid}/tool-calls")
        self.assertIn("send_umain_umessage", [t["function"]["name"] for t in self.provider.calls[0]["tools"]])
        self.assertFalse(self.provider.errors)
        self.no_secrets([call, self.provider.calls, self.api("GET", "agents/main/tools")])
        return call

    def test_identity_and_retry(self):
        self.respond = lambda n: (503, {}) if n == 1 else (200, {"sent": "ok"})
        call = self.invoke(text="Hello")
        self.assertEqual(call["status"], "completed", call)
        self.assertEqual(call["result"], {"sent": "ok"})
        self.assertEqual(self.requests, [("/internal/tools", "Bearer " + self.secret, call["id"], {
            "owner": "qa", "agent_id": "main", "session_id": self.sid, "run_id": self.rid,
            "tool_call_id": call["id"], "tool_id": "send_main_message", "arguments": {"text": "Hello"},
        })] * 2)

    def test_large_file_registration_is_startup_only(self):
        self.app.stop()
        with tempfile.TemporaryDirectory(prefix="trusted-tools-") as root:
            path = Path(root).resolve() / "host.json"
            document = json.loads(self.app.env["LOOM_HOST_TOOLS_JSON"])
            members = document[0]["tools"]
            members.extend(dict(self.group[0], id=f"device.extra_{i:03}") for i in range(200))
            raw = json.dumps(document, ensure_ascii=False)
            self.assertGreater(len(raw.encode("utf-16-le")), 2 * 32767)
            path.write_text(raw, encoding="utf8")
            path.chmod(0o600)
            self.app.env["LOOM_HOST_TOOLS_FILE"] = str(path)
            with self.assertRaisesRegex(RuntimeError, "mutually exclusive"):
                self.app.start()
            del self.app.env["LOOM_HOST_TOOLS_JSON"]
            self.app.start()
        call = self.invoke(text="from file")
        self.assertEqual(call["status"], "completed", call)
        self.assertEqual(len(self.requests), 1)
        self.assertNotIn("trusted-tools-", json.dumps([call, self.provider.calls]))
        self.assertNotIn("device.extra_000", json.dumps(self.api("GET", "agents/main/tools")))

    def test_progressive_direct_calls_and_worker_grants(self):
        self.api("PATCH", "agents/main", {"tools":[
            {"tool":"send_main_message"}, *[{"tool":t["id"]} for t in self.group],
        ]})
        names = lambda p: [t["function"]["name"] for t in p["tools"]]
        answers = iter([
            tool("search_tools", {"query":"devices5","limit":5}),
            tool("device_ditem_u31", {"mode":"read"}),
            tool("search_tools", {"query":"device.item_45"}),
            tool("device_ditem_u45", {"mode":"read"}),
            answer("done"),
        ])
        self.provider.respond = lambda p: next(answers)
        run = self.app.wait(self.app.send(self.sid,"choose")["run_id"],timeout=15)
        self.assertEqual(run["status"],"completed",run)
        self.assertFalse(self.provider.errors,self.provider.errors)
        initial, first, _, second, _ = self.provider.calls
        self.assertIn("search_tools", names(initial))
        self.assertIn("devices5", json.dumps(initial["tools"]))
        self.assertNotIn("device.item_31", json.dumps(initial))
        self.assertIn("send_umain_umessage", names(initial))
        self.assertFalse(any(n.startswith("device_d") for n in names(initial)))
        self.assertEqual([n for n in names(first) if n.startswith("device_d")],
                         [f"device_ditem_u{i}" for i in range(30,35)])
        self.assertIn("device_ditem_u45",names(second))
        self.assertEqual([r[-1]["tool_id"] for r in self.requests], ["device.item_31","device.item_45"])
        self.provider.respond=lambda p:answer("new Run")
        self.app.wait(self.app.send(self.sid,"again")["run_id"],timeout=15)
        self.assertFalse(any(n.startswith("device_d") for n in names(self.provider.calls[-1])))
        self.api("POST","agents",{"id":"worker","tools":[self.group[0]["id"]]})
        sid=self.api("POST","sessions",{"agent_id":"worker"})["id"]
        self.app.wait(self.app.send(sid,"worker")["run_id"],timeout=15)
        worker=names(self.provider.calls[-1])
        self.assertIn("device_ditem_u00",worker)
        self.assertNotIn("device_ditem_u01",worker)
        self.no_secrets(self.provider.calls)

    def test_discovery_rechecks_revocations(self):
        self.api("PATCH","agents/main",{"tools":[t["id"] for t in self.group]})
        def respond(payload):
            if len(self.provider.calls)==1:
                self.api("PATCH","agents/main",{"tools":[]})
                return tool("search_tools", {"query":"device.item_45"})
            return answer("done")
        self.provider.respond=respond
        run=self.app.wait(self.app.send(self.sid,"lookup")["run_id"],timeout=15)
        self.assertEqual(run["status"],"completed")
        call,=self.api("GET",f"runs/{run['id']}/tool-calls")
        self.assertEqual(call["result"]["items"],[])
        self.assertFalse(self.requests)

    def test_explicit_grant_required(self):
        self.api("POST", "agents", {"id":"other", "tools":[{"toolset":"loom.daily"}]})
        self.assertNotIn("send_main_message", [t["id"] for t in self.api("GET", "agents/other/tools")])
        self.api("PATCH", "agents/main", {"tools":[]})
        self.assertNotIn("send_main_message", [t["id"] for t in self.api("GET", "agents/main/tools")])
        self.api("POST", "agents", {"id":"outsider"}, token="other-token")
        self.assertNotIn("send_main_message", [t["id"] for t in self.api("GET", "agents/outsider/tools", token="other-token")])

    def test_invalid_args_not_dispatched(self):
        self.assertEqual(self.invoke(text="x", owner="another")["status"], "failed")
        self.assertFalse(self.requests)

    def test_rejection_is_terminal(self):
        self.respond = lambda n: (403, {"reason": self.secret})
        self.assertEqual(self.invoke(text="x")["status"], "failed")
        self.assertEqual(len(self.requests), 1)

    def test_unknown_outcome_bounded_and_redacted(self):
        self.respond = lambda n: (200, {"authorization": "Bearer " + self.secret})
        call = self.invoke(text="x")
        self.assertEqual(call["status"], "failed")
        self.assertEqual(call["recovery_status"], "outcome_unknown")
        self.assertEqual(len(self.requests), 3)


if __name__ == "__main__":
    unittest.main()
