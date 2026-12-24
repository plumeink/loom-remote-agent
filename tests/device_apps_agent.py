"""Scripted loopback model for device_apps_windows.py --agent.

Only the model is simulated. Both the approval and delegated cases use the
normal RA API, scheduler, OIS, signed publication plan and Windows OIC.
"""

from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import threading


APP = "code-mode"
WIRE = "device_apps"


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path != "/v1/chat/completions":
            return self.send_error(404)
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        model = self.server
        messages = request["messages"]
        # Check disclosure at the actual provider boundary. Never save the
        # full messages, which can contain the user's private prompt.
        model.offers.append({t["function"]["name"] for t in request.get("tools", [])})
        if len(model.offers) == 1:
            message = {
                "role": "assistant",
                "content": None,
                "tool_calls": [{
                    "id": "fixture_install",
                    "type": "function",
                    "function": {"name": WIRE, "arguments": json.dumps(model.arguments)},
                }],
            }
        else:
            ids = {
                call["id"] for m in messages if m["role"] == "assistant"
                for call in m.get("tool_calls") or [] if call["function"]["name"] == WIRE
            }
            model.results = [
                m["content"] for m in messages
                if m["role"] == "tool" and m.get("tool_call_id") in ids
            ]
            message = {"role": "assistant", "content": "Checked the installation receipt."}
        data = json.dumps({"choices": [{
            "message": message,
            "finish_reason": "tool_calls" if "tool_calls" in message else "stop",
        }]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def configure(stack, env):
    model = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Model))
    route = {"base_url": f"http://127.0.0.1:{model.server_port}/v1", "model": "device-test"}
    env["LOOM_MODEL_ROUTES"] = json.dumps({"test": route})
    env["LOOM_DEFAULT_MODEL"] = "test"
    threading.Thread(target=model.serve_forever, daemon=True).start()
    stack.callback(model.shutdown)
    return model


def exercise(model, api, wait, host, publisher, versions, endpoint, viewer):
    def apps(agent="assistant"):
        return [
            row for row in api(f"agents/{agent}/capabilities")
            if row.get("host") == host and row.get("kind") == "app"
            and row.get("app") == APP
        ]

    def installed():
        return [p for p in api(endpoint + "list_apps", {})["apps"] if p["name"] == APP]

    def preview(sid):
        return api("agents/assistant/tools/preview", {"session_id": sid})

    def remove():
        for instance in api(endpoint + "list_instances", {})["instances"]:
            if instance.get("package") != APP:
                continue
            assert instance["instance_id"] == APP
            if instance["ready"] or instance["autostart"]:
                api(endpoint + "stop_instance", {"instance_id": APP})
            api(endpoint + "remove_instance", {"instance_id": APP})
        if installed():
            api(endpoint + "uninstall_app", {"name": APP})
        assert not installed()
        wait(lambda: not apps(), "App withdrawal", timeout=12)

    def exercise_one(version, review_required):
        model.offers = []
        model.results = []
        model.arguments = {"action": "install", "app": APP, "version": version}
        rule = {"publisher": publisher, "packages": [] if review_required else [APP]}
        api("agents/assistant", {"grants": {"device_apps": {host: rule}}}, method="PATCH")
        sid, other = [
            api("sessions", {"agent_id": "assistant", "selection": []})["id"]
            for _ in range(2)
        ]
        for session in (sid, other):
            assert api("sessions/" + session)["selection"] == []
            assert not any(tool.get("source") == "oi" for tool in preview(session))

        event = api("events", {"content": f"Install {APP} {version} on my authorized device."})
        rid = api("events/" + event["id"] + "/deliveries", {
            "target": {"session_id": sid}, "action": "start_run",
        })["run_id"]

        def done(allow_wait=True):
            state = api("runs/" + rid)
            terminal = state["status"] in ("completed", "failed", "cancelled")
            return state if terminal or (allow_wait and state["status"] == "waiting") else None

        def calls():
            return api(f"runs/{rid}/tool-calls")

        run = wait(done, "Agent installation", timeout=110)
        if review_required:
            assert run["status"] == "waiting", run["status"]
            pending, = calls()
            assert pending["status"] == "awaiting_approval"
            review = pending["install_review"]
            assert review["needs_admin"] and review["session_id"] == sid and review["host"] == host
            assert review["packages"][0]["name"] == APP and review["packages"][0]["version"] == version
            assert not installed() and not apps()
            path = "tool-calls/" + pending["id"] + "/approval"
            decision = {"allow": True, "arguments": pending["arguments"]}
            try:
                api(path, decision, viewer, key="viewer-cannot-approve")
            except RuntimeError as e:
                assert e.args[0][0] == 403
            else:
                raise AssertionError("viewer approved a device installation")
            api(path, decision, key="approve-agent-device-install")
            run = wait(
                lambda: done(allow_wait=False),
                "Agent continuation after approval", timeout=110,
            )
        assert run["status"] == "completed", run["status"]
        call, = calls()
        assert call["tool_id"] == "device_apps" and call["status"] == "completed", (
            call["tool_id"], call["status"], call.get("error")
        )
        assert call["install_review"]["needs_admin"] is review_required
        assert bool(call.get("approval_decision")) is review_required
        receipt = call["result"]
        assert receipt["installed"] and receipt["version"] == version
        assert receipt["refresh"]["revision"] == run["tool_directory_revision"] == 1
        assert len(model.offers) == 2 and WIRE in model.offers[0]
        returned, = model.results
        assert receipt["instance_ref"] in returned and "plan_id" not in returned
        release, = installed()
        assert release["version"] == version
        instance, = apps()
        assert not apps("other")
        assert instance["instance_ref"] == receipt["instance_ref"] and receipt["instance_revision"]
        selection, = api("sessions/" + sid)["selection"]
        assert selection["ref"] == instance["ref"]
        assert set(selection["actions"]) == {op["action"] for op in receipt["tools"]}
        assert api("sessions/" + other)["selection"] == []
        assert not any(t.get("capability_ref") == instance["ref"] for t in preview(other))
        selected = [t for t in preview(sid) if t.get("capability_ref") == instance["ref"]]
        assert selected and {t["binding"]["member"] for t in selected} == set(selection["actions"])
        assert {t["model_name"] for t in selected} == {t["name"] for t in receipt["tools"]}
        assert all(t["binding"]["expected_revision"] == receipt["instance_revision"] for t in selected)
        print("PASS Agent", "approved" if review_required else "delegated",
              APP, version, "same Run refresh; other Session unselected", flush=True)

    assert not installed() and not apps()
    for version, reviewed in [(versions[0], False), (versions[-1], True)]:
        try:
            exercise_one(version, reviewed)
        finally:
            remove()
    api("agents/assistant", {"grants": {"device_apps": {}}}, method="PATCH")
    print("PASS Agent applications removed and device grant cleared", flush=True)
