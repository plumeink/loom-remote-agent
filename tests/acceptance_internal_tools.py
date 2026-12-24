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


FILES = ["list_directory", "find_files", "search_content", "read_file",
         "write_file", "edit_file", "view_image"]
SHELL = ["exec_command", "write_stdin"]
SKILLS = ["list_skills", "read_skill"]


def source(name, instance=None):
    if instance == "docs":
        app = "docs"
    else:
        app = "shell" if name in SHELL else "skills" if name in SKILLS else "filesystem"
        if instance in ("project-one", "project-two"):
            app = f"{app}-{instance}"
    return {"channel": "host-a", "app": app, "action": name}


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
                if last["content"].startswith("use "):
                    name, args = json.loads(last["content"][4:])
                else:
                    name, args = "view_image", {}
                function = {"name": name, "arguments": json.dumps(args)}
            elif last["role"] == "tool":
                found = json.loads(last["content"])
                if isinstance(found, dict) and found.get("items") and not getattr(self.server, "search_only", False):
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
        self.reply({}, 404)


class NativeOiPeer(OiPeer):
    def do_GET(self):
        if self.path == "/.well-known/loom-oi":
            return self.reply({"product":"loom-oi", "protocol":"loom-oi-connect.v1", "instance_id":"ois-native"})
        if self.path != "/api/v1/consumer/instances":
            return self.reply({}, 404)
        if self.headers.get("Loom-Expected-Instance") != "ois-native":
            return self.reply({}, 409)
        if self.headers.get("Authorization") != "Bearer consumer":
            return self.reply({}, 403)
        if self.server.fail_directory:
            return self.reply({}, 503)
        rows = []
        for key, names in self.server.instances.items():
            row = {"id": key, "host": "mac", "channel":"host-a", "ready":key != self.server.offline,
                   "actions":[{"name":name,"inputSchema":{"type":"object"},"host":"mac",
                               "source":source(name,key)} for name in names]}
            if key == "docs":
                row["app"] = key
            else:
                project = key.removeprefix("project-")
                row.update(revision="rev1", metadata={
                    "workspace_id":project, "alias":project, "manager_ref":"host-manager",
                    "binding_revision":"rev1", "capabilities":["loom.workspace.v1"],
                })
            rows.append(row)
        if self.server.hold_directory and not self.server.snapshot_captured.is_set():
            self.server.snapshot_captured.set()
            self.server.release_snapshot.wait(12)
        self.reply({"instance_id":"ois-native", "instances":rows, "requires_pairing":False})

    def do_POST(self):
        if self.path.endswith("/chat/completions"):
            return super().do_POST()
        if self.path != "/api/v1/exec":
            return self.reply({}, 404)
        if self.headers.get("Authorization") != "Bearer consumer":
            return self.reply({}, 403)
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.calls.append((self.headers.get("Loom-Expected-Instance"), body))
        ref = body["instance_ref"]
        if ref.startswith("project-"):
            return self.reply({"call_id":"oi-" + ref, "result":{"project":ref, "action":body["action"]}})
        if self.server.tool_error:
            self.reply(self.server.tool_error, 409)
            return
        self.reply({"call_id": "http-42", "result_format": "content.v1", "result": {
            "content": [{"type": "image", "mimeType": "image/png", "data": self.server.image}],
            "structuredContent": {"kind": "preview"},
        }})


