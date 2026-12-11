"""Cached unreleased changes in spark/verify: `verify unreleased` and `board --json`
attach commits since the last production deploy (the newest successful production
run from GitHub Actions through `gh api`, then first-parent commits on origin/main
since it), serve hits immediately from ~/.cache/verify/unreleased/<repo>.json,
refresh in the background once expired or once the repo's local target ref moves,
and keep the last good list when a refresh fails.
"""

import json
import os
import re
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")

FAKE_GH = """#!/usr/bin/env python3
import json, os, re, sys
state = os.environ["FAKE_GH_STATE"]
def path(name):
    return os.path.join(state, name)
with open(path("calls"), "a") as f:
    f.write(json.dumps(sys.argv[1:]) + "\\n")
if os.path.exists(path("fail")):
    sys.stderr.write(open(path("fail")).read())
    sys.exit(1)
m = re.search(r"/runs/(\\d+)/jobs", sys.argv[2])
name = f"jobs-{m.group(1)}.json" if m else "runs.json"
if not os.path.exists(path(name)):
    sys.stderr.write("HTTP 404: Not Found")
    sys.exit(1)
sys.stdout.write(open(path(name)).read())
"""

RELEASE_YML = """name: Release
on:
  release:
    types: [published]
jobs:
  deploy:
    name: Deploy to production
    runs-on: ubuntu-latest
"""

PUBLISH_YML = """name: Publish
on:
  push:
    branches: [production, staging]
jobs:
  publish:
    runs-on: ubuntu-latest
"""


class UnreleasedCacheTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        self.state = self.home / "gh-state"
        self.state.mkdir()
        bin_dir = self.home / "bin"
        bin_dir.mkdir()
        (bin_dir / "gh").write_text(FAKE_GH)
        (bin_dir / "gh").chmod(0o755)
        self.env = dict(
            os.environ,
            HOME=str(self.home),
            TERN_WORKTREES=str(self.home / "worktrees"),
            PATH=f"{bin_dir}:/usr/bin:/bin",
            FAKE_GH_STATE=str(self.state),
            GIT_CONFIG_GLOBAL=os.devnull,
            GIT_AUTHOR_NAME="t",
            GIT_AUTHOR_EMAIL="t@t",
            GIT_COMMITTER_NAME="t",
            GIT_COMMITTER_EMAIL="t@t",
        )
        for k in ("PI_SESSION_FILE", "TMUX", "TERN_PANE", "VERIFY_FACTORY"):
            self.env.pop(k, None)
        self.demo = self.make_repo(self.home / "Games" / "demo", "Resin-Studios/demo", {"release.yml": RELEASE_YML})
        self.quiet_repo = self.make_repo(self.home / "Games" / "quietgame")
        self.verify("init", "--cwd", str(self.demo))
        self.verify("init", "--cwd", str(self.quiet_repo))

    def tearDown(self):
        self.tmp.cleanup()

    def sh(self, *cmd: str, cwd: Path) -> str:
        return subprocess.run(cmd, cwd=cwd, env=self.env, check=True, capture_output=True, text=True).stdout.strip()

    def make_repo(self, path: Path, github: str | None = None, workflows: dict | None = None) -> Path:
        path.mkdir(parents=True)
        self.sh("git", "init", "-b", "main", cwd=path)
        for name, text in (workflows or {}).items():
            wf = path / ".github" / "workflows"
            wf.mkdir(parents=True, exist_ok=True)
            (wf / name).write_text(text)
        self.sh("git", "add", "-A", cwd=path)
        self.sh("git", "commit", "--allow-empty", "-m", "init", cwd=path)
        if github:
            # origin reads as GitHub, while fetch and push reach a local bare repo.
            url = f"https://github.com/{github}.git"
            bare = self.home / "remotes" / f"{path.name}.git"
            self.sh("git", "init", "--bare", "-b", "main", str(bare), cwd=self.home)
            self.sh("git", "remote", "add", "origin", url, cwd=path)
            self.sh("git", "config", f"url.{bare}.insteadOf", url, cwd=path)
            self.sh("git", "push", "-q", "-u", "origin", "main", cwd=path)
        return path

    def commit(self, path: Path, message: str, files: tuple[str, ...] = (), push: bool = True) -> str:
        for f in files:
            (path / f).write_text(f"{f} {time.time()}\n")
        self.sh("git", "add", "-A", cwd=path)
        self.sh("git", "commit", "--allow-empty", "-q", "-m", message, cwd=path)
        if push:
            self.sh("git", "push", "-q", "origin", "main", cwd=path)
        return self.sh("git", "rev-parse", "HEAD", cwd=path)

    def head_sha(self, path: Path) -> str:
        return self.sh("git", "rev-parse", "HEAD", cwd=path)

    def verify(self, *args, cwd: Path | None = None, env: dict | None = None, check: bool = True) -> subprocess.CompletedProcess:
        r = subprocess.run([VERIFY, *args], cwd=cwd or self.home, env=env or self.env, capture_output=True, text=True)
        if check and r.returncode != 0:
            self.fail(f"verify {args} exited {r.returncode}: {r.stderr}\n{r.stdout}")
        return r

    def write_runs(self, runs: list[dict], jobs: dict[int, list[dict]] | None = None) -> None:
        (self.state / "runs.json").write_text(json.dumps({"workflow_runs": runs}))
        for run_id, js in (jobs or {}).items():
            (self.state / f"jobs-{run_id}.json").write_text(json.dumps({"jobs": js}))

    @staticmethod
    def run_of(run_id: int, sha: str, ref: str, conclusion: str = "success") -> dict:
        return {
            "id": run_id, "head_sha": sha, "head_branch": ref, "display_title": ref, "status": "completed",
            "conclusion": conclusion, "updated_at": "2026-12-01T12:05:00Z",
            "html_url": f"https://github.com/Resin-Studios/demo/actions/runs/{run_id}",
        }

    @staticmethod
    def deploy_job(conclusion: str, name: str = "Deploy to production") -> list[dict]:
        return [
            {"name": "Gate", "conclusion": "success", "completed_at": "2026-12-01T11:58:00Z"},
            {"name": name, "conclusion": conclusion, "completed_at": "2026-12-01T12:00:00Z"},
        ]

    def calls(self) -> list[list[str]]:
        p = self.state / "calls"
        if not p.exists():
            return []
        return [json.loads(line) for line in p.read_text().splitlines() if line.strip()]

    def clear_calls(self) -> None:
        (self.state / "calls").unlink(missing_ok=True)

    def wait_for(self, pred, timeout: float = 10.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            val = pred()
            if val:
                return val
            time.sleep(0.05)
        self.fail("timed out waiting for background refresh")

    def test_since_deploy_from_deploy_job_and_board_serves_from_cache(self):
        deployed = self.head_sha(self.demo)
        self.commit(self.demo, "Fix coin save (#101)", ("a.luau", "b.luau"))
        self.commit(self.demo, "Merge pull request #7 from dvi/shop\n\nAdd shop", ("c.luau",))
        # The newest release run failed its deploy job, so the one before it is the live build.
        self.write_runs(
            [self.run_of(12, self.head_sha(self.demo), "v1.0.1"), self.run_of(11, deployed, "v1.0.0")],
            {12: self.deploy_job("failure"), 11: self.deploy_job("success", "Release / Gate and deploy to production")},
        )

        out = json.loads(self.verify("--repo", "demo", "unreleased", "--refresh", "--json").stdout)
        self.assertNotIn("error", out)
        self.assertEqual(out["kind"], "since_deploy")
        self.assertEqual(out["count"], 2)
        self.assertEqual(out["github"], "Resin-Studios/demo")
        self.assertEqual(out["target_ref"], "origin/main")
        self.assertEqual(out["deploy"]["ref"], "v1.0.0")
        self.assertEqual(out["deploy"]["sha"], deployed[:8])
        self.assertEqual(out["deploy"]["url"], "https://github.com/Resin-Studios/demo/actions/runs/11")
        self.assertEqual(out["deploy"]["at"], 1796126400.0)
        self.assertEqual([(c["title"], c.get("pr"), c["files"]) for c in out["commits"]],
                         [("Add shop", 7, 1), ("Fix coin save", 101, 2)])
        self.assertEqual(len(self.calls()), 3)

        # Board read hits cache immediately without calling gh again.
        self.clear_calls()
        board = json.loads(self.verify("board", "--json", "--every", "--focus", "demo").stdout)
        demo_b = next(b for b in board["boards"] if b["repo"] == "demo")
        self.assertEqual(demo_b["unreleased"]["count"], 2)
        self.assertEqual(len(demo_b["unreleased"]["commits"]), 2)
        self.assertEqual(self.calls(), [])

    def test_local_ref_advance_triggers_background_refresh_and_stale_preserved_on_error(self):
        deployed = self.head_sha(self.demo)
        self.write_runs([self.run_of(11, deployed, "v1.0.0")], {11: self.deploy_job("success")})
        self.commit(self.demo, "First", ("a.luau",))
        self.verify("--repo", "demo", "unreleased", "--refresh", "--json")

        # Advance origin/main; the next board call returns stale data at once and refreshes in the background.
        head2 = self.commit(self.demo, "Second", ("b.luau",))
        self.clear_calls()
        first = json.loads(self.verify("board", "--json", "--every", "--focus", "demo").stdout)
        demo_b = next(b for b in first["boards"] if b["repo"] == "demo")
        self.assertEqual(demo_b["unreleased"]["count"], 1)

        cache_file = self.home / ".cache" / "verify" / "unreleased" / "demo.json"
        refreshed = self.wait_for(lambda: json.loads(cache_file.read_text()) if json.loads(cache_file.read_text()).get("count") == 2 else None)
        self.assertEqual(refreshed["target_sha"], head2)

        # A failing refresh keeps the last good commits alongside the error.
        (self.state / "fail").write_text("HTTP 403: API rate limit exceeded")
        failed = json.loads(self.verify("--repo", "demo", "unreleased", "--refresh", "--json").stdout)
        self.assertEqual(failed["count"], 2)
        self.assertEqual(len(failed["commits"]), 2)
        self.assertIn("rate limit", failed["error"])

    def test_last_deploy_zero_count_and_quiet_repo_not_prewarmed(self):
        previous = self.head_sha(self.demo)
        self.commit(self.demo, "Shipped change", ("a.luau",))
        head = self.head_sha(self.demo)
        self.write_runs(
            [self.run_of(21, head, "v1.1.0"), self.run_of(20, previous, "v1.0.0")],
            {21: self.deploy_job("success"), 20: self.deploy_job("success")},
        )
        out = json.loads(self.verify("--repo", "demo", "unreleased", "--refresh", "--json").stdout)
        self.assertEqual(out["kind"], "last_deploy")
        self.assertEqual(out["count"], 0)
        self.assertEqual(out["deploy"]["ref"], "v1.1.0")
        self.assertEqual([c["title"] for c in out["commits"]], ["Shipped change"])

        # Quiet unfocused repo (quietgame) is not pre-warmed when focusing demo.
        self.clear_calls()
        self.verify("board", "--json", "--every", "--focus", "demo")
        time.sleep(0.3)
        self.assertFalse((self.home / ".cache" / "verify" / "unreleased" / "quietgame.json").exists())
        self.assertEqual(self.calls(), [])

    def test_repo_without_deploy_workflow_lists_recent_commits(self):
        self.commit(self.quiet_repo, "Second", push=False)
        out = json.loads(self.verify("--repo", "quietgame", "unreleased", "--refresh", "--json").stdout)
        self.assertNotIn("error", out)
        self.assertEqual(out["kind"], "no_deploy")
        self.assertEqual(out["count"], 2)
        self.assertEqual(out["target_ref"], "HEAD")
        self.assertIn("no production deploy workflow", out["note"])
        self.assertEqual(self.calls(), [])

    def test_production_branch_push_counts_successful_runs(self):
        repo = self.make_repo(self.home / "Games" / "branchy", "Sowd-Games/branchy", {"publish.yml": PUBLISH_YML})
        self.verify("init", "--cwd", str(repo))
        deployed = self.head_sha(repo)
        self.commit(repo, "Pending", ("a.luau",))
        self.write_runs([
            self.run_of(31, self.head_sha(repo), "production", "failure"),
            self.run_of(30, deployed, "production"),
        ])
        out = json.loads(self.verify("--repo", "branchy", "unreleased", "--refresh", "--json").stdout)
        self.assertEqual(out["kind"], "since_deploy")
        self.assertEqual(out["deploy"]["ref"], "production")
        self.assertEqual(out["deploy"]["sha"], deployed[:8])
        self.assertEqual([c["title"] for c in out["commits"]], ["Pending"])
        calls = self.calls()
        self.assertEqual(len(calls), 1, "a whole-run rule reads no jobs")
        self.assertTrue(re.search(r"workflows/publish\.yml/runs\?per_page=30&branch=production$", calls[0][1]))


if __name__ == "__main__":
    unittest.main()
