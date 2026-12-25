"""Run a real workspace, Skills and deferred computer-use through RA and OIS.

Pass --ois, --oic and the four app.yaml paths. LOOM_TEST_REDIS_URL must point
to an isolated Redis used by RA and OIS for native Code Mode dispatch.
"""

import argparse
import base64
import hashlib
import json
import os
import secrets
import subprocess
import tempfile
import threading
import time
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import URLError

from harness import Instance, free_port


def lua_literal(value):
    if isinstance(value, dict):
        return "{" + ",".join("[" + lua_literal(k) + "]=" + lua_literal(v)
                              for k, v in value.items()) + "}"
    if isinstance(value, list):
        return "{" + ",".join(map(lua_literal, value)) + "}"
    if value is None:
        return "nil"
    return json.dumps(value, ensure_ascii=False)


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        tool, args = self.server.choice
        last = body["messages"][-1]
        if isinstance(last["content"], list):
            self.server.images = [
                base64.b64decode(
                    part["image_url"]["url"].split(",", 1)[1], validate=True
                )
                for part in last["content"]
                if part["type"] == "image_url"
            ]
        tool_result = json.loads(last["content"]) if last["role"] == "tool" else None
        found = tool_result.get("items", []) if isinstance(tool_result, dict) else []
        if found and any(item.get("name") == tool for item in found if isinstance(item, dict)):
            function = {"name": "code_exec", "arguments": json.dumps({
                "code": f"return tools.call({lua_literal(tool)}, {lua_literal(args)})",
            })}
        elif last["role"] == "tool" or isinstance(last["content"], list):
            function = None
        else:
            self.server.offered = [row["function"]["name"] for row in body["tools"]]
            if tool in self.server.offered and getattr(self.server, "direct", False):
                function = {"name": tool, "arguments": json.dumps(args)}
            else:
                function = {"name": "search_tools", "arguments": json.dumps({"query": tool})}
        if function is None:
            message = {"role": "assistant", "content": "Completed"}
        else:
            message = {
                "role": "assistant",
                "content": None,
                "tool_calls": [
                    {
                        "id": "invoke-" + function["name"],
                        "type": "function",
                        "function": function,
                    }
                ],
            }
        value = json.dumps(
            {
                "choices": [
                    {
                        "message": message,
                        "finish_reason": "stop"
                        if "tool_calls" not in message
                        else "tool_calls",
                    }
                ]
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(value)))
        self.end_headers()
        self.wfile.write(value)


def eventually(check, timeout=35):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        try:
            value = check()
            if value:
                return value
        except (OSError, URLError, subprocess.TimeoutExpired):
            pass
        time.sleep(0.2)
    raise TimeoutError(f"Timed out waiting for {check.__name__}")


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data), encoding="utf-8")


def launch(stack, exe, conf, env, folder):
    log = stack.enter_context((folder / (exe.stem + ".log")).open("ab"))
    proc = subprocess.Popen(
        [str(exe), "--config", str(conf), "start", "--foreground"],
        stdout=log,
        stderr=log,
        env=env,
        cwd=folder,
    )

    def stop():
        if proc.poll() is None:
            # Let OIC close its app workers and release the host workspace first.
            try:
                subprocess.run(
                    [str(exe), "--config", str(conf), "stop"],
                    env=env, cwd=folder, capture_output=True, timeout=15, check=True,
                )
                proc.wait(timeout=15)
            except (subprocess.SubprocessError, OSError):
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=15)

    stack.callback(stop)


