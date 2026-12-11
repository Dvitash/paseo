"""Approvals that never land and branches whose content already did, in
spark/verify: `verify stuck`, the board's stuck flag, and branches that
merging into main would not change.

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, whose main branch is `main`.
"""

import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.env = dict(os.environ, HOME=self.home, TERN_WORKTREES=os.path.join(self.home, "worktrees"),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        self.env.pop("PI_SESSION_FILE", None)
        self.main = os.path.join(self.home, "Games", "demo")
        os.makedirs(self.main)
        self.git("init", "-q", "-b", "main")
        self.git("commit", "-q", "--allow-empty", "-m", "init")
        self.board_file = Path(self.home, "worktrees", "demo", "_media", "verify.json")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, *args):
        return subprocess.run(["git", "-C", self.main, *args], check=True, env=self.env,
                              capture_output=True, text=True).stdout.strip()

    def verify(self, *args, cwd=None):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=cwd or self.home, env=self.env,
                           capture_output=True, text=True, timeout=60)
        if r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r.stdout

    def commit(self, name, text=None, branch=None, new=False):
        if branch:
            self.git("checkout", "-q", *(["-b"] if new else []), branch)
        with open(os.path.join(self.main, name), "w") as f:
            f.write(text or name)
        self.git("add", name)
        self.git("commit", "-q", "-m", f"add {name}")
        if branch:
            self.git("checkout", "-q", "main")

    def slices(self):
        board = json.loads(self.verify("--repo", "demo", "board", "--json"))["boards"][0]
        return {s["id"]: s for s in board["slices"]}


class StuckApprovals(Base):
    def setUp(self):
        super().setUp()
        base = self.git("rev-parse", "HEAD")
        self.commit("a", branch="feat", new=True)
        self.verify("start", "feat", "-t", "Bigger jumps", cwd=self.main)
        self.verify("--repo", "demo", "approve", "feat")
        # A retired slice: its branch has a commit main lacks, no worktree.
        self.edit(branch="feat", base=base)

    def edit(self, approved_min=None, **fields):
        board = json.loads(self.board_file.read_text())
        s = board["slices"][0]
        s.update(fields)
        if approved_min is not None:
            at = (datetime.now(timezone.utc) - timedelta(minutes=approved_min)).isoformat(timespec="seconds")
            s["history"][-1]["at"] = at
        self.board_file.write_text(json.dumps(board))

    def stuck(self, *args):
        return json.loads(self.verify("--repo", "demo", "stuck", "--json", *args))

    def test_approved_eleven_minutes_ago_and_not_in_main_is_stuck(self):
        self.edit(approved_min=11)
        [entry] = self.stuck()
        self.assertEqual(set(entry), {"id", "title", "branch", "approved_ago", "landing"})
        self.assertEqual((entry["id"], entry["title"], entry["branch"], entry["landing"]),
                         ("feat", "Bigger jumps", "feat", None))
        self.assertGreaterEqual(entry["approved_ago"], 660)
        self.assertLess(entry["approved_ago"], 720)
        card = self.slices()["feat"]
        self.assertTrue(card["stuck"])
        self.assertGreaterEqual(card["stuck_for"], 660)
        text = self.verify("--repo", "demo", "list")
        self.assertIn("1 approved but not landed", text)
        self.assertIn("STUCK 11m: approved, not landed", text)
        self.assertIn("feat: approved 11m ago, not landed", self.verify("--repo", "demo", "stuck"))

    def test_approved_five_minutes_ago_is_not_stuck_yet(self):
        self.edit(approved_min=5)
        self.assertEqual(self.stuck(), [])
        self.assertNotIn("stuck", self.slices()["feat"])
        self.assertEqual([e["id"] for e in self.stuck("--min-age", "60")], ["feat"])

    def test_merged_is_not_stuck(self):
        self.edit(approved_min=11)
        self.git("merge", "-q", "--no-ff", "feat", "-m", "merge feat")
        self.assertEqual(self.stuck(), [])
        self.assertEqual(self.slices()["feat"]["merged"], "auto")

    def test_recorded_merge_is_not_stuck(self):
        self.edit(approved_min=11, merged="PR #7")
        self.assertEqual(self.stuck(), [])

    def test_landing_in_progress_is_not_stuck_until_it_goes_quiet(self):
        self.edit(approved_min=40, landing={"state": "landing", "at": int(time.time()) - 180})
        self.assertEqual(self.stuck(), [])
        self.assertNotIn("stuck", self.slices()["feat"])
        self.edit(landing={"state": "landing", "at": int(time.time()) - 30 * 60})
        self.assertEqual([e["id"] for e in self.stuck()], ["feat"])

    def test_lander_that_gave_up_is_stuck_with_its_reason(self):
        self.edit(approved_min=15, landing={"state": "needs-agent", "at": int(time.time()), "reason": "merge conflicts"})
        [entry] = self.stuck()
        self.assertEqual(entry["landing"]["reason"], "merge conflicts")
        self.assertIn("STUCK 15m: approved, not landed (landing needs-agent: merge conflicts)",
                      self.verify("--repo", "demo", "list"))


