"""One OIS, one workspace identity and independent credentials for a migrated plugin."""

import json
import sqlite3
import threading
import time
import unittest
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from acceptance_context import Provider, tool
from harness import Instance


class Peer(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        auth = self.headers.get("Authorization")
        if self.path == "/.well-known/loom-oi":
            result = {
                "instance_id": "ois-main",
                "protocol": "loom-oi-connect.v1",
                "product": "loom-oi",
            }
        else:
            self.server.received.append(
                (self.path, auth, self.headers.get("Loom-Expected-Instance"))
            )
            if self.path != "/api/v1/consumer/instances":
                return self.send_error(404)
            who = auth.removeprefix("Bearer ")
            # Each principal sees all public names. The response must not be
            # used for another identity even if that one lost access.
            visible = (
                ["docker", "manage", "notes", "extra"]
                if who != "base"
                else ["workspace"]
            )
            result = {
                "instance_id": "ois-main",
                "instances": [
                    {
                        "id": name,
                        "host": "host",
                        "channel": "host",
                        "app": who + "-" + name,
                        **({"revision":"v1", "metadata": {
                            "workspace_id":"dev", "manager_ref":"manager",
                            "capabilities":["loom.workspace.v1"], "alias":"dev",
                        }} if name == "docker" else {}),
                        "ready": True,
                        "actions": [
                            {
                                "name": "read_file",
                                "source": {
                                    "channel": "host",
                                    "app": who + "-" + name,
                                    "action": "read_file",
                                },
                                "inputSchema": {"type": "object"},
                                "routing_key": "channel:host",
                            }
                        ],
                    }
                    for name in visible
                    if (who, name) not in self.server.denied
                ],
            }
        body = json.dumps(result).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class InstancePeers(unittest.TestCase):
    def setUp(self):
        self.s = ThreadingHTTPServer(("127.0.0.1", 0), Peer)
        self.s.received = []
        self.s.denied = set()
        threading.Thread(target=self.s.serve_forever, daemon=True).start()
        self.addCleanup(self.s.server_close)
        self.addCleanup(self.s.shutdown)
        self.url = f"http://127.0.0.1:{self.s.server_port}"
        aliases = {"docker": "work", "manage": "manager", "notes": "reader"}
        peers = {}
        model = Provider()
        self.addCleanup(model.stop)
        self.model = model
        env = {
            "LOOM_EVENT_BUS": "local",
            "TEST_REDIS": "redis://127.0.0.1:1",
            "LOOM_DEFAULT_MODEL": "test",
            "LOOM_MODEL_ROUTES": json.dumps(
                {
                    "test": {
                        "model": "test",
                        "base_url": f"http://127.0.0.1:{model.http.server_port}/v1",
                    }
                }
            ),
        }
        for alias in ["ois-main", *aliases.values()]:
            env["AUTH_" + alias] = "base" if alias == "ois-main" else alias
            env["KEY_" + alias] = "fixture-" + alias
            peers[alias] = {
                "origin": self.url,
                "realm": "qa",
                "endpoint": "ois",
                "peer": "ra-" + alias,
                "redis_url_env": "TEST_REDIS",
                "key_env": "KEY_" + alias,
                "consumer_token_env": "AUTH_" + alias,
            }
        peers["ois-main"]["executor"] = {
            "instance_ref": "executor",
            "action": "execute",
            "expected_source": {
                "channel": "host",
                "app": "code-mode",
                "action": "execute",
            },
        }
        peers["ois-main"]["share_with_executor"] = ["work", "reader"]
        env["LOOM_OI_PEERS"] = json.dumps(peers)
        env["LOOM_OI_INSTANCE_PEERS"] = json.dumps({"ois-main": {"ra-oi": aliases}})
        self.ra = Instance(env)
        self.addCleanup(self.ra.__exit__, None, None, None)
        for name in ["ra-oi", "workspace-connection"]:
            self.admin(
                "POST",
                "plugins",
                {
                    "id": name,
                    "package": "internal-tools",
                    "version": "2.0.0",
                    "enabled": False,
                },
            )
            settings = {
                "base_url": self.url,
                "transport": "oi-http",
                "ois_instance_id": "ois-main",
                "auto_sync_instances": False,
            }
            self.admin("PATCH", "settings/" + name, settings)
            self.admin("PATCH", "plugins/" + name, {"enabled": True})
            self.assertTrue(
                self.admin("POST", "plugins/" + name + "/refresh", {})["healthy"]
            )

    def admin(self, method, path, body=None):
        return self.ra.api(method, path, body, token="admin-token")

    def test_credential_partition_and_denial(self):
        tools = {
            t["id"]: t["binding"]
            for t in self.admin("GET", "catalog/tools")
            if t["source"] == "oi"
        }
        self.assertEqual(
            set(tools),
            {
                "ra-oi.docker.read_file",
                "ra-oi.manage.read_file",
                "ra-oi.notes.read_file",
                "workspace-connection.workspace.read_file",
            },
        )
        for name, alias in [
            ("docker", "work"),
            ("manage", "manager"),
            ("notes", "reader"),
        ]:
            binding = tools[f"ra-oi.{name}.read_file"]
            self.assertEqual(binding["instance_peer"], alias)
            self.assertEqual(binding["source"]["app"], f"{alias}-{name}")
        self.assertNotIn(
            "instance_peer", tools["workspace-connection.workspace.read_file"]
        )
        self.assertCountEqual(
            self.s.received,
            [
                ("/api/v1/consumer/instances", "Bearer " + who, "ois-main")
                for who in ("base", "work", "manager", "reader")
            ],
        )
        self.s.denied.add(("manager", "manage"))
        sets = self.admin("POST", "plugins/ra-oi/refresh", {})["instances"]
        self.assertEqual(
            {s["instance_ref"]: s["ready"] for s in sets},
            {"docker": True, "manage": False, "notes": True},
        )
        for missing in ("AUTH_manager", "LOOM_OI_INSTANCE_PEERS"):
            self.ra.stop()
            self.ra.env.pop(missing)
            self.s.received.clear()
            self.ra.start()
            self.assertFalse(self.admin("POST", "plugins/ra-oi/refresh", {})["healthy"])
            self.assertNotIn("Bearer base", [row[1] for row in self.s.received])

    def test_scoped_native_route_and_code_mode_sharing(self):
        self.admin("POST", "agents", {"id":"reader"})
        instances = self.admin("GET", "agents/reader/capabilities?all=true")
        selected = [{"ref": row["ref"]} for row in instances if row["instance"] == "ra-oi"]
        self.assertEqual(len(selected), 3)
        self.admin("PATCH", "agents/reader", {"allowed_selection": selected})

        def dispatch(name, args):
            sid = self.ra.api(
                "POST",
                "sessions",
                {
                    "agent_id": "reader",
                    "selection": selected,
                },
            )["id"]
            self.model.respond = lambda request: tool(name, args)
            run = self.ra.send(sid, name)["run_id"]
            with closing(sqlite3.connect(self.ra.home / "state" / "loom.db")) as db:
                until = time.monotonic() + 10
                while time.monotonic() < until:
                    if db.execute("SELECT count(*) FROM core_pending").fetchone()[
                        0
                    ] >= (2 if name == "code_exec" else 1):
                        return
                    time.sleep(0.05)
                self.fail(self.ra.api("GET", "runs/" + run)["status"])

        # Check the durable commands before Redis delivery. No real Host needed.
        dispatch("read_file", {})
        dispatch("code_exec", {"code": "return true"})
        with closing(sqlite3.connect(self.ra.home / "state" / "loom.db")) as db:
            commands = {
                json.loads(raw)["payload"]["instance_ref"]: route
                for route, raw in db.execute("SELECT route,body FROM core_pending")
            }
            self.assertEqual(commands["docker"], "loom:qa:ra-work:ois:v1")
            self.assertEqual(commands["executor"], "loom:qa:ra-ois-main:ois:v1")
            program = next(
                json.loads(raw)
                for (raw,) in db.execute("SELECT body FROM core_pending")
                if json.loads(raw)["payload"]["instance_ref"] == "executor"
            )
        names = {m["name"] for m in program["payload"]["tools"]}
        self.assertIn("read_file", names)
        self.assertIn("reader_notes_read_file", names)
        self.assertNotIn("manager_manage_read_file", names)
