"""Cross-replica black-box tests. Set LOOM_TEST_PG and LOOM_TEST_REDIS_URL."""

import base64
import json
import os
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen
from uuid import uuid4

from acceptance_context import Provider, answer, tool
from acceptance_oi_connect import ois
from acceptance_recovery import Peers, ci_agent, job_call, report, start_ci
from acceptance_stream import GatedModel, events
from harness import ROOT, Instance


@unittest.skipUnless(
    os.getenv("LOOM_TEST_PG") and os.getenv("LOOM_TEST_REDIS_URL"),
    "requires a scratch PostgreSQL and Redis",
)
class Cluster(unittest.TestCase):
    def launch(self, url):
        self.settings = {
            "LOOM_NAMESPACE": "cluster-" + uuid4().hex,
            "LOOM_WORK_LEASE_SECONDS": "3",
            "LOOM_DATABASE_URL": os.environ["LOOM_TEST_PG"],
            "LOOM_MODEL_ROUTES": json.dumps(
                {
                    "fixture": {
                        "model": "fixture",
                        "images": True,
                        "base_url": url + "/v1",
                    }
                }
            ),
            "LOOM_DEFAULT_MODEL": "fixture",
        }
        # Only B can execute. A and C have independent homes and serve the full UI.
        pods = []
        for role in ("api", "all", "api"):
            i = Instance({**self.settings, "LOOM_ROLE": role}, start=False)
            self.addCleanup(i.__exit__, None, None, None)
            pods.append(i)
        with ThreadPoolExecutor(3) as pool:
            list(pool.map(lambda i: i.start(), pods))
        self.assertEqual(len({p.proc.pid for p in pods}), 3)
        for p in pods:
            with urlopen(p.base + "/webui/", timeout=10) as response:
                self.assertEqual(response.status, 200)
        return pods

    def test_background_compaction_shared_between_workers(self):
        model = Provider()
        self.addCleanup(model.stop)
        a, b, c = self.launch(f"http://127.0.0.1:{model.http.server_port}")
        entered, release = threading.Event(), threading.Event()
        summaries = []

        def respond(payload):
            messages = payload["messages"]
            summary = "Summarize" in messages[0]["content"]
            if summary:
                summaries.append(messages[1]["content"])
                entered.set()
                if not release.wait(40):
                    raise TimeoutError("background summary was not released")
            result = answer("shared digest" if summary else "ready")
            result["usage"] = {"total_tokens": 101 if summary else 11}
            return result

        model.respond = respond
        a.api("POST", "agents", {"id": "reader", "context_bytes": 32000, "tools": []})
        sid = a.api("POST", "sessions", {"agent_id": "reader"})["id"]
        path = f"sessions/{sid}/usage"
        for text in ("first", "CLUSTER-ARCHIVE " * 1480, "latest"):
            a.send(sid, text, action="attach")
        first = b.send(sid, "first question")["run_id"]
        try:
            self.assertTrue(entered.wait(10))
            self.assertEqual(a.wait(first, timeout=10)["status"], "completed")
            # B owns the pending summary. Bring up another worker on C's own HOME.
            c.stop()
            c.env["LOOM_ROLE"] = "all"
            c.start()
            second = c.send(sid, "second question")["run_id"]
            self.assertEqual(a.wait(second, timeout=10)["status"], "completed")
            self.assertEqual(len(summaries), 1)
            self.assertIn("CLUSTER-ARCHIVE", summaries[0])
            self.assertEqual(c.api("GET", path)["tokens"]["total"], 22)
        finally:
            release.set()

        deadline = time.monotonic() + 10
        while True:
            usage = c.api("GET", path)
            if usage["context"]["compactions"] or time.monotonic() >= deadline:
                break
            time.sleep(0.05)
        self.assertEqual(usage["tokens"]["total"], 123)
        self.assertEqual(usage["context"]["compactions"], 1)
        b.stop()  # C must execute the next decision using B's durable checkpoint.
        third = c.send(sid, "third question")["run_id"]
        self.assertEqual(a.wait(third, timeout=10)["status"], "completed")
        call = a.api("GET", f"runs/{third}/model-calls")[0]
        self.assertEqual(len(call["compaction_call_ids"]), 1)
        self.assertIn("shared digest", str(call["messages"]))
        self.assertNotIn("CLUSTER-ARCHIVE", str(call["messages"]))
        self.assertEqual(len(summaries), 1)
        self.assertEqual(model.errors, [])

    def test_shared_home_tool_edit_and_package_install(self):
        a, b, c = self.launch("http://127.0.0.1:1")

        def admin(pod, method, path, body=None):
            return pod.api(method, path, body, token="admin-token")

        code = "return function(ctx,args) return 'build' end"
        created = admin(
            a,
            "POST",
            "catalog/tools",
            {
                "id": "build",
                "description": "Original",
                "code": code,
                "allowed_agents": ["reader"],
                "requires_approval": True,
            },
        )
        path = "catalog/tools/" + created["id"]
        self.assertFalse((a.home / "tools" / "build").exists())
        # A stale local declaration must neither widen grants nor mask an edit.
        stale = b.home / "tools" / "build" / "tool.yaml"
        stale.parent.mkdir(parents=True)
        stale.write_text("id: build\nallowed_agents: [other]\n", encoding="utf-8")
        edit = {"expected_revision": created["revision"], "description": "New"}
        updated = admin(b, "PATCH", path, edit)
        self.assertEqual(updated["allowed_agents"], ["reader"])
        self.assertTrue(updated["requires_approval"])
        self.assertEqual(updated["code"], code)
        self.assertEqual(list(stale.parent.iterdir()), [stale])
        with self.assertRaises(HTTPError) as conflict:
            admin(c, "PATCH", path, edit)
        self.assertEqual(conflict.exception.code, 409)
        conflict.exception.close()
        rev = admin(c, "GET", path + "/versions/" + updated["revision"])
        self.assertEqual(rev["description"], "New")
        package = "plugins/qa-build/versions"
        admin(a, "POST", package, {"version": "1", "code": "return function(loom) end"})
        self.assertFalse((a.home / "packages" / "qa-build").exists())
        self.assertEqual(admin(c, "GET", package + "/1")["id"], "qa-build")

    def test_login_image_note_and_retry(self):
        model = Provider()
        self.addCleanup(model.stop)
        a, b, c = self.launch(f"http://127.0.0.1:{model.http.server_port}")
        with urlopen(
            Request(
                a.base + "/api/webui/session",
                headers={
                    "Authorization": "Bearer user-token",
                    "X-Loom-WebUI": "connect",
                },
                method="POST",
            ),
            timeout=10,
        ) as response:
            login = {
                "Cookie": response.headers["Set-Cookie"].split(";")[0],
                "X-Loom-WebUI": json.load(response)["session"],
            }

        def call(pod, route, body=None, method=None):
            req = Request(
                pod.base + "/api/" + route,
                headers={**login, "Content-Type": "application/json"},
                data=json.dumps(body).encode() if body else None,
                method=method,
            )
            with urlopen(req, timeout=10) as response:
                return json.loads(response.read() or b"{}")

        sequence = iter(
            [
                tool("write_unote", {"description": "shared", "body": "on B"}),
                answer("one copy"),
            ]
        )
        model.respond = lambda p: next(sequence)
        call(a, "agents", {"id": "reader", "tools": [{"toolset": "loom.daily"}]})
        sid = call(a, "sessions", {"agent_id": "reader"})["id"]
        image = base64.b64encode(
            (ROOT / "docs/acceptance/fixtures/report.png").read_bytes()
        ).decode()
        # A non-directory in this replica's HOME must not block a DB-only upload.
        (b.home / "artifacts" / "images").write_text("stale")
        aid = call(b, "attachments", {"mime_type": "image/png", "data": image})["id"]
        self.assertIn(image, str(call(a, "attachments/" + aid + "/content")))
        event = call(
            b,
            "events",
            {
                "content": [
                    {"type": "text", "text": "describe"},
                    {"type": "attachment", "attachment_id": aid},
                ]
            },
        )

        def submit(p):
            return p.api(
                "POST",
                "events/" + event["id"] + "/deliveries",
                {"action": "start_run", "target": {"session_id": sid}},
                key="one",
            )

        with ThreadPoolExecutor(2) as pool:
            left, right = pool.map(submit, [b, c])
        self.assertEqual(left["run_id"], right["run_id"])
        run = c.wait(left["run_id"], timeout=20)
        self.assertEqual(run["status"], "completed", run.get("error"))
        self.assertIn("one copy", str(call(c, f"sessions/{sid}/context/items")))
        self.assertEqual(len(model.calls), 2)
        listed = call(c, "sessions?agent_id=reader&include=preview")
        self.assertEqual(listed[0]["first_user_preview"], "describe")
        notes = call(c, f"sessions/{sid}/notes")["items"]
        self.assertEqual(
            len(notes),
            1,
            [
                t.get("error")
                for t in b.api("GET", "runs/" + left["run_id"] + "/tool-calls")
            ],
        )
        nid = notes[0]["note_ref"].split(":")[-1]
        self.assertEqual(call(c, f"sessions/{sid}/notes/{nid}")["body"], "on B")
        for path in (f"attachments/{aid}/content", f"sessions/{sid}/notes/{nid}"):
            with self.assertRaises(HTTPError) as exc:
                a.api("GET", path, token="other-token")
            self.assertEqual(exc.exception.code, 404)
            exc.exception.close()
        for p in (a, b, c):
            p.stop()
            p.start()
            self.assertEqual(call(p, "identity")["owner"], "qa")
        call(b, "webui/session", method="DELETE")
        for p in (a, b, c):
            with self.assertRaises(HTTPError) as exc:
                call(p, "identity")
            self.assertIn(exc.exception.code, (401, 403))
            exc.exception.close()

    def test_pairing_across_pods_and_stale_home(self):
        with ois(False, True) as peer:
            a, b, c = self.launch(peer.url)
            # A stale symlink must not block an Agent write to PostgreSQL.
            dest = a.home / "obsolete"
            dest.mkdir()
            link = a.home / "agents" / "stable"
            if os.name == "nt":
                import _winapi

                _winapi.CreateJunction(str(dest), str(link))
            else:
                link.symlink_to(dest, target_is_directory=True)
            a.api("POST", "agents", {"id": "stable", "name": "current"})
            self.assertEqual(list(dest.iterdir()), [])
            (b.home / "state" / "oi-credentials.db").mkdir()
            pending = b.api(
                "POST", "oi/connect", {"url": peer.url}, token="admin-token"
            )
            path = "oi/pairings/" + pending["pairing_id"] + "/complete"
            peer.approved = True
            key = c.api("POST", path, {}, token="admin-token")["instance"]
            self.assertEqual(
                a.api("POST", path, {}, token="admin-token")["instance"], key
            )
            self.assertEqual(peer.pair_requests, 1)
            with Instance({**self.settings, "LOOM_ROLE": "api"}, start=False) as d:
                old = d.home / "agents" / "stable"
                old.mkdir(parents=True)
                (old / "agent.yaml").write_text("id: stable\nname: stale\nowner: qa\n")
                d.start()
                self.assertEqual(d.api("GET", "agents/stable")["name"], "current")
                self.assertEqual(
                    d.api("GET", "settings/" + key, token="admin-token")["base_url"],
                    peer.url,
                )

    @unittest.skipUnless(
        os.getenv("LOOM_TEST_LEGACY_FIXTURES"),
        "replays pre-migration MCP CI jobs with legacy-fixtures",
    )
    def test_writer_lost_before_and_after_dispatch(self):
        for sent in (False, True):
            with self.subTest(dispatched=sent), Peers() as peers:
                a, b, c = self.launch(peers.url)
                peers.hold_submission = sent
                actor = ci_agent(a, peers)
                _sid, rid = start_ci(
                    b, actor, "SUBMIT-CI" if sent else "HOLD-MODEL SUBMIT-CI"
                )
                self.assertTrue((peers.ci_started if sent else peers.entered).wait(10))
                b.stop()
                peers.ci_release.set()
                peers.release.set()
                a.stop()
                a.env["LOOM_ROLE"] = "all"
                a.start()
                run = c.wait(rid, ("waiting", "failed"), timeout=18)
                self.assertEqual(run["status"], "waiting", run.get("error"))
                member = next(
                    t for t in job_call(c, rid) if t["tool_id"] == "testing.ci.submit"
                )
                self.assertEqual(len(peers.submissions), 1)
                if sent:
                    self.assertEqual(member["status"], "unknown")
                report(c, member["id"])
                self.assertEqual(a.wait(rid, timeout=12)["status"], "completed")
                self.assertEqual(len(peers.submissions), 1)
                a.stop()
                c.stop()

    def test_stream_switch(self):
        model = ThreadingHTTPServer(("127.0.0.1", 0), GatedModel)
        model.release = threading.Event()
        self.addCleanup(model.server_close)
        self.addCleanup(model.shutdown)
        self.addCleanup(model.release.set)
        threading.Thread(target=model.serve_forever, daemon=True).start()
        a, b, c = self.launch(f"http://127.0.0.1:{model.server_port}")
        a.api("POST", "agents", {"id": "reader"})
        sid = a.api("POST", "sessions", {"agent_id": "reader"})["id"]
        rid = b.send(sid, "stream")["run_id"]

        def feed(p, cursor=None):
            headers = {"Authorization": "Bearer user-token"}
            if cursor:
                headers["Last-Event-ID"] = cursor
            return urlopen(
                Request(p.base + f"/api/runs/{rid}/stream", headers=headers), timeout=15
            )

        with feed(c) as response:
            it = events(response)
            self.assertEqual(next(it)[1], "attempt_started")
            cursor, _, part = next(it)
            self.assertEqual(part["text"], "hello ")
            c.stop()
        model.release.set()
        with feed(a, cursor) as response:
            tail = list(events(response))
        self.assertEqual(
            [x[1] for x in tail], ["text_delta", "attempt_finished", "run_end"]
        )
        self.assertEqual(tail[0][2]["text"], "world")
        self.assertEqual(tail[-1][2]["status"], "completed")
        self.assertEqual(a.wait(rid, timeout=10)["status"], "completed")

    @unittest.skipUnless(
        os.getenv("LOOM_TEST_LEGACY_FIXTURES"),
        "replays pre-migration MCP CI jobs with legacy-fixtures",
    )
    def test_approval_cancel_and_late_result(self):
        with Peers() as peers:
            a, b, c = self.launch(peers.url)
            sid, rid = start_ci(b, ci_agent(a, peers, approval=True))
            a.wait(rid, ("waiting",), timeout=15)
            first = next(
                t for t in job_call(c, rid) if t["tool_id"] == "testing.ci.submit"
            )
            self.assertEqual(first["status"], "awaiting_approval")
            cid = first["id"]
            c.api(
                "POST",
                f"tool-calls/{cid}/approval",
                {"allow": True, "arguments": first["arguments"]},
                token="approve-token",
                key="approval",
            )
            a.wait(rid, ("waiting",), timeout=20)
            c.send(sid, "stop", action="request_cancel", run_id=rid)
            report(a, cid)
            self.assertEqual(b.wait(rid, timeout=15)["status"], "cancelled")
            self.assertEqual(c.api("GET", f"tool-calls/{cid}")["error"], "E421")
            self.assertEqual(len(peers.submissions), 1)
