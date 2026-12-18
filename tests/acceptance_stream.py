"""Verify user-visible text streaming through separate HTTP API and worker processes."""

import json
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from acceptance_recovery import worker_processes
from harness import Instance


class GatedModel(BaseHTTPRequestHandler):
    first_chunk = "hello "
    last_chunk = "world"
    release_timeout = 15

    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if body.get("stream") is not True:
            self.send_error(400, "Expected streaming model request")
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def send(delta, finish=None):
            chunk = {"choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
            self.wfile.flush()

        send({"reasoning_content": "internal reasoning"})
        send({"content": self.first_chunk})
        # Only the HTTP client can release the second chunk. This detects buffering
        # until completion without relying on a machine-specific latency threshold.
        if self.server.release.wait(timeout=self.release_timeout):
            send({"content": self.last_chunk}, finish="stop")
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()


def events(response):
    fields = {}
    for line in response:
        line = line.decode().rstrip("\r\n")
        if not line:
            if "data" in fields:
                yield fields["id"], fields["event"], json.loads(fields["data"])
            fields = {}
        elif not line.startswith(":"):
            name, _, value = line.partition(":")
            fields[name] = value.removeprefix(" ")


class ProtocolModel(BaseHTTPRequestHandler):
    markup = '<｜DSML｜ calls><｜DSML｜ invoke name="write">hidden-arg</｜DSML｜ invoke></｜DSML｜ calls>'

    def log_message(self, *args):
        pass

    def do_POST(self):
        self.server.requests.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        self.send_response(200)
        if len(self.server.requests) == 1:
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            for part in ["progress ", "<", "｜D", "SM", self.markup[5:]]:
                chunk = {"choices": [{"delta": {"content": part}}]}
                self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
            self.wfile.write(b'data: {"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"total_tokens":7}}\n\ndata: [DONE]\n\n')
        else:
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            message = {"role": "assistant", "tool_calls": [], "content": self.server.second}
            self.wfile.write(json.dumps({"choices": [{"message": message, "finish_reason": "stop"}],
                                         "usage": {"total_tokens": 11}}).encode())


class ArgumentsModel(BaseHTTPRequestHandler):
    """A silent or visible malformed batch, then a buffered retry if allowed."""

    def log_message(self, *args):
        pass

    def do_POST(self):
        self.server.requests.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
        attempt = len(self.server.requests)
        self.send_response(200)
        calls = [
            dict(id="prefix", type="function", function=dict(name="code_exec", arguments='{"code":"return 17"}')),
            dict(id="bad", type="function", function=dict(name="code_exec", arguments='{"code":"lost-json')),
        ]
        if attempt == 1:
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            delta = {"tool_calls": [dict(c, index=i) for i, c in enumerate(calls)]}
            if self.server.mode == "visible":
                delta["content"] = "progress"
            chunk = {"choices": [{"delta": delta, "finish_reason": "tool_calls"}], "usage": {"total_tokens": 7}}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\ndata: [DONE]\n\n".encode())
            return
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        if attempt == 2:
            if self.server.mode == "repair":
                calls = [dict(id="fresh", type="function", function=dict(name="code_exec", arguments='{"code":"return 42"}'))]
            message = {"role": "assistant", "tool_calls": calls, "content": None}
            reason = "tool_calls"
        else:
            message = {"role": "assistant", "content": "done"}
            reason = "stop"
        self.wfile.write(json.dumps({"choices": [{"message": message, "finish_reason": reason}],
                                     "usage": {"total_tokens": 11}}).encode())


class RunStream(unittest.TestCase):
    def test_bad_tool_arguments_discard_whole_batch_and_only_retry_before_output(self):
        for mode, requests in (("repair", 3), ("repeated", 2), ("visible", 1)):
            with self.subTest(mode=mode), ThreadingHTTPServer(("127.0.0.1", 0), ArgumentsModel) as server:
                server.requests, server.mode = [], mode
                threading.Thread(target=server.serve_forever, daemon=True).start()
                route = {"model": "deepseek-fixture", "base_url": f"http://127.0.0.1:{server.server_port}"}
                try:
                    with Instance(env={"LOOM_MODEL_ROUTES": json.dumps({"fixture": route})}) as app:
                        app.api("POST", "agents", {"id": "reader", "model": {"default": "fixture"}})
                        sid = app.api("POST", "sessions", {"agent_id": "reader"})["id"]
                        rid = app.send(sid, "test")["run_id"]
                        run = app.wait(rid, timeout=10)
                        self.assertEqual(len(server.requests), requests)
                        if mode != "visible":
                            first, repair = server.requests[:2]
                            self.assertEqual(first | {"messages": repair["messages"]}, repair)
                            self.assertEqual(first["messages"][1:], repair["messages"][1:])
                            prompt = repair["messages"][0]
                            self.assertEqual(prompt["role"], "system")
                            self.assertTrue(prompt["content"].startswith(first["messages"][0]["content"]))
                            self.assertIn("previous response was rejected", prompt["content"])
                            self.assertIn("native structured tool interface", prompt["content"])
                        actions = app.api("GET", f"runs/{rid}/tool-calls")
                        history = app.api("GET", f"sessions/{sid}/context/items")
                        public = json.dumps([run, actions, history, server.requests])
                        self.assertNotIn("lost-json", public)
                        self.assertNotIn("return 17", public)
                        if mode != "visible":
                            rejected, = [c for c in app.api("GET", f"runs/{rid}/model-calls") if c.get("protocol_errors")]
                            self.assertEqual(rejected["retry_count"], 1)
                            self.assertEqual(len(rejected["protocol_errors"]), 1 if mode == "repair" else 2)
                            usage = app.api("GET", f"runs/{rid}/usage")
                            self.assertEqual(usage["tokens"]["total"], 7 + 11 * (requests - 1))
                        if mode == "repair":
                            self.assertEqual(run["output"], "done")
                            self.assertEqual(len(actions), 1)
                            self.assertIn("return 42", json.dumps(actions))
                        else:
                            self.assertEqual(run["status"], "failed")
                            self.assertEqual(actions, [])
                finally:
                    server.shutdown()

    def test_protocol_markup_never_reaches_stream_history_or_dispatch(self):
        for recovery in (True, False):
            with self.subTest(recovery=recovery), ThreadingHTTPServer(("127.0.0.1", 0), ProtocolModel) as server:
                server.requests = []
                server.second = "safe answer" if recovery else ProtocolModel.markup
                threading.Thread(target=server.serve_forever, daemon=True).start()
                route = {"model": "gateway-alias", "replay_reasoning": True,
                         "base_url": f"http://127.0.0.1:{server.server_port}"}
                try:
                    with Instance(env={"LOOM_MODEL_ROUTES": json.dumps({"fixture": route})}) as app:
                        self.assertTrue(app.api("GET", "models")[0]["replay_reasoning"])
                        app.api("POST", "agents", {"id": "reader", "model": {"default": "fixture"}})
                        sid = app.api("POST", "sessions", {"agent_id": "reader"})["id"]
                        rid = app.send(sid, "test")["run_id"]
                        run = app.wait(rid, timeout=10)
                        self.assertEqual(len(server.requests), 2)
                        first, repair = server.requests
                        self.assertEqual(first.get("tools"), repair.get("tools"))
                        self.assertEqual(first["messages"][1:], repair["messages"][1:])
                        self.assertIn("previous response was rejected", repair["messages"][0]["content"])
                        self.assertNotIn("hidden-arg", json.dumps(repair))
                        req = Request(f"{app.base}/api/runs/{rid}/stream", headers={"Authorization": "Bearer user-token"})
                        with urlopen(req, timeout=5) as response:
                            rows = list(events(response))
                        self.assertEqual(sum(kind == "attempt_discarded" for _, kind, _ in rows), 1 if recovery else 2)
                        self.assertEqual("".join(p["text"] for _, k, p in rows if k == "text_delta"),
                                         "progress " + ("safe answer" if recovery else ""))
                        self.assertEqual(app.api("GET", f"runs/{rid}/tool-calls"), [])
                        history = app.api("GET", f"sessions/{sid}/context/items")
                        self.assertNotIn("hidden-arg", json.dumps([run, rows, history]))
                        call, = app.api("GET", f"runs/{rid}/model-calls")
                        self.assertEqual(call["retry_count"], 1)
                        usage = app.api("GET", f"runs/{rid}/usage")
                        self.assertEqual(usage["calls"], {"total": 2, "reported": 2})
                        self.assertEqual(usage["tokens"]["total"], 18)
                        errors = call["protocol_errors"]
                        self.assertEqual(len(errors), 1 if recovery else 2)
                        self.assertEqual(errors[0]["response"]["choices"][0]["message"]["content"],
                                         "progress " + ProtocolModel.markup)
                        if recovery:
                            self.assertEqual(run["output"], "safe answer")
                        else:
                            self.assertEqual(run["status"], "failed")
                            self.assertIn("DSML", call["error"])
                            self.assertNotIn("message", call)
                finally:
                    server.shutdown()

    def test_live_first_text_and_resumed_stream_across_processes(self):
        server = ThreadingHTTPServer(("127.0.0.1", 0), GatedModel)
        server.release = threading.Event()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.addCleanup(server.release.set)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        route = {
            "model": "fixture",
            "base_url": f"http://127.0.0.1:{server.server_port}",
        }
        env = {"LOOM_ROLE": "api", "LOOM_MODEL_ROUTES": json.dumps({"fixture": route})}
        with Instance(env=env) as app, worker_processes(app, 1):
            agent = app.api(
                "POST", "agents", {"id": "reader", "model": {"default": "fixture"}}
            )
            sid = app.api("POST", "sessions", {"agent_id": agent["id"]})["id"]
            rid = app.send(sid, "Say hello")["run_id"]
            url = f"{app.base}/api/runs/{rid}/stream"

            def connect(token="user-token", cursor=None):
                headers = {"Authorization": f"Bearer {token}"}
                if cursor is not None:
                    headers["Last-Event-ID"] = cursor
                return urlopen(Request(url, headers=headers), timeout=12)

            with self.assertRaises(HTTPError) as forbidden:
                connect(token="other-token")
            self.assertEqual(forbidden.exception.code, 404)
            forbidden.exception.close()
            with connect() as response:
                self.assertEqual(
                    response.headers.get_content_type(), "text/event-stream"
                )
                feed = events(response)
                _, event, attempt = next(feed)
                self.assertEqual(event, "attempt_started")
                cursor, event, first = next(feed)
                self.assertEqual((event, first["text"]), ("text_delta", "hello "))
                self.assertTrue(first["provisional"])
                self.assertEqual(first["attempt_id"], attempt["attempt_id"])
                self.assertEqual(app.api("GET", f"runs/{rid}")["status"], "running")

            server.release.set()
            with connect(cursor=cursor) as response:
                feed = events(response)
                delta = next(feed)
                finished = next(feed)
                self.assertEqual(finished[1], "attempt_finished")
                call = app.api("GET", f"model-calls/{finished[2]['model_call_id']}")
                self.assertEqual((call["status"], call["finish_reason"]), ("completed", "stop"))
                self.assertEqual(call["message"]["content"], "hello world")
                tail = [delta, finished, *feed]
            self.assertEqual(
                [event for _, event, _ in tail],
                ["text_delta", "attempt_finished", "run_end"],
            )
            self.assertEqual(tail[0][2]["text"], "world")
            self.assertEqual(tail[0][2]["model_call_id"], first["model_call_id"])
            self.assertEqual(tail[0][2]["attempt_id"], first["attempt_id"])
            self.assertEqual(tail[-1][2]["status"], "completed")
            self.assertNotIn("internal reasoning", json.dumps([attempt, first, tail]))
            with connect(cursor=tail[-1][0]) as response:
                self.assertEqual(response.status, 204)
            self.assertEqual(app.api("GET", f"runs/{rid}")["output"], "hello world")
