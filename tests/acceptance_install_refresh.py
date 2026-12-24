"""A signed-in OIS, a management OIApp and a model; no local code execution."""

import json
import threading
import time
import unittest
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError

from acceptance_managed_workspaces import ManagedPeer, managed
from harness import Instance

HOST = "canfuu-windows"
CHANNEL = "windows"
MANAGER = "oic-" + HOST
ACTION_NAMES = ["create_session", "open_tab"]
SERVICE = {"name": "browser", "actions": ACTION_NAMES}
GITHUB = "https://github.com/"
PLAN = {
    "plan_id": "p1",
    "host": HOST,
    "channel": CHANNEL,
    "packages": [{"name": "browser", "version": "1.0.0", "sha256": "a" * 64}],
    "instances": [{"name": "browser", "package": "browser", "service": SERVICE}],
}
PLAN_REQUEST = """return tools.call('oic_plan_install',{
  source='https://example.test/browser.zip',sha256='%s',
  instance={name='browser'}, service={name='browser',actions={'create_session','open_tab'}}
})""" % ("a" * 64)
INSTALL = "return tools.call('oic_install_app',{plan_id='p1'})"
BROWSE = """local cs=tools.call('browser_create_session',{})
return tools.call('browser_open_tab',{session_id=cs.structuredContent.session_id,url='https://github.com/'})"""


def service(name, app, actions):
    return {
        "id": name,
        "host_id": HOST,
        "channel": CHANNEL,
        "actions": [
            {
                "name": action,
                "inputSchema": {"type": "object"},
                "source": {"channel": CHANNEL, "app": app, "action": action},
            }
            for action in actions
        ],
    }


def script(code):
    return ("code_exec", {"code": code})


class InstallPeer(ManagedPeer):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path.endswith("/chat/completions"):
            index = len(self.server.models)
            self.server.models.append(body)
            message = {"role": "assistant"}
            if index < len(self.server.steps):
                step = self.server.steps[index]
                name, args = step() if callable(step) else step
                message["tool_calls"] = [
                    {
                        "id": f"step-{index}",
                        "type": "function",
                        "function": {"name": name, "arguments": json.dumps(args)},
                    }
                ]
                reason = "tool_calls"
            else:
                reason = "stop"
                message["content"] = "done"
            self.reply({"choices": [{"message": message, "finish_reason": reason}]})
            return
        if self.path != "/api/v1/exec" or not self.authorized():
            return self.reply({}, 403)
        self.server.calls.append(body)
        if body["action"] == "plan_install":
            result = PLAN
        elif body["action"] == "install_app":
            result = {
                **PLAN,
                "installed": True,
                "instances": [
                    dict(i, ready=True, registered=True) for i in PLAN["instances"]
                ],
            }
            self.server.catalog.append(
                service(
                    "browser",
                    self.server.browser_source,
                    ACTION_NAMES + ["delete_profile"],
                )
            )
        elif body["action"] == "create_session":
            result = {"session_id": "temporary-browser-session"}
        elif body["action"] == "open_tab":
            result = {"url": GITHUB, "tab_id": "tab-1"}
        elif body["action"] in ("read_file_home", "read_file_other"):
            result = {"text": body["action"]}
        else:
            return self.reply({}, 422)
        self.reply({"call_id": f"oi-{len(self.server.calls)}", "result": result})


