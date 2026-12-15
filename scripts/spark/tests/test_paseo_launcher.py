import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class Launcher(unittest.TestCase):
    def test_resume_uses_local_helpers_and_preserves_session(self):
        root = Path(__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as home:
            omp = Path(home) / "omp"
            omp.write_text('#!/bin/bash\nprintf "%s\\n" "$@"\n')
            omp.chmod(0o755)
            old = Path(home) / "Projects" / "old" / "spark"
            args = ["--config", str(old / "quiet.yml"), "-e", str(old / "verify-hub.ts"),
                    "--append-system-prompt", str(old / "hub-prompt.md"), "--session-dir", "/tmp/session dir"]
            env = dict(os.environ, HOME=home, PATH=home + ":" + os.environ["PATH"],
                       VERIFY_OMP_ARGS="\n".join(args), VERIFY_OMP_FRESH_ARGS="--continue")
            result = subprocess.check_output([root / "paseo-omp", "--session", "existing"], env=env, text=True)
            self.assertEqual(result.splitlines(), [a.replace(str(old), str(root)) for a in args] +
                             ["--session", "existing"])

    def run_in(self, home, cwd, *args):
        """The working directory the fake omp started in, for a launch from `cwd`."""
        root = Path(__file__).resolve().parents[1]
        omp = Path(home) / "omp"
        omp.write_text('#!/bin/bash\npwd -P\n')
        omp.chmod(0o755)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("VERIFY_OMP_", "AGENT_", "PASEO_OMP_"))}
        env.update(HOME=home, PATH=home + ":" + os.environ["PATH"], AGENT_SCRATCH_ROOT=str(Path(home) / "scratch"))
        return subprocess.check_output([root / "paseo-omp", *args], cwd=cwd, env=env, text=True).strip()

    def test_tmp_chats_start_in_the_neutral_workspace(self):
        with tempfile.TemporaryDirectory() as home:
            home = str(Path(home).resolve())
            workspace = str(Path(home) / "scratch" / "workspace")
            self.assertEqual(self.run_in(home, "/tmp", "--model", "x"), workspace)
            self.assertEqual(self.run_in(home, "/tmp", "--no-session"), workspace)
            # Projects stay where they are; --continue keeps /tmp's own latest session.
            self.assertEqual(self.run_in(home, home), home)
            self.assertEqual(self.run_in(home, "/tmp", "--continue"), str(Path("/tmp").resolve()))

    def test_resumed_tmp_session_moves_only_when_it_was_made_in_the_workspace(self):
        with tempfile.TemporaryDirectory() as home:
            home = str(Path(home).resolve())
            workspace = str(Path(home) / "scratch" / "workspace")
            made_there = Path(home) / "ws.jsonl"
            made_there.write_text('{"type":"title","title":"t"}\n{"type":"session","version":3,"id":"a","cwd":"%s"}\n' % workspace)
            made_in_tmp = Path(home) / "tmp.jsonl"
            made_in_tmp.write_text('{"type":"session","version":3,"id":"b","cwd":"/tmp"}\n')
            self.assertEqual(self.run_in(home, "/tmp", "--session", str(made_there)), workspace)
            self.assertEqual(self.run_in(home, "/tmp", f"--session={made_in_tmp}"), str(Path("/tmp").resolve()))
            self.assertEqual(self.run_in(home, "/tmp", "--session", str(Path(home) / "missing.jsonl")), str(Path("/tmp").resolve()))
