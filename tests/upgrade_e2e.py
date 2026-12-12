"""Upgrade a real pre-Core HOME without rebuilding, editing, or reseeding it.

LOOM_TEST_OLD_BIN and LOOM_TEST_BIN must name distinct pre/post-upgrade builds.
Use an isolated LOOM_TEST_REDIS_URL for the Redis variants. No external models
or service credentials are needed. Only the pre-upgrade host submits MCP work.
"""

import hashlib
import json
import os
import sqlite3
import unittest
from contextlib import closing, contextmanager
from pathlib import Path
from unittest.mock import patch

from acceptance_bus import audit, deployment, query, report, requires_redis
from acceptance_recovery import eventually, worker_processes

PLUGIN = """return function(loom)
  loom.register_tool({id='read', exposure='direct',
    handler=function(ctx,args) return ctx.settings.marker end})
  loom.register_context(function(ctx,input)
    if ctx.settings.marker=='keep-me' then return {input.messages[#input.messages]} end
    return input.messages
  end)
  plugin:subscribe({id='audit', types={'tool.result_received','job.finished'}},
    function(ctx,event) return {observed=event.id,marker=ctx.settings.marker} end)
end"""
GROUP = json.dumps(
    ["subscription", "qa", json.dumps(["checks", "audit"], separators=(",", ":"))],
    separators=(",", ":"),
)


def admin(app, method, path, body=None):
    return app.api(method, path, body, token="admin-token")


def install(app):
    admin(app, "POST", "plugins/checks/versions", {"version": "1", "code": PLUGIN})
    admin(
        app,
        "POST",
        "plugins",
        {
            "id": "checks",
            "version": "1",
            "package": "checks",
            "enabled": True,
            "owner": "qa",
        },
    )
    admin(app, "PATCH", "settings/checks", {"marker": "keep-me"})
    admin(
        app,
        "POST",
        "agents",
        {
            "id": "inspector",
            "context_plugin": "checks",
            "tools": [{"tool": "checks.read"}],
            "grants": {"plugins": ["checks"], "tools": ["checks.read"]},
        },
    )


def submit(app, peer, url):
    admin(
        app,
        "POST",
        "mcp/connections",
        {
            "instance": "checks",
            "id": "ci",
            "url": url + "/ci",
            "imports": [{"name": "submit", "exposure": "direct"}],
        },
    )
    admin(app, "POST", "mcp/connections/checks/ci/refresh", {})
    tool = "checks.ci.submit"
    admin(
        app,
        "POST",
        "agents",
        {
            "id": "review",
            "tools": [{"tool": tool}],
            "grants": {"tools": [tool]},
        },
    )
    sid = app.api("POST", "sessions", {"agent_id": "review"})["id"]
    peer.steps.append(("checks_dci_dsubmit", {}))
    rid = app.send(sid, "Submit CI; analyze its final error.")["run_id"]
    app.wait(rid, ("waiting",), timeout=10)
    call = next(
        c for c in app.api("GET", f"runs/{rid}/tool-calls") if c["tool_id"] == tool
    )
    assert call["job_id"] == "T42" and peer.counts["ci.submit"] == 1
    return rid, call["id"]


def publish(app):
    return app.api(
        "POST", "events", {"source": "ci", "type": "job.finished"}, token="source-token"
    )["id"]


def versions(app):
    paths = [
        "packages/checks/1/plugin.yaml",
        "packages/checks/1/plugin.lua",
        "plugins/checks/instance.yaml",
    ]
    return {
        name: hashlib.sha256((app.home / name).read_bytes()).hexdigest()
        for name in paths
    }


def committed(app, eid):
    return {
        row[0]
        for row in query(app, "SELECT consumer FROM consumed WHERE event_id=?", eid)
    }


def pending(app, gate, eid):
    if gate:
        entries = gate.references(eid)
        return {
            group
            for group in ("runtime", GROUP)
            if any(
                gate.redis("XPENDING", gate.stream, group, row, row, 1)
                for row in entries
            )
        }
    return {
        r[0]
        for r in query(
            app,
            """SELECT p.consumer FROM local_bus_pending p
        JOIN outbox o ON o.seq=p.seq WHERE o.event_id=?""",
            eid,
        )
    }


