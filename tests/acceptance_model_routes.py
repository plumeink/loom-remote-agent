"""Runtime model routes reach separate API and worker processes without a restart."""

import json
from threading import Event
import unittest
from urllib.error import HTTPError
from uuid import uuid4

from acceptance_context import Provider, answer
from acceptance_recovery import eventually, worker_processes
from harness import Instance


def route_to(provider):
    return {"base_url": f"http://127.0.0.1:{provider.http.server_port}/v1", "model": "fixture"}


class ModelRoutesAcrossProcesses(unittest.TestCase):
    def setUp(self):
        self.before = Provider()
        self.after = Provider()
        self.addCleanup(self.before.stop)
        self.addCleanup(self.after.stop)
        self.release = Event()
        case = self

        def respond(payload):
            if "HOLD" in json.dumps(payload.get("messages", [])):
                case.release.wait(10)
            if payload.get("response_format", {}).get("type") == "json_object":
                return answer('{"ok":true}')
            return answer("fixture reply")

        self.before.respond = respond
        self.after.respond = respond

    def test_saved_route_reaches_both_workers_and_every_api_entrance(self):
        ident = "routes-" + uuid4().hex[:8]
        config = {
            "LOOM_ROLE": "api",
            "LOOM_MODEL_ROUTES": json.dumps({"chat": route_to(self.before)}),
            "LOOM_DEFAULT_MODEL": "chat",
        }
        app = Instance(config)
        self.addCleanup(app.__exit__, None, None, None)
        workers = worker_processes(app, 2)
        children = workers.__enter__()
        self.addCleanup(workers.__exit__, None, None, None)

        def admin(method, path, body=None):
            return app.api(method, path, body, token="admin-token")

        app.api("POST", "agents", {"id": ident, "template": "standard", "model": "chat"})
        first_session = app.api("POST", "sessions", {"agent_id": ident})["id"]
        second_session = app.api("POST", "sessions", {"agent_id": ident})["id"]

        # Before the change both workers resolve the seed route.
        first = app.send(first_session, "first")
        settled = app.wait(first["run_id"])
        self.assertEqual(settled["status"], "completed", settled)
        self.assertEqual(len(self.before.calls), 1)
        self.assertEqual(self.after.calls, [])

        # An admin re-points `chat` at the second endpoint. Nothing restarts.
        saved = admin("PATCH", "model-routes/chat", {"base_url": route_to(self.after)["base_url"]})
        self.assertEqual(saved["base_url"], route_to(self.after)["base_url"])
        self.assertFalse(saved["api_key_set"])
        self.assertEqual([r["id"] for r in admin("GET", "model-routes")], ["chat"])

        # Hold the first Run on the new endpoint so the worker that claimed it
        # stays busy; the second Run must be claimed by the other worker.
        held = app.send(first_session, "HOLD second")
        eventually(lambda: len(self.after.calls), lambda seen: seen >= 1)
        third = app.send(second_session, "third")
        eventually(lambda: len(self.after.calls), lambda seen: seen >= 2)
        self.release.set()
        for delivery in (held, third):
            settled = app.wait(delivery["run_id"])
            self.assertEqual(settled["status"], "completed", settled)
        self.assertEqual(len(self.before.calls), 1)
        self.assertEqual(len(self.after.calls), 2)

        # Structured interpretation and reply suggestions run in the API process.
        interpreted = app.api(
            "POST",
            f"agents/{ident}/interpret",
            {"instruction": "classify", "input": {"text": "record"}},
        )
        self.assertEqual(interpreted["output"], {"ok": True})
        self.assertEqual(len(self.after.calls), 3)
        version = app.api("GET", f"sessions/{first_session}")["version"]
        sample = app.api(
            "POST",
            f"sessions/{first_session}/suggestions",
            {"expected_version": version, "after_reply_id": held["run_id"]},
        )
        self.assertEqual(sample["suggestion"], "fixture reply")
        self.assertEqual(len(self.after.calls), 4)
        self.assertEqual(len(self.before.calls), 1)

        # Routes added and removed at runtime reach the model catalog.
        self.assertEqual([m["id"] for m in app.api("GET", "models")], ["chat"])
        added = admin("POST", "model-routes", {"id": "extra", **route_to(self.after)})
        self.assertEqual(added["id"], "extra")
        self.assertEqual([m["id"] for m in app.api("GET", "models")], ["chat", "extra"])
        self.assertEqual(
            admin("DELETE", "model-routes/extra"),
            {"id": "extra", "deleted": True},
        )
        self.assertEqual([m["id"] for m in app.api("GET", "models")], ["chat"])
        with self.assertRaises(HTTPError) as denied:
            admin("DELETE", "model-routes/chat")
        self.assertEqual(denied.exception.code, 400)
        self.assertEqual([m["id"] for m in app.api("GET", "models")], ["chat"])
        # The workers that served every Run above were never restarted.
        self.assertTrue(all(child.poll() is None for child in children))


if __name__ == "__main__":
    unittest.main()
