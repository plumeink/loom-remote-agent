"""Verify OI discovery, workspace tool exposure, dispatch and image receipts."""

import base64
import json
import random
import struct
import threading
import time
import unittest
import zlib
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError

from harness import Instance


SELF = {"self_get", "self_capabilities", "self_history", "context_preview"}
FILES = ["list_directory", "find_files", "search_content", "read_file",
         "write_file", "edit_file", "view_image"]
SHELL = ["exec_command", "write_stdin"]
SKILLS = ["list_skills", "read_skill"]


def source(name, service=None):
    app = "shell" if name in SHELL else "skills" if name in SKILLS else "filesystem"
    if service in ("project-one", "project-two"):
        app = f"{app}-{service}"
    return {"channel": "host-a", "app": app,
            "action": "view_image" if name == "view_on_a" else name}


def screenshot():
    # A real, poorly compressible PNG exercises the default textual context budget.
    def chunk(kind, data):
        return (
            struct.pack(">I", len(data))
            + kind
            + data
            + struct.pack(">I", zlib.crc32(kind + data))
        )

    rng = random.Random(42)
    pixels = b"".join(b"\0" + rng.randbytes(960) for _ in range(260))
    header = struct.pack(">IIBBBBB", 320, 260, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(pixels))
        + chunk(b"IEND", b"")
    )


class OiPeer(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, obj, status=200):
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(obj).encode())

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path.endswith("/chat/completions"):
            self.server.models.append(req)
            last = req["messages"][-1]
            if self.server.model_gate and last["role"] == "user":
                entered, release = self.server.model_gate
                self.server.model_gate = None
                entered.set()
                release.wait(10)
            function = None
            if last["role"] == "user" and isinstance(last["content"], str):
                if last["content"] == "Read the image format via Lua":
                    name, args = "code_exec", {"code": "return tools.call('filesystem_view_on_a', {}).content[1].mimeType"}
                elif last["content"].startswith("use "):
                    name, args = json.loads(last["content"][4:])
                else:
                    name, args = "search_tools", {"query": "filesystem_view_on_a"}
                function = {"name": name, "arguments": json.dumps(args)}
            elif last["role"] == "tool":
                found = json.loads(last["content"])
                if isinstance(found, dict) and found.get("items"):
                    name = found["items"][0]["name"]
                    function = {"name": "code_exec", "arguments": json.dumps(
                        {"code": f"return tools.call('{name}', {{}})"})}
            if function:
                msg = {
                    "role": "assistant",
                    "tool_calls": [
                        {
                            "type": "function",
                            "id": "tc-" + function["name"],
                            "function": function,
                        }
                    ],
                }
                self.reply(
                    {"choices": [{"message": msg, "finish_reason": "tool_calls"}]}
                )
            else:
                self.reply(
                    {
                        "choices": [
                            {
                                "message": {"role": "assistant", "content": "seen"},
                                "finish_reason": "stop",
                            }
                        ]
                    }
                )
            return
        sid = self.path.split("/")[-1]
        token = self.server.required_tokens.get(sid, "consumer")
        if self.headers.get("Authorization") != "Bearer " + token:
            self.reply({}, 403)
            return
        method = req["method"]
        if method == "notifications/initialized":
            self.reply({}, 202)
            return
        if method == "initialize":
            result = {
                "protocolVersion": req["params"]["protocolVersion"],
                "capabilities": {"tools": {}},
            }
        elif method == "tools/list":
            if sid not in self.server.services:
                self.reply({}, 404)
                return
            if self.server.fail_list == sid and req["params"].get("cursor"):
                self.reply({}, 503)
                return
            result = {
                "tools": [
                    {"name": n, "inputSchema": {"type": "object"}}
                    for n in self.server.services[sid]
                ]
            }
            if self.server.fail_list == sid:
                result["tools"] = result["tools"][:1]
                result["nextCursor"] = "next"
        elif method == "tools/call" and sid == "catalog":
            if self.server.fail_directory:
                self.reply({}, 503)
                return
            items = [
                {
                    "id": s,
                    "publish": {"mcp": True},
                    "actions": [{"name": n, "source": source(n, s)} for n in names],
                }
                for s, names in self.server.services.items()
            ]
            result = {"content": [], "structuredContent": {"items": items}}
            if (
                self.server.hold_directory
                and not self.server.snapshot_captured.is_set()
            ):
                self.server.snapshot_captured.set()
                self.server.release_snapshot.wait(8)
        else:
            self.server.calls.append(req["params"])
            if sid in ("project-one", "project-two"):
                result = {"content": [], "structuredContent": {"project": sid, "action": req["params"]["name"]},
                          "_meta": {"call_id": "oi-" + sid}}
                self.reply({"jsonrpc": "2.0", "id": req["id"], "result": result})
                return
            result = self.server.tool_error or {
                "content": [
                    {
                        "type": "image",
                        "mimeType": "image/png",
                        "data": self.server.image,
                    }
                ],
                "_meta": {"call_id": "oi-42"},
            }
        self.reply({"jsonrpc": "2.0", "id": req["id"], "result": result})


