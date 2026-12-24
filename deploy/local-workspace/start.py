#!/usr/bin/env python3
"""Start the local OI companion for a native Linux Remote Agent service."""
import argparse
import hashlib
import http.client
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import tempfile
import time


ADMIN = "OI_LOCAL_ADMIN_TOKEN"
CHANNEL = "OI_LOCAL_CHANNEL_TOKEN"
WORKSPACE = "LOOM_OI_WORKSPACES_TOKEN"
IDENTITY = "LOOM_OI_LOCAL_INSTANCE_ID"
OWNER = "LOOM_OI_LOCAL_OWNER"
MANAGER_CAPABILITY = "loom.workspace.manager.v1"
PROJECT_CAPABILITY = "loom.workspace.v1"
PRIVATE_RANGES = tuple(ipaddress.ip_network(cidr) for cidr in (
    "172.16.0.0/12", "10.0.0.0/8", "192.168.0.0/16"
))


def docker_subnets(project):
    ids = subprocess.check_output(["docker", "network", "ls", "-q"], text=True).split()
    if not ids:
        return []
    output = subprocess.check_output(["docker", "network", "inspect", *ids], text=True)
    subnets = []
    for item in json.loads(output):
        labels = item.get("Labels") or {}
        if (project and labels.get("com.docker.compose.project") == project
                and labels.get("com.docker.compose.network") == "default"):
            # Compose may already have created our bridge before a failed startup.
            continue
        for entry in item["IPAM"].get("Config") or []:
            if entry.get("Subnet"):
                net = ipaddress.ip_network(entry["Subnet"], strict=False)
                if net.version == 4:
                    subnets.append(net)
    return sorted(subnets)


def select_subnet(state, requested):
    if requested:
        return requested
    previous = None
    project = None
    manifest = state / "compose.yaml"
    if manifest.exists():
        saved = json.loads(manifest.read_text())
        project = saved["name"]
        previous = ipaddress.IPv4Network(saved["networks"]["default"]["ipam"]["config"][0]["subnet"])
        if (state / "ra.env").exists():
            return previous
    used = docker_subnets(project)
    if previous and not any(previous.overlaps(net) for net in used):
        return previous
    # Skip whole occupied ranges even when Docker has reserved a /16 or bigger.
    for pool in PRIVATE_RANGES:
        first = int(pool.network_address)
        for net in used:
            if int(net.network_address) > first + 15:
                break
            if int(net.broadcast_address) >= first:
                first = (int(net.broadcast_address) | 15) + 1
        if first + 15 <= int(pool.broadcast_address):
            return ipaddress.IPv4Network((first, 28))
    raise SystemExit("No free private /28 Docker subnet. Check the host's Docker networks.")


def write(path, content, mode=0o600):
    # Atomic even if the native service is restarting while we upgrade.
    if path.is_symlink():
        raise SystemExit(f"Refusing to overwrite symlink {path}.")
    if path.exists() and path.read_text() == content:
        path.chmod(mode)
        return
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as f:
        f.write(content)
    os.chmod(f.name, mode)
    os.replace(f.name, path)


def read_env(path):
    if not path.exists():
        return {}
    return dict(line.split("=", 1) for line in path.read_text().splitlines())


def write_env(path, values):
    write(path, "".join(f"{key}={value}\n" for key, value in values.items()))


def credentials(state):
    path = state / "ois.env"
    if path.exists():
        values = read_env(path)
        if set(values) != {ADMIN, CHANNEL, WORKSPACE} or not all(
            re.fullmatch("[a-f0-9]{64}", v) for v in values.values()
        ):
            raise SystemExit("Malformed ois.env, restore the original credentials.")
    else:
        if (state / "ois-data/ois-state.json").exists() or (state / "ra.env").exists():
            raise SystemExit("Missing ois.env, restore the original credentials.")
        values = {key: secrets.token_hex(32) for key in (ADMIN, CHANNEL, WORKSPACE)}
    write_env(path, values)
    write_env(state / "oic.env", {CHANNEL: values[CHANNEL]})
    return values[WORKSPACE]


def directory(path, uid, gid):
    # Never change ownership of an existing host directory.
    if not path.exists():
        path.mkdir(mode=0o700)
        os.chown(path, uid, gid)
    if path.is_symlink() or not path.is_dir() or path.stat().st_uid != uid or (
        path.stat().st_mode & 0o700
    ) != 0o700:
        raise SystemExit(f"{path} must be a directory owned and writable by UID {uid}.")


def state_directory(state):
    state.mkdir(mode=0o700, parents=True, exist_ok=True)
    if state.stat().st_uid != 0 or state.stat().st_mode & 0o077:
        raise SystemExit("Use a dedicated root-owned state directory with mode 0700.")


def management_enabled(state, requested):
    if requested is not None:
        return requested
    # Re-running an upgrade preserves an earlier explicit opt-in. Old installs
    # and fresh installs both start with execution only.
    config = state / "ois.yaml"
    if not config.exists():
        return False
    previous = json.loads(config.read_text())
    return previous.get("workspaces", {}).get("management_credential_env") == WORKSPACE


