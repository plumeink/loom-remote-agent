"""Build one platform's RA + OI distribution from sibling source checkouts."""

import argparse
import os
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

RA = Path(__file__).resolve().parents[1]
HOST_OS = {"win32": "windows", "linux": "linux", "darwin": "darwin"}[sys.platform]
HOST_ARCH = {
    "x86_64": "amd64", "amd64": "amd64", "aarch64": "arm64", "arm64": "arm64",
}[platform.machine().lower()]


def build(out, oi, ra_bin=None, mode_bin=None, target_os=None, target_arch=None):
    target_os = target_os or HOST_OS
    target_arch = target_arch or HOST_ARCH
    ext = ".exe" if target_os == "windows" else ""
    if (target_os, target_arch) != (HOST_OS, HOST_ARCH):
        missing = []
        if ra_bin is None:
            missing.append("--ra-bin")
        if oi is not None and mode_bin is None:
            missing.append("--mode-bin")
        if missing:
            raise RuntimeError(
                "building Rust binaries for a non-native target requires "
                + " and ".join(missing)
            )
    out.mkdir(parents=True, exist_ok=True)
    core = RA.parent / "loom-core"
    if not ra_bin:
        subprocess.run(["cargo", "build", "--locked", "--release"], cwd=RA, check=True)
        ra_bin = (
            Path(os.getenv("CARGO_TARGET_DIR", RA / "target"))
            / "release"
            / ("loom-harness" + ext)
        )
    shutil.copy2(ra_bin, out / ("loom-harness" + ext))
    if oi is None:
        return
    with tempfile.TemporaryDirectory() as tmp:
        # Do not change developers' go.work files or copy absolute build-host paths.
        work = Path(tmp) / "go.work"
        subprocess.run(
            ["go", "work", "init", str(oi), str(core)],
            cwd=tmp,
            check=True,
            env={k: v for k, v in os.environ.items() if k != "GOWORK"},
        )
        subprocess.run(
            [
                "go",
                "work",
                "edit",
                "-replace=github.com/wyw-ai/loom-core@v0.0.0=" + core.as_posix(),
            ],
            cwd=tmp,
            check=True,
            env=dict(os.environ, GOWORK=str(work)),
        )
        subprocess.run(
            [
                sys.executable,
                str(oi / "scripts/build-workspace.py"),
                "--os",
                target_os,
                "--arch",
                target_arch,
                "--out",
                str(out),
            ],
            cwd=oi,
            check=True,
            env=dict(os.environ, GOWORK=str(work)),
        )
        # A Linux server may enroll clean Windows devices. Serve only the OI
        # client distribution, never the server bundle or its configuration.
        subprocess.run(
            [sys.executable, str(oi / "scripts/build-workspace.py"),
             "--os", "windows", "--arch", "amd64", "--device-archive",
             "--out", str(out / "oic-windows-amd64.zip")],
            cwd=oi, check=True, env=dict(os.environ, GOWORK=str(work)),
        )
    code = oi / "apps/code-mode"
    if not mode_bin:
        subprocess.run(
            ["cargo", "build", "--locked", "--release"], cwd=code, check=True
        )
        mode_bin = (
            Path(os.getenv("CARGO_TARGET_DIR", code / "target"))
            / "release"
            / ("loom-code-mode" + ext)
        )
    dest = out / "code-mode"
    dest.mkdir(exist_ok=True)
    shutil.copy2(mode_bin, dest / ("loom-code-mode" + ext))
    manifest = (code / "app.yaml").read_text(encoding="utf-8")
    (dest / "app.yaml").write_text(
        manifest.replace("./loom-code-mode]", "./loom-code-mode" + ext + "]"),
        encoding="utf-8",
    )


def package(destination, reuse, target_os=None):
    """Publish runnable launchers for the selected target platform."""
    target_os = target_os or HOST_OS
    for folder in ("scripts", "deploy"):
        (destination / folder).mkdir(exist_ok=True)
    for name in ("scripts/deploy.py", "deploy/README.md"):
        shutil.copy2(RA / name, destination / name)
    if target_os != "linux":
        return
    for name in ("Dockerfile.bin", "Dockerfile.bin.dockerignore"):
        shutil.copy2(RA / "deploy" / name, destination / "deploy" / name)
    for name in (
        ("compose.reuse.yaml",) if reuse else ("compose.yaml", "compose.reuse.yaml")
    ):
        text = (RA / name).read_text(encoding="utf-8")
        text = text.replace("${LOOM_CONTEXT:-..}", ".").replace(
            "${LOOM_DOCKERFILE:-loom-remote-agent/deploy/Dockerfile}",
            "deploy/Dockerfile.bin",
        )
        (destination / name).write_text(text, encoding="utf-8")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--oi", type=Path, default=RA.parent / "loom-oi")
    p.add_argument("--ra-bin", type=Path)
    p.add_argument("--mode-bin", type=Path)
    p.add_argument("--os", dest="target_os", choices=["linux", "windows", "darwin"])
    p.add_argument("--arch", dest="target_arch", choices=["amd64", "arm64"])
    p.add_argument("--reuse-oi", action="store_true")
    p.add_argument(
        "--package",
        action="store_true",
        help="include deployment scripts and prebuilt Linux Compose",
    )
    args = p.parse_args()
    destination = args.out.resolve()
    out = destination / "release" if args.package else destination
    build(
        out,
        None if args.reuse_oi else args.oi.resolve(),
        args.ra_bin,
        args.mode_bin,
        args.target_os,
        args.target_arch,
    )
    if args.package:
        package(destination, args.reuse_oi, args.target_os)
