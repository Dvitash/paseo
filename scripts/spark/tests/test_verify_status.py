"""Slice progress in spark/verify: `status working|blocked|failed`, the stale
flag, and the text that `list` and `board` print.

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, so nothing touches real boards.
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


class SliceStatus(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.env = dict(os.environ, HOME=self.home, TERN_WORKTREES=os.path.join(self.home, "worktrees"),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        self.env.pop("PI_SESSION_FILE", None)
        self.main = os.path.join(self.home, "Games", "demo")
        os.makedirs(self.main)
        subprocess.run(["git", "init", "-q", "-b", "main", self.main], check=True, env=self.env)
        subprocess.run(["git", "-C", self.main, "commit", "-q", "--allow-empty", "-m", "init"], check=True, env=self.env)
        self.media = os.path.join(self.home, "worktrees", "demo", "_media")
        self.verify("start", "s1", "-t", "Bigger jumps", cwd=self.main)

    def tearDown(self):
        self.tmp.cleanup()

    def verify(self, *args, cwd=None, check=True):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=cwd or self.home, env=self.env,
                           capture_output=True, text=True, timeout=30)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def card(self, sid="s1"):
        board = json.loads(self.verify("--repo", "demo", "board", "--json").stdout)["boards"][0]
        return {s["id"]: s for s in board["slices"]}[sid]

    def ready(self, sid="s1"):
        return self.verify("--repo", "demo", "ready", sid, "-c", "Jumps go higher", "--test", "Jump on the pad")

    def test_working_blocked_ready_shows_on_the_board(self):
        self.verify("--repo", "demo", "status", "s1", "working", "--note", "writing the jump spec")
        card = self.card()
        self.assertEqual((card["status"], card["note"], card["stale"]), ("working", "writing the jump spec", False))
        self.assertLess(card["updated_ago"], 60)

        self.verify("--repo", "demo", "status", "s1", "blocked", "--note", "waiting on carbon serve")
        card = self.card()
        self.assertEqual((card["status"], card["note"]), ("blocked", "waiting on carbon serve"))
        text = self.verify("--repo", "demo", "list").stdout
        self.assertIn("waiting on you: 1 blocked", text)
        self.assertRegex(text, r"blocked\s+now s1 - Bigger jumps \| waiting on carbon serve")

        self.ready()
        self.assertIsNone(self.card()["note"])  # ready drops the blocked reason
        text = self.verify("--repo", "demo", "list").stdout
        self.assertIn("waiting on you: 1 ready", text)
        self.assertRegex(text, r"ready\s+now s1 - Bigger jumps")

    def test_blocked_and_failed_need_a_note_and_only_progress_states_are_taken(self):
        r = self.verify("--repo", "demo", "status", "s1", "blocked", check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("needs --note", r.stderr)
        r = self.verify("--repo", "demo", "status", "s1", "ready", check=False)
        self.assertEqual(r.returncode, 1)
        r = self.verify("--repo", "demo", "status", "nope", "working", check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("no slice 'nope'", r.stderr)

    def test_checks_are_stored_shown_and_replaced_by_the_next_ready(self):
        def ready(*checks):
            self.verify("--repo", "demo", "ready", "s1", "-c", "Jumps go higher", "--test", "Jump on the pad",
                        *[a for c in checks for a in ("--check", c)])

        ready("The jump clears the wall", "Landing makes no sound")
        self.assertEqual(self.card()["checks"], ["The jump clears the wall", "Landing makes no sound"])
        ready("The pad glows")
        self.assertEqual(self.card()["checks"], ["The pad glows"])
        self.verify("--repo", "demo", "set", "s1", "--check", "The pad hums")
        self.assertEqual(self.card()["checks"], ["The pad hums"])
        ready()  # a new ready without checks is a new review: the old ones go
        self.assertNotIn("checks", self.card())

        r = self.verify("--repo", "demo", "set", "s1", *[a for n in range(6) for a in ("--check", f"Look at part {n}")],
                        check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("at most 5 --check", r.stderr)
        r = self.verify("--repo", "demo", "set", "s1", "--check", "Run lune run check", check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("--check must be plain words", r.stderr)
        self.assertNotIn("checks", self.card())

    def test_status_from_the_slice_worktree_and_failed(self):
        wt = os.path.join(self.home, "worktrees", "demo", "s2")
        subprocess.run(["git", "-C", self.main, "worktree", "add", "-q", "-b", "s2", wt], check=True, env=self.env)
        out = self.verify("status", "failed", "--note", "the rig export crashes", cwd=wt).stdout
        self.assertIn("s2: failed", out)
        card = self.card("s2")
        self.assertEqual((card["status"], card["note"], card["branch"]), ("failed", "the rig export crashes", "s2"))

    def test_worktree_outside_worktrees_shows_on_the_board_and_takes_status(self):
        # Another tool's worktree (T3 Code keeps them in its own data folder).
        wt = os.path.join(self.home, ".t3", "worktrees", "demo", "t3-jump")
        subprocess.run(["git", "-C", self.main, "worktree", "add", "-q", "-b", "t3-jump", wt], check=True, env=self.env)
        card = self.card("t3-jump")
        self.assertEqual((card["status"], card["branch"], card["worktree"]), ("working", "t3-jump", wt))
        self.verify("status", "blocked", "--note", "needs a jump pad", cwd=wt)
        self.assertEqual(self.card("t3-jump")["status"], "blocked")

        # A detached scratch checkout outside WORKTREES is no slice.
        scratch = os.path.join(self.home, "scratch", "checkout")
        subprocess.run(["git", "-C", self.main, "worktree", "add", "-q", "--detach", scratch], check=True, env=self.env)
        board = json.loads(self.verify("--repo", "demo", "board", "--json").stdout)["boards"][0]
        self.assertNotIn("checkout", {s["id"] for s in board["slices"]})

    def test_working_without_a_note_clears_it(self):
        self.verify("--repo", "demo", "status", "s1", "blocked", "--note", "studio down")
        self.verify("--repo", "demo", "status", "s1", "working")
        self.assertIsNone(self.card()["note"])

    def test_quiet_working_slice_is_stale_and_text_says_so(self):
        self.verify("--repo", "demo", "status", "s1", "working", "--note", "tuning")
        path = Path(self.media, "verify.json")
        board = json.loads(path.read_text())
        board["slices"][0]["updated"] = (datetime.now(timezone.utc) - timedelta(minutes=34)).isoformat(timespec="seconds")
        path.write_text(json.dumps(board))
        self.assertTrue(self.card()["stale"])
        text = self.verify("--repo", "demo", "board").stdout
        self.assertIn("demo:", text)
        self.assertIn("(1 quiet for 20m+)", text)
        self.assertIn("STALE: no update or agent activity for 34m", text)

    def test_a_slice_whose_owner_session_still_writes_is_not_stale(self):
        self.verify("--repo", "demo", "status", "s1", "working", "--note", "tuning")
        session = Path(self.home, ".omp", "agent", "sessions", "-Games-demo", "s.jsonl")
        session.parent.mkdir(parents=True)
        session.write_text(json.dumps({"type": "session", "cwd": self.main}) + "\n")
        path = Path(self.media, "verify.json")
        board = json.loads(path.read_text())
        board["slices"][0]["updated"] = (datetime.now(timezone.utc) - timedelta(minutes=34)).isoformat(timespec="seconds")
        board["slices"][0]["session"] = str(session)
        path.write_text(json.dumps(board))
        card = self.card()
        self.assertFalse(card["stale"])
        self.assertLess(card["owner_idle"], 60)
        # The session went quiet 25 minutes ago too, and no omp runs it.
        old = datetime.now().timestamp() - 25 * 60
        os.utime(session, (old, old))
        card = self.card()
        self.assertTrue(card["stale"])
        self.assertIn("SESSION CLOSED 25m ago: it left no exit record between turns", self.verify("--repo", "demo", "board").stdout)

    def test_ready_feedback_approve_unchanged(self):
        self.ready()
        self.verify("--repo", "demo", "feedback", "s1", "make it higher")
        self.assertEqual(self.card()["status"], "working")
        self.verify("--repo", "demo", "approve", "s1")
        self.assertEqual(self.card()["status"], "approved")
        self.assertFalse(Path(self.media, "notify.log").exists())

    def subagent(self, name, wt, started, mtime=None):
        """A subagent transcript in the main session's directory whose brief names wt."""
        sess = Path(self.home, ".omp", "agent", "sessions", "-Games-demo", "main")
        sess.mkdir(parents=True, exist_ok=True)
        f = sess / f"{name}.jsonl"
        f.write_text(json.dumps({"type": "title"}) + "\n"
                     + json.dumps({"type": "session", "timestamp": self.iso(started)}) + "\n"
                     + json.dumps({"type": "message", "timestamp": self.iso(started),
                                   "message": {"role": "user", "content": f"Work in {wt}"}}) + "\n")
        if mtime is not None:
            os.utime(f, (mtime, mtime))
        return f

    @staticmethod
    def iso(t):
        return t.isoformat().replace("+00:00", "Z")

    def append(self, f, entry):
        with open(f, "a") as fh:
            fh.write(json.dumps(entry) + "\n")

    def test_ready_card_with_an_agent_working_on_it_again_shows_in_progress(self):
        wt = os.path.join(self.home, "worktrees", "demo", "s2")
        subprocess.run(["git", "-C", self.main, "worktree", "add", "-q", "-b", "s2", wt], check=True, env=self.env)
        subprocess.run(["git", "-C", wt, "commit", "-q", "--allow-empty", "-m", "lamps"], check=True, env=self.env)
        self.verify("ready", "-t", "Lane lamps", "-c", "Lamps light the lanes", "--test", "Walk the lanes", cwd=wt)
        # Ready a minute ago; times on the card are whole seconds.
        path = Path(self.media, "verify.json")
        board = json.loads(path.read_text())
        now = datetime.now(timezone.utc)
        for h in next(s for s in board["slices"] if s["id"] == "s2")["history"]:
            h["at"] = (now - timedelta(minutes=1)).isoformat(timespec="seconds")
        path.write_text(json.dumps(board))
        # The agent that marked it ready and is writing its report, and one
        # that went quiet: neither is changing it now.
        first = self.subagent("FirstPass", wt, now - timedelta(hours=1))
        self.subagent("Gone", wt, now - timedelta(seconds=30), mtime=now.timestamp() - 3600)
        self.assertEqual(self.card("s2")["status"], "ready")

        # Woken over IRC after the card went up: working until its turn ends.
        self.append(first, {"type": "custom_message", "customType": "irc:incoming", "timestamp": self.iso(now - timedelta(seconds=20))})
        self.append(first, {"type": "message", "timestamp": self.iso(now), "message": {"role": "assistant", "stopReason": "toolUse"}})
        card = self.card("s2")
        self.assertEqual((card["status"], card["agent"], card.get("rework")), ("working", "FirstPass", True))
        self.assertIn("FirstPass", card["note"])
        self.append(first, {"type": "message", "timestamp": self.iso(now), "message": {"role": "assistant", "stopReason": "stop"}})
        self.assertEqual(self.card("s2")["status"], "ready")

        # A new agent briefed on the slice after the card went up.
        self.subagent("SecondPass", wt, now - timedelta(seconds=30))
        card = self.card("s2")
        self.assertEqual((card["status"], card["agent"]), ("working", "SecondPass"))

        self.verify("ready", "-c", "Lamps light the lanes", "--test", "Walk the lanes", cwd=wt)
        self.assertEqual(self.card("s2")["status"], "ready")

    def test_ready_card_edited_in_the_owner_sessions_turn_shows_in_progress_until_it_ends(self):
        wt = os.path.join(self.home, "worktrees", "demo", "s2")
        subprocess.run(["git", "-C", self.main, "worktree", "add", "-q", "-b", "s2", wt], check=True, env=self.env)
        subprocess.run(["git", "-C", wt, "commit", "-q", "--allow-empty", "-m", "lamps"], check=True, env=self.env)
        old = Path(wt, "old.txt")
        old.write_text("from before the card\n")
        sdir = Path(self.home, ".omp", "agent", "sessions", "-Games-demo")
        sdir.mkdir(parents=True)
        owner = sdir / "main.jsonl"
        now = datetime.now(timezone.utc)
        owner.write_text(json.dumps({"type": "session", "timestamp": self.iso(now - timedelta(hours=1))}) + "\n")
        self.env["PI_SESSION_FILE"] = str(owner)
        self.verify("start", "-t", "Lane lamps", cwd=wt)
        self.verify("checked", "s2", "--", "git", "diff", "--check", "main...HEAD", cwd=wt)
        self.verify("ready", "-t", "Lane lamps", "-c", "Lamps light the lanes", "--test", "Walk the lanes", cwd=wt)
        del self.env["PI_SESSION_FILE"]
        path = Path(self.media, "verify.json")
        board = json.loads(path.read_text())
        for h in next(s for s in board["slices"] if s["id"] == "s2")["history"]:
            h["at"] = (now - timedelta(minutes=5)).isoformat(timespec="seconds")
        path.write_text(json.dumps(board))
        os.utime(old, (now.timestamp() - 600, now.timestamp() - 600))
        self.append(owner, {"type": "message", "timestamp": self.iso(now - timedelta(minutes=4)), "message": {"role": "assistant", "stopReason": "stop"}})
        self.assertEqual(self.card("s2")["status"], "ready")  # left over from before ready

        # A notice while the session is idle is no turn; the edit came from a finished one.
        Path(wt, "glow.png").write_text("new\n")
        self.append(owner, {"type": "message", "timestamp": self.iso(datetime.now(timezone.utc)), "message": {"role": "assistant", "stopReason": "stop"}})
        self.append(owner, {"type": "custom_message", "customType": "verify-landed", "timestamp": self.iso(datetime.now(timezone.utc))})
        self.assertEqual(self.card("s2")["status"], "ready")

        # The session's next turn edits it: in progress until that turn ends.
        self.append(owner, {"type": "message", "timestamp": self.iso(datetime.now(timezone.utc)), "message": {"role": "user"}})
        self.append(owner, {"type": "message", "timestamp": self.iso(datetime.now(timezone.utc)), "message": {"role": "assistant", "stopReason": "toolUse"}})
        later = datetime.now(timezone.utc).timestamp() + 2
        Path(wt, "glow.png").write_text("newer\n")
        os.utime(Path(wt, "glow.png"), (later, later))
        card = self.card("s2")
        self.assertEqual((card["status"], card.get("rework")), ("working", True))
        self.assertIn("The main session", card["note"])
        self.append(owner, {"type": "message", "timestamp": self.iso(datetime.fromtimestamp(later + 1, timezone.utc)), "message": {"role": "assistant", "stopReason": "stop"}})
        self.assertEqual(self.card("s2")["status"], "ready")

    def test_ready_card_shows_in_progress_while_its_owner_handles_a_board_message(self):
        wt = os.path.join(self.home, "worktrees", "demo", "s2")
        subprocess.run(["git", "-C", self.main, "worktree", "add", "-q", "-b", "s2", wt], check=True, env=self.env)
        subprocess.run(["git", "-C", wt, "commit", "-q", "--allow-empty", "-m", "concepts"], check=True, env=self.env)
        sdir = Path(self.home, ".omp", "agent", "sessions", "-Games-demo")
        sdir.mkdir(parents=True)
        owner = sdir / "main.jsonl"
        now = datetime.now(timezone.utc)
        owner.write_text(json.dumps({"type": "session", "timestamp": self.iso(now - timedelta(hours=1))}) + "\n")
        self.env["PI_SESSION_FILE"] = str(owner)
        self.verify("start", "-t", "Map concepts", cwd=wt)
        self.verify("checked", "s2", "--", "git", "diff", "--check", "main...HEAD", cwd=wt)
        self.verify("ready", "-t", "Map concepts", "-c", "Three map concepts", "--test", "Pick one", cwd=wt)
        del self.env["PI_SESSION_FILE"]
        path = Path(self.media, "verify.json")
        board = json.loads(path.read_text())
        for h in next(s for s in board["slices"] if s["id"] == "s2")["history"]:
            h["at"] = (now - timedelta(minutes=5)).isoformat(timespec="seconds")
        path.write_text(json.dumps(board))
        self.append(owner, {"type": "message", "timestamp": self.iso(now - timedelta(minutes=4)), "message": {"role": "assistant", "stopReason": "stop"}})

        # The orchestrator asks for new variations without sending the card back.
        self.verify("--repo", "demo", "msg", "--", "s2", "Make three variations of B")
        self.assertEqual(self.card("s2")["status"], "ready")  # not taken yet
        claim = json.loads(self.verify("--repo", "demo", "notify-claim", "--session-file", str(owner), "--kinds", "message").stdout)
        self.assertEqual([c["id"] for c in claim], ["s2"])
        self.append(owner, {"type": "message", "timestamp": self.iso(datetime.now(timezone.utc)), "message": {"role": "user"}})
        self.append(owner, {"type": "message", "timestamp": self.iso(datetime.now(timezone.utc)), "message": {"role": "assistant", "stopReason": "toolUse"}})
        card = self.card("s2")
        self.assertEqual((card["status"], card.get("rework")), ("working", True))
        self.assertIn("message", card["note"])

        # The turn that took it ends (a question answered): ready again.
        later = datetime.now(timezone.utc) + timedelta(seconds=2)
        self.append(owner, {"type": "message", "timestamp": self.iso(later), "message": {"role": "assistant", "stopReason": "stop"}})
        self.assertEqual(self.card("s2")["status"], "ready")

    def test_blocked_slice_whose_question_is_answered_works_again_until_it_posts(self):
        sdir = Path(self.home, ".omp", "agent", "sessions", "-Games-demo")
        sdir.mkdir(parents=True)
        owner = sdir / "main.jsonl"
        now = datetime.now(timezone.utc)
        owner.write_text(json.dumps({"type": "session", "timestamp": self.iso(now - timedelta(hours=1))}) + "\n")
        self.env["PI_SESSION_FILE"] = str(owner)
        self.verify("--repo", "demo", "status", "s1", "blocked", "--note", "need Dvi's pick of passes")
        path = Path(self.media, "verify.json")
        board = json.loads(path.read_text())
        board["slices"][0]["updated"] = (now - timedelta(minutes=1)).isoformat(timespec="seconds")
        path.write_text(json.dumps(board))
        self.append(owner, {"type": "message", "timestamp": self.iso(now - timedelta(seconds=50)), "message": {
            "role": "assistant", "stopReason": "toolUse",
            "content": [{"type": "toolCall", "id": "q1", "name": "ask", "arguments": {"html": "<form><p>Which passes?</p></form>"}}]}})
        self.assertEqual(self.card()["status"], "blocked")

        # The user answers the form: what it waited on came.
        self.append(owner, {"type": "message", "timestamp": self.iso(now - timedelta(seconds=20)), "message": {
            "role": "toolResult", "toolCallId": "q1", "toolName": "ask", "content": [{"type": "text", "text": "Vip"}]}})
        card = self.card()
        self.assertEqual((card["status"], card["note"]), ("working", None))

        # It posts blocked again on something new: blocked until answered.
        self.verify("--repo", "demo", "status", "s1", "blocked", "--note", "Roblox rate limit")
        self.assertEqual(self.card()["status"], "blocked")

    def test_unregistered_worktree_counts_as_merged_once_its_commit_is_in_main(self):
        wt = os.path.join(self.home, "worktrees", "demo", "loose")
        git = lambda cwd, *a: subprocess.run(["git", "-C", cwd, *a], check=True, env=self.env, capture_output=True)
        git(self.main, "worktree", "add", "-q", "-b", "loose", wt)
        git(self.main, "commit", "-q", "--allow-empty", "-m", "main moves on")
        git(wt, "merge", "-q", "--ff-only", "main")  # catching up with main is not work of its own
        self.assertEqual(self.card("loose")["status"], "working")

        Path(wt, "lamp.txt").write_text("on\n")
        git(wt, "add", "lamp.txt")
        git(wt, "commit", "-q", "-m", "loose work")
        self.assertEqual(self.card("loose")["status"], "working")
        git(self.main, "merge", "-q", "--ff-only", "loose")
        git(self.main, "commit", "-q", "--allow-empty", "-m", "and on")
        card = self.card("loose")
        self.assertEqual((card["status"], card["merged"]), ("approved", "auto"))


if __name__ == "__main__":
    unittest.main()
