"""Trace each admitted Run and each provider request to its immutable system prompt."""

import json
import sqlite3
import unittest
from contextlib import closing
from urllib.error import HTTPError

from acceptance_context import Provider, answer, tool
from harness import Instance


class PromptEvents(unittest.TestCase):
    def setUp(self):
        self.provider = Provider()
        self.addCleanup(self.provider.stop)
        route = {
            "model": "fixture",
            "base_url": f"http://127.0.0.1:{self.provider.http.server_port}/v1",
        }
        self.app = Instance({
            "LOOM_DEFAULT_MODEL": "fixture",
            "LOOM_MODEL_ROUTES": json.dumps({"fixture": route}),
        })
        self.addCleanup(self.app.__exit__, None, None, None)
        self.api = self.app.api

    def base_events(self, agent_id, token="user-token"):
        return self.api("GET", f"events?type=agent.system_prompt_updated&agent_id={agent_id}",
                        token=token)

    def test_unchanged_system_message_reuses_its_event_across_tool_rounds(self):
        agent = self.api("POST", "agents", {"id": "reader", "tools": ["self.get"]})
        base, = self.base_events("reader")
        self.assertEqual(base["content"], agent["system_prompt"])
        self.assertLessEqual(len(base["content"].encode()), 500)
        self.assertIn("Answer directly", base["content"])
        self.assertIn("Use tools only", base["content"])
        for fields in ({}, {"result_schema": {"type": "string"}}):
            with self.subTest(fields=fields):
                responses = iter([
                    tool("code_exec", {"code": "return tools.call('self.get', {})"}),
                    answer('"done"'),
                ])
                self.provider.respond = lambda _: next(responses)
                sid = self.api("POST", "sessions", {"agent_id": "reader"})["id"]
                run_id = self.app.send(sid, "read the current agent", **fields)["run_id"]
                run = self.app.wait(run_id, timeout=15)
                self.assertEqual(run["status"], "completed", run.get("error"))
                first, second = self.api("GET", f"runs/{run_id}/model-calls")
                effective_id = first["system_prompt_event_id"]
                self.assertEqual(second["system_prompt_event_id"], effective_id)
                effective = self.api("GET", f"events/{effective_id}")
                for request in self.provider.calls[-2:]:
                    self.assertEqual(request["messages"][0]["content"], effective["content"])
                changes = self.api("GET", f"events?type=run.system_prompt_updated&run_id={run_id}")
                if fields:
                    self.assertNotEqual(effective_id, base["id"])
                    self.assertEqual([event["id"] for event in changes], [effective_id])
                else:
                    self.assertEqual(effective_id, base["id"])
                    self.assertEqual(changes, [])
        self.assertFalse(self.provider.errors)

    def test_self_preview_and_run_boundary_without_oi(self):
        a = self.api("POST", "agents", {
            "id": "helper", "system_prompt": "owner policy", "tools": [],
            "self_management": {"enabled": True, "fields": ["instructions.self", "tools"]},
        })
        sid = self.api("POST", "sessions", {"agent_id": a["id"]})["id"]
        patch = {"instructions": {"self": "new method"}, "tools": ["ask_user"]}
        responses = iter([
            tool("self_dcapabilities", {"kind": "tool", "query": "ask_user"}),
            tool("context_dpreview", {"patch": patch}),
            tool("self_dupdate", {"expected_revision": a["revision"], "patch": patch}),
            tool("refresh_context", {"scopes": ["tools"]}),
            answer("saved"), answer("next run"),
        ])
        self.provider.respond = lambda _: next(responses)
        rid = self.app.send(sid, "change how you work")["run_id"]
        self.assertEqual(self.app.wait(rid, timeout=15)["status"], "completed")
        calls = self.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual([c["status"] for c in calls], ["completed"] * 4, calls)
        self.assertEqual(calls[0]["result"]["items"][0]["status"], "not_bound")
        self.assertEqual(calls[1]["result"]["diff"]["added"], ["ask_user"])
        for req in self.provider.calls:
            self.assertEqual(req["messages"][0]["content"], "owner policy")
            self.assertEqual(req["tools"], self.provider.calls[0]["tools"])
        rid = self.app.send(sid, "what changed?")["run_id"]
        self.assertEqual(self.app.wait(rid, timeout=15)["status"], "completed")
        last = self.provider.calls[-1]
        self.assertEqual(last["messages"][0]["content"], "owner policy\n\nnew method")
        self.assertIn("ask_uuser", [t["function"]["name"] for t in last["tools"]])

    def test_explicit_refresh_is_scoped_and_stable_in_the_current_run(self):
        agent = self.api("POST", "agents", {
            "id": "scoped", "system_prompt": "owner policy", "tools": [],
            "self_management": {"enabled": True, "fields": ["instructions.self"]},
        })
        sid = self.api("POST", "sessions", {"agent_id": "scoped"})["id"]
        responses = iter([
            tool("self_dupdate", {"expected_revision": agent["revision"],
                                  "patch": {"instructions": {"self": "verify the build"}}}),
            tool("refresh_context", {"scopes": ["skills"]}),
            tool("refresh_context", {"scopes": ["instructions"]}),
            tool("refresh_context", {}),
            answer("saved"), answer("next run"),
        ])
        self.provider.respond = lambda _: next(responses)
        rid = self.app.send(sid, "change how you work")["run_id"]
        run = self.app.wait(rid, timeout=20)
        self.assertEqual(run["status"], "completed", run.get("error"))
        change, skills, first, repeated = self.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual(change["result"]["effective"]["instructions.self"], "next_run_or_refresh")
        self.assertEqual(skills["result"]["skills"]["status"], "no_workspace")
        self.assertNotIn("instructions", skills["result"])
        self.assertNotIn("skills", first["result"])
        self.assertTrue(first["result"]["instructions"]["changed"])
        self.assertFalse(repeated["result"]["instructions"]["changed"])
        self.assertEqual(repeated["result"]["scopes"], ["instructions", "tools", "skills"])
        before = self.provider.calls[:3]
        for req in before:
            self.assertEqual([m["content"] for m in req["messages"] if m["role"] == "system"],
                             ["owner policy"])
        after, again = self.provider.calls[3:]
        for req in (after, again):
            self.assertEqual(req["tools"], before[0]["tools"])
            systems = [m for m in req["messages"] if m["role"] == "system"]
            self.assertEqual(len(systems), 2)
            self.assertEqual(systems[0]["content"], "owner policy")
            self.assertTrue(systems[1]["content"].endswith("owner policy\n\nverify the build"))
            self.assertEqual(set(systems[1]), {"role", "content"})
            self.assertEqual([m["content"] for m in req["messages"] if m["role"] == "user"],
                             ["change how you work"])
        self.assertEqual(again["messages"][:len(after["messages"])], after["messages"])
        self.assertEqual(self.app.wait(self.app.send(sid, "continue")["run_id"])["status"], "completed")
        self.assertEqual([m["content"] for m in self.provider.calls[-1]["messages"]
                          if m["role"] == "system"], ["owner policy\n\nverify the build"])

    def test_owner_refresh_during_model_call_coalesces_and_leaves_history_immutable(self):
        self.api("POST", "agents", {"id": "live", "system_prompt": "", "tools": ["self.get"]})
        sid = self.api("POST", "sessions", {"agent_id": "live"})["id"]
        def save(text):
            item = self.api("PATCH", "agents/live", {"instructions": {"owner": text},
                            "refresh_context": {"scopes": ["instructions"]}})
            return item["context_refresh"]
        updates = []
        def respond(_):
            if len(self.provider.calls) == 1:
                updates.extend([save("intermediate"), save("current"), save("current")])
                return tool("self_dget", {})
            if len(self.provider.calls) == 2:
                updates.append(save(""))
                return tool("self_dget", {})
            return answer("done")
        self.provider.respond = respond
        rid = self.app.send(sid, "long task")["run_id"]
        run = self.app.wait(rid, timeout=20)
        self.assertFalse(self.provider.errors)
        self.assertEqual(run["status"], "completed", run.get("error"))
        self.assertEqual([u["run_count"] for u in updates], [1, 1, 0, 1])
        first, second, third = self.api("GET", f"runs/{rid}/model-calls")
        self.assertNotIn("instruction_event_id", first)
        self.assertEqual(second["instruction_event_id"], updates[1]["event_id"])
        self.assertEqual(third["instruction_event_id"], updates[3]["event_id"])
        for call in (first, second, third):
            self.assertEqual(call["system_prompt_event_id"], run["system_prompt_event_id"])
        self.assertEqual([m["role"] for m in first["messages"]], ["user"])
        self.assertEqual([m["role"] for m in second["messages"]], ["user", "assistant", "tool", "system"])
        self.assertTrue(second["messages"][-1]["content"].endswith("current"))
        self.assertEqual([m["role"] for m in third["messages"]],
                         ["user", "assistant", "tool", "assistant", "tool", "system"])
        self.assertTrue(third["messages"][-1]["content"].endswith("\n\n"))
        used = self.api("GET", "runs?system_prompt_event_id=" + updates[1]["event_id"])
        self.assertEqual([r["id"] for r in used], [rid])
        self.assertEqual(self.api("GET", "runs?system_prompt_event_id=" + updates[0]["event_id"]), [])
        self.assertEqual(save("after completion")["run_count"], 0)
        saved = self.api("GET", "agents/live")
        self.assertNotIn("refresh_context", saved)
        self.assertNotIn("context_refresh", saved)

    def test_refresh_survives_restart_and_is_isolated_to_the_requested_agent(self):
        waiting = []
        self.provider.respond = lambda _: tool("ask_uuser", {"question": "which?"})
        for name in ("a", "b"):
            self.api("POST", "agents", {"id": name, "system_prompt": "before-" + name})
        for name in ("a", "a", "b"):
            sid = self.api("POST", "sessions", {"agent_id": name})["id"]
            rid = self.app.send(sid, "task")["run_id"]
            run = self.app.wait(rid, ("waiting", "failed"), timeout=20)
            self.assertEqual(run["status"], "waiting")
            question, = self.api("GET", f"runs/{rid}/tool-calls")
            waiting.append((name, sid, rid, question["id"]))
        change = self.api("PATCH", "agents/a", {"system_prompt": "after-a",
                          "refresh_context": {"scopes": ["instructions"]}})["context_refresh"]
        self.assertEqual(change["run_count"], 2)
        self.provider.respond = lambda _: answer("back")
        self.app.stop()
        self.app.start()
        for name, sid, rid, qid in waiting:
            self.assertEqual(self.api("GET", "runs/" + rid)["status"], "waiting")
            self.app.send(sid, "T42", action="add_input", run_id=rid, question_id=qid)
            self.assertEqual(self.app.wait(rid, timeout=20)["output"], "back")
            old, new = self.api("GET", f"runs/{rid}/model-calls")
            self.assertNotIn("instruction_event_id", old)
            self.assertEqual(new.get("instruction_event_id"), change["event_id"] if name == "a" else None)
            self.assertEqual(new["messages"][0]["content"], "before-" + name)
            if name == "a":
                self.assertTrue(new["messages"][-1]["content"].endswith("after-a"))
        event = change["event_id"]
        self.assertEqual({r["id"] for r in self.api("GET", f"runs?system_prompt_event_id={event}")},
                         {r for name, _, r, _ in waiting if name == "a"})

    def test_removed_refresh_name_cannot_trigger_any_refresh(self):
        self.api("POST", "agents", {"id": "noalias", "tools": ["self.get"]})
        sid = self.api("POST", "sessions", {"agent_id": "noalias"})["id"]
        responses = iter([tool("refresh_tools", {}), answer("done")])
        self.provider.respond = lambda _: next(responses)
        rid = self.app.send(sid, "check unsupported name")["run_id"]
        run = self.app.wait(rid, timeout=15)
        self.assertEqual(run["status"], "completed", run.get("error"))
        failed, = self.api("GET", f"runs/{rid}/tool-calls")
        self.assertEqual(failed["status"], "failed")
        self.assertEqual(failed["error"], "unavailable native tool")
        self.assertNotIn("skill_index", run)
        self.assertNotIn("refresh_base_call_id", run)

    def test_invalid_scopes_are_rejected_without_modifying_the_agent(self):
        self.api("POST", "agents", {"id": "reject", "system_prompt": "base", "tools": ["self.get"]})
        for patch in ({"instructions": {"owner": "bad"}, "refresh_context": {"scopes": ["tools"]}},
                      {"name": "bad", "refresh_context": {"scopes": ["instructions"]}}):
            with self.assertRaises(HTTPError) as error:
                self.api("PATCH", "agents/reject", patch)
            self.assertEqual(error.exception.code, 400)
            error.exception.close()
        self.assertEqual(self.api("GET", "agents/reject")["system_prompt"], "base")
        sid = self.api("POST", "sessions", {"agent_id": "reject"})["id"]
        invalid = [{"scopes": []}, {"scopes": ["tools", "tools"]}, {"scopes": ["config"]},
                   {"scopes": "tools"}, {"agent_id": "other"}, {"scopes": None}]
        responses = iter([tool("refresh_context", args) for args in invalid] + [answer("done")])
        self.provider.respond = lambda _: next(responses)
        rid = self.app.send(sid, "check validation")["run_id"]
        self.assertEqual(self.app.wait(rid, timeout=20)["status"], "completed")
        self.assertEqual([c["status"] for c in self.api("GET", f"runs/{rid}/tool-calls")],
                         ["failed"] * len(invalid))

    def test_explicit_empty_prompt_keeps_a_link_when_system_role_is_absent(self):
        self.api("POST", "agents", {"id": "empty", "system_prompt": "", "tools": []})
        base, = self.base_events("empty")
        self.assertEqual(base["content"], "")
        sid = self.api("POST", "sessions", {"agent_id": "empty"})["id"]
        run = self.app.wait(self.app.send(sid, "ping")["run_id"], timeout=15)
        call, = self.api("GET", f"runs/{run['id']}/model-calls")
        self.assertEqual(run["status"], "completed")
        self.assertEqual(call["system_prompt_event_id"], base["id"])
        self.assertNotIn("system", [m["role"] for m in self.provider.calls[0]["messages"]])

    def test_legacy_waiting_run_resumes_from_its_snapshot_without_rewriting_history(self):
        self.api("POST", "agents", {"id": "legacy", "system_prompt": "pre-upgrade instructions"})
        sid = self.api("POST", "sessions", {"agent_id": "legacy"})["id"]
        self.provider.respond = lambda _: tool("ask_uuser", {"question": "Which ticket?"})
        rid = self.app.send(sid, "process the ticket")["run_id"]
        self.assertEqual(self.app.wait(rid, ("waiting", "failed"), timeout=15)["status"], "waiting")
        question, = self.api("GET", f"runs/{rid}/tool-calls")
        self.api("PATCH", "agents/legacy", {"system_prompt": "current instructions"})
        self.app.stop()

        # Only in this stopped, disposable HOME: reproduce the previous schema,
        # where catalog revisions and Run snapshots existed but prompt IDs did not.
        with closing(sqlite3.connect(self.app.home / "state" / "loom.db")) as db, db:
            db.execute("DROP TABLE agent_prompt_heads")
            db.execute("""UPDATE objects
                          SET doc=json_remove(doc,'$.system_prompt_event_id','$.base_system_prompt_event_id')
                          WHERE id=? OR parent=? OR json_extract(doc,'$.run_id')=?""", (rid, rid, rid))
            events = """SELECT id FROM objects WHERE kind='event' AND json_extract(doc,'$.type')
                        IN ('agent.system_prompt_updated','run.system_prompt_updated')"""
            db.execute(f"DELETE FROM outbox WHERE event_id IN ({events})")
            db.execute(f"DELETE FROM objects WHERE kind='event' AND id IN ({events})")

        self.app.start()
        current, = self.base_events("legacy")
        self.assertEqual(current["content"], "current instructions")
        archived, = self.api("GET", f"runs/{rid}/model-calls")
        self.assertIsNone(archived.get("system_prompt_event_id"))
        self.assertEqual(self.api("GET", f"events?type=run.system_prompt_updated&run_id={rid}"), [])
        self.provider.respond = lambda _: answer("resumed")
        self.app.send(sid, "T42", action="add_input", run_id=rid, question_id=question["id"])
        resumed = self.app.wait(rid, timeout=15)
        self.assertEqual(resumed["output"], "resumed")
        self.assertIsNone(resumed.get("system_prompt_event_id"))
        historical, continuation = self.api("GET", f"runs/{rid}/model-calls")
        self.assertEqual(historical, archived)
        self.assertIsNone(continuation.get("base_system_prompt_event_id"))
        actual = self.provider.calls[-1]["messages"][0]["content"]
        self.assertEqual(actual, "pre-upgrade instructions")
        self.assertEqual(self.api("GET", f"events/{continuation['system_prompt_event_id']}")["content"], actual)
        self.assertEqual(self.api("GET", f"runs?system_prompt_event_id={current['id']}"), [])

    def test_effective_edits_from_api_and_home_survive_restart(self):
        agent = self.api("POST", "agents", {"id": "helper", "system_prompt": "A"})
        initial, = self.base_events("helper")
        self.assertEqual(initial["agent_revision"], agent["revision"])
        self.assertEqual(initial["content"], "A")

        self.api("PATCH", "agents/helper", {"system_prompt": "A"})
        self.api("PATCH", "agents/helper", {"description": "new description"})
        self.assertEqual(self.base_events("helper"), [initial])

        updated = self.api("PATCH", "agents/helper", {"system_prompt": "B"})
        with self.assertRaises(HTTPError) as stale:
            self.api("PATCH", "agents/helper", {
                "system_prompt": "rejected", "expected_revision": agent["revision"],
            })
        self.assertEqual(stale.exception.code, 409)
        stale.exception.close()

        # Restore A via HOME after the API accepted B. Both A events must survive.
        spec = self.app.home / "agents" / "helper" / "agent.yaml"
        spec.write_text(json.dumps({**updated, "instructions": {"owner": "A", "self": ""}}), encoding="utf-8")
        self.api("POST", "catalog/apply", {}, token="admin-token")
        history = self.base_events("helper")
        self.assertEqual([row["content"] for row in history], ["A", "B", "A"])
        self.assertEqual(len({row["id"] for row in history}), 3)
        self.assertEqual(history[1]["agent_revision"], updated["revision"])
        self.api("POST", "catalog/apply", {}, token="admin-token")
        self.app.stop()
        self.app.start()
        self.assertEqual(self.base_events("helper"), history)
        trigger = self.api("POST", "events", {"content": "check the restored version"})
        dispatch = self.api("POST", "dispatches", {
            "trigger": {"type": "direct", "event_id": trigger["id"]},
            "rule": {"type": "fixed", "action": "start_run", "target": {"agent_id": "helper"}},
        })
        delivery, = self.api("GET", f"dispatches/{dispatch['id']}/deliveries")
        run = self.app.wait(delivery["run_id"], timeout=15)
        self.assertEqual(run["status"], "completed")
        self.assertEqual(run["system_prompt_event_id"], history[-1]["id"])
        self.assertEqual(self.api("GET", f"events/{initial['id']}"), initial)

    def test_old_run_pins_base_and_records_each_actual_model_prompt(self):
        for version in ("1", "2"):
            code = (
                "return function(loom) loom.register_section("
                f"{{id='guide',text='guide-{version}'}}) end"
            )
            self.api("POST", "plugins/guide/versions", {"version": version, "code": code},
                     token="admin-token")
        self.api("POST", "plugins", {
            "id": "guide", "package": "guide", "version": "1", "enabled": True,
            "allowed_agents": ["assistant"],
        }, token="admin-token")
        self.api("POST", "agents", {"id": "assistant", "system_prompt": "original-base"})
        sid = self.api("POST", "sessions", {"agent_id": "assistant"})["id"]
        responses = iter([
            tool("ask_uuser", {"question": "Which build?"}),
            answer("new Run completed"),
            answer("original Run resumed"),
        ])
        self.provider.respond = lambda _: next(responses)
        old_id = self.app.send(sid, "ask me for the build")["run_id"]
        waiting = self.app.wait(old_id, ("waiting", "failed"), timeout=15)
        self.assertEqual(waiting["status"], "waiting", waiting.get("error"))
        question, = self.api("GET", f"runs/{old_id}/tool-calls")

        self.api("PATCH", "agents/assistant", {"system_prompt": "updated-base"})
        self.api("PATCH", "plugins/guide", {"version": "2"}, token="admin-token")
        original, updated = self.base_events("assistant")
        self.app.stop()
        self.app.start()
        new_id = self.app.send(sid, "a separate request")["run_id"]
        new = self.app.wait(new_id, timeout=15)
        self.assertEqual(new["output"], "new Run completed")
        self.assertEqual(new["system_prompt_event_id"], updated["id"])

        self.app.send(sid, "T42", action="add_input", run_id=old_id, question_id=question["id"])
        old = self.app.wait(old_id, timeout=15)
        self.assertEqual(old["output"], "original Run resumed")
        self.assertEqual(old["system_prompt_event_id"], original["id"])
        old_first, old_next = self.api("GET", f"runs/{old_id}/model-calls")
        new_call, = self.api("GET", f"runs/{new_id}/model-calls")
        observations = [
            (old_first, original, "guide-1"),
            (new_call, updated, "guide-2"),
            (old_next, original, "guide-2"),
        ]
        self.assertEqual(len(self.provider.calls), len(observations))
        for request, (call, base, section) in zip(self.provider.calls, observations):
            self.assertEqual(call["base_system_prompt_event_id"], base["id"])
            effective_id = call["system_prompt_event_id"]
            effective = self.api("GET", f"events/{effective_id}")
            sent, = [m["content"] for m in request["messages"] if m["role"] == "system"]
            self.assertEqual(effective["content"], sent)
            self.assertEqual(call["messages"][0]["content"], sent)
            self.assertIn(base["content"], sent)
            self.assertIn(section, sent)
            query = f"system_prompt_event_id={effective_id}"
            affected_run, = self.api("GET", f"runs?{query}")
            self.assertEqual(affected_run["id"], call["run_id"])
            actual_call, = self.api("GET", f"runs/{call['run_id']}/model-calls?{query}")
            self.assertEqual(actual_call["id"], call["id"])
        self.assertNotEqual(old_first["system_prompt_event_id"], old_next["system_prompt_event_id"])
        for base, rid in [(original, old_id), (updated, new_id)]:
            affected = self.api("GET", f"runs?system_prompt_event_id={base['id']}")
            self.assertEqual([run["id"] for run in affected], [rid])
        self.assertFalse(self.provider.errors)

    def test_agent_and_owner_scope_and_internal_prompt_authority(self):
        self.api("POST", "agents", {"id": "first", "system_prompt": "first base"})
        self.api("POST", "agents", {"id": "second", "system_prompt": "second base"})
        first, = self.base_events("first")
        second, = self.base_events("second")
        self.assertNotEqual(first["id"], second["id"])
        for token in ("user-token", "source-token"):
            with self.assertRaises(HTTPError) as spoof:
                self.api("POST", "events", {
                    "type": "agent.system_prompt_updated", "agent_id": "first",
                    "content": "untrusted replacement",
                }, token=token)
            self.assertIn(spoof.exception.code, (400, 403))
            spoof.exception.close()

        sid = self.api("POST", "sessions", {"agent_id": "first"})["id"]
        delivery = self.app.send(sid, "execute", system_prompt_event_id=second["id"])
        run = self.app.wait(delivery["run_id"], timeout=15)
        self.assertEqual(run["status"], "completed")
        self.assertEqual(run["system_prompt_event_id"], first["id"])
        self.assertIn("first base", self.provider.calls[0]["messages"][0]["content"])
        self.assertEqual(self.base_events("first", token="other-token"), [])
        with self.assertRaises(HTTPError) as foreign:
            self.api("GET", f"events/{first['id']}", token="other-token")
        self.assertEqual(foreign.exception.code, 404)
        foreign.exception.close()
        rows = self.api("GET", f"runs?system_prompt_event_id={first['id']}", token="other-token")
        self.assertEqual(rows, [])


if __name__ == "__main__":
    unittest.main()
