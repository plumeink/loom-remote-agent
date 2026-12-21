"""A real harness, local host plugin and fixture model. No external dependencies."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import tempfile
from threading import Thread
import unittest

from acceptance_context import Provider, answer, tool
from harness import Instance


class HostTools(unittest.TestCase):
    def setUp(self):
        self.provider = Provider()
        self.addCleanup(self.provider.stop)
        self.requests = []
        self.secret = "fixture-host-secret"
        self.respond = lambda n: (200, {"message": "confirmed"})
        self.context_header = False
        host = self

        class Endpoint(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                host.requests.append((self.path, self.headers.get("Authorization"),
                                      self.headers.get("Idempotency-Key"), data))
                code, result = host.respond(len(host.requests))
                body = json.dumps(result).encode()
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                if host.context_header:
                    self.send_header("Loom-Host-Context", "1")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        server = ThreadingHTTPServer(("127.0.0.1", 0), Endpoint)
        Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.url = f"http://127.0.0.1:{server.server_port}/internal/tools"
        self.group = [{
            "id":f"device.item_{i:02}", "deferred":True,
            "toolset":f"devices{i // 6}", "toolset_description":"模拟设备",
            "description":f"选择第 {i} 个设备",
            "input_schema":{"type":"object","properties":{"mode":{"type":"string"}}},
        } for i in range(54)]
        self.app = Instance({
            "LOOM_DEFAULT_MODEL": "fixture",
            "LOOM_MODEL_ROUTES": json.dumps({"fixture": {
                "model": "fixture",
                "base_url": f"http://127.0.0.1:{self.provider.http.server_port}/v1",
            }}),
            "FIXTURE_HOST_AUTH": self.secret,
            "LOOM_HOST_TOOLS_JSON": json.dumps([{
                "url": self.url, "token_env": "FIXTURE_HOST_AUTH", "owner": "qa",
                "tools": [{
                    "id": "send_main_message", "description": "Send a message",
                    "input_schema": {
                        "type": "object", "required": ["text"],
                        "properties": {"text": {"type": "string"}},
                        "additionalProperties": False,
                    },
                }, *self.group],
            }]),
        })
        self.addCleanup(self.app.__exit__, None, None, None)
        self.api = self.app.api
        self.api("POST", "agents", {"id": "main", "tools": [{"tool":"send_main_message"}]})
        self.sid = self.api("POST", "sessions", {"agent_id": "main"})["id"]

    def no_secrets(self, value):
        text = json.dumps(value)
        for secret in (self.secret, "FIXTURE_HOST_AUTH", self.url):
            self.assertNotIn(secret, text)

    def invoke(self, **kwargs):
        responses = iter([tool("send_umain_umessage", kwargs), answer("done")])
        self.provider.respond = lambda _: next(responses)
        self.rid = self.app.send(self.sid, "invoke")["run_id"]
        self.assertEqual(self.app.wait(self.rid, timeout=15)["status"], "completed")
        call, = self.api("GET", f"runs/{self.rid}/tool-calls")
        self.assertIn("send_umain_umessage", [t["function"]["name"] for t in self.provider.calls[0]["tools"]])
        self.assertFalse(self.provider.errors)
        self.no_secrets([call, self.provider.calls, self.api("GET", "agents/main/tools")])
        return call

    def test_identity_and_retry(self):
        self.respond = lambda n: (503, {}) if n == 1 else (200, {"sent": "ok"})
        call = self.invoke(text="Hello")
        self.assertEqual(call["status"], "completed", call)
        self.assertEqual(call["result"], {"sent": "ok"})
        self.assertEqual(self.requests, [("/internal/tools", "Bearer " + self.secret, call["id"], {
            "owner": "qa", "agent_id": "main", "session_id": self.sid, "run_id": self.rid,
            "tool_call_id": call["id"], "tool_id": "send_main_message", "arguments": {"text": "Hello"},
        })] * 2)

    def test_large_file_registration_is_startup_only(self):
        self.app.stop()
        with tempfile.TemporaryDirectory(prefix="trusted-tools-") as root:
            path = Path(root).resolve() / "host.json"
            document = json.loads(self.app.env["LOOM_HOST_TOOLS_JSON"])
            members = document[0]["tools"]
            members.extend(dict(self.group[0], id=f"device.extra_{i:03}") for i in range(200))
            raw = json.dumps(document, ensure_ascii=False)
            self.assertGreater(len(raw.encode("utf-16-le")), 2 * 32767)
            path.write_text(raw, encoding="utf8")
            path.chmod(0o600)
            self.app.env["LOOM_HOST_TOOLS_FILE"] = str(path)
            with self.assertRaisesRegex(RuntimeError, "mutually exclusive"):
                self.app.start()
            del self.app.env["LOOM_HOST_TOOLS_JSON"]
            self.app.start()
        call = self.invoke(text="from file")
        self.assertEqual(call["status"], "completed", call)
        self.assertEqual(len(self.requests), 1)
        self.assertNotIn("trusted-tools-", json.dumps([call, self.provider.calls]))
        self.assertNotIn("device.extra_000", json.dumps(self.api("GET", "agents/main/tools")))

    def test_progressive_direct_calls_and_worker_grants(self):
        self.api("PATCH", "agents/main", {"tools":[
            {"tool":"send_main_message"}, *[{"tool":t["id"]} for t in self.group],
        ]})
        names = lambda p: [t["function"]["name"] for t in p["tools"]]
        answers = iter([
            tool("search_tools", {"query":"devices5","limit":5}),
            tool("device_ditem_u31", {"mode":"read"}),
            tool("search_tools", {"query":"device.item_45"}),
            tool("device_ditem_u45", {"mode":"read"}),
            answer("done"),
        ])
        self.provider.respond = lambda p: next(answers)
        run = self.app.wait(self.app.send(self.sid,"choose")["run_id"],timeout=15)
        self.assertEqual(run["status"],"completed",run)
        self.assertFalse(self.provider.errors,self.provider.errors)
        initial, first, _, second, _ = self.provider.calls
        self.assertIn("search_tools", names(initial))
        self.assertIn("devices5", json.dumps(initial["tools"]))
        self.assertNotIn("device.item_31", json.dumps(initial))
        self.assertIn("send_umain_umessage", names(initial))
        self.assertFalse(any(n.startswith("device_d") for n in names(initial)))
        self.assertEqual([n for n in names(first) if n.startswith("device_d")],
                         [f"device_ditem_u{i}" for i in range(30,35)])
        self.assertIn("device_ditem_u45",names(second))
        self.assertEqual([r[-1]["tool_id"] for r in self.requests], ["device.item_31","device.item_45"])
        self.provider.respond=lambda p:answer("new Run")
        self.app.wait(self.app.send(self.sid,"again")["run_id"],timeout=15)
        self.assertFalse(any(n.startswith("device_d") for n in names(self.provider.calls[-1])))
        self.api("POST","agents",{"id":"worker","tools":[self.group[0]["id"]]})
        sid=self.api("POST","sessions",{"agent_id":"worker"})["id"]
        self.app.wait(self.app.send(sid,"worker")["run_id"],timeout=15)
        worker=names(self.provider.calls[-1])
        self.assertIn("device_ditem_u00",worker)
        self.assertNotIn("device_ditem_u01",worker)
        self.no_secrets(self.provider.calls)

    def nominated_run(self, respond):
        self.api("PATCH", "agents/main", {"tools": [t["id"] for t in self.group]})
        text = "请用 device.item_31 检查一次。"
        event = self.api("POST", "events", {
            "source": "user", "type": "one.channel.message_observed", "content": text,
            "payload": {"channel": "one", "text": text},
            "host_context": {"data": {}, "discovery_hint": "device.item_31"},
        })
        self.provider.respond = respond
        delivery = self.api("POST", f"events/{event['id']}/deliveries",
                            {"target": {"session_id": self.sid}, "action": "start_run"})
        run = self.app.wait(delivery["run_id"], timeout=15)
        self.assertEqual(run["status"], "completed", run)
        self.assertFalse(self.provider.errors)
        return run

    def test_host_nomination_expires_after_one_request(self):
        # A repeated guess on the next request must not reach the host.
        name = "device_ditem_u31"
        answers = iter([tool(name, {"mode": "read"}), tool(name, {"mode": "read"}), answer("done")])
        run = self.nominated_run(lambda p: next(answers))
        names = [[t["function"]["name"] for t in p["tools"] if t["function"]["name"].startswith("device_d")]
                 for p in self.provider.calls]
        self.assertEqual(names, [[name], [], []])
        self.assertNotIn("discovery_hint", json.dumps(self.provider.calls))
        self.assertEqual([r[-1]["tool_id"] for r in self.requests], ["device.item_31"])
        self.assertFalse(run.get("disclosed_host_tools"))

    def test_host_nomination_cannot_survive_revocation_before_dispatch(self):
        def respond(payload):
            if len(self.provider.calls) == 1:
                self.api("PATCH", "agents/main", {"tools": []})
                return tool("device_ditem_u31", {"mode": "read"})
            return answer("done")

        run = self.nominated_run(respond)
        self.assertIn("device_ditem_u31", [t["function"]["name"] for t in self.provider.calls[0]["tools"]])
        call, = self.api("GET", f"runs/{run['id']}/tool-calls")
        self.assertEqual(call["status"], "failed")
        self.assertFalse(self.requests)

    def test_authorized_snapshot_replaces_only_the_current_input_after_a_batch(self):
        self.context_header = True
        self.respond = lambda n: (200, {
            "result": {"observed": n}, "host_context": {
                "source": "fixture", "data": {"current": f"snapshot-{n}"},
                "discovery_hint": "device.item_12",
            },
        })
        batch = tool("device_ditem_u31", {"mode": "read"})
        message = batch["choices"][0]["message"]
        message["tool_calls"].extend(tool("device_ditem_u31", {"mode": "next"})["choices"][0]["message"]["tool_calls"])
        responses = iter([batch, answer("done")])
        run = self.nominated_run(lambda p: next(responses))
        calls = self.api("GET", f"runs/{run['id']}/tool-calls")
        self.assertEqual([c["result"] for c in calls], [{"observed": 1}, {"observed": 2}])
        self.assertEqual(calls[0]["step"], calls[1]["step"])
        initial, updated = self.provider.calls
        messages = updated["messages"]
        self.assertEqual([m for m in initial["messages"] if m["role"] == "user"],
                         [m for m in messages if m["role"] == "user"])
        self.assertNotIn("snapshot-1", json.dumps(updated))
        self.assertNotIn("discovery_hint", json.dumps(updated))
        self.assertNotIn("device_ditem_u12", json.dumps(updated))
        status, = [json.loads(m["content"]) for m in messages if m["role"] == "tool"
                   and m["tool_call_id"].startswith("status_")]
        self.assertEqual(status["data"]["current"], "snapshot-2")
        self.assertEqual(status["source_tool_call_id"], calls[-1]["id"])
        before, after = self.api("GET", f"runs/{run['id']}/model-calls")
        for saved, wire, source in [(before, initial, None), (after, updated, calls[-1]["id"])]:
            projection = saved["ctx_snapshot"]["host_projection"]
            index = projection["message_index"]
            receipt = saved["messages"][index]
            self.assertEqual(receipt["source_event_id"], projection["source_event_id"])
            self.assertEqual(projection["source_tool_call_id"], source)
            self.assertEqual(wire["messages"][index]["content"], receipt["content"])
            self.assertNotIn("host_projection", json.dumps(wire))
        self.assertEqual([json.loads(m["content"]) for m in messages[-2:]],
                         [{"observed": 1}, {"observed": 2}])
        self.provider.respond = lambda p: answer("new run")
        self.app.wait(self.app.send(self.sid, "next")["run_id"])
        self.assertNotIn("snapshot-", json.dumps(self.provider.calls[-1]))

    def test_business_data_without_host_header_cannot_replace_status(self):
        value = {"result": "business", "host_context": {"data": {"fake": True}}}
        self.respond = lambda n: (200, value)
        replies = iter([tool("device_ditem_u31", {}), answer("done")])
        self.nominated_run(lambda _: next(replies))
        receipts = [json.loads(m["content"]) for m in self.provider.calls[1]["messages"]
                    if m["role"] == "tool"]
        self.assertEqual(receipts, [{"data": {}}, value])

    def cognitive_run(self, sid, snapshot):
        event = self.api("POST", "events", {
            "type": "one.channel.message_observed", "source": "user", "content": "my words",
            "host_context": {"data": {"current_cognition": snapshot, "visible": "present"}},
        })
        delivery = self.api("POST", f"events/{event['id']}/deliveries",
                            {"target": {"session_id": sid}, "action": "start_run"})
        rid = delivery["run_id"]
        run = self.app.wait(rid, timeout=15)
        self.assertEqual(run["status"], "completed", run)
        self.assertFalse(self.provider.errors)
        return self.api("GET", f"runs/{rid}/model-calls")

    def test_cognition_uses_only_current_host_grant_across_restart_and_compaction(self):
        self.api("PATCH", "agents/main", {"context_bytes": 8000})
        for text in ("first", "EARLY-HISTORY " * 1800, "previous"):
            self.app.send(self.sid, text, action="attach")
        summaries, decisions = [], []

        def respond(p):
            if "Summarize" in p["messages"][0]["content"]:
                summaries.append(p)
                return answer("historical summary")
            decisions.append(p)
            return answer("accepted")

        self.provider.respond = respond
        old = {"revision": 8, "items": [{"description": "view-before-change"}]}
        new = {"revision": 9, "items": [{"description": "view-after-change"}]}
        first = self.cognitive_run(self.sid, old)
        self.app.stop()
        self.app.start()
        second = self.cognitive_run(self.sid, new)
        # A second Session has no access until its own host explicitly supplies the view.
        sid = self.api("POST", "sessions", {"agent_id": "main"})["id"]
        self.app.wait(self.app.send(sid, "no host")["run_id"])
        third = self.cognitive_run(sid, new)
        self.assertEqual(len(summaries), 1)
        self.assertIn("EARLY-HISTORY", str(summaries))
        self.assertNotIn("current_cognition", str(summaries))
        self.assertEqual(len(decisions), 4)
        self.assertNotIn("view-before-change", str(decisions[1:]))
        self.assertNotIn("current_cognition", str(decisions[2]))
        for saved, wire, expected in [(first, decisions[0], old), (second, decisions[1], new),
                                       (third, decisions[3], new)]:
            call, = [c for c in saved if c["reason"] != "compaction"]
            projection = call["ctx_snapshot"]["host_projection"]
            self.assertEqual(projection["cognition_revision"], expected["revision"])
            self.assertNotIn("items", projection)
            messages = wire["messages"]
            self.assertEqual(messages[-1]["content"], "my words")
            self.assertNotIn("view-", messages[0]["content"])
            view = json.loads(messages[projection["message_index"]]["content"])
            self.assertEqual(view["data"]["current_cognition"], expected)

    def test_late_or_conflicting_update_cannot_restore_withdrawn_cognition(self):
        self.context_header = True
        v1 = {"revision": 1, "items": ["withdrawn"]}
        v2 = {"revision": 2, "items": []}
        bad = {"revision": 2, "items": ["inconsistent"]}
        v3 = {"revision": 3, "items": ["successor"]}
        revisions = [v2, v1, bad, v3]
        self.respond = lambda n: (200, {
            "result": {"read": n},
            "host_context": {"data": {"observation": n, "current_cognition": revisions[n-1]}},
        })
        replies = iter([tool("send_umain_umessage", {"text": "observe"}) for _ in revisions]
                       + [answer("done")])
        self.provider.respond = lambda _: next(replies)
        calls = self.cognitive_run(self.sid, v1)
        self.assertEqual(len(calls), 5)
        for i, expected in enumerate([v1, v2, None, None, v3]):
            projection = calls[i]["ctx_snapshot"]["host_projection"]
            wire = self.provider.calls[i]["messages"]
            status = json.loads(wire[projection["message_index"]]["content"])
            self.assertEqual(status["data"].get("current_cognition"), expected)
            self.assertEqual(projection.get("cognition_revision"), expected and expected["revision"])
            if i:
                self.assertEqual(status["data"]["observation"], i)
                self.assertEqual(json.loads(wire[-1]["content"]), {"read": i})
                self.assertNotIn("withdrawn", str(wire))
            self.assertNotIn("inconsistent", str(wire))

    def test_model_switch_uses_current_authorized_event(self):
        view = {"revision": 12, "items": ["retained-observation"]}
        self.cognitive_run(self.sid, view)
        self.app.stop()
        routes = json.loads(self.app.env["LOOM_MODEL_ROUTES"])
        routes["fixture"]["model"] = "changed-model"
        self.app.env["LOOM_MODEL_ROUTES"] = json.dumps(routes)
        self.app.start()
        self.cognitive_run(self.sid, view)
        self.app.wait(self.app.send(self.sid, "no snapshot")["run_id"])
        before, after, ordinary = self.provider.calls
        self.assertEqual([before["model"], after["model"]], ["fixture", "changed-model"])
        for payload in (before, after):
            self.assertEqual(str(payload).count("retained-observation"), 1)
        self.assertNotIn("retained-observation", str(ordinary))

    def test_malformed_cognition_does_not_replace_other_observations(self):
        call, = self.cognitive_run(self.sid, {"revision": -1, "items": ["unavailable"]})
        projection = call["ctx_snapshot"]["host_projection"]
        self.assertNotIn("cognition_revision", projection)
        wire = self.provider.calls[0]["messages"]
        self.assertNotIn("unavailable", str(wire))
        receipt = json.loads(wire[projection["message_index"]]["content"])
        self.assertEqual(receipt["data"], {"visible": "present"})

    def test_new_host_input_without_observations_retires_the_previous_environment(self):
        # The first input points to a candidate, not its contents. No tool ID
        # appears in the user's words. Only an actual authorized read resolves it.
        self.api("PATCH", "agents/main", {"tools": ["ask_user", "device.item_31"]})
        self.context_header = True
        self.respond = lambda _: (200, {
            "result": {"reading": "17 C"},
            "host_context": {"data": {"environment": [{"ref": "sensor-84", "ver": 2}]}},
        })
        replies = iter([tool("device_ditem_u31", {"mode": "sensor-84"}),
                        tool("ask_uuser", {"question": "Which location next?"}),
                        answer("done")])
        self.provider.respond = lambda _: next(replies)
        event = self.api("POST", "events", {
            "source": "user", "type": "one.channel.message_observed", "content": "Check the room.",
            "host_context": {"data": {"environment": [{"ref": "sensor-84", "ver": 1}]}},
        })
        rid = self.api("POST", f"events/{event['id']}/deliveries", {
            "target": {"session_id": self.sid}, "action": "start_run",
        })["run_id"]
        self.assertEqual(self.app.wait(rid, ("waiting", "failed"), timeout=15)["status"], "waiting")
        read, question = self.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual(read["tool_id"], "device.item_31")
        self.assertEqual(read["result"], {"reading": "17 C"})
        self.app.stop()
        self.app.start()
        # The new host observation failed. A real receipt remains history, but
        # the old host projection must not silently become current again.
        update = self.api("POST", "events", {
            "source": "user", "type": "one.channel.message_observed", "content": "The garage.",
        })
        self.api("POST", f"events/{update['id']}/deliveries", {
            "target": {"session_id": self.sid}, "action": "add_input",
            "run_id": rid, "question_id": question["id"],
        })
        self.assertEqual(self.app.wait(rid, timeout=15)["output"], "done")
        initial, refreshed, final = self.provider.calls
        self.assertIn("device_ditem_u31", [t["function"]["name"] for t in initial["tools"]])
        self.assertNotIn("17 C", json.dumps(initial))
        for call, version in [(initial, 1), (refreshed, 2)]:
            status, = [json.loads(m["content"]) for m in call["messages"] if m["role"] == "tool"
                       and m["tool_call_id"].startswith("status_")]
            self.assertEqual(status["data"]["environment"], [{"ref": "sensor-84", "ver": version}])
        self.assertEqual(status["source_tool_call_id"], read["id"])
        self.assertNotIn("context_status", json.dumps(final))
        self.assertIn("17 C", json.dumps(final))
        self.assertEqual([m["content"] for m in final["messages"] if m["role"] == "user"],
                         ["Check the room.", "The garage."])
        self.assertEqual(len(self.requests), 1)
        self.assertFalse(self.provider.errors)

    def test_retried_read_and_ordinary_sibling_preserve_one_trusted_replacement(self):
        business = {"host_context": {"data": {"claim": "untrusted"}}}

        def read(n):
            if n == 1:
                return 503, {}
            self.context_header = n == 2
            if self.context_header:
                return 200, {"result": {"read": True}, "host_context": {
                    "data": {"references": ["old-v3"], "constraints": ["private"]},
                    "source_tool_call_id": "forged",
                }}
            return 200, business

        self.respond = read
        batch = tool("device_ditem_u31", {"mode": "first"})
        batch["choices"][0]["message"]["tool_calls"].extend(
            tool("device_ditem_u31", {"mode": "second"})["choices"][0]["message"]["tool_calls"])
        replies = iter([batch, answer("done")])
        run = self.nominated_run(lambda _: next(replies))
        first, second = self.api("GET", f"runs/{run['id']}/tool-calls")
        self.assertEqual([r[2] for r in self.requests], [first["id"], first["id"], second["id"]])
        initial, updated = self.provider.calls
        self.assertNotIn("old-v3", json.dumps(initial))
        receipts = [json.loads(m["content"]) for m in updated["messages"] if m["role"] == "tool"]
        self.assertEqual(receipts, [
            {"source_tool_call_id": first["id"],
             "data": {"references": ["old-v3"], "constraints": ["private"]}},
            {"read": True}, business,
        ])

    def test_revocation_before_model_request_discards_the_host_snapshot(self):
        self.context_header = True
        def revoke(_):
            self.api("PATCH", "agents/main", {"tools": []})
            return 200, {"result": {"ok": True}, "host_context": {"data": {"private": "revoked"}}}
        self.respond = revoke
        replies = iter([tool("device_ditem_u31", {}), answer("done")])
        self.nominated_run(lambda _: next(replies))
        updated = self.provider.calls[-1]
        self.assertNotIn("revoked", json.dumps(updated))
        self.assertNotIn("context_status", json.dumps(updated))
        self.assertEqual(json.loads(updated["messages"][-1]["content"]), {"ok": True})

    def test_revocation_during_retry_does_not_resubmit_old_observation(self):
        self.context_header = True
        self.respond = lambda _: (200, {
            "result": {"ok": True}, "host_context": {"data": {"ref": "opaque-v7"}},
        })

        def respond(payload):
            if len(self.provider.calls) == 1:
                return tool("device_ditem_u31", {})
            self.api("PATCH", "agents/main", {"tools": []})
            return 503

        self.api("PATCH", "agents/main", {"tools": [t["id"] for t in self.group]})
        event = self.api("POST", "events", {
            "source": "user", "type": "one.message", "content": "check device.item_31",
            "host_context": {"data": {}, "discovery_hint": "device.item_31"},
        })
        self.provider.respond = respond
        rid = self.api("POST", f"events/{event['id']}/deliveries", {
            "target": {"session_id": self.sid}, "action": "start_run",
        })["run_id"]
        self.assertEqual(self.app.wait(rid, timeout=15)["status"], "failed")
        self.assertFalse(self.provider.errors)
        self.assertEqual(len(self.requests), 1)
        initial, rejected = self.provider.calls
        self.assertNotIn("opaque-v7", json.dumps(initial))
        self.assertIn("opaque-v7", json.dumps(rejected))
        last = self.api("GET", f"runs/{rid}/model-calls")[-1]
        self.assertFalse(last["retryable"])
        self.assertIn("host projection", last["error"])

    def test_regrant_requires_fresh_evidence_before_restoring_status(self):
        self.context_header = True

        def revoke(_):
            self.api("PATCH", "agents/main", {"tools": []})
            return 200, {"result": {"ok": True}, "host_context": {"data": {"revoked": True}}}

        def respond(_):
            if len(self.provider.calls) == 1:
                return tool("device_ditem_u31", {})
            if len(self.provider.calls) == 2:
                self.api("PATCH", "agents/main", {"tools": [t["id"] for t in self.group]})
                return tool("search_tools", {"query": "device.item_31"})
            return answer("done")

        self.respond = revoke
        self.nominated_run(respond)
        initial, denied, regranted = self.provider.calls
        self.assertIn("context_status", json.dumps(initial))
        self.assertNotIn("context_status", json.dumps([denied, regranted]))
        self.assertIn("device_ditem_u31", [t["function"]["name"] for t in regranted["tools"]])

    def test_progress_cannot_publish_a_partial_batch_after_restart(self):
        self.app.stop()
        job = self.app.home / "tools" / "ci"
        job.mkdir(parents=True)
        (job / "tool.yaml").write_text(json.dumps({
            "id": "ci", "handler": "handler.lua", "exposure": "direct",
            "input_schema": {"type": "object"}, "allowed_agents": ["main"],
        }), encoding="utf8")
        (job / "handler.lua").write_text(
            'return function(ctx,args) return {status="accepted",job_id="T42"} end',
            encoding="utf8")
        self.app.start()
        self.api("PATCH", "agents/main", {"tools": ["device.item_31", "home.ci"]})
        self.context_header = True
        self.respond = lambda _: (200, {
            "result": {"observed": True}, "host_context": {"data": {"revision": "e17-v3"}},
        })
        batch = tool("device_ditem_u31", {"mode": "read"})
        batch["choices"][0]["message"]["tool_calls"].extend(
            tool("home_dci", {})["choices"][0]["message"]["tool_calls"])
        replies = iter([batch, answer("waiting for T42"), answer("done")])
        self.provider.respond = lambda _: next(replies)
        event = self.api("POST", "events", {
            "type": "one.channel.message_observed", "content": "check",
            "host_context": {"data": {"revision": "initial-snapshot"}},
        })
        rid = self.api("POST", f"events/{event['id']}/deliveries",
                       {"target": {"session_id": self.sid}, "action": "start_run"})["run_id"]
        self.app.wait(rid, ("waiting",), timeout=10)
        self.app.stop()
        self.app.start()
        self.app.send(self.sid, "status?", action="add_input", run_id=rid, respond_now=True)
        state = self.app.wait(rid, ("waiting",), timeout=10)
        self.assertEqual(state["progress"], "waiting for T42")
        first, pending = self.api("GET", f"runs/{rid}/tool-calls")
        self.api("POST", f"tool-calls/{pending['id']}/results",
                 {"job_id": "T42", "status": "completed", "result": "confirmed"},
                 token="source-token", key="done")
        self.assertEqual(self.app.wait(rid, timeout=10)["output"], "done")
        initial, progress, final = self.provider.calls
        self.assertIn("initial-snapshot", json.dumps(initial))
        self.assertNotIn("context_status", json.dumps(progress))
        self.assertNotIn("initial-snapshot", json.dumps(final))
        self.assertIn("e17-v3", json.dumps(final))
        self.assertIn(first["id"], json.dumps(final))
        self.assertIn("confirmed", json.dumps(final))
        self.assertEqual(len(self.requests), 1)

    def test_repeated_batch_pauses_discovery_and_final_turn_keeps_observations(self):
        self.api("PATCH", "agents/main", {"tools": [t["id"] for t in self.group], "max_rounds": 5})
        find = lambda: tool("search_tools", {"query": "device.item_31"})
        repeat = find()
        repeat["choices"][0]["message"]["tool_calls"].extend(find()["choices"][0]["message"]["tool_calls"])
        read = tool("device_ditem_u31", {"mode": "read"})
        read["choices"][0]["message"].update(content="unverified draft", reasoning_content="private continuation")
        replies = iter([find(), repeat, read, tool("device_ditem_u31", {"mode": "next"}), answer("verified")])
        self.provider.respond = lambda _: next(replies)
        run = self.app.wait(self.app.send(self.sid, "inspect")["run_id"])
        self.assertEqual(run["output"], "verified")
        _, _, paused, last_tools, final = self.provider.calls
        for m in paused["messages"][-2:]:
            self.assertTrue(json.loads(m["content"])["unchanged"])
        for request in (paused, last_tools):
            names = [t["function"]["name"] for t in request["tools"]]
            self.assertIn("device_ditem_u31", names)
            self.assertNotIn("search_tools", names)
        self.assertIn("Two model rounds remain", last_tools["messages"][0]["content"])
        self.assertFalse(final.get("tools"))
        for text in ("search_tools", "unverified draft", "private continuation"):
            self.assertNotIn(text, json.dumps(final))
        self.assertEqual([m["role"] for m in final["messages"][-4:]], ["assistant", "tool"] * 2)
        self.assertIn("confirmed", final["messages"][-1]["content"])
        self.assertEqual(len(self.requests), 2)

    def test_invalid_final_turn_is_incomplete_and_never_dispatches(self):
        self.api("PATCH", "agents/main", {"max_rounds": 1})
        for invalid in (answer("<｜DSML｜invoke>bad"), tool("send_umain_umessage", {"text": "bad"})):
            invalid["usage"] = {"total_tokens": 7}
            self.provider.respond = lambda p: invalid
            run = self.app.wait(self.app.send(self.sid, "finish")["run_id"])
            self.assertEqual(run["status"], "failed")
            self.assertEqual(run["stop_reason"], "no valid final response")
            self.assertFalse(run.get("output"))
            self.assertFalse(self.requests)
            self.assertEqual(self.api("GET", f"runs/{run['id']}/tool-calls"), [])
            self.assertEqual(self.api("GET", f"runs/{run['id']}/usage")["tokens"]["total"], 14)

    def test_repair_of_a_rejected_final_turn_never_repeats_a_side_effect(self):
        self.api("PATCH", "agents/main", {"max_rounds": 2})
        replies = iter([
            tool("send_umain_umessage", {"text": "original"}),
            answer("<｜DSML｜invoke>rejected-draft"),
            answer("confirmed once"),
        ])
        self.provider.respond = lambda _: next(replies)
        run = self.app.wait(self.app.send(self.sid, "invoke")["run_id"])
        self.assertEqual(run["output"], "confirmed once")
        _, first, repair = self.provider.calls
        self.assertEqual(first["messages"][-1]["role"], "tool")
        self.assertFalse(repair.get("tools"))
        self.assertFalse(any(m.get("tool_calls") or m["role"] == "tool" for m in repair["messages"]))
        self.assertIn("previous response was rejected", repair["messages"][0]["content"])
        self.assertIn("confirmed", repair["messages"][-1]["content"])
        self.assertNotIn("rejected-draft", json.dumps(repair))
        self.assertEqual(len(self.requests), 1)
        self.assertEqual(len(self.api("GET", f"runs/{run['id']}/tool-calls")), 1)

    def test_deepseek_closes_with_data_instead_of_a_native_tool_continuation(self):
        self.app.stop()
        routes = json.loads(self.app.env["LOOM_MODEL_ROUTES"])
        routes["fixture"]["model"] = "deepseek-fixture"
        self.app.env["LOOM_MODEL_ROUTES"] = json.dumps(routes)
        self.app.start()
        self.api("PATCH", "agents/main", {"max_rounds": 2})

        def respond(payload):
            if payload.get("tools"):
                reply = tool("device_ditem_u31", {"mode": "read"})
                reply["choices"][0]["message"].update(content="draft", reasoning_content="fixture-marker")
                return reply
            if any(m.get("tool_calls") or m["role"] == "tool" for m in payload["messages"]):
                return answer("<｜DSML｜invoke>must not run")
            return answer("done")

        run = self.nominated_run(respond)
        self.assertEqual(run["output"], "done")
        initial, final = self.provider.calls
        self.assertTrue(initial["tools"])
        self.assertFalse(final.get("tools"))
        messages = [m for m in final["messages"] if m["role"] != "system"]
        self.assertEqual([m["role"] for m in messages], ["user"] * 3)
        self.assertIn("device.item_31", messages[1]["content"])
        for idx, name in [(0, "context_status"), (2, "device_ditem_u31")]:
            block = messages[idx]["content"]
            record = json.loads(block[block.index("{"):])
            self.assertEqual(record["requests"][0]["operation"], name)
            self.assertEqual(record["requests"][0]["id"], record["receipts"][0]["id"])
        self.assertIn("confirmed", messages[2]["content"])
        self.assertNotIn("draft", messages[2]["content"])
        self.assertEqual(len(self.requests), 1)
        saved = self.api("GET", f"runs/{run['id']}/model-calls")[-1]
        self.assertEqual(saved["reason"], "round_limit_summary")
        self.assertEqual(saved["messages"][-1]["role"], "tool")
        self.assertEqual(saved["messages"][-2]["tool_calls"][0]["id"], saved["messages"][-1]["tool_call_id"])
        self.assertNotIn("fixture-marker", json.dumps([final, run["output"]]))

    def test_discovery_rechecks_revocations(self):
        self.api("PATCH","agents/main",{"tools":[t["id"] for t in self.group]})
        def respond(payload):
            if len(self.provider.calls)==1:
                self.api("PATCH","agents/main",{"tools":[]})
                return tool("search_tools", {"query":"device.item_45"})
            return answer("done")
        self.provider.respond=respond
        run=self.app.wait(self.app.send(self.sid,"lookup")["run_id"],timeout=15)
        self.assertEqual(run["status"],"completed")
        call,=self.api("GET",f"runs/{run['id']}/tool-calls")
        self.assertEqual(call["result"]["items"],[])
        self.assertFalse(self.requests)

    def test_explicit_grant_required(self):
        self.api("POST", "agents", {"id":"other", "tools":[{"toolset":"loom.daily"}]})
        self.assertNotIn("send_main_message", [t["id"] for t in self.api("GET", "agents/other/tools")])
        self.api("PATCH", "agents/main", {"tools":[]})
        self.assertNotIn("send_main_message", [t["id"] for t in self.api("GET", "agents/main/tools")])
        self.api("POST", "agents", {"id":"outsider"}, token="other-token")
        self.assertNotIn("send_main_message", [t["id"] for t in self.api("GET", "agents/outsider/tools", token="other-token")])

    def test_invalid_args_not_dispatched(self):
        self.assertEqual(self.invoke(text="x", owner="another")["status"], "failed")
        self.assertFalse(self.requests)

    def test_rejection_is_terminal(self):
        self.respond = lambda n: (403, {"reason": self.secret})
        self.assertEqual(self.invoke(text="x")["status"], "failed")
        self.assertEqual(len(self.requests), 1)

    def test_unknown_outcome_bounded_and_redacted(self):
        self.respond = lambda n: (200, {"authorization": "Bearer " + self.secret})
        call = self.invoke(text="x")
        self.assertEqual(call["status"], "failed")
        self.assertEqual(call["recovery_status"], "outcome_unknown")
        self.assertEqual(len(self.requests), 3)


if __name__ == "__main__":
    unittest.main()
