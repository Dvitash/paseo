"""Game factory runs in spark/verify: `board --json` gives the factory's own
board the runs that have no repo yet (`runs`, from a cached `factory status
--json`), `verify factory answer|approve|reject` runs the factory with `--by`
the board's user and passes its words on, and the hub digest names the runs
that wait on a person.

Each test gets a private HOME with two repositories: ~/Projects/game-factory,
which holds a stand-in `factory` (bin/factory) driven by files in
FAKE_FACTORY_STATE, and ~/Games/demo. PATH holds no real factory.
"""

import getpass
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

FAKE = """#!/usr/bin/env python3
import json, os, sys, time
state = os.environ["FAKE_FACTORY_STATE"]
def has(name):
    return os.path.exists(os.path.join(state, name))
def text(name):
    with open(os.path.join(state, name)) as f:
        return f.read()
with open(os.path.join(state, "calls"), "a") as f:
    f.write(json.dumps(sys.argv[1:]) + "\\n")
if has("sleep"):
    time.sleep(float(text("sleep")))
if sys.argv[1] == "status":
    if has("fail"):
        sys.stderr.write(text("fail"))
        sys.exit(1)
    sys.stdout.write(text("status.json"))
    sys.exit(0)
if has("refuse"):
    sys.stderr.write(text("refuse"))
    sys.exit(1)
print("done: " + sys.argv[1])
"""


