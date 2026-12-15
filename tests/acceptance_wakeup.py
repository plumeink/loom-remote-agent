"""Run against a local RA binary and fixture provider. No model credentials required."""

from datetime import datetime, timezone
import json
import time
import unittest
from urllib.error import HTTPError

from acceptance_context import Provider, answer, tool
from harness import Instance


def at(timestamp):
    return datetime.fromtimestamp(timestamp, timezone.utc).isoformat()


class Wakeup(unittest.TestCase):
    def setUp(self):
        self.provider = Provider()
        self.addCleanup(self.provider.stop)
        route = {
            "model": "fixture",
            "base_url": f"http://127.0.0.1:{self.provider.http.server_port}/v1",
        }
        self.app = Instance({
            "LOOM_DEFAULT_MODEL": "fixture",
            "LOOM_MODEL_ROUTES": json.dumps({"fixture": route}),
        })
        self.addCleanup(self.app.__exit__, None, None, None)
        self.api = self.app.api
        self.api("POST", "agents", {"id": "one", "tools": ["set_wakeup"]})
        self.sid = self.api("POST", "sessions", {"agent_id": "one"})["id"]
        self.path = f"sessions/{self.sid}/wakeups"

    def reject(self, code, *args, **kwargs):
        with self.assertRaises(HTTPError) as exc:
            self.api(*args, **kwargs)
        self.assertEqual(exc.exception.code, code)
        exc.exception.close()

    def test_absolute_time_and_ownership(self):
        path = "/api/sessions/{id}/wakeups"
        schema = self.api("GET", "openapi.json")["paths"][path]["post"]
        params = schema["requestBody"]["content"]["application/json"]["schema"]
        self.assertEqual(params["required"], ["key", "at"])
        self.assertEqual(params["properties"]["separate_run"]["type"], "boolean")
        self.assertIs(params["properties"]["separate_run"]["default"], False)
        self.assertNotIn(path, self.api("GET", "openapi.json", token="source-token")["paths"])
        valid = {"key": "release", "at": at(int(time.time()) + 600)}
        for body in (
            {"key": "release"}, {**valid, "at": "2100-04-01T12:00:00"},
            {**valid, "at": at(0)}, {**valid, "session_id": "other"},
            {**valid, "agent_id": "other"}, {**valid, "key": "  "},
            {**valid, "owner": "another"}, {**valid, "expected_revision": 0},
            {**valid, "separate_run": "true"},
        ):
            self.reject(400, "POST", self.path, body)
        self.reject(403, "POST", self.path, valid, token="source-token")
        self.reject(404, "POST", self.path, valid, token="other-token")
        for token in ("admin-token", "user-token", "source-token"):
            self.reject(400, "POST", "events", {"type": "wakeup.due"}, token=token)
        receipt = self.api("POST", self.path, valid)
        self.assertEqual(receipt["revision"], 1)
        self.assertIs(receipt["separate_run"], False)
        self.assertEqual(receipt, self.api("POST", self.path, {**valid, "separate_run": False}))
        self.reject(409, "POST", self.path, {**valid, "separate_run": True})
        self.reject(404, "GET", self.path + "?key=release", token="other-token")
        self.reject(409, "POST", self.path, {**valid, "at": None})
        cancel = {**valid, "expected_revision": 1, "at": None}
        cancelled = self.api("POST", self.path, cancel)
        self.assertEqual(cancelled["state"], "cancelled")
        self.assertEqual(self.api("POST", self.path, cancel), cancelled)
        replay = self.api("POST", self.path, valid)
        self.assertEqual(replay.pop("original_receipt"), receipt)
        self.assertEqual(replay, cancelled)

    def test_daily_tools_do_not_grant_a_new_run(self):
        for name, settings in (
            ("standard", {}),
            ("daily", {"tools": [{"toolset": "loom.daily"}]}),
            ("empty", {"tools": []}),
        ):
            self.api("POST", "agents", {"id": name, **settings})
            path = f"agents/{name}/tools"
            self.assertNotIn("set_wakeup", [t["id"] for t in self.api("GET", path)])
            self.api("PATCH", f"agents/{name}", {"tools": [{"tool":"set_wakeup"}]})
            self.assertIn("set_wakeup", [t["id"] for t in self.api("GET", path)])
            self.api("PATCH", f"agents/{name}", {"tools": []})
            self.assertNotIn("set_wakeup", [t["id"] for t in self.api("GET", path)])

    def test_agent_sets_and_host_resumes_session_once_after_offline_deadline(self):
        first = {"key": "report", "at": at(int(time.time()) + 600), "reason": "Review build"}
        responses = iter([tool("set_uwakeup", first), answer("scheduled"), answer("reviewed")])
        self.provider.respond = lambda _: next(responses)
        rid = self.app.send(self.sid, "Remind me to review the build")["run_id"]
        self.assertEqual(self.app.wait(rid, timeout=15)["status"], "completed")
        tools = {t["function"]["name"]: t["function"] for t in self.provider.calls[0]["tools"]}
        self.assertNotIn("separate_run", tools["set_uwakeup"]["parameters"]["properties"])
        call, = self.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual(call["status"], "completed", call)
        self.assertEqual(call["result"], self.api("GET", self.path + "?key=report"))
        deadline = int(time.time()) + 3
        updated = self.api("POST", self.path, {
            **first, "at": at(deadline), "expected_revision": 1, "reason": "Review latest build",
            "separate_run": True,
        })
        self.assertEqual(updated["revision"], 2)
        self.assertIs(updated["separate_run"], True)
        self.app.stop()
        time.sleep(max(0, deadline - time.time() + 0.2))
        self.app.start()
        timeout = time.monotonic() + 10
        while time.monotonic() < timeout:
            delivered = self.api("GET", self.path + "?key=report")
            if delivered["state"] == "delivered":
                break
            time.sleep(0.1)
        else:
            self.fail("overdue wakeup was not delivered")
        self.assertNotEqual(delivered["run_id"], rid)
        run = self.app.wait(delivered["run_id"], timeout=15)
        self.assertEqual(run["status"], "completed")
        self.assertIs(delivered["separate_run"], True)
        evt, = self.api("GET", f"events?type=wakeup.due&session_id={self.sid}")
        self.assertEqual(evt["id"], delivered["event_id"])
        self.assertEqual(evt["revision"], 2)
        self.assertEqual(evt["source"], "loom")
        self.assertIs(evt["separate_run"], True)
        self.assertEqual(run["inputs"], [evt])
        self.assertGreaterEqual(evt["created_at"], deadline)
        target = f"events/{evt['id']}/deliveries"
        delivery, = self.api("GET", target)
        self.assertEqual(delivery["id"], delivered["delivery_id"])
        self.assertEqual(delivery["run_id"], delivered["run_id"])
        self.reject(409, "POST", target, {"action":"start_run","target":{"session_id":self.sid}})
        observed = self.provider.calls[-1]["messages"][-1]["content"]
        self.assertIn("Host wakeup.due", observed)
        self.assertIn("Review latest build", observed)
        self.assertFalse(self.provider.errors)


if __name__ == "__main__":
    unittest.main()
