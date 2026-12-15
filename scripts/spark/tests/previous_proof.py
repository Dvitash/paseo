"""The proof a user sent back, kept for the card's next review (spark/verify).

`feedback` on a Ready card copies its shots and clips before anything can
replace them, with its words, the feedback and the checks that had passed.
More feedback before the next Ready only adds notes; a resubmission keeps the
copy; the next send-back replaces it; approval drops it. The Ready view lists
the checks of the submitted revision only, and marks those that passed on the
sent-back version too.

Run: python3 scripts/spark/tests/previous_proof.py
Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, and one slice worktree, ~/worktrees/demo/menu.
"""

import importlib.machinery
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")
CARD = ("-c", "The shop shows prices in coins", "--test", "Open the shop", "--no-stories")


def load_verify():
    loader = importlib.machinery.SourceFileLoader("spark_verify_previous", VERIFY)
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


class PreviousProof(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.env = dict(os.environ, HOME=self.home, TERN_WORKTREES=os.path.join(self.home, "worktrees"),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        for key in ("PI_SESSION_FILE", "VERIFY_HUB", "PASEO_AGENT_ID"):
            self.env.pop(key, None)
        self.main = os.path.join(self.home, "Games", "demo")
        os.makedirs(self.main)
        self.git(self.main, "init", "-q", "-b", "main")
        self.git(self.main, "commit", "-q", "--allow-empty", "-m", "init")
        self.wt = os.path.join(self.home, "worktrees", "demo", "menu")
        self.git(self.main, "worktree", "add", "-q", "-b", "menu", self.wt)
        self.media = Path(self.home, "worktrees", "demo", "_media")
        self.shot = Path(self.home, "shop.png")
        self.verify("start", "-t", "Shop")
        self.commit("return 1\n")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, cwd, *args):
        subprocess.run(["git", "-C", cwd, *args], check=True, env=self.env, capture_output=True)

    def verify(self, *args):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=self.wt, env=self.env,
                           capture_output=True, text=True, timeout=60)
        if r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def commit(self, body):
        Path(self.wt, "src", "server").mkdir(parents=True, exist_ok=True)
        Path(self.wt, "src", "server", "Shop.luau").write_text(body)
        self.git(self.wt, "add", "-A")
        self.git(self.wt, "commit", "-q", "-m", "change")

    def paint(self, color):
        from PIL import Image
        Image.new("RGB", (64, 40), color).save(self.shot)

    def ready(self, color):
        self.paint(color)
        self.verify("ready", *CARD, "--shot", str(self.shot))

    def card(self):
        return json.loads((self.media / "verify.json").read_text())["slices"][0]

    def test_feedback_keeps_a_copy_that_a_retake_at_the_same_path_cannot_change(self):
        self.ready((200, 0, 0))
        before = self.shot.read_bytes()
        self.verify("feedback", "menu", "Move the price tag up")
        prev = self.card()["previous"]
        self.assertEqual(prev["feedback"], "Move the price tag up")
        self.assertEqual(prev["changes"], ["The shop shows prices in coins"])
        self.assertEqual(len(prev["shots"]), 1)
        kept = Path(prev["shots"][0])
        self.assertNotEqual(kept, self.shot)
        self.paint((0, 0, 200))  # the worker retakes the shot at the same path
        self.assertNotEqual(self.shot.read_bytes(), before)
        self.assertEqual(kept.read_bytes(), before)

    def test_feedback_before_the_next_ready_adds_notes_and_keeps_the_reviewed_proof(self):
        self.ready((200, 0, 0))
        self.verify("feedback", "menu", "Move the price tag up")
        first = self.card()["previous"]
        self.paint((0, 200, 0))
        self.verify("feedback", "menu", "Also make it gold")
        prev = self.card()["previous"]
        self.assertEqual(prev["feedback"], "Move the price tag up\n\nAlso make it gold")
        self.assertEqual((prev["shots"], prev["at"], prev["tip"]), (first["shots"], first["at"], first["tip"]))

    def test_resubmission_keeps_the_copy_and_the_next_send_back_replaces_it(self):
        self.ready((200, 0, 0))
        self.verify("feedback", "menu", "Move the price tag up")
        first = self.card()["previous"]
        self.commit("return 2\n")
        self.ready((0, 200, 0))
        self.assertEqual(self.card()["previous"], first, "a Ready is not a review: it must not move the copy")
        self.verify("feedback", "menu", "Now too high")
        second = self.card()["previous"]
        self.assertEqual(second["feedback"], "Now too high")
        self.assertNotEqual(second["tip"], first["tip"])
        self.assertTrue(Path(second["shots"][0]).is_file())
        self.assertFalse(Path(first["shots"][0]).exists(), "only the newest review's copies are kept")

    def test_approval_drops_the_copy(self):
        self.ready((200, 0, 0))
        self.verify("feedback", "menu", "Move the price tag up")
        kept = Path(self.card()["previous"]["shots"][0])
        self.ready((0, 200, 0))
        self.verify("approve", "menu")
        self.assertNotIn("previous", self.card())
        self.assertFalse(kept.exists())

    def test_feedback_on_a_card_never_reviewed_keeps_nothing(self):
        self.verify("feedback", "menu", "Start with the shop")
        self.assertNotIn("previous", self.card())