def iso(dt: datetime) -> str:
    return dt.astimezone(timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")


class FactoryRuns(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        self.state = self.home / "fake-state"
        self.state.mkdir()
        self.env = dict(os.environ, HOME=str(self.home), TERN_WORKTREES=str(self.home / "worktrees"),
                        PATH="/usr/bin:/bin", FAKE_FACTORY_STATE=str(self.state),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        for k in ("PI_SESSION_FILE", "TMUX", "TERN_PANE", "VERIFY_FACTORY"):
            self.env.pop(k, None)
        self.factory_repo = self.repo(self.home / "Projects" / "game-factory")
        self.demo = self.repo(self.home / "Games" / "demo")
        fake = self.factory_repo / "bin" / "factory"
        fake.parent.mkdir()
        fake.write_text(FAKE)
        fake.chmod(0o755)
        self.fake = fake
        from PIL import Image
        self.look = self.home / "runs" / "lava-crew" / "source" / "look.png"
        self.look.parent.mkdir(parents=True)
        Image.new("RGB", (1280, 720), (200, 80, 20)).save(self.look)
        self.since = datetime.now(timezone.utc) - timedelta(minutes=5)
        self.status({
            "at": iso(datetime.now(timezone.utc)), "last_tick": None,
            "runs": [
                {"slug": "lava-crew", "name": "Lava Crew", "stage": "approval", "status": "waiting-approval",
                 "repo": None, "needs": None,
                 "stages": [{"name": "brief", "state": "done", "at": None, "attempt": 1}],
                 "approval": {"wait": 1, "since": iso(self.since), "verdict": None, "by": None, "at": None, "note": None},
                 "brief": {"path": str(self.home / "runs" / "lava-crew" / "brief" / "GAME_BRIEF.md"),
                           "look": [str(self.look)], "open_decisions": 1,
                           "decisions": [{"id": "crew-coins", "question": "Who owns the coins?", "why": "Trade loop",
                                          "options": [{"value": "pool", "label": "The crew pool"},
                                                      {"value": "own", "label": "Each player"}],
                                          "default": "pool", "answer": None}]}},
                {"slug": "ore-rush", "name": "Ore Rush", "stage": "brief", "status": "running", "repo": None,
                 "needs": None, "stages": [{"name": "brief", "state": "running"}], "brief": None, "approval": None},
                {"slug": "dig-deep", "name": "Dig Deep", "stage": "approval", "status": "needs-you", "repo": None,
                 "needs": "The brief has no Shape section.", "stages": [], "brief": None, "approval": None},
                {"slug": "mole-town", "name": "Mole Town", "stage": "reference", "status": "failed", "repo": None,
                 "needs": None, "stages": [{"name": "reference", "state": "failed", "attempt": 2}],
                 "brief": None, "approval": None},
                {"slug": "built", "name": "Built", "stage": "build", "status": "running",
                 "repo": "Resin-Studios/built", "stages": [], "brief": None, "approval": None},
            ],
        })
        self.verify("init", "--cwd", str(self.factory_repo))
        self.verify("init", "--cwd", str(self.demo))

    def tearDown(self):
        self.tmp.cleanup()

    def repo(self, path: Path) -> Path:
        path.mkdir(parents=True)
        subprocess.run(["git", "init", "-q", "-b", "main", str(path)], check=True, env=self.env)
        subprocess.run(["git", "-C", str(path), "commit", "-q", "--allow-empty", "-m", "init"], check=True, env=self.env)
        return path

    def status(self, report: dict):
        (self.state / "status.json").write_text(json.dumps(report))

    def verify(self, *args, env=None, cwd=None, check=True):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=cwd or self.home, env=env or self.installed(),
                           capture_output=True, text=True, timeout=60)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def installed(self) -> dict:
        return dict(self.env, VERIFY_FACTORY=str(self.fake))

    def boards(self, env=None) -> dict:
        out = json.loads(self.verify("board", "--json", "--every", env=env).stdout)
        return {b["repo"]: b for b in out["boards"]}

    def calls(self) -> list:
        f = self.state / "calls"
        return [json.loads(line) for line in f.read_text().splitlines()] if f.exists() else []

    def test_no_factory_leaves_every_board_as_it_was(self):
        self.verify("factory-status", env=self.env)
        for b in self.boards(env=self.env).values():
            self.assertNotIn("runs", b)
            self.assertNotIn("factory_error", b)
        self.assertEqual(self.calls(), [])

    def test_runs_without_a_repo_go_on_the_factory_board_only(self):
        self.verify("factory-status")
        boards = self.boards()
        self.assertNotIn("runs", boards["demo"])
        runs = {r["slug"]: r for r in boards["game-factory"]["runs"]}
        self.assertEqual(list(runs), ["lava-crew", "ore-rush", "dig-deep", "mole-town"])
        lava = runs["lava-crew"]
        self.assertAlmostEqual(lava["waited_s"], 300, delta=30)
        still = lava["brief"]["stills"][0]
        self.assertEqual(still["path"], str(self.look))
        self.assertTrue(Path(still["thumb"]).is_file())
        self.assertEqual(runs["mole-town"]["failed_stage"], "reference")
        self.assertEqual(runs["dig-deep"]["needs"], "The brief has no Shape section.")
        self.assertNotIn("null", json.dumps(boards["game-factory"]["runs"]))

    def test_a_slow_factory_never_holds_the_board_up(self):
        self.verify("factory-status")
        cache = self.home / ".cache" / "verify" / "factory.json"
        data = json.loads(cache.read_text())
        data["at"] = 0
        cache.write_text(json.dumps(data))
        (self.state / "sleep").write_text("4")
        t = time.monotonic()
        runs = self.boards()["game-factory"]["runs"]
        self.assertLess(time.monotonic() - t, 3)
        self.assertEqual(runs[0]["slug"], "lava-crew")

    def test_a_failing_status_keeps_the_runs_and_says_why(self):
        self.verify("factory-status")
        (self.state / "fail").write_text("config.json is broken\n")
        self.verify("factory-status")
        b = self.boards()["game-factory"]
        self.assertEqual(b["factory_error"], "config.json is broken")
        self.assertEqual(b["runs"][0]["slug"], "lava-crew")

    def test_buttons_run_the_factory_as_the_board_user(self):
        by = f"--by={getpass.getuser()}"
        r = self.verify("factory", "answer", "--", "lava-crew", "crew-coins", "-own words")
        self.assertEqual(r.stdout, "done: answer\n")
        self.verify("factory", "approve", "lava-crew")
        self.verify("factory", "reject", "--note", "The hook is the ore veins", "lava-crew")
        acts = [c for c in self.calls() if c[0] != "status"]
        self.assertEqual(acts, [
            ["answer", by, "--", "lava-crew", "crew-coins", "-own words"],
            ["approve", by, "--", "lava-crew"],
            ["reject", by, "--note=The hook is the ore veins", "--", "lava-crew"],
        ])
        self.assertIn(["status", "--json"], self.calls())
        self.assertNotEqual(self.verify("factory", "reject", "lava-crew", check=False).returncode, 0)

    def test_a_refusal_passes_through_in_the_factorys_words(self):
        words = "lava-crew isn't waiting for approval. Its stage is repo and its status running.\n"
        (self.state / "refuse").write_text(words)
        r = self.verify("factory", "approve", "lava-crew", check=False)
        self.assertEqual((r.returncode, r.stderr), (1, words))

    def test_the_digest_names_runs_that_wait_on_a_person(self):
        digest = self.verify("hub-digest", cwd=self.factory_repo).stdout
        self.assertIn("- lava-crew (Lava Crew): waits for approval (asked 5m ago); 1 of 1 decisions open", digest)
        self.assertIn("- dig-deep (Dig Deep): needs a person at the approval stage: The brief has no Shape section.", digest)
        self.assertIn("- mole-town (Mole Town): failed at the reference stage", digest)
        self.assertIn("ore-rush (brief, running)", digest)
        self.assertNotIn("built", digest)
        self.assertNotIn("factory", self.verify("hub-digest", cwd=self.demo).stdout)


if __name__ == "__main__":
    unittest.main()
