"""The board watcher's delta protocol and transcript tails in spark/verify.

`board-wait --delta --since V` answers with patches to version V of every
board (wire_diff, applied by wire_apply / apply_board_delta and the Herdr
board's applyPatch), every board whole when V is unknown; the watcher follows
live transcripts by their appended lines (LiveTail). A board-wait without
--delta still gets the whole snapshot.
"""

import importlib.machinery
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from datetime import datetime, timezone
from pathlib import Path

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
VERIFY = os.path.join(ROOT, "verify")
BOARD_WAIT = os.path.join(ROOT, "board-wait")

_loader = importlib.machinery.SourceFileLoader("verify_delta_mod", VERIFY)
v = importlib.util.module_from_spec(importlib.util.spec_from_loader("verify_delta_mod", _loader))
_loader.exec_module(v)


def iso(ago: float) -> str:
    return datetime.fromtimestamp(time.time() - ago, timezone.utc).isoformat().replace("+00:00", "Z")


def slice_(sid, status="working"):
    return {"id": sid, "title": sid.upper(), "status": status, "updated": iso(60), "base": "main", "history": []}


def roundtrip(test, old, new):
    """The patch from old to new, checked to rebuild new from old."""
    settled = v.wire_settle(new, old)
    p = v.wire_diff(old, settled)
    test.assertEqual(old if p is None else v.wire_apply(old, p), new)
    return p


class Wire(unittest.TestCase):
    def test_ages_go_on_the_wire_as_the_time_they_count_from(self):
        out = v.wire_encode({"idle_s": 30, "slices": [{"id": "a", "updated_ago": 5}],
                             "trace": {"calls": [[12, 2, "bash"]], "user": [40], "ends": [3]}}, 1000)
        self.assertEqual(out, {"idle_s@": 970, "slices": [{"id": "a", "updated_ago@": 995}],
                               "trace": {"@": 1, "calls": [[988, 2, "bash"]], "user": [960], "ends": [997]}})

    def test_one_changed_card_patches_only_that_card(self):
        old = {"repo": "demo", "slices": [{"id": "a", "status": "working"}, {"id": "b", "status": "ready"}]}
        new = {"repo": "demo", "slices": [{"id": "a", "status": "working"}, {"id": "b", "status": "approved"}]}
        p = roundtrip(self, old, new)
        self.assertEqual(p, {"d": {"slices": {"i": {"m": {"b": {"d": {"status": {"=": "approved"}}}}}}}})

    def test_a_deleted_card_and_a_new_order_travel_as_ids(self):
        old = {"slices": [{"id": "a", "n": 1}, {"id": "b", "n": 2}, {"id": "c", "n": 3}]}
        new = {"slices": [{"id": "c", "n": 3}, {"id": "a", "n": 1}]}
        p = roundtrip(self, old, new)
        self.assertEqual(p, {"d": {"slices": {"i": {"o": ["c", "a"]}}}})

    def test_a_deleted_key_is_named(self):
        self.assertEqual(roundtrip(self, {"a": 1, "ask": {"text": "?"}}, {"a": 1}), {"d": {}, "x": ["ask"]})

    def test_a_growing_list_sends_only_its_new_end_and_a_new_front_only_its_head(self):
        old = {"calls": [[1, "x"], [2, "y"], [3, "z"]]}
        p = roundtrip(self, old, {"calls": [[2, "y"], [3, "z"], [4, "w"]]})
        self.assertEqual(p, {"d": {"calls": {"l": [1, 2, [[4, "w"]]]}}})
        p = roundtrip(self, old, {"calls": [[0, "n"], [1, "x"], [2, "y"], [3, "z"]]})
        self.assertEqual(p, {"d": {"calls": {"p": [[[0, "n"]], 3, []]}}})

    def test_a_time_read_a_second_later_is_no_change(self):
        old = {"idle_s@": 1000, "trace": {"@": 1, "calls": [[990, 2, "bash"]], "user": [], "ends": []}}
        new = {"idle_s@": 1001, "trace": {"@": 1, "calls": [[991, 2, "bash"]], "user": [], "ends": []}}
        self.assertIs(v.wire_settle(new, old), old)
        self.assertIsNone(v.wire_diff(old, v.wire_settle(new, old)))

    def test_answers_apply_in_order_and_a_full_one_starts_over(self):
        s = v.apply_board_delta(None, {"version": 1, "full": True, "repos": ["a", "b"],
                                       "b": {"a": {"=": {"repo": "a", "n": 1}}, "b": {"=": {"repo": "b", "n": 1}}}})
        s = v.apply_board_delta(s, {"version": 2, "full": False, "repos": ["a", "b"], "b": {"a": {"d": {"n": {"=": 2}}}}})
        self.assertEqual(s["boards"], {"a": {"repo": "a", "n": 2}, "b": {"repo": "b", "n": 1}})
        # A board gone from repos is dropped.
        s = v.apply_board_delta(s, {"version": 3, "full": False, "repos": ["a"], "b": {}})
        self.assertEqual(list(s["boards"]), ["a"])
        s = v.apply_board_delta(s, {"version": 9, "full": True, "repos": ["c"], "b": {"c": {"=": {"repo": "c"}}}})
        self.assertEqual((s["version"], s["boards"]), (9, {"c": {"repo": "c"}}))