@contextmanager
def fault(app, gate, after_commit, call):
    """Hold only transport delivery/ACK. Never manufacture a receipt or advance progress."""
    if gate:

        def blocked(cmd):
            if after_commit:
                return cmd[0] == "XACK" and cmd[1] == gate.stream
            return (
                cmd[0] == "XADD"
                and cmd[1] == gate.stream
                and bool(
                    query(
                        app,
                        """SELECT 1 FROM objects WHERE kind='event' AND id=?
                    AND json_extract(doc,'$.tool_call_id')=?
                    AND json_extract(doc,'$.type')='tool.result_received'""",
                        cmd[-1],
                        call,
                    )
                )
            )

        gate.arm(blocked)
        try:
            yield
        finally:
            gate.arm(lambda cmd: False)
    else:
        operation, row = ("DELETE", "OLD") if after_commit else ("INSERT", "NEW")
        with closing(sqlite3.connect(app.home / "state" / "loom.db")) as db:
            db.execute(f"""CREATE TRIGGER upgrade_transport_gate BEFORE {operation} ON local_bus_pending
                WHEN EXISTS (SELECT 1 FROM outbox o JOIN objects e ON o.event_id=e.id
                    WHERE o.seq={row}.seq AND e.kind='event'
                    AND json_extract(e.doc,'$.type')='tool.result_received')
                BEGIN SELECT RAISE(ABORT,'test-only transport boundary'); END""")
            try:
                yield
            finally:
                db.execute("DROP TRIGGER upgrade_transport_gate")