class UnpushedApprovals(Base):
    """A commit made straight on main and approved from its unpushed-commits
    card: no branch, no owner, so nothing lands it but a push."""

    def setUp(self):
        super().setUp()
        self.verify("init", "--cwd", self.main)
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        self.commit("fix")
        self.id = f"unpushed-main-{self.git('rev-parse', '--short=7', 'HEAD')}"
        self.verify("--repo", "demo", "approve", self.id)
        board = json.loads(self.board_file.read_text())
        s = next(s for s in board["slices"] if s["id"] == self.id)
        s["history"][-1]["at"] = (datetime.now(timezone.utc) - timedelta(minutes=11)).isoformat(timespec="seconds")
        self.board_file.write_text(json.dumps(board))

    def stuck(self):
        return [e["id"] for e in json.loads(self.verify("--repo", "demo", "stuck", "--json"))]

    def test_approved_and_still_unpushed_is_stuck(self):
        self.assertEqual(self.stuck(), [self.id])
        card = self.slices()[self.id]
        self.assertTrue(card["stuck"])
        self.assertIsNone(card["merged"])

    def test_rebased_push_lands_it_while_local_main_still_has_the_old_commit(self):
        fix = self.git("rev-parse", "HEAD")
        self.git("checkout", "-q", "--detach", "HEAD~1")
        self.commit("other")
        self.git("cherry-pick", fix)
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        self.git("checkout", "-q", "main")
        self.assertEqual(self.stuck(), [])
        card = self.slices()[self.id]
        self.assertEqual(card["merged"], "auto")
        self.assertNotIn("stuck", card)


class ContentLanded(Base):
    """test-int merges feat-a and feat-b, then fixes them up; main takes both
    through merges of their own and the fix inside a bigger commit, so `git
    cherry` still sees the fix as missing."""

    def setUp(self):
        super().setUp()
        self.verify("start", "probe", "-t", "probe", cwd=self.main)
        self.commit("a", branch="feat-a", new=True)
        self.commit("b", branch="feat-b", new=True)
        self.git("checkout", "-q", "-b", "test-int")
        self.git("merge", "-q", "--no-ff", "feat-a", "-m", "Merge feat-a into test-int")
        self.git("merge", "-q", "--no-ff", "feat-b", "-m", "Merge feat-b into test-int")
        self.commit("fix", "fixed")
        self.git("checkout", "-q", "main")
        self.git("merge", "-q", "--no-ff", "feat-a", "-m", "Merge feat-a")
        self.commit("other")
        self.git("merge", "-q", "--no-ff", "feat-b", "-m", "Merge feat-b")
        with open(os.path.join(self.main, "fix"), "w") as f:
            f.write("fixed")
        self.git("add", "fix")
        self.commit("more")  # stages fix too: one commit, a different patch
        self.assertIn("+", self.git("cherry", "main", "test-int"))

    def unmerged(self):
        return {c["id"] for c in json.loads(self.verify("--repo", "demo", "unmerged", "--json"))}

    def test_branch_whose_content_is_all_in_main_has_landed(self):
        self.assertNotIn("test-int", self.unmerged())
        self.assertNotIn("test-int", self.slices())

    def test_branch_with_a_change_main_lacks_has_not(self):
        self.commit("unique", branch="test-int")
        self.assertIn("test-int", self.unmerged())

    def test_unregistered_worktree_whose_content_is_in_main_reads_merged(self):
        wt = os.path.join(self.home, "worktrees", "demo", "test-int")
        self.git("worktree", "add", "-q", wt, "test-int")
        card = self.slices()["test-int"]
        self.assertEqual((card["status"], card["merged"]), ("approved", "auto"))
        with open(os.path.join(wt, "unique"), "w") as f:
            f.write("unique")
        subprocess.run(["git", "-C", wt, "add", "unique"], check=True, env=self.env)
        subprocess.run(["git", "-C", wt, "commit", "-q", "-m", "unique"], check=True, env=self.env)
        self.assertEqual(self.slices()["test-int"]["status"], "working")


if __name__ == "__main__":
    unittest.main()