def run(cli, folder, stack):
    origin = f"http://127.0.0.1:{free_port()}"
    env = dict(os.environ)
    env.pop("DEEPSEEK_API_KEY", None)
    from oi_onboarding_e2e import request
    for key in ("CHANNEL_TOKEN", "ADMIN_TOKEN", "WORKBENCH_TOKEN", "TEST_LINK"):
        env[key] = secrets.token_hex(24)
    env["TEST_REDIS"] = os.environ["LOOM_TEST_REDIS_URL"]
    realm = "workspace-" + secrets.token_hex(8)
    grants = [{"access": {"credential_env": "WORKBENCH_TOKEN"}, "channel": "host-a", "app": app,
               "actions": [action]} for app, action in (("code-mode", "execute"), ("computer-use", "screenshot"))]
    write(folder / "ois.yaml", {
        "version": 1, "state_dir": "./ois", "admin": {"token_env": "ADMIN_TOKEN"},
        "server": {"listen": origin.split("//")[1], "public_url": origin, "data_file": "./ois/config.json"},
        "channels": {"host-a": {"expected_host_id": "host-a", "credential_env": "CHANNEL_TOKEN",
                                "delegate_actions": ["code-mode.execute"]}},
        "core": {"realm": realm, "endpoint": "ois", "redis_url_env": "TEST_REDIS",
                 "peers": {"ra": {"key_env": "TEST_LINK", "consumer_token_env": "WORKBENCH_TOKEN"}}},
        "instance_grants": grants, "workspaces": {"credential_env": "WORKBENCH_TOKEN"},
    })
    project, home = folder / "project", folder / "home"
    exchange = project
    for root in (project, home):
        for product in ("agents", "codex"):
            pkg = root / ("." + product) / "skills" / "sample"
            pkg.mkdir(parents=True)
            (pkg / "SKILL.md").write_text(
                f"---\nname: sample\ndescription: {root.name}-{product}\n---\nRead the companion.\n",
                encoding="utf-8",
            )
            (pkg / "details.txt").write_text(
                f"E2E-{root.name}-{product}", encoding="utf-8"
            )
    write(
        folder / "oic.yaml",
        {
            "version": 1,
            "state_dir": "./oic",
            "host": {"id": "host-a", "name": "Host A"},
            "channel": {"id": "host-a"},
            "ois": {"url": origin, "credential_env": "CHANNEL_TOKEN"},
            "app_config": {
                "skills": {"home": str(home)}, "filesystem": {"read_only": True},
                "computer-use": {"output_root": str(exchange)},
                "code-mode": {"state_dir": str(folder / "programs")},
            },
            "workspace_manager": {
                "packages": {"skills": str(cli.skills), "filesystem": str(cli.filesystem)},
                "environments": {"projects": str(folder)},
                "default": {"name": "workbench", "alias": "workbench", "directory": project.name,
                            "environment": "projects", "apps": ["filesystem", "skills"]},
            },
        },
    )
    launch(stack, cli.ois, folder / "ois.yaml", env, folder)
    identity = eventually(lambda: request(origin + "/.well-known/loom-oi"))["instance_id"]
    launch(stack, cli.oic, folder / "oic.yaml", env, folder)
    cmd = [str(cli.oic), "--config", str(folder / "oic.yaml")]
    eventually(
        lambda: (
            subprocess.run(
                cmd + ["status"], env=env, capture_output=True, timeout=4, check=False
            ).returncode
            == 0
        )
    )
    for manifest in (cli.code_mode, cli.capture):
        result = subprocess.run(
            cmd + ["load", str(manifest)],
            env=env,
            capture_output=True,
            timeout=35,
            check=False,
        )
        if result.returncode:
            raise RuntimeError(result.stderr.decode(errors="replace"))
    def executor():
        rows = request(origin + "/api/v1/consumer/instances", token=env["WORKBENCH_TOKEN"])["instances"]
        return next((r["id"] for r in rows if r["ready"] and r["app"] == "code-mode"), None)

    peer = {"realm": realm, "endpoint": "ois", "peer": "ra", "origin": origin,
            "key_env": "TEST_LINK", "redis_url_env": "TEST_REDIS", "consumer_token_env": "WORKBENCH_TOKEN",
            "executor": {"instance_ref": eventually(executor), "action": "execute",
                         "expected_source": {"channel": "host-a", "app": "code-mode", "action": "execute"}}}

    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    model.direct = True
    stack.callback(model.server_close)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    stack.callback(model.shutdown)
    routes = {
        "test": {
            "model": "fixture",
            "base_url": f"http://127.0.0.1:{model.server_port}",
            "images": True,
        }
    }
    if cli.live_text:
        routes["live"] = {
            "model": "deepseek-flash",
            "base_url": "https://api.deepseek.com",
            "api_key_env": "DEEPSEEK_API_KEY",
            "images": False,
        }
    henv = {"LOOM_MODEL_ROUTES": json.dumps(routes), "LOOM_DEFAULT_MODEL": "test"}
    henv.update({k: env[k] for k in ("TEST_LINK", "TEST_REDIS", "WORKBENCH_TOKEN")})
    henv.update(LOOM_OI_LOCAL_URL=origin, LOOM_OI_LOCAL_INSTANCE_ID=identity,
                LOOM_OI_LOCAL_WORKSPACE_TOKEN=env["WORKBENCH_TOKEN"], LOOM_OI_LOCAL_OWNER="qa",
                LOOM_OI_PEERS=json.dumps({identity: peer}), LOOM_NAMESPACE=realm)
    app = stack.enter_context(Instance(env=henv))

    def browser(**trace):
        subprocess.run(
            ["node", str(Path(__file__).with_name("oi_workspace_browser.cjs"))],
            env={
                **os.environ,
                "LOOM_BROWSER_BASE": app.base,
                **trace,
            },
            check=True,
            timeout=150,
        )

    def admin(method, path, data=None):
        return app.api(method, path, data, token="admin-token")

    admin("POST", "agents", {"id": "reader"})

    def available():
        rows = admin("GET", "agents/reader/capabilities?all=true")
        selected = {r["app"]: r for r in rows if not r["management"] and r["app"] in ("workspace", "computer-use")}
        return selected if len(selected) == 2 else None

    choices = eventually(available)
    workspace = choices["workspace"]
    assert not any(t["source"] == "oi" for t in app.api("GET", "agents/reader/tools"))
    selection = [{"ref": row["ref"]} for row in choices.values()]
    admin("PATCH", "agents/reader", {"allowed_selection": selection, "default_selection": selection})
    reader = app.api("POST", "sessions", {"agent_id": "reader"})["id"]
    trace = {}

    def invoke(sid, name, args):
        model.choice = (name, args)
        rid = app.send(sid, "Call " + name)["run_id"]
        run = app.wait(rid)
        assert run["status"] == "completed", run.get("error")
        calls = app.api("GET", f"runs/{rid}/tool-calls")
        call, = [c for c in calls if c.get("oi_call_id") and (c.get("binding") or {}).get("member") not in (None, "execute")]
        assert call["status"] == "completed" and call["binding_revision"], call.get("error")
        if name == capture_name:
            assert name not in model.offered
            assert {"code_exec", "search_tools"} <= {c["tool_id"] for c in calls}
            assert call["binding"]["instance_ref"] == choices["computer-use"]["instance_ref"]
        else:
            assert name in model.offered and call["binding"]["instance_ref"] == workspace["instance_ref"]
        trace.update(run=rid, call=call["id"], oi=call["oi_call_id"])
        return call["result"]

    def data(result):
        if "structuredContent" in result:
            return result["structuredContent"]
        if isinstance(result.get("content"), list):
            return json.loads(result["content"][0]["text"])
        return result

    capture_name = next(a["model_name"] for a in choices["computer-use"]["actions"] if a["id"] == "screenshot")
    original = data(invoke(reader, "list_skills", {}))["items"]
    rows = data(invoke(reader, "list_skills", {"product": "codex"}))["items"]
    assert len(original) == 4 and len(rows) == 2
    ref = next(r["ref"] for r in rows if r["description"] == "project-codex")
    assert "companion" in json.dumps(invoke(reader, "read_skill", {"ref": ref}))
    assert "E2E-project-codex" in json.dumps(
        invoke(reader, "read_skill", {"ref": ref, "resource": "details.txt"})
    )
    if cli.live_text:
        skill_tools = ["list_skills", "read_skill"]
        scope = [{"ref": workspace["ref"], "actions": skill_tools}]
        admin(
            "POST",
            "agents",
            {
                "id": "live-reader",
                "model": "live",
                "allowed_selection": scope, "default_selection": scope,
            },
        )
        sid = app.api("POST", "sessions", {"agent_id": "live-reader"})["id"]
        message = (
            "请调用 list_skills 查询 Codex 的 Skill。选描述为 project-codex 的那一项，"
            "使用它的 ref 调用 read_skill 读取包内的 details.txt，最后只回复文件中的标签。"
        )
        rid = app.send(sid, message)["run_id"]
        completed = app.wait(rid, timeout=150)
        assert (
            completed["status"] == "completed"
            and "E2E-project-codex" in completed["output"]
        ), (completed["status"], completed.get("error"), completed.get("output"))
        calls = app.api("GET", "runs/" + rid + "/tool-calls")
        assert {c["binding"]["member"] for c in calls if c.get("oi_call_id")} == set(skill_tools)
        recorded = app.api("GET", "runs/" + rid + "/model-calls")
        assert all(c["model"] == "live" for c in recorded)
        assert all(
            not any(
                k["function"]["name"] in {capture_name, "view_image"} for k in c["tools"]
            )
            for c in recorded
        )
    capture = data(invoke(reader, capture_name, {}))
    model.images = []
    image = invoke(reader, "view_image", {"path": capture["path"]})
    part = next(p for p in image["content"] if p["type"] == "image")
    assert model.images == [base64.b64decode(part["data"], validate=True)]
    capture_path = exchange / capture["path"]
    original_bytes = capture_path.read_bytes()
    assert original_bytes.startswith(b"\x89PNG\r\n\x1a\n")
    header = {"image/png": b"\x89PNG\r\n\x1a\n", "image/jpeg": b"\xff\xd8\xff"}
    assert model.images[0].startswith(header[part["mimeType"]])
    if not image["structuredContent"].get("reencoded", True):
        assert model.images[0] == original_bytes
    image_trace = trace.copy()
    if cli.browser:
        browser(
            LOOM_BROWSER_INSTANCE=workspace["instance"],
            LOOM_BROWSER_WORKSPACE=workspace["instance_ref"],
            LOOM_BROWSER_TRACE_RUN=trace["run"],
            LOOM_BROWSER_TRACE_CALL=trace["call"],
            LOOM_BROWSER_OI_CALL=trace["oi"],
        )
    admin("PATCH", "agents/reader", {"allowed_selection": [], "default_selection": []})
    preview = app.api("POST", "agents/reader/tools/preview", {"session_id": reader})
    assert not any(t["source"] == "oi" for t in preview)
    assert (
        app.api("GET", "tool-calls/" + image_trace["call"])["oi_call_id"]
        == image_trace["oi"]
    )
    print(
        json.dumps(
            {
                "instance_ref": workspace["instance_ref"],
                "skill_roots": len(original),
                "codex_roots": len(rows),
                "capture_size": (exchange / capture["path"]).stat().st_size,
                "original_sha256": hashlib.sha256(
                    (exchange / capture["path"]).read_bytes()
                ).hexdigest(),
                "withdrawn": True,
                "model_received_image": True,
                "browser": cli.browser,
                "live_skill_read": cli.live_text,
            }
        )
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--live-text",
        action="store_true",
        help="also use DeepSeek to read a synthetic Skill in a separate text-only session",
    )
    parser.add_argument(
        "--browser",
        action="store_true",
        help="exercise WebUI trace through Playwright",
    )
    for name in ("ois", "oic", "code-mode", "skills", "capture", "filesystem"):
        parser.add_argument(
            "--" + name, required=True, type=lambda p: Path(p).resolve(strict=True)
        )
    args = parser.parse_args()
    if not os.environ.get("LOOM_TEST_REDIS_URL"):
        parser.error("Set LOOM_TEST_REDIS_URL to an isolated Redis instance")
    if args.live_text and not os.environ.get("DEEPSEEK_API_KEY"):
        parser.error("--live-text requires DEEPSEEK_API_KEY")
    with (
        tempfile.TemporaryDirectory(prefix="loom-workspace-e2e-") as temp,
        ExitStack() as stack,
    ):
        run(args, Path(temp), stack)
