"""Exercise real native deployment and shared DB/Redis across restarts.
Only model output is synthetic. Set LOOM_REDIS_URL and optionally LOOM_DATABASE_URL.
"""

import argparse
import json
import os
import sys
import tempfile
import threading
import uuid
from contextlib import ExitStack
from http.server import ThreadingHTTPServer
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from acceptance_internal_tools import OiPeer
from harness import free_port
from oi_workspace_e2e import eventually

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import deploy


def scenario(bundle, root):
    model = ThreadingHTTPServer(("127.0.0.1", 0), OiPeer)
    model.models, model.model_gate = [], None
    threading.Thread(target=model.serve_forever, daemon=True).start()
    source = f"http://127.0.0.1:{model.server_port}"
    os.environ["LOOM_MODEL_ROUTES"] = json.dumps(
        {"fixture": {"model": "test", "base_url": source}}
    )
    args = argparse.Namespace(
        state=root,
        workspace=root / "projects",
        bundle=bundle,
        bind="127.0.0.1:" + str(free_port()),
        ois_port=free_port(),
        role="native",
        reuse_oi=False,
    )
    base = "http://" + args.bind + "/api/"

    def api(path, body=None, method=None):
        admin = (root / "ra/admin-token").read_text()
        req = Request(
            base + path,
            method=method,
            data=json.dumps(body).encode() if body is not None else None,
            headers={
                "Content-Type": "application/json",
                "Authorization": "Bearer " + admin,
                "Idempotency-Key": uuid.uuid4().hex,
            },
        )
        try:
            with urlopen(req, timeout=45) as response:
                return json.load(response)
        except HTTPError as exc:
            raise AssertionError((path, exc.code, exc.read()[:256])) from exc

    def invoke(session, action, args):
        event = api("events", {"content": "use " + json.dumps([action, args])})
        run_id = api(
            "events/" + event["id"] + "/deliveries",
            {"target": {"session_id": session}, "action": "start_run"},
        )["run_id"]

        def terminal():
            run = api("runs/" + run_id)
            return (
                run if run["status"] in ("failed", "completed", "cancelled") else None
            )

        outcome = eventually(terminal, timeout=65)
        calls = api("runs/" + run_id + "/tool-calls")
        assert outcome["status"] == "completed", outcome.get("error")
        assert all(c["status"] == "completed" for c in calls), [
            (c["tool_id"], c.get("error")) for c in calls
        ]
        assert calls[-1]["external_dispatch"]["transport"] == "core"
        return calls[-1]["result"]["structuredContent"]

    def home(action, **kwargs):
        env = json.loads((root / "ra/env.json").read_text())
        data = deploy.api(
            env["LOOM_OI_LOCAL_URL"],
            "/api/v1/exec",
            env["OI_ACCESS"],
            {
                "service": "ra-home",
                "action": action,
                "arguments": kwargs,
                "expected_source": {
                    "channel": "ra-main",
                    "app": "ra-home",
                    "action": action,
                },
            },
            expected=(root / "ra/ois-id").read_text(),
        )
        assert "result" in data, str(data)[:250]
        return data["result"]

    def reuse_oi():
        current = json.loads((root / "ra/env.json").read_text())
        instance = (root / "ra/ois-id").read_text()
        old_config = (root / "ois/ois.yaml").read_bytes()
        other = root / "reuse"
        overrides = {
            k: current[k]
            for k in ("LOOM_OI_LOCAL_URL", "LOOM_OI_LOCAL_WORKSPACE_TOKEN")
        }
        overrides.update(LOOM_OI_LOCAL_INSTANCE_ID=instance)
        secondary = argparse.Namespace(**vars(args))
        secondary.state = other
        secondary.bind = "127.0.0.1:" + str(free_port())
        secondary.reuse_oi = True
        with patch.dict(os.environ, overrides), ExitStack() as reuse:
            # Isolated RA should use its own SQLite event queue when its
            # operator supplies only the external OIS pairing.
            for key in (
                "LOOM_DATABASE_URL",
                "LOOM_REDIS_URL",
                "LOOM_REDIS_STREAM",
                "LOOM_EVENT_BUS",
            ):
                os.environ.pop(key, None)
            running = deploy.launch(secondary, reuse)
            assert (
                deploy.api("http://" + secondary.bind, "/health")["event_bus"]
                == "local"
            )
            assert (
                len(running) == 1
                and not (other / "oic").exists()
                and not (other / "ois").exists()
            )
            assert (other / "ra/ois-id").read_text() == instance
            assert (root / "ois/ois.yaml").read_bytes() == old_config
            token = (other / "ra/admin-token").read_text()
            directory = eventually(
                lambda: deploy.api(
                    "http://" + secondary.bind,
                    "/api/agents/assistant/workspaces",
                    token,
                )
            )
            assert directory[0]["alias"] == "local"
            print(
                "Reused an existing OIS without provisioning or modifying it.",
                flush=True,
            )

    def choices(n):
        def ready():
            rows = api("agents/assistant/workspaces")
            if len(rows) == n and all(len(p["actions"]) == 11 for p in rows):
                return {
                    p["alias"]: {k: p[k] for k in ("instance", "workspace_ref")}
                    for p in rows
                }

        return eventually(ready)

    try:
        with ExitStack() as stack:
            deploy.launch(args, stack)
            first = choices(1)
            reuse_oi()
            path = "agents/assistant/agent.yaml"
            assert home("list_directory", path=".")["items"] == [path]
            resource = home("read_file", path=path)
            edited = resource["content"].replace("name: Loom", "name: Proof")
            assert edited != resource["content"]
            revision = home(
                "write_file",
                path=path,
                content=edited,
                expected_revision=resource["revision"],
            )["revision"]
            assert revision != resource["revision"]
            assert "name: Proof" in home("read_file", path=path)["content"]
            assert api("agents/assistant")["name"] == "Proof"
            print(
                "Logical HOME list, revisioned write and read back verified", flush=True
            )
            (manager,) = api("workspace-managers")
            prefix = (
                "workspace-managers/"
                + manager["instance"]
                + "/"
                + manager["service"]
                + "/"
            )
            api(
                prefix + "create_workspace",
                {
                    "name": "two",
                    "alias": "two",
                    "environment": "projects",
                    "apps": ["filesystem", "shell", "skills"],
                    "directory": "two",
                },
            )
            projects = choices(2)
            assert (
                first["local"] == projects["local"]
                and first["local"] != projects["two"]
            )
            parallel = api(
                "sessions",
                {"agent_id": "assistant", "workspaces": list(projects.values())},
            )
            assert len(parallel["workspaces"]) == 2 and not parallel["workspace"]
            for name, project in projects.items():
                single = api(
                    "sessions", {"agent_id": "assistant", "workspaces": [project]}
                )
                cmd = (
                    f"[IO.File]::WriteAllText((Join-Path $PWD 'proof.txt'), '{name}')"
                    if os.name == "nt"
                    else f"printf '{name}' > proof.txt"
                )
                result = invoke(single["id"], name + "_exec_command", {"cmd": cmd})
                assert result["exit_code"] == 0, result
            for name in reversed(projects):
                assert (
                    invoke(parallel["id"], name + "_read_file", {"path": "proof.txt"})[
                        "text"
                    ]
                    == name
                )
                assert invoke(parallel["id"], name + "_list_skills", {}) is not None
            print(
                "Two independently writable projects; shared session, filesystem and skills verified",
                flush=True,
            )
            api(
                prefix + "stop_workspace",
                {"workspace_id": projects["two"]["workspace_ref"]},
            )
            assert choices(1) == first
            selected = api(
                "agents/assistant/tools/preview", {"session_id": parallel["id"]}
            )
            assert not any(t.get("model_name", "").startswith("two_") for t in selected)
            assert (
                invoke(parallel["id"], "local_read_file", {"path": "proof.txt"})["text"]
                == "local"
            )
            previous = (root / "ra/ois-id").read_text()
        with ExitStack() as stack:
            deploy.launch(args, stack)
            assert previous == (root / "ra/ois-id").read_text()
            assert choices(1) == first
            assert len(api("agents")) == 1
            assert home("read_file", path=path)["revision"] == revision
            api(
                prefix + "start_workspace",
                {"workspace_id": projects["two"]["workspace_ref"]},
            )
            assert choices(2) == projects
            assert (
                invoke(parallel["id"], "two_read_file", {"path": "proof.txt"})["text"]
                == "two"
            )
            print(
                "Withdrawal and restart preserved project IDs, choices and files",
                flush=True,
            )
    finally:
        model.shutdown()
        model.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--temp", type=Path)
    a = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ra", dir=a.temp) as state:
        scenario(a.bundle.resolve(), Path(state).resolve())
