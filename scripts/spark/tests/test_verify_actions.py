"""Quick actions in spark/verify: definitions, runs, run state and the board
JSON the verify-board block draws.

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, so nothing touches real boards.
"""

import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


class QuickActions(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.env = dict(os.environ, HOME=self.home, TERN_WORKTREES=os.path.join(self.home, "worktrees"),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        self.env.pop("PI_SESSION_FILE", None)
        self.main = os.path.join(self.home, "Games", "demo")
        os.makedirs(os.path.join(self.main, "sub"))
        subprocess.run(["git", "init", "-q", self.main], check=True, env=self.env)
        subprocess.run(["git", "-C", self.main, "commit", "-q", "--allow-empty", "-m", "init"], check=True, env=self.env)
        self.media = os.path.join(self.home, "worktrees", "demo", "_media")

    def tearDown(self):
        # A test that failed mid-run must not leave its command behind.
        for st in self.states():
            if st.get("pid"):
                try:
                    os.killpg(os.getpgid(st["pid"]), signal.SIGKILL)
                except OSError:
                    pass
        self.tmp.cleanup()

    def states(self):
        d = os.path.join(self.media, ".actions")
        if not os.path.isdir(d):
            return []
        out = []
        for name in os.listdir(d):
            if name.endswith(".json"):
                with open(os.path.join(d, name)) as f:
                    out.append(json.load(f))
        return out

    def verify(self, *args, cwd=None, check=True):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=cwd or self.home, env=self.env,
                           capture_output=True, text=True, timeout=30)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def actions(self):
        boards = json.loads(self.verify("--repo", "demo", "board", "--json").stdout)["boards"]
        return {a["id"]: a for a in boards[0]["actions"]}

    def wait_for(self, aid, status, timeout=10):
        end = time.time() + timeout
        while time.time() < end:
            run = self.actions()[aid]["run"]
            if run and run["status"] == status:
                return run
            time.sleep(0.1)
        self.fail(f"{aid} never reached {status}: {self.actions()[aid]['run']}")

    def test_add_defaults_to_the_main_checkout_and_keeps_options_after_dashes(self):
        self.verify("action", "add", "Say hi", "--", "echo", "hi there", "--flag", cwd=os.path.join(self.main, "sub"))
        a = self.actions()["say-hi"]
        self.assertEqual(a["label"], "Say hi")
        self.assertEqual(a["command"], "echo 'hi there' --flag")
        self.assertEqual(a["cwd"], self.main)
        self.assertIsNone(a["run"])

    def test_repo_flag_works_outside_the_checkout(self):
        self.verify("--repo", "demo", "action", "add", "Where", "--id", "where", "--icon", "📍", "--", "pwd")
        r = self.verify("action", "run", "where", "--repo", "demo", "--wait")
        self.assertEqual(r.stdout.strip(), self.main)
        self.assertEqual(self.actions()["where"]["icon"], "📍")

    def test_explicit_cwd_and_one_shell_string(self):
        self.verify("action", "add", "Count", "--cwd", "sub", "--", "echo a && echo b | wc -l", cwd=self.main)
        a = self.actions()["count"]
        self.assertEqual(a["cwd"], os.path.join(self.main, "sub"))
        self.assertEqual(self.verify("--repo", "demo", "action", "run", "count", "--wait").stdout, "a\n1\n")

    def test_the_boards_pane_reaches_the_command(self):
        self.verify("action", "add", "Pane", "--", 'echo "[$VERIFY_PANE]"', cwd=self.main)
        self.assertEqual(self.verify("--repo", "demo", "action", "run", "pane", "--pane", "77", "--wait").stdout, "[77]\n")

    def test_duplicate_id_is_refused_and_rm_removes_state(self):
        self.verify("action", "add", "Build", "--", "true", cwd=self.main)
        r = self.verify("action", "add", "Build", "--", "false", cwd=self.main, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("already has", r.stderr)
        self.verify("--repo", "demo", "action", "run", "build", "--wait")
        self.verify("--repo", "demo", "action", "rm", "build")
        self.assertEqual(os.listdir(os.path.join(self.media, ".actions")), [])
        self.assertIn("No quick actions", self.verify("--repo", "demo", "action", "list").stdout)

    def test_per_slice_action_is_a_card_button_that_runs_with_the_slice(self):
        wt = os.path.join(self.home, "worktrees", "demo", "lamps")
        subprocess.run(["git", "-C", self.main, "worktree", "add", "-q", "-b", "lamps", wt], check=True, env=self.env)
        subprocess.run(["git", "-C", wt, "commit", "-q", "--allow-empty", "-m", "lamps"], check=True, env=self.env)
        self.verify("ready", "-t", "Lane lamps", "-c", "Lamps light the lanes", "--test", "Walk the lanes", cwd=wt)
        self.verify("--repo", "demo", "action", "add", "Deploy", "--per-slice", "--", 'echo "$VERIFY_SLICE $VERIFY_BRANCH $VERIFY_WORKTREE"')
        board = json.loads(self.verify("--repo", "demo", "board", "--json").stdout)["boards"][0]
        self.assertEqual(board["actions"], [])  # not on the top bar
        card = next(s for s in board["slices"] if s["id"] == "lamps")
        self.assertEqual([a["id"] for a in card["actions"]], ["deploy@lamps"])

        r = self.verify("--repo", "demo", "action", "run", "deploy@lamps", "--wait")
        self.assertEqual(r.stdout, f"lamps lamps {wt}\n")
        board = json.loads(self.verify("--repo", "demo", "board", "--json").stdout)["boards"][0]
        self.assertEqual(next(s for s in board["slices"] if s["id"] == "lamps")["actions"][0]["run"]["status"], "ok")
        self.assertEqual(self.verify("--repo", "demo", "action", "run", "deploy", check=False).returncode, 1)
        self.verify("--repo", "demo", "action", "rm", "deploy")
        self.assertEqual(os.listdir(os.path.join(self.media, ".actions")), [])

    def test_success_records_exit_runtime_and_output(self):
        self.verify("--repo", "demo", "action", "add", "Ok", "--", "echo done; sleep 0.3")
        r = self.verify("--repo", "demo", "action", "run", "ok", "--wait")
        self.assertEqual(r.stdout, "done\n")
        run = self.actions()["ok"]["run"]
        self.assertEqual((run["status"], run["exit"], run["tail"]), ("ok", 0, "done"))
        self.assertGreaterEqual(run["runtime"], 0.3)
        self.assertLess(run["runtime"], 5)

    def test_failure_keeps_the_last_lines_without_colors(self):
        cmd = "for i in $(seq 1 30); do echo line$i; done; printf '\\033[31mboom\\033[0m\\n' >&2; exit 3"
        self.verify("--repo", "demo", "action", "add", "Fail", "--", cmd)
        r = self.verify("--repo", "demo", "action", "run", "fail", "--wait", check=False)
        self.assertEqual(r.returncode, 3)
        run = self.actions()["fail"]["run"]
        self.assertEqual((run["status"], run["exit"]), ("failed", 3))
        lines = run["tail"].split("\n")
        self.assertEqual(len(lines), 20)
        self.assertEqual(lines[0], "line12")
        self.assertEqual(lines[-1], "boom")

    def test_missing_cwd_fails_the_run(self):
        self.verify("action", "add", "Gone", "--cwd", "sub", "--", "true", cwd=self.main)
        os.rmdir(os.path.join(self.main, "sub"))
        r = self.verify("--repo", "demo", "action", "run", "gone", "--wait", check=False)
        self.assertEqual(r.returncode, 127)
        self.assertIn("can't start", self.actions()["gone"]["run"]["tail"])

    def test_run_detaches_and_one_run_at_a_time(self):
        self.verify("--repo", "demo", "action", "add", "Slow", "--", "sleep 1.5")
        t = time.time()
        self.verify("--repo", "demo", "action", "run", "slow")
        self.assertLess(time.time() - t, 1.0)
        second = self.verify("--repo", "demo", "action", "run", "slow", check=False)
        self.assertNotEqual(second.returncode, 0)
        self.assertIn("already running", second.stderr)
        self.wait_for("slow", "ok")
        self.verify("--repo", "demo", "action", "run", "slow", "--wait")
        self.assertEqual(self.actions()["slow"]["run"]["status"], "ok")

    def test_running_timer_counts_from_a_fixed_start(self):
        self.verify("--repo", "demo", "action", "add", "Long", "--", "sleep 2")
        self.verify("--repo", "demo", "action", "run", "long")
        first = self.wait_for("long", "running")
        time.sleep(0.6)
        second = self.actions()["long"]["run"]
        self.assertEqual(second["status"], "running")
        self.assertEqual(first["started"], second["started"])
        self.assertGreater(second["elapsed"], first["elapsed"])
        done = self.wait_for("long", "ok")
        self.assertEqual(done["started"], first["started"])
        self.assertAlmostEqual(done["runtime"], 2, delta=0.8)
        self.assertNotIn("elapsed", done)

    def test_a_killed_runner_shows_as_interrupted(self):
        self.verify("--repo", "demo", "action", "add", "Hang", "--", "echo started; sleep 30")
        self.verify("--repo", "demo", "action", "run", "hang")
        self.wait_for("hang", "running")
        end = time.time() + 5
        while not (pid := next((s.get("pid") for s in self.states()), None)) and time.time() < end:
            time.sleep(0.05)
        os.killpg(os.getpgid(pid), signal.SIGKILL)
        run = self.wait_for("hang", "failed")
        self.assertIsNone(run.get("exit"))
        self.assertIn("interrupted", run["tail"])
        # The lock went with the runner; rm refuses a running action.
        self.verify("--repo", "demo", "action", "rm", "hang")

    def test_a_repo_with_only_actions_gets_a_board(self):
        self.verify("--repo", "demo", "action", "add", "X", "--", "true")
        data = json.loads(self.verify("board", "--json").stdout)
        self.assertEqual([b["repo"] for b in data["boards"]], ["demo"])
        b = data["boards"][0]
        self.assertEqual((b["slices"], b["approved_total"], b["integration"]["path"]), ([], 0, self.main))

    def test_quick_copy_add_replaces_by_id_and_a_repo_with_only_copies_gets_a_board(self):
        self.verify("--repo", "demo", "copy", "add", "Release prompt", "--", "a\n--b")
        self.verify("--repo", "demo", "copy", "add", "Release  prompt", "--", "c")
        self.verify("--repo", "demo", "copy", "add", "Other", "--id", "release-prompt", "--", "d")
        data = json.loads(self.verify("board", "--json").stdout)
        self.assertEqual([b["repo"] for b in data["boards"]], ["demo"])
        self.assertEqual(data["boards"][0]["copies"], [{"id": "release-prompt", "label": "Other", "text": "d"}])
        self.verify("--repo", "demo", "copy", "rm", "release-prompt")
        self.assertEqual(self.verify("--repo", "demo", "copy", "rm", "release-prompt", check=False).returncode, 1)


if __name__ == "__main__":
    unittest.main()
