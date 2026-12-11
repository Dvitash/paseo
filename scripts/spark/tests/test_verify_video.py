"""`--video` in spark/verify: clips normalized to H.264 mp4 under
_media/<slice>/video/, their labels, and the board's `videos` (duration,
poster, story-preview URL).

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, and clips made with ffmpeg's lavfi test source.
"""

import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")
PREVIEW = "https://preview.test:1"


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", *args], check=True, capture_output=True)


def probe(path):
    r = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "stream=codec_type,codec_name,pix_fmt",
                        "-of", "json", path], check=True, capture_output=True, text=True)
    return json.loads(r.stdout)["streams"]


class Video(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.clips_tmp = tempfile.TemporaryDirectory()
        d = cls.clips_tmp.name
        cls.webm = os.path.join(d, "door.webm")
        cls.mp4 = os.path.join(d, "walk.mp4")
        cls.sound = os.path.join(d, "sound.mp4")
        src = ["-f", "lavfi", "-i", "testsrc=size=320x240:rate=10:duration=2"]
        ffmpeg(*src, "-c:v", "libvpx-vp9", "-deadline", "realtime", "-b:v", "200k", cls.webm)
        # With a sound track, which ingest drops.
        ffmpeg(*src, "-f", "lavfi", "-i", "sine=duration=2", "-c:v", "libx264", "-pix_fmt", "yuv420p",
               "-c:a", "aac", "-shortest", cls.mp4)
        ffmpeg("-f", "lavfi", "-i", "sine=duration=1", "-c:a", "aac", cls.sound)

    @classmethod
    def tearDownClass(cls):
        cls.clips_tmp.cleanup()

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.env = dict(os.environ, HOME=self.home, TERN_WORKTREES=os.path.join(self.home, "worktrees"),
                        STORY_PREVIEW_URL=PREVIEW, GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t",
                        GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        self.env.pop("PI_SESSION_FILE", None)
        self.main = os.path.join(self.home, "Games", "demo")
        os.makedirs(self.main)
        subprocess.run(["git", "init", "-q", "-b", "main", self.main], check=True, env=self.env)
        subprocess.run(["git", "-C", self.main, "commit", "-q", "--allow-empty", "-m", "init"], check=True, env=self.env)
        self.media = Path(self.home, "worktrees", "demo", "_media")
        self.verify("start", "vid", "-t", "Door")

    def tearDown(self):
        self.tmp.cleanup()

    def verify(self, *args, check=True):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=self.main, env=self.env,
                           capture_output=True, text=True, timeout=120)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def stored(self):
        board = json.loads((self.media / "verify.json").read_text())
        return next(s for s in board["slices"] if s["id"] == "vid").get("videos")

    def ready(self, *extra, check=True):
        return self.verify("ready", "vid", "-c", "The door swings open", "--test", "Walk up to the door", *extra,
                           check=check)

    def test_ready_stores_h264_mp4s_and_the_board_shows_them(self):
        out = self.ready("--video", self.webm, "--video-label", "Door opening", "--video", self.mp4).stdout
        self.assertIn("2 videos", out)
        videos = self.stored()
        self.assertEqual([v["label"] for v in videos], ["Door opening", "walk"])
        folder = self.media / "vid" / "video"
        for v, stem in zip(videos, ("door", "walk")):
            p = Path(v["path"])
            self.assertEqual(p.parent, folder)
            self.assertRegex(p.name, rf"^{stem}-[0-9a-f]{{8}}\.mp4$")
            streams = probe(str(p))
            self.assertEqual([(s["codec_type"], s["codec_name"], s["pix_fmt"]) for s in streams],
                             [("video", "h264", "yuv420p")])
            data = p.read_bytes()
            self.assertLess(data.index(b"moov"), data.index(b"mdat"), "faststart puts moov first")
        self.assertEqual(os.listdir(folder).__len__(), 2, "no temporary files left")

        board = json.loads(self.verify("--repo", "demo", "board", "--json").stdout)["boards"][0]
        view = next(s for s in board["slices"] if s["id"] == "vid")["videos"]
        self.assertEqual([v["label"] for v in view], ["Door opening", "walk"])
        for v in view:
            self.assertAlmostEqual(v["duration"], 2.0, delta=0.25)
            self.assertTrue(Path(v["poster"]).is_relative_to(self.media / ".thumbs"))
            self.assertEqual(Path(v["poster"]).read_bytes()[:2], b"\xff\xd8")
            self.assertIn("/media/demo/_media/", v["url"])

    def test_same_clip_again_reuses_its_file(self):
        self.ready("--video", self.mp4)
        first = self.stored()[0]["path"]
        mtime = os.stat(first).st_mtime_ns
        self.ready("--video", self.mp4, "--video-label", "Again")
        self.assertEqual(self.stored(), [{"path": first, "label": "Again"}])
        self.assertEqual(os.stat(first).st_mtime_ns, mtime)
        # The stored file itself is kept as it is.
        self.ready("--video", first)
        self.assertEqual(self.stored()[0]["path"], first)

    def test_refuses_files_that_are_not_videos(self):
        text = os.path.join(self.home, "notes.mp4")
        Path(text).write_text("not a video")
        empty = os.path.join(self.home, "empty.webm")
        Path(empty).write_bytes(b"")
        gif = os.path.join(self.home, "anim.gif")
        Path(gif).write_bytes(b"GIF89a")
        for path, why in ((text, "ffprobe can read"), (empty, "empty file"), (self.sound, "no video stream"),
                          (gif, "video must be"), (os.path.join(self.home, "gone.mp4"), "video not found")):
            r = self.ready("--video", path, check=False)
            self.assertEqual(r.returncode, 1, path)
            self.assertIn(why, r.stderr)
        self.assertIsNone(self.stored())
        r = self.verify("set", "vid", "--video-label", "x", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("--video-label must follow the --video it names", r.stderr)

    def test_set_and_feedback_keep_videos_unless_given(self):
        self.ready("--video", self.webm, "--video", self.mp4)
        both = self.stored()
        self.verify("set", "vid", "-c", "The door creaks")
        self.assertEqual(self.stored(), both)
        self.verify("feedback", "vid", "slower please")
        self.assertEqual(self.stored(), both)
        self.verify("set", "vid", "--video", self.mp4, "--video-label", "Walk")
        self.assertEqual(self.stored(), [{"path": both[1]["path"], "label": "Walk"}])
        self.verify("feedback", "vid", "now the door", "--video", self.webm)
        self.assertEqual(self.stored(), [{"path": both[0]["path"], "label": "door"}])
        self.ready()
        self.assertEqual(self.stored(), [], "ready replaces the videos")


if __name__ == "__main__":
    unittest.main()
