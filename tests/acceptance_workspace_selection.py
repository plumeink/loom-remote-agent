"""Exercise multi-project selections through the real RA API and catalog."""
import json
import sqlite3
import threading
import unittest
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError

from acceptance_managed_workspaces import ManagedPeer
from harness import Instance


class PagedPeer(ManagedPeer):
    def do_GET(self):
        if (getattr(self.server, "paged", False) and self.authorized()
                and self.path.startswith("/api/v1/consumer/services")):
            if self.path.endswith("?cursor=page-two"):
                self.reply({"instance_id": "local-test", "revision": self.server.second_revision,
                            "services": self.server.catalog[1:]})
            else:
                self.reply({"instance_id": "local-test", "revision": "r1", "next_cursor": "page-two",
                            "services": self.server.catalog[:1]})
            return
        super().do_GET()


def member(app, name="read_file", access="account", scope="scope-a"):
    return {"name": name, "inputSchema": {"type": "object"}, "host": "mac",
            "execution_scope": scope, "access_scope": access,
            "source": {"channel": "channel", "app": app, "action": name}}


def project(ref, alias):
    return {"id": "project-" + ref, "host": "mac", "channel": "channel",
            "workspace_id": ref, "name": "Project " + ref, "alias": alias, "revision": "r1",
            "metadata": {"capabilities": ["loom.workspace.v1"]},
            "actions": [member("files-" + ref, scope="scope-" + ref),
                        dict(member("custom-" + ref, "lookup", scope="scope-" + ref), package="custom")]}