def prepare(state, bundle, project, port, network, management=None):
    if not 1024 <= port <= 65535:
        raise SystemExit("Choose a port from 1024 to 65535.")
    if not (24 <= network.prefixlen <= 28 and any(network.subnet_of(pool) for pool in PRIVATE_RANGES)):
        raise SystemExit("Use a private IPv4 subnet between /24 and /28.")
    if (project == state or project in state.parents
            or (state in project.parents and project != state / "project")
            or bundle in state.parents or state == bundle
            or project in bundle.parents or project == bundle or bundle in project.parents):
        raise SystemExit("Keep the project, build bundle and service state separate.")
    for file in ("ois", "oic", "Dockerfile", "oic.yaml", "start.sh",
                 "apps/filesystem/app.yaml", "apps/shell/app.yaml", "apps/skills/app.yaml"):
        if not (bundle / file).is_file():
            raise SystemExit(f"Missing {file} in workspace bundle.")
    state_directory(state)
    url = f"http://127.0.0.1:{port}"
    old = read_env(state / "ra.env")
    if old and (old.get("LOOM_OI_LOCAL_URL") != url or not (state / "ois-data/ois-state.json").is_file()):
        raise SystemExit("The pinned OIS address or state has changed. Check your original installation.")
    compose = state / "compose.yaml"
    if compose.exists():
        previous = json.loads(compose.read_text())["services"]["oic"]["volumes"]
        mounted = next(v["source"] for v in previous if v["target"] == "/workspace")
        if mounted != str(project).replace("$", "$$") or not project.is_dir():
            raise SystemExit("The project mount changed. Use the original project or a fresh state directory.")
    uid, gid = (project.stat().st_uid, project.stat().st_gid) if project.exists() else (1000, 1000)
    if not uid or not gid:
        raise SystemExit("Use a project owned by a non-root user and group.")
    directory(project, uid, gid)
    directory(state / "home", uid, gid)
    directory(state / "oic-data", uid, gid)
    directory(state / "ois-data", 65532, 65532)
    token = credentials(state)
    gateway = str(network[1])
    config = {
        "version": 1, "state_dir": "/tmp/ois",
        "server": {"listen": "0.0.0.0:25100", "public_url": url,
                   "host_loopback_peer": gateway, "data_file": "/data/ois-state.json"},
        "admin": {"token_env": ADMIN},
        "channels": {"local": {"expected_host_id": "local", "credential_env": CHANNEL}},
        "workspaces": {"credential_env": WORKSPACE},
    }
    if management_enabled(state, management):
        config["workspaces"]["management_credential_env"] = WORKSPACE
    # Non-secret config must be readable by the unprivileged OIS process.
    write(state / "ois.yaml", json.dumps(config, indent=2), 0o644)

    def mount(source, target, readonly=False):
        return {"type": "bind", "source": str(source), "target": target, "read_only": readonly,
                "bind": {"create_host_path": False}}

    # Keep service PID/control files ephemeral across container restarts.
    common = {"restart": "unless-stopped", "init": True, "read_only": True,
              "cap_drop": ["ALL"], "security_opt": ["no-new-privileges:true"]}
    services = {
        "ois": {
            **common, "build": {"context": str(bundle), "dockerfile": str(Path(__file__).resolve().with_name("Dockerfile.ois"))},
            # A bind-mounted file is replaced atomically. Recreate the OIS
            # container when the policy changes so it sees the new inode.
            "labels": {"loom.oi.config": hashlib.sha256((state / "ois.yaml").read_bytes()).hexdigest()},
            "tmpfs": ["/tmp:mode=1777"],
            "env_file": ["./ois.env"], "ports": [f"127.0.0.1:{port}:25100"],
            "volumes": [mount("./ois-data", "/data"), mount("./ois.yaml", "/etc/loom-ois.yaml", True)],
        },
        "oic": {
            **common, "build": str(bundle), "user": f"{uid}:{gid}", "depends_on": ["ois"],
            "tmpfs": ["/tmp:mode=1777", f"/data:uid={uid},gid={gid},mode=0700"],
            "env_file": ["./oic.env"],
            "volumes": [mount(project, "/workspace"), mount("./home", "/home/agent"),
                        mount("./oic-data", "/var/lib/loom-oic")],
        },
    }
    manifest = {
        "name": "loom-workspace-" + hashlib.sha256(os.fsencode(state)).hexdigest()[:12],
        "networks": {"default": {"driver": "bridge", "ipam": {"config": [
            {"subnet": str(network), "gateway": gateway}
        ]}}},
        "services": services,
    }
    # JSON is a YAML subset. Compose must not substitute variables in host paths.
    write(compose, json.dumps(manifest, indent=2).replace("$", "$$"))
    return url, token, old


def get_json(port, path, headers=None):
    # No proxy, redirects or environment credentials on a loopback bootstrap.
    client = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
    try:
        client.request("GET", path, headers=headers or {})
        result = client.getresponse()
        if result.status != 200:
            raise OSError(f"OIS returned HTTP {result.status}")
        return json.loads(result.read(2 ** 20))
    finally:
        client.close()


