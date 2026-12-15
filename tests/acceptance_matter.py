"""Matter binding, transfer, dispatch and tool receipts against a local harness."""
from concurrent.futures import ThreadPoolExecutor
import json
import time
import unittest
from urllib.error import HTTPError

from acceptance_context import Provider, answer, tool
from harness import Instance


class Matter(unittest.TestCase):
    def setUp(self):
        self.provider = Provider()
        self.addCleanup(self.provider.stop)
        self.second = Provider()
        self.addCleanup(self.second.stop)
        self.app = Instance({
            "LOOM_DEFAULT_MODEL": "fixture",
            "LOOM_ALLOWED_BUILTINS_JSON": json.dumps({"qa":[
                "set_matter_model", "inbox_status", "pull_messages", "start_matter", "forward_to_matter",
            ]}),
            "LOOM_MODEL_ROUTES": json.dumps({route: {
                "model":route,
                "base_url":f"http://127.0.0.1:{(self.second if route=='alternative' else self.provider).http.server_port}/v1",
            } for route in ["fixture", "alternative", "blocked"]}),
        })
        self.addCleanup(self.app.__exit__, None, None, None)
        self.api = self.app.api
        self.api("POST", "agents", {"id":"main", "tools":[
            "inbox_status", "pull_messages", "start_matter", "forward_to_matter", "set_matter_model",
            {"toolset":"loom.daily"}, "events.search", "set_wakeup",
        ], "grants":{"models":["fixture","alternative"]}},token="admin-token")
        self.path = "agents/main/matters"
        self.binding = {"matter_id":"report", "title":"Report", "goal":"Test release"}
        self.sid = self.api("POST", self.path, self.binding)["session_id"]
        self.inbox = self.path + "/report/inbox"

    def reject(self, code, *args, **kwargs):
        with self.assertRaises(HTTPError) as exc:
            self.api(*args, **kwargs)
        self.assertEqual(exc.exception.code, code)
        exc.exception.close()

    def event(self, text):
        return self.api("POST", "events", {"content":text})["id"]

    def test_owner_ceiling_and_model_change_on_next_run_only(self):
        names = {t["id"] for t in self.api("GET", "agents/main/tools")}
        self.assertEqual(names, {"inbox_status", "pull_messages", "start_matter",
                                 "forward_to_matter", "set_matter_model"})
        route = self.path + "/report/model"
        switch = {"expected_revision":1, "model":"alternative"}
        self.reject(403,"POST",route,switch,token="source-token")
        self.reject(404,"POST",route,switch,token="other-token")
        for change in [{"model":"blocked"}, {"model":"unknown"}, {"fallbacks":["blocked"]},
                       {"fallbacks":["alternative"]}, {"model":None,"fallbacks":["fixture"]}]:
            self.reject(400,"POST",route,{**switch,**change})
        def respond(payload):
            if len(self.provider.calls)==1:
                return tool("set_umatter_umodel",{"matter_id":"report",**switch})
            return answer("ok")
        self.provider.respond=respond
        run=self.app.wait(self.app.send(self.sid,"switch")["run_id"],timeout=12)
        self.assertEqual(run["status"],"completed",run)
        self.assertEqual([v["model"] for v in self.provider.calls],["fixture","fixture"])
        self.assertNotIn("blocked",json.dumps(self.provider.calls))
        result=self.api("GET",f"runs/{run['id']}/tool-calls")[0]["result"]
        self.assertEqual(result["revision"],2)
        self.assertEqual(result["effective"],"next_run")
        self.assertEqual(result,self.api("POST",route,switch))
        self.reject(409,"POST",route,{"expected_revision":1,"model":None})
        next_run=self.app.wait(self.app.send(self.sid,"after")["run_id"],timeout=12)
        self.assertEqual(next_run["status"],"completed")
        self.assertEqual(self.second.calls[-1]["model"],"alternative")
        history=json.dumps(self.second.calls[-1]["messages"])
        self.assertIn("switch",history)
        receipts=[json.loads(m["content"].removeprefix("Stored tool result: "))
                  for m in self.second.calls[-1]["messages"]
                  if m["role"]=="user" and str(m["content"]).startswith("Stored tool result: ")]
        self.assertIn(result,receipts)
        self.assertEqual(len(self.provider.calls),2)
        self.api("POST",route,{"expected_revision":2,"model":None})
        self.assertEqual(result,self.api("POST",route,switch))
        self.app.wait(self.app.send(self.sid,"cleared")["run_id"],timeout=12)
        self.assertEqual(self.provider.calls[-1]["model"],"fixture")
        self.assertEqual(len(self.provider.calls),3)
        self.assertEqual(len(self.second.calls),1)
        self.assertIn("after",json.dumps(self.provider.calls[-1]["messages"]))

    def test_revocation_waits_without_spending_an_inherited_route(self):
        route=self.path + "/report/model"
        self.api("POST",route,{"expected_revision":1,"model":"alternative"})
        self.api("PATCH","agents/main",{"grants":{"models":["fixture"]}},token="admin-token")
        eid=self.event("wait")
        receipt=self.api("POST",self.inbox,{"event_id":eid})
        self.assertEqual(receipt["state"],"queued")
        self.assertEqual(receipt["reason"],"model_unavailable")
        self.assertEqual(self.provider.calls,[])
        self.api("POST",route,{"expected_revision":2,"model":None})
        for _ in range(100):
            resumed=self.api("GET",self.inbox+"?event_id="+eid)
            if resumed["state"]=="accepted":
                break
            time.sleep(0.08)
        self.assertEqual(resumed["delivery_id"],receipt["delivery_id"])
        self.app.wait(resumed["run_id"],timeout=12)
        self.assertEqual([v["model"] for v in self.provider.calls],["fixture"])

    def test_revoked_primary_can_only_use_declared_fallback(self):
        route=self.path + "/report/model"
        self.api("POST",route,{"expected_revision":1,"model":"fixture","fallbacks":["alternative"]})
        self.api("PATCH","agents/main",{"grants":{"models":["alternative"]}},token="admin-token")
        self.app.wait(self.app.send(self.sid,"next")["run_id"],timeout=12)
        self.assertFalse(self.provider.calls)
        self.assertEqual([v["model"] for v in self.second.calls],["alternative"])

    def test_handoff_and_concurrent_deduplication(self):
        self.reject(403, "GET", self.path, token="source-token")
        self.reject(404, "GET", self.path + "/report", token="other-token")
        self.reject(409, "POST", self.path, {**self.binding, "goal":"changed"})
        moved = self.api("POST", self.path + "/report/handoff", {"expected_revision":1})
        self.assertNotEqual(moved["session_id"], self.sid)
        self.assertEqual(self.api("POST", self.path, self.binding), moved)
        event_id = self.event("Hello")
        with ThreadPoolExecutor(max_workers=5) as pool:
            results = list(pool.map(lambda _: self.api("POST", self.inbox, {"event_id":event_id}), range(5)))
        self.assertEqual(len({item["delivery_id"] for item in results}), 1)
        self.assertEqual(len({item["run_id"] for item in results}), 1)
        run = self.app.wait(results[0]["run_id"], timeout=12)
        self.assertEqual(run["session_id"], moved["session_id"])
        self.assertEqual(run["input"]["id"], event_id)
        self.assertEqual(run["status"], "completed")
        self.assertEqual(self.api("GET", self.inbox + "?event_id=" + event_id), results[0])

    def test_marked_only_pull_and_silent_successor(self):
        plain = self.event("ordinary pending")
        flagged = self.event("off the record")
        def respond(payload):
            n = len(self.provider.calls)
            if n == 1:
                self.api("POST", self.inbox, {"event_id":plain})
                self.reject(400, "POST", self.inbox, {"event_id":flagged, "attention":{"note":"x"*16}})
                note = "👨‍👩‍👦" * 15
                marked = self.api("POST", self.inbox, {"event_id":flagged, "attention":{"note":note}})
                self.assertEqual(marked["seq"], 2)
                return tool("inbox_ustatus", {"filter":"marked"})
            if n == 2:
                return tool("pull_umessages", {"filter":"marked"})
            return answer("ok")
        self.provider.respond = respond
        rid = self.app.send(self.sid, "work")["run_id"]
        run = self.app.wait(rid, timeout=15)
        self.assertFalse(self.provider.errors, self.provider.errors)
        self.assertEqual(run["status"], "completed", run)
        self.assertEqual([e["id"] for e in run["inputs"][1:]], [flagged])
        item = self.api("GET", self.inbox + "?event_id=" + flagged)
        self.assertEqual(item["run_id"], rid)
        self.assertNotEqual(item["delivery_id"], run["delivery_id"])
        secondary = self.api("GET", "event-deliveries/" + item["delivery_id"])
        self.assertEqual(secondary["owner"], "qa")
        self.assertEqual(secondary["target"], {"agent_id":"main", "session_id":self.sid})
        self.assertEqual(secondary["event_id"], flagged)
        self.assertEqual(secondary["matter_id"], "report")
        self.assertEqual(secondary["run_id"], rid)
        self.assertEqual(secondary["action"], "enqueue")
        self.assertEqual(secondary["status"], "processed")
        requests = self.provider.calls
        self.assertNotIn("ordinary pending", json.dumps(requests[1]))
        self.assertNotIn("off the record", json.dumps(requests[1]))
        messages = requests[1]["messages"]
        i = next(i for i,m in enumerate(messages) if m.get("tool_calls", [{}])[0].get("id","").startswith("host_mark_"))
        invocation = messages[i]["tool_calls"][0]
        self.assertEqual(invocation["function"]["name"], "code_exec")
        self.assertNotIn("👨", invocation["function"]["arguments"])
        self.assertEqual(messages[i+1]["tool_call_id"], invocation["id"])
        self.assertEqual(json.loads(messages[i+1]["content"])["items"][0]["seq"], 2)
        self.assertEqual(requests[2]["messages"][-1]["content"], "off the record")
        self.assertEqual(requests[2]["messages"][-2]["role"], "tool")
        for _ in range(100):
            receipt = self.api("GET", self.inbox + "?event_id=" + plain)
            if receipt["state"] == "accepted":
                break
            time.sleep(0.08)
        self.assertNotEqual(receipt["run_id"], rid)
        successor = self.app.wait(receipt["run_id"], timeout=12)
        self.assertEqual(successor["input"]["id"], plain)
        calls = self.api("GET", f"runs/{rid}/tool-calls")
        host, = [call for call in calls if call.get("initiator") == "host"]
        self.assertEqual(host["id"], invocation["id"])
        self.assertEqual(host["operation"], "inbox_status")

    def test_split_excludes_unauthorized_source_body(self):
        sid = self.api("POST", "sessions", {"agent_id":"main"})["id"]
        event_id = self.event("private user statement")
        def respond(payload):
            if len(self.provider.calls) == 1:
                return tool("start_umatter", {"placement":"separate", "event_id":event_id,
                    "initial_model":{"model":"alternative"},
                    "title":"Public", "goal":"Send the approved summary", "evidence_refs":[]})
            return answer("ok")
        self.provider.respond = respond
        started = self.api("POST", f"events/{event_id}/deliveries", {
            "action":"start_run","target":{"session_id":sid},
        })
        rid = started["run_id"]
        self.assertEqual(self.app.wait(rid, timeout=12)["status"], "completed")
        call, = self.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual(call["status"], "completed", call)
        second = call["result"]["receipt"]["run_id"]
        run = self.app.wait(second, timeout=12)
        self.assertNotEqual(run["session_id"], sid)
        model_call=self.api("GET", f"runs/{second}/model-calls")[0]
        self.assertEqual(model_call["model"],"alternative")
        messages = model_call["messages"]
        self.assertIn("Send the approved summary", json.dumps(messages))
        self.assertNotIn("private user statement", json.dumps(messages))


if __name__ == "__main__":
    unittest.main()