class WorkspaceSelection(unittest.TestCase):
    def setUp(self):
        peer = self.peer = ThreadingHTTPServer(("127.0.0.1", 0), PagedPeer)
        self.addCleanup(peer.server_close)
        self.addCleanup(peer.shutdown)
        peer.calls, peer.models, peer.model_gate = [], [], None
        peer.catalog = [
            project("a", "alpha"), project("b", "beta"),
            {"id": "shared", "actions": [member("files-a")]},
            {"id": "limited", "actions": [member("files-a", access="restricted")]},
            {"id": "manage", "host": "mac", "channel": "channel",
             "metadata": {"capabilities": ["loom.workspace.manager.v1"]},
             "actions": [member("workspace", "list_workspaces")]},
        ]
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{peer.server_port}"
        self.app = self.enterContext(Instance({
            "LOOM_OI_LOCAL_URL": base, "LOOM_OI_LOCAL_INSTANCE_ID": "local-test",
            "LOOM_OI_LOCAL_WORKSPACE_TOKEN": "fixture-workspace-grant", "LOOM_OI_LOCAL_OWNER": "qa",
            "LOOM_MODEL_ROUTES": json.dumps({"test": {"base_url": base, "model": "test"}}),
            "LOOM_DEFAULT_MODEL": "test",
        }))
        self.admin("POST", "agents", {"id": "primary"})
        plugins = self.admin("GET", "plugins")
        self.key = next(p["id"] for p in plugins if p["package"] == "internal-tools")
        self.refresh()
        self.a, self.b = [{"instance": self.key, "workspace_ref": k} for k in ("a", "b")]
        self.x, self.y, self.manager = [self.key + "." + k for k in ("shared", "limited", "manage")]

    def admin(self, method, path, body=None):
        return self.app.api(method, path, body, token="admin-token")

    def refresh(self):
        return self.admin("POST", "plugins/" + self.key + "/refresh", {})

    def preview(self, **selection):
        tools = self.app.api("POST", "agents/primary/tools/preview", selection)
        rows = [t for t in tools if t["source"] == "oi"]
        by_route = {(t["target"], t["model_name"]): t for t in rows}
        self.assertEqual(len(rows), len(by_route))
        return by_route

    def session(self, **selection):
        return self.app.api("POST", "sessions", {"agent_id": "primary", **selection})

    def rejected(self, fn, *args, **kwargs):
        with self.assertRaises(HTTPError) as caught:
            fn(*args, **kwargs)
        caught.exception.close()
        self.assertIn(caught.exception.code, (400, 403, 409, 422))

    def test_defaults_independent_selection_and_source_equivalence(self):
        sets = [self.x, self.y, self.manager]
        self.admin("PATCH", "agents/primary", {
            "grants": {"toolsets": sets}, "tools": [{"toolset": k} for k in sets],
            "default_workspaces": [self.a, self.b], "default_services": [self.x, self.y],
        })
        s = self.session()
        self.assertEqual((s["workspaces"], s["services"]), ([self.a, self.b], [self.x, self.y]))
        self.assertIsNone(s["workspace"])
        tools = self.preview(session_id=s["id"])
        self.assertEqual(set(tools), {("mac/alpha", "read_file"), ("mac/beta", "read_file"), ("mac/alpha", "custom_lookup"),
                                      ("mac/beta", "custom_lookup"), ("mac/limited", "files_a_read_file")})
        self.assertEqual([t["service"] for t in tools[("mac/alpha", "read_file")]["also_available_via"]], ["shared"])
        self.assertTrue(tools[("mac/alpha", "read_file")]["direct"])
        self.assertFalse(tools[("mac/alpha", "custom_lookup")]["direct"])
        self.assertFalse(tools[("mac/limited", "files_a_read_file")]["direct"])
        self.assertEqual(set(self.preview(workspaces=[])), {("mac/shared", "files_a_read_file"), ("mac/limited", "files_a_read_file")})
        self.assertEqual(self.session(workspaces=[])["services"], [self.x, self.y])
        self.rejected(self.session, services=[self.key + ".project-a"])
        self.rejected(self.admin, "PATCH", "agents/primary", {"default_services": [self.manager]})
        self.assertEqual(set(self.preview(workspaces=[], services=[self.manager])), {("mac/workspace-manager", "workspace_list_workspaces")})
        self.admin("PATCH", "agents/primary", {"default_workspaces": [], "default_services": []})
        self.assertEqual(self.preview(), {})
        self.assertEqual(set(self.preview(session_id=s["id"])), set(tools))
        updated = self.app.api("PATCH", "sessions/" + s["id"], {"services": []})
        self.assertEqual(updated["workspaces"], [self.a, self.b])
        self.assertEqual(updated["services"], [])
        self.admin("PATCH", "agents/primary", {"workspace_policy": "selected", "allowed_workspaces": [self.a],
                                               "workspace_code_mode_only": True})
        self.rejected(self.session, workspaces=[self.b])
        active = self.preview(session_id=s["id"])
        self.assertEqual(set(active), {("mac/alpha", "read_file"), ("mac/alpha", "custom_lookup")})
        self.assertFalse(any(t["direct"] for t in active.values()))
        self.admin("PATCH", "plugins/workspace", {"enabled": False})
        self.assertEqual(self.preview(session_id=s["id"]), {})
        self.rejected(self.session, services=[self.manager])

    def test_explicit_admission_and_verified_legacy_reference(self):
        old = self.session(workspaces=[self.a])
        settings = "settings/" + self.key
        self.admin("PATCH", settings, {"auto_workspaces": False})
        self.peer.catalog.append(project("c", "gamma"))
        self.refresh()
        self.assertEqual(set(self.preview(session_id=old["id"])), {("mac/alpha", "read_file"), ("mac/alpha", "custom_lookup")})
        c = {"instance": self.key, "workspace_ref": "c"}
        self.rejected(self.session, workspaces=[c])
        self.admin("PATCH", settings, {"admitted_workspaces": ["a", "b", "c"]})
        self.refresh()
        self.session(workspaces=[c])
        replacement = project("new", "alpha")
        self.peer.catalog[0] = replacement
        self.refresh()
        self.assertEqual(self.preview(session_id=old["id"]), {})
        replacement.update(legacy_service="project-a", legacy_workspace_ref="a")
        self.refresh()
        tools = self.preview(session_id=old["id"])
        self.assertEqual(tools[("mac/alpha", "read_file")]["binding"]["workspace"]["workspace_ref"], "new")
        self.assertEqual(set(tools), {("mac/alpha", "read_file"), ("mac/alpha", "custom_lookup")})
        self.assertTrue(any(p["sessions"] for h in self.admin("GET", "workspace-managers")
                            for p in h["projects"] if p["workspace_ref"] == "new"))
        self.rejected(self.session, workspaces=[dict(self.a, host="fake")])
        self.peer.catalog[1]["alias"] = "alpha"
        self.refresh()
        self.rejected(self.session, workspaces=[self.a, self.b])
        self.assertEqual(set(self.preview(session_id=old["id"])), set(tools))

    def test_agent_only_dispatch_and_legacy_session_freeze_existing_services(self):
        self.admin("PATCH", "agents/primary", {"grants": {"toolsets": [self.x]},
                   "tools": [{"toolset": self.x}], "default_workspaces": [self.a]})
        before = self.session()
        event = self.app.api("POST", "events", {"type": "message", "text": 'use ["read_file", {}]'})
        delivery = self.app.api("POST", f"events/{event['id']}/deliveries",
                                {"target": {"agent_id": "primary"}, "action": "start_run"})
        self.assertEqual(self.app.wait(delivery["run_id"])["status"], "completed")
        automatic = self.app.api("GET", "sessions/" + delivery["session_id"])
        self.assertEqual(automatic["services"], [self.x])
        self.assertEqual(automatic["workspaces"], [self.a])
        self.app.stop()
        db = sqlite3.connect(self.app.home / "state" / "loom.db")
        try:
            db.execute("UPDATE objects SET doc=json_remove(doc,'$.services','$.workspaces') "
                       "WHERE kind='session' AND id=?", [before["id"]])
            db.commit()
        finally:
            db.close()
        self.app.start()
        self.refresh()
        self.admin("PATCH", "agents/primary", {"grants": {"toolsets": [self.x, self.y]},
                   "tools": [{"toolset": self.x}, {"toolset": self.y}]})
        for sid in (before["id"], automatic["id"]):
            stored = self.app.api("GET", "sessions/" + sid)
            self.assertEqual(stored["services"], [self.x])
            self.assertEqual(stored["workspaces"], [self.a])

    def test_offline_default_survives_restart_but_cannot_be_inherited(self):
        self.admin("PATCH", "agents/primary", {"default_workspaces": [self.a]})
        existing = self.session()
        self.peer.catalog.pop(0)
        self.refresh()
        self.app.stop()
        self.app.start()
        self.refresh()
        updated = self.admin("PATCH", "agents/primary", {"description": "offline"})
        self.assertEqual(updated["default_workspaces"], [self.a])
        self.assertEqual(self.preview(session_id=existing["id"]), {})
        run = self.app.send(existing["id"], "hello")
        self.assertEqual(self.app.wait(run["run_id"])["status"], "completed")
        self.rejected(self.session)
        self.assertEqual(self.session(workspaces=[])["workspaces"], [])
        self.admin("PATCH", "agents/primary", {"default_workspaces": [self.b]})
        self.assertEqual(self.session()["workspaces"], [self.b])
        self.assertEqual(self.app.api("GET", "sessions/" + existing["id"])["workspaces"], [self.a])

    def test_same_alias_on_two_hosts_stays_unambiguous_during_selection_and_rename(self):
        self.peer.catalog[1].update(host="desk", alias="alpha")
        for a in self.peer.catalog[1]["actions"]:
            a.update(host="desk", host_name="Windows PC", host_os="windows")
        self.assertTrue(self.refresh()["healthy"])
        choices = {p["target"]: p for p in self.app.api("GET", "agents/primary/workspaces")}
        self.assertEqual(set(choices), {"mac/alpha", "desk/alpha"})
        self.assertEqual(choices["desk/alpha"]["host_name"], "Windows PC")
        session = self.session(workspaces=[self.a, self.b])
        tools = self.preview(session_id=session["id"])
        mac, desk = [tools[(host + "/alpha", "read_file")] for host in ("mac", "desk")]
        self.assertTrue(mac["target_required"] and desk["target_required"])
        self.assertEqual((desk["host_name"], desk["host_os"]), ("Windows PC", "windows"))
        self.assertNotEqual(desk["id"], mac["id"])
        for a in self.peer.catalog[1]["actions"]:
            a.update(host_name="My PC")
        self.assertTrue(self.refresh()["healthy"])
        renamed = self.preview(session_id=session["id"])[("desk/alpha", "read_file")]
        self.assertEqual(renamed["host_name"], "My PC")
        self.assertEqual(desk["revision"], renamed["revision"])
        self.peer.catalog.pop(0)
        self.assertTrue(self.refresh()["healthy"])
        remaining = self.preview(session_id=session["id"])[("desk/alpha", "read_file")]
        self.assertTrue(remaining["target_required"])

    def test_pagination_and_host_restriction(self):
        self.peer.paged, self.peer.second_revision = True, "r1"
        self.peer.catalog[2]["actions"].append(dict(member("files-z", "other"), host="windows"))
        self.assertTrue(self.refresh()["healthy"])
        self.assertEqual(len(self.app.api("GET", "agents/primary/workspaces")), 2)
        self.admin("PATCH", "agents/primary", {"tools": [{"toolset": self.x}],
                   "grants": {"toolsets": [self.x], "service_hosts": {self.x: ["mac"]}}})
        self.assertEqual(set(self.preview(services=[self.x])), {("mac/shared", "files_a_read_file")})
        self.peer.second_revision = "r2"
        self.peer.catalog[0]["alias"] = "do_not_commit"
        status = self.refresh()
        self.assertFalse(status["healthy"])
        self.assertTrue(status.get("last_success_at"))
        self.assertEqual(self.app.api("GET", "agents/primary/workspaces"), [])
        self.peer.second_revision = "r1"
        self.assertTrue(self.refresh()["healthy"])
        self.admin("PATCH", "agents/primary", {"grants": {"toolsets": [self.x],
                   "service_hosts": {self.x: []}}})
        self.rejected(self.session, services=[self.x])

    def test_discovery_keeps_initial_hint_and_checks_current_project_before_listing(self):
        source = self.peer.catalog[0]
        source["actions"].append(member("files-a", "find_files"))
        source["metadata"].update(workspace_id=source.pop("workspace_id"), alias=source.pop("alias"),
                                  name=source["name"], directory_policy={"mode": "shared"},
                                  binding_revision=source["revision"])
        self.assertTrue(self.refresh()["healthy"])
        sid = self.session(workspaces=[self.a])["id"]
        entered, release = threading.Event(), threading.Event()
        self.peer.model_gate = (entered, release)
        try:
            rid = self.app.send(sid, 'use ["search_tools", {"query":"mac"}]')["run_id"]
            self.assertTrue(entered.wait(6))
            initial = next(m["content"] for m in self.peer.models[0]["messages"]
                           if m["role"] == "system" and "Environment" in m["content"])
            self.assertIn("mac/alpha", initial)
            self.assertNotIn("mac/beta", initial)
            offered = next(t["function"] for t in self.peer.models[0]["tools"]
                           if t["function"]["name"] == "find_files")
            self.assertEqual(offered["parameters"]["properties"]["target"]["enum"], ["mac/alpha"])
            self.app.api("PATCH", "sessions/" + sid, {"workspaces": [self.b]})
        finally:
            release.set()
        self.assertEqual(self.app.wait(rid)["status"], "completed")
        self.assertEqual(self.peer.calls, [])
        reply = self.peer.models[1]["messages"][-1]
        self.assertEqual(reply["role"], "tool")
        self.assertEqual(json.loads(reply["content"])["items"], [])

    def test_pinned_alias_survives_switch_and_unrelated_connection_changes(self):
        s = self.session(workspaces=[self.a])
        entered, release = threading.Event(), threading.Event()
        self.peer.model_gate = (entered, release)
        try:
            rid = self.app.send(s["id"], 'use ["read_file", {}]')["run_id"]
            self.assertTrue(entered.wait(6))
            self.app.api("PATCH", "sessions/" + s["id"], {"workspaces": [self.b]})
            self.admin("PATCH", "settings/" + self.key, {"auto_sync_services": False,
                       "workspace_aliases": {"b": "new_beta"}})
            self.refresh()
        finally:
            release.set()
        self.assertEqual(self.app.wait(rid)["status"], "completed")
        self.assertEqual(self.peer.calls[-1]["workspace"]["workspace_ref"], "a")
        self.assertEqual(set(self.preview(session_id=s["id"])), {("mac/new_beta", "custom_lookup"), ("mac/new_beta", "read_file")})


if __name__ == "__main__":
    unittest.main()
