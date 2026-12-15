"""native-toolchain installs a pinned cross env outside /tmp and migrates old /tmp envs."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "native-toolchain"


def deb(work: Path, name: str, files: dict) -> Path:
    root = work / f"{name}-root"
    (root / "DEBIAN").mkdir(parents=True)
    (root / "DEBIAN" / "control").write_text(
        f"Package: {name}\nVersion: 1\nArchitecture: amd64\nMaintainer: t <t@t>\nDescription: t\n")
    # dpkg-deb rejects a control dir outside 0755..0775, which a umask of 077 gives.
    (root / "DEBIAN").chmod(0o755)
    (root / "DEBIAN" / "control").chmod(0o644)
    for rel, text in files.items():
        (root / rel).parent.mkdir(parents=True, exist_ok=True)
        (root / rel).write_text(text)
    out = work / f"{name}_1_amd64.deb"
    subprocess.run(["dpkg-deb", "--root-owner-group", "--build", str(root), str(out)],
                   check=True, capture_output=True)
    return out


def tree_digest(files: dict) -> str:
    # Mirrors tree_digest in native-toolchain: links, then file hashes, sorted bytewise.
    lines = ["l ./lib usr/lib", "l ./lib64 usr/lib64"]
    lines += [f"f {hashlib.sha256(t.encode()).hexdigest()}  ./{rel}" for rel, t in files.items()]
    return hashlib.sha256(("\n".join(sorted(lines)) + "\n").encode()).hexdigest()


def sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


class NativeToolchain(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.work = Path(self.tmp.name)
        files = {"usr/lib/x86_64-linux-gnu/libc.so.6": "libc", "usr/include/x.h": "int x;"}
        self.debs = [deb(self.work, "libc6", {k: v for k, v in files.items() if "libc" in k}),
                     deb(self.work, "xdev", {k: v for k, v in files.items() if "x.h" in k})]
        self.lock = self.work / "native-toolchain.lock"
        rows = "".join(f"sysroot {sha(d)} pool/main/{d.name}\n" for d in self.debs)
        self.lock.write_text("# test\nformat 1\ntarget x86_64-unknown-linux-gnu\nsuite noble\n"
                             "mirror http://127.0.0.1:9/ubuntu\nsnapshot http://127.0.0.1:9/snap\n"
                             f"tree {tree_digest(files)}\n" + rows)
        # An old /tmp env: debs with mangled names, an env.sh and a cargo target dir.
        self.legacy = self.work / "tmp" / "paseo-gpui-cross.abc"
        (self.legacy / "pkgs").mkdir(parents=True)
        for d in self.debs:
            (self.legacy / "pkgs" / d.name.replace("_1_", "_1%3a1_")).write_bytes(d.read_bytes())
        (self.legacy / "env.sh").write_text("# old\n")
        (self.legacy / "target" / "release").mkdir(parents=True)
        (self.legacy / "target" / "release" / "marker").write_text("warm")
        # Host tools and rustup stubs; dpkg-query reports the package as absent.
        stubs = self.work / "stubs"
        stubs.mkdir()
        for tool in ["clang-18", "clang++-18", "ld.lld-18", "llvm-ar-18", "llvm-ranlib-18"]:
            (stubs / tool).write_text("#!/bin/sh\n")
        (stubs / "rustup").write_text("#!/bin/sh\necho x86_64-unknown-linux-gnu\n")
        for stub in stubs.iterdir():
            stub.chmod(0o755)
        self.root = self.work / "opt" / "paseo-gpui-cross"
        self.cache = self.work / "cache"
        self.env = dict(os.environ, HOME=str(self.work / "home"), PASEO_CROSS_LOCK=str(self.lock),
                        PASEO_CROSS_ROOT=str(self.root), PASEO_CROSS_CACHE=str(self.cache),
                        PASEO_CROSS_LEGACY_GLOB=str(self.work / "tmp" / "paseo-gpui-cross.*"),
                        PASEO_CROSS_HOST_BIN=str(stubs), PATH=f"{stubs}:{os.environ['PATH']}")

    def tearDown(self):
        self.tmp.cleanup()

    def run_tool(self, *args):
        result = subprocess.run([SCRIPT, "--json", *args], env=self.env, capture_output=True, text=True)
        return result.returncode, json.loads(result.stdout)

    def test_migrate_offline_builds_persistent_env_and_keeps_the_old_one(self):
        before = sorted(p.relative_to(self.legacy) for p in self.legacy.rglob("*"))
        code, report = self.run_tool("migrate", "--offline")
        self.assertEqual(code, 0, report)
        self.assertTrue(report["changed"])
        env_dir = Path(report["dir"])
        self.assertEqual(env_dir.parent, self.root)
        self.assertEqual(os.readlink(self.root / "current"), env_dir.name)
        self.assertEqual((env_dir / "sysroot/usr/include/x.h").read_text(), "int x;")
        self.assertEqual(os.readlink(env_dir / "sysroot/lib"), "usr/lib")
        exported = subprocess.run(["bash", "-c", f'source "{report["env"]}"; echo "$CARGO_TARGET_DIR|$PKG_CONFIG_SYSROOT_DIR_x86_64_unknown_linux_gnu"'],
                                  env=self.env, capture_output=True, text=True, check=True).stdout.strip()
        self.assertEqual(exported, f"{report['cargo_target_dir']}|{env_dir}/sysroot")
        self.assertEqual((Path(report["cargo_target_dir"]) / "release/marker").read_text(), "warm")
        self.assertEqual(sorted(p.relative_to(self.legacy) for p in self.legacy.rglob("*")), before)
        self.assertEqual([l["covers_lock"] for l in report["legacy"]], [True])

        code, again = self.run_tool("install", "--offline")
        self.assertEqual((code, again["changed"]), (0, False))
        env_path = subprocess.run([SCRIPT, "env"], env=self.env, capture_output=True, text=True)
        self.assertEqual(env_path.stdout.strip(), report["env"])

    def test_status_is_read_only_and_points_to_migrate(self):
        code, report = self.run_tool("status")
        self.assertEqual((code, report["status"]), (1, "missing"))
        self.assertTrue(any(r.endswith("migrate") for r in report["recovery"]))
        self.assertFalse(self.root.exists())
        self.assertFalse(self.cache.exists())

    def test_tampered_old_deb_is_never_used(self):
        victim = next((self.legacy / "pkgs").glob("xdev*"))
        victim.write_bytes(victim.read_bytes() + b"tampered")
        code, report = self.run_tool("install", "--offline")
        self.assertEqual((code, report["status"]), (1, "error"))
        self.assertIn("no verified copy", " ".join(report["errors"]))
        self.assertEqual([p.name for p in self.root.iterdir() if not p.name.startswith(".lock")], [])

    def test_lock_change_gives_a_new_env_beside_the_old_one(self):
        self.assertEqual(self.run_tool("install", "--offline")[0], 0)
        first = subprocess.run([SCRIPT, "id"], env=self.env, capture_output=True, text=True).stdout.strip()
        self.lock.write_text(self.lock.read_text().replace("suite noble", "suite noble\nhost clang-18 1"))
        code, report = self.run_tool("install", "--offline")
        self.assertEqual(code, 0, report)
        self.assertNotEqual(report["id"], first)
        self.assertTrue((self.root / first / "env.sh").exists())
        self.assertEqual(os.readlink(self.root / "current"), report["id"])
        self.assertTrue(any("clang-18" in w for w in report["warnings"]))


if __name__ == "__main__":
    unittest.main()
