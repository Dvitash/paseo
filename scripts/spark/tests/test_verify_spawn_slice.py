"""`verify spawn` as the board's New slice (`--auto-slice`: a slice under a
name verify picks, never an agent in the integration checkout) and the base
`spawn-run` cuts a spawned slice from: origin's integration branch, fetched
first, unless --base names one or the repo has no origin copy of it.

Each test gets a private HOME with ~/Games/demo, a fake `tern` that opens
block 77, a fake slice_lifecycle CLI (VERIFY_SLICE_CLI) that logs its argv
and makes the worktree from the base it was given, and a fake omp.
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
from unittest import mock

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


def load_verify():
    loader = importlib.machinery.SourceFileLoader("spark_verify_spawn", VERIFY)
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


class SpawnSlice(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        bin_dir = self.home / "bin"
        bin_dir.mkdir()
        (self.home / "tern-ls.json").write_text(json.dumps({"sessions": [{"id": 1, "name": "Board", "shown": True, "tabs": [
            {"id": 9, "shown": True, "blocks": [{"id": 5, "focused": True}]}]}], "detached": []}))
        (bin_dir / "tern").write_text(
            f"#!{sys.executable}\nimport json, os, sys\n"
            'home = os.environ["HOME"]\n'
            'open(os.path.join(home, "tern-calls.jsonl"), "a").write(json.dumps(sys.argv[1:]) + "\\n")\n'
            'if sys.argv[1] == "ls": print(open(os.path.join(home, "tern-ls.json")).read())\n'
            'if sys.argv[1] == "new": print(json.dumps({"session": 1, "tab": 78, "block": 77}))\n')
        (bin_dir / "tern").chmod(0o755)
        cli = self.home / "fake-cli.py"
        cli.write_text(
            "import json, os, subprocess, sys\n"
            "home = os.environ['HOME']; a = sys.argv[1:]\n"
            "open(os.path.join(home, 'cli-calls.jsonl'), 'a').write(json.dumps(a) + '\\n')\n"
            "if a[0] == 'schemas':\n"
            "    print(json.dumps({})); sys.exit()\n"
            "integ, sid = a[a.index('--integration') + 1], a[a.index('--slice') + 1]\n"
            "base = a[a.index('--base') + 1] if '--base' in a else 'main'\n"
            "wt = os.path.join(home, 'worktrees', 'demo', sid)\n"
            "subprocess.run(['git', '-C', integ, 'worktree', 'add', '-q', '-b', sid, wt, base], check=True)\n"
            "print(json.dumps({'status': 'ready', 'slice': sid, 'worktree': wt, 'branch': sid, 'base': base, 'check': None,\n"
            "                  'brief_header': 'Branch ' + sid + ', from ' + base + '.'}))\n")
        omp = bin_dir / "omp"
        omp.write_text(f"#!{sys.executable}\nimport json, os, sys\n"
                       "json.dump({'cwd': os.getcwd()}, open(os.path.join(os.environ['HOME'], 'omp-call.json'), 'w'))\n")
        omp.chmod(0o755)
        self.env = dict(os.environ, HOME=str(self.home), TERN_WORKTREES=str(self.home / "worktrees"),
                        PATH=f"{bin_dir}:{os.environ['PATH']}", GIT_CONFIG_GLOBAL=os.devnull,
                        VERIFY_SLICE_CLI=f"{sys.executable} {cli}",
                        GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        for k in ("PI_SESSION_FILE", "TMUX", "TERN_PANE", "VERIFY_BACKEND", "VERIFY_HUB", "PASEO_AGENT_ID",
                  "T3CODE_THREAD_ID"):
            self.env.pop(k, None)
        self.main = self.home / "Games" / "demo"
        self.main.mkdir(parents=True)
        self.git(self.main, "init", "-q", "-b", "main")
        self.git(self.main, "commit", "-q", "--allow-empty", "-m", "init")
        self.media = self.home / "worktrees" / "demo" / "_media"

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, cwd, *args) -> str:
        return subprocess.run(["git", "-C", str(cwd), *args], check=True, env=self.env, capture_output=True,
                              text=True).stdout.strip()

    def verify(self, *args, check=True):
        r = subprocess.run([sys.executable, VERIFY, "--repo", "demo", *args], cwd=self.main, env=self.env,
                           capture_output=True, text=True, timeout=60)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def cards(self) -> dict:
        return {s["id"]: s for s in json.loads((self.media / "verify.json").read_text())["slices"]}

    def tern_new(self) -> list[list[str]]:
        calls = [json.loads(line) for line in (self.home / "tern-calls.jsonl").read_text().splitlines()]
        return [argv for argv in calls if argv[0] == "new"]

    def starts(self) -> list[list[str]]:
        log = self.home / "cli-calls.jsonl"
        calls = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
        return [a for a in calls if a[0] == "start"]

    def spawn_run(self, sid, *extra, check=True):
        """`spawn --slice SID` (the card), then its tab's spawn-run."""
        self.verify("spawn", "--pane", "5", "--title", sid, "--slice", sid, "--", "Add a rope")
        brief = self.tern_new()[-1][-1]
        return self.verify("spawn-run", "--slice", sid, *extra, "--brief", brief, check=check)

    def with_origin(self) -> Path:
        """A bare origin holding main, and a second clone that pushed one
        commit more, so only a fetch shows origin's real tip."""
        origin = self.home / "origin.git"
        subprocess.run(["git", "init", "-q", "--bare", "-b", "main", str(origin)], check=True, env=self.env)
        self.git(self.main, "remote", "add", "origin", str(origin))
        self.git(self.main, "push", "-q", "-u", "origin", "main")
        other = self.home / "other"
        subprocess.run(["git", "clone", "-q", str(origin), str(other)], check=True, env=self.env)
        self.git(other, "commit", "-q", "--allow-empty", "-m", "pushed by another session")
        self.git(other, "push", "-q", "origin", "main")
        return other

    # --- the board's New slice ---------------------------------------------

    def test_auto_slice_makes_a_named_slice_card_and_never_a_checkout_spawn(self):
        out = json.loads(self.verify("spawn", "--pane", "5", "--auto-slice", "--json", "--title",
                                     "Add a Rope!", "--", "Add a rope to the shop").stdout)
        self.assertEqual(out, {"ok": True, "id": "add-a-rope", "slice": "add-a-rope", "pane": 77})
        card = self.cards()["add-a-rope"]
        self.assertEqual((card["title"], card["status"], card["request"]), ("Add a Rope!", "working", "Add a rope to the shop"))
        self.assertFalse((self.media / "spawns.json").exists(), "no agent waits in the integration checkout")
        command = self.tern_new()[-1]
        self.assertIn("spawn-run", command)
        self.assertEqual(command[command.index("--slice") + 1], "add-a-rope")
        again = json.loads(self.verify("spawn", "--pane", "5", "--auto-slice", "--json", "--title",
                                       "Add a Rope!", "--", "Another rope").stdout)
        self.assertEqual(again["slice"], "add-a-rope-2", "a second New slice with that title gets a name of its own")
        self.assertNotEqual(self.verify("spawn", "--auto-slice", "--slice", "x", "--", "y", check=False).returncode, 0)

    def test_unnamed_spawn_still_starts_in_the_integration_checkout(self):
        out = json.loads(self.verify("spawn", "--pane", "5", "--json", "--", "Why is the shop slow?").stdout)
        self.assertEqual([e["id"] for e in json.loads((self.media / "spawns.json").read_text())], [out["id"]])
        self.assertFalse((self.media / "verify.json").exists() and self.cards(), "a question makes no slice card")
        self.assertEqual(self.tern_new()[-1][3:5], ["--cwd", str(self.main)])
        self.assertNotIn("spawn-run", self.tern_new()[-1])

    def test_auto_slice_name_skips_cards_branches_and_worktree_directories(self):
        self.git(self.main, "branch", "fix-shop-2")
        origin = self.home / "origin.git"
        subprocess.run(["git", "init", "-q", "--bare", "-b", "main", str(origin)], check=True, env=self.env)
        self.git(self.main, "remote", "add", "origin", str(origin))
        self.git(self.main, "push", "-q", "origin", "main:fix-shop-3")
        self.git(self.main, "fetch", "-q", "origin")
        (self.home / "worktrees" / "demo" / "fix-shop-4").mkdir(parents=True)
        with mock.patch.dict(os.environ, self.env):
            v = load_verify()
            board = {"slices": [{"id": "fix-shop"}]}
            self.assertEqual(v.auto_slice_name("demo", self.main, board, "Fix shop"), "fix-shop-5")
            long = v.auto_slice_name("demo", self.main, {"slices": []}, "Make every single button on the main screen glow")
            self.assertLessEqual(len(long), v.AUTO_SLICE_STEM)
            self.assertEqual(long, "make-every-single-button-on-the-main")
            self.assertEqual(v.auto_slice_name("demo", self.main, {"slices": []}, "!!! ???"), "slice")
            self.assertTrue(v.SLICE_NAME.match(v.auto_slice_name("demo", self.main, {"slices": []}, "x" * 90)))

    # --- the base spawn-run cuts the slice from ----------------------------

    def test_default_base_is_origins_integration_branch_fetched_first(self):
        other = self.with_origin()
        pushed = self.git(other, "rev-parse", "HEAD")
        self.assertNotEqual(self.git(self.main, "rev-parse", "origin/main"), pushed, "the checkout has not seen the push")
        self.spawn_run("rope")
        start = self.starts()[-1]
        self.assertEqual(start[start.index("--base") + 1], "origin/main")
        self.assertEqual(self.git(self.main, "rev-parse", "origin/main"), pushed)
        self.assertEqual(self.git(self.home / "worktrees" / "demo" / "rope", "rev-parse", "HEAD"), pushed,
                         "the slice starts from what origin holds now")
        self.assertEqual(json.loads((self.home / "omp-call.json").read_text())["cwd"],
                         str(self.home / "worktrees" / "demo" / "rope"))

    def test_a_failed_fetch_fails_the_slice_and_starts_no_agent(self):
        self.with_origin()
        self.git(self.main, "remote", "set-url", "origin", str(self.home / "gone.git"))
        r = self.spawn_run("rope", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("fetch_failed", r.stderr)
        self.assertEqual(self.starts(), [], "slice_start never ran on a stale base")
        self.assertFalse((self.home / "omp-call.json").exists())
        card = self.cards()["rope"]
        self.assertEqual(card["status"], "failed")
        self.assertTrue(card["spawn_failed"])
        self.assertIn("git fetch origin main failed", card["note"])

    def test_an_explicit_base_is_used_as_given_without_a_fetch(self):
        self.with_origin()
        self.git(self.main, "remote", "set-url", "origin", str(self.home / "gone.git"))
        self.spawn_run("rope", "--base", "main")
        start = self.starts()[-1]
        self.assertEqual(start[start.index("--base") + 1], "main")

    def test_the_brief_is_the_task_slice_start_ranks_its_package_for(self):
        self.spawn_run("rope")
        start = self.starts()[-1]
        brief = Path(start[start.index("--task-file") + 1])
        self.assertEqual(brief.parent.name, "briefs")
        self.assertEqual(brief.suffix, ".md")

    def test_a_local_only_repo_keeps_slice_starts_default(self):
        self.spawn_run("rope")
        self.assertNotIn("--base", self.starts()[-1])
        self.git(self.main, "remote", "add", "origin", str(self.home / "gone.git"))
        self.spawn_run("hook")
        self.assertNotIn("--base", self.starts()[-1], "a branch origin has no copy of stays local")


if __name__ == "__main__":
    unittest.main()