class NativeOiPeer(OiPeer):
    def do_GET(self):
        if self.path != "/api/v1/consumer/services":
            self.reply({}, 404)
            return
        if self.headers.get("Loom-Expected-Instance") != "ois-native":
            self.reply({}, 409)
            return
        self.reply({"services": [
            {"id": key, "actions": [{"name": name, "inputSchema": {"type": "object"},
                                     "source": source(name, key)} for name in names]}
            for key, names in self.server.services.items()
        ], "requires_pairing": False})

    def do_POST(self):
        if self.path.endswith("/chat/completions"):
            super().do_POST()
            return
        if self.path != "/api/v1/exec":
            self.reply({}, 404)
            return
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append((self.headers.get("Loom-Expected-Instance"), body))
        if self.server.tool_error:
            self.reply(self.server.tool_error, 409)
            return
        self.reply({"call_id": "http-42", "result_format": "content.v1", "result": {
            "content": [{"type": "image", "mimeType": "image/png", "data": self.server.image}],
            "structuredContent": {"kind": "preview"},
        }})


class InternalTools(unittest.TestCase):
    def start_peer(self, handler=OiPeer):
        peer = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.addCleanup(peer.server_close)
        self.addCleanup(peer.shutdown)
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        peer.services = {"workbench": ["view_on_a"], "other": ["other_tool"]}
        peer.required_tokens = {"catalog": "directory"}
        peer.models, peer.calls = [], []
        peer.model_gate = None
        peer.fail_list, peer.fail_directory = None, False
        peer.tool_error = None
        peer.hold_directory = False
        peer.snapshot_captured, peer.release_snapshot = (
            threading.Event(),
            threading.Event(),
        )
        peer.image = base64.b64encode(screenshot()).decode()
        base = f"http://127.0.0.1:{peer.server_port}"
        env = {
            "LOOM_MCP_CREDENTIAL_DIRECTORY": "directory",
            "LOOM_MCP_CREDENTIAL_CONSUMER": "consumer",
            "LOOM_MCP_CREDENTIAL_PRIVATE": "other-consumer",
            "LOOM_MODEL_ROUTES": json.dumps(
                {"vision": {"base_url": base, "model": "fixture", "images": True}}
            ),
        }
        return peer, base, env

    def test_http_catalog_and_dispatch_keep_source_and_receipt_without_mcp(self):
        peer, base, env = self.start_peer(NativeOiPeer)
        with Instance(env) as app:
            admin = lambda method, path, body=None: app.api(method, path, body, token="admin-token")
            admin("POST", "plugins", {"id": "office", "enabled": True, "package": "internal-tools", "version": "1.0.0"})
            admin("PATCH", "settings/office", {"base_url": base, "transport": "oi-http",
                  "ois_instance_id": "ois-native", "refresh_interval_secs": 300})
            deadline = time.monotonic() + 10
            while not admin("GET", "plugins/office/discovery")["healthy"]:
                if time.monotonic() > deadline:
                    self.fail("native OI service discovery did not finish")
                time.sleep(0.08)
            ts = "office.workbench"
            admin("POST", "agents", {"id": "native", "tools": [{"toolset": ts}], "grants": {"toolsets": [ts]}})
            def invoke():
                sid = app.api("POST", "sessions", {"agent_id": "native"})["id"]
                rid = app.send(sid, "Read the image")["run_id"]
                self.assertEqual(app.wait(rid)["status"], "completed")
                return app.api("GET", f"runs/{rid}/tool-calls")[-1]
            call = invoke()
            self.assertEqual(peer.calls, [("ois-native", {"service": "workbench", "action": "view_on_a",
                             "arguments": {}, "expected_source": source("view_on_a")})])
            self.assertEqual(call["binding"]["transport"], "http")
            self.assertEqual(call["oi_call_id"], "http-42")
            self.assertEqual(call["result"]["content"][0]["data"], peer.image)
            peer.tool_error = {"call_id": "http-error", "error": {"code": "BINDING_CHANGED", "message": "source changed"}}
            failed = invoke()
            self.assertEqual((failed["status"], failed["oi_call_id"]), ("failed", "http-error"))
            peer.tool_error = {"call_id": "uncertain-42", "error": {"code": "CALL_RESULT_UNKNOWN",
                               "message": "worker disconnected after accepting call"}}
            sid = app.api("POST", "sessions", {"agent_id": "native"})["id"]
            rid = app.send(sid, "Read the image")["run_id"]
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                calls = app.api("GET", f"runs/{rid}/tool-calls")
                if any(c.get("oi_call_id") == "uncertain-42" and c["status"] == "unknown" for c in calls):
                    break
                time.sleep(0.08)
            else:
                self.fail("unknown HTTP outcome was recorded as terminal or lost its OI call ID")
            self.assertEqual(len(peer.calls), 3)

    def test_one_agent_two_workspaces_and_an_ordinary_service(self):
        peer, base, env = self.start_peer()
        actions = FILES + SHELL + SKILLS
        peer.services = {service: actions for service in ("project-one", "project-two")}
        peer.services["docs"] = ["lookup"]
        profiles = [
            {"instance": "office", "workspace_ref": project}
            for project in ("one", "two")
        ]
        with Instance(env) as app:
            def admin(method, path, body=None):
                return app.api(method, path, body, token="admin-token")

            admin("POST", "plugins", {"id": "office", "package": "internal-tools",
                                      "version": "1.0.0", "enabled": True})
            settings = {
                "base_url": base, "catalog_service": "catalog",
                "catalog_credential_ref": "directory", "consumer_credential_ref": "consumer",
                "refresh_interval_secs": 300,
                "workspaces": [{"workspace_ref": p["workspace_ref"],
                                "service": "project-" + p["workspace_ref"],
                                "host": "mac", "channel": "host-a"}
                               for p in profiles],
            }
            admin("PATCH", "settings/office", settings)
            deadline = time.monotonic() + 10
            while not admin("GET", "plugins/office/discovery")["healthy"]:
                if time.monotonic() >= deadline:
                    self.fail("workspace fixture discovery timed out")
                time.sleep(0.08)
            sets = ["office." + sid for sid in peer.services]
            admin("POST", "agents", {"id": "both", "tools": [{"toolset": s} for s in sets],
                                     "grants": {"toolsets": sets}})
            options = app.api("GET", "agents/both/workspaces")
            self.assertEqual({o["workspace_ref"] for o in options}, {"one", "two"})
            sessions = [app.api("POST", "sessions", {"agent_id": "both", "workspace": p})["id"]
                        for p in profiles]

            def invoke(session, name, arguments):
                rid = app.send(session, "use " + json.dumps([name, arguments]))["run_id"]
                completed = app.wait(rid)
                self.assertEqual(completed["status"], "completed", completed.get("error"))
                return app.api("GET", "runs/" + rid + "/tool-calls")

            def assert_project(calls, expected):
                call = calls[-1]
                self.assertEqual(call["status"], "completed", call.get("error"))
                self.assertEqual(call["result"]["structuredContent"]["project"], expected)
                self.assertEqual(call["binding"]["service"], expected)
                self.assertEqual(call["oi_call_id"], "oi-" + expected)

            assert_project(invoke(sessions[0], "exec_command", {"cmd": "pwd"}), "project-one")
            self.assertEqual(
                {tool["function"]["name"] for tool in peer.models[0]["tools"]},
                set(actions) | SELF | {"search_tools", "refresh_context", "code_exec"},
            )
            self.assertNotIn("filesystem_lookup", json.dumps(peer.models[0]["tools"]))

            def workspace_hint(request):
                return next(m["content"] for m in request["messages"]
                            if m["role"] == "system" and "Environment" in m["content"])

            self.assertIn("mac/one", workspace_hint(peer.models[0]))
            second_start = len(peer.models)
            assert_project(invoke(sessions[1], "code_exec", {
                "code": "return tools.call('read_file', {path='result.txt'})",
            }), "project-two")
            def schemas(req):
                return {t["function"]["name"]: t["function"]["parameters"] for t in req["tools"]}
            first, second = schemas(peer.models[0]), schemas(peer.models[second_start])
            self.assertEqual(set(first), set(second))
            self.assertEqual(first["read_file"]["properties"]["target"]["enum"], ["mac/one"])
            self.assertEqual(second["read_file"]["properties"]["target"]["enum"], ["mac/two"])
            self.assertIn("mac/two", workspace_hint(peer.models[second_start]))
            assert_project(invoke(sessions[0], "list_skills", {}), "project-one")

            denied, = invoke(sessions[1], "filesystem_lookup", {})
            self.assertEqual(denied["status"], "failed")
            before = len(peer.calls)
            found, program, child = invoke(sessions[1], "search_tools", {"query": "filesystem_lookup"})
            self.assertEqual(found["result"]["items"][0]["name"], "filesystem_lookup")
            self.assertNotIn("office.docs.lookup", str(found["result"]))
            self.assertEqual(child["parent_id"], program["id"])
            self.assertEqual(child["tool_id"], "office.docs.lookup")
            self.assertEqual(len(peer.calls), before + 1)
            self.assertEqual(peer.calls[-1]["name"], "lookup")
            entered, release = threading.Event(), threading.Event()
            peer.model_gate = (entered, release)
            with ThreadPoolExecutor(max_workers=1) as pool:
                active = pool.submit(invoke, sessions[0], "read_file", {"path": "result.txt"})
                try:
                    self.assertTrue(entered.wait(8), "first workspace model call was not reached")
                    app.api("PATCH", "sessions/" + sessions[0], {"workspace": profiles[1]})
                finally:
                    release.set()
                assert_project(active.result(timeout=15), "project-one")
            assert_project(invoke(sessions[0], "read_file", {"path": "result.txt"}), "project-two")

    def test_service_grants_sync_calls_and_native_images(self):
        peer, base, env = self.start_peer()
        with Instance(env) as app:

            def admin(method, path, body=None):
                return app.api(method, path, body, token="admin-token")

            def refresh():
                return admin("POST", "plugins/office/refresh", {})

            def wait_until_ready():
                until = time.monotonic() + 10
                while not admin("GET", "plugins/office/discovery")["healthy"]:
                    if time.monotonic() > until:
                        self.fail("automatic Service discovery did not finish")
                    time.sleep(0.08)

            admin(
                "POST",
                "plugins",
                {
                    "id": "office",
                    "enabled": True,
                    "package": "internal-tools",
                    "version": "1.0.0",
                },
            )
            admin(
                "PATCH",
                "settings/office",
                {
                    "base_url": base,
                    "catalog_service": "catalog",
                    "catalog_credential_ref": "directory",
                    "consumer_credential_ref": "consumer",
                    "refresh_interval_secs": 300,
                },
            )
            wait_until_ready()
            peer.required_tokens["other"] = "other-consumer"
            restricted = {s["id"]: s for s in refresh()["services"]}
            self.assertFalse(restricted["office.other"]["ready"])
            self.assertIn("403", restricted["office.other"]["error"])
            self.assertTrue(restricted["office.workbench"]["ready"])
            admin(
                "PATCH",
                "settings/office",
                {"service_credentials": {"other": "private"}},
            )
            wait_until_ready()
            set_id = "office.workbench"
            binding = [{"toolset": set_id}]
            for agent, grants in [
                ("whole", {"toolsets": [set_id]}),
                ("single", {"tools": [set_id + ".view_on_a"]}),
            ]:
                admin(
                    "POST", "agents", {"id": agent, "tools": binding, "grants": grants}
                )

            # A rejected selection must neither create an Agent nor overwrite
            # an existing one. Member-level grants remain narrower than a set.
            with self.assertRaises(HTTPError) as denied:
                admin("POST", "agents", {"id": "none", "tools": binding, "grants": {}})
            with denied.exception as error:
                self.assertEqual(error.code, 400)
                self.assertIn(set_id, json.load(error)["error"])
            unbound = admin("POST", "agents", {"id": "none", "tools": [], "grants": {}})
            with self.assertRaises(HTTPError) as denied:
                app.api("PATCH", "agents/none", {"tools": binding})
            with denied.exception as error:
                self.assertEqual(error.code, 400)
                self.assertIn(set_id, json.load(error)["error"])
            self.assertEqual(app.api("GET", "agents/none"), unbound)

            def names(agent):
                return [
                    t["model_name"]
                    for t in app.api("GET", "agents/" + agent + "/tools") if t["source"] == "oi"
                ]

            self.assertEqual(names("none"), [])
            peer.services["workbench"].append("new_tool")
            refresh()
            self.assertEqual(names("none"), [])
            self.assertEqual(names("single"), ["filesystem_view_on_a"])
            self.assertEqual(names("whole"), ["filesystem_new_tool", "filesystem_view_on_a"])
            sid = app.api("POST", "sessions", {"agent_id": "whole"})["id"]
            rid = app.send(sid, "Read the image")["run_id"]
            run = app.wait(rid)
            self.assertEqual(
                run["status"], "completed", run.get("error") or run.get("stop_reason")
            )
            search, program, call = app.api("GET", "runs/" + rid + "/tool-calls")
            self.assertEqual(search["tool_id"], "search_tools")
            self.assertEqual(search["result"]["items"][0]["name"], "filesystem_view_on_a")
            self.assertEqual((program["tool_id"], call["parent_id"]), ("code_exec", program["id"]))
            self.assertEqual(call["tool_id"], set_id + ".view_on_a")
            self.assertEqual(call["oi_call_id"], "oi-42")
            self.assertEqual(call["binding"]["source"], source("view_on_a"))
            self.assertEqual(
                peer.calls[0]["_meta"]["loom.expected_source"], source("view_on_a")
            )
            self.assertEqual(call["result"]["content"][0]["data"], peer.image)
            first, after_search, second = peer.models
            self.assertEqual({t["function"]["name"] for t in first["tools"]}, SELF | {"search_tools", "refresh_context", "code_exec"})
            self.assertNotIn("view_on_a", json.dumps(first["tools"]))
            self.assertEqual(first["tools"], after_search["tools"])
            self.assertEqual(second["messages"][-2]["tool_call_id"], "tc-code_exec")
            self.assertNotIn(peer.image[:80], second["messages"][-2]["content"])
            self.assertEqual(
                second["messages"][-1]["content"][-1]["image_url"]["url"],
                "data:image/png;base64," + peer.image,
            )

            sid = app.api("POST", "sessions", {"agent_id": "whole"})["id"]
            via_lua = app.send(sid, "Read the image format via Lua")["run_id"]
            self.assertEqual(app.wait(via_lua)["status"], "completed")
            outer, child = app.api("GET", f"runs/{via_lua}/tool-calls")
            self.assertEqual((outer["tool_id"], outer["result"]), ("code_exec", "image/png"))
            self.assertEqual(child["parent_id"], outer["id"])
            self.assertEqual(child["entry"], "program")
            self.assertEqual(child["tool_id"], call["tool_id"])
            self.assertEqual(child["binding"], call["binding"])
            self.assertEqual(child["oi_call_id"], "oi-42")
            self.assertEqual(len(peer.calls), 2)

            peer.tool_error = {
                "isError": True,
                "content": [{"type": "text", "text": "image file missing"}],
                "structuredContent": {"error": {"code": "FILE_NOT_FOUND"}},
                "_meta": {"call_id": "oi-43"},
            }
            sid = app.api("POST", "sessions", {"agent_id": "whole"})["id"]
            failed_run = app.send(sid, "Read the missing image")["run_id"]
            app.wait(failed_run)
            failed = next(c for c in app.api("GET", "runs/" + failed_run + "/tool-calls")
                          if c["tool_id"] == set_id + ".view_on_a")
            self.assertEqual(
                (failed["status"], failed["oi_call_id"]), ("failed", "oi-43")
            )
            self.assertEqual(failed["result"], peer.tool_error)

            peer.services["other"].append("view_on_a")
            refresh()
            admin("PATCH", "agents/whole", {
                "tools": binding + [{"toolset": "office.other"}],
                "grants": {"toolsets": [set_id, "office.other"]},
            })
            self.assertEqual(names("whole").count("filesystem_view_on_a"), 2)
            routes = {t["target"] for t in app.api("GET", "agents/whole/tools")
                      if t.get("model_name") == "filesystem_view_on_a"}
            self.assertEqual(routes, {"workbench", "other"})
            admin("PATCH", "agents/whole", {"tools": binding, "grants": {"toolsets": [set_id]}})
            peer.fail_list = "workbench"
            status = refresh()
            cached = next(s for s in status["services"] if s["id"] == set_id)
            self.assertFalse(cached["ready"])
            self.assertEqual(len(cached["members"]), 2)
            self.assertEqual(names("whole"), [])
            peer.fail_list, peer.fail_directory = None, True
            self.assertFalse(refresh()["healthy"])
            peer.fail_directory = False
            peer.hold_directory = True
            with ThreadPoolExecutor(max_workers=1) as executor:
                stale = executor.submit(refresh)
                try:
                    self.assertTrue(peer.snapshot_captured.wait(3))
                    del peer.services["workbench"]
                    self.assertEqual(
                        [s["id"] for s in refresh()["services"]], ["office.other"]
                    )
                finally:
                    peer.release_snapshot.set()
                with self.assertRaises(HTTPError) as superseded:
                    stale.result(timeout=5)
                self.assertEqual(superseded.exception.code, 409)
                superseded.exception.close()
            self.assertEqual(
                [s["id"] for s in admin("GET", "plugins/office/discovery")["services"]],
                ["office.other"],
            )
            self.assertEqual(names("whole"), [])
