"""Verify wording without a checkout, real board or renderer."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

VERIFY = Path(__file__).resolve().parents[1] / "verify"


class CardPreflight(unittest.TestCase):
    def preflight(self, *words):
        with tempfile.TemporaryDirectory() as home:
            trees = Path(home) / "worktrees"
            result = subprocess.run([sys.executable, VERIFY, "preflight", *words], cwd=home,
                                    env=dict(os.environ, HOME=home, TERN_WORKTREES=str(trees)),
                                    capture_output=True, text=True, timeout=5)
            self.assertFalse(trees.exists())
            return result

    def test_collects_all_offending_lines_and_counts(self):
        result = self.preflight("-c", "A bigger shop", "-c", "Edit shop.lua", "-c", "Run git status",
                                "--test", "Try " + "a" * 157, "--check=--slow", "--check", "Look at _media",
                                *[arg for i in range(4) for arg in ("--check", f"Check item {i}")])
        self.assertEqual(result.returncode, 1)
        for problem in ("line 2: --change must be plain words", "line 3: --change must be plain words",
                        "--test is 161 characters", "line 1: --check must be plain words",
                        "line 2: --check must be plain words", "at most 5 --check"):
            self.assertIn(problem, result.stderr)

    def test_whitespace_and_required_lines_match_ready(self):
        result = self.preflight("-c", "  ", "--test", "  ", "--check", "See ~/docs")
        self.assertEqual(result.returncode, 1)
        self.assertIn("at least one --change and a --test", result.stderr)
        self.assertIn("--check must be plain words", result.stderr)
        result = self.preflight("-c", "a" * 159 + "   b", "--test", "Jump")
        self.assertIn("--change is 161 characters", result.stderr)
        result = self.preflight("-c", "a" * 158 + "   b", "--test", "Jump", "--check", "The coins glow")
        self.assertEqual(result.returncode, 0, result.stderr)
