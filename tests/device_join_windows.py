"""End-to-end clean-profile enrollment. Requires Windows, Chromium, Node playwright-core,
a Windows RA release with its client archive and a scratch Redis (or --redis-helper).
The deterministic model requests real tools. No external model or user profile needed.
"""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import threading
import uuid
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import compose_smoke as smoke

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "scripts"))
import deploy


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def stop_profiles(root):
    for cfg in (root / "Local/Loom/devices").glob("*/oic.yaml"):
        for cli in cfg.parent.glob("*/oic.exe"):
            subprocess.run(
                [cli, "--config", cfg, "stop"], capture_output=True, timeout=25,
                creationflags=subprocess.CREATE_NO_WINDOW
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--redis-helper", type=Path)
    parser.add_argument("--artifacts", type=Path)
    opts = parser.parse_args()
    assert os.name == "nt"
    if opts.artifacts:
        opts.artifacts.mkdir(parents=True, exist_ok=True)
    os.environ["NO_PROXY"] = "*"
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="join-")))
        os.environ["TEMP"] = os.environ["TMP"] = str(root)
        if opts.redis_helper:
            redis = subprocess.Popen([opts.redis_helper], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     creationflags=subprocess.CREATE_NO_WINDOW)
            stack.callback(redis.wait, 10)
            stack.callback(redis.stdin.close)
            os.environ["LOOM_REDIS_URL"] = "redis://" + redis.stdout.readline().decode().strip()
        assert os.getenv("LOOM_REDIS_URL"), "supply a scratch Redis"
        for key in ("LOOM_RA_PUBLIC_URL", "LOOM_OI_PUBLIC_URL", "LOOM_DATABASE_URL", "OIS_DATABASE_URL",
                    "OIS_REDIS_URL", "LOOM_PEER_REDIS_URL", "LOOM_OI_PEERS", "LOOM_RA_MANAGEMENT",
                    "LOOM_RA_HOME", "DEEPSEEK_API_KEY"):
            os.environ.pop(key, None)
        model = stack.enter_context(smoke.ThreadingHTTPServer(("127.0.0.1", 0), smoke.Model))
        threading.Thread(target=model.serve_forever, daemon=True).start()
        stack.callback(model.shutdown)
        os.environ.update(LOOM_DEFAULT_MODEL="fixture", LOOM_MODEL_ROUTES=json.dumps(
            {"fixture": {"model": "fixture", "base_url": "http://127.0.0.1:" + str(model.server_port)}}))
        args = argparse.Namespace(role="native", state=root/"state", workspace=root/"server",
                                  bind="127.0.0.1:"+str(port()), ois_port=port(),
                                  bundle=opts.bundle.resolve(), reuse_oi=False)
        deploy.launch(args, stack)
        base = "http://" + args.bind
        token = (args.state / "ra/admin-token").read_text().strip()

        def api(path, body=None, method=None):
            req = Request(base+"/api/"+path, data=json.dumps(body).encode() if body is not None else None,
                          method=method, headers={"Authorization":"Bearer "+token,
                          "Content-Type":"application/json","Idempotency-Key":uuid.uuid4().hex})
            with urlopen(req, timeout=30) as res:
                return json.load(res)

        smoke.api = api
        project = root / "已有项目 with spaces"
        project.mkdir()
        proof = uuid.uuid4().hex
        (project / "probe.txt").write_text(proof)
        profile = root / "clean"
        profile.mkdir()
        stack.callback(stop_profiles, profile)
        old = api("sessions", {"agent_id":"assistant"})
        assert api("agents/assistant/device-invitations/server") == {"state":"waiting"}
        try:
            api("agents/assistant/device-invitations", {"url":"https://invalid.example"})
        except HTTPError as exc:
            assert exc.code == 400
        else:
            raise AssertionError("caller can override pairing target")
        api("agents", {"id":"other","name":"other"})
        browser = subprocess.run(["node", HERE/"device_join_windows.cjs"], input=json.dumps({
            "base":base,"token":token,"root":str(profile),"project":str(project),
            "artifacts":str(opts.artifacts.resolve()) if opts.artifacts else None
        }).encode(), stdout=subprocess.PIPE, timeout=240)
        print(browser.stdout.decode("utf8", errors="replace"))
        browser.check_returncode()
        sid = next(x.split()[1] for x in browser.stdout.decode().splitlines() if x.startswith("SESSION "))
        rows = api("agents/assistant/workspaces")
        assert set(next(p for p in rows if p["alias"]=="local")["actions"]) == smoke.SERVER_ACTIONS
        assert len([p for p in rows if p["alias"]=="deskone"]) == 1
        device = next(p for p in rows if p["alias"]=="deskone")
        w = {k:device[k] for k in ("instance","workspace_ref")}
        assert "read_file" in device["actions"] and "list_skills" in device["actions"]
        assert set(device["actions"]).isdisjoint({"exec_command","write_stdin","write_file","edit_file"})
        host = next(p for p in api("workspace-managers") if p["host"] == device["host"])
        assert host["service"] is None and host["actions"] == []
        assert any(p["workspace_ref"] == device["workspace_ref"] and p["ready"] for p in host["projects"])
        assert not any(p["host"] == device["host"] for p in api("agents/other/workspaces?all=true"))
        try:
            api("sessions",{"agent_id":"other","workspaces":[w]})
        except HTTPError as exc:
            assert exc.code == 403, exc.code
        else:
            raise AssertionError("another Agent could use the device")
        assert api("sessions/"+old["id"]).get("workspaces")==old.get("workspaces")
        assert any(p["workspace_ref"]==w["workspace_ref"] for p in api("sessions/"+sid)["workspaces"])
        print("PASS agent scope, session persistence, no terminal, write or host management")
        steps = [("read_file",{"target":device["target"],"path":"probe.txt"}),
                 ("code_exec",{"code":"return tools.call('read_file',{target=" + json.dumps(device["target"]) + ",path='probe.txt'}).structuredContent.text"})]
        calls = smoke.invoke(sid,"steps",steps)
        assert all(proof in str(c["result"]) for c in calls[:2]) and len(calls)>=2
        print("PASS direct + Code Mode on selected folder")
        (cfg,) = (profile/"Local/Loom/devices").glob("*/oic.yaml")
        (cli,) = cfg.parent.glob("*/oic.exe")
        assert not list(cfg.parent.rglob("invite.json"))
        def device_cli(operation):
            subprocess.run([cli, "--config", cfg, operation], capture_output=True,
                           timeout=30, check=True, creationflags=subprocess.CREATE_NO_WINDOW)
        def available():
            return [p for p in api("agents/assistant/workspaces") if p["host"] == device["host"]]
        device_cli("stop")
        deploy.wait(lambda: not available(), "device offline", timeout=45)
        device_cli("start")
        deploy.wait(available, "device reconnected", timeout=45)
        assert available() == [device]
        proof = uuid.uuid4().hex
        (project / "probe.txt").write_text(proof)
        assert proof in str(smoke.invoke(sid, "read_file", {"target":device["target"],"path":"probe.txt"})[0]["result"])
        print("PASS original session reopened exactly one workspace after OIC restart")


if __name__ == "__main__":
    main()
