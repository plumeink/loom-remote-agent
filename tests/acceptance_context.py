"""API acceptance for context, Goal, suggestions and Notes with a local provider.

The isolated Code Mode fixtures require cargo build --features legacy-fixtures.
Run with that test binary: python tests/acceptance_context.py -v
"""

import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
import sqlite3
from threading import Event, Thread
import time
import unittest
from urllib.error import HTTPError
from uuid import uuid4

from harness import Instance, ROOT


def answer(text):
    return {
        "choices": [
            {"finish_reason": "stop", "message": {"role": "assistant", "content": text}}
        ]
    }


def tool(name, args):
    call = {
        "id": "call_" + uuid4().hex,
        "type": "function",
        "function": {"name": name, "arguments": json.dumps(args)},
    }
    return {
        "choices": [
            {
                "finish_reason": "tool_calls",
                "message": {"role": "assistant", "content": None, "tool_calls": [call]},
            }
        ]
    }


class Provider:
    def __init__(self):
        self.calls = []
        self.errors = []
        self.respond = lambda payload: answer("fixture reply")
        provider = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                if self.path != "/v1/chat/completions":
                    self.send_error(404)
                    return
                payload = json.loads(
                    self.rfile.read(int(self.headers["Content-Length"]))
                )
                provider.calls.append(payload)
                try:
                    result = provider.respond(payload)
                    status = result if isinstance(result, int) else 200
                    body = json.dumps(
                        {} if isinstance(result, int) else result
                    ).encode()
                except Exception as exc:
                    provider.errors.append(exc)
                    body, status = b"{}", 500
                try:
                    self.send_response(status)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError):
                    pass

        self.http = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = Thread(target=self.http.serve_forever, daemon=True)
        self.thread.start()

    def stop(self):
        self.http.shutdown()
        self.http.server_close()
        self.thread.join()


