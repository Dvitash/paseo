"""verify's T3 Code backend (verify_t3.py): T3 card owners, the registry,
hubs, spawns and the overlay, against a fake t3_threads in a private HOME."""

import argparse
import importlib.machinery
import importlib.util
import io
import json
import os
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

SPARK = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
VERIFY = os.path.join(SPARK, "verify")
TID, HUB = "mcp:11111111-1111-4111-8111-111111111111", "mcp:22222222-2222-4222-8222-222222222222"


class FakeThreads(types.ModuleType):
    """t3_threads with threads in memory: {id: read() dict}."""

    class T3Error(Exception):
        pass

    def __init__(self):
        super().__init__("t3_threads")
        self.threads, self.sent, self.stopped, self.launched, self.down = {}, [], [], [], False

    def is_thread_id(self, x):
        return isinstance(x, str) and bool(x) and "/" not in x

    def thinking_options(self, provider, thinking):
        return {"effort" if provider == "claudeAgent" else "reasoningEffort": thinking} if thinking else {}

    def launch(self, cwd, prompt, *, title, provider=None, model=None, options=None, files=None, timeout=120):
        tid = f"mcp:{len(self.launched):08d}-0000-4000-8000-000000000000"
        self.launched.append({"cwd": cwd, "prompt": prompt, "title": title, "provider": provider, "model": model,
                              "options": options, "files": files})
        self.threads[tid] = {"threadId": tid, "status": "running"}
        return {"threadId": tid, "runId": "r", "projectId": "p"}

    def read(self, tid, *, timeout=30):
        return self.threads.get(tid)

    def read_many(self, tids, *, timeout=30):
        if self.down:
            raise self.T3Error("t3 is down")
        return {t: self.threads.get(t) for t in tids}

    def send(self, tid, text, *, timeout=60):
        self.sent.append((tid, text))
        return {"delivery": "queued"}

    def stop(self, tid, *, timeout=30):
        self.stopped.append(tid)
        return {"threadId": tid, "status": "interrupted"}


