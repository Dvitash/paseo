"""Tests for t3_threads.

Unit tests stand a fake in for Node and the t3 CLI, so no T3 server or provider runs.

The integration class runs only with T3_ITEST_HOME set to the T3CODE_HOME of a disposable
T3 server already running (never ~/.t3). It registers a throwaway git repository as a
project with the real t3 CLI (VERIFY_T3) and exercises the real helper. Threads are
launched, and a provider called, only with T3_ITEST_LAUNCH=1.

    python3 -m unittest test_t3_threads -v
"""

from __future__ import annotations

import json
import os
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import t3_threads as t3  # noqa: E402

THREAD = "mcp:6f1c2a7e-8a43-4b0c-9a51-2f4d1e0c9b77"

FAKE = textwrap.dedent(
    """\
    #!/usr/bin/env python3
    import json, os, sys
    request = sys.stdin.read()
    with open(os.environ["FAKE_LOG"], "a") as log:
        log.write(json.dumps({"argv": sys.argv[1:], "stdin": request}) + "\\n")
    replies = json.loads(os.environ["FAKE_REPLIES"])
    key = json.loads(request).get("tool", "batch") if sys.argv[1].endswith(".mts") else "cli"
    reply = replies[key]
    sys.stdout.write(reply.get("stdout", ""))
    sys.stderr.write(reply.get("stderr", ""))
    sys.exit(reply.get("code", 0))
    """
)


def ok(result) -> dict:
    return {"stdout": json.dumps({"ok": True, "result": result}) + "\n"}


def failed(code: str, message: str) -> dict:
    return {"stdout": json.dumps({"ok": False, "error": {"code": code, "message": message}}) + "\n", "code": 1}


