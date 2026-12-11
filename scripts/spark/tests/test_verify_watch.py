"""The live board in spark/verify: `board-watch` keeps every board read and
publishes it under a rising version when the files behind it change
(inotify), `board-wait --since V` long-polls it, and `--poke` on a click's
command publishes that repo's board before the command returns.

Each test gets a private HOME and TERN_WORKTREES with one board, demo, written
by hand (no checkout), and its own watcher process.
"""

import importlib.machinery
import importlib.util
import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
import unittest
from datetime import datetime, timezone
from pathlib import Path
from unittest import mock

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")


def iso(ago: float) -> str:
    return datetime.fromtimestamp(time.time() - ago, timezone.utc).isoformat().replace("+00:00", "Z")


def slice_(sid, status="working"):
    return {"id": sid, "title": sid.upper(), "status": status, "updated": iso(60), "base": "main", "history": []}


class Watch(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        (self.home / "run").mkdir(mode=0o700)
        self.env = dict(os.environ, HOME=str(self.home), TERN_WORKTREES=str(self.home / "worktrees"),
                        XDG_RUNTIME_DIR=str(self.home / "run"), GIT_CONFIG_GLOBAL=os.devnull, VERIFY_WATCH_START="0", VERIFY_WATCH_IDLE_S="60")
        for k in ("PI_SESSION_FILE", "TMUX", "TERN_PANE"):
            self.env.pop(k, None)
        self.media = self.home / "worktrees" / "demo" / "_media"
        self.media.mkdir(parents=True)
        self.write_board([slice_("s1")])
        self.procs = []

    def tearDown(self):
        for p in self.procs:
            p.kill()
            p.wait()
        self.tmp.cleanup()

    def write_board(self, slices):
        data = {"version": 1, "repo": "demo", "integration": {"path": str(self.home / "Games" / "demo"), "branch": "main"},
                "slices": slices}
        tmp = self.media / ".verify.json.tmp"
        tmp.write_text(json.dumps(data))
        os.replace(tmp, self.media / "verify.json")

    def verify(self, *args):
        r = subprocess.run([sys.executable, VERIFY, *args], cwd=self.home, env=self.env, capture_output=True, text=True,
                           timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout

    def wait(self, *args) -> dict:
        return json.loads(self.verify("board-wait", *args))

    def ids(self, out: dict) -> list[str]:
        return sorted(s["id"] for b in out["boards"] if b["repo"] == "demo" for s in b["slices"])

    def start_watch(self) -> int:
        p = subprocess.Popen([sys.executable, VERIFY, "board-watch"], cwd=self.home, env=self.env,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.procs.append(p)
        deadline = time.time() + 15
        while time.time() < deadline:
            out = self.wait("--timeout", "0")
            if out["watch"]:
                # Settled: boards read since the first answer are in.
                while (again := self.wait("--since", str(out["version"]), "--timeout", "0.7"))["version"] != out["version"]:
                    out = again
                return out["version"]
            time.sleep(0.1)
        self.fail("board-watch never answered")

    def background_wait(self, since: int, timeout: float = 20) -> subprocess.Popen:
        p = subprocess.Popen([sys.executable, VERIFY, "board-wait", "--since", str(since), "--timeout", str(timeout)],
                             cwd=self.home, env=self.env, stdout=subprocess.PIPE, text=True)
        self.procs.append(p)
        return p

    def test_without_a_watcher_board_wait_reads_the_boards_itself(self):
        out = self.wait("--since", "5", "--timeout", "10")
        self.assertEqual((out["watch"], out["version"], self.ids(out)), (False, 0, ["s1"]))

    def test_a_newer_snapshot_answers_at_once_and_an_unchanged_one_after_the_timeout(self):
        v = self.start_watch()
        self.assertEqual(self.ids(self.wait("--since", str(v - 1), "--timeout", "20")), ["s1"])
        t = time.time()
        out = self.wait("--since", str(v), "--timeout", "1")
        self.assertGreaterEqual(time.time() - t, 0.9)
        self.assertEqual(out["version"], v)

    def test_a_waiting_board_hears_of_a_board_file_change(self):
        v = self.start_watch()
        p = self.background_wait(v)
        time.sleep(0.5)
        self.assertIsNone(p.poll())
        t = time.time()
        self.write_board([slice_("s1"), slice_("s2", "ready")])
        out = json.loads(p.communicate(timeout=10)[0])
        self.assertLess(time.time() - t, 2)
        self.assertGreater(out["version"], v)
        self.assertEqual(self.ids(out), ["s1", "s2"])

    def test_poke_publishes_the_change_before_the_command_returns(self):
        self.write_board([slice_("s1", "ready")])
        self.start_watch()
        self.verify("--poke", "--repo", "demo", "feedback", "s1", "make it blue")
        out = self.wait("--timeout", "0")
        s1 = next(s for b in out["boards"] for s in b["slices"] if s["id"] == "s1")
        self.assertEqual((s1["status"], s1["feedback"]), ("working", "make it blue"))

    def test_an_orchestrator_that_exits_wakes_the_waiting_board(self):
        hub = self.home / ".omp" / "agent" / "hub-sessions" / "demo" / "s.jsonl"
        hub.parent.mkdir(parents=True)
        lines = [{"type": "session", "timestamp": iso(60)},
                 {"type": "message", "timestamp": iso(50), "message": {"role": "user", "content": "Plan it"}},
                 {"type": "message", "timestamp": iso(40), "message": {"role": "assistant", "stopReason": "toolUse",
                  "content": [{"type": "toolCall", "id": "c1", "name": "bash", "arguments": {"command": "sleep 99"}}]}}]
        hub.write_text("".join(json.dumps(e) + "\n" for e in lines))
        # Held open for writing, as a running omp holds its transcript.
        holder = subprocess.Popen([sys.executable, "-c", "import sys, time\nf = open(sys.argv[1], 'a')\nprint(1, flush=True)\n"
                                   "time.sleep(120)", str(hub)], env=self.env, stdout=subprocess.PIPE)
        self.procs.append(holder)
        holder.stdout.readline()
        self.start_watch()
        out = self.wait("--timeout", "0")
        self.assertTrue(out["boards"][0]["hub"]["live"]["busy"])
        p = self.background_wait(out["version"])
        time.sleep(0.5)
        t = time.time()
        holder.kill()
        out = json.loads(p.communicate(timeout=10)[0])
        self.assertLess(time.time() - t, 3)
        self.assertFalse(out["boards"][0]["hub"]["live"]["busy"])

    def test_a_second_orchestrators_write_patches_its_side_in_the_fast_lane(self):
        side = self.home / ".omp" / "agent" / "hub-side-sessions" / "demo" / "2026-11-30T10-00-00-000Z_s.jsonl"
        side.parent.mkdir(parents=True)
        self.write_board([])
        lines = [{"type": "session", "timestamp": iso(60)},
                 {"type": "message", "timestamp": iso(50), "message": {"role": "user", "content": "Plan it"}},
                 {"type": "message", "timestamp": iso(40), "message": {"role": "assistant", "stopReason": "stop",
                  "content": [{"type": "text", "text": "Planned."}]}}]
        side.write_text("".join(json.dumps(e) + "\n" for e in lines))
        holder = subprocess.Popen([sys.executable, "-c", "import sys, time\nf = open(sys.argv[1], 'a')\nprint(1, flush=True)\n"
                                   "time.sleep(120)", str(side)], env=self.env, stdout=subprocess.PIPE)
        self.procs.append(holder)
        holder.stdout.readline()
        with mock.patch.dict(os.environ, {k: self.env[k] for k in ("HOME", "TERN_WORKTREES", "XDG_RUNTIME_DIR")}):
            loader = importlib.machinery.SourceFileLoader("spark_verify_side", VERIFY)
            spec = importlib.util.spec_from_loader(loader.name, loader)
            v = importlib.util.module_from_spec(spec)
            loader.exec_module(v)
            w = v.BoardWatch(None, v.watch_files())
            w.repos, w.views = ["demo"], {"demo": None}
            now = time.time()
            w.read_due(now, ["demo"])
            view = w.views["demo"]
            self.assertFalse(view["hub"]["sides"][0]["live"]["busy"])
            self.assertIsNotNone(v.last_active(view), "an idle game")
            self.assertIn(str(side), w.slot_paths)
            self.assertIn(str(side)[:-6], w.slot_dirs, "its subagents' folder goes the fast lane too")
            w.view_enc["demo"] = (view, v.wire_encode(view, now))
            call = {"type": "message", "timestamp": iso(0), "message": {"role": "assistant", "stopReason": "toolUse",
                    "content": [{"type": "toolCall", "id": "c1", "name": "bash", "arguments": {"i": "Building map"}}]}}
            with open(side, "a") as f:
                f.write(json.dumps({"type": "message", "timestamp": iso(0), "message": {"role": "user", "content": "Go"}}) + "\n")
                f.write(json.dumps(call) + "\n")
            self.assertTrue(w.patch("demo", {str(side)}, now))
            view, ev = w.view_enc["demo"]
            self.assertIs(view, w.views["demo"])
            self.assertTrue(view["hub"]["sides"][0]["live"]["busy"])
            self.assertTrue(ev["hub"]["sides"][0]["live"]["busy"])
            self.assertIsNone(view["hub"]["live"], "the main orchestrator's part is untouched")
            self.assertIsNone(w.active_at["demo"], "a working second orchestrator keeps the game in play")


class Events(unittest.TestCase):
    """Which boards a file event marks to read again."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        (self.home / "run").mkdir(mode=0o700)
        env = {"HOME": str(self.home), "TERN_WORKTREES": str(self.home / "worktrees"), "XDG_RUNTIME_DIR": str(self.home / "run")}
        self.media = self.home / "worktrees" / "demo" / "_media"
        (self.media / ".actions").mkdir(parents=True)
        (self.home / "worktrees" / "other").mkdir()
        with mock.patch.dict(os.environ, env):
            loader = importlib.machinery.SourceFileLoader("spark_verify_watch", VERIFY)
            spec = importlib.util.spec_from_loader(loader.name, loader)
            self.v = importlib.util.module_from_spec(spec)
            loader.exec_module(self.v)
            self.w = self.v.BoardWatch(None, self.v.watch_files())
        self.w.repos, self.w.views = ["demo"], {"demo": None}
        self.w.rules = {"demo": self.w.repo_rules("demo"), "other": self.w.repo_rules("other")}
        self.w.sync_watches()
        self.now = 1000.0

    def tearDown(self):
        self.tmp.cleanup()

    def marked(self, d, name, mask=None):
        self.w.due.clear()
        self.w.rescan_due = self.w.redecorate = False
        self.w.on_event(str(d), self.v.Inotify.CLOSE_WRITE if mask is None else mask, name, self.now)
        return self.w.due.get("demo")

    def test_codex_activity_follows_the_selected_thread_as_it_grows(self):
        v = self.v
        thread = "01234567-1234-1234-1234-0123456789ab"
        rec = {"provider": "codex", "id": "agent", "lastStatus": "running",
               "persistence": {"nativeHandle": thread}}
        path = self.home / f"rollout-demo-{thread}.jsonl"
        db = sqlite3.connect(self.home / "state_5.sqlite")
        db.execute("CREATE TABLE threads(id TEXT, rollout_path TEXT)")
        db.execute("INSERT INTO threads VALUES (?, ?)", (thread, str(path)))
        db.commit()
        db.close()

        def append(age, kind, **payload):
            with path.open("a") as stream:
                print(json.dumps({"timestamp": iso(age), "type": kind, "payload": payload}), file=stream)

        ctx = {"owner": None, "sub": None}
        v.LIVE_TAILS = {}
        with mock.patch.dict(os.environ, CODEX_HOME=str(self.home)), mock.patch.object(v, "native_slice", return_value=rec):
            self.assertIsNone(v.card_live("demo", "s1", ctx, True)["trace"])
            append(10, "event_msg", type="item_completed",
                   item={"type": "UserMessage", "content": [{"type": "text", "text": "Run tests"}]})
            append(9, "response_item", type="reasoning", summary="private")
            append(8, "response_item", type="custom_tool_call", name="exec", call_id="a",
                   input='await tools.exec_command({cmd:"npm test"})')
            part = v.card_live("demo", "s1", ctx, True)
            self.assertEqual(v.slot_files({"kind": "slice", "ctx": ctx, "file": part["live"]["file"]}), [str(path)])
            self.assertEqual(part["trace"]["user_text"], ["Run tests"])
            self.assertEqual(part["trace"]["calls"][0][1:5], [None, "bash", True, "npm test"])
            append(6, "response_item", type="custom_tool_call_output", call_id="a",
                   output=[{"type": "input_text", "text": "Process exited with code 1"}])
            append(5, "response_item", type="function_call", name="apply_patch", call_id="b", arguments="{}")
            append(4, "response_item", type="function_call_output", call_id="b", output="ok")
            append(3, "response_item", type="message", role="assistant", content=[{"type": "output_text", "text": "Fixed"}])
            append(2, "event_msg", type="task_complete")
            live = v.hub_live("demo", path, True, "agent")
            self.assertFalse(live["busy"])
            self.assertEqual(live["said"], "Fixed")
            self.assertEqual(len(live["trace"]["ends_at"]), 1)
            self.assertEqual([row[1:4] for row in live["trace"]["calls"]], [[2, "bash", False], [1, "edit", True]])
            self.assertNotIn("private", json.dumps(live))

    def test_board_files_mark_their_board_and_locks_and_temp_files_do_not(self):
        soon = self.now + self.v.WATCH_DEBOUNCE_S
        self.assertEqual(self.marked(self.media, "verify.json"), soon)
        self.assertEqual(self.marked(self.media, "quick-actions.json", self.v.Inotify.MOVED_TO), soon)
        for name in ("spawns.lock", ".verify.json.tmp", "x.tmp"):
            self.assertIsNone(self.marked(self.media, name), name)

    def test_a_quick_action_marks_on_its_state_and_on_its_runner_ending(self):
        actions = self.media / ".actions"
        self.assertIsNotNone(self.marked(actions, "a.json"))
        self.assertIsNotNone(self.marked(actions, "a.lock"))
        self.assertIsNone(self.marked(actions, "a.lock", self.v.Inotify.MODIFY))
        self.assertIsNone(self.marked(actions, "a.log", self.v.Inotify.MODIFY))

    def test_transcripts_mark_at_most_once_a_gap_and_advisors_never(self):
        hub = str(self.v.HUB_SESSIONS / "demo")
        self.w.dirs.setdefault(hub, {})["demo"] = ("transcripts", None)
        self.assertEqual(self.marked(hub, "s.jsonl", self.v.Inotify.MODIFY), self.now + self.v.WATCH_DEBOUNCE_S)
        self.w.read_at["demo"] = self.now
        self.assertEqual(self.marked(hub, "s.jsonl", self.v.Inotify.MODIFY), self.now + self.v.WATCH_TRANSCRIPT_GAP_S)
        self.assertIsNone(self.marked(hub, "__advisor.jsonl", self.v.Inotify.MODIFY))

    def test_a_session_folder_marks_for_the_sessions_shown_and_sessions_coming_or_going(self):
        sessions = str(self.v.HUB_SESSIONS / "demo")
        self.w.dirs.setdefault(sessions, {})["demo"] = ("roots", frozenset({"shown.jsonl"}))
        self.assertIsNotNone(self.marked(sessions, "shown.jsonl", self.v.Inotify.MODIFY))
        self.assertIsNone(self.marked(sessions, "other.jsonl", self.v.Inotify.MODIFY))
        self.assertIsNotNone(self.marked(sessions, "new.jsonl", self.v.Inotify.CREATE))
        self.assertIsNotNone(self.marked(sessions, "other.jsonl", self.v.Inotify.CLOSE_WRITE))

    def test_a_new_board_rescans_and_decoration_caches_redecorate(self):
        self.assertIsNone(self.marked(self.home / "worktrees" / "other" / "_media", "verify.json"))
        self.assertTrue(self.w.rescan_due)
        self.marked(self.v.FACTORY_CACHE.parent, self.v.FACTORY_CACHE.name)
        self.assertTrue(self.w.redecorate)


if __name__ == "__main__":
    unittest.main()