class InstallRefresh(unittest.TestCase):
    def setUp(self):
        peer = self.peer = ThreadingHTTPServer(("127.0.0.1", 0), InstallPeer)
        self.addCleanup(peer.server_close)
        self.addCleanup(peer.shutdown)
        peer.calls, peer.models, peer.browser_source = [], [], "browser"
        peer.steps = [
            script(PLAN_REQUEST),
            script(INSTALL),
            ("refresh_context", {}),
            ("search_tools", {"query": "browser"}),
            script(BROWSE),
        ]
        manager = service(MANAGER, "oic", ["plan_install", "install_app"])
        manager["metadata"] = {"capabilities": ["loom.oic.v1"]}
        peer.catalog = [managed("local", "r1", "home"), manager]
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{peer.server_port}"
        self.app = self.enterContext(
            Instance(
                {
                    "LOOM_OI_LOCAL_URL": base,
                    "LOOM_OI_LOCAL_INSTANCE_ID": "local-test",
                    "LOOM_OI_LOCAL_WORKSPACE_TOKEN": "fixture-workspace-grant",
                    "LOOM_OI_LOCAL_OWNER": "qa",
                    "LOOM_MODEL_ROUTES": json.dumps(
                        {"test": {"base_url": base, "model": "test"}}
                    ),
                }
            )
        )
        app = self.app
        app.api("POST", "agents", {"id": "primary"})
        deadline = time.monotonic() + 12
        while not (projects := app.api("GET", "agents/primary/workspaces")):
            self.assertLess(time.monotonic(), deadline, "missing local OIS")
            time.sleep(0.1)
        self.instance = projects[0]["instance"]
        self.manager = f"{self.instance}.{MANAGER}"
        self.browser = f"{self.instance}.browser"
        app.api(
            "PATCH",
            "agents/primary",
            {
                "grants": {"toolsets": [self.manager]},
                "tools": [{"toolset": self.manager}],
                "default_services": [],
            },
            "admin-token",
        )
        self.other = app.api("POST", "sessions", {"agent_id": "primary"})["id"]
        self.sid = app.api(
            "POST", "sessions", {"agent_id": "primary", "services": [self.manager]}
        )["id"]

    def review(self, allow=True, change=None):
        app = self.app
        rid = app.send(self.sid, "install Browser")["run_id"]
        run = app.wait(rid, ("waiting", "failed", "completed"), timeout=15)
        calls = app.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual(
            run["status"],
            "waiting",
            [(c["tool_id"], c["status"], c.get("error")) for c in calls],
        )
        pending = next(c for c in calls if c["status"] == "awaiting_approval")
        review = pending["install_review"]
        self.assertEqual(review["session_id"], self.sid)
        self.assertEqual(review["instances"], PLAN["instances"])
        self.assertEqual(review["host"], HOST)
        self.assertTrue(review["needs_admin"])
        self.assertEqual([req["action"] for req in self.peer.calls], ["plan_install"])
        path = f"tool-calls/{pending['id']}/approval"
        args = {"allow": allow, "arguments": pending["arguments"]}
        with self.assertRaises(HTTPError) as denied:
            app.api("POST", path, args, "approve-token", "ordinary-approval")
        denied.exception.close()
        self.assertEqual(denied.exception.code, 403)
        if change:
            change()
        app.api("POST", path, args, "admin-token", "allow-plan")
        run = app.wait(rid, timeout=15)
        self.assertEqual(run["status"], "completed", run.get("error"))
        return run, app.api("GET", f"runs/{rid}/tool-calls")

    def test_install_approved_session_only_then_refresh_in_same_run(self):
        run, calls = self.review()
        self.assertEqual(
            [req["action"] for req in self.peer.calls],
            ["plan_install", "install_app", "create_session", "open_tab"],
            [
                (
                    c["tool_id"],
                    c["status"],
                    c.get("error"),
                    c.get("install_access"),
                    c.get("result")
                    if c["tool_id"] in ("refresh_context", "search_tools")
                    else None,
                )
                for c in calls
            ],
        )
        self.assertEqual(
            self.peer.calls[-1]["arguments"],
            {"session_id": "temporary-browser-session", "url": GITHUB},
        )
        self.assertIn("tab-1", self.peer.models[-1]["messages"][-1]["content"])
        self.assertGreater(run["tool_directory_revision"], 0)
        installed = next(c for c in calls if c["tool_id"].endswith(".install_app"))
        self.assertEqual(installed["install_access"]["next"], "refresh_context")
        self.assertTrue(
            all(m["tools"] == self.peer.models[0]["tools"] for m in self.peer.models)
        )
        self.assertNotIn("browser_open_tab", str(self.peer.models[-1]["tools"]))
        self.assertIn(
            "browser_open_tab", self.peer.models[-2]["messages"][-1]["content"]
        )
        a = self.app.api("GET", "agents/primary")
        self.assertEqual(
            set(a["grants"]["tools"]), {self.browser + "." + k for k in ACTION_NAMES}
        )
        self.assertEqual(a["default_services"], [])
        self.assertEqual(self.app.api("GET", "sessions/" + self.other)["services"], [])
        self.assertIn(
            self.browser, self.app.api("GET", "sessions/" + self.sid)["services"]
        )

    def test_first_and_last_oi_selection_keep_native_schemas_and_search(self):
        def select(services):
            self.app.api("PATCH", "sessions/" + self.other, {"services": services})
            return "refresh_context", {"scopes": ["tools"]}

        find = ("search_tools", {"query": "plan_install"})
        self.peer.steps = [
            find, lambda: select([self.manager]), find, lambda: select([]), find
        ]
        rid = self.app.send(self.other, "refresh the first selected service")["run_id"]
        run = self.app.wait(rid, timeout=15)
        self.assertEqual(run["status"], "completed", run.get("error"))
        before, refresh, after, remove, empty = self.app.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual(before["result"]["items"], [])
        self.assertEqual(refresh["status"], "completed", refresh.get("error"))
        self.assertEqual(after["result"]["items"][0]["name"], "oic_plan_install")
        self.assertEqual(after["result"]["items"][0]["parameters"]["properties"]["target"]["enum"],
                         [HOST + "/oic"])
        self.assertEqual(remove["status"], "completed", remove.get("error"))
        self.assertEqual(empty["result"]["items"], [])
        self.assertEqual(run["tool_directory_revision"], 2)
        initial = self.peer.models[0]["tools"]
        names = {t["function"]["name"] for t in initial}
        self.assertTrue({"refresh_context", "search_tools"} <= names)
        self.assertNotIn("refresh_tools", names)
        # Selecting OI adds a Code Mode note about structured results.
        # The native tool list and all input schemas must stay unchanged.
        self.assertEqual(self.peer.models[-1]["tools"], initial)
        for model in self.peer.models:
            actual = model["tools"]
            self.assertEqual({t["function"]["name"] for t in actual}, names)
            for current, original in zip(actual, initial, strict=True):
                if current["function"]["name"] == "code_exec":
                    self.assertEqual(current["function"]["parameters"], original["function"]["parameters"])
                else:
                    self.assertEqual(current, original)

    def test_reselect_workspace_preserves_only_still_authorized_direct_tools(self):
        home = {"instance": self.instance, "workspace_ref": "home"}
        sid = self.app.api(
            "POST", "sessions", {"agent_id": "primary", "workspace": home}
        )["id"]
        read = ("read_file", {"path": "file.txt"})

        def select(workspaces):
            self.app.api("PATCH", "sessions/" + sid, {"workspaces": workspaces})
            return "refresh_context", {"scopes": ["tools"]}

        def restrict():
            self.app.api(
                "PATCH", "agents/primary", {"workspace_code_mode_only": True}, "admin-token"
            )
            return read

        self.peer.steps = [
            lambda: select([]), read,
            lambda: select([home]), read,
            restrict,  # Enforce live revocation even before the next refresh.
            lambda: select([]), lambda: select([home]), read,
            ("search_tools", {"query": "read_file"}),
        ]
        rid = self.app.send(sid, "reselect the workspace")["run_id"]
        run = self.app.wait(rid, timeout=45)
        self.assertEqual(run["status"], "completed", run.get("error"))
        calls = self.app.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual(
            [c["status"] for c in calls],
            [
                "completed", "failed", "completed", "completed", "failed",
                "completed", "completed", "failed", "completed",
            ],
            [(c["tool_id"], c.get("error")) for c in calls],
        )
        self.assertEqual([c["action"] for c in self.peer.calls], ["read_file_home"])
        self.assertFalse(calls[-1]["result"]["items"][0]["direct"])
        initial = self.peer.models[0]["tools"]
        self.assertIn("read_file", {t["function"]["name"] for t in initial})
        offered = [{t["function"]["name"] for t in m["tools"]} for m in self.peer.models]
        self.assertNotIn("read_file", offered[1])
        self.assertIn("read_file", offered[3])
        self.assertNotIn("read_file", offered[-1])

    def test_refresh_adds_a_direct_target_and_prevents_implicit_retargeting(self):
        self.peer.catalog.append(managed("desk", "r1", "other"))
        self.app.api("POST", f"plugins/{self.instance}/refresh", {}, "admin-token")
        home = {"instance": self.instance, "workspace_ref": "home"}
        other = {"instance": self.instance, "workspace_ref": "other"}
        sid = self.app.api("POST", "sessions", {"agent_id": "primary", "workspace": home})["id"]

        def select(choices):
            self.app.api("PATCH", "sessions/" + sid, {"workspaces": choices})
            return "refresh_context", {"scopes": ["tools"]}

        self.peer.steps = [
            ("read_file", {"path": "x"}),
            lambda: select([home, other]),
            ("read_file", {"path": "x"}),
            ("read_file", {"path": "x", "target": "desk/other"}),
            lambda: select([other]),
            ("read_file", {"path": "x"}),
            ("read_file", {"path": "x", "target": "local/home"}),
            ("read_file", {"path": "x", "target": "desk/other"}),
        ]
        rid = self.app.send(sid, "refresh targets")["run_id"]
        run = self.app.wait(rid, timeout=25)
        self.assertEqual(run["status"], "completed", run.get("error"))
        calls = self.app.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual([c["status"] for c in calls], [
            "completed", "completed", "failed", "completed",
            "completed", "failed", "failed", "completed",
        ])
        self.assertEqual([c["action"] for c in self.peer.calls],
                         ["read_file_home", "read_file_other", "read_file_other"])
        self.assertTrue(all(c["arguments"] == {"path": "x"} for c in self.peer.calls))
        for round_index, targets in [(2, ["desk/other", "local/home"]), (5, ["desk/other"])]:
            schemas = [f["function"]["parameters"] for f in self.peer.models[round_index]["tools"]
                       if f["function"]["name"] == "read_file"]
            self.assertEqual(len(schemas), 1)
            self.assertEqual(schemas[0]["properties"]["target"]["enum"], targets)
            self.assertIn("target", schemas[0]["required"])

    def test_pre_authorized_install_does_not_expand_user_access(self):
        self.peer.steps[2] = ("refresh_context", {"scopes": ["tools"]})
        grants = {
            "toolsets": [self.manager],
            "tools": [self.browser + "." + k for k in ACTION_NAMES],
        }
        self.app.api("PATCH", "agents/primary", {"grants": grants}, "admin-token")
        rid = self.app.send(self.sid, "install Browser")["run_id"]
        run = self.app.wait(rid, ("waiting", "failed", "completed"), timeout=15)
        self.assertEqual(run["status"], "completed", run.get("error"))
        calls = self.app.api("GET", f"runs/{rid}/tool-calls")
        refresh = next(c for c in calls if c["tool_id"] == "refresh_context")
        self.assertEqual(refresh["result"]["scopes"], ["tools"])
        self.assertEqual(
            [r["action"] for r in self.peer.calls],
            ["plan_install", "install_app", "create_session", "open_tab"],
        )
        self.assertEqual(self.app.api("GET", "sessions/" + self.other)["services"], [])
        self.assertEqual(self.app.api("GET", "agents/primary")["grants"], grants)

    def test_changed_agent_invalidates_old_approval(self):
        self.review(
            change=lambda: self.app.api(
                "PATCH", "agents/primary", {"name": "Reconfigured"}, "admin-token"
            )
        )
        self.assertEqual([r["action"] for r in self.peer.calls], ["plan_install"])
        self.assertNotIn(
            self.browser, self.app.api("GET", "sessions/" + self.sid)["services"]
        )

    def test_substituted_instance_never_activated(self):
        self.peer.browser_source = "other-instance"
        _, calls = self.review()
        install = next(c for c in calls if c["tool_id"].endswith(".install_app"))
        self.assertEqual(install["install_access"]["state"], "not_selected")
        self.assertNotIn(
            self.browser, self.app.api("GET", "sessions/" + self.sid)["services"]
        )
        self.assertEqual(
            [req["action"] for req in self.peer.calls], ["plan_install", "install_app"]
        )

    def test_deny_never_installs(self):
        self.review(allow=False)
        self.assertEqual([req["action"] for req in self.peer.calls], ["plan_install"])
        self.assertNotIn(
            self.browser, self.app.api("GET", "sessions/" + self.sid)["services"]
        )


if __name__ == "__main__":
    unittest.main()