class ReviewView(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.saved = {k: os.environ.get(k) for k in ("HOME", "TERN_WORKTREES")}
        os.environ["HOME"] = self.tmp.name
        os.environ["TERN_WORKTREES"] = os.path.join(self.tmp.name, "worktrees")
        self.v = load_verify()

    def tearDown(self):
        for k, val in self.saved.items():
            if val is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = val
        self.tmp.cleanup()

    def test_checks_are_bound_to_the_submitted_tip_and_marked_when_they_passed_again(self):
        s = {"id": "menu", "tip": "new"}
        self.v.record_check(s, ["lune", "run", "tests"], "old", True)
        self.v.record_check(s, ["check", "--changed"], "old", True)
        self.v.record_check(s, ["lune", "run", "tests"], "new", True)
        self.v.record_check(s, ["stylua", "--check", "src"], "new", False)
        s["previous"] = {"at": self.v.now_iso(), "feedback": "Too slow", "tip": "old",
                         "checks": [{"label": "lune run tests", "ok": True}, {"label": "check --changed", "ok": True}],
                         "shots": [], "videos": [], "changes": ["Faster"], "test": "Open it"}
        view = self.v.review_view("demo", s)
        self.assertEqual(view["checks"], [{"label": "lune run tests", "ok": True, "again": True},
                                          {"label": "stylua --check src", "ok": False, "again": False}],
                         "a check that ran only on the sent-back tip is stale and not shown")
        self.assertEqual((view["passed"], view["total"]), (1, 2))
        self.assertEqual(view["feedback"], "Too slow")
        self.assertFalse(view["unchanged"])

    def test_a_rerun_replaces_the_earlier_result_of_the_same_check(self):
        s = {"id": "menu", "tip": "t"}
        self.v.record_check(s, ["lune", "run", "tests"], "t", False)
        self.v.record_check(s, ["lune", "run", "tests"], "t", True)
        self.assertEqual(self.v.checks_on(s, "t"), [{"label": "lune run tests", "ok": True}])

    def test_resubmitting_the_sent_back_revision_is_flagged_and_names_pair_with_retakes(self):
        s = {"id": "menu", "tip": "same",
             "previous": {"at": self.v.now_iso(), "feedback": "x", "tip": "same", "checks": [],
                          "shots": ["/nowhere/previous/1/shot0-shop-menu.png"], "videos": []}}
        view = self.v.review_view("demo", s)
        self.assertTrue(view["unchanged"])
        self.assertEqual(view["previous"]["shots"][0]["name"], "shop-menu.png")

    def test_a_card_with_no_checks_and_no_send_back_has_no_review(self):
        self.assertIsNone(self.v.review_view("demo", {"id": "menu", "tip": "t"}))


if __name__ == "__main__":
    unittest.main()