class FakeBackend(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        root = Path(self.dir.name)
        fake = root / "fake"
        fake.write_text(FAKE)
        fake.chmod(fake.stat().st_mode | stat.S_IEXEC)
        self.log = root / "log.jsonl"
        self.cwd = root / "repo"
        self.cwd.mkdir()
        self.env = mock.patch.dict(
            os.environ,
            {"VERIFY_T3_NODE": str(fake), "VERIFY_T3": str(fake), "FAKE_LOG": str(self.log)},
        )
        self.env.start()
        for name in ("T3_VERIFY_PROVIDER", "T3_VERIFY_MODEL"):
            os.environ.pop(name, None)

    def tearDown(self):
        self.env.stop()
        self.dir.cleanup()

    def replies(self, **replies):
        os.environ["FAKE_REPLIES"] = json.dumps(replies)

    def requests(self) -> list[dict]:
        if not self.log.exists():
            return []
        return [json.loads(line) for line in self.log.read_text().splitlines()]


class Ids(unittest.TestCase):
    def test_thread_ids_and_panes(self):
        self.assertTrue(t3.is_thread_id(THREAD))
        self.assertTrue(t3.is_thread_id("6f1c2a7e-8a43-4b0c-9a51-2f4d1e0c9b77"))
        for bad in ("", "-x", "a b", "../x", "a/b", "x;rm", "x" * 201, None, 3):
            self.assertFalse(t3.is_thread_id(bad), bad)
        self.assertEqual(t3.pane(THREAD), f"t3:{THREAD}")
        self.assertEqual(t3.thread_of(f"t3:{THREAD}"), THREAD)
        self.assertIsNone(t3.thread_of("%12"))
        self.assertIsNone(t3.thread_of("t3:a b"))
        with self.assertRaises(t3.T3Error) as raised:
            t3.pane("a/b")
        self.assertEqual(raised.exception.code, "invalid_id")

    def test_thinking_options(self):
        self.assertEqual(t3.thinking_options("codex", "high"), {"reasoningEffort": "high"})
        self.assertEqual(t3.thinking_options("claudeAgent", "low"), {"effort": "low"})
        self.assertEqual(t3.thinking_options("claudeAgent", ""), {})
        self.assertEqual(t3.thinking_options(None, "high"), {})


class Launch(FakeBackend):
    launched = {"threadId": THREAD, "projectId": "p", "runId": "r", "status": "queued", "link": "x"}

    def test_binds_cwd_and_passes_model_options_and_files(self):
        self.replies(t3_thread_launch=ok(self.launched))
        result = t3.launch(
            str(self.cwd), "do it", title=" Slice ", provider="codex", model="gpt-5",
            options={"reasoningEffort": "high"}, files=["/tmp/a.png"],
        )
        self.assertEqual(result["threadId"], THREAD)
        self.assertNotIn("link", result)
        request = json.loads(self.requests()[0]["stdin"])
        self.assertEqual(request["cwd"], os.path.realpath(self.cwd))
        self.assertEqual(request["files"], ["/tmp/a.png"])
        self.assertEqual(request["args"]["title"], "Slice")
        self.assertNotIn("runtimeMode", request["args"])
        self.assertEqual(
            request["args"]["modelSelection"],
            {"instanceId": "codex", "model": "gpt-5", "options": [{"id": "reasoningEffort", "value": "high"}]},
        )

    def test_no_provider_uses_project_default(self):
        self.replies(t3_thread_launch=ok(self.launched))
        t3.launch(str(self.cwd), "go", title="t")
        self.assertNotIn("modelSelection", json.loads(self.requests()[0]["stdin"])["args"])

    def test_env_default_provider_and_model(self):
        os.environ.update(T3_VERIFY_PROVIDER="claudeAgent", T3_VERIFY_MODEL="claude-sonnet-4-6")
        self.replies(t3_thread_launch=ok(self.launched))
        t3.launch(str(self.cwd), "go", title="t")
        t3.launch(str(self.cwd), "go", title="t", provider="codex", model="gpt-5")
        first, second = (json.loads(r["stdin"])["args"]["modelSelection"] for r in self.requests())
        self.assertEqual(first, {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"})
        self.assertEqual(second, {"instanceId": "codex", "model": "gpt-5"})

    def test_provider_without_model_picks_favorite(self):
        capabilities = {"providers": [
            {"providerInstanceId": "claudeAgent", "models": [{"id": "a"}, {"id": "b", "favorite": True}]},
        ]}
        self.replies(orchestrator_capabilities=ok(capabilities), t3_thread_launch=ok(self.launched))
        t3.launch(str(self.cwd), "go", title="t", provider="claudeAgent")
        launch = json.loads(self.requests()[1]["stdin"])
        self.assertEqual(launch["args"]["modelSelection"], {"instanceId": "claudeAgent", "model": "b"})

    def test_provider_without_models_explains(self):
        capabilities = {"providers": [
            {"providerInstanceId": "codex", "models": [], "constraints": ["refresh token was already used"]},
        ]}
        self.replies(orchestrator_capabilities=ok(capabilities))
        with self.assertRaises(t3.T3Error) as raised:
            t3.launch(str(self.cwd), "go", title="t", provider="codex")
        self.assertEqual(raised.exception.code, "model_unavailable")
        self.assertIn("refresh token", str(raised.exception))

    def test_refuses_bad_input_before_calling(self):
        for kwargs in ({"title": " "}, {"title": "t", "options": {"effort": "low"}}):
            with self.assertRaises(t3.T3Error):
                t3.launch(str(self.cwd), "go", **kwargs)
        with self.assertRaises(t3.T3Error):
            t3.launch(str(self.cwd / "missing"), "go", title="t")
        self.assertEqual(self.requests(), [])

    def test_server_failure_keeps_code(self):
        self.replies(t3_thread_launch=failed("invalid_request", "worktreePath must be one of the project's git worktrees."))
        with self.assertRaises(t3.T3Error) as raised:
            t3.launch(str(self.cwd), "go", title="t")
        self.assertEqual(raised.exception.code, "invalid_request")


class ReadStopSend(FakeBackend):
    detail = {
        "threadId": THREAD, "projectId": "p", "title": "Slice", "status": "running",
        "activeRunId": "r2", "latestRunId": "r2", "pendingRequestCount": 1,
        "worktreePath": "/w", "branch": "slice/x", "providerInstanceId": "claudeAgent",
        "model": "claude-opus-5-5", "runtimeMode": "full-access", "archived": False,
        "updatedAt": "2026-12-17T00:00:00.000Z",
    }

    def test_read_normalizes(self):
        self.replies(t3_thread_read=ok({"thread": self.detail, "recentRuns": [], "items": []}))
        state = t3.read(THREAD)
        self.assertEqual(
            {k: state[k] for k in ("status", "running", "waiting", "cwd", "branch", "provider", "archived", "error")},
            {"status": "running", "running": True, "waiting": True, "cwd": "/w", "branch": "slice/x",
             "provider": "claudeAgent", "archived": False, "error": None},
        )

    def test_read_failed_run_reports_error(self):
        thread = {**self.detail, "status": "failed", "activeRunId": None, "pendingRequestCount": 0}
        self.replies(t3_thread_read=ok({"thread": thread, "recentRuns": [], "items": []}))
        state = t3.read(THREAD)
        self.assertFalse(state["running"])
        self.assertEqual(state["error"], "Run failed.")

    def test_read_many_keeps_each_threads_outcome(self):
        other = "mcp:00000000-0000-4000-8000-000000000000"
        gone = "mcp:11111111-1111-4111-8111-111111111111"
        results = [
            {"ok": True, "result": {"thread": self.detail}},
            {"ok": False, "error": {"code": "thread_not_found", "message": "No thread."}},
            {"ok": False, "error": {"code": "unavailable", "message": "Busy."}},
        ]
        self.replies(batch=ok(results))
        states = t3.read_many([THREAD, gone, other, "bad id", THREAD])
        self.assertEqual(states[THREAD]["status"], "running")
        self.assertIsNone(states[gone])
        self.assertEqual(states[other].code, "unavailable")
        self.assertEqual(states["bad id"].code, "invalid_id")
        requests = self.requests()
        self.assertEqual(len(requests), 1)
        sent = json.loads(requests[0]["stdin"])["calls"]
        self.assertEqual([c["args"]["threadId"] for c in sent], [THREAD, gone, other])
        self.assertTrue(all(c["tool"] == "t3_thread_read" for c in sent))

    def test_read_many_whole_run_failure_marks_every_thread(self):
        self.replies(batch=failed("ThreadServerNotRunningError", "No running T3 Code server."))
        states = t3.read_many([THREAD, "x y"])
        self.assertEqual(states[THREAD].code, "ThreadServerNotRunningError")
        self.assertEqual(states["x y"].code, "invalid_id")

    def test_read_many_without_valid_ids_runs_nothing(self):
        self.assertEqual(t3.read_many([]), {})
        t3.read_many(["a b"])
        self.assertEqual(self.requests(), [])

    def test_read_missing_thread_is_none(self):
        self.replies(t3_thread_read=failed("thread_not_found", "No thread."))
        self.assertIsNone(t3.read(THREAD))

    def test_read_rejects_bad_id_without_calling(self):
        with self.assertRaises(t3.T3Error):
            t3.read("x y")
        self.assertEqual(self.requests(), [])

    def test_stop_uses_stop_button(self):
        self.replies(t3_thread_interrupt=ok({"threadId": THREAD, "runId": None, "status": "no_active_run"}))
        self.assertEqual(t3.stop(THREAD)["status"], "no_active_run")
        self.assertEqual(json.loads(self.requests()[0]["stdin"])["args"], {"threadId": THREAD, "stop": True})

    def test_send_uses_cli_with_stdin(self):
        self.replies(cli={"stdout": json.dumps({"threadId": THREAD, "delivery": "queued"}) + "\n"})
        self.assertEqual(t3.send(THREAD, "next --flag")["delivery"], "queued")
        request = self.requests()[0]
        self.assertEqual(request["argv"], ["thread", "send", THREAD, "-", "--json"])
        self.assertEqual(request["stdin"], "next --flag")

    def test_send_failure(self):
        self.replies(cli={"stderr": "Thread x was not found.\n", "code": 1})
        with self.assertRaises(t3.T3Error) as raised:
            t3.send(THREAD, "hi")
        self.assertEqual(raised.exception.code, "thread_not_found")

    def test_unreadable_output_and_timeout(self):
        self.replies(t3_thread_read={"stdout": "boom", "code": 1})
        with self.assertRaises(t3.T3Error) as raised:
            t3.read(THREAD)
        self.assertEqual(raised.exception.code, "bad_output")
        with mock.patch.object(t3, "_GRACE", 0), mock.patch.object(
            t3.subprocess, "run", side_effect=t3.subprocess.TimeoutExpired("node", 1)
        ):
            with self.assertRaises(t3.T3Error) as raised:
                t3.read(THREAD, timeout=1)
        self.assertEqual(raised.exception.code, "timeout")

    def test_missing_binary(self):
        os.environ["VERIFY_T3_NODE"] = "/nonexistent/node"
        with self.assertRaises(t3.T3Error) as raised:
            t3.read(THREAD)
        self.assertEqual(raised.exception.code, "cli_missing")


@unittest.skipUnless(os.environ.get("T3_ITEST_HOME"), "set T3_ITEST_HOME to a disposable T3 server's home")
class Integration(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        home = os.environ["T3_ITEST_HOME"]
        if os.path.realpath(home) == os.path.realpath(Path.home() / ".t3"):
            raise unittest.SkipTest("T3_ITEST_HOME must not be the live ~/.t3")
        cls.env = mock.patch.dict(os.environ, {"T3CODE_HOME": home})
        cls.env.start()
        cls.dir = tempfile.TemporaryDirectory()
        root = Path(cls.dir.name)
        cls.repo, cls.worktree, cls.other = root / "repo", root / "slice", root / "other"
        git = lambda *args: subprocess.run(["git", *args], check=True, capture_output=True)  # noqa: E731
        git("init", "-q", "-b", "main", str(cls.repo))
        git("-C", str(cls.repo), "-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "init")
        git("-C", str(cls.repo), "worktree", "add", "-q", "-b", "slice/x", str(cls.worktree))
        cls.other.mkdir()
        t3_cli = t3._executable("VERIFY_T3", str(Path.home() / ".local" / "bin" / "t3"))
        subprocess.run([t3_cli, "project", "add", str(cls.repo), "--title", "t3-threads-itest"], check=True, capture_output=True)

    @classmethod
    def tearDownClass(cls):
        cls.env.stop()
        cls.dir.cleanup()

    def test_missing_thread(self):
        self.assertIsNone(t3.read("mcp:00000000-0000-4000-8000-000000000000"))
        with self.assertRaises(t3.T3Error) as raised:
            t3.stop("mcp:00000000-0000-4000-8000-000000000000")
        self.assertEqual(raised.exception.code, "thread_not_found")

    def test_folder_outside_projects_is_refused(self):
        with self.assertRaises(t3.T3Error) as raised:
            t3.launch(str(self.other), "hi", title="nope", provider="claudeAgent", model="x")
        self.assertEqual(raised.exception.code, "ThreadProjectNotFoundError")

    @unittest.skipUnless(os.environ.get("T3_ITEST_LAUNCH"), "set T3_ITEST_LAUNCH=1 to run a provider")
    def test_launch_in_worktree_read_send_stop(self):
        launched = t3.launch(str(self.worktree), "Reply with OK only.", title="itest")
        tid = launched["threadId"]
        self.assertTrue(t3.is_thread_id(tid))
        state = t3.read(tid)
        self.assertEqual(os.path.realpath(state["cwd"]), os.path.realpath(self.worktree))
        self.assertIn(t3.send(tid, "Reply with OK again.")["delivery"], ("started", "queued", "steered", "answered"))
        self.assertIn(t3.stop(tid)["status"], ("interrupt_requested", "no_active_run", "completed", "interrupted"))


if __name__ == "__main__":
    unittest.main()
