"""`ready`'s media check in spark/verify: a slice whose diff against its base
changes UI needs a story, one that adds sounds needs clips, unless
--no-media gives a reason; other changes are not checked. A spawned worker's
card (one with a request) also needs a passing `verify checked` run on its
committed tip, and any committed conflict with main refuses `ready`.

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, and one slice worktree, ~/worktrees/demo/menu.
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest
import wave
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")
CARD = ("-c", "The shop shows prices in coins", "--test", "Open the shop")


class Media(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.env = dict(os.environ, HOME=self.home, TERN_WORKTREES=os.path.join(self.home, "worktrees"),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        self.env.pop("PI_SESSION_FILE", None)
        self.main = os.path.join(self.home, "Games", "demo")
        os.makedirs(self.main)
        self.git(self.main, "init", "-q", "-b", "main")
        self.git(self.main, "commit", "-q", "--allow-empty", "-m", "init")
        self.wt = os.path.join(self.home, "worktrees", "demo", "menu")
        self.git(self.main, "worktree", "add", "-q", "-b", "menu", self.wt)
        self.media = Path(self.home, "worktrees", "demo", "_media")
        self.verify("start", "-t", "Shop")

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, cwd, *args):
        subprocess.run(["git", "-C", cwd, *args], check=True, env=self.env, capture_output=True)

    def verify(self, *args, check=True):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=self.wt, env=self.env,
                           capture_output=True, text=True, timeout=60)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def commit(self, files):
        for rel, body in files.items():
            p = Path(self.wt, rel)
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(body) if isinstance(body, bytes) else p.write_text(body)
        self.git(self.wt, "add", "-A")
        self.git(self.wt, "commit", "-q", "-m", "change")

    def card(self):
        return json.loads((self.media / "verify.json").read_text())["slices"][0]

    def spawn_card(self):
        """Mark the card as a spawned worker's: it carries the request it was spawned with."""
        path = self.media / "verify.json"
        data = json.loads(path.read_text())
        data["slices"][0]["request"] = "Show prices in coins in the shop"
        path.write_text(json.dumps(data))

    def checked(self, *command):
        return self.verify("checked", "menu", "--", *command, check=False)

    def passes(self):
        """A real check: the committed content of the file is what the slice set out to write."""
        return (sys.executable, "-c",
                "import subprocess; assert subprocess.check_output(['git', 'show', 'HEAD:src/server/Spawn.luau']) "
                "== b'return 1\\n'")

    def fails(self):
        """A real check that fails: the tip commit changes the file, so the diff is not empty."""
        return ("git", "diff", "--exit-code", "HEAD~1", "HEAD", "--", "src/server/Spawn.luau")

    def assert_refused(self, *extra):
        r = self.verify("ready", *CARD, *extra, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.card()["status"], "working")
        return r

    def wav(self):
        path = os.path.join(self.home, "jump.wav")
        with wave.open(path, "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(8000)
            w.writeframes(b"\0\0" * 800)
        return path

    def test_ui_change_needs_a_story(self):
        self.commit({"src/ui/Shop.luau": "return {}\n", "src/ui/Shop.story.luau": "return {}\n"})
        r = self.verify("ready", *CARD, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("src/ui/Shop.luau", r.stderr)
        self.assertIn("--story src/ui/Shop.story.luau", r.stderr)
        self.assertIn("--no-media", r.stderr)
        self.assertEqual(self.card()["status"], "working")
        self.verify("ready", *CARD, "--story", "src/ui/Shop.story.luau")
        self.assertEqual(self.card()["stories"], ["src/ui/Shop.story.luau"])
        # The slice's stories stay, so a later ready without --story passes.
        self.commit({"src/client_modules/Views/Gear.luau": "return {}\n"})
        self.verify("ready", *CARD)
        self.assertEqual(self.card()["status"], "ready")

    def test_story_suggested_by_module_name(self):
        # The story came from main; the slice merged it, so only the module is in its diff.
        Path(self.main, "src", "Stories").mkdir(parents=True)
        Path(self.main, "src", "Stories", "Shop.story.luau").write_text("return {}\n")
        self.git(self.main, "add", "-A")
        self.git(self.main, "commit", "-q", "-m", "story")
        self.git(self.wt, "merge", "-q", "main")
        self.commit({"src/client_modules/UI/Shop.luau": "return {}\n"})
        r = self.verify("ready", *CARD, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("UI changed (src/client_modules/UI/Shop.luau)", r.stderr)
        self.assertIn("--story src/Stories/Shop.story.luau", r.stderr)

    def test_screenshot_or_video_satisfies_a_view_change(self):
        # Views also holds 3D views (character animation); a shot shows those.
        from PIL import Image
        self.commit({"src/client_modules/Views/CharacterAnims.luau": "return {}\n"})
        shot = os.path.join(self.home, "anims.png")
        Image.new("RGB", (64, 40), (80, 80, 160)).save(shot)
        self.verify("ready", *CARD, "--no-stories", "--shot", shot)
        self.assertEqual(self.card()["status"], "ready")

    def test_base_counts_origin_main_the_slice_merged(self):
        # origin/main is ahead of the integration checkout's main with UI work;
        # the slice merged it, so only its own server change is in its diff.
        self.git(self.main, "checkout", "-q", "-b", "upstream")
        Path(self.main, "src", "ui").mkdir(parents=True)
        Path(self.main, "src", "ui", "Hud.luau").write_text("return {}\n")
        self.git(self.main, "add", "-A")
        self.git(self.main, "commit", "-q", "-m", "hud")
        self.git(self.main, "update-ref", "refs/remotes/origin/main", "upstream")
        self.git(self.main, "checkout", "-q", "main")
        self.git(self.wt, "merge", "-q", "origin/main")
        self.commit({"src/server_modules/Systems/Spawn.luau": "return 1\n"})
        self.verify("ready", *CARD)
        self.assertEqual(self.card()["status"], "ready")

    def test_audio_change_needs_clips(self):
        self.commit({"assets/jump.ogg": b"OggS", "src/shared/Assets/MusicLobby.luau":
                     'return { Calm = "rbxassetid://123" }\n'})
        r = self.verify("ready", *CARD, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("assets/jump.ogg", r.stderr)
        self.assertIn("src/shared/Assets/MusicLobby.luau", r.stderr)
        self.assertIn("--audio FILE --audio-label NAME", r.stderr)
        self.assertNotIn("story", r.stderr)
        self.assertEqual(self.card()["status"], "working")
        self.verify("ready", *CARD, "--audio", self.wav(), "--audio-label", "Jump")
        self.assertEqual([c["label"] for c in self.card()["audio"]], ["Jump"])

    def test_sound_id_line_in_any_file(self):
        self.commit({"src/client/Door.luau": 'local SoundId = "rbxassetid://456"\n'})
        r = self.verify("ready", *CARD, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("src/client/Door.luau", r.stderr)

    def test_no_media_bypasses_and_is_recorded(self):
        self.commit({"src/ui/Shop.luau": "return {}\n", "assets/jump.ogg": b"OggS"})
        self.assertNotEqual(self.verify("ready", *CARD, "--no-media", "  ", check=False).returncode, 0)
        r = self.verify("ready", *CARD, "--no-media", "data refactor, nothing looks different")
        self.assertIn("no media: data refactor, nothing looks different", r.stdout)
        self.assertEqual(self.card()["no_media"], "data refactor, nothing looks different")
        # A later ready without --no-media is checked again.
        self.assertNotEqual(self.verify("ready", *CARD, check=False).returncode, 0)
        self.assertEqual(self.card()["no_media"], "data refactor, nothing looks different")

    def test_server_only_change_is_not_checked(self):
        self.commit({"src/server_modules/Systems/Spawn.luau": 'local id = "rbxassetid://789"\nreturn id\n'})
        self.verify("ready", *CARD)
        self.assertEqual(self.card()["status"], "ready")
        self.assertNotIn("no_media", self.card())

    def test_branch_with_no_commits_is_refused_even_with_no_media(self):
        Path(self.wt, "src").mkdir()
        Path(self.wt, "src", "Spawn.luau").write_text("return 1\n")  # untracked, never committed
        r = self.verify("ready", *CARD, "--no-media", "server-only fix", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("menu has 0 commits ahead of its merge-base with main", r.stderr)
        self.assertIn("Commit the slice's changes", r.stderr)
        self.assertEqual(self.card()["status"], "working")

    def test_uncommitted_tracked_source_is_refused(self):
        self.commit({"src/server/Spawn.luau": "return 1\n", "places/main.carbon.data/Workspace.json": "{}\n",
                     ".agents/local/notes.txt": "x\n"})
        Path(self.wt, "src/server/Spawn.luau").write_text("return 2\n")
        r = self.verify("ready", *CARD, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("1 tracked file with uncommitted changes: src/server/Spawn.luau.", r.stderr)
        self.assertNotIn("0 commits", r.stderr)
        self.assertEqual(self.card()["status"], "working")
        # Place captures, agent-local files and untracked files do not count.
        self.git(self.wt, "checkout", "--", "src/server/Spawn.luau")
        Path(self.wt, "places/main.carbon.data/Workspace.json").write_text('{"captured": true}\n')
        Path(self.wt, ".agents/local/notes.txt").write_text("y\n")
        Path(self.wt, "scratch.txt").write_text("z\n")
        self.verify("ready", *CARD)
        self.assertEqual(self.card()["status"], "ready")

    def test_spawned_card_without_a_check_is_refused(self):
        self.spawn_card()
        self.commit({"src/server/Spawn.luau": "return 1\n"})
        r = self.assert_refused()
        self.assertIn("verify checked", r.stderr)
        # --no-media skips media only, never the check.
        self.assert_refused("--no-media", "server-only fix")

    def test_spawned_card_with_a_failed_check_is_refused(self):
        self.spawn_card()
        self.commit({"src/server/Spawn.luau": "return 2\n"})
        self.assertNotEqual(self.checked(*self.passes()).returncode, 0)
        self.assert_refused()
        self.assert_refused("--no-media", "server-only fix")

    def test_spawned_card_with_a_passing_check_is_ready(self):
        self.spawn_card()
        self.commit({"src/server/Spawn.luau": "return 1\n"})
        self.assertEqual(self.checked(*self.passes()).returncode, 0)
        self.verify("ready", *CARD)
        self.assertEqual(self.card()["status"], "ready")

    def test_passing_check_still_needs_media_or_no_media(self):
        self.spawn_card()
        self.commit({"src/ui/Shop.luau": "return {}\n", "src/server/Spawn.luau": "return 1\n"})
        self.assertEqual(self.checked(*self.passes()).returncode, 0)
        r = self.assert_refused()
        self.assertIn("src/ui/Shop.luau", r.stderr)
        self.verify("ready", *CARD, "--no-media", "data refactor, nothing looks different")
        self.assertEqual(self.card()["status"], "ready")
        self.assertEqual(self.card()["no_media"], "data refactor, nothing looks different")

    def test_check_goes_stale_when_a_commit_follows_it(self):
        self.spawn_card()
        self.commit({"src/server/Spawn.luau": "return 1\n"})
        self.assertEqual(self.checked(*self.passes()).returncode, 0)
        self.commit({"src/server/Other.luau": "return 3\n"})
        self.assert_refused()
        self.assert_refused("--no-media", "server-only fix")
        # Checking the new tip makes it ready again.
        self.assertEqual(self.checked(*self.passes()).returncode, 0)
        self.verify("ready", *CARD)
        self.assertEqual(self.card()["status"], "ready")

    def test_failing_rerun_replaces_an_earlier_pass(self):
        self.spawn_card()
        self.commit({"src/server/Spawn.luau": "return 1\n"})
        self.assertEqual(self.checked(*self.passes()).returncode, 0)
        self.assertNotEqual(self.checked(*self.fails()).returncode, 0)
        self.assert_refused()
        self.assert_refused("--no-media", "server-only fix")

    def test_unspawned_card_needs_no_check(self):
        self.commit({"src/server/Spawn.luau": "return 1\n"})
        self.verify("ready", *CARD)
        self.assertEqual(self.card()["status"], "ready")

    def test_committed_conflict_with_main_is_refused_before_ready(self):
        # Neither side is spawned: a card that conflicts with main is not reviewable.
        Path(self.main, "src").mkdir()
        Path(self.main, "src", "Spawn.luau").write_text("return 'main'\n")
        self.git(self.main, "add", "-A")
        self.git(self.main, "commit", "-q", "-m", "main spawn")
        self.commit({"src/Spawn.luau": "return 'slice'\n"})
        r = self.verify("ready", *CARD, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("conflict", r.stderr.lower())
        self.assertIn("src/Spawn.luau", r.stderr)
        self.assertEqual(self.card()["status"], "working")
        r = self.verify("ready", *CARD, "--no-media", "server-only fix", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.card()["status"], "working")
        # Merging main and resolving the conflict makes the card reviewable.
        subprocess.run(["git", "-C", self.wt, "merge", "main"], env=self.env, capture_output=True)
        Path(self.wt, "src", "Spawn.luau").write_text("return 'both'\n")
        self.git(self.wt, "add", "-A")
        self.git(self.wt, "commit", "-q", "-m", "resolve")
        self.verify("ready", *CARD)
        self.assertEqual(self.card()["status"], "ready")


if __name__ == "__main__":
    unittest.main()
