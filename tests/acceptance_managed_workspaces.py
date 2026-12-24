"""Exercise the normal local OIS bootstrap, polling loop and HTTP dispatcher."""

import json
import threading
import time
import unittest
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.parse import urlencode

from acceptance_internal_tools import FILES, SHELL, SKILLS, OiPeer
from harness import Instance


def managed(host, revision, *projects, skills=True):
    actions, workspaces = [], []
    for project in projects:
        channel = "channel-" + host
        members = {}
        for name in FILES + SHELL + (SKILLS if skills else []):
            role = "files" if name in FILES else "shell" if name in SHELL else "skills"
            members[name] = name + "_" + project
            actions.append({
                "name": members[name], "inputSchema": {"type": "object"},
                "source": {"channel": channel, "app": role + "-" + project, "action": name},
            })
        workspaces.append({
            "workspace_ref": project, "host": host, "channel": channel,
            "revision": revision, "members": members,
        })
    return {"id": "ra-workspace-" + host, "workspaces": workspaces, "actions": actions}


class ManagedPeer(OiPeer):
    def authorized(self):
        return (self.headers.get("Authorization") == "Bearer fixture-workspace-grant"
                and self.headers.get("Loom-Expected-Instance") == "local-test")

    def do_GET(self):
        if self.path == "/.well-known/loom-oi":
            self.reply({"product": "loom-oi", "protocol": "loom-oi-connect.v1",
                        "instance_id": "local-test"})
        elif self.path == "/api/v1/consumer/services" and self.authorized():
            self.reply({"instance_id": "local-test", "services": self.server.catalog})
        else:
            self.reply({}, 403)

    def do_POST(self):
        if self.path.endswith("/chat/completions"):
            return super().do_POST()
        if self.path != "/api/v1/exec" or not self.authorized():
            self.reply({}, 403)
            return
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append(body)
        self.reply({"call_id": "managed-call", "result": {"ok": True}})


class ManagedWorkspaces(unittest.TestCase):
    def test_bootstrap_hotplug_skills_and_revocation(self):
        peer = ThreadingHTTPServer(("127.0.0.1", 0), ManagedPeer)
        self.addCleanup(peer.server_close)
        self.addCleanup(peer.shutdown)
        peer.calls, peer.models, peer.model_gate = [], [], None
        local = managed("local", "r1", "home", skills=False)
        peer.catalog = [local]
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{peer.server_port}"
        env = {
            "LOOM_OI_LOCAL_URL": base,
            "LOOM_OI_LOCAL_INSTANCE_ID": "local-test",
            "LOOM_OI_LOCAL_WORKSPACE_TOKEN": "fixture-workspace-grant",
            "LOOM_OI_LOCAL_OWNER": "qa",
            "LOOM_MODEL_ROUTES": json.dumps({"test": {"base_url": base, "model": "test"}}),
        }
        with Instance(env) as app:
            def wait_for(expected):
                deadline = time.monotonic() + 16
                while True:
                    choices = app.api("GET", "agents/primary/workspaces")
                    got = {p["workspace_ref"]: len(p["actions"]) for p in choices}
                    self.assertEqual(len(got), len(choices))
                    if got == expected:
                        return {p["workspace_ref"]: {"workspace_ref": p["workspace_ref"],
                                                    "instance": p["instance"]} for p in choices}
                    if time.monotonic() >= deadline:
                        self.fail(f"automatic workspace discovery: {got} != {expected}")
                    time.sleep(0.15)

            original = app.api("POST", "agents", {"id": "primary"})
            app.api("POST", "agents", {"id": "other"}, token="other-token")
            home = wait_for({"home": 9})["home"]
            self.assertEqual(app.api("GET", "agents/other/workspaces", token="other-token"), [])
            self.assertFalse(any(t["source"] == "oi" for t in app.api("GET", "agents/primary/tools")))
            with self.assertRaises(HTTPError) as denied:
                app.api("POST", "sessions", {"agent_id": "other", "workspace": home},
                        token="other-token")
            denied.exception.close()
            self.assertEqual(denied.exception.code, 403)

            # No POST refresh, project registration or Agent PATCH is required.
            local = managed("local", "r2", "home")
            peer.catalog = [local, managed("mac", "r3", "one", "two")]
            choices = wait_for({"home": 11, "one": 11, "two": 11})
            self.assertEqual(home, choices["home"])
            self.assertEqual(original, app.api("GET", "agents/primary"))
            selected = app.api("GET", "agents/primary/tools?" + urlencode(choices["one"]))
            direct = [t for t in selected if t["source"] == "oi"]
            self.assertEqual(len(direct), 11)
            self.assertTrue(all(t["direct"] for t in direct))
            self.assertEqual({t["model_name"] for t in direct},
                             set(FILES + SHELL + SKILLS))
            self.assertEqual({t["target"] for t in direct}, {"mac/one"})
            self.assertTrue(all(t["binding"]["member"].endswith("_one") for t in direct))

            sessions = [app.api("POST", "sessions", {"agent_id": "primary",
                                                     "workspace": choices[ref]})["id"]
                        for ref in ("one", "two")]
            for sid, project, request in [
                (sessions[0], "one", ["read_file", {"path": "result.txt"}]),
                (sessions[1], "two", ["code_exec", {"code": "return tools.call('read_file', {})"}]),
            ]:
                rid = app.send(sid, "use " + json.dumps(request))["run_id"]
                run = app.wait(rid)
                self.assertEqual(run["status"], "completed", run.get("error"))
                self.assertEqual(run["workspace"]["managed_revision"], "r3")
                body = peer.calls[-1]
                self.assertEqual(body["workspace"], {"workspace_ref": project, "revision": "r3"})
                self.assertEqual(body["expected_source"]["app"], "files-" + project)
                self.assertEqual(body["action"], "read_file_" + project)

            # Drop the grant while the model is preparing a previously available action.
            entered, release = threading.Event(), threading.Event()
            peer.model_gate = (entered, release)
            try:
                rid = app.send(sessions[0], 'use ["read_file", {}]')["run_id"]
                self.assertTrue(entered.wait(5))
                peer.catalog = [local]
                wait_for({"home": 11})
            finally:
                release.set()
            app.wait(rid)
            self.assertEqual(len(peer.calls), 2)
            self.assertEqual(app.api("GET", f"runs/{rid}/tool-calls")[-1]["status"], "failed")
            app.stop()
            app.start()
            self.assertEqual(wait_for({"home": 11})["home"], home)
