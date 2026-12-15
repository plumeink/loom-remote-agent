"""Reply delivery across outages, restarts and manual recovery. Loopback only."""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from threading import Thread
import time
import unittest
from urllib.error import HTTPError
from uuid import uuid4

from acceptance_context import Provider, answer
from harness import Instance


class ReplyRetry(unittest.TestCase):
    def setUp(self):
        self.posts = []
        self.queries = []
        self.ack_delay = 0
        self.unavailable_until = float("inf")
        case = self

        class Receiver(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                sent = time.monotonic()
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                case.posts.append((sent, self.headers.get("Idempotency-Key"), body))
                if case.ack_delay:
                    time.sleep(case.ack_delay)
                self.send_response(503 if sent < case.unavailable_until else 200)
                self.end_headers()
                self.wfile.write(b'{"confirmed":true}')

            def do_GET(self):
                case.queries.append(self.path)
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"confirmed":true}')

        server = ThreadingHTTPServer(("127.0.0.1", 0), Receiver)
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.target = f"http://127.0.0.1:{server.server_port}/deliver"
        self.model = Provider()
        self.model.respond = lambda _: answer("committed once")
        self.addCleanup(self.model.stop)

    def start(self, capability, schedule=None, lease=None):
        config = {
            "LOOM_MODEL_ROUTES": json.dumps({"fixture": {
                "base_url": f"http://127.0.0.1:{self.model.http.server_port}/v1",
                "model": "fixture",
            }}),
            "LOOM_DEFAULT_MODEL": "fixture",
            "LOOM_NOTIFICATION_TARGETS": json.dumps([self.target]),
        }
        if schedule is not None:
            config["LOOM_NOTIFICATION_RETRY_SECONDS"] = json.dumps(schedule)
        if lease is not None:
            config["LOOM_WORK_LEASE_SECONDS"] = str(lease)
        if os.getenv("LOOM_TEST_PG"):
            config.update(LOOM_DATABASE_URL=os.environ["LOOM_TEST_PG"],
                          LOOM_NAMESPACE="retry-" + uuid4().hex)
        self.config = config
        self.app = Instance(config)
        self.addCleanup(self.app.__exit__, None, None, None)
        self.api = self.app.api
        self.api("POST", "agents", {"id": "agent", "tools": []})
        self.sid = self.api("POST", "sessions", {"agent_id": "agent"})["id"]
        self.rid = self.app.send(self.sid, "result", delivery_contract={
            "target": self.target, "capability": capability,
        })["run_id"]
        run = self.app.wait(self.rid, ("waiting_delivery",), timeout=6)
        self.reply = run["reply_id"]
        self.path = "replies/" + self.reply

    def wait_reply(self, status):
        until = time.monotonic() + 10
        while time.monotonic() < until:
            reply = self.api("GET", self.path)
            if reply["status"] == status:
                return reply
            time.sleep(0.04)
        self.fail(f"expected {status}, found {reply}")

    def assert_once(self, count):
        self.assertEqual(self.app.wait(self.rid, timeout=10)["status"], "completed")
        self.assertEqual(len(self.model.calls), 1)
        self.assertEqual(len(self.posts), count)
        for _, key, body in self.posts:
            self.assertEqual(key, self.reply)
            self.assertEqual(body, {"delivery_id": self.reply, "content": "committed once"})
        entries = self.api("GET", f"sessions/{self.sid}/context/items")
        self.assertEqual([e["content"] for e in entries if e["role"] == "assistant"],
                         ["committed once"])

    def test_slow_ack_outlives_short_run_lease_without_duplicate_delivery(self):
        self.unavailable_until = 0
        self.ack_delay = 2.5
        self.start("idempotent", lease=2)
        self.assert_once(1)
        self.assertEqual(self.api("GET", self.path)["attempt"], 1)

    def test_backoff_survives_restart_and_receiver_outage(self):
        self.start("idempotent")
        first = self.wait_reply("retry")
        self.unavailable_until = self.posts[0][0] + 2.5
        self.assertEqual(first["attempt"], 1)
        self.app.stop()
        self.app.start()
        # Two senders share the durable queue. Use independent HOMEs on PG.
        peer = Instance(self.config, home=None if "LOOM_DATABASE_URL" in self.config else self.app.home)
        self.addCleanup(peer.__exit__, None, None, None)
        self.assert_once(3)
        self.assertEqual(peer.api("GET", self.path)["status"], "confirmed")
        self.assertGreaterEqual(self.posts[1][0] - self.posts[0][0], 0.98)
        self.assertGreaterEqual(self.posts[2][0] - self.posts[1][0], 4.98)
        self.assertGreaterEqual(first["next_attempt_at"], first["created_at"] + 1)
        self.assertNotIn("next_attempt_at", self.api("GET", self.path))

    def test_admin_retry_is_fenced_and_reuses_answer_and_delivery_id(self):
        self.start("idempotent", [1])
        self.assertEqual(self.wait_reply("unknown")["attempt"], 2)
        path = self.path + "/retry"
        for token, body, code in [("user-token", {}, 403), ("admin-token", {"target":"x"}, 400)]:
            with self.assertRaises(HTTPError) as refused:
                self.api("POST", path, body, token=token)
            self.assertEqual(refused.exception.code, code)
            refused.exception.close()
        self.unavailable_until = 0
        queued = self.api("POST", path, token="admin-token", key="retry-1")
        self.assertEqual(queued["id"], self.reply)
        self.assert_once(3)
        self.assertEqual(self.api("POST", path, token="admin-token",
                                  key="retry-1")["status"], "confirmed")
        with self.assertRaises(HTTPError) as duplicate:
            self.api("POST", path, token="admin-token", key="retry-2")
        self.assertEqual(duplicate.exception.code, 409)
        duplicate.exception.close()

    def test_query_by_key_checks_before_manual_redelivery(self):
        self.start("query_by_key", [])
        self.wait_reply("unknown")
        self.api("POST", self.path + "/retry", token="admin-token")
        self.assert_once(1)
        self.assertEqual(self.queries, [f"/deliver?delivery_id={self.reply}"])

    def test_cancellation_prevents_scheduled_and_manual_retry(self):
        self.start("idempotent", [1])
        due = self.wait_reply("retry")["next_attempt_at"]
        self.app.send(self.sid, "stop", action="request_cancel", run_id=self.rid)
        self.assertNotIn("next_attempt_at", self.api("GET", self.path))
        with self.assertRaises(HTTPError) as refused:
            self.api("POST", self.path + "/retry", token="admin-token")
        self.assertEqual(refused.exception.code, 409)
        refused.exception.close()
        time.sleep(max(0, due - time.time()) + 0.3)
        self.assertEqual(len(self.posts), 1)

    def test_unsafe_delivery_cannot_be_reissued_even_by_admin(self):
        self.start("unknown")
        self.wait_reply("unknown")
        with self.assertRaises(HTTPError) as refused:
            self.api("POST", self.path + "/retry", token="admin-token")
        self.assertEqual(refused.exception.code, 409)
        refused.exception.close()
        self.assertEqual(len(self.posts), 1)


if __name__ == "__main__":
    unittest.main()
