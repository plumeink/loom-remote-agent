"""Exercise refresh_context through ordinary Workspace dispatch and Core approval."""
from contextlib import closing
from http.server import ThreadingHTTPServer
import json
import sqlite3
import threading
import time
import unittest

from acceptance_context import Provider, answer, tool
from acceptance_managed_workspaces import ManagedPeer, managed
from acceptance_workspace_selection import member, project
from harness import Instance


class SkillPeer(ManagedPeer):
    def do_POST(self):
        if self.path != "/api/v1/exec" or not self.authorized():
            return self.reply({}, 403)
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append(body)
        if body["instance_ref"] == "project-linux-broken":
            return self.reply({"error": {"code": "FORBIDDEN", "message": "private error"}}, 403)
        return self.reply({"call_id": "list-" + str(len(self.server.calls)),
                           "result": self.server.result})


class SkillRefresh(unittest.TestCase):
    def start(self, native=False):
        self.model = Provider()
        self.addCleanup(self.model.stop)
        peer = self.peer = ThreadingHTTPServer(("127.0.0.1", 0), SkillPeer)
        self.addCleanup(peer.server_close)
        self.addCleanup(peer.shutdown)
        peer.calls = []
        modern = project("dev", "dev")
        modern["metadata"].update({"workspace_id": "dev", "alias": "dev"})
        modern["actions"] = [member("skills-dev", "list_skills"), member("other", "read_skill")]
        peer.catalog = [modern, managed("local", "r1", "home"), managed("local", "r1", "other"),
                        managed("linux", "r1", "broken"),
                        managed("remote", "r1", "plain", skills=False)]
        for instance in peer.catalog:
            for action in instance["actions"]:
                if action["source"]["action"] == "list_skills":
                    action["inputSchema"]["properties"] = {"limit": {"type": "integer"}}
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{peer.server_port}"
        env = {
            "LOOM_OI_LOCAL_URL": base, "LOOM_OI_LOCAL_INSTANCE_ID": "local-test",
            "LOOM_OI_LOCAL_WORKSPACE_TOKEN": "fixture-workspace-grant",
            "LOOM_OI_LOCAL_OWNER": "qa", "LOOM_DEFAULT_MODEL": "test",
            "LOOM_MODEL_ROUTES": json.dumps({"test": {
                "base_url": f"http://127.0.0.1:{self.model.http.server_port}/v1", "model": "test"
            }}),
        }
        if native:
            env["LOOM_OI_PEERS"] = json.dumps({"local-test": {
                "realm": "qa", "endpoint": "ois", "peer": "ra", "origin": base,
                "consumer_token_env": "LOOM_OI_LOCAL_WORKSPACE_TOKEN",
                "redis_url": "redis://127.0.0.1:1", "key": "test-skill-peer",
                "approval_instances": ["project-local-home"]
            }})
        self.ra = self.enterContext(Instance(env))
        self.ra.api("POST", "agents", {"id": "reader"})
        deadline = time.monotonic() + 12
        while not (choices := self.ra.api("GET", "agents/reader/workspaces")):
            self.assertLess(time.monotonic(), deadline)
            time.sleep(0.1)
        self.choices = {p["workspace_ref"]: {"ref": p["ref"]}
                        for p in choices}

    def begin(self, *projects):
        sid = self.ra.api("POST", "sessions", {
            "agent_id": "reader", "selection": [self.choices[p] for p in projects],
        })["id"]
        return sid, self.ra.send(sid, "refresh skills")["run_id"]

    def test_same_run_reloads_only_selected_skill_metadata(self):
        self.start()
        self.peer.result = {"items": [
            {"ref": "r1", "name": "one", "description": "old" + "x" * 9000, "body": "private body"},
            {"ref": "r2", "name": "two", "description": "old"},
        ]}
        summaries = []

        def respond(payload):
            last = payload["messages"][-1]
            if last["role"] == "tool":
                summaries.append(json.loads(last["content"])["skills"])
                self.peer.result = {"items": [
                    {"ref": "r1", "name": "one", "description": "new"},
                    {"ref": "r3", "name": "three", "description": "new", "body": "private body"},
                ]}
            if len(summaries) == 2:
                return answer("done")
            return tool("refresh_context", {"scopes": ["skills"]})

        self.model.respond = respond
        sid, rid = self.begin("home")
        run = self.ra.wait(rid, timeout=15)
        self.assertEqual(run["status"], "completed", self.model.errors)
        first, second = summaries
        self.assertEqual(first["status"], "refreshed")
        self.assertEqual(len(first["index"][0]["items"][0]["description"]), 160)
        self.assertEqual([second[k] for k in ("added", "changed", "removed")], [1, 1, 1])
        self.assertEqual(run["skill_index"], second["index"])
        self.assertEqual(second["index"][0]["read_tool"], "read_skill")
        self.assertEqual(second["index"][0]["target"], "local/home")
        self.assertEqual([(c["instance_ref"], c["action"]) for c in self.peer.calls], [("project-local-home", "list_skills")] * 2)
        self.assertTrue(all(0 < c["arguments"]["limit"] <= 24 for c in self.peer.calls))
        self.model.respond = lambda _: answer("done")
        self.ra.wait(self.ra.send(sid, "next Run")["run_id"], timeout=15)
        self.assertNotIn("private body", json.dumps(self.model.calls))

    def test_disabled_failed_truncated_and_empty(self):
        self.start()
        self.peer.result = {"items": [{"ref": "r", "name": "one", "description": "text"}],
                            "next_cursor": "next"}
        self.model.respond = lambda p: (answer("done") if p["messages"][-1]["role"] == "tool"
                                        else tool("refresh_context", {"scopes": ["skills"]}))
        for projects, status in [(("home", "broken", "plain"), "partial"),
                                 (("plain",), "unavailable"), ((), "no_workspace")]:
            _, rid = self.begin(*projects)
            self.assertEqual(self.ra.wait(rid, timeout=15)["status"], "completed")
            result = json.loads(self.model.calls[-1]["messages"][-1]["content"])["skills"]
            self.assertEqual(result["status"], status)
            if status == "partial":
                self.assertEqual(result["index"][0]["next_cursor"], "next")
                self.assertEqual({i["code"] for i in result["issues"]},
                                 {"SKILLS_UNAVAILABLE", "LIST_SKILLS_FAILED"})
                self.assertNotIn("private error", str(result))
        self.assertCountEqual([c["instance_ref"] for c in self.peer.calls],
                              ["project-local-home", "project-linux-broken"])

    def test_grant_revoked_after_model_request_never_dispatches(self):
        self.start()

        def respond(payload):
            if payload["messages"][-1]["role"] == "tool":
                return answer("done")
            self.ra.api("PATCH", "agents/reader", {"allowed_selection": []}, "admin-token")
            return tool("refresh_context", {"scopes": ["skills"]})

        self.model.respond = respond
        _, rid = self.begin("home")
        run = self.ra.wait(rid, timeout=15)
        self.assertEqual(run["status"], "completed", self.model.errors)
        result = json.loads(self.model.calls[-1]["messages"][-1]["content"])["skills"]
        self.assertEqual(result["status"], "unavailable")
        self.assertEqual(result["index"], [])
        self.assertEqual(self.peer.calls, [])

    def test_project_instance_uses_revision_and_keeps_references_on_issuing_app(self):
        self.start()
        self.peer.result = {"items": [{"ref": "r", "name": "one", "description": "text"}]}
        replies = iter([tool("refresh_context", {}), answer("done")])
        self.model.respond = lambda _: next(replies)
        _, rid = self.begin("dev")
        run = self.ra.wait(rid, timeout=15)
        self.assertEqual(run["status"], "completed", run.get("error"))
        call, = self.peer.calls
        self.assertEqual(call["expected_revision"], "r1")
        self.assertEqual(call["expected_source"]["app"], "skills-dev")
        page, = run["skill_index"]
        self.assertEqual(page["list_tool"], "list_skills")
        self.assertEqual(page["target"], "mac/dev")
        self.assertNotIn("read_tool", page)

    def test_core_child_is_approved_before_dispatch_and_denial_resumes_parent(self):
        self.start(native=True)
        self.model.respond = lambda p: (answer("done") if p["messages"][-1]["role"] == "tool"
                                        else tool("refresh_context", {"scopes": ["skills"]}))
        with closing(sqlite3.connect(self.ra.home / "state" / "loom.db")) as db:
            for allow in (False, True):
                _, rid = self.begin("home")
                run = self.ra.wait(rid, ("waiting", "completed", "failed"), timeout=15)
                self.assertEqual(run["status"], "waiting", run.get("error"))
                parent, child = self.ra.api("GET", f"runs/{rid}/tool-calls")
                self.assertEqual(child["parent_id"], parent["id"])
                self.assertEqual(child["status"], "awaiting_approval")
                self.assertEqual(run["waiting_for"], [child["id"]])
                self.assertEqual(db.execute("SELECT count(*) FROM core_pending").fetchone()[0], 0)
                self.ra.api("POST", f"tool-calls/{child['id']}/approval",
                            {"allow": allow, "arguments": child["arguments"]},
                            "approve-token", f"approval-{rid}")
                if not allow:
                    self.assertEqual(self.ra.wait(rid, timeout=15)["status"], "completed")
                    value = json.loads(self.model.calls[-1]["messages"][-1]["content"])
                    self.assertEqual(value["skills"]["status"], "unavailable")
            deadline = time.monotonic() + 10
            while not (rows := db.execute("SELECT body FROM core_pending").fetchall()):
                self.assertLess(time.monotonic(), deadline, "approved call never reached Core")
                time.sleep(0.05)
            command, = [json.loads(row[0]) for row in rows]
            self.assertEqual(command["request_id"], child["id"])
            self.assertEqual(command["payload"]["action"], "list_skills")
            self.assertEqual(command["payload"]["instance_ref"], "project-local-home")
        self.assertEqual(self.peer.calls, [])


if __name__ == "__main__":
    unittest.main()
