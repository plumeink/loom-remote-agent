"""Test URL-only onboarding, scoped pairing, and native HTTP dispatch with real OIS/OIC.

Run with --ois, --oic and --filesystem (path to the installed filesystem app.yaml).
Pass --browser to drive local discovery and workspace approval through the two Web UIs.
LOOM_TEST_BIN can select the Remote Agent binary; the model uses a local fixture.
"""

import argparse
import json
import os
import secrets
import subprocess
import tempfile
import threading
from contextlib import ExitStack
from http.server import ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from harness import Instance, free_port
from acceptance_internal_tools import OiPeer
from oi_workspace_e2e import eventually, launch, write


def request(url, data=None, token=None):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    req = Request(url, data=None if data is None else json.dumps(data).encode(), headers=headers)
    with urlopen(req, timeout=10) as response:
        return json.load(response)


def run(args, folder, stack):
    origin = f"http://127.0.0.1:{free_port()}"
    admin_key = secrets.token_urlsafe(24)
    env = dict(os.environ, OI_TEST_ADMIN=admin_key, OI_TEST_CHANNEL=secrets.token_urlsafe(24),
               OI_TEST_PRIVATE=secrets.token_urlsafe(24))
    root = folder / "files"
    root.mkdir()
    marker = secrets.token_hex(12)
    (root / "hello.txt").write_text(marker, encoding="utf-8")
    write(folder / "ois.yaml", {"version": 1, "state_dir": "./server",
          "server": {"listen": origin.split("//")[1], "public_url": origin, "data_file": "./server/config.json"},
          "admin": {"token_env": "OI_TEST_ADMIN"},
          "channels": {"channel-a": {"expected_host_id": "host-a", "credential_env": "OI_TEST_CHANNEL"}},
          "workspaces": {"credential_env": "OI_TEST_PRIVATE", "management_credential_env": "OI_TEST_ADMIN"}})
    write(folder / "oic.yaml", {"version": 1, "state_dir": "./client", "host": {"id": "host-a", "name": "Host A"},
          "channel": {"id": "channel-a"}, "ois": {"url": origin, "credential_env": "OI_TEST_CHANNEL"},
          "app_config": {"filesystem": {"read_only": True}},
          "workspace_manager": {"packages": {"filesystem": str(args.filesystem)}, "environments": {"projects": str(folder)},
              "default": {"name": "files", "alias": "files", "directory": "files", "environment": "projects",
                          "apps": ["filesystem"]}}})
    launch(stack, args.ois, folder / "ois.yaml", env, folder)
    marker_doc = eventually(lambda: request(origin + "/.well-known/loom-oi"))
    assert marker_doc["product"] == "loom-oi" and marker_doc["instance_id"], marker_doc
    launch(stack, args.oic, folder / "oic.yaml", env, folder)
    directory = origin + "/api/v1/consumer/instances"
    private = eventually(lambda: next((row for row in request(directory, token=env["OI_TEST_PRIVATE"])["instances"]
                                      if row["ready"] and any(a["name"] == "read_file" for a in row["actions"])), None))
    public = request(directory)
    assert not public["instances"] and public["requires_pairing"]
    try:
        request(origin + "/api/v1/exec", {"instance_ref": private["id"], "action": "read_file",
                                         "arguments": {"path": "hello.txt"}})
    except HTTPError as e:
        assert e.code in (401, 403), e.code
        e.close()
    else:
        raise AssertionError("workspace accepted anonymous call")

    model = ThreadingHTTPServer(("127.0.0.1", 0), OiPeer)
    model.models, model.model_gate = [], None
    stack.callback(model.server_close)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    stack.callback(model.shutdown)
    routes = {"test": {"base_url": f"http://127.0.0.1:{model.server_port}", "model": "fixture"}}
    ra = stack.enter_context(Instance({"LOOM_OI_LOCAL_URL": origin, "LOOM_DEFAULT_MODEL": "test",
                                      "LOOM_MODEL_ROUTES": json.dumps(routes)}))
    def admin(method, path, body=None):
        return ra.api(method, path, body, token="admin-token")
    hints = admin("GET", "oi/local")["candidates"]
    assert any(h["url"] == origin and not h.get("connected") for h in hints), hints
    if args.browser:
        browser_env = dict(os.environ, LOOM_BROWSER_BASE=ra.base, LOOM_BROWSER_OIS=origin,
                           LOOM_BROWSER_OIS_ADMIN=admin_key)
        subprocess.run(["node", str(Path(__file__).with_name("oi_onboarding_browser.cjs"))],
                       env=browser_env, timeout=180, check=True)
    if not args.browser:
        grant = admin("POST", "oi/connect", {"url": origin})
        assert grant["status"] == "authorization_required"
        poll = f"oi/pairings/{grant['pairing_id']}/complete"
        assert admin("POST", poll, {})["status"] == "pending"
        request(grant["verification_url"] + "/approve",
                {"user_code": grant["user_code"], "workspaces": True}, admin_key)
        connected = admin("POST", poll, {})
    else:
        connected = admin("POST", "oi/connect", {"url": origin})
    assert connected["status"] == "connected"
    instance = connected["instance"]
    admin("POST", "agents", {"id": "reader"})
    def approved():
        return next((row for row in admin("GET", "agents/reader/workspaces?all=true")
                     if row["instance_ref"] == private["id"]), None)
    workspace = eventually(approved)
    assert not any(m["ready"] or m["actions"] for m in admin("GET", "workspace-managers"))
    def scope(*actions):
        return [{"ref": workspace["ref"], "actions": list(actions)}]
    limited = scope("list_directory")
    admin("PATCH", "agents/reader", {"allowed_selection": limited, "default_selection": limited})
    sid = ra.api("POST", "sessions", {"agent_id": "reader"})["id"]

    def invoke(action, arguments):
        rid = ra.send(sid, "use " + json.dumps([action, arguments]))["run_id"]
        finished = ra.wait(rid)
        assert finished["status"] == "completed", (finished["status"], finished.get("error"))
        call, = ra.api("GET", "runs/" + rid + "/tool-calls")
        assert call["status"] == "completed" and call["oi_call_id"].startswith("call_"), call["status"]
        assert call["binding"]["transport"] == "http" and call["binding"]["instance_ref"] == private["id"]
        source = call["binding"]["source"]
        assert source["channel"] == "channel-a" and source["action"] == action
        return call["result"]["structuredContent"]

    assert "hello.txt" in json.dumps(invoke("list_directory", {"path": "."}))
    expanded = scope("list_directory", "read_file")
    admin("PATCH", "agents/reader", {"allowed_selection": expanded})
    assert ra.api("GET", "sessions/" + sid)["selection"] == limited
    ra.api("PATCH", "sessions/" + sid, {"selection": expanded,
        "expected_revision": ra.api("GET", "sessions/" + sid)["revision"]})
    assert invoke("read_file", {"path": "hello.txt"})["text"] == marker
    ra.stop()
    ra.start()
    assert admin("POST", "oi/connect", {"url": origin + "/"})["instance"] == instance
    assert invoke("read_file", {"path": "hello.txt"})["text"] == marker
    print("Local discovery, one connection, scoped approval, agent grants, and native HTTP filesystem calls before/after RA restart passed.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("ois", "oic", "filesystem"):
        parser.add_argument("--" + flag, required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="loom-onboard-e2e-") as folder, ExitStack() as stack:
        run(args, Path(folder), stack)