def call(i, name="bash", intent=None):
    return {"type": "message", "timestamp": iso(0), "message": {"role": "assistant", "stopReason": "toolUse", "content": [
        {"type": "toolCall", "id": f"c{i}", "name": name, "arguments": {"i": intent or f"step {i}", "command": "true"}}]}}


class Tail(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.path = Path(self.tmp.name) / "t.jsonl"
        self.write([{"type": "session", "timestamp": iso(30)}, call(1)])
        self.tail = v.LiveTail(self.path)

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, entries, mode="w"):
        with open(self.path, mode) as f:
            f.write("".join(json.dumps(e) + "\n" for e in entries))

    def intent(self):
        return self.tail.result().get("last_intent")

    def test_appended_lines_are_read_and_match_a_full_parse(self):
        self.assertEqual(self.intent(), "step 1")
        self.write([call(2)], "a")
        self.tail.update()
        self.assertEqual(self.intent(), "step 2")
        self.assertEqual(self.tail.result(), v.LiveParse(self.path).feed_all(v.transcript_tail(self.path, v.LIVE_TAIL)).result())

    def test_a_line_still_being_written_waits_for_its_end(self):
        line = json.dumps(call(2))
        with open(self.path, "a") as f:
            f.write(line[:20])
        self.tail.update()
        self.assertEqual(self.intent(), "step 1")
        with open(self.path, "a") as f:
            f.write(line[20:] + "\n")
        self.tail.update()
        self.assertEqual(self.intent(), "step 2")

    def test_a_replaced_file_is_read_again(self):
        new = Path(self.tmp.name) / "new.jsonl"
        new.write_text(json.dumps({"type": "session", "timestamp": iso(5)}) + "\n" + json.dumps(call(7, intent="fresh")) + "\n")
        os.replace(new, self.path)
        self.tail.update()
        self.assertEqual(self.intent(), "fresh")

    def test_a_file_cut_shorter_is_read_again(self):
        self.write([call(2)], "a")
        self.tail.update()
        self.write([{"type": "session", "timestamp": iso(5)}, call(3, intent="after cut")])
        self.tail.update()
        self.assertEqual(self.intent(), "after cut")