def local_ready(catalog, management=None):
    # A manager can legitimately have no running projects. An execution-only
    # consumer gets the registered Host's readiness without the manager Actions.
    def local(row):
        return (row.get("ready") is True and row.get("host") == "local"
                and row.get("channel") == "local")

    host_ready = any(local(row) for row in catalog.get("workspace_hosts", []))
    manager_ready = project_ready = False
    for row in catalog.get("instances", []):
        if local(row):
            metadata = row.get("metadata", {})
            capabilities = metadata.get("capabilities", [])
            if MANAGER_CAPABILITY in capabilities:
                manager_ready = True
            elif (PROJECT_CAPABILITY in capabilities and metadata.get("workspace_id")
                  and metadata.get("manager_ref") and row.get("revision")):
                project_ready = True
    if management is not None and manager_ready != management:
        return False
    return manager_ready or project_ready or host_ready


def local_catalog(port, token, instance):
    path = "/api/v1/consumer/instances"
    headers = {"Authorization": f"Bearer {token}", "Loom-Expected-Instance": instance,
               "Loom-Catalog-Limit": "100"}
    catalog = get_json(port, path, headers)
    seen = set()
    page = catalog
    while True:
        if page.get("instance_id") != instance:
            raise SystemExit("The local OIS instance changed during startup.")
        cursor = page.get("next_cursor")
        if not cursor:
            return catalog
        if (not catalog.get("revision") or not isinstance(cursor, str)
                or not re.fullmatch(r"[A-Za-z0-9_-]+", cursor) or cursor in seen):
            raise OSError("Invalid workspace catalog pagination")
        seen.add(cursor)
        page = get_json(port, path + "?cursor=" + cursor, headers)
        if page.get("revision") != catalog["revision"]:
            raise OSError("Workspace catalog changed during startup")
        catalog["instances"].extend(page["instances"])


def wait_for_workspace(state, port, token, pinned, timeout=90, management=None):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            local = json.loads((state / "ois-data/ois-state.json").read_text())["instance_id"]
            info = get_json(port, "/.well-known/loom-oi")
            if (info.get("product") != "loom-oi" or info.get("protocol") != "loom-oi-connect.v1"
                    or not re.fullmatch(r"ois_[A-Za-z0-9_-]+", local)
                    or info.get("instance_id") != local or (pinned and pinned != local)):
                raise SystemExit("Local OIS identity mismatch. No credential was sent.")
            catalog = local_catalog(port, token, local)
            if local_ready(catalog, management):
                return local
        except (OSError, http.client.HTTPException, json.JSONDecodeError, KeyError):
            pass
        time.sleep(1)
    raise SystemExit(f"Local OI registration or requested workspace access did not become ready. Check docker compose -f {state}/compose.yaml logs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--state-dir", type=Path, default=Path("/var/lib/loom-ra-workspace"))
    parser.add_argument("--workspace", type=Path)
    parser.add_argument("--owner")
    access = parser.add_mutually_exclusive_group()
    access.add_argument("--enable-workspace-management", dest="management", action="store_true",
                        help="Allow the local RA workspace credential to manage projects on this OIS")
    access.add_argument("--disable-workspace-management", dest="management", action="store_false",
                        help="Limit the local RA workspace credential to execution")
    parser.set_defaults(management=None)
    parser.add_argument("--port", type=int, default=25220)
    parser.add_argument("--subnet", type=ipaddress.IPv4Network, help="Private Docker subnet (default: automatically select a free /28)")
    args = parser.parse_args()
    if not hasattr(os, "geteuid") or os.geteuid() != 0:
        parser.error("Run this installer as root on a Linux Docker host.")
    if args.owner and not re.fullmatch(r"[A-Za-z0-9_.@+-]+", args.owner):
        parser.error("Invalid owner name.")
    os.umask(0o077)
    state = args.state_dir.resolve()
    project = (args.workspace or state / "project").resolve()
    network = select_subnet(state, args.subnet)
    management = management_enabled(state, args.management)
    url, token, old = prepare(state, args.bundle.resolve(), project, args.port, network, management)
    subprocess.run(["docker", "compose", "-f", str(state / "compose.yaml"), "up", "-d", "--build"],
                   cwd=state, check=True)
    instance = wait_for_workspace(state, args.port, token, old.get(IDENTITY), management=management)
    values = {"LOOM_OI_LOCAL_URL": url, IDENTITY: instance, "LOOM_OI_LOCAL_WORKSPACE_TOKEN": token}
    owner = args.owner or old.get(OWNER)
    if owner:
        values[OWNER] = owner
    write_env(state / "ra.env", values)
    access_label = "execution and management" if management else "execution only"
    print(f"Local OI Host ready ({access_label}). Add to the RA systemd [Service] section:\nEnvironmentFile={state}/ra.env")


if __name__ == "__main__":
    main()