class InternalTools(unittest.TestCase):
    def start_peer(self, handler=NativeOiPeer):
        peer = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.addCleanup(peer.server_close)
        self.addCleanup(peer.shutdown)
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        peer.instances = {"workbench": ["view_image"], "other": ["read_file"]}
        peer.search_only = True
        peer.models, peer.calls = [], []
        peer.model_gate = None
        peer.offline, peer.fail_directory = None, False
        peer.tool_error = None
        peer.hold_directory = False
        peer.snapshot_captured, peer.release_snapshot = (
            threading.Event(),
            threading.Event(),
        )
        peer.image = base64.b64encode(screenshot()).decode()
        base = f"http://127.0.0.1:{peer.server_port}"
        env = {
            "LOOM_OI_LOCAL_URL": base,
            "LOOM_OI_LOCAL_INSTANCE_ID": "ois-native",
            "LOOM_OI_LOCAL_WORKSPACE_TOKEN": "consumer",
            "LOOM_OI_LOCAL_OWNER": "qa",
            "LOOM_MODEL_ROUTES": json.dumps(
                {"vision": {"base_url": base, "model": "fixture", "images": True}}
            ),
        }
        return peer, base, env

    def connection(self, app):
        def admin(method, path, body=None):
            return app.api(method, path, body, token="admin-token")
        plugin, = [p for p in admin("GET", "plugins") if p["package"] == "internal-tools"]
        key = plugin["id"]
        admin("PATCH", "settings/" + key, {"auto_sync_instances":False})
        self.assertTrue(admin("POST", f"plugins/{key}/refresh", {})["healthy"])
        return key, admin

    def choices(self, admin, agent):
        admin("POST", "agents", {"id":agent})
        rows = admin("GET", f"agents/{agent}/capabilities?all=true")
        return {item["instance_ref"]:{"ref":item["ref"]} for item in rows}

    def test_http_catalog_and_dispatch_keep_source_and_receipt_without_mcp(self):
        peer, base, env = self.start_peer()
        with Instance(env) as app:
            _, admin = self.connection(app)
            items = self.choices(admin, "native")
            selected = [items["workbench"]]
            admin("PATCH", "agents/native", {"allowed_selection":selected, "default_selection":selected})

            def invoke():
                sid = app.api("POST", "sessions", {"agent_id": "native"})["id"]
                rid = app.send(sid, "Read the image")["run_id"]
                self.assertEqual(app.wait(rid)["status"], "completed")
                return app.api("GET", f"runs/{rid}/tool-calls")[-1]
            call = invoke()
            self.assertEqual(peer.calls, [("ois-native", {"instance_ref": "workbench", "action": "view_image", "expected_revision":"rev1",
                             "arguments": {}, "expected_source": source("view_image")})])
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

    def test_one_agent_two_workspaces_and_an_ordinary_instance(self):
        peer, base, env = self.start_peer()
        actions = FILES + SHELL + SKILLS
        peer.instances = {ref: actions for ref in ("project-one", "project-two")}
        peer.instances["docs"] = ["lookup", "publish", "archive"]
        with Instance(env) as app:
            key, admin = self.connection(app)
            choices = self.choices(admin, "both")
            admin("PATCH", "agents/both", {"allowed_selection":list(choices.values())})
            options = app.api("GET", "agents/both/workspaces")
            self.assertEqual({o["workspace_ref"] for o in options}, {"one", "two"})
            sessions = [app.api("POST", "sessions", {"agent_id": "both",
                         "selection": [choices["project-"+project],choices["docs"]]})["id"]
                        for project in ("one", "two")]

            def invoke(session, name, arguments):
                rid = app.send(session, "use " + json.dumps([name, arguments]))["run_id"]
                completed = app.wait(rid)
                self.assertEqual(completed["status"], "completed", completed.get("error"))
                return app.api("GET", "runs/" + rid + "/tool-calls")

            def assert_project(calls, expected):
                call = calls[-1]
                self.assertEqual(call["status"], "completed", call.get("error"))
                self.assertEqual(call["result"]["structuredContent"]["project"], expected)
                self.assertEqual(call["binding"]["instance_ref"], expected)
                self.assertEqual(call["oi_call_id"], "oi-" + expected)

            assert_project(invoke(sessions[0], "exec_command", {"cmd": "pwd"}), "project-one")
            direct = {tool["function"]["name"] for tool in peer.models[0]["tools"]}
            self.assertTrue(set(actions) <= direct)
            self.assertNotIn("docs_lookup", direct)

            def workspace_hint(request):
                return next(m["content"] for m in request["messages"]
                            if m["role"] == "system" and "Environment" in m["content"])

            self.assertIn("mac/one", workspace_hint(peer.models[0]))
            second_start = len(peer.models)
            assert_project(invoke(sessions[1], "read_file", {"path":"result.txt"}), "project-two")
            def schemas(req):
                return {t["function"]["name"]: t["function"]["parameters"] for t in req["tools"]}
            first, second = schemas(peer.models[0]), schemas(peer.models[second_start])
            self.assertEqual(set(first), set(second))
            self.assertEqual(first["read_file"]["properties"]["target"]["enum"], ["mac/one"])
            self.assertEqual(second["read_file"]["properties"]["target"]["enum"], ["mac/two"])
            self.assertIn("mac/two", workspace_hint(peer.models[second_start]))
            assert_project(invoke(sessions[0], "list_skills", {}), "project-one")

            denied, = invoke(sessions[1], "docs_lookup", {})
            self.assertEqual(denied["status"], "failed")
            before = len(peer.calls)
            found, = invoke(sessions[1], "search_tools", {"query":"docs_lookup"})
            self.assertEqual(found["result"]["items"][0]["name"], "docs_lookup")
            self.assertNotIn(key + ".docs.lookup", str(found["result"]))
            batch, = invoke(sessions[1], "search_tools", {"query": "docs lookup publish archive"})
            self.assertTrue(batch["result"]["related"])
            self.assertEqual({i["name"] for i in batch["result"]["items"]},
                             {"docs_lookup", "docs_publish", "docs_archive"})
            self.assertTrue(all(not i["direct"] for i in batch["result"]["items"]))
            self.assertEqual(len(peer.calls), before)
            entered, release = threading.Event(), threading.Event()
            peer.model_gate = (entered, release)
            with ThreadPoolExecutor(max_workers=1) as pool:
                active = pool.submit(invoke, sessions[0], "read_file", {"path": "result.txt"})
                try:
                    self.assertTrue(entered.wait(8), "first workspace model call was not reached")
                    path = "sessions/" + sessions[0]
                    app.api("PATCH", path, {"expected_revision":app.api("GET",path)["revision"],
                            "selection":[choices["project-two"]]})
                finally:
                    release.set()
                denied, = active.result(timeout=30)
                self.assertEqual(denied["status"], "failed")
                self.assertEqual(len(peer.calls), before)
            assert_project(invoke(sessions[0], "read_file", {"path": "result.txt"}), "project-two")

    def test_instance_grants_sync_calls_and_native_images(self):
        peer, base, env = self.start_peer()
        with Instance(env) as app:
            key, admin = self.connection(app)
            def refresh():
                return admin("POST", f"plugins/{key}/refresh", {})

            choices = self.choices(admin, "whole")
            set_id = key + ".workbench"
            binding = [choices["workbench"]]
            admin("PATCH","agents/whole",{"allowed_selection":binding,"default_selection":binding})
            single = [dict(binding[0], actions=["view_image"])]
            admin("POST","agents",{"id":"single","allowed_selection":single,"default_selection":single})

            with self.assertRaises(HTTPError) as denied:
                admin("POST","agents",{"id":"none","allowed_selection":[],"default_selection":binding})
            denied.exception.close()
            unbound = admin("POST","agents",{"id":"none","allowed_selection":[]})
            with self.assertRaises(HTTPError) as denied:
                app.api("PATCH","agents/none",{"default_selection":binding})
            denied.exception.close()
            self.assertEqual(app.api("GET","agents/none"),unbound)

            def names(agent):
                return sorted(
                    t["model_name"]
                    for t in app.api("GET", "agents/" + agent + "/tools") if t["source"] == "oi"
                )
            self.assertEqual(names("none"), [])
            peer.instances["workbench"].append("list_directory")
            refresh()
            self.assertEqual(names("none"), [])
            self.assertEqual(names("single"), ["view_image"])
            self.assertEqual(names("whole"), ["list_directory", "view_image"])
            sid = app.api("POST", "sessions", {"agent_id": "whole"})["id"]
            rid = app.send(sid, "Read the image")["run_id"]
            run = app.wait(rid)
            self.assertEqual(
                run["status"], "completed", run.get("error") or run.get("stop_reason")
            )
            call, = app.api("GET", "runs/" + rid + "/tool-calls")
            self.assertEqual(call["tool_id"], set_id + ".view_image")
            self.assertEqual(call["oi_call_id"], "http-42")
            self.assertEqual(call["binding"]["source"], source("view_image"))
            self.assertEqual(peer.calls[0][1]["expected_source"], source("view_image"))
            self.assertEqual(call["result"]["content"][0]["data"], peer.image)
            first, second = peer.models
            self.assertIn("view_image", {t["function"]["name"] for t in first["tools"]})
            self.assertEqual(second["messages"][-2]["tool_call_id"], "tc-view_image")
            self.assertNotIn(peer.image[:80], second["messages"][-2]["content"])
            self.assertEqual(second["messages"][-1]["content"][-1]["image_url"]["url"],
                             "data:image/png;base64," + peer.image)

            peer.tool_error = {"call_id":"oi-43", "error":{"code":"FILE_NOT_FOUND","message":"image file missing"}}
            sid = app.api("POST", "sessions", {"agent_id": "whole"})["id"]
            failed_run = app.send(sid, "Read the missing image")["run_id"]
            app.wait(failed_run)
            failed = next(c for c in app.api("GET", "runs/" + failed_run + "/tool-calls")
                          if c["tool_id"] == set_id + ".view_image")
            self.assertEqual(
                (failed["status"], failed["oi_call_id"]), ("failed", "oi-43")
            )
            self.assertEqual(failed["result"]["structuredContent"]["error"], peer.tool_error["error"])
            peer.instances["other"].append("view_image")
            refresh()
            both = list(choices.values())
            admin("PATCH", "agents/whole", {"allowed_selection":both,"default_selection":both})
            self.assertEqual(names("whole").count("view_image"), 2)
            routes = {t["target"] for t in app.api("GET", "agents/whole/tools")
                      if t.get("model_name") == "view_image"}
            self.assertEqual(routes, {"mac/workbench", "mac/other"})
            admin("PATCH","agents/whole",{"allowed_selection":binding,"default_selection":binding})
            peer.offline = "workbench"
            status = refresh()
            cached = next(s for s in status["instances"] if s["id"] == set_id)
            self.assertFalse(cached["ready"])
            self.assertEqual(len(cached["members"]), 2)
            self.assertEqual(names("whole"), [])
            peer.offline, peer.fail_directory = None, True
            self.assertFalse(refresh()["healthy"])
            peer.fail_directory = False
            peer.hold_directory = True
            with ThreadPoolExecutor(max_workers=1) as executor:
                stale = executor.submit(refresh)
                try:
                    self.assertTrue(peer.snapshot_captured.wait(3))
                    del peer.instances["workbench"]
                    self.assertEqual(
                        [s["id"] for s in refresh()["instances"]], [key + ".other"]
                    )
                finally:
                    peer.release_snapshot.set()
                with self.assertRaises(HTTPError) as superseded:
                    stale.result(timeout=5)
                self.assertEqual(superseded.exception.code, 409)
                superseded.exception.close()
            self.assertEqual(
                [s["id"] for s in admin("GET", f"plugins/{key}/discovery")["instances"]],
                [key + ".other"],
            )
            self.assertEqual(names("whole"), [])
