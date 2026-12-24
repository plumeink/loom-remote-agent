"""Isolated, native Windows acceptance of the RA operator App market.
Needs OpenSSL, Windows ois.exe / oic.exe / loom-harness.exe in --bin, a built
Registry app.yaml and two trusted Windows release catalogs with different
Code Mode versions. No system trust installation or external service changes.
--agent tests scoped auto-install and reviewed installation through live Runs.
"""

from contextlib import ExitStack
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
import argparse
import hashlib
import json
import os
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import zipfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "scripts"))
import deploy  # noqa: E402  (the repository helper lives under scripts/)


class Static(SimpleHTTPRequestHandler):
    def log_message(self, *args):
        pass


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def write(path, obj):
    path.write_text(json.dumps(obj), encoding="utf-8")
    return path


def run(args, env, answers=None):
    result = subprocess.run(
        args,
        env=env,
        input=answers,
        capture_output=True,
        timeout=100,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    if result.returncode:
        # Do not log an invitation, a PowerShell command or its arguments.
        error = (
            (result.stderr or result.stdout)
            .decode("utf-8", errors="replace")
            .splitlines()
        )
        if args[0] != "powershell.exe" and error and error[0].startswith("{"):
            error = [
                str(
                    json.loads(error[0])
                    .get("error", {})
                    .get("message", "invalid command")
                ).replace("{", "")
            ]
        raise RuntimeError(
            "CLI failed: "
            + " ".join(
                x
                for x in error
                if not any(s in x for s in ("Bearer", "poll_token", "$", "://", "{"))
            )[-450:]
        )
    return result.stdout


def start(root, stack, args):
    base = "http://127.0.0.1:" + str(port())
    origin = "https://127.0.0.1:" + str(port())
    server, client, profile, store, project = [
        root / n for n in ("server", "client", "profile", "artifacts", "work")
    ]
    for path in [server, client, profile, store, project]:
        path.mkdir()
    deploy.tls(server, client, profile)
    cert = str(client / "ca.pem")
    auth = {
        name: secrets.token_hex(32)
        for name in [
            "OI_ADMIN",
            "OI_JOIN",
            "OI_ACCESS",
            "OI_HOST",
            "OI_REGISTRY",
            "OI_PUBLISHER",
        ]
    }
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.upper().startswith(("LOOM_", "OI_", "OIC_", "OIS_", "DEEPSEEK_"))
    }
    env.pop("PSModulePath", None)
    env.pop("PSMODULEPATH", None)
    env.update(
        NO_PROXY="*",
        LOCALAPPDATA=str(profile),
        APPDATA=str(profile / "roaming"),
        USERPROFILE=str(profile),
    )
    web = stack.enter_context(
        ThreadingHTTPServer(("127.0.0.1", 0), partial(Static, directory=str(store)))
    )
    threading.Thread(target=web.serve_forever, daemon=True).start()
    stack.callback(web.shutdown)
    files = "http://127.0.0.1:" + str(web.server_port)

    def registry_grant(key, *actions):
        return {"channel": "store", "app": "registry", "actions": list(actions),
                "access": {"credential_env": key, "require_https": True}}

    registry_ref = deploy.local_ref("store", "registry")
    ois = write(
        server / "ois.yaml",
        {
            "version": 1,
            "admin": {"token_env": "OI_ADMIN"},
            "state_dir": str(server / "state"),
            "server": {
                "listen": origin[8:],
                "public_url": origin,
                "data_file": str(server / "catalog.json"),
                "tls_cert": str(server / "server.pem"),
                "tls_key": str(server / "server.key"),
                "request_timeout_ms": 90000,
            },
            "device_invites": {
                "issuer_env": "OI_JOIN",
                "consumer_env": "OI_ACCESS",
                "managed_app": "workspace-manager",
                "capability": "loom.workspace.v1",
            },
            "channels": {
                "store": {"expected_host_id": "store", "credential_env": "OI_HOST"}
            },
            "instance_grants": [
                registry_grant("OI_REGISTRY", "search_packages", "resolve_package"),
                registry_grant("OI_PUBLISHER", "publish_package", "publish_bundle"),
            ],
            "device_registry": {"channel": "store", "app": "registry", "credential_env": "OI_REGISTRY"},
            "registry_artifacts": {"directory": str(store), "origin": files},
        },
    )
    deploy.start(
        stack,
        [args.bin / "ois.exe", "--config", ois, "start", "--foreground"],
        {**env, **auth},
    )
    instance = deploy.wait(
        lambda: deploy.api(origin, "/.well-known/loom-oi", ca=cert), "OIS"
    )["instance_id"]
    config = write(
        client / "oic.yaml",
        {
            "version": 1,
            "host": {"id": "store"},
            "channel": {"id": "store"},
            "ois": {"url": origin, "ca_file": cert, "credential_env": "OI_HOST"},
        },
    )
    cli = [args.bin / "oic.exe", "--config", config]
    local = {**env, "OI_HOST": auth["OI_HOST"]}
    run([*cli, "start"], local)
    stack.callback(run, [*cli, "stop"], local)
    run([*cli, "install", args.registry], local)
    run(
        [
            *cli,
            "run",
            "registry",
            "--input",
            json.dumps(
                {
                    "source": "test",
                    "state_dir": str(client / "registry"),
                    "artifact_origins": [files],
                    "publishers": {f"consumer:{registry_ref}:OI_PUBLISHER": args.publisher},
                }
            ),
        ],
        local,
    )

    def exec_oi(action, body):
        return deploy.api(
            origin,
            "/api/v1/exec",
            auth["OI_PUBLISHER"],
            {
                "instance_ref": registry_ref,
                "action": action,
                "arguments": body,
                "expected_source": {
                    "channel": "store",
                    "app": "registry",
                    "action": action,
                },
            },
            ca=cert,
        )

    def ready():
        return any(
            s["id"] == registry_ref and s["app"] == "registry" and s["ready"]
            for s in deploy.api(
                origin, "/api/v1/consumer/instances", auth["OI_PUBLISHER"], ca=cert
            )["instances"]
        )

    deploy.wait(ready, "Registry", timeout=15)
    acl = {}
    for catalog in args.catalog:
        entries = json.loads((catalog / "manifest.json").read_text(encoding="utf-8"))[
            "releases"
        ]
        for entry in sorted(entries, key=lambda x: x["kind"]):
            manifest, sha = entry["manifest"], entry["sha256"]
            if manifest["platform"] != "windows" or manifest["name"] not in {
                "workspace",
                "filesystem",
                "skills",
                "shell",
                "code-mode",
                "registry",
                "obsidian",
                "sql-use",
                "loom-chat",
                "model-use",
            }:
                continue
            assert manifest["publisher"] == args.publisher
            source = (catalog / entry["path"]).resolve()
            assert source.is_relative_to(catalog.resolve())
            assert hashlib.sha256(source.read_bytes()).hexdigest() == sha
            shutil.copyfile(source, store / (sha + ".zip"))
            acl[sha] = ["*"]
            action = (
                "publish_bundle" if entry["kind"] == "bundle" else "publish_package"
            )
            ref = {
                "store": "releases",
                "size_bytes": source.stat().st_size,
                "file_id": sha,
                "sha256": sha,
            }
            receipt = exec_oi(
                action,
                {
                    "manifest": manifest,
                    "artifact_ref": {
                        "file_ref": ref,
                        "url": files + "/" + sha + ".zip",
                    },
                },
            )
            assert receipt["result"]["sha256"] == sha
    write(store / "access.json", acl)
    print("PASS OIS WSS and Registry releases", len(acl), flush=True)
    archive = client / "oic-windows-amd64.zip"
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as z:
        z.write(args.bin / "oic.exe", "oic.exe")
        z.writestr(
            "workspace-bundle/bundle.yaml",
            json.dumps(
                dict(registry_join=1, publisher=args.publisher, offer_code_mode=True)
            ),
        )
    token, viewer = secrets.token_hex(32), secrets.token_hex(32)
    ra_env = dict(
        env,
        LOOM_HOME=str(root / "home"),
        LOOM_BIND=base[7:],
        LOOM_EVENT_BUS="local",
        LOOM_AUTH_JSON=json.dumps(
            {
                token: dict(admin=True, owner="lab", approve=True),
                viewer: dict(owner="lab"),
            }
        ),
        LOOM_OI_DEVICE_ISSUER=auth["OI_JOIN"],
        LOOM_OI_LOCAL_URL=origin,
        LOOM_OI_PUBLIC_URL=origin,
        LOOM_OI_CA_FILE=cert,
        LOOM_RA_PUBLIC_URL=base,
        LOOM_OI_LOCAL_INSTANCE_ID=instance,
        LOOM_OI_WINDOWS_ARCHIVE=str(archive),
        LOOM_OI_WINDOWS_SHA256=hashlib.sha256(archive.read_bytes()).hexdigest(),
        LOOM_OI_LOCAL_WORKSPACE_TOKEN=auth["OI_ACCESS"],
    )
    if args.agent:
        import device_apps_agent

        model = device_apps_agent.configure(stack, ra_env)
    deploy.start(stack, [args.bin / "loom-harness.exe"], ra_env)
    deploy.wait(lambda: deploy.api(base, "/health"), "RA", timeout=15)

    def api(path, body=None, bearer=token, *, method=None, key=None):
        req = Request(
            base + "/api/" + path,
            headers={
                "Authorization": "Bearer " + bearer,
                "Content-Type": "application/json",
                **({"Idempotency-Key": key} if key else {}),
            },
            data=None if body is None else json.dumps(body).encode(),
            method=method,
        )
        try:
            with urlopen(req, timeout=100) as rsp:
                return json.load(rsp)
        except HTTPError as error:
            detail = json.load(error).get("error", "")
            raise RuntimeError((error.code, detail)) from None

    def refused(path, body=None, bearer=token):
        try:
            api(path, body, bearer)
        except RuntimeError as e:
            assert e.args[0][0] in {400, 403, 404, 409}, e
            return
        raise AssertionError("request should have been rejected")

    for agent in ("assistant", "other"):
        api("agents", {"id": agent, "name": agent})
    prefix = "agents/assistant/device-apps"
    assert not api(prefix)["items"]
    refused(prefix, bearer=viewer)
    invitation = api("agents/assistant/device-invitations", {})
    host = invitation["host_id"]
    cfg = profile / "Loom" / "devices" / host / "oic.yaml"
    cfg.parent.mkdir(parents=True)
    # Use --ca-file for this test only. The Windows trust store remains unchanged.
    data = invitation["command"].replace(
        " join --invite ", " join --ca-file '" + cert.replace("'", "''") + "' --invite "
    )
    ps = ["powershell.exe", "-NoProfile", "-Command"]
    answers = [str(project), "LabPC", "n", "n", "y", "n", "n", "n", "y", ""]

    def stop():
        if cfg.exists():
            subprocess.run(
                [args.bin / "oic.exe", "--config", cfg, "stop"],
                env=env,
                capture_output=True,
                timeout=30,
            )

    stack.callback(stop)
    run([*ps, data], env, "\r\n".join(answers).encode())

    def device():
        return next(
            (r for r in api(prefix)["items"] if r["host"] == host and r["online"]), None
        )

    unapproved = deploy.wait(device, "initial device")
    assert not unapproved["managed"] and "enable_command" in unapproved
    endpoint = prefix + "/" + host + "/"
    refused(endpoint + "list_apps", {})
    assert not api("agents/other/device-apps")["items"]
    print(
        "PASS enrolled operator, default denial, other Agent and viewer isolation",
        flush=True,
    )
    # PowerShell and the child process both read stdin. Wait for OIC's own
    # confirmation prompt before writing the final response to the same pipe.
    with subprocess.Popen(
        [*ps, unapproved["enable_command"]],
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        creationflags=subprocess.CREATE_NO_WINDOW,
    ) as proc:
        timer = threading.Timer(40, proc.kill)
        timer.start()
        try:
            proc.stdin.write(b"bundle:workspace\r\n\r\n")
            proc.stdin.flush()
            progress = b""
            while not progress.endswith(b"[y/N] "):
                char = proc.stdout.read(1)
                if not char:
                    raise RuntimeError("no local confirmation prompt")
                progress = (progress + char)[-6:]
            proc.communicate(b"y\r\n", timeout=40)
            assert proc.returncode == 0, "local profile update rejected"
        finally:
            timer.cancel()
    deploy.wait(lambda: (device() or {}).get("managed"), "operator grant", timeout=20)
    refused(endpoint + "update_config", {})
    refused(endpoint + "list_apps", {"subject": "other"})
    refused("agents/other/device-apps/" + host + "/list_apps", {})
    rows = api(endpoint + "search_packages", {"keyword": "", "limit": 100})["items"]
    versions = sorted(
        [x["version"] for x in rows if x["name"] == "code-mode"],
        key=lambda v: tuple(map(int, v.split("."))),
    )
    assert len(versions) >= 2
    listing = api(endpoint + "list_apps", {})
    assert (
        listing["bundles"][0]["manageable"]
        and listing["bundles"][0]["name"] == "bundle:workspace"
    )
    print("PASS grant on existing Windows profile, versions", versions, flush=True)
    if args.agent:
        device_apps_agent.exercise(
            model, api, deploy.wait, host, args.publisher, versions, endpoint, viewer
        )
    if args.browser:
        # A second Windows profile pairs without installing any package, then
        # explicitly authorizes one existing directory on its own filesystem.
        bare = api("agents/assistant/device-invitations", {})
        second = bare["host_id"]
        second_cfg = profile / "Loom" / "devices" / second / "oic.yaml"
        other = root / "approved folder"
        other.mkdir()
        (other / "proof.txt").write_text("unchanged", encoding="utf8")
        connect = bare["command"].replace(
            r" join --invite $i --bundle (Join-Path $dir 'workspace-bundle\bundle.yaml')",
            " connect --invite $i --name BarePC --ca-file '"
            + cert.replace("'", "''")
            + "'",
        )
        assert connect != bare["command"]
        run([*ps, connect], env)
        second_cli = [args.bin / "oic.exe", "--config", second_cfg]
        stack.callback(
            subprocess.run,
            [*second_cli, "stop"],
            env=env,
            capture_output=True,
            timeout=30,
        )
        run(
            [
                *second_cli,
                "--non-interactive",
                "app-management",
                "enable",
                "--connection",
                "default",
                "--expect-host",
                second,
                "--expect-instance",
                instance,
                "--publisher",
                args.publisher,
                "--workspace-root",
                other,
                "--restart",
            ],
            env,
        )
        deploy.wait(
            lambda: any(
                r["host"] == second and r["managed"] for r in api(prefix)["items"]
            ),
            "second device",
        )
        data = {
            "base": base,
            "token": token,
            "host": host,
            "other": second,
            "directory": str(other),
            "versions": versions,
            "artifacts": str(args.artifacts) if args.artifacts else "",
        }
        subprocess.run(
            ["node", HERE / "device_apps_live.cjs"],
            input=json.dumps(data).encode(),
            timeout=180,
            check=True,
        )
        assert (other / "proof.txt").read_text() == "unchanged"
        assert not api(prefix + "/" + second + "/list_apps", {})["bundles"]
    else:
        for i, version in enumerate((versions[0], versions[-1])):
            item = next(
                x for x in rows if x["name"] == "code-mode" and x["version"] == version
            )
            release = dict(version=version, sha256=item["sha256"])
            if i == 0:
                plan = api(
                    endpoint + "plan_install",
                    {**release, "source": "app/" + args.publisher + "/code-mode"},
                )
                api(endpoint + "install_app", dict(plan_id=plan["plan_id"]))
            else:
                api(
                    endpoint + "upgrade_app",
                    {**release, "name": "code-mode", "dry_run": True},
                )
                api(endpoint + "upgrade_app", {**release, "name": "code-mode"})
            assert (
                next(
                    p
                    for p in api(endpoint + "list_apps", {})["apps"]
                    if p["name"] == "code-mode"
                )["version"]
                == version
            )
        api(endpoint + "uninstall_app", {"name": "code-mode"})
    assert not any(
        p["name"] == "code-mode" for p in api(endpoint + "list_apps", {})["apps"]
    )
    run(
        [
            args.bin / "oic.exe",
            "--config",
            cfg,
            "app-management",
            "disable",
            "--connection",
            "default",
            "--restart",
        ],
        env,
    )
    deploy.wait(lambda: (device() or {}).get("managed") is False, "local revocation")
    refused(endpoint + "list_apps", {})
    print("PASS install, upgrade, uninstall and revocation", flush=True)

    # The Registry installer can also opt in during first join. No management
    # from the previous Agent should appear on this independent connection.
    third_invite = api("agents/other/device-invitations", {})
    third = third_invite["host_id"]
    third_cfg = profile / "Loom" / "devices" / third / "oic.yaml"
    third_project = root / "another project"
    third_project.mkdir()
    third_cli = [args.bin / "oic.exe", "--config", third_cfg]
    stack.callback(
        subprocess.run, [*third_cli, "stop"], env=env, capture_output=True, timeout=30
    )
    join = third_invite["command"].replace(
        " join --invite ", " join --ca-file '" + cert.replace("'", "''") + "' --invite "
    )
    respect = [str(third_project), "NewPC", "n", "n", "y", "y", "y", "n", "y", ""]
    run([*ps, join], env, "\r\n".join(respect).encode())
    other_prefix = "agents/other/device-apps"

    def third_ready():
        return any(
            r["host"] == third and r["managed"] for r in api(other_prefix)["items"]
        )

    deploy.wait(third_ready, "local opt-in at join", timeout=25)
    other_endpoint = other_prefix + "/" + third + "/"
    items = api(other_endpoint + "list_apps", {})
    assert any(
        r["name"] == "bundle:workspace" and r["manageable"] for r in items["bundles"]
    )
    assert any(r["name"] == "code-mode" and r["manageable"] for r in items["apps"])
    assert not any(r["host"] == third for r in api(prefix)["items"])
    refused(prefix + "/" + third + "/list_apps", {})
    run([*third_cli, "stop"], env)
    deploy.wait(
        lambda: any(
            r["host"] == third and not r["online"] and not r["managed"]
            for r in api(other_prefix)["items"]
        ),
        "offline device",
        timeout=25,
    )
    print(
        "PASS consent during first join, delegated packages, other Agent isolation and offline state",
        flush=True,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--registry", type=Path, required=True)
    parser.add_argument("--catalog", type=Path, action="append", required=True)
    parser.add_argument("--publisher", required=True)
    parser.add_argument("--browser", action="store_true")
    parser.add_argument("--agent", action="store_true")
    parser.add_argument("--artifacts", type=Path)
    args = parser.parse_args()
    assert os.name == "nt"
    os.environ["NO_PROXY"] = "*"
    if args.artifacts:
        args.artifacts.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="ra-apps-") as temp, ExitStack() as stack:
        start(Path(temp), stack, args)
