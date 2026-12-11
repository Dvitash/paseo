"""Branch cards in spark/verify: a branch with commits not in main shows on
the board from git alone, the user's answer on it sticks, and it leaves once
main holds its work.

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, whose main branch is `main`.
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


class BranchCards(unittest.TestCase):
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
        self.verify("start", "probe", "-t", "probe", cwd=self.main)

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, *args):
        subprocess.run(["git", "-C", self.main, *args], check=True, env=self.env, capture_output=True)

    def verify(self, *args, cwd=None):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=cwd or self.home, env=self.env,
                           capture_output=True, text=True, timeout=30)
        if r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def commit_on(self, branch, name):
        self.git("checkout", "-q", "-b", branch)
        with open(os.path.join(self.main, name), "w") as f:
            f.write(name)
        self.git("add", name)
        self.git("commit", "-q", "-m", f"add {name}")
        self.git("checkout", "-q", "main")

    def slices(self):
        board = json.loads(self.verify("--repo", "demo", "board", "--json").stdout)["boards"][0]
        return {s["id"]: s for s in board["slices"]}

    def test_unmerged_branch_shows_until_main_has_it(self):
        self.commit_on("feat", "a")
        card = self.slices()["feat"]
        self.assertEqual((card["status"], card["kind"], card["branch"]), ("ready", "branch", "feat"))
        self.assertIn("1 commit not in main", card["changes"][0])

        self.verify("--repo", "demo", "approve", "feat")
        self.assertEqual(self.slices()["feat"]["status"], "approved")
        self.assertEqual(json.loads(self.verify("--repo", "demo", "unmerged", "--json").stdout), [])

        self.git("merge", "-q", "--no-ff", "feat", "-m", "merge feat")
        self.assertEqual(self.slices()["feat"]["merged"], "auto")

    def test_squashed_branch_counts_as_merged(self):
        self.commit_on("feat", "a")
        self.git("merge", "-q", "--squash", "feat")
        self.git("commit", "-q", "-m", "squash feat")
        self.assertNotIn("feat", self.slices())

    def test_deleted_branch_card_leaves_after_feedback(self):
        self.commit_on("junk", "b")
        self.verify("--repo", "demo", "feedback", "junk", "delete it")
        self.assertEqual(self.slices()["junk"]["status"], "working")
        self.git("branch", "-q", "-D", "junk")
        self.assertNotIn("junk", self.slices())

    def test_collaborator_origin_branch_stays_off(self):
        self.git("config", "user.email", "t@t")
        self.commit_on("mine", "m")
        self.git("-c", "user.email=other@x", "commit", "-q", "--allow-empty", "-m", "theirs",
                 "--author", "other <other@x>")
        self.git("update-ref", "refs/remotes/origin/theirs", "HEAD")
        self.git("reset", "-q", "--hard", "HEAD~1")
        self.git("update-ref", "refs/remotes/origin/mine", "mine")
        self.git("branch", "-q", "-D", "mine")
        cards = self.slices()
        self.assertIn("mine", cards)
        self.assertNotIn("theirs", cards)

    def test_dropped_branch_card_stays_away_until_its_branch_moves(self):
        self.commit_on("old", "a")
        self.assertIn("old", self.slices())
        self.assertIn("hidden", self.verify("--repo", "demo", "drop", "old").stdout)
        self.assertNotIn("old", self.slices())
        self.assertEqual(json.loads(self.verify("--repo", "demo", "unmerged", "--json").stdout), [])
        self.git("rev-parse", "--verify", "-q", "old")  # the branch itself is untouched
        self.git("checkout", "-q", "old")
        self.git("commit", "-q", "--allow-empty", "-m", "more")
        self.git("checkout", "-q", "main")
        self.assertIn("old", self.slices())

    def test_dropped_unpushed_commits_card_stays_away_until_main_moves(self):
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        self.git("commit", "-q", "--allow-empty", "-m", "straight to main")
        card = next(c for c in self.slices().values() if c.get("kind") == "unpushed")
        self.verify("--repo", "demo", "drop", card["id"])
        self.assertEqual([c for c in self.slices().values() if c.get("kind") == "unpushed"], [])
        self.git("commit", "-q", "--allow-empty", "-m", "more")
        self.assertEqual(len([c for c in self.slices().values() if c.get("kind") == "unpushed"]), 1)

    def worktree(self, name):
        path = os.path.join(self.home, "worktrees", "demo", name)
        self.git("worktree", "add", "-q", "-b", name, path)
        self.verify("start", name, "-t", name, cwd=path)
        return path

    def commit_in(self, path):
        subprocess.run(["git", "-C", path, "commit", "-q", "--allow-empty", "-m", "more"],
                       check=True, env=self.env, capture_output=True)

    def test_dropped_slice_stays_away_while_its_worktree_is_on_disk(self):
        path = self.worktree("feat")
        self.assertIn("feat", self.slices())
        self.verify("--repo", "demo", "drop", "feat")
        self.assertNotIn("feat", self.slices())
        self.commit_in(path)
        self.assertIn("feat", self.slices())

    def test_dropped_slice_with_unmerged_commits_stays_away_until_its_branch_moves(self):
        path = self.worktree("feat")
        self.commit_in(path)
        self.verify("--repo", "demo", "drop", "feat")
        self.assertNotIn("feat", self.slices())
        self.assertEqual(json.loads(self.verify("--repo", "demo", "unmerged", "--json").stdout), [])
        self.commit_in(path)
        self.assertIn("feat", self.slices())


if __name__ == "__main__":
    unittest.main()
