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
                and self.path.startswith("/api/v1/consumer/instances")):
            if self.path.endswith("?cursor=page-two"):
                self.reply({"instance_id": "local-test", "revision": self.server.second_revision,
                            "instances": self.server.catalog[1:]})
            else:
                self.reply({"instance_id": "local-test", "revision": "r1", "next_cursor": "page-two",
                            "instances": self.server.catalog[:1]})
            return
        super().do_GET()


def member(app, name="read_file", access="account", scope="scope-a"):
    return {"name": name, "inputSchema": {"type": "object"}, "host": "mac",
            "execution_scope": scope, "access_scope": access,
            "source": {"channel": "channel", "app": app, "action": name}}


def project(ref, alias):
    return {"id": "project-" + ref, "host": "mac", "channel": "channel",
            "ready": True, "revision": "r1", "metadata": {"capabilities": ["loom.workspace.v1"],
            "workspace_id": ref, "manager_ref": "manage", "name": "Project " + ref,
            "alias": alias, "binding_revision": "r1"},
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
            {"id": "shared", "channel":"channel","app":"files-a","ready":True,"actions": [member("files-a")]},
            {"id": "limited", "channel":"channel","app":"files-a","ready":True,"actions": [member("files-a", access="restricted")]},
            {"id": "manage", "ready":True, "host": "mac", "channel": "channel",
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
        self.a, self.b, self.x, self.y, self.manager = self.refs(
            "project-a", "project-b", "shared", "limited", "manage")
        self.admin("PATCH", "settings/" + self.key, {"instance_aliases": {"shared":"shared", "limited":"limited"}})
        self.refresh()

    def refs(self, *ids):
        rows = self.admin("GET", "agents/primary/capabilities?all=true")
        by_id = {r["instance_ref"]: {"ref":r["ref"]} for r in rows}
        return [by_id[i] for i in ids]

    def change(self, sid, choices):
        path = "sessions/" + sid
        rev = self.app.api("GET", path)["revision"]
        return self.app.api("PATCH", path, {"selection":choices,"expected_revision":rev})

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
        choices = [self.a,self.b,self.x,self.y]
        self.admin("PATCH","agents/primary",{"allowed_selection":choices+[self.manager],"default_selection":choices})
        s = self.session()
        self.assertEqual(s["selection"],choices)
        self.assertNotIn("services",s)
        self.assertNotIn("workspaces",s)
        tools = self.preview(session_id=s["id"])
        self.assertEqual(set(tools), {("mac/alpha", "read_file"), ("mac/beta", "read_file"), ("mac/alpha", "custom_lookup"),
                                      ("mac/beta", "custom_lookup"), ("mac/limited", "files_a_read_file")})
        self.assertEqual([t["instance_ref"] for t in tools[("mac/alpha", "read_file")]["also_available_via"]], ["shared"])
        self.assertTrue(tools[("mac/alpha", "read_file")]["direct"])
        self.assertFalse(tools[("mac/alpha", "custom_lookup")]["direct"])
        self.assertFalse(tools[("mac/limited", "files_a_read_file")]["direct"])
        self.assertEqual(set(self.preview(selection=[self.x,self.y])), {("mac/shared", "files_a_read_file"), ("mac/limited", "files_a_read_file")})
        self.assertEqual(self.session(selection=[])["selection"], [])
        self.rejected(self.session, services=[self.key + ".project-a"])
        self.rejected(self.admin, "PATCH", "agents/primary", {"default_selection": [self.manager]})
        self.assertEqual(set(self.preview(selection=[self.manager])), {("mac/workspace-manager", "workspace_list_workspaces")})
        self.admin("PATCH", "agents/primary", {"default_selection": []})
        self.assertEqual(self.preview(), {})
        self.assertEqual(set(self.preview(session_id=s["id"])),set(tools))
        updated = self.change(s["id"],[self.a,self.b])
        self.assertEqual(updated["selection"], [self.a,self.b])
        self.rejected(self.app.api,"PATCH","sessions/"+s["id"],{"expected_revision":s["revision"],"selection":[]})
        self.admin("PATCH","agents/primary",{"allowed_selection":[self.a],"workspace_code_mode_only":True})
        self.rejected(self.session, selection=[self.b])
        active = self.preview(session_id=s["id"])
        self.assertEqual(set(active), {("mac/alpha", "read_file"), ("mac/alpha", "custom_lookup")})
        self.assertFalse(any(t["direct"] for t in active.values()))
        self.admin("PATCH", "plugins/workspace", {"enabled": False})
        self.assertEqual(self.preview(session_id=s["id"]), {})
        self.rejected(self.session, selection=[self.manager])

    def test_explicit_admission_and_no_alias_rebinding(self):
        old = self.session(selection=[self.a])
        settings = "settings/" + self.key
        self.admin("PATCH", settings, {"auto_workspaces": False})
        self.peer.catalog.append(project("c", "gamma"))
        self.refresh()
        self.assertEqual(set(self.preview(session_id=old["id"])), {("mac/alpha", "read_file"), ("mac/alpha", "custom_lookup")})
        c, = self.refs("project-c")
        self.rejected(self.session, selection=[c])
        self.admin("PATCH", settings, {"admitted_workspaces": ["a", "b", "c"]})
        self.refresh()
        self.session(selection=[c])
        replacement = project("new", "alpha")
        self.peer.catalog[0] = replacement
        self.refresh()
        self.assertEqual(self.preview(session_id=old["id"]), {})
        self.rejected(self.session,selection=[dict(self.a,host="fake")])
        self.peer.catalog[1]["metadata"]["alias"] = "alpha"
        self.refresh()
        current, = self.refs("project-new")
        self.admin("PATCH","agents/primary",{"allowed_selection":[current,self.b]})
        self.rejected(self.session,selection=[current,self.b])
        self.assertEqual(self.preview(session_id=old["id"]), {})

    def test_agent_only_dispatch_and_history_restart_do_not_widen_selection(self):
        self.admin("PATCH","agents/primary",{"allowed_selection":[self.a,self.x],"default_selection":[self.a,self.x]})
        before = self.session()
        event = self.app.api("POST", "events", {"type": "message", "text": 'use ["read_file", {}]'})
        delivery = self.app.api("POST", f"events/{event['id']}/deliveries",
                                {"target": {"agent_id": "primary"}, "action": "start_run"})
        self.assertEqual(self.app.wait(delivery["run_id"])["status"], "completed")
        automatic = self.app.api("GET", "sessions/" + delivery["session_id"])
        self.assertEqual(automatic["selection"],[self.a,self.x])
        self.app.stop()
        db = sqlite3.connect(self.app.home / "state" / "loom.db")
        try:
            db.execute("UPDATE objects SET doc=json_remove(doc,'$.selection') WHERE kind='session' AND id=?",
                       [before["id"]])
            db.commit()
        finally:
            db.close()
        self.app.start()
        self.refresh()
        self.admin("PATCH","agents/primary",{"allowed_selection":[self.a,self.x,self.y]})
        self.assertEqual(self.app.api("GET","sessions/"+before["id"])["selection"],[])
        self.assertEqual(self.app.api("GET","sessions/"+automatic["id"])["selection"],[self.a,self.x])

    def test_offline_default_survives_restart_but_cannot_be_inherited(self):
        self.admin("PATCH", "agents/primary", {"default_selection": [self.a]})
        existing = self.session()
        self.peer.catalog.pop(0)
        self.refresh()
        self.app.stop()
        self.app.start()
        self.refresh()
        updated = self.admin("PATCH", "agents/primary", {"description": "offline"})
        self.assertEqual(updated["default_selection"], [self.a])
        self.assertEqual(self.preview(session_id=existing["id"]), {})
        run = self.app.send(existing["id"], "hello")
        self.assertEqual(self.app.wait(run["run_id"])["status"], "completed")
        self.rejected(self.session)
        self.assertEqual(self.session(selection=[])["selection"], [])
        self.admin("PATCH", "agents/primary", {"default_selection": [self.b]})
        self.assertEqual(self.session()["selection"], [self.b])
        self.assertEqual(self.app.api("GET", "sessions/" + existing["id"])["selection"], [self.a])

    def test_same_alias_on_two_hosts_stays_unambiguous_during_selection_and_rename(self):
        self.peer.catalog[1].update(host="desk")
        self.peer.catalog[1]["metadata"]["alias"]="alpha"
        for a in self.peer.catalog[1]["actions"]:
            a.update(host="desk", host_name="Windows PC", host_os="windows")
        self.assertTrue(self.refresh()["healthy"])
        choices = {p["target"]: p for p in self.app.api("GET", "agents/primary/workspaces")}
        self.assertEqual(set(choices), {"mac/alpha", "desk/alpha"})
        self.assertEqual(choices["desk/alpha"]["host_name"], "Windows PC")
        self.b, = self.refs("project-b")
        session = self.session(selection=[self.a, self.b])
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
        self.assertTrue(self.refresh()["healthy"])
        self.assertEqual(len(self.app.api("GET", "agents/primary/workspaces")), 2)
        self.admin("PATCH","agents/primary",{"allowed_selection":[self.x,self.a,self.b]})
        self.assertEqual(set(self.preview(selection=[self.x])), {("mac/shared", "files_a_read_file")})
        self.peer.second_revision = "r2"
        self.peer.catalog[0]["metadata"]["alias"] = "do_not_commit"
        status = self.refresh()
        self.assertFalse(status["healthy"])
        self.assertTrue(status.get("last_success_at"))
        self.assertEqual(self.app.api("GET", "agents/primary/workspaces"), [])
        self.peer.second_revision = "r1"
        self.assertTrue(self.refresh()["healthy"])
        self.admin("PATCH","agents/primary",{"allowed_selection":[]})
        self.rejected(self.session,selection=[self.x])

    def test_discovery_keeps_initial_hint_and_checks_current_project_before_listing(self):
        source = self.peer.catalog[0]
        source["actions"].append(member("files-a", "find_files"))
        source["metadata"]["directory_policy"]={"mode":"shared"}
        self.assertTrue(self.refresh()["healthy"])
        sid = self.session(selection=[self.a])["id"]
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
            self.change(sid,[self.b])
        finally:
            release.set()
        self.assertEqual(self.app.wait(rid)["status"], "completed")
        self.assertEqual(self.peer.calls, [])
        reply = self.peer.models[1]["messages"][-1]
        self.assertEqual(reply["role"], "tool")
        self.assertEqual(json.loads(reply["content"])["items"], [])

    def test_removing_a_pinned_project_blocks_dispatch_after_switch(self):
        s = self.session(selection=[self.a])
        entered, release = threading.Event(), threading.Event()
        self.peer.model_gate = (entered, release)
        try:
            rid = self.app.send(s["id"], 'use ["read_file", {}]')["run_id"]
            self.assertTrue(entered.wait(6))
            self.change(s["id"],[self.b])
            self.admin("PATCH", "settings/" + self.key, {"auto_sync_instances": False,
                       "workspace_aliases": {"b": "new_beta"}})
            self.refresh()
        finally:
            release.set()
        self.assertEqual(self.app.wait(rid)["status"], "completed")
        self.assertEqual(self.peer.calls, [])
        self.assertEqual(self.app.api("GET",f"runs/{rid}/tool-calls")[-1]["status"],"failed")
        self.assertEqual(set(self.preview(session_id=s["id"])), {("mac/new_beta", "custom_lookup"), ("mac/new_beta", "read_file")})


if __name__ == "__main__":
    unittest.main()
