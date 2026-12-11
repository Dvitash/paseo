"""Stacked slices and contact sheets in spark/verify's board JSON.

A slice whose branch holds commits another unmerged branch made gets
`stacked_on`; a slice started from another that made no commit of its own is
not something that one stacks on. A card with more than four shots gets a
contact sheet. Each test gets a private HOME and TERN_WORKTREES with one
repository, ~/Games/demo, whose main branch is `main`.
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest

from PIL import Image

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


class Stacks(unittest.TestCase):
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

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, cwd, *args):
        subprocess.run(["git", "-C", cwd, *args], check=True, env=self.env, capture_output=True)

    def verify(self, *args, cwd=None, check=True):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=cwd or self.home, env=self.env,
                           capture_output=True, text=True, timeout=60)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def slice(self, name, start="main", commit=True):
        """A slice worktree on branch `name` from `start`, on the board, with
        one commit of its own unless commit is False."""
        wt = os.path.join(self.home, "worktrees", "demo", name)
        self.git(self.main, "worktree", "add", "-q", "-b", name, wt, start)
        if commit:
            with open(os.path.join(wt, f"{name}.txt"), "w") as f:
                f.write(name)
            self.git(wt, "add", ".")
            self.git(wt, "commit", "-q", "-m", f"add {name}")
        self.verify("start", "-t", name, cwd=wt)
        return wt

    def slices(self):
        board = json.loads(self.verify("--repo", "demo", "board", "--json").stdout)["boards"][0]
        return {s["id"]: s for s in board["slices"]}

    def test_stacked_slice_names_the_branches_it_lands(self):
        self.slice("base")
        self.slice("stacked", start="base")
        self.slice("plain")
        self.slice("child", start="stacked", commit=False)
        got = self.slices()

        self.assertEqual(got["stacked"]["stacked_on"], ["base"])
        self.assertEqual((got["stacked"]["commits_ahead"], got["stacked"]["files_changed"]), (2, 2))
        self.assertNotIn("stacked_on", got["plain"])
        self.assertEqual((got["plain"]["commits_ahead"], got["plain"]["files_changed"]), (1, 1))
        self.assertNotIn("stacked_on", got["base"])
        # child made nothing yet: it stacks on stacked and base, and they
        # don't stack on it.
        self.assertEqual(sorted(got["child"]["stacked_on"]), ["base", "stacked"])

        # Once base is in main, stacked holds only its own work.
        self.git(self.main, "merge", "-q", "--no-ff", "base", "-m", "merge base")
        self.assertNotIn("stacked_on", self.slices()["stacked"])

    def card_diff(self, sid):
        """`verify diff` for a card: its JSON, and (path, add, del, new) per file."""
        d = json.loads(self.verify("--repo", "demo", "diff", sid, "--json").stdout)
        return d, [(f["path"], f["add"], f["del"], bool(f.get("new"))) for f in d["files"]]

    def write(self, wt, name, text):
        with open(os.path.join(wt, name), "w") as f:
            f.write(text)

    def sha(self, ref):
        return subprocess.run(["git", "-C", self.main, "rev-parse", ref], check=True, env=self.env,
                              capture_output=True, text=True).stdout.strip()

    def test_card_diff_counts_its_work_committed_or_not(self):
        wt = self.slice("solo")
        self.write(wt, "solo.txt", "one\ntwo\n")
        self.write(wt, "fresh.txt", "a\nb\nc\n")
        # Agent-local files are not the slice's work.
        os.makedirs(os.path.join(wt, ".agents", "local"))
        self.write(wt, ".agents/local/repo-map.md", "map\n")
        with open(os.path.join(wt, "blob.bin"), "wb") as f:
            f.write(b"\0\1\2")

        self.assertEqual(self.slices()["solo"]["diff"], {"files": 3, "add": 5, "del": 0})
        d, files = self.card_diff("solo")
        self.assertEqual(files, [("blob.bin", "bin", "0", True), ("fresh.txt", "3", "0", True),
                                 ("solo.txt", "2", "0", False)])
        # A worktree is read as its files are now, from the commit it branched at.
        self.assertEqual((d["dir"], d["range"]), (wt, self.sha("main")))

    def test_card_diff_starts_at_the_last_merge_with_main(self):
        wt = self.slice("late")
        # origin/main gains a file the local main never pulled, and the slice merges it.
        self.git(self.main, "checkout", "-q", "-b", "upstream")
        self.write(self.main, "theirs.txt", "x\n" * 50)
        self.git(self.main, "add", ".")
        self.git(self.main, "commit", "-q", "-m", "theirs")
        self.git(self.main, "update-ref", "refs/remotes/origin/main", "upstream")
        self.git(self.main, "checkout", "-q", "main")
        self.git(self.main, "branch", "-q", "-D", "upstream")
        self.git(wt, "merge", "-q", "--no-edit", "origin/main")

        self.assertEqual(self.slices()["late"]["diff"], {"files": 1, "add": 1, "del": 0})
        d, files = self.card_diff("late")
        self.assertEqual(files, [("late.txt", "1", "0", False)])
        self.assertEqual(d["against"], f"origin/main at {self.sha('origin/main')[:7]}")

        # Merged into main and then worked on again, it shows only the new work.
        self.git(self.main, "merge", "-q", "--no-ff", "late", "-m", "merge late")
        self.write(wt, "again.txt", "more\n")
        d, files = self.card_diff("late")
        self.assertEqual(files, [("again.txt", "1", "0", True)])
        self.assertEqual(d["range"], self.sha("late"))

    def test_card_diff_of_a_stacked_slice_is_its_own_work(self):
        self.slice("under")
        self.slice("over", start="under")

        got = self.slices()
        self.assertEqual(got["under"]["diff"], {"files": 1, "add": 1, "del": 0})
        self.assertEqual(got["over"]["diff"], {"files": 1, "add": 1, "del": 0})
        d, files = self.card_diff("over")
        self.assertEqual(files, [("over.txt", "1", "0", False)])
        self.assertEqual(d["against"], f"where over started, {self.sha('under')[:7]}")

    def test_many_shots_get_a_contact_sheet_and_broken_shots_are_refused(self):
        wt = self.slice("shots")
        shots = os.path.join(wt, "shots")
        os.makedirs(shots)
        paths = []
        for i in range(25):
            p = os.path.join(shots, f"shot-{i:02d}.png")
            Image.new("RGB", (64, 40), (i * 10, 80, 160)).save(p)
            paths.append(p)
        args = ["ready", "-c", "Shots show", "--test", "Look"]
        self.verify(*args, *[a for p in paths for a in ("--shot", p)], cwd=wt)
        card = self.slices()["shots"]
        self.assertEqual(len(card["shots"]), 25)
        self.assertTrue(all(s["thumb"] for s in card["shots"]))
        sheet = card["sheet"]
        self.assertTrue(sheet.startswith(os.path.join(self.home, "worktrees", "demo", "_media", "shots", ".contact")))
        with Image.open(sheet) as im:
            self.assertEqual(im.format, "JPEG")
            # Tiles large enough to read when zoomed, within the pixel budget.
            self.assertGreater(im.width, 3000)
            self.assertLess(im.width * im.height, 10_000_000)
        # The same shots reuse the sheet; a changed shot builds a new one in its place.
        self.assertEqual(self.slices()["shots"]["sheet"], sheet)
        Image.new("RGB", (64, 40), (0, 0, 0)).save(paths[0])
        os.utime(paths[0], ns=(1, 1))
        newer = self.slices()["shots"]["sheet"]
        self.assertNotEqual(newer, sheet)
        self.assertEqual(os.listdir(os.path.dirname(newer)), [os.path.basename(newer)])

        # Four shots keep the plain row.
        self.verify(*args, *[a for p in paths[:4] for a in ("--shot", p)], cwd=wt)
        self.assertNotIn("sheet", self.slices()["shots"])

        empty = os.path.join(shots, "empty.png")
        open(empty, "w").close()
        r = self.verify(*args, "--shot", empty, cwd=wt, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("empty file", r.stderr)


if __name__ == "__main__":
    unittest.main()
