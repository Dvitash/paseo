"""`resolve`, `init` and boards for repositories that have none yet in
spark/verify, and the ~/Worktrees fallback for the worktrees directory.

Each test gets a private HOME with one repository, ~/Games/demo, so nothing
touches real boards.
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


class InitResolve(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.worktrees = os.path.join(self.home, "worktrees")
        self.env = dict(os.environ, HOME=self.home, TERN_WORKTREES=self.worktrees,
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        self.env.pop("PI_SESSION_FILE", None)
        self.main = self.repo("demo")

    def tearDown(self):
        self.tmp.cleanup()

    def repo(self, name):
        path = os.path.join(self.home, "Games", name)
        os.makedirs(os.path.join(path, "sub"))
        subprocess.run(["git", "init", "-q", "-b", "main", path], check=True, env=self.env)
        subprocess.run(["git", "-C", path, "commit", "-q", "--allow-empty", "-m", "init"], check=True, env=self.env)
        return path

    def verify(self, *args, cwd=None, env=None, check=True):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=cwd or self.home, env=env or self.env,
                           capture_output=True, text=True, timeout=30)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def board_file(self, repo="demo", root=None):
        return os.path.join(root or self.worktrees, repo, "_media", "verify.json")

    def test_resolve_worktree_plain_repo_and_non_git(self):
        wt = os.path.join(self.worktrees, "demo", "my-slice")
        subprocess.run(["git", "-C", self.main, "worktree", "add", "-q", "-b", "my-slice", wt], check=True, env=self.env)
        plain = os.path.join(self.home, "plain")
        os.makedirs(plain)
        paths = [wt, os.path.join(wt, "sub-missing"), os.path.join(self.main, "sub"), plain,
                 os.path.join(self.home, "gone"), "~/Games/demo"]
        out = json.loads(self.verify("resolve", *paths).stdout)
        demo = {"repo": "demo", "path": self.main}
        self.assertEqual(out, {paths[0]: demo, paths[1]: demo, paths[2]: demo, paths[3]: None, paths[4]: None,
                               paths[5]: demo})

    def test_init_creates_the_board_then_leaves_it(self):
        view = json.loads(self.verify("init", "--cwd", os.path.join(self.main, "sub")).stdout)
        self.assertEqual((view["repo"], view["slices"], view["approved_total"], view["integration"]),
                         ("demo", [], 0, {"path": self.main, "branch": "main"}))
        self.assertEqual(view["path"], self.board_file())
        with open(self.board_file()) as f:
            self.assertEqual(json.load(f)["slices"], [])
        self.verify("start", "sl", "--title", "Some work", cwd=self.main)
        with open(self.board_file()) as f:
            before = f.read()
        mtime = os.stat(self.board_file()).st_mtime_ns
        view = json.loads(self.verify("init", cwd=self.main).stdout)
        self.assertEqual([s["id"] for s in view["slices"]], ["sl"])
        with open(self.board_file()) as f:
            self.assertEqual(f.read(), before)
        self.assertEqual(os.stat(self.board_file()).st_mtime_ns, mtime)

    def test_init_outside_git_fails(self):
        plain = os.path.join(self.home, "plain")
        os.makedirs(plain)
        r = self.verify("init", "--cwd", plain, check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("not in a git repository", r.stderr)

    def test_board_in_a_board_less_repo_gives_only_its_empty_view(self):
        other = self.repo("other")
        self.verify("start", "sl", "--title", "Other work", cwd=other)
        out = json.loads(self.verify("board", "--json", "--cwd", self.main).stdout)
        self.assertEqual(out, {"active": "demo", "boards": [{
            "repo": "demo", "path": self.board_file(), "integration": {"path": self.main, "branch": "main"},
            "slices": [], "approved_total": 0, "actions": [], "copies": [], "spawns": [], "close": [],
            "hub": {"pane": None, "live": None}}]})
        self.assertFalse(os.path.exists(os.path.dirname(self.board_file())))
        # Outside any repository every board shows, as before.
        out = json.loads(self.verify("board", "--json").stdout)
        self.assertEqual((out["active"], [b["repo"] for b in out["boards"]]), (None, ["other"]))

    def test_worktrees_falls_back_to_capitalised_dir(self):
        env = dict(self.env)
        env.pop("TERN_WORKTREES")
        caps = os.path.join(self.home, "Worktrees")
        os.makedirs(caps)
        view = json.loads(self.verify("init", "--cwd", self.main, env=env).stdout)
        self.assertEqual(view["path"], self.board_file(root=caps))
        self.assertTrue(os.path.isfile(self.board_file(root=caps)))
        # With both present, ~/worktrees wins.
        os.makedirs(self.worktrees)
        view = json.loads(self.verify("init", "--cwd", self.main, env=env).stdout)
        self.assertEqual(view["path"], self.board_file())

    def new_project(self, name, check=True):
        return self.verify("new-project", name, "--json", check=check)

    def test_new_project_makes_a_repo_and_a_project_board(self):
        out = json.loads(self.new_project("  Game Factory ").stdout)
        path = os.path.join(self.home, "Projects", "game-factory")
        self.assertEqual(out, {"ok": True, "repo": "game-factory", "name": "game-factory", "path": path, "created": True})
        git = lambda *a: subprocess.run(["git", "-C", path, *a], capture_output=True, text=True, env=self.env).stdout.strip()
        self.assertEqual((git("branch", "--show-current"), git("rev-list", "--count", "HEAD"), git("log", "-1", "--format=%s")),
                         ("main", "1", "Start Game Factory"))
        with open(self.board_file("game-factory")) as f:
            board = json.load(f)
        self.assertEqual((board["kind"], board["integration"], board["slices"]),
                         ("project", {"path": path, "branch": "main"}, []))
        digest = self.verify("--repo", "game-factory", "hub-digest").stdout
        self.assertIn("game-factory verify board (a project, not a Roblox game):", digest)
        # Again: the board is left as it is and the repo gets no second commit.
        before = os.stat(self.board_file("game-factory")).st_mtime_ns
        again = json.loads(self.new_project("game factory").stdout)
        self.assertEqual((again["created"], again["path"]), (False, path))
        self.assertEqual((os.stat(self.board_file("game-factory")).st_mtime_ns, git("rev-list", "--count", "HEAD")),
                         (before, "1"))

    def test_new_project_adopts_an_existing_game_checkout(self):
        out = json.loads(self.new_project("Demo").stdout)
        self.assertEqual((out["repo"], out["path"], out["created"]), ("demo", self.main, True))
        self.assertFalse(os.path.exists(os.path.join(self.home, "Projects", "demo")))
        with open(self.board_file()) as f:
            self.assertEqual(json.load(f)["kind"], "game")
        self.assertNotIn("not a Roblox game", self.verify("--repo", "demo", "hub-digest").stdout)

    def test_new_project_refuses_bad_names_and_occupied_folders(self):
        r = self.new_project("!!!", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("needs letters or digits", r.stderr)
        occupied = os.path.join(self.home, "Projects", "notes")
        os.makedirs(occupied)
        open(os.path.join(occupied, "todo.txt"), "w").close()
        r = self.new_project("Notes", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("is not a git repository", r.stderr)
        self.assertFalse(os.path.exists(os.path.join(occupied, ".git")))
        self.assertFalse(os.path.exists(self.board_file("notes")))

    def test_icon_sets_replaces_and_clears_the_tile_icon(self):
        from PIL import Image
        wide = os.path.join(self.home, "wide.png")
        Image.new("RGBA", (300, 100), (255, 0, 0, 255)).save(wide)
        bad = os.path.join(self.home, "bad.png")
        with open(bad, "w") as f:
            f.write("not an image")
        r = self.verify("new-project", "Game Factory", "--icon", bad, check=False)
        self.assertIn("can't read", r.stderr)
        self.assertFalse(os.path.exists(os.path.join(self.home, "Projects", "game-factory")),
                         "a bad icon stops new-project before it makes anything")
        self.verify("new-project", "Game Factory", "--icon", wide)
        media = os.path.dirname(self.board_file("game-factory"))
        icon = lambda: [b.get("icon") for b in json.loads(self.verify("board", "--json", "--every").stdout)["boards"]
                        if b["repo"] == "game-factory"][0]
        first = icon()
        self.assertEqual(os.path.dirname(first), media)
        with Image.open(first) as im:
            self.assertEqual((im.format, im.size), ("JPEG", (256, 256)))
        square = os.path.join(self.home, "square.png")
        Image.new("RGB", (64, 64), (0, 0, 255)).save(square)
        self.verify("--repo", "game-factory", "icon", square)
        second = icon()
        self.assertNotEqual(first, second, "a new icon gets a new path, so the board doesn't show the cached one")
        self.assertFalse(os.path.exists(first))
        self.verify("--repo", "game-factory", "icon", "--clear")
        self.assertIsNone(icon())
        r = self.verify("--repo", "nothing-here", "icon", square, check=False)
        self.assertIn("has no board", r.stderr)


if __name__ == "__main__":
    unittest.main()
