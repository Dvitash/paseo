"""spark/small_images.py, the Herdr verify board's small pictures (many per call), and the
board watcher's SmallWarmer that makes them ahead. Each test gets a private HOME."""

import base64
import importlib.machinery
import importlib.util
import io
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest

from PIL import Image

SPARK = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
SCRIPT = os.path.join(SPARK, "small_images.py")


class SmallImages(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.cache = os.path.join(self.home, ".cache", "verify", "small-images")
        self.shot = self.picture("shot.png", "RGB", (1280, 720))
        self.icon = self.picture("icon.png", "RGBA", (512, 512))

    def tearDown(self):
        self.tmp.cleanup()

    def picture(self, name, mode, size, color=(40, 120, 200, 90)):
        path = os.path.join(self.home, name)
        Image.new(mode, size, color[:len(mode)]).save(path)
        return path

    def run_script(self, *paths):
        r = subprocess.run([SCRIPT, *paths], capture_output=True, text=True, env=dict(os.environ, HOME=self.home), timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        return [json.loads(line) for line in r.stdout.splitlines()]

    def decoded(self, answer):
        return Image.open(io.BytesIO(base64.b64decode(answer["data"])))

    def test_answers_each_path_in_order_as_small_webp(self):
        text = os.path.join(self.home, "notes.png")
        with open(text, "w") as f:
            f.write("not a picture")
        got = self.run_script(self.shot, os.path.join(self.home, "gone.png"), text, self.icon)
        self.assertEqual([a["path"] for a in got], [self.shot, os.path.join(self.home, "gone.png"), text, self.icon])
        shot, icon = self.decoded(got[0]), self.decoded(got[3])
        self.assertEqual((shot.format, shot.size, shot.mode), ("WEBP", (256, 144), "RGB"))
        self.assertEqual((icon.format, icon.size, icon.mode), ("WEBP", (256, 256), "RGBA"))
        self.assertEqual(got[1]["error"], "No such file or directory")
        self.assertEqual(got[2]["error"], "not a picture")

    def test_made_once_per_file_and_again_when_it_changes(self):
        self.run_script(self.shot)
        made = os.listdir(self.cache)
        self.assertEqual(len([n for n in made if n.endswith(".webp")]), 1)
        first = os.path.join(self.cache, next(n for n in made if n.endswith(".webp")))
        os.utime(first, (1, 1))
        self.run_script(self.shot)
        self.assertEqual(os.stat(first).st_mtime, 1)  # served from the cache, not made again
        time.sleep(0.01)
        Image.new("RGB", (640, 480), (200, 10, 10)).save(self.shot)
        got = self.run_script(self.shot)
        self.assertEqual(self.decoded(got[0]).size, (256, 192))
        self.assertEqual(len([n for n in os.listdir(self.cache) if n.endswith(".webp")]), 2)

    def test_past_the_budget_the_rest_come_later(self):
        sys.path.insert(0, SPARK)
        os.environ["HOME"], home = self.home, os.environ.get("HOME")
        try:
            mod = load("small_images", SCRIPT)
            got = mod.answer([self.shot, self.icon, self.shot], budget=1)
        finally:
            os.environ["HOME"] = home
            sys.path.remove(SPARK)
        self.assertIn("data", got[0])
        self.assertEqual(got[1:], [{"path": self.icon, "later": True}, {"path": self.shot, "later": True}])


class Warmer(unittest.TestCase):
    """SmallWarmer finds the pictures a publish added (only in parts that changed) and makes
    their small copies."""

    def test_warms_only_new_pictures(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = os.path.realpath(tmp)
            old_home = os.environ.get("HOME")
            os.environ["HOME"] = home
            try:
                verify = load("verify_for_warm", os.path.join(SPARK, "verify"))
                sys.modules.pop("small_images", None)
                shot = os.path.join(home, "a.png")
                Image.new("RGB", (800, 450)).save(shot)
                poster = os.path.join(home, "p.jpg")
                Image.new("RGB", (800, 450)).save(poster)
                kept = {"id": "old", "shots": [{"path": "/x/old.png", "thumb": "/x/old-t.jpg"}]}
                old = {"r": {"slices": [kept], "actions": [{"icon": "🚀"}]}}
                new = {"r": {"slices": [kept, {"id": "new", "shots": [{"path": shot, "thumb": None}],
                                               "videos": [{"poster": poster}]}], "actions": [{"icon": "🚀"}]}}
                w = verify.SmallWarmer()
                found = []
                w.walk(new["r"], old["r"], found)
                self.assertEqual(sorted(found), sorted([shot, poster]))
                w.add(new, old)
                cache = os.path.join(home, ".cache", "verify", "small-images")
                end = time.time() + 20
                while time.time() < end and len([n for n in os.listdir(cache) if n.endswith(".webp")] if os.path.isdir(cache) else []) < 2:
                    time.sleep(0.02)
                self.assertEqual(len([n for n in os.listdir(cache) if n.endswith(".webp")]), 2)
            finally:
                os.environ["HOME"] = old_home
                sys.modules.pop("small_images", None)


def load(name, path):
    loader = importlib.machinery.SourceFileLoader(name, path)
    mod = importlib.util.module_from_spec(importlib.util.spec_from_loader(name, loader))
    loader.exec_module(mod)
    return mod


if __name__ == "__main__":
    unittest.main()
