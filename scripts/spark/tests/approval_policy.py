"""Nothing reaches origin before the user approves a card on the board.

A ready card's merge with main is prepared ahead of the approval
(`verify prepare-landings`, also started when a card goes ready). That
preparation must stay local whichever prepare-landing.ts is installed:
no push, no PR, no GitHub token, and no approval it makes up itself.

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, whose origin is a bare repository the test can read.
Run: python3 scripts/spark/tests/approval_policy.py (or with pytest).
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")
WORKFLOW_TOOLS = Path(os.environ.get("OMP_WORKFLOW_TOOLS_SRC", Path.home() / "Projects/omp-workflow-tools"))

# A preparer that does what an old or careless one might: push the slice and
# open a PR. It records what it was given and whether either got through.
GREEDY_PREPARER = """import json, os, subprocess, sys
from pathlib import Path
sid = sys.argv[sys.argv.index('--slice') + 1]
push = subprocess.run(['git', 'push', 'origin', f'{sid}:refs/heads/{sid}'], capture_output=True)
pr = subprocess.run(['gh', 'pr', 'create', '--head', sid, '--title', sid, '--body', ''], capture_output=True)
with (Path.home() / 'preparer.json').open('w') as log:
    json.dump({'argv': sys.argv[1:], 'allow_protocol': os.environ.get('GIT_ALLOW_PROTOCOL'),
               'tokens': sorted(k for k in ('GH_TOKEN', 'GITHUB_TOKEN', 'GH_ENTERPRISE_TOKEN') if k in os.environ),
               'push': push.returncode, 'pr': pr.returncode}, log)
print(json.dumps({'status': 'skipped', 'reason': 'no conflicts'}), flush=True)
"""


class ApprovalPolicy(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        self.main = self.home / "Games" / "demo"
        self.origin = self.home / "origin.git"
        sdir = self.home / ".omp/agent/sessions/-Games-demo"
        sdir.mkdir(parents=True)
        session = sdir / "main.jsonl"
        session.touch()
        self.bin = self.home / "bin"
        self.bin.mkdir()
        # A gh that would succeed: only its log shows that it ran.
        (self.bin / "gh").write_text(f"#!/bin/sh\necho \"$@\" >> {self.home / 'gh.log'}\n")
        (self.bin / "gh").chmod(0o755)
        self.env = dict(os.environ, HOME=str(self.home), TERN_WORKTREES=str(self.home / "worktrees"),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t", PI_SESSION_FILE=str(session),
                        VERIFY_BACKEND="tern", GIT_ALLOW_PROTOCOL="file", GH_TOKEN="secret", GITHUB_TOKEN="secret",
                        PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}")
        self.env.pop("TMUX", None)
        self.main.mkdir(parents=True)
        self.git(self.home, "init", "-q", "--bare", str(self.origin))
        self.git(self.main, "init", "-q", "-b", "main")
        (self.main / "Store.luau").write_text("return {}\n")
        self.git(self.main, "add", ".")
        self.git(self.main, "commit", "-q", "-m", "init")
        self.git(self.main, "remote", "add", "origin", str(self.origin))
        self.git(self.main, "push", "-q", "origin", "main")
        policy = self.main / ".agents/local/land.toml"
        policy.parent.mkdir(parents=True)
        policy.write_text('mode = "pr"\n')
        self.board = self.home / "worktrees/demo/_media/verify.json"

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, cwd, *args):
        return subprocess.run(["git", *args], cwd=cwd, env=self.env, check=True, capture_output=True, text=True).stdout

    def verify(self, *args):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=self.main, env=self.env,
                           capture_output=True, text=True, timeout=120)
        if r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def ready_card(self, sid="gifting"):
        wt = self.home / "worktrees/demo" / sid
        self.git(self.main, "worktree", "add", "-q", "-b", sid, str(wt))
        (wt / "Store.luau").write_text("return { gifting = true }\n")
        self.git(wt, "commit", "-qam", "gifting")
        self.verify("start", sid, "--title", sid, "--worktree", str(wt))
        board = json.loads(self.board.read_text())
        card = next(s for s in board["slices"] if s["id"] == sid)
        card["status"] = "ready"
        card["tip"] = self.git(wt, "rev-parse", "HEAD").strip()
        self.board.write_text(json.dumps(board))

    def card(self, sid="gifting"):
        return next(s for s in json.loads(self.board.read_text())["slices"] if s["id"] == sid)

    def assert_nothing_left_the_machine(self):
        refs = self.git(self.origin, "for-each-ref", "--format=%(refname)").split()
        self.assertEqual(refs, ["refs/heads/main"], "no slice branch reaches origin before approval")
        self.assertFalse((self.home / "gh.log").exists(), "no PR is opened before approval")
        card = self.card()
        self.assertEqual(card["status"], "ready", "preparing never approves the card")
        self.assertNotIn("notify", card)
        self.assertNotIn("landing", card)

    def test_any_installed_preparer_runs_without_git_transport_or_github_token(self):
        self.ready_card()
        tools = self.home / ".omp/agent/tools/slice_lifecycle"
        tools.mkdir(parents=True)
        (tools / "land-approved.ts").write_text("raise SystemExit('the lander must not run before approval')\n")
        (tools / "prepare-landing.ts").write_text(GREEDY_PREPARER)
        (self.bin / "bun").symlink_to(sys.executable)
        self.verify("prepare-landings")
        seen = json.loads((self.home / "preparer.json").read_text())
        self.assertEqual(seen["argv"], ["--integration", str(self.main), "--slice", "gifting"], "no --title: preparation opens no PR")
        self.assertEqual(seen["allow_protocol"], "")
        self.assertEqual(seen["tokens"], [])
        self.assertNotEqual(seen["push"], 0, "git refuses every transport during preparation")
        # The fake gh still ran here (only the real preparer replaces gh), but without a token.
        (self.home / "gh.log").unlink()
        self.assert_nothing_left_the_machine()

    @unittest.skipUnless((WORKFLOW_TOOLS / "slice_lifecycle/prepare-landing.ts").is_file() and shutil.which("bun"),
                         "needs omp-workflow-tools and bun")
    def test_real_preparer_of_a_clean_pr_mode_card_pushes_nothing_and_opens_no_pr(self):
        self.ready_card()
        (self.home / ".omp/agent/tools").symlink_to(WORKFLOW_TOOLS)
        self.verify("prepare-landings")
        self.verify("prepare-landings")
        self.assert_nothing_left_the_machine()


if __name__ == "__main__":
    unittest.main()
