"""Real OIS, OIC, Remote Agent and official Apps. Only the model is a fixture.

Pass --bundle with ois, oic and apps/{filesystem,shell,skills}/app.yaml.
LOOM_TEST_BIN optionally selects the Remote Agent executable.
"""

import argparse
import json
import os
import secrets
import tempfile
import threading
from contextlib import ExitStack
from http.server import ThreadingHTTPServer
from pathlib import Path

from acceptance_internal_tools import FILES, SHELL, SKILLS, OiPeer
from harness import Instance, free_port
from oi_onboarding_e2e import request
from oi_workspace_e2e import eventually, launch, write


def run(bundle, folder, stack):
    suffix = ".exe" if os.name == "nt" else ""
    origin = f"http://127.0.0.1:{free_port()}"
    env = dict(os.environ)
    for name in ("ADMIN", "MANAGED", "LOCAL", "REMOTE"):
        env["OI_TEST_" + name] = secrets.token_hex(24)
    write(folder / "ois.yaml", {
        "version": 1, "state_dir": "./server",
        "server": {"listen": origin.split("//")[1], "public_url": origin, "data_file": "./server/config.json"},
        "admin": {"token_env": "OI_TEST_ADMIN"},
        "channels": {"channel-" + host: {"expected_host_id": host, "credential_env": "OI_TEST_" + host.upper()}
                     for host in ("local", "remote")},
        "workspaces": {"credential_env": "OI_TEST_MANAGED", "management_credential_env": "OI_TEST_MANAGED"},
    })
    launch(stack, bundle / ("ois" + suffix), folder / "ois.yaml", env, folder)
    marker = eventually(lambda: request(origin + "/.well-known/loom-oi"))

    apps = ["filesystem", "shell", "skills"]

    def host_client(host, *projects):
        config = folder / (host + ".yaml")
        home = folder / (host + "-home")
        home.mkdir()
        base = folder / host
        for project in projects:
            package = base / project / ".agents" / "skills" / "sample"
            package.mkdir(parents=True)
            (package / "SKILL.md").write_text(
                f"---\nname: sample\ndescription: Skill for {project}\n---\nInstructions for {project}.\n",
                encoding="utf-8",
            )
        write(config, {
            "version": 1, "state_dir": "./client-" + host,
            "host": {"id": host, "name": host}, "channel": {"id": "channel-" + host},
            "ois": {"url": origin, "credential_env": "OI_TEST_" + host.upper()},
            "app_config": {"filesystem": {"read_only": False}, "skills": {"home": str(home)}},
            "workspace_manager": {
                "environments": {"projects": str(base)},
                "packages": {app: str(bundle / "apps" / app / "app.yaml") for app in apps},
                "default": {"name": projects[0], "alias": projects[0], "environment": "projects",
                            "directory": projects[0], "apps": apps[:2] if host == "local" else apps},
            },
        })
        launch(stack, bundle / ("oic" + suffix), config, env, folder)

    host_client("local", "alpha", "beta")
    model = ThreadingHTTPServer(("127.0.0.1", 0), OiPeer)
    model.models, model.model_gate = [], None
    stack.callback(model.server_close)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    stack.callback(model.shutdown)
    routes = {"test": {"base_url": f"http://127.0.0.1:{model.server_port}", "model": "fixture"}}
    ra = stack.enter_context(Instance({
        "LOOM_OI_LOCAL_URL": origin, "LOOM_OI_LOCAL_INSTANCE_ID": marker["instance_id"],
        "LOOM_OI_LOCAL_WORKSPACE_TOKEN": env["OI_TEST_MANAGED"], "LOOM_OI_LOCAL_OWNER": "qa",
        "LOOM_MODEL_ROUTES": json.dumps(routes), "LOOM_DEFAULT_MODEL": "test",
    }))
    original = ra.api("POST", "agents", {"id": "primary"})

    admin = "admin-token"
    def choices(expected):
        def ready():
            rows = ra.api("GET", "agents/primary/workspaces?all=true", token=admin)
            keyed = {p["host"] + "." + p["alias"]: p for p in rows}
            if len(rows) == len(expected) and {k: len(p["actions"]) for k, p in keyed.items()} == expected:
                return keyed
        result = eventually(ready)
        print("Automatically discovered", expected, flush=True)
        return result

    first = choices({"local.alpha": 9})["local.alpha"]
    manager = next(m for m in ra.api("GET", "workspace-managers", token=admin) if m["host"] == "local")
    prefix = "workspace-managers/" + manager["instance"] + "/" + manager["instance_ref"] + "/"
    project = ra.api("POST", prefix + "get_workspace", {"workspace_id": first["workspace_ref"]}, token=admin)
    ra.api("POST", prefix + "update_workspace", {"workspace_id": first["workspace_ref"],
        "revision": project["revision"], "changes": {"apps": apps}}, token=admin)
    assert first["ref"] == choices({"local.alpha": 11})["local.alpha"]["ref"]
    ra.api("POST", prefix + "create_workspace", {"name": "beta", "alias": "beta", "environment": "projects",
        "directory": "beta", "apps": apps}, token=admin)
    host_client("remote", "gamma")
    available = choices({"local.alpha": 11, "local.beta": 11, "remote.gamma": 11})
    assert original == ra.api("GET", "agents/primary")
    assert not any(t["source"] == "oi" for t in ra.api("GET", "agents/primary/tools"))
    selection = [{"ref": row["ref"]} for row in available.values()]
    ra.api("PATCH", "agents/primary", {"allowed_selection": selection}, token=admin)
    sessions = {ref: ra.api("POST", "sessions", {"agent_id": "primary", "selection": [{"ref": row["ref"]}]})["id"]
                for ref, row in available.items()}

    def invoke(ref, action, args):
        host, project = ref.split(".")
        rid = ra.send(sessions[ref], "use " + json.dumps([action, args]))["run_id"]
        finished = ra.wait(rid)
        assert finished["status"] == "completed", (action, finished.get("error"))
        calls = ra.api("GET", f"runs/{rid}/tool-calls")
        assert len(calls) == 1 and calls[0]["status"] == "completed", (ref, action, calls)
        call = calls[0]
        assert call["oi_call_id"].startswith("call_")
        assert call["binding"]["instance_ref"] == available[ref]["instance_ref"]
        assert call["binding"]["source"]["channel"] == "channel-" + host
        assert call["binding"]["source"]["action"] == action
        offered = {t["function"]["name"] for t in model.models[-1]["tools"]}
        assert set(FILES + SHELL + SKILLS) <= offered
        print("Verified", project, action, flush=True)
        return call["result"]["structuredContent"]

    for ref in sessions:
        project = ref.split(".")[1]
        cmd = (f"[IO.File]::WriteAllText((Join-Path $PWD 'result.txt'), 'from-{project}')" if os.name == "nt"
               else f"echo from-{project} > result.txt")
        result = invoke(ref, "exec_command", {"cmd": cmd})
        assert result["exit_code"] == 0, result
    for ref in sessions:
        project = ref.split(".")[1]
        assert invoke(ref, "read_file", {"path": "result.txt"})["text"].strip() == "from-" + project
        assert (folder / ref.split(".")[0] / project / "result.txt").read_text(encoding="utf-8").strip() == "from-" + project
        rows = invoke(ref, "list_skills", {})["items"]
        assert len(rows) == 1 and rows[0]["description"] == "Skill for " + project, rows
        skill = invoke(ref, "read_skill", {"ref": rows[0]["ref"]})
        assert "Instructions for " + project in json.dumps(skill)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", required=True, type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="loom-managed-") as scratch, ExitStack() as stack:
        run(args.bundle.resolve(), Path(scratch), stack)
