"""Two OIC processes, one OIS, two real Browser workers and an isolated RA.

Build a native bundle with loom-oi/scripts/build-workspace.py and unpack the
matching official Browser + Code Mode packages. Set LOOM_TEST_BIN and run:
  python tests/environment_targets_e2e.py --bundle DIR --browser DIR/app.yaml --code-mode DIR/app.yaml
Use an isolated LOOM_TEST_REDIS_URL, or Go and a sibling loom-oi checkout
(--oi overrides it) for an ephemeral loopback miniRedis server.
Add --ui to drive the App/Host pickers with Playwright in an admin browser.
Set LOOM_PICKER_SCREENSHOTS to save the four selection views locally.
Add --live for DeepSeek (DEEPSEEK_API_KEY required). Only synthetic data is
sent to the model. No existing OI or RA installation or account is used.
"""

import argparse
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import threading
import time
from contextlib import ExitStack, contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError

from harness import Instance, free_port
from oi_onboarding_e2e import request
from oi_workspace_e2e import eventually, launch, write


HOSTS = {"desk-a": "绘图电脑", "desk-b": "剪辑电脑"}
BROWSER_ACTIONS = ("create_session", "navigate", "open_tab", "snapshot", "click", "list_tabs")


class Page(BaseHTTPRequestHandler):
    """Local pages return a fresh proof unknown to the model at request time."""

    def log_message(self, *args):
        pass

    def reply(self, value):
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(value).encode())

    def do_POST(self):
        # Deterministic transport probes only. The live Agent has a separate
        # model route and never receives these prompts or responses.
        if not self.path.endswith("/chat/completions"):
            return self.send_error(404)
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.models.append(req)
        msg = {"role": "assistant", "content": "Checked"}
        if req["messages"][-1]["role"] == "user":
            name, args = self.server.probe
            msg = {"role": "assistant", "content": None, "tool_calls": [{
                "id": "call_" + secrets.token_hex(5), "type": "function",
                "function": {"name": name, "arguments": json.dumps(args)},
            }]}
        finish = "tool_calls" if "tool_calls" in msg else "stop"
        self.reply({"choices": [{"message": msg, "finish_reason": finish}]})

    def do_GET(self):
        if self.path == "/clicked":
            self.server.clicked = True
            self.reply({"ok": True})
            return
        if self.path not in self.server.pages:
            return self.send_error(404)
        self.server.visits.append(self.path)
        title = self.server.pages[self.path]
        body = (f"<title>{title}</title><p>{title}</p>"
                """<button onclick="fetch('/clicked')">Check</button>""").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def redis_url(stack, root, env, oi):
    if os.environ.get("LOOM_TEST_REDIS_URL"):
        return os.environ["LOOM_TEST_REDIS_URL"]
    # OI's existing test dependency serves only this run, on loopback. Its
    # lifetime is tied to this process. No extra daemon or host configuration.
    src = root / "redis.go"
    src.write_text("""
package main
import (
    "fmt"
    "io"
    "os"
    "github.com/alicebob/miniredis/v2"
)
func main() {
    s, err := miniredis.Run()
    if err != nil { panic(err) }
    defer s.Close()
    fmt.Println("redis://" + s.Addr())
    io.Copy(io.Discard, os.Stdin)
}
""", encoding="utf-8")
    exe = root / ("miniredis.exe" if os.name == "nt" else "miniredis")
    subprocess.run(["go", "build", "-mod=readonly", "-o", str(exe), str(src)],
                   cwd=oi, env=env, timeout=180, check=True)
    server = stack.enter_context(subprocess.Popen(
        [str(exe)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, text=True))
    url = server.stdout.readline().strip()
    assert url.startswith("redis://127.0.0.1:")
    return url


def bootstrap(stack, root, bundle, browser, code_mode, oi, ois, oic=None):
    # OI workers never need access to the live model route.
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith(
        ("LOOM_", "OIC_", "OIS_", "OI_", "DEEPSEEK_"))}
    origin = f"http://127.0.0.1:{free_port()}"
    ext = ".exe" if os.name == "nt" else ""
    oic = oic or bundle / ("oic" + ext)
    channels, grants = {}, []
    env["TEST_ADMIN"], env["TEST_USER"] = secrets.token_hex(32), secrets.token_hex(32)
    for index, host in enumerate(HOSTS):
        key = f"TEST_CHANNEL_{index}"
        env[key] = secrets.token_hex(32)
        channels[host] = {"expected_host_id": host, "credential_env": key}
        grants.append({"access": {"credential_env": "TEST_USER"}, "channel": host,
                       "app": "browser", "actions": list(BROWSER_ACTIONS)})
    realm = "targets-" + secrets.token_hex(8)
    env["TEST_REDIS"] = redis_url(stack, root, env, oi)
    env["TEST_LINK"] = secrets.token_hex(32)
    source = {"channel": "desk-a", "app": "code-mode", "action": "execute"}
    channels["desk-a"]["delegate_actions"] = ["code-mode.execute"]
    grants.append({"access": {"credential_env": "TEST_USER"}, "channel": "desk-a",
                   "app": "code-mode", "actions": ["execute"]})
    write(root / "ois.yaml", {
        "core": {"realm": realm, "endpoint": "ois", "redis_url_env": "TEST_REDIS",
                 "peers": {"ra": {"key_env": "TEST_LINK", "consumer_token_env": "TEST_USER"}}},
        "version": 1, "state_dir": "./server",
        "server": {"listen": origin.split("//")[1], "public_url": origin,
                   "data_file": "./server/config.json"},
        "admin": {"token_env": "TEST_ADMIN"},
        "channels": channels, "instance_grants": grants,
        "workspaces": {"credential_env": "TEST_USER"},
    })
    launch(stack, ois or bundle / ("ois" + ext), root / "ois.yaml", env, root)
    instance = eventually(lambda: request(origin + "/.well-known/loom-oi"))["instance_id"]
    proofs = {}
    for host, name in HOSTS.items():
        folder = root / host
        project = folder / "loom"
        project.mkdir(parents=True)
        proof = secrets.token_hex(8)
        (project / "README.md").write_text(proof, encoding="utf-8")
        proofs[host] = proof
        profile = folder / "chromium"
        if os.name == "nt":
            profile.mkdir()
            sid = subprocess.check_output(["whoami.exe", "/user", "/fo", "csv", "/nh"],
                                          env=env).split(b",")[-1].strip().strip(b'"').decode("ascii")
            subprocess.run(["icacls.exe", str(profile), "/inheritance:r", "/grant:r",
                            f"*{sid}:(OI)(CI)F", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"],
                           env=env, capture_output=True, check=True)
        else:
            profile.mkdir(mode=0o700)
        config = folder / "oic.yaml"
        write(config, {
            "version": 1, "state_dir": "./client",
            "host": {"id": host, "name": name}, "channel": {"id": host},
            "ois": {"url": origin, "credential_env": channels[host]["credential_env"]},
            "workspace_manager": {
                "environments": {"projects": str(folder)},
                "packages": {"filesystem": str(bundle / "apps/filesystem/app.yaml")},
                "default": {"name": "loom", "alias": "loom", "environment": "projects",
                            "directory": "loom", "apps": ["filesystem"]},
            },
            "app_config": {"code-mode": {"state_dir": str(folder / "programs")},
                           "filesystem": {"read_only": True}, "browser": {"state_dir": str(profile)}},
        })
        launch(stack, oic, config, env, folder)
        ctl = [str(oic), "--config", str(config)]
        eventually(lambda: (folder / "client/control.json").exists() and subprocess.run(
            ctl + ["status"], env=env, capture_output=True, timeout=4).returncode == 0)
        for pkg in ([browser, code_mode] if host == "desk-a" else [browser]):
            loaded = subprocess.run(ctl + ["load", str(pkg)], env=env, capture_output=True, timeout=40)
            assert loaded.returncode == 0, (host, pkg.name, "worker failed to load", loaded.stderr[-350:])

    def ready():
        rows = request(origin + "/api/v1/consumer/instances", token=env["TEST_USER"])["instances"]
        if len(rows) == 5 and all(s["ready"] and s["actions"] for s in rows):
            return next(s["id"] for s in rows if s["app"] == "code-mode")

    executor = eventually(ready)
    print("OI ready: two filesystem projects named loom, two Browser workers", flush=True)
    peer = {"realm": realm, "endpoint": "ois", "peer": "ra", "origin": origin,
            "redis_url_env": "TEST_REDIS", "key_env": "TEST_LINK", "consumer_token_env": "TEST_USER",
            "executor": {"instance_ref": executor, "action": "execute", "expected_source": source}}
    extra = {k: env[k] for k in ("TEST_REDIS", "TEST_LINK", "TEST_USER")}
    extra.update(LOOM_OI_LOCAL_URL=origin, LOOM_OI_LOCAL_INSTANCE_ID=instance, LOOM_OI_LOCAL_OWNER="qa",
                 LOOM_OI_LOCAL_WORKSPACE_TOKEN=env["TEST_USER"],
                 LOOM_OI_PEERS=json.dumps({instance: peer}), LOOM_NAMESPACE=realm)
    return extra, proofs


def start_ra(stack, root, oi, model, live):
    ra = Instance(home=root / "ra", start=False)
    ra.env = {k: v for k, v in ra.env.items() if (
        not k.upper().startswith(("LOOM_", "OI_", "OIC_", "OIS_", "DEEPSEEK_"))
        or k in ("LOOM_AUTH_JSON", "LOOM_HOME", "LOOM_BIND")
        or (live and k == "DEEPSEEK_API_KEY")
    )}
    routes = {"probe": {"base_url": model, "model": "fixture"}}
    if live:
        routes["live"] = {"base_url": "https://api.deepseek.com", "model": "deepseek-flash",
                          "api_key_env": "DEEPSEEK_API_KEY", "replay_reasoning": True}
    ra.env.update(oi, LOOM_MODEL_ROUTES=json.dumps(routes), LOOM_DEFAULT_MODEL="probe")
    stack.enter_context(ra.start())
    for agent in routes:
        ra.api("POST", "agents", {"id": agent, "model": {"default": agent}})
    return ra


def prepare(ra):
    def directory():
        rows = ra.api("GET", "agents/probe/capabilities?all=true", token="admin-token")
        selected = [r for r in rows if r["app"] in ("workspace", "browser") and not r["management"]]
        return selected if len(selected) == 4 else None

    rows = eventually(directory, timeout=35)
    assert {r["target"] for r in rows} == {h + "/" + a for h in HOSTS for a in ("loom", "browser")}
    assert len({r["ref"] for r in rows}) == 4
    assert all(r["host_name"] == HOSTS[r["host"]] for r in rows)
    assert all(r["name"] == "loom" for r in rows if r["kind"] == "workspace")
    selection = [{"ref": r["ref"]} for r in rows]
    ra.api("PATCH", "agents/probe", {
        "allowed_selection": selection, "default_selection": selection,
    }, token="admin-token")
    return rows, selection


def selection_checks(ra, rows):
    agent = "bounds"
    ra.api("POST", "agents", {"id": agent})
    by_target = {r["target"]: r["ref"] for r in rows}
    files = {"ref": by_target["desk-a/loom"], "actions": ["read_file"]}
    browser = {"ref": by_target["desk-b/browser"]}
    scope = [files, browser]
    def save(allowed, defaults):
        ra.api("PATCH", "agents/" + agent, {
            "allowed_selection": allowed, "default_selection": defaults,
        }, token="admin-token")
    save(scope, scope)
    sid = ra.api("POST", "sessions", {"agent_id": agent})["id"]
    preview = "agents/" + agent + "/tools/preview"
    empty = ra.api("POST", "sessions", {"agent_id": agent, "selection": []})
    assert not any(t["source"] == "oi" for t in ra.api("POST", preview, {"session_id": empty["id"]}))
    for extra in ({"ref": files["ref"]}, {"ref": files["ref"], "actions": ["write_file"]},
                  {"ref": by_target["desk-b/loom"]}, {"ref": by_target["desk-a/browser"]}):
        try:
            ra.api("POST", "sessions", {"agent_id": agent, "selection": [browser, extra]})
        except HTTPError as e:
            assert e.code in (400, 403, 409, 422), e.code
            e.close()
        else:
            raise AssertionError("accepted an unauthorized choice")
    save(scope, [])
    assert ra.api("GET", "sessions/" + sid)["selection"] == scope
    save([browser], [])
    visible = ra.api("POST", preview, {"session_id": sid})
    assert {t["target"] for t in visible if t["source"] == "oi"} == {"desk-b/browser"}
    print("PASS explicit empty, grant ceiling, pinned defaults, revocation without substitution", flush=True)


def ui_session(ra, agent, rows):
    args = {"url": ra.base, "token": "admin-token", "agent": agent,
            "hostA": "desk-a", "hostB": "desk-b", "workspace": "loom"}
    if shots := os.getenv("LOOM_PICKER_SCREENSHOTS"):
        args["outDir"] = str(Path(shots).resolve())
    command = ["node", str(Path(__file__).with_name("capability_picker_live.cjs"))]
    result = subprocess.run(command, input=json.dumps(args), encoding="utf-8",
                            env={k: v for k, v in os.environ.items() if k != "DEEPSEEK_API_KEY"},
                            stdout=subprocess.PIPE, check=True, timeout=150)
    sid = json.loads(result.stdout)["session"]
    session = ra.api("GET", f"sessions/{sid}")
    assert {x["ref"] for x in session["selection"]} == {r["ref"] for r in rows}
    inherited = ra.api("POST", "sessions", {"agent_id": agent})
    defaults = ra.api("GET", "agents/" + agent)["default_selection"]
    assert inherited["selection"] == defaults
    tools = ra.api("POST", "agents/" + agent + "/tools/preview", {"session_id": inherited["id"]})
    external = [t for t in tools if t["source"] == "oi"]
    assert {t["target"] for t in external} == {"desk-a/browser", "desk-b/loom"}
    assert [t["binding"]["member"] for t in external if t["target"] == "desk-b/loom"] == ["read_file"]
    assert any(t["binding"]["member"] == "navigate" for t in external)
    print("PASS App and Host views in Agent and Session, effective default scope verified", flush=True)
    return sid


def run(ra, agent, prompt, sid=None):
    sid = sid or ra.api("POST", "sessions", {"agent_id": agent})["id"]
    rid = ra.send(sid, prompt)["run_id"]

    def terminal():
        item = ra.api("GET", f"runs/{rid}")
        if item["status"] in ("completed", "failed", "cancelled"):
            return item
        # Dispatched OI requests can also enter waiting while the service runs.
        if item["status"] == "waiting" and any(
            c["tool_id"] == "ask_user" and c["status"] == "awaiting_input"
            for c in ra.api("GET", f"runs/{rid}/tool-calls")
        ):
            return item

    outcome = eventually(terminal, timeout=180)
    calls = ra.api("GET", f"runs/{rid}/tool-calls")
    if agent == "live":
        models = ra.api("GET", f"runs/{rid}/model-calls")
        assert models and all(m["provider_model"] == "deepseek-flash" for m in models)
        print("DeepSeek", rid, outcome["status"], len(models), "model calls",
              [(c["tool_id"].split(".")[-1], source(c).get("channel"), c["status"]) for c in calls],
              flush=True)
        print("Response:", (outcome.get("output") or "")[:400], flush=True)
    return outcome, calls


def source(call):
    return (call.get("binding") or {}).get("source") or {}


def check_routes(calls, file_host, browser_host, proof, title, url):
    files, browsers = [], []
    for call in calls:
        route = source(call)
        if not route:
            continue
        if route["app"] == "browser":
            assert route["channel"] == browser_host, ("wrong Browser", route["channel"])
            browsers.append(call)
        else:
            assert route["channel"] == file_host, ("wrong workspace", route["channel"])
            files.append(call)
    assert any(source(c)["action"] == "read_file" and proof in json.dumps(c["result"]) for c in files)
    assert any(source(c)["action"] in ("navigate", "open_tab")
               and url in json.dumps(c["result"]) for c in browsers), "no successful page load"
    assert any(title in json.dumps(c["result"]) for c in browsers), "no Browser title proof"


def probes(ra, peer, base, proofs):
    sid = ra.api("POST", "sessions", {"agent_id": "probe"})["id"]

    def invoke(name, args):
        peer.probe = (name, args)
        result, calls = run(ra, "probe", "Probe", sid)
        assert result["status"] == "completed", (name, result["status"], result.get("error"))
        return calls

    env, = invoke("search_tools", {"query": "environment"})
    entries = env["result"]["items"]
    assert {row["target"] for row in entries} == {h + "/" + r for h in HOSTS for r in ("loom", "browser")}
    assert all(row["host_name"] == HOSTS[row["host"]] for row in entries)
    assert {e["kind"] for e in entries} == {"app", "workspace"}
    functions = [t["function"] for t in peer.models[0]["tools"]]
    read, = [f for f in functions if f["name"] == "read_file"]
    assert set(read["parameters"]["properties"]["target"]["enum"]) == {h + "/loom" for h in HOSTS}
    assert "target" in read["parameters"]["required"]
    assert not any(f["name"].startswith("browser_") for f in functions)
    search, = invoke("search_tools", {"query": "browser_navigate"})
    navigate, = [entry for entry in search["result"]["items"] if entry["name"] == "browser_navigate"]
    assert "id" not in navigate and not navigate["direct"]
    assert navigate["parameters"]["properties"]["target"]["enum"] == ["desk-a/browser", "desk-b/browser"]
    for args, code in [
        ({"path": "README.md"}, "TARGET_REQUIRED"),
        ({"path": "README.md", "target": "desk-b/browser"}, "INVALID_TARGET"),
    ]:
        fail, = invoke("read_file", args)
        assert fail["status"] == "failed" and not fail.get("oi_call_id")
        assert code in str(fail["error"])
    missing = invoke("code_exec", {"code": "return tools.call('browser_create_session', {})"})
    assert not any(source(c) for c in missing), "missing target reached a Browser"
    assert "TARGET_REQUIRED" in json.dumps(missing)
    print("PASS environment, one public signature, missing/wrong target rejected before dispatch", flush=True)

    page = base + "/check"
    read_calls = invoke("read_file", {"path": "README.md", "target": "desk-a/loom"})
    code = """
local routes = tools.describe("browser_navigate").input_schema.properties.target.enum
assert(#routes == 2 and routes[1] == "desk-a/browser" and routes[2] == "desk-b/browser")
assert(#tools.search("browser_navigate") == 1)
local dest = "desk-b/browser"
local b = tools.call("browser_create_session", {target=dest}).structuredContent
local n = tools.call("browser_navigate", {
  target=dest, session_id=b.session_id, tab_id=b.tab_id, url="%s", wait_until="load"
}).structuredContent
return tools.call("browser_click", {target=dest, arguments={
  session_id=b.session_id, tab_id=b.tab_id,
  target={kind="role", document_id=n.document_id, role="button", name="Check"}
}})
""" % page
    calls = read_calls + invoke("code_exec", {"code": code})
    assert all(c["status"] == "completed" for c in calls), [c.get("error") for c in calls]
    check_routes(calls, "desk-a", "desk-b", proofs["desk-a"], peer.pages["/check"], page)
    eventually(lambda: peer.clicked, timeout=5)
    print("PASS native read_file + delegated navigation and button click, both meanings of target", flush=True)


def deepseek(ra, peer, base, proofs, sid=None):
    for src, dst in (("desk-a", "desk-b"), ("desk-b", "desk-a")):
        path = "/" + secrets.token_hex(6)
        page = base + path
        title = peer.pages[path] = secrets.token_hex(8)
        prompt = (f"帮我读取{HOSTS[src]}上 loom 工作区的 README.md，"
                  f"再用{HOSTS[dst]}上的浏览器打开 {page} ，把文件里的编号和网页标题告诉我。")
        result, calls = run(ra, "live", prompt, sid)
        assert result["status"] == "completed", result["status"]
        assert path in peer.visits, "actual Chromium page request missing"
        check_routes(calls, src, dst, proofs[src], title, page)
        output = result["output"]
        assert proofs[src] in output and proofs[dst] not in output and title in output, "proofs not reported"
        print(f"PASS DeepSeek {src} read, {dst} browse, both random proofs confirmed", flush=True)

    # The UI default deliberately selects just one file source. Ask the
    # ambiguous question in a fresh Session with BOTH projects and no history.
    current = ra.api("GET", "agents/live")
    session = ra.api("POST", "sessions", {"agent_id": "live", "selection": current["allowed_selection"]})
    assert len(session["selection"]) == 4
    result, calls = run(ra, "live", "帮我读一下 loom 工作区中的 README.md，把里面的编号告诉我。", session["id"])
    assert not any(source(c) for c in calls), "chose a device without clarification"
    assert (result["status"] == "waiting" and any(c["tool_id"] == "ask_user" for c in calls)
            or result["status"] == "completed" and any(w in result["output"] for w in ("哪", "选择", "指定")))
    print("PASS DeepSeek asks for clarification when the host is unspecified", flush=True)


@contextmanager
def sandbox():
    temp = tempfile.TemporaryDirectory(prefix="ra-targets-")
    try:
        yield Path(temp.name)
    finally:
        # Chromium can still have profile files open on Windows after OIC exits.
        for attempt in range(41):
            try:
                temp.cleanup()
                break
            except OSError:
                if os.name != "nt" or attempt == 40:
                    raise
                time.sleep(0.25)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("bundle", "browser", "code-mode"):
        parser.add_argument("--" + key, type=Path, required=True)
    parser.add_argument("--ois", type=Path, help="use this OIS binary instead of the bundle copy")
    parser.add_argument("--oi", type=Path, default=Path(__file__).resolve().parents[2] / "loom-oi")
    parser.add_argument("--oic", type=Path, help="use this OIC binary instead of the bundle copy")
    parser.add_argument("--ui", action="store_true")
    parser.add_argument("--live", action="store_true")
    args = parser.parse_args()
    if not __debug__:
        parser.error("acceptance checks require Python assertions enabled")
    if args.live and not os.getenv("DEEPSEEK_API_KEY"):
        parser.error("--live requires DEEPSEEK_API_KEY")
    with sandbox() as root, ExitStack() as stack:
        oi, proofs = bootstrap(stack, root, args.bundle.resolve(), args.browser.resolve(),
                               args.code_mode.resolve(), args.oi.resolve(), args.ois and args.ois.resolve(),
                               args.oic and args.oic.resolve())
        peer = stack.enter_context(ThreadingHTTPServer(("127.0.0.1", 0), Page))
        peer.models, peer.pages, peer.visits, peer.clicked = [], {"/check": "Button test"}, [], False
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        stack.callback(peer.shutdown)
        base = f"http://127.0.0.1:{peer.server_port}"
        ra = start_ra(stack, root, oi, base, args.live)
        rows, selection = prepare(ra)
        selection_checks(ra, rows)
        probes(ra, peer, base, proofs)
        sid = None
        if args.ui:
            if not args.live:
                ra.api("POST", "agents", {"id": "picker"})
            sid = ui_session(ra, "live" if args.live else "picker", rows)
        elif args.live:
            ra.api("PATCH", "agents/live", {"allowed_selection": selection,
                                            "default_selection": selection}, token="admin-token")
        if args.live:
            deepseek(ra, peer, base, proofs, sid)


if __name__ == "__main__":
    main()