class Delta(unittest.TestCase):
    """A real watcher on a private HOME, asked by board-wait --delta."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        (self.home / "run").mkdir(mode=0o700)
        self.env = dict(os.environ, HOME=str(self.home), TERN_WORKTREES=str(self.home / "worktrees"),
                        XDG_RUNTIME_DIR=str(self.home / "run"), GIT_CONFIG_GLOBAL=os.devnull, VERIFY_WATCH_START="0",
                        VERIFY_WATCH_IDLE_S="60")
        for k in ("PI_SESSION_FILE", "TMUX", "TERN_PANE"):
            self.env.pop(k, None)
        self.write_board("demo", [slice_("s1")])
        self.write_board("other", [slice_("o1")])
        self.watch = subprocess.Popen([sys.executable, VERIFY, "board-watch"], cwd=self.home, env=self.env,
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.time() + 15
        while not self.wait("--timeout", "0", delta=False)["watch"]:
            self.assertLess(time.time(), deadline, "board-watch never answered")
            time.sleep(0.1)
        self.state = self.settle()

    def tearDown(self):
        self.watch.kill()
        self.watch.wait()
        self.tmp.cleanup()

    def write_board(self, repo, slices):
        media = self.home / "worktrees" / repo / "_media"
        media.mkdir(parents=True, exist_ok=True)
        data = {"version": 1, "repo": repo, "integration": {"path": str(self.home / "Games" / repo), "branch": "main"},
                "slices": slices}
        (media / ".verify.json.tmp").write_text(json.dumps(data))
        os.replace(media / ".verify.json.tmp", media / "verify.json")

    def wait(self, *args, delta=True, client=None) -> dict:
        cmd = [client] if client else [sys.executable, VERIFY, "board-wait"]
        r = subprocess.run(cmd + (["--delta"] if delta else []) + list(args), cwd=self.home, env=self.env,
                           capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        return json.loads(r.stdout)

    def settle(self, state=None):
        """Answers applied until one more second brings nothing."""
        msg = self.wait("--since", str(state["version"] if state else -1), "--timeout", "0")
        state = v.apply_board_delta(state, msg)
        while (msg := self.wait("--since", str(state["version"]), "--timeout", "0.7"))["version"] != state["version"]:
            state = v.apply_board_delta(state, msg)
        return state

    def ids(self, state, repo="demo"):
        return [s["id"] for s in state["boards"][repo]["slices"]]

    def test_first_and_unknown_versions_get_every_board_and_a_change_only_its_patch(self):
        first = self.wait("--since", "-1", "--timeout", "0")
        self.assertTrue(first["full"])
        self.assertTrue(self.wait("--since", "1", "--timeout", "0")["full"])
        vers = self.state["version"]
        self.write_board("demo", [slice_("s1"), slice_("s2", "ready")])
        msg = self.wait("--since", str(vers), "--timeout", "10")
        self.assertFalse(msg["full"])
        self.assertGreater(msg["version"], vers)
        self.assertEqual(list(msg["b"]), ["demo"])
        self.assertLess(len(json.dumps(msg)), len(json.dumps(first)))
        state = self.settle(v.apply_board_delta(self.state, msg))
        self.assertEqual(self.ids(state), ["s1", "s2"])
        # The patches add up to the whole boards at that version.
        whole = v.apply_board_delta(None, self.wait("--since", "-1", "--timeout", "0"))
        if whole["version"] == state["version"]:
            self.assertEqual(whole["boards"], state["boards"])

    def test_a_deleted_card_and_a_deleted_board(self):
        state = self.state
        self.assertIn("other", state["boards"])
        self.write_board("demo", [slice_("s2")])
        shutil.rmtree(self.home / "worktrees" / "other")
        deadline = time.time() + 10
        while "other" in state["boards"] or self.ids(state) != ["s2"]:
            self.assertLess(time.time(), deadline)
            state = v.apply_board_delta(state, self.wait("--since", str(state["version"]), "--timeout", "5"))
        self.assertNotIn("other", state["repos"])

    def test_a_board_wait_without_delta_still_gets_every_board_whole(self):
        self.write_board("demo", [slice_("s1"), slice_("s3")])
        self.settle(self.state)
        out = self.wait("--timeout", "0", delta=False)
        self.assertNotIn("delta", out)
        self.assertEqual([s["id"] for b in out["boards"] if b["repo"] == "demo" for s in b["slices"]], ["s1", "s3"])

    def test_the_thin_client_answers_as_verify_does(self):
        a = self.wait("--since", str(self.state["version"]), "--timeout", "0", client=BOARD_WAIT)
        b = self.wait("--since", str(self.state["version"]), "--timeout", "0")
        self.assertEqual((a["version"], a["full"], a["b"]), (b["version"], b["full"], b["b"]))


if __name__ == "__main__":
    unittest.main()
