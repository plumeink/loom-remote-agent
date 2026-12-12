"""Fresh loopback OIS/OIC, real Browser package and RA. Only the model is synthetic.
Set LOOM_REDIS_URL and LOOM_DATABASE_URL for isolated test services, then run:
python tests/oi_install_browser_e2e.py --native --bin release --archive browser.zip --state <private-dir>
Omit --native only for the legacy-fixtures debug build.
"""

import argparse
import hashlib
import json
import os
import re
import runpy
import secrets
import shutil
import ssl
import subprocess
import tempfile
import threading
from contextlib import ExitStack
from http.client import HTTPConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from acceptance_install_refresh import BROWSE, GITHUB, HOST, MANAGER, SERVICE
from harness import Instance, free_port
from oi_workspace_e2e import eventually, launch, lua_literal, write


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path != "/browser.zip":
            return self.send_error(404)
        path = self.server.archive
        self.send_response(200)
        self.send_header("Content-Length", str(path.stat().st_size))
        self.end_headers()
        with path.open("rb") as data:
            shutil.copyfileobj(data, self.wfile)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        n = len(self.server.requests)
        self.server.requests.append(request)
        content = request["messages"][-1]["content"]
        message = {"role": "assistant", "content": "Done"}
        step = None
        if n == 0:
            step = ("search_tools", {"query": "plan_install"})
        elif n == 1 and MANAGER + "_plan_install" in content:
            step = (
                "code_exec",
                {
                    "code": "return tools.call("
                    + lua_literal(MANAGER + "_plan_install")
                    + ","
                    + lua_literal(self.server.plan)
                    + ").structuredContent.plan_id"
                },
            )
        elif n == 2:
            plan_id = json.loads(content)
            if isinstance(plan_id, str) and re.fullmatch(r"[-a-zA-Z0-9_.]+", plan_id):
                step = (
                    "code_exec",
                    {
                        "code": "return tools.call("
                        + lua_literal(MANAGER + "_install_app")
                        + ","
                        + lua_literal({"plan_id": plan_id})
                        + ")"
                    },
                )
        elif n == 3:
            step = ("refresh_context", {"scopes": ["tools"]})
        elif n == 4:
            step = ("search_tools", {"query": "browser"})
        elif n == 5 and "browser_open_tab" in content:
            step = (
                "code_exec",
                {
                    "code": BROWSE.replace(
                        "url=", "wait_until='commit',timeout_ms=25000,url="
                    )
                },
            )
        if step:
            message = {
                "role": "assistant",
                "tool_calls": [
                    {
                        "id": f"step-{n}",
                        "type": "function",
                        "function": {"name": step[0], "arguments": json.dumps(step[1])},
                    }
                ],
            }
        data = json.dumps(
            {
                "choices": [
                    {
                        "message": message,
                        "finish_reason": "tool_calls" if step else "stop",
                    }
                ]
            }
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(data)


def run(args, folder, stack):
    model = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
    model.archive, model.requests = args.archive.resolve(), []
    stack.callback(model.server_close)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    stack.callback(model.shutdown)
    model_url = f"http://127.0.0.1:{model.server_port}"
    source = model_url + "/browser.zip"
    server_tls, client_tls, ra_tls, context = {}, {}, {}, None
    if args.tls:
        roots = [folder / s for s in ("issuer", "ra-ca", "host-ca")]
        for root in roots:
            root.mkdir()
        deploy = Path(__file__).resolve().parents[1] / "scripts" / "deploy.py"
        runpy.run_path(str(deploy))["tls"](*roots)
        issuer, ra_ca, host_ca = roots
        server_tls = {
            "tls_cert": str(issuer / "server.pem"),
            "tls_key": str(issuer / "server.key"),
        }
        client_tls = {"ca_file": str(host_ca / "ca.pem")}
        ra_tls = {"LOOM_OI_CA_FILE": str(ra_ca / "ca.pem")}
        context = ssl.create_default_context(cafile=str(issuer / "ca.pem"))
        archive = ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
        stack.callback(archive.server_close)
        archive.archive = model.archive
        listener = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        listener.load_cert_chain(server_tls["tls_cert"], server_tls["tls_key"])
        archive.socket = listener.wrap_socket(archive.socket, server_side=True)
        threading.Thread(target=archive.serve_forever, daemon=True).start()
        stack.callback(archive.shutdown)
        source = f"https://127.0.0.1:{archive.server_port}/browser.zip"

    def request(url, data=None, token=None):
        headers = {"Content-Type": "application/json"}
        if token:
            headers["Authorization"] = "Bearer " + token
        query = Request(
            url,
            data=json.dumps(data).encode() if data is not None else None,
            headers=headers,
        )
        with urlopen(query, timeout=10, context=context) as reply:
            return json.load(reply)

    with model.archive.open("rb") as package:
        sha = hashlib.file_digest(package, "sha256").hexdigest()
    model.plan = {
        "source": source,
        "sha256": sha,
        "instance": {
            "name": "browser-a",
            "config": {"state_dir": args.state.resolve().as_posix()},
        },
        "service": SERVICE,
    }
    env = dict(os.environ)
    for name in ("TEST_ADMIN", "TEST_CONSUMER", "TEST_CHANNEL"):
        env[name] = secrets.token_hex(32)
    scheme = "https" if args.tls else "http"
    url = f"{scheme}://127.0.0.1:{free_port()}"
    actions = ["get_host", "list_apps", "list_instances", "plan_install", "install_app"]
    write(
        folder / "ois.yaml",
        {
            "version": 1,
            "state_dir": "./server",
            "server": {
                **server_tls,
                "listen": url.split("//")[1],
                "public_url": url,
                "request_timeout_ms": 90000,
            },
            "admin": {"token_env": "TEST_ADMIN"},
            "channels": {
                HOST: {
                    "expected_host_id": HOST,
                    "credential_env": "TEST_CHANNEL",
                    "management_actions": actions,
                    "publish_services": ["browser"],
                    "management_credential_env": "TEST_CONSUMER",
                    "publish_credential_env": "TEST_CONSUMER",
                }
            },
        },
    )
    write(
        folder / "oic.yaml",
        {
            "version": 1,
            "state_dir": "./c",
            "host": {"id": HOST, "name": HOST},
            "app_config": {"browser": {"state_dir": args.state.resolve().as_posix()}},
            "channel": {"id": HOST},
            "ois": {"url": url, "credential_env": "TEST_CHANNEL", **client_tls},
            "management": {"actions": actions, "trusted_packages": {source: sha}},
        },
    )
    realm = "trial-" + secrets.token_hex(7)
    if args.native:
        env["TEST_LINK"] = secrets.token_hex(32)
        env["TEST_REDIS"] = os.environ["LOOM_REDIS_URL"]
        srv = json.loads((folder / "ois.yaml").read_text())
        srv["core"] = {
            "realm": realm,
            "endpoint": "ois-main",
            "redis_url_env": "TEST_REDIS",
            "peers": {
                "ra-main": {
                    "key_env": "TEST_LINK",
                    "consumer_token_env": "TEST_CONSUMER",
                }
            },
        }
        if os.environ.get("LOOM_DATABASE_URL"):
            srv["core"]["database_env"] = "LOOM_DATABASE_URL"
        srv["channels"][HOST]["delegate_actions"] = ["code-mode.execute"]
        srv["services"] = {
            "code-mode": {
                "access": {"credential_env": "TEST_CONSUMER"},
                "actions": [
                    {
                        "name": "execute",
                        "source": {
                            "channel": HOST,
                            "app": "code-mode",
                            "action": "execute",
                        },
                    }
                ],
            }
        }
        write(folder / "ois.yaml", srv)
    for name in ("ois", "oic"):
        exe = args.bin.resolve() / (name + (".exe" if os.name == "nt" else ""))
        launch(stack, exe, folder / (name + ".yaml"), env, folder)
        if name == "ois":
            marker = eventually(lambda: request(url + "/.well-known/loom-oi"))
    extra = {}
    if args.native:
        cli = [str(exe), "--config", str(folder / "oic.yaml")]
        eventually(
            lambda: (
                subprocess.run(
                    [*cli, "status"],
                    check=False,
                    timeout=10,
                    capture_output=True,
                    env=env,
                ).returncode
                == 0
            )
        )
        for command in (
            ["install", str(args.bin.resolve() / "code-mode/app.yaml")],
            ["run", "code-mode", "--set", "state_dir=" + str(folder / "programs")],
        ):
            subprocess.run(
                [*cli, *command],
                env=env,
                stdout=subprocess.PIPE,
                check=True,
                timeout=90,
            )
        peer = {
            "realm": realm,
            "endpoint": "ois-main",
            "peer": "ra-main",
            "redis_url_env": "TEST_REDIS",
            "key_env": "TEST_LINK",
            "consumer_token_env": "TEST_CONSUMER",
            "origin": url,
            "executor": {
                "service": "code-mode",
                "action": "execute",
                "expected_source": {
                    "channel": HOST,
                    "app": "code-mode",
                    "action": "execute",
                },
            },
        }
        extra = {k: env[k] for k in ("TEST_LINK", "TEST_REDIS", "TEST_CONSUMER")}
        extra.update(
            LOOM_NAMESPACE=realm,
            LOOM_REDIS_STREAM=f"loom:{realm}:events",
            LOOM_OI_PEERS=json.dumps({marker["instance_id"]: peer}),
        )
    settings = {
        **ra_tls,
        **extra,
        "LOOM_OI_LOCAL_URL": url,
        "LOOM_OI_LOCAL_INSTANCE_ID": marker["instance_id"],
        "LOOM_OI_LOCAL_WORKSPACE_TOKEN": env["TEST_CONSUMER"],
        "LOOM_OI_LOCAL_OWNER": "qa",
        "LOOM_MODEL_ROUTES": json.dumps(
            {"test": {"base_url": model_url, "model": "fixture"}}
        ),
    }
    if args.native and not os.environ.get("LOOM_DATABASE_URL"):
        raise RuntimeError(
            "--native requires a disposable PostgreSQL database in LOOM_DATABASE_URL"
        )
    ra = stack.enter_context(Instance(settings, home=folder / "pod-a"))
    admin = lambda method, path, body=None, key=None: ra.api(
        method, path, body, "admin-token", key
    )

    def manager():
        return next(
            (
                s
                for s in admin("GET", "catalog/toolsets")
                if s.get("service") == MANAGER and s.get("ready")
            ),
            None,
        )

    service = eventually(manager)
    assert service["kind"] == "host-manager", service["kind"]
    actions = [service["id"] + "." + name for name in ["plan_install", "install_app"]]
    admin(
        "POST",
        "agents",
        {
            "id": "primary",
            "tools": [{"tool": k} for k in actions],
            "grants": {"tools": actions},
            "default_services": [],
        },
    )
    other = ra.api("POST", "sessions", {"agent_id": "primary"})["id"]
    sid = ra.api(
        "POST", "sessions", {"agent_id": "primary", "services": [service["id"]]}
    )["id"]
    rid = ra.send(sid, "Install Browser and open GitHub")["run_id"]
    calls = lambda: ra.api("GET", f"runs/{rid}/tool-calls")

    def summary():
        return [
            (v["tool_id"], v["status"], v.get("error"), v.get("install_access"))
            for v in calls()
        ]

    run = ra.wait(rid, ("waiting", "failed", "completed"), timeout=50)
    pending = next((c for c in calls() if c["status"] == "awaiting_approval"), None)
    assert run["status"] == "waiting" and pending, (run.get("error"), summary())
    review = pending["install_review"]
    assert review["host"] == HOST and review["packages"][0]["sha256"] == sha
    assert (
        review["session_id"] == sid
        and review["instances"][0]["service"]["actions"] == SERVICE["actions"]
    )
    if args.native:
        first = ra
        ra = stack.enter_context(Instance(settings, home=folder / "pod-b"))
        assert first.home != ra.home and first.port != ra.port
        assert ra.api("GET", "sessions/" + sid)["services"] == [service["id"]]
        assert (
            next(c for c in calls() if c["id"] == pending["id"])["install_review"]
            == review
        )
        first.stop()
        print(
            "Stopped the initiating Pod. Approving and completing on a different HOME.",
            flush=True,
        )
    if args.ui:
        subprocess.run(
            [
                "node",
                str(Path(__file__).with_name("oi_install_approval_browser.cjs")),
                ra.base,
                sid,
                pending["id"],
                sha,
            ],
            check=True,
            timeout=50,
        )
    approval_path = f"tool-calls/{pending['id']}/approval"
    decision = {"allow": True, "arguments": pending["arguments"]}
    if args.native:
        # Simulate losing the approval HTTP response after the write was sent.
        # Query the original ToolCall, never submit a second plan or install.
        connection = HTTPConnection("127.0.0.1", ra.port, timeout=5)
        try:
            connection.request(
                "POST",
                "/api/" + approval_path,
                json.dumps(decision),
                {
                    "Authorization": "Bearer admin-token",
                    "Content-Type": "application/json",
                    "Idempotency-Key": "confirm-browser",
                },
            )
            eventually(
                lambda: next(
                    (
                        c
                        for c in calls()
                        if c["id"] == pending["id"]
                        and c.get("approval_decision", {}).get("allow")
                    ),
                    None,
                ),
                timeout=15,
            )
        finally:
            connection.close()
    admin("POST", approval_path, decision, "confirm-browser")
    run = ra.wait(rid, timeout=160)
    assert run["status"] == "completed", (run.get("error"), summary())
    assert ra.api("GET", "sessions/" + other)["services"] == []
    assert ra.api("GET", "agents/primary")["default_services"] == []
    answer = model.requests[-1]["messages"][-1]["content"]
    assert GITHUB in answer and "tab_id" in answer and "chrome-error:" not in answer, (
        summary()
    )
    if args.native:
        dispatched = [
            c for c in calls() if c["tool_id"] not in ("refresh_context", "search_tools")
        ]
        assert all(c["external_dispatch"]["transport"] == "core" for c in dispatched)
        installs = [c for c in dispatched if c["tool_id"].endswith(".install_app")]
        assert len(installs) == 1 and installs[0]["id"] == pending["id"]
        assert installs[0]["install_access"]["state"] == "selected"
        trace = request(
            url + "/api/v1/requests/" + pending["id"], token=env["TEST_ADMIN"]
        )
        assert trace["status"] == "succeeded" and trace["request_id"] == pending["id"]
        assert trace["message_id"] == installs[0]["external_dispatch"]["message_id"]
        assert trace["call_id"] == installs[0]["oi_call_id"] and trace["receipt_id"]
        assert not {"arguments", "result", "credentials"}.intersection(trace)
        tabs = [c for c in dispatched if c["tool_id"].endswith(".open_tab")]
        assert len(tabs) == 1
        tab = tabs[0]["result"]["structuredContent"]
        navigation = tab["result"]
        assert tab["status"] == "completed" and tab["tab_id"]
        assert navigation["actual_url"] == GITHUB and navigation["http_status"] == 200
        assert navigation["committed"] and navigation["phase"] in (
            "committed",
            "domcontentloaded",
            "load",
            "networkidle",
        )
        print(
            "Navigation",
            tab["tab_id"],
            navigation["http_status"],
            navigation["phase"],
            navigation["actual_url"],
            "install",
            pending["id"],
            trace["call_id"],
        )
        assert all(m["tools"] == model.requests[0]["tools"] for m in model.requests)
        print(
            "Lost approval response: one install, one browser tab and one durable outcome.",
            flush=True,
        )
    assert run["tool_directory_revision"] == 1
    print("Verified", HOST, sha, "same Run", rid, "Browser tab", GITHUB, flush=True)
    if args.native:
        preview = lambda: admin(
            "POST", "agents/primary/tools/preview", {"session_id": sid}
        )
        assert "browser_open_tab" in str(preview())
        # Narrow the Agent scope without changing publication or other sessions.
        admin(
            "PATCH",
            "agents/primary",
            {"tools": [{"tool": k} for k in actions], "grants": {"tools": actions}},
        )
        assert "browser_open_tab" not in str(preview())
        print("An existing Session cannot use a revoked Agent grant.", flush=True)
        # Stop the publishing instance; OIS must reject its old call envelope.
        subprocess.run(
            [*cli, "app", "stop", "browser-a"],
            env=env,
            stdout=subprocess.PIPE,
            check=True,
            timeout=30,
        )

        def withdrawn():
            state = admin(
                "POST", "plugins/" + service["id"].rsplit(".", 1)[0] + "/refresh", {}
            )
            return not any(
                s["service"] == "browser" and s["ready"] for s in state["services"]
            )

        eventually(withdrawn)
        try:
            request(
                url + "/api/v1/exec",
                {
                    "service": "browser",
                    "action": "create_session",
                    "arguments": {},
                    "expected_source": {
                        "channel": HOST,
                        "app": "browser-a",
                        "action": "create_session",
                    },
                },
                env["TEST_CONSUMER"],
            )
            raise AssertionError("retired publication accepted a call")
        except HTTPError as exc:
            assert exc.code in (403, 404, 409, 422, 503), exc.code
            exc.close()
        print("OIS rejected the withdrawn Service.", flush=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("bin", "archive", "state"):
        p.add_argument("--" + name, type=Path, required=True)
    p.add_argument(
        "--native",
        action="store_true",
        help="require LOOM_REDIS_URL and use the OIC Code Mode package",
    )
    p.add_argument(
        "--ui",
        action="store_true",
        help="inspect management and approval via Playwright",
    )
    p.add_argument(
        "--temp", type=Path, help="short local scratch parent for Windows workers"
    )
    p.add_argument(
        "--tls",
        action="store_true",
        help="temporary private CA for package HTTPS, OIS HTTPS and OIC WSS",
    )
    args = p.parse_args()
    with (
        tempfile.TemporaryDirectory(prefix="ra", dir=args.temp) as d,
        ExitStack() as stack,
    ):
        run(args, Path(d).resolve(), stack)
