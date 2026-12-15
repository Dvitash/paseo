"""Approval notices, queued preparation and serialized landings in spark/verify.

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, so nothing touches real boards.
"""

import fcntl
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


class ApproveLand(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.main = os.path.join(self.home, "Games", "demo")
        # The main session that owns the slice: a transcript in the checkout's session directory.
        sdir = os.path.join(self.home, ".omp", "agent", "sessions", "-Games-demo")
        os.makedirs(sdir)
        self.session = os.path.join(sdir, "main.jsonl")
        open(self.session, "w").close()
        self.env = dict(os.environ, HOME=self.home, TERN_WORKTREES=os.path.join(self.home, "worktrees"),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t", PI_SESSION_FILE=self.session)
        self.env.pop("TMUX", None)
        os.makedirs(self.main)
        subprocess.run(["git", "init", "-q", "-b", "main", self.main], check=True, env=self.env)
        subprocess.run(["git", "-C", self.main, "commit", "-q", "--allow-empty", "-m", "init"], check=True, env=self.env)
        self.board = os.path.join(self.home, "worktrees", "demo", "_media", "verify.json")

    def tearDown(self):
        self.tmp.cleanup()

    def verify(self, *args, check=True):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=self.main, env=self.env,
                           capture_output=True, text=True, timeout=30)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def slice(self, sid="sl"):
        with open(self.board) as f:
            return next(s for s in json.load(f)["slices"] if s["id"] == sid)

    def claim(self):
        return json.loads(self.verify("notify-claim", "--session-file", self.session).stdout)

    def worktrees(self, *sids):
        for sid in sids:
            wt = Path(self.home) / "worktrees/demo" / sid
            subprocess.run(["git", "-C", self.main, "worktree", "add", "-q", "-b", sid, str(wt)],
                           env=self.env, check=True)
            self.verify("start", sid, "--title", sid, "--worktree", str(wt))

    def install_lander(self, script):
        home = Path(self.home)
        policy = Path(self.main) / ".agents/local/land.toml"
        policy.parent.mkdir(parents=True)
        policy.write_text('mode = "merge"')
        lander = home / ".omp/agent/tools/slice_lifecycle/land-approved.ts"
        lander.parent.mkdir(parents=True)
        lander.write_text(script)
        (home / "bun").symlink_to(sys.executable)
        (home / "systemd-run").symlink_to("/bin/false")
        self.env["PATH"] = self.home + os.pathsep + self.env["PATH"]
        self.env["VERIFY_BACKEND"] = "tern"
        return lander

    def test_board_lands_without_an_agent_and_skips_failed_or_withdrawn_work(self):
        self.worktrees("first", "withdrawn", "manual", "last")
        self.verify("approve", "first", "--notify", "--land", "pr")
        self.verify("approve", "withdrawn", "--notify")
        self.verify("feedback", "withdrawn", "wait")
        self.verify("approve", "manual")
        self.install_lander("""import sys, json
from pathlib import Path
sid = sys.argv[sys.argv.index('--slice') + 1]
with Path('calls').open('a') as log:
    print(json.dumps(sys.argv), file=log)
print(json.dumps({'status': 'failed' if sid == 'first' else 'landed', 'merged_ref': 'test'}))
""")
        self.env.pop("PI_SESSION_FILE", None)
        self.verify("approve", "last", "--notify")
        for _ in range(100):
            if (Path(self.main) / "calls").exists():
                break
            time.sleep(0.05)
        self.assertTrue((Path(self.main) / "calls").exists())
        # A concurrent recovery worker must never rerun a claim.
        self.verify("land-pending")
        calls = [json.loads(line) for line in (Path(self.main) / "calls").read_text().splitlines()]
        self.assertEqual([argv[argv.index("--slice") + 1] for argv in calls], ["first", "last"])
        self.assertEqual(calls[0][-2:], ["--mode", "pr"])
        self.assertEqual(self.slice("first")["landing"]["state"], "needs-agent")
        self.assertEqual(self.slice("last")["landing"]["state"], "landed")
        self.assertNotEqual(self.verify("approve", "last", "--notify", check=False).returncode, 0)

    def install_queue(self):
        # Install only after creating the backlog, so we control the competing workers.
        self.env["VERIFY_PREPARED_MERGE"] = "f" * 40
        self.events = Path(self.home) / "events"
        self.events.touch()
        common = """import fcntl, json, os, sys
from pathlib import Path
sid = sys.argv[sys.argv.index('--slice') + 1]
mode = sys.argv[sys.argv.index('--mode') + 1] if '--mode' in sys.argv else None

def record(event):
    with (Path.home() / 'events').open('a') as log:
        print(json.dumps([event, sid, os.getenv('VERIFY_PREPARED_MERGE'), mode]), file=log)

def gate(name):
    with (Path.home() / name).open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_SH)
"""
        lander = self.install_lander(common + """
record('land')
if sid == 'first':
    gate('land')
print(json.dumps({'status': 'landed', 'merged_ref': sid}))
""")
        lander.with_name("prepare-landing.ts").write_text(common + """
record('prepare')
gate('prepare')
print('resolving ' + sid)
sha = {'beta': 'b' * 40, 'charlie': 'c' * 64, 'drop': 'd' * 40, 'failed': 'a' * 40, 'bad': 'abc123'}[sid]
print(json.dumps({'status': 'failed' if sid == 'failed' else 'prepared', 'commit': sha}), flush=True)
record('answered')
""")
        return [str(Path(self.home) / "bun"), str(lander), "--integration", self.main]

    @contextmanager
    def hold(self, name):
        with (Path(self.home) / name).open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            yield

    def calls(self, event):
        return [(sid, sha, mode) for action, sid, sha, mode in map(json.loads, self.events.read_text().splitlines())
                if action == event]

    def wait_for_calls(self, event, *sids):
        deadline = time.monotonic() + 5
        while not set(sids).issubset(sid for sid, _, _ in self.calls(event)):
            if time.monotonic() >= deadline:
                self.fail(f"waiting for {event} {sids}; calls:\n{self.events.read_text()}")
            time.sleep(0.02)

    def test_pending_workers_prepare_backlog_in_parallel_but_land_once_in_order(self):
        self.worktrees("first", "beta", "charlie")
        self.verify("approve", "first", "--notify")
        self.verify("approve", "beta", "--notify", "--land", "pr")
        self.verify("approve", "charlie", "--notify")
        self.install_queue()
        with ThreadPoolExecutor() as pool, self.hold("land"):
            with self.hold("prepare"):
                workers = [pool.submit(self.verify, "land-pending") for _ in range(2)]
                self.wait_for_calls("land", "first")
                # Both must start before either is allowed to finish.
                self.wait_for_calls("prepare", "beta", "charlie")
            self.wait_for_calls("answered", "beta", "charlie")
            self.assertEqual(self.calls("land"), [("first", None, None)])
            for sid in ("beta", "charlie"):
                self.assertEqual(self.slice(sid)["notify"], "pending")
        for worker in workers:
            worker.result()
        self.assertCountEqual(self.calls("prepare"), [("beta", None, None), ("charlie", None, None)])
        self.assertEqual(self.calls("land"), [
            ("first", None, None), ("beta", "b" * 40, "pr"), ("charlie", "c" * 64, None),
        ])

    def test_ready_card_is_prepared_before_approval_and_its_landing_reuses_it(self):
        self.worktrees("beta")
        with open(self.board) as f:
            board = json.load(f)
        next(s for s in board["slices"] if s["id"] == "beta")["status"] = "ready"
        with open(self.board, "w") as f:
            json.dump(board, f)
        self.install_queue()
        self.verify("prepare-landings")
        self.assertEqual(self.calls("prepare"), [("beta", None, None)])
        self.verify("approve", "beta", "--notify")
        self.verify("land-pending")
        self.wait_for_calls("land", "beta")
        self.assertEqual(self.calls("prepare"), [("beta", None, None)])
        self.assertEqual(self.calls("land"), [("beta", "b" * 40, None)])

    def test_extension_prepares_while_waiting_and_honors_withdrawal(self):
        self.worktrees("first", "beta", "drop")
        self.verify("approve", "beta", "--notify", "--land", "pr")
        self.verify("approve", "drop", "--notify")
        claims = self.claim()
        self.verify("approve", "first", "--notify")
        command = self.install_queue()
        runs = {}
        with ThreadPoolExecutor() as pool, self.hold("land"):
            first = pool.submit(self.verify, "land-pending")
            self.wait_for_calls("land", "first")
            for claim in claims:
                sid = claim["id"]
                self.verify("landing", sid, "queued")
                mode = ["--mode", claim["land"]] if claim["land"] else []
                runs[sid] = pool.submit(self.verify, "land-run", sid, "--", *command, "--slice", sid,
                                        "--scratch", "--title", sid, *mode)
            self.wait_for_calls("answered", "beta", "drop")
            self.assertEqual(self.calls("land"), [("first", None, None)])
            self.assertEqual(self.slice("beta")["landing"]["state"], "queued")
            self.verify("feedback", "drop", "not yet")
        first.result()
        self.assertEqual(json.loads(runs["drop"].result().stdout)["status"], "skipped")
        self.assertEqual(json.loads(runs["beta"].result().stdout)["status"], "landed")
        self.assertNotIn("landing", self.slice("drop"))
        self.assertCountEqual(self.calls("prepare"), [("beta", None, None), ("drop", None, None)])
        self.assertEqual(self.calls("land"), [("first", None, None), ("beta", "b" * 40, "pr")])

    def test_failed_and_malformed_preparation_fall_back_to_normal_landing(self):
        self.worktrees("first", "failed", "bad", "manual", "unapproved")
        self.verify("approve", "first", "--notify")
        self.verify("approve", "failed", "--notify", "--land", "pr")
        self.verify("approve", "bad", "--notify")
        self.verify("approve", "manual")
        self.install_queue()
        with ThreadPoolExecutor() as pool, self.hold("land"):
            worker = pool.submit(self.verify, "land-pending")
            self.wait_for_calls("land", "first")
            self.wait_for_calls("answered", "failed", "bad")
            self.assertEqual(self.calls("land"), [("first", None, None)])
        worker.result()
        self.assertCountEqual(self.calls("prepare"), [("failed", None, None), ("bad", None, None)])
        self.assertEqual(self.calls("land"), [
            ("first", None, None), ("failed", None, "pr"), ("bad", None, None),
        ])

    def test_approve_land_is_stored_and_claimed(self):
        self.verify("start", "sl", "--title", "Some work")
        self.verify("approve", "sl", "--notify", "--land", "pr")
        self.assertEqual(self.slice()["notify_land"], "pr")
        claimed = self.claim()
        self.assertEqual([(c["id"], c["kind"], c["land"]) for c in claimed], [("sl", "approve", "pr")])

    def test_claim_without_land_has_null(self):
        self.verify("start", "sl", "--title", "Some work")
        self.verify("approve", "sl", "--notify")
        self.assertNotIn("notify_land", self.slice())
        self.assertIsNone(self.claim()[0]["land"])

    def test_transition_clears_land(self):
        self.verify("start", "sl", "--title", "Some work")
        self.verify("approve", "sl", "--notify", "--land", "merge")
        self.verify("feedback", "sl", "not yet")
        self.assertNotIn("notify_land", self.slice())

    def test_land_needs_notify(self):
        self.verify("start", "sl", "--title", "Some work")
        r = self.verify("approve", "sl", "--land", "pr", check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("--notify", r.stderr)
        self.assertEqual(self.slice()["status"], "working")

    def board_landing(self):
        out = json.loads(self.verify("board", "--json").stdout)
        return next(s for s in out["boards"][0]["slices"] if s["id"] == "sl").get("landing")

    def test_board_shows_an_unclaimed_approval_as_landing(self):
        self.verify("start", "sl", "--title", "Some work")
        self.verify("approve", "sl")
        self.assertIsNone(self.board_landing())
        self.verify("approve", "sl", "--notify")
        self.assertEqual(self.board_landing()["state"], "pending")
        self.claim()
        self.verify("landing", "sl", "queued")
        self.assertEqual(self.board_landing()["state"], "queued")

    def test_feedback_for_a_closed_owner_goes_to_a_running_session(self):
        other = os.path.join(os.path.dirname(self.session), "other.jsonl")
        open(other, "w").close()
        env, self.env = self.env, dict(self.env, PI_SESSION_FILE=other)
        self.verify("start", "sl", "--title", "Some work")  # owned by the other session
        self.env = env
        self.verify("feedback", "sl", "more light", "--notify")
        with open(other):  # the owner's omp is running: it waits for the owner
            self.assertEqual(self.claim(), [])
        claimed = self.claim()  # the owner is closed: this session takes it
        self.assertEqual([(c["id"], c["kind"], c["text"]) for c in claimed], [("sl", "feedback", "more light")])

    def write_log(self, session, name, first):
        """A file in a main session's directory that names the slice's worktree."""
        d = os.path.splitext(session)[0]
        os.makedirs(d, exist_ok=True)
        with open(os.path.join(d, name), "w") as f:
            f.write(json.dumps(first) + "\n")
            f.write(json.dumps({"type": "message", "text": f"work in {self.home}/worktrees/demo/sl"}) + "\n")

    def test_feedback_names_only_a_subagent_of_the_claiming_session(self):
        self.verify("start", "sl", "--title", "Some work")
        # omp's change log names every worktree the session touched; no agent answers to it.
        self.write_log(self.session, "changes.jsonl", {"type": "call", "agent": "Main", "tool": "bash"})
        self.verify("feedback", "sl", "more light", "--notify")
        self.assertIsNone(self.claim()[0]["agent"])

        self.write_log(self.session, "Worker.jsonl", {"type": "title", "v": 1, "title": ""})
        self.verify("feedback", "sl", "more light", "--notify")
        self.assertEqual(self.claim()[0]["agent"], "Worker")

    def test_feedback_taken_from_a_closed_owner_names_no_agent(self):
        other = os.path.join(os.path.dirname(self.session), "other.jsonl")
        open(other, "w").close()
        env, self.env = self.env, dict(self.env, PI_SESSION_FILE=other)
        self.verify("start", "sl", "--title", "Some work")
        self.env = env
        self.write_log(other, "Worker.jsonl", {"type": "title", "v": 1, "title": ""})
        self.verify("feedback", "sl", "more light", "--notify")
        # Its agent:// name resolves only in the closed session, so this one does the work.
        self.assertEqual([(c["id"], c["agent"]) for c in self.claim()], [("sl", None)])

    def test_a_stopped_landing_returns_to_the_owner_and_asks_to_reopen_it_when_closed(self):
        self.verify("start", "sl", "--title", "Some work")
        self.verify("approve", "sl", "--notify")
        self.claim()
        lander = ("import json; print('merging'); print(json.dumps("
                  "{'status': 'conflict', 'reason': 'conflict in a.luau', 'failed_step': 'sync_base'}))")
        r = json.loads(self.verify("land-run", "sl", "--", sys.executable, "-c", lander).stdout)
        self.assertTrue(r["recorded"])
        self.assertEqual((self.board_landing()["state"], self.board_landing()["reason"]), ("needs-agent", "conflict in a.luau"))

        card = lambda: next(s for s in json.loads(self.verify("board", "--json").stdout)["boards"][0]["slices"] if s["id"] == "sl")
        self.assertEqual(card()["reopen"]["session"], os.path.realpath(self.session))  # the owner is closed
        with open(self.session):  # its omp runs: it claims the hand-off itself
            self.assertNotIn("reopen", card())
        claimed = self.claim()
        self.assertEqual([(c["id"], c["lander"]["failed_step"]) for c in claimed], [("sl", "sync_base")])
        self.assertNotIn("reopen", card())


if __name__ == "__main__":
    unittest.main()