class ContextAcceptance(unittest.TestCase):
    def setUp(self):
        self.provider = Provider()
        self.addCleanup(self.provider.stop)
        port = self.provider.http.server_address[1]
        routes = {
            name: {
                "base_url": f"http://127.0.0.1:{port}/v1",
                "model": name,
                "images": name != "text",
            }
            for name in ("primary", "backup", "text")
        }
        self.app = Instance(
            {
                "LOOM_MODEL_ROUTES": json.dumps(routes),
                "LOOM_DEFAULT_MODEL": "primary",
                "LOOM_NOTE_THRESHOLD": "1000",
                "LOOM_NOTE_READ_BUDGET": "6000",
            },
            start=False,
        )
        self.addCleanup(self.app.__exit__, None, None, None)
        local = self.app.home / "tools" / "ci"
        local.mkdir(parents=True)
        (local / "tool.yaml").write_text(
            json.dumps(
                {
                    "id": "ci",
                    "handler": "handler.lua",
                    "exposure": "direct",
                    "input_schema": {"type": "object"},
                    "allowed_agents": ["agent"],
                }
            ),
            encoding="utf8",
        )
        (local / "handler.lua").write_text(
            'return function(ctx,args) return {status="accepted",job_id="T42"} end',
            encoding="utf8",
        )
        self.app.start()
        self.app.api(
            "POST",
            "agents",
            {
                "id": "agent",
                "model": {"default": "primary", "fallbacks": ["backup"]},
                "tools": [{"toolset": "loom.daily"}, {"tool": "home.ci"}],
            },
        )
        self.sid = self.session()

    def tearDown(self):
        self.assertEqual(self.provider.errors, [])

    def session(self, agent="agent"):
        return self.app.api("POST", "sessions", {"agent_id": agent})["id"]

    def run_wait(self, text, *, sid=None, status="completed", **fields):
        rid = self.app.send(sid or self.sid, text, **fields)["run_id"]
        result = self.app.wait(rid, (status, "failed", "cancelled"), timeout=10)
        self.assertEqual(
            result["status"], status, result.get("error") or result.get("stop_reason")
        )
        return result

    def calls(self, run, kind="model"):
        return self.app.api("GET", f"runs/{run['id']}/{kind}-calls")

    def trace(self, case, **data):
        if os.getenv("LOOM_TEST_TRACE"):
            print(json.dumps({"case": case, **data}), flush=True)

    def history(self, sid=None):
        return self.app.api("GET", f"sessions/{sid or self.sid}/context/items")

    def test_stop_and_empty_continue_are_host_tool_pairs(self):
        path = f"sessions/{self.sid}/control"
        reached_model, release = Event(), Event()
        self.addCleanup(release.set)

        def delayed(_):
            reached_model.set()
            release.wait(10)
            return answer("late result after stop")

        self.provider.respond = delayed
        original = self.app.send(self.sid, "Continue checking ticket 42")["run_id"]
        self.assertTrue(reached_model.wait(5))
        start = {"action": "continue", "expected_previous_run_id": original}
        busy = self.app.api("POST", path, start, key="already-running")
        self.assertFalse(busy["applied"])
        self.assertEqual(busy["run_id"], original)
        stop = {"action": "stop", "run_id": original, "reason": "pause here"}
        stopped = self.app.api("POST", path, stop, key="stop")
        self.assertEqual(self.app.api("POST", path, stop, key="stop"), stopped)
        self.assertEqual(self.app.wait(original)["status"], "cancelled")
        self.assertEqual(self.app.api("POST", path, start, key="already-running"), busy)
        self.provider.respond = lambda _: answer("ticket checked")
        release.set()

        resumed = self.app.api("POST", path, start, key="resume")
        self.assertNotEqual(resumed["run_id"], original)
        finished = self.app.wait(resumed["run_id"], timeout=10)
        self.assertEqual(finished["output"], "ticket checked")
        self.assertEqual(self.app.api("POST", path, start, key="resume"), resumed)
        with self.assertRaises(HTTPError) as stale:
            self.app.api("POST", path, start, key="stale-tab")
        self.assertEqual(stale.exception.code, 409)
        stale.exception.close()
        with self.assertRaises(HTTPError) as unauthorized:
            self.app.api("POST", path, start, token="other-token", key="another-user")
        self.assertEqual(unauthorized.exception.code, 404)
        unauthorized.exception.close()
        history = self.history()
        self.assertEqual([h["role"] for h in history], ["user", "control", "control", "assistant"])
        messages = self.provider.calls[-1]["messages"]
        self.assertEqual([m["role"] for m in messages], ["system","user","assistant","tool","assistant","tool"])
        for index, (entry, response, action) in enumerate(zip(history[1:3], [stopped, resumed], ["stop", "continue"])):
            event_id = response["event_id"]
            self.assertEqual(entry["event_id"], event_id)
            assistant, receipt = messages[2+2*index:4+2*index]
            call, = assistant["tool_calls"]
            self.assertEqual(assistant["reasoning_content"], "")
            self.assertEqual(call["function"]["name"], "session_control")
            self.assertEqual(json.loads(call["function"]["arguments"])["action"], action)
            if action == "continue":
                self.assertIn("do not call it", json.loads(receipt["content"])["outcome"])
                self.assertNotIn("session_control", [
                    t["function"]["name"] for t in self.provider.calls[-1].get("tools", [])
                ])
            self.assertEqual((call["id"], receipt["tool_call_id"]), (event_id, event_id))
            event = self.app.api("GET", f"events/{event_id}")
            self.assertEqual((event["source"], event["type"], event["run_id"]), ("loom","run.control",response["run_id"]))
        self.assertEqual(self.calls(finished, "tool"), [])
        self.assertNotIn("late result after stop", json.dumps(history))

    def test_empty_session_can_run_without_creating_a_user_message(self):
        path = f"sessions/{self.sid}/control"
        with self.assertRaises(HTTPError) as missing:
            self.app.api("POST", path, {"action": "continue"})
        self.assertEqual(missing.exception.code, 400)
        missing.exception.close()
        resumed = self.app.api("POST", path, {"action":"continue","expected_previous_run_id": None}, key="start")
        self.assertEqual(self.app.wait(resumed["run_id"], timeout=10)["status"], "completed")
        self.assertEqual([m["role"] for m in self.provider.calls[0]["messages"]], ["system","assistant","tool"])

    def test_continue_uses_original_tool_call_and_its_late_receipt_once(self):
        old, tool_call = self.start_ci()
        control = f"sessions/{self.sid}/control"
        self.app.api("POST", control, {"action": "stop", "run_id": old["id"]}, key="stop")
        receipt = {"job_id": "T42", "detail": "completed once"}
        self.receipt(tool_call, receipt)
        self.provider.respond = lambda _: answer("T42 was completed")
        rid = self.app.api("POST", control, {"action": "continue"}, key="continue")["run_id"]
        new = self.app.wait(rid, timeout=10)
        self.assertEqual(new["output"], "T42 was completed")
        messages = self.provider.calls[-1]["messages"]
        self.assertEqual([m["role"] for m in messages], ["system","user","assistant","tool","assistant","tool","assistant","tool"])
        original_call = self.calls(old)[0]["message"]["tool_calls"][0]
        self.assertEqual(messages[2]["tool_calls"], [original_call])
        self.assertEqual(messages[3]["tool_call_id"], original_call["id"])
        self.assertEqual(json.loads(messages[3]["content"]), receipt)
        self.assertEqual(len(self.calls(old, "tool")), 1)
        self.assertEqual(self.calls(new, "tool"), [])

    def test_continue_rechecks_an_uploaded_image_before_reusing_it(self):
        data = base64.b64encode(b"\x89PNG\r\n\x1a\nfixture").decode()
        aid = self.app.api("POST", "attachments", {"mime_type":"image/png","data":data})["id"]
        self.run_wait([{"type":"attachment","attachment_id":aid}])
        original_image = self.provider.calls[-1]["messages"][1]
        control = f"sessions/{self.sid}/control"
        continued = self.app.api("POST", control, {"action":"continue"}, key="with-image")
        self.assertEqual(self.app.wait(continued["run_id"], timeout=10)["status"], "completed")
        self.assertEqual(self.provider.calls[-1]["messages"][1], original_image)
        self.app.api("DELETE", f"attachments/{aid}")
        deleted = self.app.api("POST", control, {"action":"continue"}, key="deleted-image")
        run = self.app.wait(deleted["run_id"], timeout=10)
        self.assertEqual(run["status"], "completed")
        parts = self.provider.calls[-1]["messages"][1]["content"]
        self.assertEqual(parts[0]["type"], "text")
        self.assertIn("unavailable", parts[0]["text"])

    def sample(self, run, version=None, token="user-token"):
        if version is None:
            version = self.app.api("GET", f"sessions/{self.sid}")["version"]
        return self.app.api(
            "POST",
            f"sessions/{self.sid}/suggestions",
            {"expected_version": version, "after_reply_id": run["id"]},
            token=token,
        )

    def note_call(self, name, *, sid=None, expected_status="completed", **arguments):
        code_args = ",".join(
            f"[{json.dumps(k)}]={json.dumps(v, ensure_ascii=False)}"
            for k, v in arguments.items()
        )
        sequence = iter(
            [
                tool(
                    "code_exec",
                    {"code": f'return tools.call("{name}", {{{code_args}}})'},
                ),
                answer("note operation completed"),
            ]
        )
        self.provider.respond = lambda payload: next(sequence)
        r = self.run_wait(name, sid=sid)
        c = next(c for c in self.calls(r, "tool") if c["tool_id"] == name)
        self.assertEqual(c["status"], expected_status, c.get("error"))
        return c["result"] if expected_status == "completed" else c["error"]

    def start_ci(self, **fields):
        self.provider.respond = lambda payload: tool(
            "home_dci", {"job_name": "发布验收"}
        )
        r = self.run_wait("start T42", status="waiting", **fields)
        c = next(c for c in self.calls(r, "tool") if c["tool_id"] == "home.ci")
        self.assertEqual(c["job_id"], "T42")
        return r, c

    def receipt(self, call, value, key=None):
        return self.app.api(
            "POST",
            f"tool-calls/{call['id']}/results",
            {"job_id": "T42", "status": "completed", "result": value},
            token="source-token",
            key=key or uuid4().hex,
        )

    def test_c01_one_event_two_deliveries(self):
        event = self.app.api("POST", "events", {"content": "build QA-715 failed"})
        address = f"events/{event['id']}/deliveries"
        archive = self.app.api(
            "POST", address, {"target": {"session_id": self.sid}, "action": "attach"}
        )
        investigate = self.app.api(
            "POST", address, {"target": {"agent_id": "agent"}, "action": "start_run"}
        )
        self.assertNotEqual(archive["id"], investigate["id"])
        self.assertEqual(len(self.app.api("GET", address)), 2)
        self.assertEqual(self.history()[0]["event_id"], event["id"])
        self.assertEqual(self.app.api("GET", f"sessions/{self.sid}/runs"), [])
        self.assertEqual(self.app.wait(investigate["run_id"])["status"], "completed")

    def test_c02_context_hook_and_sections_refreshed_without_new_session(self):
        def admin(method, path, value):
            return self.app.api(method, path, value, token="admin-token")

        select = """return function(loom)
          loom.register_context(function(ctx, input)
            local out = {}
            for _,m in ipairs(input.messages) do
              if m.content == 'C-marker' then out[#out+1]=m end
            end
            out[#out+1]={role='user',content='A-marker-edited'}
            out[#out+1]=input.messages[#input.messages]
            return out
          end)
        end"""
        admin("POST", "plugins/selector/versions", {"version": "1", "code": select})
        admin(
            "POST",
            "plugins",
            {
                "id": "selector",
                "package": "selector",
                "version": "1",
                "enabled": True,
                "allowed_agents": ["section-agent"],
            },
        )
        for version in ("1", "2"):
            source = f"return function(loom) loom.register_section({{id='guide',text='guide-v{version}'}}) end"
            admin(
                "POST", "plugins/guide/versions", {"version": version, "code": source}
            )
        admin(
            "POST",
            "plugins",
            {
                "id": "guide",
                "package": "guide",
                "version": "1",
                "enabled": True,
                "allowed_agents": ["section-agent"],
            },
        )
        self.app.api(
            "POST", "agents", {"id": "section-agent", "context_plugin": "selector"}
        )
        s = self.session("section-agent")
        for text in ("A-marker", "B-marker", "C-marker"):
            self.app.send(s, text, action="attach")
        first = self.run_wait("inspect", sid=s)
        initial = self.calls(first)[0]["messages"]
        self.assertIn("guide-v1", initial[0]["content"])
        self.assertEqual(
            [m["content"] for m in initial[1:]],
            ["C-marker", "A-marker-edited", "inspect"],
        )
        admin("PATCH", "plugins/guide", {"version": "2"})
        second = self.calls(self.run_wait("inspect again", sid=s))[0]["messages"]
        self.assertIn("guide-v2", second[0]["content"])
        self.assertNotIn("guide-v1", second[0]["content"])
        admin("PATCH", "plugins/guide", {"enabled": False})
        third = self.calls(self.run_wait("inspect last", sid=s))[0]["messages"]
        self.assertNotIn("guide-v", third[0]["content"])
        self.assertEqual(self.history(s)[0]["content"], "A-marker")
        self.assertEqual(self.calls(first)[0]["messages"], initial)

    def test_usage_includes_auxiliary_compaction_and_observes_its_progress(self):
        self.app.api("POST", "agents", {"id": "metered", "context_bytes": 900, "tools": []})
        sid = self.session("metered")
        path = f"sessions/{sid}/usage"
        initial = self.app.api("GET", path)
        self.assertEqual(initial["context"]["limit_bytes"], 900)
        for content in ("first", "old-material " * 200, "last"):
            self.app.send(sid, content, action="attach")
        entered, release = Event(), Event()

        def measured(payload):
            summarizing = "Summarize" in payload["messages"][0]["content"]
            if summarizing:
                entered.set()
                release.wait(8)
            response = answer("summary" if summarizing else "done")
            response["usage"] = {
                "prompt_tokens": 60, "completion_tokens": 3,
                "total_tokens": 63, "prompt_cache_hit_tokens": 40,
                "prompt_cache_miss_tokens": 20,
            }
            return response

        self.provider.respond = measured
        rid = self.app.send(sid, "review")["run_id"]
        try:
            self.assertTrue(entered.wait(5))
            working = self.app.api("GET", path)
            self.assertEqual(working["context"]["state"], "compacting")
            self.assertGreater(working["context"]["used_bytes"], 900)
        finally:
            release.set()
        self.assertEqual(self.app.wait(rid)["status"], "completed")
        final = self.app.api("GET", path)
        self.assertEqual(final["tokens"]["total"], 126)
        self.assertEqual(final["cache"]["hit_tokens"], 80)
        self.assertEqual(final["context"]["compactions"], 1)
        self.assertEqual(final["context"]["state"], "compacted")
        self.assertLessEqual(final["context"]["used_bytes"], 900)
        self.assertEqual(final["context"]["before_bytes"], working["context"]["used_bytes"])
        self.assertEqual(self.app.api("GET", f"runs/{rid}/usage")["tokens"], final["tokens"])
        self.assertEqual(len(self.app.api("GET", f"runs/{rid}/model-calls")), 1)
        self.app.stop()
        self.app.start()
        self.assertEqual(self.app.api("GET", path)["context"], final["context"])

    def prepare_background_compaction(self):
        self.app.api("PATCH", "agents/agent", {"context_bytes": 32000})
        for text in ("first", "PREWARM-ARCHIVE " * 1480, "latest"):
            self.app.send(self.sid, text, action="attach")
        return f"sessions/{self.sid}/usage"

    def test_background_compaction_does_not_block_or_duplicate_and_is_reused(self):
        path = self.prepare_background_compaction()
        entered, release = Event(), Event()
        summaries = []

        def respond(payload):
            messages = payload["messages"]
            summarizing = "Summarize" in messages[0]["content"]
            if summarizing:
                summaries.append(messages[1]["content"])
                entered.set()
                if not release.wait(20):
                    raise TimeoutError("background summary was not released")
            result = answer("precomputed digest" if summarizing else "ready")
            prompt = 100 if summarizing else 10
            result["usage"] = {
                "prompt_tokens": prompt, "completion_tokens": 1, "total_tokens": prompt + 1,
            }
            return result

        self.provider.respond = respond
        first_id = self.app.send(self.sid, "first question")["run_id"]
        try:
            self.assertTrue(entered.wait(5))
            first = self.app.wait(first_id, timeout=5)
            self.assertEqual(first["status"], "completed")
            self.assertEqual(first["output"], "ready")
            meter = self.app.api("GET", path)["context"]
            self.assertNotEqual(meter["state"], "compacting")
            self.assertEqual(meter["run_id"], first_id)
            self.assertGreaterEqual(meter["used_bytes"], 22400)
            self.assertLess(meter["used_bytes"], 32000)
            second = self.run_wait("second question")
            self.assertEqual(second["output"], "ready")
            for run in (first, second):
                self.assertIn("PREWARM-ARCHIVE", str(self.calls(run)[0]["messages"]))
            self.assertEqual(len(summaries), 1)
            self.assertIn("PREWARM-ARCHIVE", summaries[0])
            self.assertNotIn("first question", summaries[0])
            self.assertEqual(self.app.api("GET", path)["tokens"]["total"], 22)
        finally:
            release.set()

        deadline = time.monotonic() + 5
        while True:
            settled = self.app.api("GET", path)
            if settled["tokens"]["total"] != 22 or time.monotonic() >= deadline:
                break
            time.sleep(0.05)
        self.assertEqual(settled["tokens"]["total"], 22 + 101)
        self.assertEqual(settled["calls"]["total"], 3)
        self.assertEqual(settled["context"]["run_id"], second["id"])
        self.assertNotEqual(settled["context"]["state"], "compacting")
        self.assertEqual(self.app.api("GET", f"runs/{first_id}/usage")["tokens"]["total"], 112)

        checkpoint_ids = []
        for question in ("third question", "fourth question"):
            call = self.calls(self.run_wait(question))[0]
            self.assertNotIn("PREWARM-ARCHIVE", str(call["messages"]))
            self.assertIn("precomputed digest", str(call["messages"]))
            self.assertIn(question, call["messages"][-1]["content"])
            self.assertEqual(len(call["compaction_call_ids"]), 1)
            checkpoint_ids.extend(call["compaction_call_ids"])
        self.assertEqual(checkpoint_ids[0], checkpoint_ids[1])
        self.assertEqual(len(summaries), 1)
        final = self.app.api("GET", path)
        self.assertEqual(final["tokens"]["total"], 4 * 11 + 101)
        self.assertEqual(final["context"]["compactions"], 1)

    def restart_with_note_threshold(self, threshold):
        self.app.stop()
        self.app.env["LOOM_NOTE_THRESHOLD"] = str(threshold)
        self.app.start()

    def test_slow_summary_does_not_stall_a_burst_of_large_tool_results(self):
        # Exercise the model batch budget independently of storage folding.
        self.restart_with_note_threshold(200000)
        limit = 32000
        self.app.api("PATCH", "agents/agent", {"context_bytes": limit})
        release = Event()
        summaries, turns = [], []

        def respond(payload):
            if "Summarize" in payload["messages"][0]["content"]:
                summaries.append(payload)
                if not release.wait(25):
                    raise TimeoutError("summary blocked the tool loop")
                return answer("old tool results")
            turns.append(payload)
            if len(turns) <= 9:
                code = f'return {{n={len(turns)},data=string.rep("x", 27000)}}'
                return tool("code_exec", {"code": code})
            return answer("done")

        self.provider.respond = respond
        try:
            run = self.run_wait("keep the current receipt")
            self.assertEqual(run["output"], "done")
            self.assertEqual(len(summaries), 1)
            calls = self.calls(run)
            self.assertTrue(all(c["ctx_snapshot"]["used_bytes"] <= limit for c in calls))
            last = calls[-1]
            self.assertTrue(last["ctx_snapshot"]["shortened_receipts"])
            self.assertIn("keep the current receipt", str(last["messages"]))
            receipts = [m["content"] for m in last["messages"] if m["role"] == "tool"]
            self.assertEqual(len(receipts), 9)
            self.assertLess(len(receipts[0]), len(receipts[-1]))
            self.assertGreater(len(receipts[-1]), 3900)
            self.assertEqual(len(last["compaction_call_ids"]), 0)
            for i, text in enumerate(receipts, 1):
                ref = text.split("read_note ")[1].split("]")[0]
                note = self.app.api("GET", f"sessions/{self.sid}/notes/{ref.split(':')[-1]}")
                self.assertEqual(json.loads(note["body"]), {"n": i, "data": "x" * 27000})
        finally:
            release.set()

    def test_failed_background_compaction_leaves_foreground_and_history_intact(self):
        path = self.prepare_background_compaction()
        attempted = Event()

        def respond(payload):
            if "Summarize" in payload["messages"][0]["content"]:
                attempted.set()
                return 422
            return answer("foreground reply")

        self.provider.respond = respond
        first = self.run_wait("review")
        self.assertTrue(attempted.wait(5))
        second = self.run_wait("review again")
        for run in (first, second):
            self.assertEqual(run["output"], "foreground reply")
            call = self.calls(run)[0]
            self.assertIn("PREWARM-ARCHIVE", str(call["messages"]))
            self.assertEqual(call["compaction_call_ids"], [])
        self.assertEqual(self.app.api("GET", f"runs/{first['id']}/usage")["status"], "completed")
        meter = self.app.api("GET", path)["context"]
        self.assertEqual(meter["compactions"], 0)
        self.assertEqual(meter["state"], "observed")

    def test_compaction_reuses_history_across_tool_steps_and_runs(self):
        self.app.api("PATCH", "agents/agent", {"context_bytes": 8000})
        for text in ("first", "ARCHIVE-ONE " * 2000, "previous update"):
            self.app.send(self.sid, text, action="attach")
        summary_inputs, business_inputs = [], []

        def respond(payload):
            messages = payload["messages"]
            if "Summarize" in messages[0]["content"]:
                summary_inputs.append(messages[1]["content"])
                response = answer(f"archive digest {len(summary_inputs)}")
                prompt_tokens = 100
            else:
                business_inputs.append(messages)
                step = len(business_inputs)
                if step <= 2:
                    response = tool("code_exec", {"code": f'return "receipt-{step}"'})
                else:
                    response = answer("review complete")
                prompt_tokens = 10
            response["usage"] = {
                "prompt_tokens": prompt_tokens,
                "completion_tokens": 1,
                "total_tokens": prompt_tokens + 1,
            }
            return response

        self.provider.respond = respond
        first_run = self.run_wait("check twice")
        self.assertEqual(len(business_inputs), 3)
        for step in (1, 2):
            receipt = business_inputs[step][-1]
            self.assertEqual(receipt["role"], "tool")
            self.assertIn(f"receipt-{step}", receipt["content"])
        self.app.stop()
        self.app.start()
        next_run = self.run_wait("review again")
        self.assertEqual(
            len(summary_inputs), 1, "unchanged history was summarized again"
        )
        self.assertIn("ARCHIVE-ONE", summary_inputs[0])
        self.assertEqual(len(business_inputs), 4)
        first = business_inputs[0]
        summary_pos = next(
            i for i, m in enumerate(first) if "archive digest 1" in m["content"]
        )
        for messages in business_inputs:
            self.assertNotIn("ARCHIVE-ONE", str(messages))
            self.assertEqual(messages[: summary_pos + 1], first[: summary_pos + 1])
        self.assertIn("review again", business_inputs[-1][-1]["content"])
        usage = self.app.api("GET", f"sessions/{self.sid}/usage")
        self.assertEqual(usage["context"]["compactions"], 1)
        self.assertEqual(usage["tokens"]["total"], 101 + 4 * 11)
        for run, count in [(first_run, 4), (next_run, 1)]:
            run_usage = self.app.api("GET", f"runs/{run['id']}/usage")
            self.assertEqual(run_usage["calls"]["total"], count)

        self.app.send(self.sid, "ARCHIVE-TWO " * 2000, action="attach")
        self.run_wait("review new evidence")
        self.assertEqual(len(summary_inputs), 2)
        self.assertIn("ARCHIVE-TWO", summary_inputs[1])
        self.assertNotIn("ARCHIVE-ONE", summary_inputs[1])
        self.assertNotIn("archive digest 1", summary_inputs[1])
        self.assertIn("archive digest 1", str(business_inputs[-1]))
        self.assertIn("archive digest 2", str(business_inputs[-1]))
        self.assertIn("review new evidence", business_inputs[-1][-1]["content"])

    def test_tool_batch_bound_survives_history_reassembly(self):
        self.restart_with_note_threshold(200000)
        limit = 32000
        self.app.api("PATCH", "agents/agent", {"context_bytes": limit})
        batch = tool("code_exec", {"code": 'return {data=string.rep("蓝", 50000)}'})
        other = tool("code_exec", {"code": 'return {data=string.rep("甲", 50000)}'})
        calls = batch["choices"][0]["message"]["tool_calls"]
        calls.extend(other["choices"][0]["message"]["tool_calls"])
        calls[-1]["id"] = "second"
        replies = iter([batch, answer("done"), answer("reviewed")])
        self.provider.respond = lambda _: next(replies)
        run = self.run_wait("read twice")
        receipts = self.calls(run)[-1]["messages"][-2:]
        self.assertEqual([r["role"] for r in receipts], ["tool", "tool"])
        self.assertEqual([r["tool_call_id"] for r in receipts], [c["id"] for c in calls])
        original = self.calls(run, "tool")
        for call in original:
            self.assertGreater(len(str(call["result"])), 49000)
        review = self.run_wait("review")
        stored = [m for m in self.calls(review)[-1]["messages"] if m.get("source") == "tool_evidence"]
        self.assertEqual(len(stored), 2)
        for items in (receipts, stored):
            self.assertLessEqual(sum(len(json.dumps(m["content"], ensure_ascii=False).encode()) for m in items), limit // 8)
            for item in items:
                self.assertIn("truncated", item["content"])
                self.assertIn(f"note:{self.sid}:", item["content"])
        self.assertEqual(len(self.provider.calls), 3)
        # The small-window page itself must preserve the cursor rather than
        # externalizing a nested read_note receipt that the model cannot use.
        ref = receipts[0]["content"].split("read_note ")[1].split("]")[0]
        self.assertIn(ref, stored[0]["content"])
        first = self.note_call("read_note", note_ref=ref)
        self.assertGreater(first["size_bytes"], 149000)
        self.assertIn(first["next_cursor"], self.provider.calls[-1]["messages"][-1]["content"])
        second = self.note_call("read_note", note_ref=ref, cursor=first["next_cursor"])
        self.assertNotEqual(first["next_cursor"], second["next_cursor"])

    def test_parallel_note_pages_fit_the_actual_escaped_receipt_budget(self):
        body = "\\" * 992 + '"' * 992 + "蓝" * 500
        ref = self.note_call("write_note", description="escapes", body=body)["note_ref"]
        self.app.api("PATCH", "agents/agent", {"context_bytes": 32000})
        for count in (1, 4):
            code = f'return tools.call("read_note", {{note_ref="{ref}"}})'
            reply = tool("code_exec", {"code": code})
            batch = reply["choices"][0]["message"]["tool_calls"]
            for _ in range(1, count):
                batch.extend(tool("code_exec", {"code": code})["choices"][0]["message"]["tool_calls"])
            replies = iter([reply, answer("read")])
            self.provider.respond = lambda _: next(replies)
            self.run_wait("read pages")
            results = self.provider.calls[-1]["messages"][-count:]
            for item in results:
                self.assertEqual(item["role"], "tool")
                self.assertLessEqual(len(json.dumps(item["content"], ensure_ascii=False).encode()), 4000 // count)
                page = json.loads(item["content"])
                self.assertEqual(page["note_ref"], ref)
                self.assertTrue(page["next_cursor"])
                self.assertTrue(page["body"])
                self.assertTrue(body.startswith(page["body"]))

    def test_c03_c08_compress_evidence_and_fail_when_required_input_cannot_fit(self):
        self.app.api(
            "POST", "agents", {"id": "small", "context_bytes": 900, "tools": []}
        )
        sid = self.session("small")
        for evidence in ("initial", "obsolete-" * 200, "recent"):
            self.app.send(sid, evidence, action="attach")
        self.provider.respond = lambda p: answer(
            "summary-marker"
            if not p.get("tools") and "Summarize" in p["messages"][0]["content"]
            else "analysis"
        )
        run = self.run_wait("analyze only", sid=sid)
        call = self.calls(run)[-1]
        self.assertTrue(call["compressed_ranges"])
        self.assertIn(
            "summary-marker", json.dumps(call["messages"], ensure_ascii=False)
        )
        self.assertIn("analyze only", str(call["messages"]))
        self.assertIn("obsolete-", self.history(sid)[1]["content"])
        self.assertEqual(len(self.calls(run, "tool")), 0)
        goal = {"objective": "required-" * 300, "completion_condition": "report"}
        failed = self.run_wait(
            "oversize", sid=self.session("small"), goal=goal, status="failed"
        )
        self.assertIn("budget", failed["error"])

    def test_empty_continue_reuses_the_failed_compacted_request(self):
        self.app.api("PATCH", "agents/agent", {"context_bytes": 5000})
        for text in ("starting point", "old observation " * 700, "observation ended"):
            self.app.send(self.sid, text, action="attach")

        def fail_business_call(request):
            if "Summarize" in request["messages"][0]["content"]:
                return answer("The old observation is complete.")
            return 400

        self.provider.respond = fail_business_call
        failed = self.run_wait("Use the latest observation.", status="failed")
        frozen = self.provider.calls[-1]["messages"]
        self.assertTrue(self.calls(failed)[-1]["compressed_ranges"])
        before = len(self.provider.calls)
        self.provider.respond = lambda _: answer("Resumed.")
        resumed = self.app.api(
            "POST", f"sessions/{self.sid}/control",
            {"action": "continue", "expected_previous_run_id": failed["id"]}, key="resume-compacted"
        )
        self.assertEqual(self.app.wait(resumed["run_id"])["output"], "Resumed.")
        self.assertEqual(len(self.provider.calls), before + 1)
        messages = self.provider.calls[-1]["messages"]
        self.assertEqual(messages[:-2], frozen)
        self.assertEqual([m["role"] for m in messages[-2:]], ["assistant", "tool"])

    def test_c03_read_only_progress_with_an_outstanding_job(self):
        self.app.api("PATCH", "agents/agent", {"context_bytes": 3500})
        for line in ("first evidence", "historical event " * 600, "latest fact"):
            self.app.send(self.sid, line, action="attach")
        summaries = []

        def response(request):
            system = request["messages"][0]["content"]
            if "Summarize" in system:
                summaries.append(request)
                return answer("prior history condensed")
            if "read-only progress update" in system:
                self.assertNotIn("tools", request)
                return answer("T42 still running")
            if any("FINAL_REPORT" in str(m["content"]) for m in request["messages"]):
                return answer("final E421")
            return tool("home_dci", {"job_name": "发布验收"})

        self.provider.respond = response
        run = self.run_wait("只读分析现有报告。", status="waiting")
        call = next(c for c in self.calls(run, "tool") if c["tool_id"] == "home.ci")
        eid = self.app.api(
            "POST", "events", {"content": "先列出已知现象，仍不要重跑。"}
        )["id"]
        for _ in range(2):
            self.app.api(
                "POST",
                f"events/{eid}/deliveries",
                {
                    "action": "add_input",
                    "run_id": run["id"],
                    "respond_now": True,
                    "target": {"session_id": self.sid},
                },
                key="one-progress",
            )
        state = self.app.wait(run["id"], ("waiting", "failed"))
        self.assertEqual(state["status"], "waiting", state.get("error"))
        self.assertEqual(state["progress"], "T42 still running")
        self.assertEqual(
            [m["content"] for m in self.history() if m.get("status") == "progress"],
            ["T42 still running"],
        )
        calls = self.calls(run)
        self.assertEqual([c["reason"] for c in calls], ["input", "progress"])
        sample = calls[-1]
        self.assertTrue(sample["compaction_revision"])
        for required in ("只读分析", "仍不要重跑", call["id"], "T42", "accepted"):
            self.assertIn(required, json.dumps(sample["messages"], ensure_ascii=False))
        originals = [
            self.app.api("GET", f"events/{id}") for id in sample["compressed_events"]
        ]
        self.assertTrue(any("historical event" in doc["content"] for doc in originals))
        self.assertEqual(len(self.calls(run, "tool")), 1)
        self.receipt(call, "FINAL_REPORT E421")
        self.assertEqual(self.app.wait(run["id"])["output"], "final E421")
        self.assertEqual(len(self.calls(run, "tool")), 1)
        self.app.api(
            "PATCH", "plugins/compaction", {"enabled": False}, token="admin-token"
        )
        count = len(summaries)
        failed = self.run_wait("analyze history", status="failed")
        self.assertIn("compaction is disabled", failed["error"])
        self.assertEqual(len(summaries), count)
        blocked = self.app.api("GET", f"sessions/{self.sid}/usage")["context"]
        self.assertEqual(blocked["state"], "failed")
        self.assertGreater(blocked["used_bytes"], blocked["limit_bytes"])
        self.assertEqual(self.app.api("GET", f"runs/{failed['id']}/usage")["calls"]["total"], 0)

    def test_c04_branch_cut_and_late_report(self):
        for text in ("E1", "E2", "secret-after-cut"):
            self.app.send(self.sid, text, action="attach")
        parent, call = self.start_ci()
        child = self.app.api("POST", f"sessions/{self.sid}/branches", {"at": 2})
        self.assertEqual(child["parent_session_id"], self.sid)
        self.assertEqual(
            [m["content"] for m in self.history(child["id"])], ["E1", "E2"]
        )
        self.provider.respond = lambda payload: answer("report received")
        self.receipt(call, "parent report")
        self.assertEqual(self.app.wait(parent["id"])["status"], "completed")
        result = self.run_wait("child query", sid=child["id"])
        child_input = str(self.calls(result)[0]["messages"])
        self.assertNotIn("secret-after-cut", child_input)
        self.assertNotIn("parent report", child_input)
        self.assertEqual(len(self.calls(result, "tool")), 0)

    def test_c04_branch_inside_parent_summary_excludes_after_cut_facts(self):
        self.app.api(
            "POST", "agents", {"id": "small-branch", "context_bytes": 1600, "tools": []}
        )
        sid = self.session("small-branch")
        for text in [
            "independent opener",
            "E1-cut-marker",
            "E2-cut-marker",
            "E3-after-cut " + "closed work " * 350,
        ]:
            self.app.send(sid, text, action="attach")
        summarized = []

        def model(payload):
            if "Summarize" in payload["messages"][0]["content"]:
                history = json.loads(payload["messages"][1]["content"])
                summarized.extend(m["content"] for m in history)
                return answer(
                    "E1-cut-marker, E2-cut-marker and E3-after-cut; summary-only-private-suffix"
                )
            return answer("review finished")

        self.provider.respond = model
        parent = self.run_wait("review all three", sid=sid)
        saved = self.calls(parent)[-1]
        self.assertTrue(saved["compressed_ranges"])
        self.assertEqual(
            [text.split()[0] for text in summarized],
            ["E1-cut-marker", "E2-cut-marker", "E3-after-cut"],
        )
        self.assertIn("summary-only-private-suffix", str(saved["messages"]))
        items = self.history(sid)
        cut = next(
            i
            for i, entry in enumerate(items, start=1)
            if entry["content"] == "E2-cut-marker"
        )
        child = self.app.api("POST", f"sessions/{sid}/branches", {"at": cut})["id"]
        self.provider.respond = lambda p: answer("child review")
        child_run = self.run_wait("review inherited evidence", sid=child)
        saved_child = self.calls(child_run)[0]["messages"]
        actual = self.provider.calls[-1]["messages"]
        self.assertEqual(
            [(m["role"], m["content"]) for m in saved_child],
            [(m["role"], m["content"]) for m in actual],
        )
        self.assertIn("E1-cut-marker", str(actual))
        self.assertIn("E2-cut-marker", str(actual))
        self.assertNotIn("E3-after-cut", str(actual))
        self.assertNotIn("summary-only-private-suffix", str(actual))
        self.trace(
            "C04",
            parent=parent["id"],
            parent_model=saved["id"],
            child=child,
            child_run=child_run["id"],
        )

    def test_default_run_can_work_past_twenty_four_model_rounds(self):
        def respond(request):
            receipts = [m for m in request["messages"] if m["role"] == "tool"]
            if len(receipts) < 25:
                return tool("code_exec", {"code": f"return {len(receipts) + 1}"})
            return answer("all twenty-five checks complete")

        self.provider.respond = respond
        rid = self.app.send(self.sid, "run twenty-five checks")["run_id"]
        run = self.app.wait(rid, timeout=40)
        self.assertEqual(run["status"], "completed", run.get("stop_reason"))
        self.assertEqual(run["output"], "all twenty-five checks complete")
        self.assertEqual(len(self.calls(run)), 26)
        self.assertEqual(len(self.calls(run, "tool")), 25)

    def test_agent_limit_reserves_last_round_for_observed_progress_and_blocker(self):
        self.app.api("PATCH", "agents/agent", {"max_rounds": 3})
        report = "已读 47 条记录。后续检查缺少 Lua 代码。下一步用 code 字段重试。"

        def respond(request):
            receipts = [m for m in request["messages"] if m["role"] == "tool"]
            if not receipts:
                return tool("code_exec", {"code": 'return "read-47-records"'})
            if len(receipts) == 1:
                return tool("code_exec", {"return": "mistyped field"})
            self.assertFalse(request.get("tools"))
            self.assertIn("read-47-records", receipts[0]["content"])
            self.assertIn("requires Lua code", receipts[1]["content"])
            return answer(report)

        self.provider.respond = respond
        rid = self.app.send(self.sid, "inspect records")["run_id"]
        run = self.app.wait(rid)
        self.assertEqual(run["status"], "completed")
        self.assertEqual(run["output"], report)
        self.assertEqual(
            [call["reason"] for call in self.calls(run)],
            ["input", "tool_result", "round_limit_summary"],
        )
        self.assertEqual([c["status"] for c in self.calls(run, "tool")], ["completed", "failed"])
        self.assertEqual(self.history()[-1]["content"], report)

    def test_c05_c06_goal_continuation_budget_and_wait_cancel(self):
        goal = {
            "objective": "migrate twenty",
            "completion_condition": "twenty complete; tests pass",
        }
        steps = iter(
            [
                answer("fourteen complete"),
                tool("goal_complete", {"evidence": "twenty complete; tests pass"}),
                answer("final report"),
            ]
        )
        self.provider.respond = lambda p: next(steps)
        r = self.run_wait("migrate", goal=goal)
        calls = self.calls(r)
        self.assertEqual([c["reason"] for c in calls], ["input", "goal", "tool_result"])
        self.assertEqual(
            [sum(m.get("source") == "goal" for m in c["messages"]) for c in calls],
            [0, 1, 0],
        )
        self.assertEqual(
            [m["content"] for m in self.history() if m["role"] == "user"], ["migrate"]
        )
        self.assertTrue(
            all(goal["completion_condition"] in str(c["messages"]) for c in calls)
        )
        self.provider.respond = lambda p: answer("still working")
        stopped = self.run_wait(
            "continue", goal={**goal, "max_rounds": 2}, status="failed"
        )
        self.assertIn("budget", stopped["stop_reason"])
        limited_calls = self.calls(stopped)
        self.assertEqual(len(limited_calls), 2)
        self.assertFalse(limited_calls[-1]["tools"])
        self.assertEqual(limited_calls[-1]["reason"], "round_limit_summary")
        self.assertEqual(stopped["partial_result"], "still working")
        self.assertFalse(stopped.get("goal_completed"))
        self.assertEqual(self.history()[-1]["content"], "still working")
        waiting, call = self.start_ci(goal=goal)
        self.app.send(self.sid, "cancel", action="request_cancel", run_id=waiting["id"])
        self.receipt(call, "late report")
        self.assertEqual(self.app.wait(waiting["id"])["status"], "cancelled")
        self.assertEqual(len(self.calls(waiting)), 1)

    def test_c05_worker_crash_retries_same_compacted_continuation(self):
        self.app.stop()
        self.app.env["LOOM_WORK_LEASE_SECONDS"] = "2"
        self.app.start()
        self.app.api("PATCH", "agents/agent", {"context_bytes": 9000})
        for text in ("first", "completed steps " * 1800, "latest"):
            self.app.send(self.sid, text, action="attach")
        entered, release = Event(), Event()
        wire_attempts = []
        summaries = []

        def crash_window(payload):
            messages = payload["messages"]
            if "Summarize" in messages[0]["content"]:
                marker = "summary-" + uuid4().hex
                summaries.append(marker)
                return answer(marker)
            if messages[-1]["role"] == "tool":
                return answer("all twenty completed; full test report passed")
            if messages[-1]["content"].startswith("继续"):
                wire_attempts.append(messages)
                if not entered.is_set():
                    entered.set()
                    if not release.wait(6):
                        raise TimeoutError("continuation fixture not released")
                return tool(
                    "goal_complete", {"evidence": "verified 20 and passing report"}
                )
            return answer("fourteen completed")

        self.provider.respond = crash_window
        goal = {
            "objective": "migrate twenty",
            "completion_condition": "all twenty completed and passing report",
        }
        run_id = self.app.send(self.sid, "migration request", goal=goal)["run_id"]
        try:
            self.assertTrue(entered.wait(5))
            before = self.calls({"id": run_id})
            pending = next(c for c in before if c["reason"] == "goal")
            self.assertEqual(pending["status"], "pending")
            self.assertTrue(pending["compressed_ranges"])
            self.app.stop()
        finally:
            release.set()
        self.app.start()
        complete_run = self.app.wait(run_id, timeout=15)
        self.assertEqual(complete_run["status"], "completed", complete_run.get("error"))
        replayed = [c for c in self.calls(complete_run) if c["reason"] == "goal"]
        self.assertEqual([c["id"] for c in replayed], [pending["id"]])
        self.assertEqual(len(wire_attempts), 2)
        self.assertEqual(wire_attempts[0], wire_attempts[1])
        self.assertEqual(
            len([marker for marker in summaries if marker in str(wire_attempts[0])]), 1
        )
        self.assertEqual(
            sum(m.get("source") == "goal" for m in replayed[0]["messages"]), 1
        )
        self.assertEqual(self.history()[-1]["run_id"], run_id)
        self.assertEqual(len(self.app.api("GET", f"sessions/{self.sid}/runs")), 1)
        self.trace(
            "C05",
            run=run_id,
            continuation=pending["id"],
            actual_attempts=len(wire_attempts),
        )

    def test_pending_compaction_resumes_after_sibling_commits_same_source(self):
        self.app.stop()
        self.app.env.update(LOOM_WORKERS="2", LOOM_WORK_LEASE_SECONDS="2")
        self.app.start()
        # Both Runs select the same archive but keep their own current question.
        selector = """return function(loom)
          loom.register_context(function(ctx, input)
            local m = input.messages
            return {m[1], m[2], m[#m]}
          end)
        end"""
        self.app.api(
            "POST", "plugins/archive/versions", {"version": "1", "code": selector},
            token="admin-token",
        )
        self.app.api(
            "POST", "plugins",
            {"id": "archive", "package": "archive", "version": "1", "enabled": True,
             "allowed_agents": ["agent"]}, token="admin-token",
        )
        self.app.api(
            "PATCH", "agents/agent", {"context_bytes": 8000, "context_plugin": "archive"}
        )
        for text in ("start", "ARCHIVE " * 2000):
            self.app.send(self.sid, text, action="attach")
        entered, release = Event(), Event()
        inputs = []

        def respond(payload):
            messages = payload["messages"]
            if "Summarize" not in messages[0]["content"]:
                return answer("done")
            inputs.append(messages)
            attempt = len(inputs)
            if attempt == 1:
                entered.set()
                if not release.wait(20):
                    raise TimeoutError("blocked summary was not released")
            return answer(f"digest {attempt}")

        def receipt(run_id):
            with closing(sqlite3.connect(self.app.home / "state" / "loom.db")) as db:
                rows = db.execute(
                    "SELECT doc FROM objects WHERE kind='compaction_call' AND parent=?",
                    (run_id,),
                ).fetchall()
            self.assertEqual(len(rows), 1)
            return json.loads(rows[0][0])

        self.provider.respond = respond
        run_id = self.app.send(self.sid, "first request")["run_id"]
        try:
            self.assertTrue(entered.wait(5))
            pending = receipt(run_id)
            self.assertEqual(pending["status"], "pending")
            sibling = self.run_wait("second request")
            other = receipt(sibling["id"])
            self.assertEqual(other["status"], "completed")
            self.assertEqual(other["input_hash"], pending["input_hash"])
            self.assertNotEqual(other["id"], pending["id"])
            self.app.stop()
        finally:
            release.set()
        self.app.start()
        resumed = self.app.wait(run_id, timeout=15)
        self.assertEqual(resumed["status"], "completed", resumed.get("error"))
        saved = receipt(run_id)
        self.assertEqual(saved["id"], pending["id"])
        self.assertEqual(saved["status"], "completed")
        self.assertEqual(saved["provider_attempts"], 2)
        self.assertEqual(inputs, [inputs[0]] * 3)
        call = self.calls(resumed)[0]
        self.assertEqual(call["compaction_call_ids"], [pending["id"]])
        self.assertIn("digest 3", str(call["messages"]))

    def test_c07_repeated_receipt_resumes_goal_once(self):
        g = {"objective": "analyze T42", "completion_condition": "analyze failure"}
        self.app.api("PATCH", "agents/agent", {"context_bytes": 9000})
        for text in ("first", "closed migration steps " * 1500, "last"):
            self.app.send(self.sid, text, action="attach")

        def issue(payload):
            if "Summarize" in payload["messages"][0]["content"]:
                return answer("completed migration steps")
            return tool("home_dci", {"job_name": "发布验收"})

        self.provider.respond = issue
        r = self.run_wait("start T42", status="waiting", goal=g)
        call = next(c for c in self.calls(r, "tool") if c["tool_id"] == "home.ci")
        self.assertTrue(self.calls(r)[0]["compressed_ranges"])
        seq = iter(
            [tool("goal_complete", {"evidence": "read FAIL-42"}), answer("FAIL-42")]
        )
        self.provider.respond = lambda p: (
            answer("completed migration steps")
            if "Summarize" in p["messages"][0]["content"]
            else next(seq)
        )
        self.receipt(call, "FAIL-42")
        self.receipt(call, "FAIL-42")
        self.assertEqual(self.app.wait(r["id"])["status"], "completed")
        records = self.calls(r)
        resumed = records[1]
        self.assertEqual(resumed["reason"], "tool_result")
        self.assertTrue(resumed["compressed_ranges"])
        self.assertEqual(sum(m.get("source") == "goal" for m in resumed["messages"]), 0)
        self.assertIn("FAIL-42", str(resumed["messages"]))
        self.assertIn(g["completion_condition"], str(resumed["messages"]))
        self.assertEqual(len(records), 3)
        self.assertEqual(
            len([c for c in self.calls(r, "tool") if c["tool_id"] == "home.ci"]), 1
        )
        self.trace(
            "C07",
            run=r["id"],
            receipt_call=call["id"],
            resumed_model_call=resumed["id"],
        )

    def test_c08_change_or_cancel_during_compaction(self):
        self.app.api(
            "POST", "agents", {"id": "compacting", "context_bytes": 1200, "tools": []}
        )
        for action in ("add_input", "request_cancel"):
            s = self.session("compacting")
            for piece in ("first", "old material " * 200, "newest"):
                self.app.send(s, piece, action="attach")
            entered, release = Event(), Event()

            def reply(payload):
                first = payload["messages"][0]["content"]
                if "Summarize" in first:
                    if not entered.is_set():
                        entered.set()
                        if not release.wait(5):
                            raise TimeoutError("summary was not released")
                    return answer("old suggestion to rerun CI")
                if payload["messages"][-1]["role"] == "tool":
                    return answer("analysis complete")
                return tool("goal_complete", {"evidence": "analyzed without rerun"})

            self.provider.respond = reply
            g = {"objective": "analyze", "completion_condition": "deliver analysis"}
            rid = self.app.send(s, "inspect the report", goal=g)["run_id"]
            try:
                self.assertTrue(entered.wait(5))
                self.app.send(s, "analysis only; no rerun", action=action, run_id=rid)
            finally:
                release.set()
            result = self.app.wait(rid)
            calls = self.calls(result)
            if action == "add_input":
                self.assertEqual(
                    result["status"],
                    "completed",
                    result.get("error") or result.get("stop_reason"),
                )
                self.assertTrue(calls)
                self.assertIn("analysis only; no rerun", str(calls[0]["messages"]))
            else:
                self.assertEqual(result["status"], "cancelled")
                self.assertEqual(calls, [])
            self.assertEqual(self.calls(result, "tool"), [])

        sid = self.session("compacting")
        for piece in ("first", "prior T42 evidence " * 200, "latest report"):
            self.app.send(sid, piece, action="attach")
        attempts = []

        def reject_summary(payload):
            if "Summarize" not in payload["messages"][0]["content"]:
                raise AssertionError(
                    "business inference started after an unrecoverable compaction failure"
                )
            attempts.append(payload)
            return 422

        self.provider.respond = reject_summary
        failed = self.run_wait("analyze T42 only", sid=sid, goal=g, status="failed")
        self.assertIn("422", failed["error"])
        self.assertEqual(len(attempts), 1)
        self.assertEqual(self.calls(failed), [])
        self.assertEqual(self.calls(failed, "tool"), [])

    def test_automatic_suggestion_once_per_reply_with_recent_text(self):
        self.provider.respond = lambda p: answer("已记录")
        for text in ("old-marker", "第二轮", "第三轮"):
            self.run_wait(text)
        run = self.run_wait("开头" + "长" * 1500 + "结尾")
        history = self.history()
        self.provider.respond = lambda p: answer("再检查一次")
        path = f"sessions/{self.sid}/suggestions"
        body = {
            "expected_version": self.app.api("GET", f"sessions/{self.sid}")["version"],
            "after_reply_id": run["id"],
            "automatic": True,
        }
        before = len(self.provider.calls)
        with ThreadPoolExecutor(max_workers=2) as executor:
            requests = [executor.submit(self.app.api, "POST", path, body) for _ in range(2)]
            results = [r.result()["suggestion"] for r in requests]
        self.assertCountEqual(results, ["再检查一次", None])
        self.assertIsNone(self.app.api("POST", path, body)["suggestion"])
        self.assertEqual(len(self.provider.calls), before + 1)
        payload = self.provider.calls[-1]
        self.assertNotIn("tools", payload)
        recent = json.loads(payload["messages"][1]["content"])
        self.assertEqual(len(recent), 6)
        self.assertNotIn("old-marker", str(recent))
        self.assertEqual(recent[0]["content"], "第二轮")
        self.assertEqual(recent[-1]["content"], "已记录")
        clipped = recent[-2]["content"]
        self.assertEqual(len(clipped), 1024)
        self.assertTrue(clipped.startswith("开头") and clipped.endswith("结尾"))
        self.assertEqual(self.sample(run)["suggestion"], "再检查一次")
        self.assertEqual(len(self.provider.calls), before + 2)
        self.assertEqual(self.history(), history)

    def test_c09_c10_c11_suggestions_scope_stale_response_and_manual_send(self):
        event = self.app.api(
            "POST",
            "events",
            {"content": "private-sample-marker", "visibility": "agent"},
        )
        self.app.api(
            "POST",
            f"events/{event['id']}/deliveries",
            {"action": "attach", "target": {"session_id": self.sid}},
        )
        r = self.run_wait("committed locally")
        history = self.history()
        self.provider.respond = lambda p: answer("push it")
        self.assertEqual(self.sample(r)["suggestion"], "push it")
        self.assertEqual(self.history(), history)
        self.assertNotIn("private-sample-marker", str(self.provider.calls[-1]))
        self.assertNotIn("tools", self.provider.calls[-1])
        self.provider.respond = lambda p: tool("push", {})
        self.assertIsNone(self.sample(r)["suggestion"])
        self.assertEqual(self.calls(r, "tool"), [])
        entered, release = Event(), Event()

        def delay(p):
            if "Suggest one" in p["messages"][0]["content"]:
                entered.set()
                if not release.wait(5):
                    raise TimeoutError("suggestion fixture not released")
                return answer("push it")
            return answer("show diff")

        self.provider.respond = delay
        with ThreadPoolExecutor(max_workers=1) as executor:
            outstanding = executor.submit(self.sample, r)
            try:
                self.assertTrue(entered.wait(5))
                self.app.send(self.sid, "first show the diff")
            finally:
                release.set()
            self.assertIsNone(outstanding.result()["suggestion"])
        sent = [m["content"] for m in self.history() if m["role"] == "user"]
        self.assertIn("first show the diff", sent)
        self.assertNotIn("push it", sent)

    def test_c11_suggestion_permission_revocation_quota_timeout(self):
        def settings(user):
            self.app.api(
                "PATCH",
                "settings/composer-suggestions",
                {
                    "principals": {
                        "qa": {"reviewer": {"read_private": True}, "qa": user}
                    }
                },
                token="admin-token",
            )

        settings({"enabled": True, "max_samples_per_minute": 30})
        event = self.app.api(
            "POST", "events", {"content": "reviewer-only-build", "visibility": "agent"}
        )
        self.app.api(
            "POST",
            f"events/{event['id']}/deliveries",
            {"action": "attach", "target": {"session_id": self.sid}},
        )
        r = self.run_wait("committed")
        self.provider.respond = lambda p: answer(
            "reviewer-only-candidate"
            if "reviewer-only-build" in str(p)
            else "public candidate"
        )
        self.assertEqual(
            self.sample(r, token="inspector-token")["suggestion"],
            "reviewer-only-candidate",
        )
        self.assertEqual(self.sample(r)["suggestion"], "public candidate")
        entered, release = Event(), Event()

        def delayed(p):
            entered.set()
            release.wait(4)
            return answer("stale candidate")

        self.provider.respond = delayed
        with ThreadPoolExecutor(max_workers=1) as executor:
            outstanding = executor.submit(self.sample, r)
            try:
                self.assertTrue(entered.wait(4))
                settings({"enabled": False})
            finally:
                release.set()
            self.assertIsNone(outstanding.result()["suggestion"])
        settings({"enabled": True, "max_samples_per_minute": 0})
        count = len(self.provider.calls)
        self.assertIsNone(self.sample(r)["suggestion"])
        self.assertEqual(len(self.provider.calls), count)
        settings({"enabled": True, "max_samples_per_minute": 30, "timeout_ms": 100})
        entered.clear()
        release.clear()
        try:
            self.assertIsNone(self.sample(r)["suggestion"])
            self.assertTrue(entered.is_set())
        finally:
            release.set()
        self.assertEqual(self.app.api("GET", f"runs/{r['id']}")["output"], r["output"])
        self.assertEqual(self.calls(r, "tool"), [])

    def test_c11_private_material_and_persisted_summary_are_excluded_from_sampling(
        self,
    ):
        self.app.api(
            "POST",
            "agents",
            {"id": "small-private", "context_bytes": 1600, "tools": []},
        )
        self.sid = self.session("small-private")
        self.app.send(self.sid, "public opener", action="attach")
        e = self.app.api(
            "POST",
            "events",
            {
                "visibility": "agent",
                "content": "original-agent-only-marker " + "restricted log " * 300,
            },
        )
        self.app.api(
            "POST",
            f"events/{e['id']}/deliveries",
            {"action": "attach", "target": {"session_id": self.sid}},
        )

        def model(payload):
            if "Summarize" in payload["messages"][0]["content"]:
                source = payload["messages"][1]["content"]
                self.assertIn("original-agent-only-marker", source)
                return answer(
                    "original-agent-only-marker; derived-private-summary-only"
                )
            return answer("public reply")

        self.provider.respond = model
        r = self.run_wait("review")
        saved = self.calls(r)[-1]
        self.assertTrue(saved["compressed_ranges"])
        self.assertTrue(
            any(
                m.get("source") == "compaction"
                and "derived-private-summary-only" in m["content"]
                for m in saved["messages"]
            )
        )
        self.provider.respond = lambda p: answer("next public question")
        self.assertEqual(self.sample(r)["suggestion"], "next public question")
        sample = self.provider.calls[-1]["messages"]
        for marker in ("original-agent-only-marker", "derived-private-summary-only"):
            self.assertNotIn(marker, str(sample))
        self.assertIn("public reply", str(sample))
        self.trace("C11", run=r["id"], parent_model=saved["id"], private_event=e["id"])

    def test_c12_note_metadata_search_and_line_reads(self):
        first = self.note_call("write_note", description="Release.[one]", body="E421")
        cut = len(self.history())
        second = self.note_call(
            "write_note", description="Release.[two]", body="line1\nline2"
        )
        self.assertEqual(
            self.note_call("read_note", note_ref=first["note_ref"])["body"], "E421"
        )
        self.assertEqual(
            self.note_call("read_note", note_ref=second["note_ref"])["body"],
            "line1\nline2",
        )
        by_date = self.note_call("search_notes")["items"]
        self.assertEqual(
            [m["note_ref"] for m in by_date], [second["note_ref"], first["note_ref"]]
        )
        self.assertGreater(by_date[0]["created_at"], by_date[1]["created_at"])
        self.assertEqual([m["line_count"] for m in by_date], [2, 1])
        listed = self.note_call("search_notes", keyword="Release.[", limit=1)
        self.assertEqual(listed["items"][0]["note_ref"], second["note_ref"])
        self.assertNotIn("body", listed["items"][0])
        following = self.note_call(
            "search_notes", keyword="Release.[", cursor=listed["next_cursor"], limit=1
        )
        self.assertEqual(following["items"][0]["note_ref"], first["note_ref"])
        self.assertEqual(self.note_call("search_notes", keyword="E421")["items"], [])
        self.assertEqual(
            self.note_call("search_notes", keyword="release.[")["items"], []
        )
        self.assertEqual(
            self.note_call("read_note", note_ref=second["note_ref"], start_line=2)[
                "body"
            ],
            "line2",
        )
        matches = self.note_call(
            "read_note", note_ref=second["note_ref"], grep="line", start_line=2
        )["matches"]
        self.assertEqual([(m["line"], m["column_bytes"]) for m in matches], [(2, 1)])
        unrelated = self.session()
        self.assertIn(
            "outside this Session",
            self.note_call(
                "read_note",
                sid=unrelated,
                expected_status="failed",
                note_ref=first["note_ref"],
            ),
        )
        child = self.app.api("POST", f"sessions/{self.sid}/branches", {"at": cut})["id"]
        self.assertEqual(
            self.note_call("read_note", sid=child, note_ref=first["note_ref"])["body"],
            "E421",
        )
        self.assertIn(
            "outside this Session",
            self.note_call(
                "read_note",
                sid=child,
                expected_status="failed",
                note_ref=second["note_ref"],
            ),
        )

    def test_c12_note_grep_and_page_inside_one_long_utf8_line(self):
        needle = "错误.[42]"
        body = json.dumps(
            {"log": "界" * 3301 + needle + "甲" * 180 + needle + "乙" * 150},
            ensure_ascii=False,
        )
        note = self.note_call("write_note", description="CI output", body=body)
        ref = note["note_ref"]
        self.assertEqual(note["line_count"], 1)
        self.assertEqual(self.note_call("search_notes", keyword=needle)["items"], [])

        page = self.note_call("read_note", note_ref=ref)
        parts = [page["body"]]
        self.assertTrue(page["truncated"])
        self.assertNotIn(needle, page["body"])
        while page["next_cursor"]:
            page = self.note_call("read_note", note_ref=ref, cursor=page["next_cursor"])
            self.assertTrue(page["body"])
            parts.append(page["body"])
            self.assertLessEqual(len(parts), 4)
        self.assertFalse(page["truncated"])
        self.assertTrue(all(len(part.encode()) <= 6000 for part in parts))
        self.assertEqual("".join(parts), body)

        hit = self.note_call("read_note", note_ref=ref, grep=needle, limit=1)
        self.assertTrue(hit["truncated"])
        cursor = hit["next_cursor"]
        self.assertIn(
            "outside this Session",
            self.note_call(
                "read_note",
                sid=self.session(),
                expected_status="failed",
                note_ref=ref,
                cursor=cursor,
            ),
        )
        self.app.stop()
        self.app.start()
        next_hit = self.note_call("read_note", note_ref=ref, cursor=cursor)
        for result, occurrence in [
            (hit, body.index(needle)),
            (next_hit, body.rindex(needle)),
        ]:
            self.assertEqual(len(result["matches"]), 1)
            match = result["matches"][0]
            self.assertEqual(match["line"], 1)
            self.assertEqual(match["column_bytes"], len(body[:occurrence].encode()) + 1)
            self.assertIn(needle, match["snippet"])
            self.assertLess(len(match["snippet"].encode()), 6000)
        self.assertFalse(next_hit["truncated"])
        self.assertIsNone(next_hit["next_cursor"])
        missing = self.note_call("read_note", note_ref=ref, grep="CI output")
        self.assertEqual(missing["matches"], [])
        self.assertIsNone(missing["next_cursor"])

    def test_c13_log_from_history_event_and_restarted_worker(self):
        run, call = self.start_ci()
        lines = ["E421" if i == 280 else f"log-{i:03d}" for i in range(1, 301)]
        log = "\n".join(lines)
        self.provider.respond = lambda p: answer("received")
        self.receipt(call, log, "same-report")
        self.receipt(call, log, "same-report")
        self.assertEqual(self.app.wait(run["id"])["status"], "completed")
        record = next(m for m in self.history() if m.get("note_ref"))
        ref = record["note_ref"]
        event = self.app.api("GET", "events/" + record["event_id"])
        self.assertIn(ref, json.dumps(event))
        first = self.note_call("read_note", note_ref=ref)
        self.assertEqual(first["body"].splitlines(), lines[:100])
        self.assertTrue(first["truncated"])
        self.app.stop()
        self.app.start()
        meta = self.note_call("search_notes", keyword="发布验收")["items"]
        self.assertEqual([m["note_ref"] for m in meta], [ref])
        second = self.note_call("read_note", note_ref=ref, cursor=first["next_cursor"])
        third = self.note_call("read_note", note_ref=ref, cursor=second["next_cursor"])
        self.assertEqual(first["body"] + second["body"] + third["body"], log)
        self.assertIsNone(third["next_cursor"])
        self.assertFalse(third["truncated"])
        self.assertEqual(
            self.note_call("read_note", note_ref=ref, full=True)["body"], log
        )
        subset = self.note_call("read_note", note_ref=ref, start_line=279, limit=2)
        self.assertEqual(subset["body"], "log-279\nE421\n")
        self.assertEqual(
            self.note_call("read_note", note_ref=ref, start_line=280, end_line=280)[
                "body"
            ],
            "E421\n",
        )
        self.assertEqual(
            self.note_call("read_note", note_ref=ref, end_line=2)["body"],
            "log-001\nlog-002\n",
        )
        self.assertEqual(
            self.note_call("read_note", note_ref=ref, start_line=299)["body"],
            "log-299\nlog-300",
        )
        self.app.stop()
        self.app.env["LOOM_NOTE_READ_BUDGET"] = "32"
        self.app.start()
        large = self.note_call("read_note", note_ref=ref, full=True)
        self.assertTrue(large["over_budget"])
        self.assertEqual(large["line_count"], 300)
        self.assertEqual(large["size_bytes"], len(log.encode()))
        self.assertIsNone(large["body"])
        self.assertEqual(
            self.note_call("read_note", note_ref=ref, start_line=280, end_line=280)[
                "body"
            ],
            "E421\n",
        )
        self.assertEqual(
            [m["note_ref"] for m in self.note_call("search_notes")["items"]], [ref]
        )
        self.assertEqual(
            len([c for c in self.calls(run, "tool") if c["tool_id"] == "home.ci"]), 1
        )
        self.trace(
            "C13",
            run=run["id"],
            call=call["id"],
            result_event=record["event_id"],
            note=ref,
        )

    def test_structured_tool_results_store_full_json_and_replay_stable_previews(self):
        rows = [{"n": n, "value": "苹果" * 10} for n in range(55)]
        for data in [
            {"structuredContent": {"rows": rows}, "content": [{"type":"text","text":"ok"}]},
            {"content": {"rows": rows}},
            rows,
            {"content": [{"type": "text", "text": "苹果" * 12} for _ in rows]},
        ]:
            with self.subTest(shape=str(data)[:28]):
                run, call = self.start_ci()
                self.provider.respond = lambda _: answer("received")
                result = self.receipt(call, data, "report-" + call["id"])["result"]
                self.assertEqual(self.receipt(call, data, "report-" + call["id"])["result"], result)
                self.assertEqual(self.app.wait(run["id"], timeout=8)["status"], "completed")
                ref = result["note_ref"]
                self.assertLess(len(json.dumps(result, ensure_ascii=False).encode()), 1000)
                self.assertLessEqual(len(result["preview"]), 180)
                note = self.app.api("GET", f"tool-calls/{call['id']}/results/0/content")
                self.assertEqual(json.loads(note["body"]), data)
                stored = next(m for m in self.history() if m.get("note_ref") == ref)
                self.assertEqual(stored["content"], result)
                self.assertEqual(self.app.api("GET", "events/" + stored["event_id"])["result"], result)
                self.assertIn(ref, self.provider.calls[-1]["messages"][-1]["content"])
        sequence = iter([tool("code_exec", {"code": 'return {data=string.rep("a",3000)}'}), answer("done")])
        self.provider.respond = lambda _: next(sequence)
        run = self.run_wait("try Code Mode")
        receipt = self.calls(run, "tool")[0]["result"]
        self.assertIn("note_ref", receipt)
        self.assertIn(receipt["note_ref"], self.provider.calls[-1]["messages"][-1]["content"])

    def test_old_structured_history_folds_below_batch_budget_without_rewriting_it(self):
        self.restart_with_note_threshold(50000)
        raw = {"data": "a" * 3200 + "PRIVATE-TAIL"}
        for data in [raw, [raw]]:
            run, call = self.start_ci()
            self.provider.respond = lambda _: answer("received")
            self.assertEqual(self.receipt(call, data)["result"], data)
            self.assertEqual(self.app.wait(run["id"], timeout=8)["status"], "completed")
        original = self.history()
        for _ in range(2):
            self.restart_with_note_threshold(1000)
            preview = self.app.api("POST", f"sessions/{self.sid}/context/previews", {})
            self.assertNotIn("PRIVATE-TAIL", str(preview["messages"]))
            self.run_wait("review previous evidence")
            messages = self.provider.calls[-1]["messages"]
            self.assertNotIn("PRIVATE-TAIL", str(messages))
            self.assertEqual(original, self.history()[:len(original)])
            notes = self.app.api("GET", f"sessions/{self.sid}/notes")["items"]
            self.assertEqual(len(notes), 2)
            for note in notes:
                ref = note["note_ref"]
                self.assertIn(ref, str(messages))
                self.assertIn(ref, str(preview["messages"]))
                content = self.app.api("GET", f"sessions/{self.sid}/notes/{ref.split(':')[-1]}")
                self.assertIn(json.loads(content["body"]), (raw, [raw]))

    def test_c13_mixed_result_parts_keep_origin_type_order_and_bytes(self):
        r, c = self.start_ci()
        self.provider.respond = lambda p: answer("received mixed result")
        first, third = "alpha-" * 400, "omega-" * 300
        image = {
            "type": "image",
            "mimeType": "image/png",
            "data": "test-opaque-binary-block",
        }
        parts = {
            "content": [
                {"type": "text", "text": first},
                image,
                {"type": "text", "text": third},
            ]
        }
        self.receipt(c, parts, "mixed-original")
        self.receipt(c, parts, "mixed-original")
        self.assertEqual(self.app.wait(r["id"], timeout=12)["status"], "completed")
        result = self.app.api("GET", f"tool-calls/{c['id']}")["result"]["content"]
        self.assertEqual([b["type"] for b in result], ["text", "image", "text"])
        self.assertEqual(result[1], image)
        refs = [result[i]["note_ref"] for i in (0, 2)]
        self.assertNotEqual(refs[0], refs[1])
        stored = next(
            m
            for m in self.history()
            if m.get("tool_call_id") == c["id"] and m["status"] == "completed"
        )
        self.assertEqual(stored["content"]["content"], result)
        self.assertIn(
            refs[0], json.dumps(self.app.api("GET", f"events/{stored['event_id']}"))
        )
        for index, expected in [(0, first), (1, image), (2, third)]:
            found = self.app.api("GET", f"tool-calls/{c['id']}/results/{index}/content")
            self.assertEqual(found if index == 1 else found["body"], expected)
        with self.assertRaises(HTTPError) as denied:
            self.app.api(
                "GET", f"tool-calls/{c['id']}/results/0/content", token="other-token"
            )
        self.assertEqual(denied.exception.code, 404)
        denied.exception.close()

    def test_transient_model_error_retries_the_same_call(self):
        responses = iter([503, answer("recovered")])
        self.provider.respond = lambda payload: next(responses)
        run = self.run_wait("retry this model step")
        self.assertEqual(run["output"], "recovered")
        self.assertEqual(len(self.provider.calls), 2)
        self.assertEqual(self.provider.calls[0], self.provider.calls[1])
        call, = self.calls(run)
        self.assertEqual(call["status"], "completed")
        self.assertEqual(call["retry_count"], 1)
        with closing(sqlite3.connect(self.app.home / "state" / "loom.db")) as db:
            attempts = db.execute(
                "SELECT attempt_id,event FROM run_stream WHERE model_call_id=? ORDER BY seq",
                (call["id"],),
            ).fetchall()
        first, second = [attempt for attempt, event in attempts if event == "attempt_started"]
        self.assertNotEqual(first, second)
        self.assertIn((first, "attempt_discarded"), attempts)
        self.assertIn((second, "attempt_finished"), attempts)

    def test_permanent_model_error_fails_on_first_attempt(self):
        for status in (400, 403):
            with self.subTest(status=status):
                self.provider.calls.clear()
                self.provider.respond = lambda payload: status
                run = self.run_wait("permanent failure", sid=self.session(), status="failed")
                self.assertIn(f"HTTP {status}", run["error"])
                self.assertEqual(len(self.provider.calls), 1)
                call, = self.calls(run)
                self.assertEqual(call["status"], "failed")
                self.assertEqual(call.get("retry_count", 0), 0)

    def test_c14_c15_image_provider_fallback_schema_and_errors(self):
        image = (ROOT / "docs/acceptance/fixtures/report.png").read_bytes()
        aid = self.app.api(
            "POST",
            "attachments",
            {"mime_type": "image/png", "data": base64.b64encode(image).decode()},
        )["id"]
        content = [
            {"type": "text", "text": "before"},
            {"type": "attachment", "attachment_id": aid},
            {"type": "text", "text": "after"},
        ]
        seen = []

        def with_fallback(payload):
            previous = any(m["role"] == "tool" for m in payload["messages"])
            if payload["model"] == "primary":
                if previous:
                    return 503
                return tool("code_exec", {"code": "return {'linux'}"})
            parts = next(
                m["content"]
                for m in payload["messages"]
                if isinstance(m["content"], list)
            )
            seen.append(
                (
                    parts[0]["text"],
                    base64.b64decode(parts[1]["image_url"]["url"].split(",")[1]),
                    parts[2]["text"],
                )
            )
            return answer('{"case":"checkout_retry","error":"E421"}')

        self.provider.respond = with_fallback
        schema = {
            "type": "object",
            "required": ["case", "error"],
            "properties": {"case": {"type": "string"}, "error": {"type": "string"}},
            "additionalProperties": False,
        }
        r = self.run_wait(content, result_schema=schema)
        self.assertEqual(seen, [("before", image, "after")])
        self.assertEqual(r["output"], {"case": "checkout_retry", "error": "E421"})
        self.assertEqual(
            [c["status"] for c in self.calls(r)], ["completed", "failed", "completed"]
        )
        self.assertEqual(self.calls(r)[1]["retry_count"], 2)
        self.assertEqual(
            [request["model"] for request in self.provider.calls],
            ["primary", "primary", "primary", "primary", "backup"],
        )
        tools = self.calls(r, "tool")
        self.assertEqual(len(tools), 1)
        self.assertEqual(tools[0]["status"], "completed")
        self.assertIn("linux", str(tools[0]["result"]))
        self.app.api("POST", "agents", {"id": "textonly", "model": {"default": "text"}})
        seen_text = []

        def text_only(payload):
            parts = next(
                m["content"]
                for m in payload["messages"]
                if isinstance(m["content"], list)
            )
            seen_text.append(parts)
            return answer("text-only reply")

        self.provider.respond = text_only
        plain = self.run_wait(content, sid=self.session("textonly"))
        self.assertEqual(plain["output"], "text-only reply")
        parts = seen_text[0]
        self.assertEqual(parts[0]["text"], "before")
        self.assertEqual(parts[1]["type"], "text")
        self.assertIn("image/png", parts[1]["text"])
        self.assertEqual(parts[2]["text"], "after")
        with self.assertRaises(HTTPError) as denied:
            self.app.api("GET", f"attachments/{aid}/content", token="other-token")
        self.assertEqual(denied.exception.code, 404)
        denied.exception.close()
        self.app.api("DELETE", f"attachments/{aid}")
        seen_missing = []

        def missing_image(payload):
            parts = next(
                m["content"]
                for m in payload["messages"]
                if isinstance(m["content"], list)
            )
            seen_missing.append(parts)
            return answer('{"case":"checkout_retry","error":"E421"}')

        self.provider.respond = missing_image
        degraded = self.run_wait(content, sid=self.session())
        self.assertEqual(degraded["status"], "completed")
        parts = seen_missing[0]
        self.assertEqual(parts[1]["type"], "text")
        self.assertIn("unavailable", parts[1]["text"])
        self.provider.respond = lambda p: answer('{"case":"checkout_retry"}')
        wrong = self.run_wait(
            "wrong schema", sid=self.session(), result_schema=schema, status="failed"
        )
        self.assertIn("schema", wrong["error"])
        self.trace(
            "C14", run=r["id"], attachment=aid, calls=[c["id"] for c in self.calls(r)]
        )


if __name__ == "__main__":
    unittest.main()
