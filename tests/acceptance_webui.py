"""Exercise the official WebUI plugin from the public HTTP entry point."""

import json
import re
import sqlite3
import unittest
from urllib.error import HTTPError
from urllib.parse import quote, urljoin
from urllib.request import Request, urlopen

from harness import Instance


class WebUi(unittest.TestCase):
    def test_remembered_login_is_bound_to_the_browser_and_current_bearer(self):
        with Instance({"LOOM_ROLE": "api"}) as loom:
            def request(path, headers, method="GET"):
                req = Request(loom.base + "/api/" + path, headers=headers, method=method)
                with urlopen(req, timeout=10) as response:
                    self.assertEqual(response.status, 200)
                    return json.loads(response.read() or b"{}"), response.headers.get("Set-Cookie")

            def connect(token, cookie=""):
                data, issued = request("webui/session", {
                    "Authorization": "Bearer " + token, "X-Loom-WebUI": "connect", "Cookie": cookie,
                }, "POST")
                self.assertTrue(data["session"])
                self.assertNotIn(token, issued + json.dumps(data))
                attrs = {s.strip().lower() for s in issued.split(";")[1:]}
                self.assertTrue({"secure", "httponly", "samesite=strict", "path=/", "max-age=2592000"} <= attrs)
                return {"Cookie": issued.split(";")[0], "X-Loom-WebUI": data["session"]}

            def rejected(headers):
                with self.assertRaises(HTTPError) as exc:
                    request("identity", headers)
                self.assertIn(exc.exception.code, (401, 403))
                exc.exception.close()

            login = connect("admin-token")
            loom.stop()
            loom.start()
            restore = {**login, "X-Loom-WebUI": "restore"}
            self.assertEqual(request("webui/session", restore)[0]["session"], login["X-Loom-WebUI"])
            self.assertTrue(request("identity", login)[0]["admin"])
            rejected({"Cookie": login["Cookie"]})
            rejected({"X-Loom-WebUI": login["X-Loom-WebUI"]})
            rejected({**login, "Sec-Fetch-Site": "cross-site"})
            rejected({**login, "Authorization": "Bearer invalid"})
            other = request("identity", {**login, "Authorization": "Bearer other-token"})[0]
            self.assertEqual(other["owner"], "another")

            with self.assertRaises(HTTPError) as invalid:
                connect("bad-token", login["Cookie"])
            self.assertEqual(invalid.exception.code, 401)
            invalid.exception.close()
            self.assertTrue(request("identity", login)[0]["admin"])

            switched = connect("other-token", login["Cookie"])
            self.assertEqual(request("identity", switched)[0]["owner"], "another")
            rejected({**login, "Cookie": switched["Cookie"]})
            rejected(login)
            _, cleared = request("webui/session", switched, "DELETE")
            self.assertIn("max-age=0", cleared.lower())
            rejected(switched)
            self.assertIsNone(request("webui/session", {**switched, "X-Loom-WebUI": "restore"})[0]["session"])

            expired = connect("user-token")
            with sqlite3.connect(loom.home / "state" / "loom.db") as db:
                db.execute("UPDATE webui_logins SET expires=unixepoch()")
            db.close()
            rejected(expired)
            login = connect("admin-token")
            loom.stop()
            tokens = json.loads(loom.env["LOOM_AUTH_JSON"])
            del tokens["admin-token"]
            loom.env["LOOM_AUTH_JSON"] = json.dumps(tokens)
            loom.start()
            rejected(login)
            self.assertIsNone(request("webui/session", {**login, "X-Loom-WebUI": "restore"})[0]["session"])
            self.assertEqual(loom.api("GET", "identity")["owner"], "qa")

    def test_overview_is_owner_scoped_and_returns_only_recent_summaries(self):
        with Instance({"LOOM_ROLE": "api"}) as loom:
            empty = {"session_count": 0, "run_counts": {}, "recent_sessions": [], "recent_runs": []}
            self.assertEqual(loom.api("GET", "console/overview"), empty)
            loom.api("POST", "agents", {"id": "operator"})
            sessions, runs = [], []
            for index in range(8):
                body = {"agent_id": "operator"}
                if index % 2:
                    body["title"] = f"排班 {index}"
                session = loom.api("POST", "sessions", body)["id"]
                runs.append(loom.send(session, f"巡检 {index}")["run_id"])
                sessions.append(session)

            overview = loom.api("GET", "console/overview")
            self.assertEqual(overview["session_count"], 8)
            self.assertEqual(overview["run_counts"], {"queued": 8})
            self.assertEqual([s["id"] for s in overview["recent_sessions"]], list(reversed(sessions[-6:])))
            self.assertEqual([r["id"] for r in overview["recent_runs"]], list(reversed(runs[-6:])))
            self.assertEqual(overview["recent_sessions"][0]["title"], "排班 7")
            self.assertEqual(overview["recent_sessions"][1]["first_user_preview"], "巡检 6")
            self.assertEqual(overview["recent_runs"][0]["session_id"], sessions[-1])
            self.assertEqual(set(overview["recent_runs"][0]),
                             {"id", "agent_id", "session_id", "status", "created_at"})
            self.assertEqual(loom.api("GET", "console/overview?owner=qa", token="other-token"), empty)
            with self.assertRaises(HTTPError) as rejected:
                loom.api("GET", "console/overview", token="unknown")
            self.assertEqual(rejected.exception.code, 401)
            rejected.exception.close()

    def test_lua_tool_suggestion_limits(self):
        with Instance() as loom:
            for suggestion in (
                "{label=' ',prompt='ok'}",
                "{label='ok',prompt=12}",
                "{label=string.rep('😀',33),prompt='ok'}",
                "{label='ok',prompt=string.rep('😀',601)}",
            ):
                with self.subTest(suggestion=suggestion), self.assertRaises(HTTPError) as invalid:
                    loom.api("POST", "plugins/hints/versions", {
                        "version": "1",
                        "code": "register_tool({id='read',webui={suggestion=" + suggestion
                            + "},handler=function() return true end})",
                    }, token="admin-token")
                self.assertEqual(invalid.exception.code, 400)
                invalid.exception.close()

    def test_session_previews_after_reload(self):
        with Instance() as loom:
            for agent in ("reader", "writer"):
                loom.api("POST", "agents", {"id": agent})

            def session(agent="reader", **fields):
                return loom.api("POST", "sessions", {"agent_id": agent, **fields})["id"]

            def attach(sid, eid):
                loom.api("POST", f"events/{eid}/deliveries", {
                    "target": {"session_id": sid}, "action": "attach",
                })

            def message(sid, content, token="user-token"):
                attach(sid, loom.api("POST", "events", {"content": content}, token=token)["id"])

            untitled, named, empty = session(), session(title="自定义标题"), session()
            legacy = session("writer")
            foreign = loom.api("POST", "sessions", {}, token="other-token")["id"]
            internal = loom.api("GET", "events?type=agent.system_prompt_updated&agent_id=reader")[0]
            attach(untitled, internal["id"])
            message(untitled, [{"type": "attachment", "attachment_id": "ignored"}])
            message(untitled, " \t\u3000")
            message(untitled, [
                {"type": "text", "text": "  规划\n"},
                {"type": "image_url", "image_url": {"url": "ignored"}},
                {"type": "text", "text": "\u3000执行　\t" + "😀" * 56},
            ])
            message(untitled, "后来补充的信息")
            message(named, "不能取代手写标题")
            # Older/admin-authored user history may have no explicit event.source.
            message(legacy, " 老会话\n原文 ", token="admin-token")

            loom.stop()
            loom.start()
            self.assertTrue(all("first_user_preview" not in item for item in loom.api("GET", "sessions")))
            by_id = {s["id"]: s for s in loom.api("GET", "sessions?agent_id=reader&include=preview")}
            self.assertEqual(set(by_id), {untitled, named, empty})
            self.assertEqual(by_id[untitled]["first_user_preview"], ("规划 执行 " + "😀" * 56)[:48])
            self.assertEqual(by_id[named]["title"], "自定义标题")
            self.assertNotIn("first_user_preview", by_id[named])
            self.assertNotIn("first_user_preview", by_id[empty])
            all_visible = {s["id"]: s for s in loom.api("GET", "sessions?include=preview")}
            self.assertEqual(all_visible[legacy]["first_user_preview"], "老会话 原文")
            self.assertNotIn(foreign, all_visible)

    def test_public_assets_follow_plugin_state_and_data_requires_a_token(self):
        with Instance() as loom:
            assets = {
                "/webui/": "text/html",
                "/webui/app.css": "text/css",
                "/webui/fonts.css": "text/css",
                "/webui/app.js": "text/javascript",
                "/webui/agent-settings.js": "text/javascript",
                "/webui/agent-tools.js": "text/javascript",
                "/webui/agent-settings.css": "text/css",
                "/webui/desk.js": "text/javascript",
                "/webui/shell.js": "text/javascript",
                "/webui/usage.js": "text/javascript",
                "/webui/richtext.js": "text/javascript",
                "/webui/chat-flow.css": "text/css",
                "/webui/desk-workspace.css": "text/css",
                "/webui/console-shell.css": "text/css",
                "/webui/appearance.js": "text/javascript",
                "/webui/appearance.css": "text/css",
                "/webui/motion.css": "text/css",
            }
            for character in ("cat", "dog", "sheep", "lion"):
                for variant in ("anime", "bean", "full"):
                    assets[f"/webui/thread-{character}-{variant}.webp"] = "image/webp"
            font_css = ""
            for path, content_type in assets.items():
                with urlopen(loom.base + path) as response:
                    self.assertEqual(response.headers.get_content_type(), content_type)
                    self.assertEqual(
                        response.headers["X-Content-Type-Options"], "nosniff"
                    )
                    self.assertEqual(response.headers["Cache-Control"], "no-store")
                    body = response.read()
                    self.assertTrue(body)
                    if path == "/webui/":
                        self.assertIn("font-src 'self'", response.headers["Content-Security-Policy"])
                    if path == "/webui/fonts.css":
                        font_css = body.decode()

            # Follow a real font reference without depending on its content hash.
            files = re.findall(r"""url\(\s*['"]?([^'"\s)]+\.woff2)""", font_css)
            self.assertTrue(files)
            font = urljoin("/webui/fonts.css", files[0])
            self.assertTrue(font.startswith("/webui/fonts/"))
            with urlopen(loom.base + font) as response:
                self.assertEqual(response.headers.get_content_type(), "font/woff2")
                self.assertIn("immutable", response.headers["Cache-Control"])
                self.assertEqual(response.read(4), b"wOF2")
            assets[font] = "font/woff2"

            with self.assertRaises(HTTPError) as denied:
                urlopen(loom.base + "/api/agents")
            self.assertEqual(denied.exception.code, 401)
            denied.exception.close()

            agent = loom.api("POST", "agents", {"id": "web-reader"})
            loom.api("PATCH", "plugins/webui", {"enabled": False}, token="admin-token")
            with urlopen(loom.base + "/health") as health:
                self.assertEqual(health.status, 200)
            for path in assets:
                with self.assertRaises(HTTPError) as disabled:
                    urlopen(loom.base + path)
                self.assertEqual(disabled.exception.code, 404)
                disabled.exception.close()
            self.assertEqual(loom.api("GET", "agents/web-reader")["id"], agent["id"])

            loom.api("PATCH", "plugins/webui", {"enabled": True}, token="admin-token")
            with urlopen(loom.base + "/webui") as reopened:
                self.assertEqual(reopened.headers.get_content_type(), "text/html")

            # A rolling release must reject an enabled UI this binary cannot serve.
            selected = loom.api("GET", "plugins/webui", token="admin-token")
            loom.api("POST", "plugins/webui/versions", {
                "version": "2.0.0", "code": "return function(loom) end",
            }, token="admin-token")
            loom.api("PATCH", "plugins/webui", {"version": "2.0.0"}, token="admin-token")
            with self.assertRaises(HTTPError) as mismatch:
                urlopen(loom.base + "/health")
            self.assertEqual(mismatch.exception.code, 503)
            mismatch.exception.close()
            loom.api("PATCH", "plugins/webui", {"version": selected["version"]}, token="admin-token")
            with urlopen(loom.base + "/health") as health:
                self.assertEqual(health.status, 200)

    def test_tool_options_allow_rebinding_without_exposing_the_admin_catalog(self):
        with Instance({"LOOM_ROLE": "api"}) as loom:
            for name in ["allowed", "private"]:
                loom.api("POST", "catalog/tools", {
                    "id": name, "description": name,
                    "code": "return function(ctx,args) return 'test' end",
                    "allowed_agents": ["reader"] if name == "allowed" else ["writer"],
                }, token="admin-token")
            loom.api("POST", "catalog/toolsets", {
                "id": "mixed", "members": ["home.allowed", "home.private"],
            }, token="admin-token")
            loom.api("POST", "agents", {"id": "reader", "tools": []})
            fixed = {"context.preview", "self.get", "self.capabilities", "self.history"}
            self.assertEqual({t["id"] for t in loom.api("GET", "agents/reader/tools")}, fixed)
            options = loom.api("GET", "agents/reader/tool-options")
            tools = {t["id"]: t for t in options["tools"]}
            self.assertEqual(tools["home.allowed"]["description"], "allowed")
            self.assertNotIn("code", tools["home.allowed"])
            self.assertNotIn("allowed_agents", tools["home.allowed"])
            self.assertNotIn("home.private", json.dumps(options))
            self.assertNotIn("agents.update", json.dumps(options))
            sets = {s["id"]: s["members"] for s in options["toolsets"]}
            self.assertEqual(sets["home.mixed"], ["home.allowed"])
            with self.assertRaises(HTTPError) as hidden:
                loom.api("GET", "agents/reader/tool-options", token="other-token")
            self.assertEqual(hidden.exception.code, 404)
            hidden.exception.close()
            loom.api("PATCH", "agents/reader", {"tools": [{"toolset": "home.mixed"}]})
            self.assertEqual({t["id"] for t in loom.api("GET", "agents/reader/tools")}, fixed | {"home.allowed"})

    def test_management_updates_home_revisions_and_checks_identity(self):
        with Instance() as loom:

            def admin(method, path, body=None):
                return loom.api(method, path, body, token="admin-token")

            self.assertFalse(loom.api("GET", "identity")["admin"])
            self.assertTrue(admin("GET", "identity")["admin"])
            packages = admin("GET", "catalog/packages")
            self.assertTrue(
                any(p["id"] == "internal-tools" and p["official"] for p in packages)
            )
            with self.assertRaises(HTTPError) as denied:
                loom.api("POST", "catalog/toolsets", {"id": "builds", "members": []})
            self.assertEqual(denied.exception.code, 403)
            denied.exception.close()
            tool = admin(
                "POST",
                "catalog/tools",
                {
                    "id": "build.label",
                    "description": "Name this build",
                    "webui": {"suggestion": {"label": "查构建", "prompt": "请检查本次构建。"}},
                    "code": "return function(ctx,args) return 'build' end",
                    "allowed_agents": ["reader"],
                },
            )
            self.assertEqual(tool["id"], "home.build%2Elabel")
            self.assertEqual(tool["webui"]["suggestion"]["label"], "查构建")
            toolset = admin(
                "POST", "catalog/toolsets", {"id": "builds", "members": [tool["id"]]}
            )
            path = "catalog/tools/" + quote(tool["id"], safe="")
            edited = admin(
                "PATCH",
                path,
                {
                    "description": "Read its label",
                    "expected_revision": tool["revision"],
                },
            )
            with self.assertRaises(HTTPError) as stale:
                admin(
                    "PATCH",
                    path,
                    {
                        "description": "Stale edit",
                        "expected_revision": tool["revision"],
                    },
                )
            self.assertEqual(stale.exception.code, 409)
            stale.exception.close()
            with self.assertRaises(HTTPError) as malformed:
                admin("PATCH", path, {
                    "webui": {"suggestion": {"label": "缺少提示"}},
                    "expected_revision": edited["revision"],
                })
            self.assertEqual(malformed.exception.code, 400)
            malformed.exception.close()
            loom.api(
                "POST",
                "agents",
                {"id": "reader", "tools": [{"toolset": toolset["id"]}]},
            )
            loom.stop()
            loom.start()
            self.assertEqual(
                next(t for t in loom.api("GET", "agents/reader/tools") if t["id"] == tool["id"])["revision"],
                edited["revision"],
            )
            self.assertEqual(
                admin("GET", path + "/versions/" + tool["revision"])["description"],
                "Name this build",
            )
            admin("PATCH", path, {"webui": {}, "expected_revision": edited["revision"]})
            self.assertFalse(next(t for t in loom.api("GET", "agents/reader/tools") if t["id"] == tool["id"]).get("webui"))
            self.assertIn(
                toolset["id"],
                [s["id"] for s in admin("GET", "catalog/toolsets") if s["editable"]],
            )
            session = loom.api("POST", "sessions", {"agent_id": "reader"})["id"]
            self.assertEqual(loom.api("GET", f"sessions/{session}/notes")["items"], [])
            with self.assertRaises(HTTPError) as hidden:
                loom.api("GET", f"sessions/{session}/notes", token="other-token")
            self.assertEqual(hidden.exception.code, 404)
            hidden.exception.close()