class Upgrade(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.old = Path(os.environ["LOOM_TEST_OLD_BIN"]).resolve(strict=True)
        cls.new = Path(os.environ["LOOM_TEST_BIN"]).resolve(strict=True)
        cls.digests = [
            hashlib.sha256(p.read_bytes()).hexdigest() for p in (cls.old, cls.new)
        ]
        if cls.digests[0] == cls.digests[1]:
            raise RuntimeError("two distinct binaries are required")

    def exercise_plugin(self, app, peer):
        sid = app.api("POST", "sessions", {"agent_id": "inspector"})["id"]
        old = app.api("POST", "events", {"content": "OMIT_ME_VIA_HOOK"})["id"]
        app.api(
            "POST",
            f"events/{old}/deliveries",
            {
                "target": {"session_id": sid},
                "action": "attach",
            },
        )
        peer.steps.append(("checks_dread", {}))
        rid = app.send(sid, "READ_INSTANCE_MARKER")["run_id"]
        self.assertEqual(app.wait(rid, timeout=10)["status"], "completed")
        calls = app.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual(
            [(c["tool_id"], c["result"]) for c in calls], [("checks.read", "keep-me")]
        )
        first = json.dumps(app.api("GET", f"runs/{rid}/model-calls")[0]["messages"])
        self.assertIn("READ_INSTANCE_MARKER", first)
        self.assertNotIn("OMIT_ME_VIA_HOOK", first)

    def observe(self, app, eid):
        result = eventually(lambda: audit(app, "checks", eid), bool, timeout=20)
        self.assertEqual(result["result"], {"observed": eid, "marker": "keep-me"})
        rows = query(
            app,
            """SELECT rowid FROM subscription_results WHERE event_id=?
                  AND json_extract(result,'$.plugin_instance')='checks'""",
            eid,
        )
        self.assertEqual(len(rows), 1)
        return rows[0][0]

    def check(self, redis, after_commit):
        env = {
            k: v
            for k, v in os.environ.items()
            if k not in {"LOOM_DATABASE_URL", "LOOM_OI_PEERS", "LOOM_OI_EXECUTORS"}
        }
        env["LOOM_TEST_BIN"] = str(self.old)
        with (
            patch.dict(os.environ, env, clear=True),
            deployment(redis=redis) as (app, gate, peer, url),
        ):
            install(app)
            self.exercise_plugin(app, peer)
            first = publish(app)
            old_row = self.observe(app, first)
            before = versions(app)
            rid, cid = submit(app, peer, url)
            initial_pid = app.proc.pid
            with fault(app, gate, after_commit, cid):
                eid = report(app, cid)
                if gate:
                    self.assertTrue(gate.hit.wait(5))
                if after_commit:
                    committed_row = self.observe(app, eid)
                    self.assertEqual(app.wait(rid, timeout=12)["status"], "completed")
                    self.assertTrue({"runtime", GROUP} <= committed(app, eid))
                    self.assertTrue({"runtime", GROUP} <= pending(app, gate, eid))
                else:
                    self.assertFalse(committed(app, eid))
                    self.assertIsNone(audit(app, "checks", eid))
                    self.assertEqual(app.api("GET", f"runs/{rid}")["status"], "waiting")
                    if gate:
                        self.assertEqual(gate.references(eid), [])
                    else:
                        self.assertFalse(pending(app, gate, eid))
                self.assertEqual(
                    len(query(app, "SELECT 1 FROM outbox WHERE event_id=?", eid)), 1
                )
                app.stop()
            os.environ["LOOM_TEST_BIN"] = str(self.new)
            app.env.update(LOOM_ROLE="api", LOOM_TEST_BIN=str(self.new))
            app.start()
            self.assertNotEqual(initial_pid, app.proc.pid)
            self.assertEqual(
                app.api("GET", "/health")["event_bus"], "redis" if gate else "local"
            )
            with worker_processes(app, 2):
                self.assertEqual(app.wait(rid, timeout=35)["status"], "completed")
                row = self.observe(app, eid)
                if after_commit:
                    self.assertEqual(committed_row, row)
                if gate:
                    # Force a second reference, not a second business event.
                    duplicate = gate.redis("XADD", gate.stream, "*", "event_id", eid)

                    def drained():
                        rows = [
                            dict(zip(r[::2], r[1::2]))
                            for r in gate.redis("XINFO", "GROUPS", gate.stream)
                        ]
                        return {
                            r[b"name"].decode()
                            for r in rows
                            if r[b"pending"] == b"0"
                            and tuple(map(int, r[b"last-delivered-id"].split(b"-")))
                            >= tuple(map(int, duplicate.split(b"-")))
                        }

                    eventually(
                        drained, lambda groups: {"runtime", GROUP} <= groups, timeout=30
                    )
                eventually(lambda: pending(app, gate, eid), lambda p: not p, timeout=30)
                self.assertEqual(self.observe(app, eid), row)
                self.assertEqual(self.observe(app, first), old_row)
                self.assertEqual(report(app, cid), eid)
                self.assertTrue({"runtime", GROUP} <= committed(app, eid))
                self.assertEqual(peer.counts["ci.submit"], 1)
                wakes = app.api("GET", "events?type=run.wait_satisfied")
                self.assertEqual(len([e for e in wakes if e.get("run_id") == rid]), 1)
                models = app.api("GET", f"runs/{rid}/model-calls")
                self.assertEqual(len(models), 2)
                self.assertIn("FINAL_REPORT E421", json.dumps(models[1]["messages"]))
                self.assertEqual(before, versions(app))
                self.assertEqual(
                    admin(app, "GET", "settings/checks")["marker"], "keep-me"
                )
                self.exercise_plugin(app, peer)
                self.observe(app, publish(app))
                admin(app, "PATCH", "plugins/checks", {"enabled": False})
                disabled = publish(app)
                eventually(
                    lambda: committed(app, disabled), lambda groups: "runtime" in groups
                )
                self.assertIsNone(audit(app, "checks", disabled))
                self.assertFalse(
                    any(
                        t["id"] == "checks.read"
                        for t in app.api("GET", "agents/inspector/tools")
                    )
                )
                # A model cannot re-use the old direct name after disablement.
                sid = app.api("POST", "sessions", {"agent_id": "inspector"})["id"]
                peer.steps.append(("checks_dread", {}))
                blocked = app.send(sid, "Try disabled plugin")["run_id"]
                app.wait(blocked, timeout=10)
                self.assertFalse(
                    any(
                        c.get("result") == "keep-me"
                        for c in app.api("GET", f"runs/{blocked}/tool-calls")
                    )
                )
                print(
                    json.dumps(
                        {
                            "old_sha256": self.digests[0],
                            "new_sha256": self.digests[1],
                            "bus": "redis" if gate else "local",
                            "after_commit": after_commit,
                            "run": rid,
                            "event": eid,
                            "subscription_result": row,
                        }
                    ),
                    flush=True,
                )

    def test_local_before_distribution(self):
        self.check(False, False)

    def test_local_before_ack(self):
        self.check(False, True)

    @requires_redis
    def test_redis_before_distribution(self):
        self.check(True, False)

    @requires_redis
    def test_redis_before_ack(self):
        self.check(True, True)


if __name__ == "__main__":
    unittest.main(verbosity=2)
