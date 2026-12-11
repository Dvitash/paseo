"""Pick cards in spark/verify: `pick` posts a question with 2 to 8 options on
the slice's card (status asking, under Needs you), `pick-answer` stores the
user's answer, puts the card back to working and queues the answer for the
owner session as a board message (`notify-claim` kind message).

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, one slice worktree, ~/worktrees/demo/thumbs, and an omp main
session transcript that commands run under (PI_SESSION_FILE).
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


class Pick(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        self.env = dict(os.environ, HOME=str(self.home), TERN_WORKTREES=str(self.home / "worktrees"),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        for k in ("PI_SESSION_FILE", "TMUX", "TERN_PANE"):
            self.env.pop(k, None)
        self.main = self.home / "Games" / "demo"
        self.main.mkdir(parents=True)
        self.git(self.main, "init", "-q", "-b", "main")
        self.git(self.main, "commit", "-q", "--allow-empty", "-m", "init")
        self.wt = self.home / "worktrees" / "demo" / "thumbs"
        self.git(self.main, "worktree", "add", "-q", "-b", "thumbs", str(self.wt))
        self.media = self.home / "worktrees" / "demo" / "_media"
        sdir = self.home / ".omp" / "agent" / "sessions" / "-Games-demo"
        sdir.mkdir(parents=True)
        self.session = sdir / "2026-11-30T10-00-00-000Z_main.jsonl"
        self.session.write_text(json.dumps({"type": "session", "timestamp": "2026-11-30T10:00:00Z", "cwd": str(self.main)}) + "\n")
        from PIL import Image
        for name, color in (("a", (200, 40, 40)), ("b", (40, 200, 40)), ("c", (40, 40, 200))):
            Image.new("RGB", (64, 36), color).save(self.wt / f"{name}.png")
        self.verify("start", "-t", "Thumbnail")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, cwd, *args):
        subprocess.run(["git", "-C", str(cwd), *args], check=True, env=self.env, capture_output=True)

    def verify(self, *args, check=True, session=True):
        env = dict(self.env, PI_SESSION_FILE=str(self.session)) if session else self.env
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=self.wt, env=env, capture_output=True, text=True, timeout=60)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def refused(self, *args) -> str:
        r = self.verify(*args, check=False)
        self.assertNotEqual(r.returncode, 0, f"verify {' '.join(args)} should fail")
        return r.stderr

    def card(self) -> dict:
        return json.loads((self.media / "verify.json").read_text())["slices"][0]

    def view(self) -> dict:
        return json.loads(self.verify("board", "--json").stdout)["boards"][0]["slices"][0]

    def post(self, *extra):
        return self.verify("pick", "--ask", "Which thumbnail?", "--option", "A=a.png", "--option", "B=b.png",
                           "--option", "C=c.png", "--option-note", "B=warmer palette", *extra)

    def answer(self, *args, check=True):
        return self.verify("pick-answer", "--repo", "demo", "--json", "thumbs", *args, check=check, session=False)

    def test_post_shows_the_question_in_order(self):
        self.post()
        s = self.card()
        self.assertEqual(s["status"], "asking")
        self.assertEqual(s["session"], str(self.session), "the agent that asks owns the answer")
        v = self.view()
        self.assertEqual(v["status"], "asking")
        pick = v["pick"]
        self.assertEqual((pick["ask"], pick["multi"]), ("Which thumbnail?", False))
        self.assertEqual([(o["id"], o["label"], o["caption"]) for o in pick["options"]],
                         [("A", "A", None), ("B", "B", "warmer palette"), ("C", "C", None)])
        for o, name in zip(pick["options"], "abc"):
            self.assertEqual(Path(o["image"]).parent, self.media / "thumbs" / "pick", "images are copied under _media/<slice>/pick")
            self.assertTrue(Path(o["image"]).name.startswith(f"{name}-"))
            self.assertTrue(Path(o["thumb"]).is_file() and o["thumb"].endswith(".jpg"))
        self.assertNotIn("shots", v, "an asking card is no ready card")
        self.assertIsNone(v.get("landing"))

    def test_post_again_replaces_the_question(self):
        self.post()
        old = {o["image"] for o in self.card()["pick"]["options"]}
        self.verify("pick", "--ask", "Which recoil?", "--multi", "--option", "old=Keep the old recoil",
                    "--option", "new=Snappier recoil", "--option", "C=c.png")
        pick = self.card()["pick"]
        self.assertEqual((pick["ask"], pick["multi"]), ("Which recoil?", True))
        self.assertEqual([(o["id"], o["label"], "image" in o) for o in pick["options"]],
                         [("old", "Keep the old recoil", False), ("new", "Snappier recoil", False), ("C", "C", True)])
        kept = {o["image"] for o in pick["options"] if o.get("image")}
        self.assertEqual(sorted(p.name for p in (self.media / "thumbs" / "pick").iterdir()), sorted(Path(p).name for p in kept))
        self.assertTrue(kept <= old, "the same image keeps its stored file")

    def test_single_pick_answer(self):
        self.post()
        out = json.loads(self.answer("--pick", "b", "--reject", "A", "--note", "maybe brighter").stdout)
        text = 'The user answered "Which thumbnail?": picked B (warmer palette). Rejected: A. Note: maybe brighter'
        self.assertEqual(out, {"ok": True, "slice": "thumbs", "text": text})
        s = self.card()
        self.assertEqual((s["status"], s["notify"], s["notify_kind"], s["notify_text"]), ("working", "pending", "message", text))
        self.assertNotIn("pick", s)
        self.assertEqual(s["note"], "You picked B")
        last = s["history"][-1]
        self.assertEqual((last["status"], last["answer"]["picks"], last["answer"]["rejects"], last["answer"]["note"]),
                         ("working", ["B"], ["A"], "maybe brighter"))
        v = self.view()
        self.assertNotIn("pick", v)
        self.assertEqual((v["answer"]["ask"], v["answer"]["picks"], v["answer"]["at"]), ("Which thumbnail?", ["B"], last["at"]))
        # The message goes only to callers that take messages, never as an approval.
        self.assertEqual(json.loads(self.verify("notify-claim", "--session-file", str(self.session), session=False).stdout), [])
        claim = json.loads(self.verify("notify-claim", "--session-file", str(self.session), "--kinds", "approve,feedback,message",
                                       session=False).stdout)
        self.assertEqual([(c["kind"], c["id"], c["text"], c["land"]) for c in claim], [("message", "thumbs", text, None)])

    def test_multi_answer_lists_picks_in_posted_order(self):
        self.post("--multi")
        out = json.loads(self.answer("--pick", "C", "--pick", "A").stdout)
        self.assertEqual(out["text"], 'The user answered "Which thumbnail?": picked A, C. Not marked: B.')
        self.assertEqual(self.card()["history"][-1]["answer"]["picks"], ["A", "C"])

    def test_text_options_name_their_label(self):
        self.verify("pick", "--ask", "Recoil?", "--option", "old=Keep the old recoil", "--option", "new=Snappier",
                    "--option-note", "new=half the kick")
        out = json.loads(self.answer("--pick", "new").stdout)
        self.assertEqual(out["text"], 'The user answered "Recoil?": picked new (Snappier, half the kick).')

    def test_reject_all_needs_a_note(self):
        self.post()
        self.assertIn("reject them all with a --note", self.refused("pick-answer", "thumbs", "--reject", "A", "--reject", "B", "--reject", "C"))
        self.assertIn("reject them all", self.refused("pick-answer", "thumbs", "--reject", "A", "--note", "meh"))
        out = json.loads(self.answer("--reject", "A", "--reject", "B", "--reject", "C", "--note", "try night scenes").stdout)
        self.assertEqual(out["text"], 'The user answered "Which thumbnail?": rejected every option (A, B, C). Note: try night scenes')
        s = self.card()
        self.assertEqual((s["status"], s["note"]), ("working", "You rejected every option"))

    def test_answer_errors_store_nothing(self):
        self.post()
        before = (self.media / "verify.json").read_text()
        self.assertIn("pick at least one option", self.refused("pick-answer", "thumbs"))
        self.assertIn("names no option: 'D'", self.refused("pick-answer", "thumbs", "--pick", "D"))
        self.assertIn("one pick", self.refused("pick-answer", "thumbs", "--pick", "A", "--pick", "B"))
        self.assertIn("picked and rejected at once: A", self.refused("pick-answer", "thumbs", "--pick", "A", "--reject", "a"))
        self.assertEqual((self.media / "verify.json").read_text(), before)
        self.answer("--pick", "A")
        self.assertIn("no open question", self.refused("pick-answer", "thumbs", "--pick", "A"))

    def test_post_errors(self):
        self.assertIn("2 to 8", self.refused("pick", "--ask", "Q?", "--option", "A=a.png"))
        many = [x for i in range(9) for x in ("--option", f"o{i}=text {i}")]
        self.assertIn("2 to 8", self.refused("pick", "--ask", "Q?", *many))
        self.assertIn("image not found", self.refused("pick", "--ask", "Q?", "--option", "A=a.png", "--option", "B=gone.png"))
        self.assertIn("two options are called", self.refused("pick", "--ask", "Q?", "--option", "A=x", "--option", "a=y"))
        self.assertIn("names no option", self.refused("pick", "--ask", "Q?", "--option", "A=x", "--option", "B=y", "--option-note", "C=z"))
        self.assertIn("ID=IMAGE or ID=TEXT", self.refused("pick", "--ask", "Q?", "--option", "A=x", "--option", "no id"))
        (self.wt / "empty.png").write_bytes(b"")
        self.assertIn("empty file", self.refused("pick", "--ask", "Q?", "--option", "A=a.png", "--option", "B=empty.png"))
        self.assertEqual(self.card()["status"], "working")

    def test_other_states_withdraw_the_question(self):
        self.post()
        self.verify("status", "working", "--note", "changed my mind")
        s = self.card()
        self.assertEqual(s["status"], "working")
        self.assertNotIn("pick", s)

    def test_approve_paths_are_untouched(self):
        self.post()
        # An approval still lands only through approve; an answer is a message.
        self.answer("--pick", "A")
        self.assertEqual(self.card()["notify_kind"], "message")
        self.verify("approve", "--notify", "thumbs", session=False)
        s = self.card()
        self.assertEqual((s["status"], s["notify_kind"]), ("approved", "approve"))
        self.assertIn("approved", self.refused("pick", "--ask", "Q?", "--option", "A=x", "--option", "B=y"))

    def test_digest_and_list_show_the_question(self):
        self.verify("pick", "--ask", "Recoil?", "--multi", "--option", "old=Keep the old recoil", "--option", "B=b.png",
                    "--option-note", "B=warmer")
        digest = self.verify("hub-digest").stdout
        self.assertIn('ASKS THE USER (several may be picked): "Recoil?" options: old (Keep the old recoil), B [warmer]', digest)
        self.assertIn("waiting on you: 1 asking", self.verify("list").stdout)
        self.answer("--pick", "B")
        self.assertIn('last answer to "Recoil?": picked B', self.verify("hub-digest").stdout)


if __name__ == "__main__":
    unittest.main()
