"""Start a private Chat, PostgreSQL, Redis, OIS and OIC for RA Chat acceptance.

Run with loom-chat's Python dependencies, --pg-bin DIR, --oi-bin DIR, --chat
CHECKOUT and --output PRIVATE_DIRECTORY/stack.json. Optionally provide
--miniredis PATH (a loopback test server printing its URL and waiting on stdin).
The output contains temporary credentials. Create stack.stop beside it to
tear down the stack. No existing user, database, app or Redis is modified.
"""
import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import time

import psycopg

from environment_targets_e2e import redis_url
from harness import free_port
from oi_onboarding_e2e import request
from oi_workspace_e2e import eventually, launch, write

APP = "loom-chat-gateway"
HOST = "chat-lab"
ISSUER = "ra.local"
EXT = ".exe" if os.name == "nt" else ""


def bootstrap(stack, args, root):
    env = {k: v for k, v in os.environ.items() if k.upper() in {
        "PATH", "SYSTEMROOT", "WINDIR", "TEMP", "TMP", "TMPDIR", "APPDATA",
        "HOME", "USERPROFILE", "GOCACHE", "GOPATH", "GOMODCACHE"}}
    env["PATH"] = str(Path(sys.executable).parent) + os.pathsep + env["PATH"]
    env["PYTHONUTF8"] = "1"
    pg = args.pg_bin / ("pg_ctl" + EXT)
    pg_port = free_port()
    opts = dict(cwd=root, env=env, check=True, timeout=180, stdout=subprocess.DEVNULL)
    subprocess.run([args.pg_bin / ("initdb" + EXT), "-U", "postgres", "-A", "trust",
                    "-E", "UTF8", "--no-locale", "--no-sync", "-D", "data"], **opts)
    subprocess.run([pg, "-D", "data", "-l", "postgres.log", "-o",
                    f"-F -p {pg_port} -h 127.0.0.1", "-w", "start"], **opts)
    stack.callback(subprocess.run, [pg, "-D", "data", "-m", "immediate", "-w", "stop"], **opts)
    base = f"postgresql://postgres@127.0.0.1:{pg_port}/"
    with psycopg.connect(base+"postgres", autocommit=True) as conn:
        for db in ("chat", "ois", "ra"):
            conn.execute("CREATE DATABASE " + db)
    if args.miniredis:
        redis = stack.enter_context(subprocess.Popen(
            [args.miniredis], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, text=True))
        bus = redis.stdout.readline().strip()
        assert bus.startswith("redis://127.0.0.1:")
    else:
        if os.getenv("LOOM_TEST_REDIS_URL"):
            raise ValueError("Unset LOOM_TEST_REDIS_URL for an isolated test bus")
        bus = redis_url(stack, root, env, args.oi)
    realm = "chat-" + secrets.token_hex(8)
    stream = "loom:" + realm + ":events"
    secret = secrets.token_hex(32)
    token_file = root / "chat.token"
    token_file.write_text(secret, encoding="ascii")
    url_file = root / "chat.pg"
    url_file.write_text(base+"chat", encoding="ascii")
    chat_env = dict(env, ONE_ISSUER=ISSUER, ONE_CHAT_TOKEN=secret, LOOM_DATABASE_URL=base+"chat",
                    LOOM_EVENT_BUS="redis", LOOM_REDIS_URL=bus, LOOM_REDIS_STREAM=stream)
    chat = stack.enter_context(subprocess.Popen(
        [sys.executable, "-B", "server.py", "--port", "0", "--stop-on-stdin-eof"], cwd=args.chat,
        env=chat_env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True))
    chat_port = int(chat.stdout.readline().strip().rsplit(":", 1)[-1])
    origin = f"http://127.0.0.1:{free_port()}"
    key = "CHAT_GATEWAY_KEY"
    credential = secrets.token_hex(32)
    channel_secret = secrets.token_hex(32)
    write(root/"ois.yaml", {
        "version": 1, "state_dir": "./ois",
        "server": {"listen": origin.split("//")[1], "public_url": origin, "data_file": "./ois/state.json"},
        "admin": {"token_env": "TEST_ADMIN"},
        "core": {"realm": realm, "endpoint": "ois", "redis_url_env": "TEST_REDIS", "database_env": "OIS_DB"},
        "channels": {HOST: {"expected_host_id": HOST, "credential_env": "CHAT_CHANNEL"}},
        "instance_grants": [{"channel": HOST, "app": APP, "events": ["message_received"],
                             "actions": ["bind_actor", "unbind_actor", "chat_as"],
                             "access": {"credential_env": key}}],
    })
    launch(stack, args.oi_bin/("ois"+EXT), root/"ois.yaml",
           dict(env, TEST_ADMIN=secrets.token_hex(32), CHAT_CHANNEL=channel_secret, TEST_REDIS=bus,
                OIS_DB=base+"ois", CHAT_GATEWAY_KEY=credential), root)
    eventually(lambda: request(origin + "/.well-known/loom-oi"))
    # A directly loaded manifest has an empty package coordinate.
    ref = "inst-" + hashlib.sha256(json.dumps([HOST,HOST,APP,""], separators=(",", ":")).encode()).hexdigest()[:30]
    config = root/"oic.yaml"
    write(config, {
        "version": 1, "state_dir": "./oic", "host": {"id": HOST, "name": HOST},
        "channel": {"id": HOST}, "ois": {"url": origin, "credential_env": "CHAT_CHANNEL"},
        "app_config": {APP: {"operator": f"consumer:{ref}:{key}", "deployment": "chat-lab",
                             "issuer": ISSUER, "view_id": "ra", "port": chat_port,
                             "token_file": str(token_file), "database_url_file": str(url_file),
                             "reconcile_ms": 250}},
    })
    client_env = dict(env, CHAT_CHANNEL=channel_secret)
    oic = args.oi_bin/("oic"+EXT)
    launch(stack, oic, config, client_env, root)
    ctl = [oic, "--config", config]
    eventually(lambda: (root/"oic/control.json").is_file() and subprocess.run(
        ctl + ["status"], env=client_env, capture_output=True, timeout=4).returncode == 0)
    subprocess.run(ctl + ["load", args.chat/"oiapp/gateway/app.yaml"], check=True, timeout=30,
                   env=client_env, stdout=subprocess.DEVNULL)
    eventually(lambda: any(item["ready"] and item["id"] == ref for item in request(
        origin+"/api/v1/consumer/instances", token=credential)["instances"]))
    for op in ("bind_actor", "unbind_actor"):
        resp = request(origin+"/api/v1/exec", dict(instance_ref=ref, action=op, arguments={"subject": "probe"},
                       expected_source=dict(channel=HOST, app=APP, action=op)), credential)
        assert resp["result"]["active"] == (op == "bind_actor")
    return dict(url=origin, instance_ref=ref, app=APP, channel=HOST, token_env=key, issuer=ISSUER,
                owners=["tester"], credential=credential, redis_url=bus, database_url=base+"ra",
                redis_stream=stream, realm=realm)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("chat", "pg-bin", "oi-bin", "output"):
        parser.add_argument("--" + flag, type=lambda v: Path(v).resolve(), required=True)
    parser.add_argument("--miniredis", type=lambda v: Path(v).resolve())
    parser.add_argument("--oi", type=Path, default=Path(__file__).resolve().parents[2]/"loom-oi")
    args = parser.parse_args()
    output = args.output
    stop = output.with_suffix(".stop")
    output.parent.mkdir(parents=True, exist_ok=True)
    if output.exists() or stop.exists():
        raise FileExistsError("Use a fresh output path")
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp, ExitStack() as stack:
        info = bootstrap(stack, args, Path(tmp))
        with open(output, "x", opener=lambda name, flags: os.open(name, flags, 0o600)) as f:
            json.dump(info, f)
        print("Isolated Chat ready", flush=True)
        try:
            while not stop.exists():
                time.sleep(.5)
        finally:
            output.unlink(missing_ok=True)
            stop.unlink(missing_ok=True)


if __name__ == "__main__":
    main()
