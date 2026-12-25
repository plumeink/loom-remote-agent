import importlib.util
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "build_release.py"
SPEC = importlib.util.spec_from_file_location("build_release", SCRIPT)
build_release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(build_release)


class BuildReleaseTests(unittest.TestCase):
    def test_binary_names_follow_target_platform(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "source"
            source.write_bytes(b"binary")
            for target, name in (
                ("linux", "loom-harness"),
                ("windows", "loom-harness.exe"),
            ):
                out = root / target
                build_release.build(out, None, source, target_os=target)
                self.assertEqual((out / name).read_bytes(), b"binary")
                other = "loom-harness.exe" if target == "linux" else "loom-harness"
                self.assertFalse((out / other).exists())

    def test_cross_target_requires_target_rust_binaries(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "source"
            source.write_bytes(b"binary")
            target_os = "windows" if build_release.HOST_OS != "windows" else "linux"
            target_arch = (
                "arm64" if build_release.HOST_ARCH != "arm64" else "amd64"
            )
            out = root / "release"
            with self.assertRaisesRegex(RuntimeError, "--ra-bin"):
                build_release.build(out, None, target_os=target_os, target_arch=target_arch)
            self.assertFalse(out.exists())
            with self.assertRaisesRegex(RuntimeError, "--mode-bin"):
                build_release.build(
                    out,
                    root,
                    source,
                    target_os=target_os,
                    target_arch=target_arch,
                )
            self.assertFalse(out.exists())

    def test_linux_package_is_independent_of_build_host(self):
        with tempfile.TemporaryDirectory() as temporary:
            destination = Path(temporary)
            build_release.package(destination, False, "linux")
            for name in (
                "compose.yaml",
                "compose.reuse.yaml",
                "deploy/Dockerfile.bin",
                "deploy/Dockerfile.bin.dockerignore",
                "scripts/deploy.py",
                "deploy/README.md",
            ):
                self.assertTrue((destination / name).is_file(), name)
            compose = (destination / "compose.yaml").read_text(encoding="utf8")
            self.assertIn("context: .", compose)
            self.assertIn("dockerfile: deploy/Dockerfile.bin", compose)

    def test_non_linux_package_omits_linux_launchers(self):
        with tempfile.TemporaryDirectory() as temporary:
            destination = Path(temporary)
            build_release.package(destination, False, "windows")
            self.assertFalse((destination / "compose.yaml").exists())
            self.assertFalse((destination / "deploy/Dockerfile.bin").exists())
            self.assertTrue((destination / "scripts/deploy.py").is_file())


if __name__ == "__main__":
    unittest.main()
