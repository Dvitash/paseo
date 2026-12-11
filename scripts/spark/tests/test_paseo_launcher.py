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