class T3(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(self.tmp.name)
        self.wt = self.home / "worktrees"
        env = {"HOME": str(self.home), "TERN_WORKTREES": str(self.wt)}
        for k in ("T3CODE_THREAD_ID", "VERIFY_HUB", "VERIFY_HUB_SIDE", "VERIFY_HUB_NAME", "VERIFY_BACKEND",
                  "VERIFY_T3_AUTOMATION", "VERIFY_HUB_COORDINATOR", "T3_VERIFY_PROVIDER", "T3_VERIFY_MODEL",
                  "VERIFY_T3_BY", "PI_SESSION_FILE"):
            env[k] = ""
        patch = mock.patch.dict(os.environ, env)
        patch.start()
        self.addCleanup(patch.stop)
        for k in [k for k, v in env.items() if v == ""]:
            os.environ.pop(k)
        self.fake = FakeThreads()
        mods = mock.patch.dict(sys.modules, {"t3_threads": self.fake})
        mods.start()
        self.addCleanup(mods.stop)
        loader = importlib.machinery.SourceFileLoader("spark_verify_t3_test", VERIFY)
        spec = importlib.util.spec_from_loader(loader.name, loader)
        self.v = importlib.util.module_from_spec(spec)
        loader.exec_module(self.v)
        self.t3 = self.v.t3x()
        self.t3.HUB = None
        self.addCleanup(setattr, self.t3, "HUB", None)
        self.addCleanup(self.tmp.cleanup)

    def board(self, *slices):
        p = self.v.board_path("demo")
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps({"version": 1, "repo": "demo", "integration": {"path": None, "branch": None},
                                 "slices": list(slices)}))

    def card(self, sid="s1"):
        return self.v.find(self.v.load("demo"), sid)

    def ns(self, **kw):
        return argparse.Namespace(repo="demo", cwd=str(self.home), **kw)

    def owned(self, status="ready", tid=TID, **extra):
        self.fake.threads[tid] = {"threadId": tid, "status": "idle"}
        self.board({"id": "s1", "title": "One", "status": status, "branch": "s1", "t3": tid, **extra})
        with self.t3.locked("demo") as reg:
            self.t3.record(reg, tid, role="slice", slice="s1")

    def as_hub(self):
        self.fake.threads[HUB] = {"threadId": HUB, "status": "running"}
        with self.t3.locked("demo") as reg:
            self.t3.record(reg, HUB, role="hub")
            reg["hub"] = {"threadId": HUB, "pane": f"t3:{HUB}", "stopped": False}
        os.environ["T3CODE_THREAD_ID"] = HUB
        self.t3.adopt_env()

    def test_mode_leaves_backend_and_board_alone(self):
        os.environ["VERIFY_BACKEND"] = "t3"
        self.assertTrue(self.t3.mode())
        self.assertIn(self.v.backend(), ("tern", "herdr", "paseo"))

    def test_thread_takes_card_on_start_but_not_from_set(self):
        self.board({"id": "s1", "title": "One", "status": "working", "session": "/old.jsonl"})
        os.environ["T3CODE_THREAD_ID"] = TID
        with self.v.locked("demo", self.home) as board:
            self.v.stamp_session(board, self.v.find(board, "s1"), force=False)
        self.assertNotIn("t3", self.card())
        with self.v.locked("demo", self.home) as board:
            self.v.stamp_session(board, self.v.find(board, "s1"), force=True)
        self.assertEqual(self.card()["t3"], TID)
        self.assertNotIn("session", self.card())
        self.assertEqual(self.t3.load("demo")["threads"][TID]["slice"], "s1")

    def test_hub_thread_is_a_hub_and_owns_nothing(self):
        self.board({"id": "s1", "title": "One", "status": "working"})
        self.as_hub()
        self.assertEqual(os.environ["VERIFY_HUB"], "demo")
        with self.v.locked("demo", self.home) as board:
            self.v.stamp_session(board, self.v.find(board, "s1"), force=True)
        self.assertNotIn("t3", self.card())

    def test_feedback_goes_to_owner_thread_not_notify_claim(self):
        self.owned()
        self.v.cmd_feedback(self.ns(slice="s1", text="bigger", notify=True))
        self.assertEqual(self.fake.sent[0][0], TID)
        self.assertIn("bigger", self.fake.sent[0][1])
        s = self.card()
        self.assertEqual(s["status"], "working")
        self.assertNotEqual(s.get("notify"), "pending")

    def test_feedback_to_lost_thread_starts_new_owner_in_worktree(self):
        wt = self.home / "wt"
        wt.mkdir()
        self.owned(worktree=str(wt))
        del self.fake.threads[TID]
        self.v.cmd_feedback(self.ns(slice="s1", text="redo", notify=True))
        self.assertEqual(self.fake.launched[0]["cwd"], str(wt))
        self.assertNotEqual(self.card()["t3"], TID)

    def test_approval_without_lander_is_handed_once(self):
        self.owned()
        self.v.cmd_approve(self.ns(slice="s1", text=None, notify=True, land=None))
        self.assertEqual(len(self.fake.sent), 1)
        self.assertIn("verify merged s1", self.fake.sent[0][1])
        self.assertEqual(self.card()["landing"]["state"], "handed")
        out = io.StringIO()
        with mock.patch("sys.stdout", out):
            self.v.cmd_notify_claim(self.ns(kinds="approve,feedback,message", session_file=None))
        self.assertEqual(json.loads(out.getvalue()), [])

    def test_send_fails_leaves_approval_unrecorded(self):
        self.owned()
        self.fake.threads[TID]["archived"] = True
        with self.assertRaises(SystemExit), mock.patch("sys.stderr", io.StringIO()):
            self.v.cmd_approve(self.ns(slice="s1", text=None, notify=True, land=None))
        self.assertEqual(self.card()["status"], "ready")
        self.assertEqual(self.fake.sent, [])

    def test_hub_cannot_prod_a_stopped_worker(self):
        self.owned(status="working")
        self.as_hub()
        with self.assertRaises(SystemExit), mock.patch("sys.stderr", io.StringIO()):
            self.v.cmd_msg(self.ns(slice="s1", text="go on", json=False))
        self.assertEqual(self.fake.sent, [])

    def test_hub_message_to_running_worker_is_logged_as_act(self):
        self.owned(status="working")
        self.fake.threads[TID]["status"] = "running"
        self.as_hub()
        args = self.ns(slice="s1", text="also the shop", json=True, cmd="msg")
        with mock.patch("sys.stdout", io.StringIO()):
            self.v.cmd_msg(args)
        self.t3.log_act(args)
        self.assertEqual(self.fake.sent, [(TID, "also the shop")])
        acts = (self.v.board_path("demo").parent / "t3-acts.jsonl").read_text().splitlines()
        self.assertEqual(json.loads(acts[0])["slice"], "s1")

    def test_user_stop_blocks_automation_until_user_sends(self):
        self.owned(status="working")
        self.t3.user_stop(f"t3:{TID}")
        self.assertEqual(self.fake.stopped, [TID])
        os.environ["VERIFY_HUB_COORDINATOR"] = "1"
        with self.assertRaises(SystemExit), mock.patch("sys.stderr", io.StringIO()):
            self.t3.send_pane(f"t3:{TID}", "wake")
        del os.environ["VERIFY_HUB_COORDINATOR"]
        self.t3.send_pane(f"t3:{TID}", "carry on")
        self.assertEqual(self.fake.sent, [(TID, "carry on")])
        self.assertFalse(self.t3.load("demo")["threads"][TID]["stopped"])

    def test_overlay_statuses(self):
        self.owned(status="working")
        self.fake.threads[TID].update(status="waiting")
        self.as_hub()
        view = self.t3.overlay()["repos"]["demo"]
        self.assertEqual(view["slices"]["s1"]["status"], "waiting")
        self.assertEqual(view["slices"]["s1"]["owner_pane"], f"t3:{TID}")
        self.assertEqual(view["hub"]["status"], "running")
        self.t3.set_stopped("demo", HUB, True)
        self.fake.threads[TID].update(status="interrupted")
        view = self.t3.overlay()["repos"]["demo"]
        self.assertEqual((view["hub"]["status"], view["slices"]["s1"]["status"]), ("stopped", "interrupted"))
        self.fake.down = True
        view = self.t3.overlay()["repos"]["demo"]
        self.assertEqual((view["hub"]["status"], view["slices"]["s1"]["status"]), ("stopped", "unknown"))
        self.assertIn("down", view["slices"]["s1"]["error"])

    def test_hub_dock_is_idempotent_and_restart_retires(self):
        self.board()
        args = argparse.Namespace(side=False, restart=False, follow=False)
        first = self.t3.hub(args, "demo", self.home)
        again = self.t3.hub(args, "demo", self.home)
        self.assertEqual(first["pane"], again["pane"])
        self.assertEqual(len(self.fake.launched), 1)
        self.assertEqual(self.fake.launched[0]["provider"], "codex")
        os.environ["T3_VERIFY_PROVIDER"] = "claudeAgent"
        new = self.t3.hub(argparse.Namespace(side=False, restart=True, follow=False), "demo", self.home)
        self.assertNotEqual(new["threadId"], first["threadId"])
        self.assertEqual(self.fake.stopped, [first["threadId"]])
        self.assertEqual(self.fake.launched[1]["provider"], "claudeAgent")
        reg = self.t3.load("demo")
        self.assertEqual(reg["hub"]["threadId"], new["threadId"])
        self.assertEqual(reg["threads"][first["threadId"]]["role"], "hub-retired")
        self.assertTrue(self.t3.claimed("demo"))

    def test_spawn_names_a_slice_and_dedups(self):
        self.board()
        calls = []
        args = argparse.Namespace(slice=None, json=True, provider=None, model=None, thinking=None)
        with mock.patch.object(self.v, "spawn_slice", side_effect=lambda a, *rest: calls.append(a.slice)):
            self.t3.spawn(args, "demo", self.home, "Shop Prices!", "make prices", [])
            dup = argparse.Namespace(slice=None, json=True, provider=None, model=None, thinking=None)
            with mock.patch("sys.stdout", io.StringIO()) as out:
                self.t3.spawn(dup, "demo", self.home, "Shop Prices!", "make prices", [])
        self.assertEqual(calls, ["shop-prices"])
        self.assertTrue(json.loads(out.getvalue())["duplicate"])

    def test_spawn_run_starts_one_owner_with_caller_provider(self):
        wt = self.home / "wt"
        wt.mkdir()
        self.board({"id": "s1", "title": "One", "status": "working"})
        args = argparse.Namespace(file=None, provider="claudeAgent", model=None, thinking="high", brief=None)
        with mock.patch("sys.stdout", io.StringIO()):
            self.t3.spawn_run("demo", "s1", args, wt, {"branch": "s1"}, "Build it")
            self.t3.spawn_run("demo", "s1", args, wt, {"branch": "s1"}, "Build it")
        self.assertEqual(len(self.fake.launched), 1)
        self.assertEqual(self.fake.launched[0]["options"], {"effort": "high"})
        self.assertEqual(self.card()["t3"], self.t3.load("demo")["threads"].popitem()[0])


if __name__ == "__main__":
    unittest.main()
