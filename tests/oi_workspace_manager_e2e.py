"""Real OIS, OIC, Remote Agent and three official packages. Only the model is a fixture.

Build loom-oi/scripts/build-workspace.py for this host. Pass its output via --bundle.
"""
import argparse
from contextlib import ExitStack
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import threading
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from acceptance_internal_tools import FILES, SHELL, SKILLS, OiPeer
from harness import Instance, free_port
from oi_onboarding_e2e import request
from oi_workspace_e2e import eventually, launch, write


def run(bundle, folder, stack, browser=False):
    ext = ".exe" if os.name == "nt" else ""
    host_id = {"win32": "windows-a", "darwin": "mac-a"}.get(sys.platform, "linux-a")
    url = f"http://127.0.0.1:{free_port()}"
    env = dict(os.environ)
    for key in ("ADMIN", "CHANNEL", "CONSUMER"):
        env["TEST_" + key] = secrets.token_hex(32)
    write(folder / "ois.yaml", {
        "version": 1, "state_dir": "./server",
        "server": {"listen": url.split("//")[1], "public_url": url, "data_file": "./server/config.json"},
        "admin": {"token_env": "TEST_ADMIN"},
        "channels": {"ch": {"expected_host_id": host_id, "credential_env": "TEST_CHANNEL"}},
        "workspaces": {"credential_env": "TEST_CONSUMER", "management_credential_env": "TEST_CONSUMER"},
    })
    launch(stack, bundle / ("ois" + ext), folder / "ois.yaml", env, folder)
    marker = eventually(lambda: request(url + "/.well-known/loom-oi"))
    apps = ["filesystem", "shell", "skills"]
    projects = folder / "projects"
    home = folder / "home"
    for root, tag in [(projects / "one", "ONE-SKILL-A"), (projects / "oi", "OI-SKILL-B"), (home, "shared")]:
        package = root / ".agents/skills" / ("shared-check" if root == home else "workspace-check")
        package.mkdir(parents=True)
        (package / "SKILL.md").write_text(
            f"---\nname: {package.name}\ndescription: Skill from {tag}\n---\nInstructions: {tag}\n", encoding="utf-8")
    write(folder / "oic.yaml", {
        "version": 1, "state_dir": "./host",
        "host": {"id": host_id, "name": "fixture"}, "channel": {"id": "ch"},
        "ois": {"url": url, "credential_env": "TEST_CHANNEL"},
        "app_config": {"filesystem": {"read_only": False}, "skills": {"home": str(home)}},
        "workspace_manager": {
            "environments": {"projects": str(projects)},
            "packages": {app: str(bundle / "apps" / app / "app.yaml") for app in apps},
        },
    })
    model = ThreadingHTTPServer(("127.0.0.1", 0), OiPeer)
    model.models, model.model_gate = [], None
    stack.callback(model.server_close)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    stack.callback(model.shutdown)
    routes = {"test": {"base_url": f"http://127.0.0.1:{model.server_port}", "model": "fixture"}}
    ra = stack.enter_context(Instance({
        "LOOM_OI_LOCAL_URL": url, "LOOM_OI_LOCAL_INSTANCE_ID": marker["instance_id"],
        "LOOM_OI_LOCAL_WORKSPACE_TOKEN": env["TEST_CONSUMER"], "LOOM_OI_LOCAL_OWNER": "qa",
        "LOOM_MODEL_ROUTES": json.dumps(routes), "LOOM_DEFAULT_MODEL": "test",
    }))
    ra.api("POST", "agents", {"id": "primary"})
    admin = "admin-token"
    managers = lambda: ra.api("GET", "workspace-managers", token=admin)
    assert not managers()
    launch(stack, bundle / ("oic" + ext), folder / "oic.yaml", env, folder)
    manager = eventually(lambda: next((m for m in managers() if m["ready"]), None))
    prefix = "workspace-managers/" + manager["instance"] + "/" + manager["service"] + "/"

    def manage(action, key=None, **args):
        return ra.api("POST", prefix + action, args, token=admin, key=key)

    assert not manage("list_workspaces")["workspaces"]
    assert set(apps) <= {a["code"] for a in manage("list_available_apps", environment="projects")["apps"]}
    print("Discovered an empty host and its installed packages", flush=True)
    for name in ["one", "oi"]:
        args = dict(name="loom-" + name, alias="loom-" + name, apps=apps, environment="projects", directory=name)
        project = manage("create_workspace", key="create-" + name, **args)
        assert manage("create_workspace", key="create-" + name, **args)["workspace_id"] == project["workspace_id"]
    listing = manage("list_workspaces")["workspaces"]
    assert len(listing) == 2, listing

    def choices():
        rows = ra.api("GET", "agents/primary/workspaces")
        if len(rows) == 2 and all(len(p["actions"]) == 11 for p in rows):
            return {p["alias"]: {k: p[k] for k in ("instance", "workspace_ref")} for p in rows}

    options = eventually(choices)
    targets = {p["alias"]: p["target"] for p in ra.api("GET", "agents/primary/workspaces")}
    both = [options["loom-one"], options["loom-oi"]]
    assert both[0] != both[1]
    ra.api("PATCH", "agents/primary", {"default_workspaces": both}, token=admin)
    sessions = [ra.api("POST", "sessions", {"agent_id": "primary", "workspaces": [p]})["id"] for p in both]
    multi = ra.api("POST", "sessions", {"agent_id": "primary"})
    assert multi["workspaces"] == both and multi["workspace"] is None
    assert not ra.api("POST", "sessions", {"agent_id": "primary", "workspaces": []})["workspaces"]
    print("Two independent projects, one package installation, three sessions", flush=True)

    def invoke(sid, name, args):
        rid = ra.send(sid, "use " + json.dumps([name, args]))["run_id"]
        outcome = ra.wait(rid)
        assert outcome["status"] == "completed", (name, outcome.get("error"))
        calls = ra.api("GET", f"runs/{rid}/tool-calls")
        assert len(calls) == 1 and calls[0]["status"] == "completed", (name, [(c.get("status"), c.get("error")) for c in calls])
        call = calls[0]
        assert call["oi_call_id"].startswith("call_"), call.get("result")
        assert call["binding"]["service"] == "workspace-" + options[call["binding"]["workspace"]["alias"]]["workspace_ref"]
        result = call["result"]
        assert not result.get("isError"), result
        return result["structuredContent"]

    for sid, alias, tag in zip(sessions, ("loom-one", "loom-oi"), ("ONE-A", "OI-B")):
        cmd = (f"[IO.File]::WriteAllText((Join-Path $PWD 'result.txt'), \"{tag}`n\")" if os.name == "nt"
               else f"printf '{tag}\\n' > result.txt")
        result = invoke(sid, "exec_command", {"cmd": cmd})
        assert result["exit_code"] == 0, result
    for sid, alias, tag in [(sessions[1], "loom-oi", "OI-B"), (sessions[0], "loom-one", "ONE-A")]:
        for active in (sid, multi["id"]):
            assert invoke(active, "read_file", {"target": targets[alias], "path": "result.txt"})["text"] == tag + "\n"
        assert (projects / alias[5:] / "result.txt").read_bytes() == (tag + "\n").encode()
        offered = {t["function"]["name"] for t in model.models[-1]["tools"]}
        assert set(FILES + SHELL + SKILLS) <= offered
    print("Verified project-bound Shell writes and interleaved file reads in single and multi selections", flush=True)
    # Check exactly what reached the provider, including the continuation path.
    functions = {t["function"]["name"]: t["function"] for t in model.models[-1]["tools"]}
    for action in ("exec_command", "write_stdin"):
        function = functions[action]
        assert set(function["parameters"]["properties"]["target"]["enum"]) == set(targets.values())
        assert "target" in function["parameters"]["required"]
        wait = function["parameters"]["properties"]["yield_time_ms"]
        assert (wait["minimum"], wait["maximum"]) == (0, 30000)
        assert "session_id" in function["description"] and 'chars=""' in function["description"]
    sid = multi["id"]
    bad = ra.send(sid, "use " + json.dumps(["exec_command", {"target": targets["loom-one"], "cmd": "echo invalid", "yield_time_ms": 60000}]))
    assert ra.wait(bad["run_id"])["status"] == "completed"
    rejected, = ra.api("GET", "runs/" + bad["run_id"] + "/tool-calls")
    assert rejected["status"] == "failed" and not rejected.get("oi_call_id")
    reason = model.models[-1]["messages"][-1]["content"]
    assert "yield_time_ms" in reason and "30000" in reason, reason
    history = ra.api("GET", f"sessions/{sid}/context/items")
    steps = [item for item in history if item["role"] == "tool"]
    assert {(item["tool_scope"], item["tool_id"].split(".")[-1]) for item in steps} >= {
        (targets["loom-one"], "read_file"), (targets["loom-oi"], "read_file"),
        (targets["loom-one"], "exec_command")}
    assert steps[-1]["tool_id"] == rejected["tool_id"] and "directory" not in steps[-1]
    cmd = "Start-Sleep -Seconds 1; Write-Output ready" if os.name == "nt" else "sleep 1; echo ready"
    started = invoke(sid, "exec_command", {"target": targets["loom-one"], "cmd": cmd, "yield_time_ms": 0})
    finished = invoke(sid, "write_stdin", {
        "target": targets["loom-one"], "session_id": started["session_id"], "chars": "", "yield_time_ms": 30000})
    assert finished["exit_code"] == 0 and "ready" in finished["output"], finished
    print("Verified wait guidance, pre-dispatch validation, continued execution and scoped history", flush=True)
    ra.stop()
    ra.start()
    eventually(choices)
    for sid, alias, tag in zip(sessions, ("loom-one", "loom-oi"), ("ONE-A", "OI-B")):
        assert invoke(sid, "read_file", {"target": targets[alias], "path": "result.txt"})["text"] == tag + "\n"
    print("Original Sessions reopened after RA restart without remapping", flush=True)
    refs = {}
    for alias, tag in [("loom-one", "ONE-SKILL-A"), ("loom-oi", "OI-SKILL-B")]:
        skills = invoke(multi["id"], "list_skills", {"target": targets[alias]})["items"]
        assert {s["name"] for s in skills} == {"workspace-check", "shared-check"}, skills
        ref = next(s["ref"] for s in skills if s["name"] == "workspace-check")
        refs[alias] = ref
        contents = invoke(multi["id"], "read_skill", {"target": targets[alias], "ref": ref})
        assert tag in json.dumps(contents)
    denied = ra.send(multi["id"], "use " + json.dumps(["read_skill", {"target": targets["loom-oi"], "ref": refs["loom-one"]}]))
    ra.wait(denied["run_id"])
    receipt, = ra.api("GET", "runs/" + denied["run_id"] + "/tool-calls")
    assert receipt["status"] == "failed" or receipt["result"].get("isError"), receipt
    assert "ONE-SKILL-A" not in json.dumps(receipt["result"])
    print("Verified per-project and shared Skills, rejected a sibling Skill reference", flush=True)
    if browser:
        subprocess.run(["node", str(Path(__file__).with_name("oi_workspace_manager_browser.cjs"))],
                       env={**os.environ, "LOOM_BROWSER_BASE": ra.base,
                            "LOOM_BROWSER_TRACE_SESSION": multi["id"], "LOOM_BROWSER_TRACE_ID": rejected["tool_id"],
                            "LOOM_BROWSER_TARGETS": json.dumps(targets)}, check=True)
        rows = manage("list_workspaces")["workspaces"]
        created = next(p for p in rows if p["name"] == "loom-browser-updated")
        assert sorted(created["apps"]) == sorted(apps) and created["directory"] == "browser"
        expected = {created["workspace_id"], both[1]["workspace_ref"]}
        assert any({w["workspace_ref"] for w in s["workspaces"]} == expected
                   for s in ra.api("GET", "sessions"))
        manage("delete_workspace", workspace_id=created["workspace_id"])
    # A third, unselected project supplies two independent ordinary members.
    # One ordinary Service also re-exports a selected project's exact instance.
    shared = manage("create_workspace", name="Shared", alias="shared", apps=["filesystem", "skills"],
                    environment="projects", directory="shared")
    def sources():
        catalog = request(url + "/api/v1/consumer/services", token=env["TEST_CONSUMER"])
        rows = {s.get("workspace_id"): s["actions"] for s in catalog["services"]}
        return rows if shared["workspace_id"] in rows else None

    rows = eventually(sources)
    def action(ref, name, export):
        source = next(m["source"] for m in rows[ref] if m["name"] == name)
        return {"name": export, "source": source}

    def publish(service, members):
        body = json.dumps({"actions": members, "publish": {"mcp": False}}).encode()
        req = Request(url + "/api/v1/services/" + service, method="PUT", data=body,
                      headers={"Authorization": "Bearer " + env["TEST_ADMIN"], "Content-Type": "application/json"})
        with urlopen(req, timeout=10) as response:
            assert 200 <= response.status < 300
        ra.api("POST", "plugins/" + manager["instance"] + "/refresh", {}, token=admin)

    x, y = [manager["instance"] + "." + s for s in ("library", "guides")]
    publish("library", [action(both[0]["workspace_ref"], "read_file", "duplicate"),
                        action(shared["workspace_id"], "list_directory", "browse")])
    publish("guides", [action(shared["workspace_id"], "list_skills", "lookup")])
    ra.api("PATCH", "agents/primary", {"grants": {"toolsets": [x, y]},
           "tools": [{"toolset": x}, {"toolset": y}], "default_services": []}, token=admin)
    sid = multi["id"]
    ra.api("PATCH", "sessions/" + sid, {"services": [x]})
    preview = ra.api("POST", "agents/primary/tools/preview", {"session_id": sid})
    names = {t["model_name"] for t in preview if t["source"] == "oi"}
    assert "filesystem_browse" in names and "filesystem_duplicate" not in names and "skills_lookup" not in names
    assert invoke(sid, "read_file", {"target": targets["loom-one"], "path": "result.txt"})["text"] == "ONE-A\n"
    ra.api("PATCH", "sessions/" + sid, {"services": [x, y]})
    for alias, service in [("filesystem_browse", "library"), ("skills_lookup", "guides")]:
        rid = ra.send(sid, "use " + json.dumps(["search_tools", {"query": alias}]))["run_id"]
        assert ra.wait(rid)["status"] == "completed"
        calls = ra.api("GET", f"runs/{rid}/tool-calls")
        assert any(c["tool_id"] == "code_exec" for c in calls)
        call, = [c for c in calls if c.get("oi_call_id")]
        assert call["status"] == "completed" and call["binding"]["service"] == service, call
        assert not call["result"].get("isError"), call["result"]
        assert not {"filesystem_browse", "skills_lookup", "filesystem_duplicate"} & {
            t["function"]["name"] for t in model.models[-1]["tools"]}
    ra.api("PATCH", "sessions/" + sid, {"services": []})
    manage("delete_workspace", workspace_id=shared["workspace_id"])
    print("Verified ordinary Service deduplication, search and Code Mode dispatch", flush=True)
    first = both[0]["workspace_ref"]
    item = manage("get_workspace", workspace_id=first)
    manage("update_workspace", workspace_id=first, revision=item["revision"], changes={"apps": ["filesystem"]})
    eventually(lambda: any(p["workspace_ref"] == first and len(p["actions"]) == len(FILES)
                           for p in ra.api("GET", "agents/primary/workspaces")))
    manage("stop_workspace", workspace_id=first)
    eventually(lambda: len(ra.api("GET", "agents/primary/workspaces")) == 1)
    stopped = next(p for p in manage("list_workspaces")["workspaces"] if p["workspace_id"] == first)
    assert {s["id"] for s in stopped["sessions"]} == {sessions[0], multi["id"]}
    assert invoke(multi["id"], "read_file", {"target": targets["loom-oi"], "path": "result.txt"})["text"] == "OI-B\n"
    manage("start_workspace", workspace_id=first)
    eventually(lambda: len(ra.api("GET", "agents/primary/workspaces")) == 2)
    manage("delete_workspace", workspace_id=first)
    assert (projects / "one/result.txt").is_file()
    assert ra.api("GET", "sessions/" + multi["id"])["workspaces"] == both
    print("Verified update, stop, start, delete and unaffected sibling", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", required=True, type=Path)
    parser.add_argument("--browser", action="store_true", help="Exercise workspace management in Chromium")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="loom-manager-") as tmp, ExitStack() as stack:
        folder = Path(tmp)
        try:
            run(args.bundle.resolve(), folder, stack, args.browser)
        except Exception as exc:
            if isinstance(exc, HTTPError):
                print(exc.read().decode(errors="replace")[:500])
            for path in folder.glob("*.log"):
                print(path.name, path.read_text(errors="replace")[-1200:])
            raise
