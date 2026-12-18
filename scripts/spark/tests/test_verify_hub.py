"""The verify board as an agent hub, in spark/verify: `live` on open slices
(parsed from omp transcripts, cached) with its omp-like `chat`, `msg`,
spawned tabs (`spawns`), the orchestrator (`hub`), the board's Resume tab
(`resume-tab`) and owner tabs to close after `merged`/`drop` (`close`).

Each test gets a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, and a fake `tern` on PATH whose `ls --json` prints
~/tern-ls.json. A helper process with TERN_PANE set holds the main session
transcript open, as a running omp in a Tern pane does.
"""

import hashlib
import importlib.machinery
import importlib.util
import io
import json
import os
import subprocess
import shutil
import sys
import tempfile
import time
import unittest
from unittest import mock
from datetime import datetime, timezone
from pathlib import Path

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")
PANE = 4242


def load_verify():
    """spark/verify as a module, run as at import under the current environment."""
    loader = importlib.machinery.SourceFileLoader("spark_verify", VERIFY)
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


def iso(ago: float) -> str:
    return datetime.fromtimestamp(time.time() - ago, timezone.utc).isoformat().replace("+00:00", "Z")


def msg(role, content, ago, **extra):
    return {"type": "message", "timestamp": iso(ago), "message": {"role": role, "content": content, **extra}}


class HubModel(unittest.TestCase):
    def test_malformed_slice_suggests_exact_id_without_sending(self):
        verify = load_verify()
        args = verify.argparse.Namespace(repo="demo", cwd=None, slice="mastery-reloads signore",
                                         provider="omp", model="vendor/model", thinking="high", prompt="Continue")
        agents = [("mastery-reloads", "a", {})]
        with mock.patch.object(verify, "slice_agents", return_value=agents), \
             mock.patch.object(verify, "load", return_value=None), \
             mock.patch.object(verify, "paseo_request") as request, \
             mock.patch("sys.stderr", new_callable=io.StringIO) as err:
            with self.assertRaises(SystemExit):
                verify.cmd_hub_models(args)
            self.assertIn("Closest active IDs: mastery-reloads.", err.getvalue())
            request.assert_not_called()

    def run_models(self, records, card, **settings):
        """cmd_hub_models for slice `lane` against these daemon records and board card."""
        verify = load_verify()
        args = verify.argparse.Namespace(**{"repo": "demo", "cwd": None, "slice": "lane", "provider": None,
                                            "model": None, "thinking": None, "prompt": None, **settings})
        board = {"slices": [{"id": "lane", **card}]}
        with mock.patch.object(verify, "paseo_agents", return_value=records), \
             mock.patch.object(verify, "load", return_value=board), \
             mock.patch.object(verify, "guard_hub_write") as guard, \
             mock.patch.object(verify, "paseo_request", return_value={}) as request, \
             mock.patch("sys.stderr", new_callable=io.StringIO) as err, mock.patch("sys.stdout", new_callable=io.StringIO):
            try:
                verify.cmd_hub_models(args)
            except SystemExit:
                pass
        return request, guard, err.getvalue()

    @staticmethod
    def record(role, repo="demo", slice=None, provider="omp", handle="/s/owner.jsonl", **extra):
        labels = {"verify": "1", "verify_role": role, "verify_repo": repo, **({"verify_slice": slice} if slice else {})}
        return {"labels": labels, "provider": provider, "persistence": {"nativeHandle": handle}, **extra}

    def test_spawn_owning_the_slice_by_session_is_found_without_a_slice_label(self):
        records = {"spawn": self.record("spawn"), "other": self.record("slice", slice="other")}
        request, _, _ = self.run_models(records, {"session": "/s/owner.jsonl"})
        self.assertEqual({k: request.call_args.kwargs[k] for k in ("agentId", "role", "session")},
                         {"agentId": "spawn", "role": "spawn", "session": "/s/owner.jsonl"})

    def test_a_spawn_switched_off_omp_is_found_by_the_session_it_kept(self):
        kept = {"previousSessions": [{"provider": "omp", "nativeHandle": "/s/owner.jsonl"}]}
        request, _, _ = self.run_models({"spawn": self.record("spawn", provider="codex", handle="thread", **kept)},
                                        {"session": "/s/owner.jsonl"})
        self.assertEqual(request.call_args.kwargs["agentId"], "spawn")

    def test_only_an_exact_repo_role_and_session_owner_is_used(self):
        card = {"session": "/s/owner.jsonl"}
        for label, rec in {
            "another repo": self.record("spawn", repo="other"),
            "a hub": self.record("hub"),
            "another session": self.record("spawn", handle="/s/else.jsonl"),
            "archived": self.record("spawn", archivedAt="2026-12-01T00:00:00Z"),
            "another slice's agent": self.record("slice", slice="other"),
            "a native spawn without that session": self.record("spawn", provider="codex"),
        }.items():
            with self.subTest(label):
                request, _, err = self.run_models({"x": rec}, card)
                request.assert_not_called()
                self.assertIn("found 0", err)

    def test_two_owners_of_one_session_are_refused(self):
        records = {"a": self.record("spawn"), "b": self.record("slice", slice="lane")}
        request, _, err = self.run_models(records, {"session": "/s/owner.jsonl"})
        request.assert_not_called()
        self.assertIn("found 2", err)

    def test_a_spawn_owned_write_keeps_every_write_protection(self):
        records = {"spawn": self.record("spawn")}
        card = {"session": "/s/owner.jsonl", "notify": "pending"}
        request, guard, err = self.run_models(records, card, model="m")
        guard.assert_called_once()
        request.assert_not_called()
        self.assertIn("approval waiting", err)
        recovering = {"spawn": self.record("spawn", crashRecovery={"status": "pending"})}
        request, _, err = self.run_models(recovering, {"session": "/s/owner.jsonl"}, prompt="Continue")
        request.assert_not_called()
        self.assertIn("recovering", err)
        request, _, _ = self.run_models(records, {"session": "/s/owner.jsonl"}, model="m")
        self.assertEqual(request.call_args.kwargs["role"], "spawn")

    def test_a_card_session_nobody_owns_fails_closed_despite_a_slice_label(self):
        records = {"agent": self.record("slice", slice="lane", handle="/s/else.jsonl")}
        for settings in ({}, {"model": "m"}):
            request, guard, err = self.run_models(records, {"session": "/s/owner.jsonl"}, **settings)
            request.assert_not_called()
            guard.assert_not_called()
            self.assertIn("found 0", err)

    def test_a_card_without_a_session_still_uses_its_slice_label(self):
        records = {"agent": self.record("slice", slice="lane", handle="/s/else.jsonl")}
        request, _, _ = self.run_models(records, {})
        self.assertEqual((request.call_args.kwargs["agentId"], request.call_args.kwargs["role"]), ("agent", "slice"))

    def test_a_previous_session_match_keeps_the_stop_protections_on_writes(self):
        kept = {"previousSessions": [{"provider": "omp", "nativeHandle": "/s/owner.jsonl"}]}
        card = {"session": "/s/owner.jsonl", "status": "working"}
        for label, extra, hub in (("idle", {"lastStatus": "idle"}, "1"), ("closed", {"lastStatus": "closed"}, "1"),
                                  ("recovering", {"crashRecovery": {"status": "checking"}}, None)):
            with self.subTest(label), mock.patch.dict(os.environ, {"VERIFY_HUB": hub} if hub else {}):
                rec = self.record("spawn", provider="codex", handle="thread", **kept, **extra)
                request, _, err = self.run_models({"spawn": rec}, card, model="m")
                request.assert_not_called()
                self.assertIn("stopped or recovering", err)
        with mock.patch.dict(os.environ, {"VERIFY_HUB": "1"}):
            rec = self.record("spawn", provider="codex", handle="thread", lastStatus="running", **kept)
            request, _, _ = self.run_models({"spawn": rec}, card, model="m")
            request.assert_called_once()
            # Inspecting an idle owner stays allowed.
            rec["lastStatus"] = "idle"
            request, _, _ = self.run_models({"spawn": rec}, card)
            request.assert_called_once()


class Trace(unittest.TestCase):
    """The board's waterfall (`trace`) holds every call, message and turn end
    the transcript keeps, however old; a slice merges in its owner session
    only from the turn that spawned its subagent."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        with mock.patch.dict(os.environ, HOME=str(self.home), TERN_WORKTREES=str(self.home / "worktrees")):
            self.v = load_verify()

    def tearDown(self):
        self.tmp.cleanup()

    def trace(self, name, entries):
        path = self.home / f"{name}.jsonl"
        path.write_text("".join(json.dumps(e) + "\n" for e in entries))
        return self.v.live_view("demo", path, "session", None, False, None)["trace"]

    @staticmethod
    def call(cid, name, ago, result_ago, done_ago=None):
        """A tool call and its result, and the turn's final reply when `done_ago`."""
        out = [msg("assistant", [{"type": "toolCall", "id": cid, "name": name, "arguments": {}}], ago, stopReason="toolUse"),
               msg("toolResult", [{"type": "text", "text": "ok"}], result_ago, toolCallId=cid, toolName=name)]
        if done_ago is not None:
            out.append(msg("assistant", [{"type": "text", "text": "Done"}], done_ago, stopReason="stop"))
        return out

    def two_old_turns(self):
        # The first prompt comes long before its first call: more than the think time and slack.
        return [msg("user", "Build the map", 10800), *self.call("c1", "bash", 9000, 8990, 8980),
                msg("user", "Again", 7200), *self.call("c2", "read", 7190, 7185, 7180)]

    def test_a_trace_keeps_every_event_however_old(self):
        t = self.trace("old", self.two_old_turns())
        self.assertEqual([c[6] for c in t["calls"]], ["bash", "read"])
        self.assertEqual(t["user_text"], ["Build the map", "Again"])
        self.assertEqual(len(t["ends_at"]), 2)
        self.assertAlmostEqual(t["span"], 10800 - 7180, delta=2)

    def test_a_trace_cut_to_its_newest_calls_keeps_messages_and_ends_from_the_oldest_call_kept(self):
        with mock.patch.object(self.v, "TRACE_CALLS", 1):
            t = self.trace("cut", self.two_old_turns())
        self.assertEqual([c[6] for c in t["calls"]], ["read"])
        self.assertEqual(t["user_text"], ["Again"])
        self.assertEqual(len(t["ends_at"]), 1)

    def test_a_slice_merges_its_owner_session_from_the_turn_that_spawned_its_subagent(self):
        own = self.trace("owner", [
            msg("user", "Fix the shop", 9000), *self.call("o1", "edit", 8990, 8980, 8970),
            msg("user", "Build the grapple", 4000),
            msg("assistant", [{"type": "toolCall", "id": "o2", "name": "task", "arguments": {}}], 3700, stopReason="toolUse"),
            msg("toolResult", [{"type": "text", "text": "ok"}], 100, toolCallId="o2", toolName="task"),
            *self.call("o3", "bash", 90, 80, 70)])
        sub = self.trace("sub", [msg("user", "Grapple brief", 3690), *self.call("s1", "lsp", 3600, 3500, 3400)])
        t = self.v.slice_trace(own, sub)
        self.assertEqual([c[6] for c in t["calls"]], ["task", "lsp", "bash"])
        self.assertEqual(t["user_text"], ["Build the grapple", "Grapple brief"])
        self.assertEqual(len(t["ends_at"]), 2, "the owner's earlier turn end stays out")


class Hub(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        bin_dir = self.home / "bin"
        bin_dir.mkdir()
        (bin_dir / "tern").write_text('#!/bin/sh\n[ "$1" = ls ] && cat "$HOME/tern-ls.json"\n')
        (bin_dir / "tern").chmod(0o755)
        self.set_tern_panes([])
        self.env = dict(os.environ, HOME=str(self.home), TERN_WORKTREES=str(self.home / "worktrees"),
                        PATH=f"{bin_dir}:{os.environ['PATH']}", GIT_CONFIG_GLOBAL=os.devnull,
                        GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        for k in ("PI_SESSION_FILE", "TMUX", "TERN_PANE"):
            self.env.pop(k, None)
        self.main = self.home / "Games" / "demo"
        self.main.mkdir(parents=True)
        self.git("init", "-q", "-b", "main")
        self.git("commit", "-q", "--allow-empty", "-m", "init")
        self.media = self.home / "worktrees" / "demo" / "_media"
        self.sdir = self.home / ".omp" / "agent" / "sessions" / "-Games-demo"
        self.sdir.mkdir(parents=True)
        self.session = self.sdir / "2026-11-23T10-00-00-000Z_main.jsonl"
        self.write(self.session, [{"type": "title", "title": "\U000f0001 Demo orchestrator"},
                                  {"type": "session", "timestamp": iso(3600), "cwd": str(self.main)}])
        self.holders = []

    def tearDown(self):
        for p in self.holders:
            p.kill()
            p.wait()
        self.tmp.cleanup()

    def git(self, *args):
        subprocess.run(["git", "-C", str(self.main), *args], check=True, env=self.env, capture_output=True)

    def write(self, path: Path, entries: list, append=False):
        path.parent.mkdir(parents=True, exist_ok=True)
        with open(path, "a" if append else "w") as f:
            for e in entries:
                f.write(json.dumps(e) + "\n")

    def set_tern_panes(self, panes):
        blocks = [{"id": p, "title": "t", "cwd": "/", "program": "omp", "args": [], "live": True} for p in panes]
        (self.home / "tern-ls.json").write_text(json.dumps(
            {"sessions": [{"id": 1, "name": "S", "tabs": [{"id": 9, "number": 1, "blocks": blocks}]}], "detached": []}))

    def run_session(self, pane=PANE, resumed=False):
        """A process running the main transcript in Tern pane `pane`, like omp:
        holding it open, or (`resumed`) an idle `omp --resume FILE` that has
        not opened it yet."""
        code = ("import sys, time\nprint(1, flush=True)\ntime.sleep(120)" if resumed else
                "import sys, time\nf = open(sys.argv[1])\nprint(1, flush=True)\ntime.sleep(120)")
        argv = [sys.executable, "-c", code, *(["--resume"] if resumed else []), str(self.session)]
        p = subprocess.Popen(argv, env=dict(self.env, TERN_PANE=str(pane)), stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)

    def hold(self, *files, pane=None):
        """A process holding `files` open, as a running omp holds its session
        and its subagents' transcripts, in Tern pane `pane` when given."""
        env = dict(self.env, TERN_PANE=str(pane)) if pane is not None else self.env
        p = subprocess.Popen([sys.executable, "-c", "import sys, time\nfs = [open(a) for a in sys.argv[1:]]\n"
                              "print(1, flush=True)\ntime.sleep(120)", *map(str, files)], env=env, stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)

    def verify(self, *args, session=True, check=True):
        env = dict(self.env, PI_SESSION_FILE=str(self.session)) if session else self.env
        r = subprocess.run([sys.executable, VERIFY, "--repo", "demo", *args], cwd=self.main, env=env,
                           capture_output=True, text=True, timeout=60)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def board(self):
        return json.loads(self.verify("board", "--json").stdout)["boards"][0]

    def slices(self):
        return {s["id"]: s for s in self.board()["slices"]}

    def board_file(self):
        return json.loads((self.media / "verify.json").read_text())


class Live(Hub):
    def setUp(self):
        super().setUp()
        from PIL import Image

        buf = io.BytesIO()
        Image.new("RGB", (1600, 900), (200, 40, 40)).save(buf, "PNG")
        data = buf.getvalue()
        self.sha = hashlib.sha256(data).hexdigest()
        blobs = self.home / ".omp" / "agent" / "blobs"
        blobs.mkdir(parents=True)
        (blobs / f"{self.sha}.png").write_bytes(data)  # omp's sidecar name
        self.shot = self.home / "progress.png"
        self.shot.write_bytes(data)
        self.agent = self.sdir / self.session.stem / "Grapple.jsonl"
        self.write(self.agent, [
            {"type": "session", "timestamp": iso(900), "cwd": str(self.main)},
            msg("user", [{"type": "text", "text": "Build the grapple in worktrees/demo/grapple"}], 900, attribution="agent"),
            msg("assistant", [{"type": "text", "text": "Starting."}], 890, stopReason="stop"),
            {"type": "custom_message", "customType": "irc", "timestamp": iso(600),
             "content": '<irc from="parent" agent="Main">\nAlso add a cooldown\n</irc>'},
            msg("assistant", [{"type": "text", "text": "Planning the cooldown."},
                              {"type": "toolCall", "id": "t1", "name": "todo", "arguments": {"op": "init"}, "intent": "Planning"}],
                590, stopReason="toolUse"),
            msg("toolResult", [{"type": "text", "text": "ok"}], 589, toolCallId="t1", toolName="todo",
                details={"phases": [{"name": "A", "tasks": [{"content": "Rope physics", "status": "completed"},
                                                            {"content": "Cooldown timer", "status": "in_progress"},
                                                            {"content": "Playtest", "status": "pending"}]}]}),
            msg("assistant", [{"type": "toolCall", "id": "t2", "name": "read", "arguments": {"path": str(self.shot)},
                               "intent": "Looking at the playtest shot"}], 60, stopReason="toolUse"),
            msg("toolResult", [{"type": "text", "text": "Read image"},
                               {"type": "image", "data": f"blob:sha256:{self.sha}", "mimeType": "image/png"}],
                58, toolCallId="t2", toolName="read"),
            msg("assistant", [{"type": "toolCall", "id": "t3", "name": "bash",
                               "arguments": {"command": "lune run playtest   --long"}}], 20, stopReason="toolUse"),
        ])
        self.verify("start", "grapple", "--title", "Grapple hook", "--agent", "Grapple")

    def test_live_is_the_owner_session_once_its_agent_finished_and_it_works_on(self):
        with open(self.agent, "a") as fh:
            fh.write(json.dumps(msg("assistant", [{"type": "text", "text": "Grapple built."}], 10, stopReason="stop")) + "\n")
        self.write(self.session, [{"type": "session", "timestamp": iso(900), "cwd": str(self.main)},
                                  msg("user", "Build the grapple", 900),
                                  msg("assistant", [{"type": "toolCall", "id": "m1", "name": "bash", "arguments": {"command": "lune run check"},
                                                     "intent": "Running the full check"}], 5, stopReason="toolUse")])
        live = self.slices()["grapple"]["live"]
        self.assertEqual((live["source"], live["busy"]), ("subagent", False), "no omp runs the session")
        self.run_session()
        live = self.slices()["grapple"]["live"]
        self.assertEqual((live["source"], live["busy"], live["intent"], live["pane"]), ("session", True, "Running the full check", PANE))
        # Its own turn over, the card shows the agent again.
        with open(self.session, "a") as fh:
            fh.write(json.dumps(msg("assistant", [{"type": "text", "text": "Ready."}], 0, stopReason="stop")) + "\n")
        live = self.slices()["grapple"]["live"]
        self.assertEqual((live["source"], live["busy"]), ("subagent", False))

    def test_live_from_a_busy_subagent_transcript(self):
        self.run_session()
        live = self.slices()["grapple"]["live"]
        self.assertEqual((live["source"], live["name"], live["file"]), ("subagent", "Grapple", str(self.agent)))
        self.assertTrue(live["busy"])
        self.assertTrue(595 <= live["turn_s"] <= 700, live["turn_s"])  # since the IRC message woke it
        self.assertEqual(live["intent"], "Looking at the playtest shot")
        self.assertEqual(live["todo"], {"done": 1, "total": 3, "current": "Cooldown timer", "phases": [
            {"name": "A", "tasks": [{"content": "Rope physics", "status": "completed"},
                                    {"content": "Cooldown timer", "status": "in_progress"},
                                    {"content": "Playtest", "status": "pending"}]}]})
        self.assertEqual([(s["tool"], s["text"]) for s in live["steps"]],
                         [("bash", "lune run playtest --long"), ("read", "Looking at the playtest shot"), ("todo", "Planning")])
        self.assertEqual(live["said"], "Planning the cooldown.")
        [img] = live["images"]
        self.assertEqual((img["id"], img["path"], img["label"]), (self.sha[:12], str(self.shot), "progress.png"))
        self.assertTrue(img["thumb"].startswith(str(self.media / ".thumbs" / "live-")))
        from PIL import Image
        with Image.open(img["thumb"]) as im:
            self.assertEqual((im.format, im.size), ("PNG", (1600, 900)), "live images keep their native size")
        self.assertEqual(live["pane"], PANE)
        self.assertEqual([(c["role"], c["text"]) for c in live["chat"]],
                         [("user", "Build the grapple in worktrees/demo/grapple"), ("assistant", "Starting."),
                          ("user", "Also add a cooldown"), ("assistant", "Planning the cooldown.")])
        # The tool-only messages of that turn join its entry, with the image the read returned.
        last = live["chat"][-1]
        self.assertEqual([(t["name"], t["text"]) for t in last["tools"]],
                         [("todo", "Planning"), ("read", "Looking at the playtest shot"), ("bash", "lune run playtest --long")])
        self.assertEqual([(i["thumb"], i["path"]) for i in last["images"]], [(img["thumb"], str(self.shot))])
        self.assertTrue(all(c["tools"] == [] and c["images"] == [] for c in live["chat"][:3]))
        self.assertEqual(self.slices()["grapple"]["session"], str(self.session))

    def test_chat_reads_like_omp(self):
        self.verify("start", "solo", "--title", "Solo work")
        self.write(self.session, [
            msg("user", [{"type": "text", "text": "<system-reminder>\nx\n</system-reminder>\nLook at this [Image #1]"},
                         {"type": "image", "data": f"blob:sha256:{self.sha}", "mimeType": "image/png"}], 300),
            {"type": "custom_message", "customType": "image-attachment", "timestamp": iso(299), "content": "attached"},
            msg("assistant", [{"type": "thinking", "thinking": "hm"}], 290, stopReason="toolUse"),
            msg("assistant", [{"type": "toolCall", "id": "a", "name": "bash", "arguments": {"command": "ls"}}], 280,
                stopReason="toolUse"),
            msg("toolResult", [{"type": "text", "text": "ok"}], 279, toolCallId="a", toolName="bash"),
            msg("assistant", [{"type": "toolCall", "id": "b", "name": "grep", "arguments": {"pattern": "x"}, "intent": "Finding x"}],
                270, stopReason="toolUse"),
            msg("assistant", [{"type": "text", "text": "x" * 2500}], 260, stopReason="stop"),
            {"type": "custom_message", "customType": "verify-notify", "timestamp": iso(250), "content": "board note"},
            msg("assistant", [{"type": "toolCall", "id": "c", "name": "read", "arguments": {"path": "/x"}}], 240,
                stopReason="toolUse"),
        ], append=True)
        chat = self.slices()["solo"]["live"]["chat"]
        self.assertEqual([(c["role"], len(c["text"]), [t["name"] for t in c["tools"]], len(c["images"])) for c in chat],
                         [("user", len("Look at this [Image #1]"), [], 1),
                          ("assistant", 0, ["bash", "grep"], 0),
                          ("assistant", 2000, [], 0),
                          ("assistant", 0, ["read"], 0)])
        self.assertEqual(chat[0]["text"], "Look at this [Image #1]")
        self.assertEqual(chat[1]["tools"][1], {"name": "grep", "text": "Finding x"})
        self.assertTrue(chat[0]["images"][0]["thumb"].endswith(".png"))
        self.assertTrue(all(isinstance(c["ago"], int) for c in chat))

    def test_a_closed_session_is_not_busy(self):
        live = self.slices()["grapple"]["live"]
        self.assertFalse(live["busy"])
        self.assertIsNone(live["turn_s"])
        self.assertIsNone(live["intent"])

    def test_parse_is_cached_until_the_transcript_changes(self):
        self.slices()
        # The board parses other transcripts too (the orchestrator's): this is the agent's.
        cache = self.home / ".cache" / "verify" / "live" / f"{hashlib.sha1(str(self.agent).encode()).hexdigest()[:20]}.json"
        c = json.loads(cache.read_text())
        c["live"]["said"] = "from the cache"
        cache.write_text(json.dumps(c))
        self.assertEqual(self.slices()["grapple"]["live"]["said"], "from the cache")
        self.write(self.agent, [msg("assistant", [{"type": "text", "text": "Done: cooldown works."}], 1, stopReason="stop")],
                   append=True)
        live = self.slices()["grapple"]["live"]
        self.assertEqual(live["said"], "Done: cooldown works.")
        self.assertFalse(live["busy"])

    def test_session_source_without_an_agent(self):
        self.verify("start", "solo", "--title", "Solo work")
        self.write(self.session, [msg("user", "<system-reminder>\nx\n</system-reminder>\nFix the shop", 30),
                                  msg("assistant", [{"type": "text", "text": "Fixed."}], 10, stopReason="stop")], append=True)
        live = self.slices()["solo"]["live"]
        self.assertEqual((live["source"], live["name"]), ("session", "Demo orchestrator"))
        self.assertEqual([(c["role"], c["text"]) for c in live["chat"]], [("user", "Fix the shop"), ("assistant", "Fixed.")])
        self.assertIsNone(live["pane"])


class Shots(Hub):
    """A working card's `live_shots`: the pictures its agent's tools made
    (never pasted ones), near repeats left out, and the Studio peeks."""

    def setUp(self):
        super().setUp()
        from PIL import Image, ImageDraw

        self.blobs = self.home / ".omp" / "agent" / "blobs"
        self.blobs.mkdir(parents=True)

        def picture(name, draw):
            im = Image.new("RGB", (320, 180), (20, 20, 20))
            draw(ImageDraw.Draw(im))
            path = self.home / name
            im.save(path)
            return path

        self.ramp = picture("ramp.png", lambda d: [d.line([(x, 0), (x, 180)], fill=(x * 255 // 320,) * 3) for x in range(320)])
        # The ramp with one pixel changed: the same picture to the eye.
        self.ramp2 = picture("ramp2.png", lambda d: ([d.line([(x, 0), (x, 180)], fill=(x * 255 // 320,) * 3) for x in range(320)],
                                                      d.point((5, 5), fill=(255, 0, 0))))
        self.bars = picture("bars.png", lambda d: [d.rectangle([x, 0, x + 19, 180], fill=(230, 230, 230)) for x in range(0, 320, 40)])
        self.pasted = picture("herdr-paste-1.png", lambda d: d.ellipse([40, 40, 200, 160], fill=(0, 200, 0)))

    def blob(self, path: Path) -> str:
        data = path.read_bytes()
        sha = hashlib.sha256(data).hexdigest()
        (self.blobs / f"{sha}.png").write_bytes(data)
        return f"blob:sha256:{sha}"

    def test_card_shows_the_pictures_its_tools_made(self):
        image = lambda p: {"type": "image", "data": self.blob(p), "mimeType": "image/png"}
        self.write(self.session, [
            msg("user", [{"type": "text", "text": "Look"}, image(self.pasted)], 300),
            msg("assistant", [{"type": "toolCall", "id": "c1", "name": "mcp__robloxstudio_capture_screenshot",
                               "arguments": {"i": "Framing the lobby"}}], 200, stopReason="toolUse"),
            msg("toolResult", [image(self.ramp)], 199, toolCallId="c1", toolName="mcp__robloxstudio_capture_screenshot"),
            msg("assistant", [{"type": "toolCall", "id": "c2", "name": "bash",
                               "arguments": {"command": "verify_capture --worktree .", "i": "Capturing the slide"}}], 150,
                stopReason="toolUse"),
            msg("toolResult", [{"type": "text", "text": f"saved {self.ramp2}"}], 149, toolCallId="c2", toolName="bash"),
            msg("assistant", [{"type": "toolCall", "id": "c3", "name": "read", "arguments": {"path": str(self.bars)}}], 100,
                stopReason="toolUse"),
            msg("toolResult", [image(self.bars)], 99, toolCallId="c3", toolName="read"),
            msg("assistant", [{"type": "toolCall", "id": "c4", "name": "read", "arguments": {"path": str(self.pasted)}}], 50,
                stopReason="toolUse"),
            msg("toolResult", [image(self.pasted)], 49, toolCallId="c4", toolName="read"),
        ], append=True)
        self.verify("start", "lobby", "--title", "Lobby")
        self.run_session()
        card = self.slices()["lobby"]
        shots = card["live_shots"]
        # ramp2 is the ramp again; the pasted picture never counts, read or sent.
        self.assertEqual([(s["tool"], s["intent"]) for s in shots],
                         [("capture_screenshot", "Framing the lobby"), ("read", str(self.bars))])
        self.assertTrue(195 <= shots[0]["ago"] <= 260 and 95 <= shots[1]["ago"] <= 160, [s["ago"] for s in shots])
        self.assertTrue(shots[1]["path"].startswith(str(self.media / ".thumbs" / "live-full-")), "the bytes the read returned")
        for s in shots:
            self.assertTrue(os.path.isfile(s["path"]) and s["thumb"].startswith(str(self.media / ".thumbs" / "live-shot-")))
        self.assertNotIn("shots", card["live"], "the card carries its shots itself")
        # The near repeat stays out on the next poll too (hashes come from the cache).
        self.assertEqual(len(self.slices()["lobby"]["live_shots"]), 2)

    def test_a_different_picture_after_a_repeat_is_kept(self):
        image = lambda p: {"type": "image", "data": self.blob(p), "mimeType": "image/png"}
        entries = []
        for i, p in enumerate([self.ramp, self.ramp2, self.bars, self.ramp]):
            entries += [msg("assistant", [{"type": "toolCall", "id": f"s{i}", "name": "scene_shot", "arguments": {}}],
                            100 - i * 10, stopReason="toolUse"),
                        msg("toolResult", [image(p)], 99 - i * 10, toolCallId=f"s{i}", toolName="scene_shot")]
        self.write(self.session, entries, append=True)
        self.verify("start", "lobby", "--title", "Lobby")
        self.run_session()
        shots = self.slices()["lobby"]["live_shots"]
        self.assertEqual([s["tool"] for s in shots], ["scene_shot"] * 3, "ramp, bars, ramp: only ramp2 repeats its neighbour")

    def test_peek_saves_a_studio_shot_on_the_card(self):
        wt = self.home / "worktrees" / "demo" / "peeky"
        self.git("worktree", "add", "-q", "-b", "peeky", str(wt))
        self.verify("start", "peeky", "--title", "Peeky")
        fake = self.home / "fake-peek.py"
        fake.write_text("import shutil, sys, json\n"
                        f"shutil.copy({str(self.bars)!r}, sys.argv[2])\n"
                        "print(json.dumps({'ok': True, 'path': sys.argv[2]}))\n")
        self.env["VERIFY_PEEK"] = f"{sys.executable} {fake}"
        out = json.loads(self.verify("peek", "peeky", "--json").stdout)
        self.assertTrue(out["path"].startswith(str(self.media / "peeky" / "peek" / "")))
        [shot] = self.slices()["peeky"]["live_shots"]
        self.assertEqual((shot["tool"], shot["path"]), ("peek", out["path"]))
        fake.write_text("import json\nprint(json.dumps({'ok': False, 'reason': 'no_studio', "
                        "'message': 'No Studio running for this worktree'}))\nraise SystemExit(1)\n")
        r = self.verify("peek", "peeky", check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("No Studio running", r.stderr)
        self.assertEqual(len(list((self.media / "peeky" / "peek").glob("*.png"))), 1, "a failed peek leaves no file")
        r = self.verify("peek", "lobby-none", check=False)
        self.assertIn("no card lobby-none", r.stderr)


class Messages(Hub):
    def test_msg_queues_a_message_claimed_by_the_owner(self):
        self.write(self.sdir / self.session.stem / "Grapple.jsonl", [{"type": "session", "timestamp": iso(10)}])
        self.verify("start", "grapple", "--title", "Grapple hook", "--agent", "Grapple")
        self.assertEqual(json.loads(self.verify("msg", "--json", "--", "grapple", "-use a rope").stdout),
                         {"ok": True, "slice": "grapple"})
        self.verify("status", "grapple", "working", "--note", "still going")  # the agent's own update keeps it
        s = next(x for x in self.board_file()["slices"] if x["id"] == "grapple")
        self.assertEqual((s["status"], s["notify"], s["notify_kind"], s["notify_text"]),
                         ("working", "pending", "message", "-use a rope"))
        # A caller that doesn't list messages (an extension from before them,
        # which would take one for an approval) gets nothing; it stays pending.
        self.assertEqual(json.loads(self.verify("notify-claim", "--session-file", str(self.session), session=False).stdout), [])
        claim = json.loads(self.verify("notify-claim", "--session-file", str(self.session), "--kinds", "approve,feedback,message",
                                       session=False).stdout)
        self.assertEqual([(c["kind"], c["id"], c["text"], c["agent"]) for c in claim],
                         [("message", "grapple", "-use a rope", "Grapple")])
        self.assertEqual(json.loads(self.verify("notify-claim", "--session-file", str(self.session), "--kinds", "approve,feedback,message",
                                                session=False).stdout), [])


class Tabs(Hub):
    """Tabs the CLI opens for the board (spawn, resume-tab), with a
    fake tern that logs each call (TERN_PANE, then its argv) and keeps a
    `tern ls` state: board pane 5 sits in a split with pane 6, which has the
    focus. `new` adds tab 78 with block 77, shown only when ~/steal exists (a
    window that shows new tabs)."""

    def setUp(self):
        super().setUp()
        self.log = self.home / "tern-calls.jsonl"
        (self.home / "tern-ls.json").write_text(json.dumps({"sessions": [{"id": 1, "name": "Board", "shown": True, "tabs": [
            {"id": 9, "shown": True, "blocks": [{"id": 5, "focused": False}, {"id": 6, "focused": True}]}]}], "detached": []}))
        (self.home / "bin" / "tern").write_text(
            '#!/usr/bin/env python3\nimport json, os, sys\n'
            'home = os.environ["HOME"]; p = os.path.join(home, "tern-ls.json")\n'
            'open(os.path.join(home, "tern-calls.jsonl"), "a").write(json.dumps([os.environ.get("TERN_PANE"), sys.argv[1:]]) + "\\n")\n'
            'if sys.argv[1] == "ls": print(open(p).read())\n'
            'if sys.argv[1] in ("new", "split"):\n'
            '    d = json.load(open(p)); steal = os.path.exists(os.path.join(home, "steal")); tabs = d["sessions"][0]["tabs"]\n'
            '    bid = 88 if sys.argv[1] == "split" else 77\n'
            '    if sys.argv[1] == "new":\n'
            '        for t in tabs: t["shown"] = t["shown"] and not steal\n'
            '        tabs.append({"id": 78, "shown": steal, "blocks": [{"id": bid, "focused": True}]})\n'
            '    else:\n'
            '        tabs[0]["blocks"].append({"id": bid, "focused": steal})\n'
            '    json.dump(d, open(p, "w")); print(json.dumps({"session": 1, "tab": 78, "block": bid}))\n')

    def calls(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()] if self.log.exists() else []

    def test_spawn_opens_a_background_tab_in_the_boards_session(self):
        out = json.loads(self.verify("spawn", "--pane", "5", "--title", "Rope", "--json", "--", "Add a rope").stdout)
        self.assertEqual(out["pane"], 77)
        calls = self.calls()
        self.assertEqual([argv[0] for _, argv in calls], ["ls", "new", "rename", "ls"], "no focus: the view never moved")
        self.assertTrue(all(pane == "5" for pane, _ in calls))
        argv = calls[1][1]
        self.assertEqual(argv[:7], ["new", "tab", "Board", "--cwd", str(self.main), "--json", "--"])
        self.assertEqual(argv[7:12], ["bash", "-lc", 'exec omp "$@"', "omp", "--config"])
        self.assertIn('notify: "off"', Path(argv[12]).read_text(), "a slice agent runs with the settings that send no notifications")
        brief = Path(argv[13].removeprefix("@"))
        self.assertEqual((argv[13][0], brief.parent), ("@", self.media / "briefs"))
        self.assertTrue(brief.read_text().startswith("Add a rope\n\n(Started from the verify board for demo."))
        self.assertEqual(argv[14:], ["The file above is your brief. Carry it out."])
        self.assertNotIn("rope", " ".join(argv[7:]), "no word of a brief is on omp's command line, where `pkill -f` matches")
        self.assertEqual(calls[2][1], ["rename", "77", "Rope"])
        rec = json.loads((self.media / "spawns.json").read_text())
        self.assertEqual([(e["id"], e["title"], e["prompt"], e["pane"]) for e in rec], [(out["id"], "Rope", "Add a rope", 77)])

    def test_a_slice_started_from_the_orchestrators_session_opens_beside_the_board(self):
        ls = json.loads((self.home / "tern-ls.json").read_text())
        ls["sessions"][0]["tabs"][0]["blocks"][0]["program"] = "verify-board.board"
        ls["sessions"].append({"id": 2, "name": "Orchestrators", "shown": False, "tabs": [
            {"id": 10, "shown": True, "blocks": [{"id": 80, "focused": True}]}]})
        (self.home / "tern-ls.json").write_text(json.dumps(ls))
        self.verify("spawn", "--pane", "80", "--json", "--", "Add a rope")
        argv = next(argv for _, argv in self.calls() if argv[0] == "new")
        self.assertEqual(argv[:3], ["new", "tab", "Board"])

    def test_spawn_gives_the_view_back_when_a_window_shows_the_new_tab(self):
        (self.home / "steal").touch()
        self.verify("spawn", "--pane", "5", "--json", "--", "Add a rope")
        self.assertEqual(self.calls()[-1], ["5", ["focus", "6"]], "the block shown before gets the focus back")

    def test_spawn_attaches_files_as_omp_at_args_after_the_brief(self):
        shot = self.home / "shot one.png"
        shot.write_bytes(b"\x89PNG")
        self.verify("spawn", "--pane", "5", "--file", str(shot), "--json", "--", "Fix this")
        argv = next(argv for _, argv in self.calls() if argv[0] == "new")
        self.assertEqual(argv[7:11] + argv[14:15], ["bash", "-lc", 'exec omp "$@"', "omp", f"@{shot}"])
        self.assertTrue(Path(argv[13].removeprefix("@")).read_text().startswith("Fix this\n\n(Started from the verify board"))
        self.assertEqual(len(argv), 16)
        self.verify("spawn", "--pane", "5", "--file", str(shot), "--json", "--", "")
        argv = [argv for _, argv in self.calls() if argv[0] == "new"][-1]
        self.assertEqual(argv[14], f"@{shot}", "an image alone starts a slice too")
        self.assertTrue(Path(argv[13].removeprefix("@")).read_text().startswith("(Started from the verify board"))
        self.assertNotEqual(self.verify("spawn", "--file", str(self.home / "gone.png"), "x", check=False).returncode, 0)

    def test_spawn_starts_omp_on_the_given_model(self):
        self.verify("spawn", "--pane", "5", "--model", "opus", "--thinking", "xhigh", "--json", "--", "Add a rope")
        argv = next(argv for _, argv in self.calls() if argv[0] == "new")
        self.assertEqual(argv[13:17], ["--model", "opus", "--thinking", "xhigh"])
        self.assertTrue(argv[17].startswith("@"), "the brief follows omp's options")
        self.assertNotEqual(self.verify("spawn", "--thinking", "huge", "x", check=False).returncode, 0)

    def fake_slice_tools(self, report=None):
        """A fake slice_lifecycle/cli.ts (VERIFY_SLICE_CLI) whose `start` makes
        the worktree like slice_start, unless `report` is given, and a fake omp
        that records its cwd and argv and holds a new transcript open briefly."""
        cli = self.home / "fake-cli.py"
        cli.write_text(
            "import json, os, subprocess, sys\n"
            "home = os.environ['HOME']; a = sys.argv[1:]\n"
            "open(os.path.join(home, 'cli-calls.jsonl'), 'a').write(json.dumps([a, 'PI_SESSION_FILE' in os.environ]) + '\\n')\n"
            "if a[0] == 'schemas':\n"
            "    print(json.dumps({n: '{\"worktree\"?: string}' for n in a[2:]})); sys.exit()\n"
            f"report = {report!r}\n"
            "if report is None:\n"
            "    integ, sid = a[a.index('--integration') + 1], a[a.index('--slice') + 1]\n"
            "    wt = os.path.join(home, 'worktrees', 'demo', sid)\n"
            "    subprocess.run(['git', '-C', integ, 'worktree', 'add', '-q', wt, '-b', sid], check=True)\n"
            "    report = {'status': 'ready', 'slice': sid, 'worktree': wt, 'branch': sid, 'base': 'main', 'check': ['lune', 'run', 'tools/check'],\n"
            "              'brief_header': 'Worktree: ' + wt + '\\nBranch ' + sid + ', from main at abc1234.\\nStudio: none for this slice.'}\n"
            "print('slice_start: progress', file=sys.stderr); print(json.dumps(report))\n")
        omp = self.home / "bin" / "omp"
        omp.write_text(
            f"#!{sys.executable}\nimport json, os, sys, time\n"
            "home = os.environ['HOME']\n"
            "json.dump({'cwd': os.getcwd(), 'argv': sys.argv[1:]}, open(os.path.join(home, 'omp-call.json'), 'w'))\n"
            "sdir = sys.argv[sys.argv.index('--session-dir') + 1]\n"
            "f = open(os.path.join(sdir, '2026-11-30T10-00-00-000Z_new.jsonl'), 'w'); f.write('{}\\n'); f.flush()\n"
            "time.sleep(3)\n")
        omp.chmod(0o755)
        self.env["VERIFY_SLICE_CLI"] = f"{sys.executable} {cli}"

    def wait_for(self, check, seconds=5.0):
        end = time.time() + seconds
        while time.time() < end and not check():
            time.sleep(0.1)
        return check()

    def test_spawn_with_a_slice_puts_its_card_up_and_runs_spawn_run_in_the_tab(self):
        out = json.loads(self.verify("spawn", "--pane", "5", "--title", "Rope", "--slice", "rope", "--studio", "--model",
                                     "anthropic/claude-fable-5-2", "--thinking", "high", "--json", "--", "Add a rope").stdout)
        self.assertEqual(out, {"ok": True, "id": "rope", "slice": "rope", "pane": 77})
        argv = next(argv for _, argv in self.calls() if argv[0] == "new")
        self.assertEqual(argv[3:5], ["--cwd", str(self.main)])
        self.assertEqual(argv[7:-1], ["bash", "-lc", 'exec "$@"', "bash", VERIFY, "spawn-run", "--repo", "demo",
                                      "--slice", "rope", "--studio", "--model", "anthropic/claude-fable-5-2",
                                      "--thinking", "high", "--brief"])
        self.assertEqual(Path(argv[-1]).read_text(), "Add a rope\n", "the brief travels in a file, not on the tab's command line")
        card = next(s for s in self.board_file()["slices"] if s["id"] == "rope")
        self.assertEqual((card["title"], card["status"], card["note"]), ("Rope", "working", "Creating the slice's worktree."))
        self.assertFalse((self.media / "spawns.json").exists(), "the card is the spawn's only board item")
        self.assertIn("already", self.verify("spawn", "--slice", "rope", "--", "Again", check=False).stderr)
        self.assertNotEqual(self.verify("spawn", "--slice", "Bad Name", "--", "x", check=False).returncode, 0)

    def test_spawn_footer_uses_selective_commits_before_checks_for_projects_and_games(self):
        verify = load_verify()
        report = {"slice": "rope", "branch": "feature/rope", "worktree": str(self.home / "rope"),
                  "check": ["lune", "run", "tools/check"]}
        with mock.patch.object(verify, "notes_section", return_value=""), \
                mock.patch.object(verify, "tool_schemas", return_value=[]):
            for project in (True, False):
                with self.subTest(project=project):
                    brief = verify.spawn_footer("demo", self.main, report, project)
                    self.assertIn("branch feature/rope", brief)
                    draft = brief.index("d = await commit.draft()")
                    commit = brief.index('await d.commit("subject", ["- body"])')
                    check = brief.index("verify checked rope --summary -- lune run tools/check")
                    self.assertLess(draft, commit)
                    self.assertLess(commit, check)
                    # The slice posts with one submit that runs the gate as its final check.
                    self.assertLess(check, brief.index('verify submit rope -c "..." --test "..." -- lune run tools/check`'))
                    self.assertNotIn("verify ready", brief)
                    self.assertNotRegex(brief, r"\bgit\s+(?:add|commit)\b")

    def test_spawn_footer_defaults_to_scoped_check_only_without_a_gate_and_with_protocol(self):
        verify = load_verify()
        wt = self.home / "rope"
        (wt / "tests").mkdir(parents=True)
        (wt / "tests" / "run.luau").write_text("--[[ check-protocol: 1 ]]\n")
        base = {"slice": "rope", "worktree": str(wt)}

        def footer(report, project=False, installed=True):
            with mock.patch.object(verify, "notes_section", return_value=""), \
                    mock.patch.object(verify, "tool_schemas", return_value=[]), \
                    mock.patch.object(verify.shutil, "which", return_value="/bin/check" if installed else None):
                return verify.spawn_footer("demo", self.main, report, project)

        brief = footer(base)
        for part in ("`verify checked rope --summary -- check --changed`", "-- check --suite NAME`",
                     "Exit 4 means nothing ran", '`verify submit rope -c "..." --test "..."`',
                     "full final check, `check --full`", "rerun the same command", "never drop one"):
            self.assertIn(part, brief)
        self.assertNotIn("COMMAND [ARGS...]", brief)
        gated = footer({**base, "check": ["lune", "run", "tools/check"]})
        self.assertIn("verify checked rope --summary -- lune run tools/check", gated)
        self.assertIn('`verify submit rope -c "..." --test "..." -- lune run tools/check`', gated)
        self.assertNotIn("check --changed", gated)
        for label, text in (("project", footer(base, project=True)), ("missing", footer(base, installed=False))):
            with self.subTest(label):
                self.assertIn("verify checked rope --summary -- COMMAND [ARGS...]", text)
                self.assertIn('verify submit rope -c "..." --test "..." -- COMMAND [ARGS...]', text)
                self.assertNotIn("check --changed", text)
        config = wt / "check.toml"
        config.write_text('[check]\ncommand = ["custom"]\n')
        self.assertIn("-- COMMAND [ARGS...]", footer(base))
        config.unlink()
        (wt / "tests" / "run.luau").write_text("print('no protocol')\n")
        self.assertIn("-- COMMAND [ARGS...]", footer(base))
        config.write_text('[check]\ncommand = ["custom"]\nprotocol = true\nsuites = "tests/*.luau"\n')
        self.assertIn("verify checked rope --summary -- check --changed", footer(base))

    def test_spawn_run_makes_the_slice_then_starts_omp_in_its_worktree(self):
        self.fake_slice_tools()
        notes = self.verify("notes").stdout.strip()
        Path(notes).write_text("## Open asks\n\n## Decisions\n- Ropes are blue.\n\n## Findings\n- old\n")
        self.verify("spawn", "--pane", "5", "--title", "Rope", "--slice", "rope", "--", "Add a rope")
        given = next(argv for _, argv in self.calls() if argv[0] == "new")[-1]
        self.verify("spawn-run", "--slice", "rope", "--model", "anthropic/claude-fable-5-2", "--thinking", "high", "--brief", given)
        omp = json.loads((self.home / "omp-call.json").read_text())
        wt = self.home / "worktrees" / "demo" / "rope"
        self.assertEqual(omp["cwd"], str(wt))
        self.assertEqual(omp["argv"][2:4], ["--session-dir", str(self.sdir)])
        self.assertEqual(omp["argv"][-1], "The file above is your brief. Carry it out.")
        self.assertEqual(omp["argv"][4:8], ["--model", "anthropic/claude-fable-5-2", "--thinking", "high"])
        self.assertNotIn("rope", " ".join(omp["argv"][8:]), "no word of the brief is on omp's command line")
        brief = Path(omp["argv"][-2].removeprefix("@")).read_text()
        self.assertTrue(brief.startswith("Add a rope\n\n(Started from the verify board for demo.)"))
        for part in (f"Slice `rope` exists", f"Its worktree is {wt}", "cwd is that worktree", "Branch rope, from main at abc1234.",
                     'verify_capture {"worktree"?: string}', "verify submit [SLICE] [--title TITLE]", "[-- COMMAND...]",
                     "- Ropes are blue.", "`preview TARGET`",
                     'studio claim "<reason>"', "run `studio release` before committing",
                     # slice_start's check command goes into the one check line, run with --summary.
                     "run `verify checked rope --summary -- lune run tools/check` in your worktree",
                     "Do not pipe verify into `tail` or `head`", "`slice-sync overlap`",
                     "Never push the branch, open a PR or merge it yourself"):
            self.assertIn(part, brief)
        for stale in ("ensure_worktree_studio", "playtest_probe", "| tail"):
            self.assertNotIn(stale, brief, "the brief names only tools and commands that exist")
        self.assertNotIn("Worktree: ", brief, "a Worktree: line would make the main session look like a subagent")
        self.assertNotIn("- old", brief, "only the Decisions section goes into the brief")
        calls = [json.loads(line) for line in (self.home / "cli-calls.jsonl").read_text().splitlines()]
        self.assertEqual(calls[0][0][:6], ["start", "--json", "--integration", str(self.main), "--slice", "rope"])
        self.assertFalse(calls[0][1], "slice_start's verify start must not see the spawning session")
        transcript = str(self.sdir / "2026-11-30T10-00-00-000Z_new.jsonl")
        self.assertTrue(self.wait_for(lambda: next(s for s in self.board_file()["slices"] if s["id"] == "rope").get("session") == transcript),
                        "the omp session that opened in the worktree owns the card")
        self.assertNotIn("note", next(s for s in self.board_file()["slices"] if s["id"] == "rope"))

    def test_spawn_run_failure_starts_no_agent_in_the_checkout_and_the_spawn_can_be_retried(self):
        self.fake_slice_tools({"status": "failed", "error": {"code": "worktree_add_failed", "message": "index.lock exists"}})
        self.verify("spawn", "--pane", "5", "--title", "Rope", "--slice", "rope", "--", "Add a rope")
        given = next(argv for _, argv in self.calls() if argv[0] == "new")[-1]
        r = self.verify("spawn-run", "--slice", "rope", "--brief", given, check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("worktree_add_failed: index.lock exists", r.stderr)
        self.assertFalse((self.home / "omp-call.json").exists(), "no agent may start in the integration checkout")
        self.assertFalse(Path(given).exists())
        card = next(s for s in self.board_file()["slices"] if s["id"] == "rope")
        self.assertEqual(card["status"], "failed")
        self.assertTrue(card["note"].startswith("slice_start failed: worktree_add_failed: index.lock exists. No agent started"))
        # The hub retries under the same name: the failed card starts over.
        self.verify("spawn", "--pane", "5", "--title", "Rope again", "--slice", "rope", "--", "Add a rope")
        cards = [s for s in self.board_file()["slices"] if s["id"] == "rope"]
        self.assertEqual([(c["title"], c["status"], c["note"]) for c in cards],
                         [("Rope again", "working", "Creating the slice's worktree.")])
        self.assertNotIn("spawn_failed", cards[0])
        # Once it is being made again, the name is taken.
        self.assertIn("already", self.verify("spawn", "--slice", "rope", "--", "Again", check=False).stderr)

    def test_resume_tab_falls_back_to_the_checkout_when_the_worktree_is_gone(self):
        self.verify("start", "rope", "--title", "Rope")
        f = self.sdir / "2026-11-30T10-00-00-000Z_slice.jsonl"
        self.write(f, [{"type": "session", "timestamp": iso(60), "cwd": str(self.home / "worktrees" / "demo" / "gone")}])
        self.verify("resume-tab", str(f), "--pane", "5", "--json")
        argv = next(argv for _, argv in self.calls() if argv[0] == "new")
        self.assertEqual(argv[3:5], ["--cwd", str(self.main)])

    def test_spawn_needs_a_prompt_and_has_no_dock(self):
        self.assertNotEqual(self.verify("spawn", "", check=False).returncode, 0)
        self.assertNotEqual(self.verify("spawn", "--dock", "5", "x", check=False).returncode, 0)
        self.assertEqual(self.calls(), [])

    def test_board_hub_shows_the_open_pane_and_the_newest_session(self):
        hub = self.home / ".omp" / "agent" / "hub-sessions" / "demo"
        self.write(hub / "old.jsonl", [{"type": "session", "timestamp": iso(900), "cwd": str(self.main)}])
        self.write(hub / "new.jsonl", [{"type": "title", "title": "Hub"}, {"type": "session", "timestamp": iso(60)},
                                       msg("user", "What is ready?", 50),
                                       msg("assistant", [{"type": "text", "text": "Nothing yet."}], 40, stopReason="stop")])
        os.utime(hub / "old.jsonl", (time.time() - 900, time.time() - 900))
        self.verify("start", "a", "--title", "A")
        self.assertIsNone(self.board()["hub"]["pane"])
        self.verify("hub", "--dock", "--pane", "5", "--json")
        b = self.board()["hub"]
        self.assertEqual(b["pane"], 77)
        self.assertEqual((b["live"]["name"], b["live"]["file"], b["live"]["pane"]), ("Hub", str(hub / "new.jsonl"), None))
        self.assertEqual([(c["role"], c["text"]) for c in b["live"]["chat"]], [("user", "What is ready?"), ("assistant", "Nothing yet.")])

    def test_board_hub_lists_its_working_background_agents_and_marks_a_quiet_one_stalled(self):
        hub = self.home / ".omp" / "agent" / "hub-sessions" / "demo"
        main = hub / "s.jsonl"
        self.write(main, [{"type": "title", "title": "Hub"}, {"type": "session", "timestamp": iso(900)},
                          msg("user", "Make mockups", 800),
                          msg("assistant", [{"type": "text", "text": "An agent is on it."}], 790, stopReason="stop")])
        brief = [{"type": "session", "timestamp": iso(790)}, msg("user", "Draw four mockups", 790)]
        self.write(hub / "s" / "Mockups.jsonl", brief + [msg("assistant", [], 5, stopReason="toolUse")])
        self.write(hub / "s" / "Icons.jsonl", brief + [msg("assistant", [{"type": "text", "text": "Done."}], 60, stopReason="stop")])
        self.write(hub / "s" / "Gone.jsonl", brief)
        self.verify("start", "a", "--title", "A")
        self.assertEqual(self.board()["hub"]["live"]["agents"], [], "no omp runs the session")
        # Its omp holds the session and the agents it started, finished or not;
        # Gone's transcript is from an omp that exited.
        held = [main, hub / "s" / "Mockups.jsonl", hub / "s" / "Icons.jsonl"]
        p = subprocess.Popen([sys.executable, "-c", "import sys, time\nfs = [open(a) for a in sys.argv[1:]]\n"
                              "print(1, flush=True)\ntime.sleep(120)", *map(str, held)], env=self.env, stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)
        live = self.board()["hub"]["live"]
        self.assertEqual((live["busy"], [a["name"] for a in live["agents"]], live["stale"]), (False, ["Mockups"], False))
        self.assertTrue(785 <= live["agents"][0]["turn_s"] < 850 and live["quiet_s"] < 60, live)
        # Neither the orchestrator nor its agent has written for over ten minutes.
        for f in held:
            os.utime(f, (time.time() - 700, time.time() - 700))
        live = self.board()["hub"]["live"]
        self.assertTrue(live["stale"] and 700 <= live["quiet_s"] < 760, live)

    def job_lines(self, job, call, ago, limit="no deadline"):
        """An async bash call and the result that says its job runs."""
        return [msg("assistant", [{"type": "toolCall", "id": call, "name": "bash",
                                   "arguments": {"i": f"Watching {job}", "async": True, "command": "x"}}], ago, stopReason="toolUse"),
                msg("toolResult", [{"type": "text", "text": f"[backgrounded as {job}, {limit}; result arrives as follow-up; never poll]"}],
                    ago, toolCallId=call, toolName="bash", details={"async": {"state": "running", "jobId": job, "type": "bash"}}),
                msg("assistant", [{"type": "text", "text": "I will hear when it lands."}], ago, stopReason="stop")]

    def test_board_hub_lists_the_background_jobs_its_omp_still_waits_for(self):
        main = self.home / ".omp" / "agent" / "hub-sessions" / "demo" / "s.jsonl"
        # bg_1 is from an omp that exited; the running one numbers its jobs from 1 again.
        old = [{"type": "session", "timestamp": iso(900)}, msg("user", "Land it", 800), *self.job_lines("bg_1", "c0", 700)]
        self.write(main, old)
        self.verify("start", "a", "--title", "A")
        self.verify("drop", "a")
        p = subprocess.Popen([sys.executable, "-c", "import sys, time\nf = open(sys.argv[1])\nprint(1, flush=True)\ntime.sleep(120)",
                              str(main)], env=self.env, stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)
        live = self.board()["hub"]["live"]
        self.assertEqual((live["busy"], live["jobs"]), (False, []))
        done = {"type": "custom_message", "customType": "async-result", "timestamp": iso(0),
                "content": "<system-notice>\nBackground job bg_3 (x) has completed.\n</system-notice>",
                "details": {"jobs": [{"jobId": "bg_3", "type": "bash", "status": "completed"}]}}
        self.write(main, old + self.job_lines("bg_2", "c2", 0) + self.job_lines("bg_3", "c3", 0) + [done]
                   + self.job_lines("bg_5", "c5", 0, "killed at 900s total"))
        live = self.board()["hub"]["live"]
        self.assertEqual(sorted((j["id"], j["intent"]) for j in live["jobs"]), [("bg_2", "Watching bg_2"), ("bg_5", "Watching bg_5")])
        self.assertEqual((live["busy"], live["stale"]), (False, False))
        # Hours of waiting on a job is no stall, and the game stays in play.
        os.utime(main, (time.time() - 7200, time.time() - 7200))
        board = self.board()
        self.assertEqual((board["hub"]["live"]["stale"], len(board["hub"]["live"]["jobs"])), (False, 2))
        every = json.loads(self.verify("board", "--json", "--every").stdout)
        self.assertEqual([b["idle_s"] for b in every["boards"] if b["repo"] == "demo"], [0])

    def test_board_hub_says_what_its_orchestrator_asks_and_never_calls_that_a_stall(self):
        main = self.home / ".omp" / "agent" / "hub-sessions" / "demo" / "s.jsonl"
        form = ('<form><p>Sessions live in memory.</p><fieldset><legend>Which session\n store?</legend>'
                '<label><input type="radio" name="s" value="a"> SQLite &amp; one file</label></fieldset></form>')

        def ask(call, html, ago):
            return msg("assistant", [{"type": "toolCall", "id": call, "name": "ask", "arguments": {"html": html}}],
                       ago, stopReason="toolUse")

        asked = [{"type": "session", "timestamp": iso(1500)}, msg("user", "Plan it", 1400), ask("q1", form, 1300)]
        self.write(main, asked)
        self.verify("start", "a", "--title", "A")
        self.verify("drop", "a")
        p = subprocess.Popen([sys.executable, "-c", "import sys, time\nf = open(sys.argv[1])\nprint(1, flush=True)\ntime.sleep(120)",
                              str(main)], env=self.env, stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)
        # Twenty minutes with no answer is no stall.
        os.utime(main, (time.time() - 1200, time.time() - 1200))
        live = self.board()["hub"]["live"]
        self.assertEqual(live["ask"]["text"], "Which session store?")
        self.assertEqual((live["ask"]["body"], live["ask"]["options"]), ("Sessions live in memory.", ["SQLite & one file"]))
        self.assertTrue(1290 <= live["ask"]["ago"] < 1360, live["ask"])
        self.assertEqual((live["busy"], live["stale"]), (True, False))
        # Answered, it works again; a form with no legend asks with its first paragraph.
        answer = msg("toolResult", [{"type": "text", "text": "a"}], 60, toolCallId="q1", toolName="ask")
        self.write(main, asked + [answer])
        self.assertIsNone(self.board()["hub"]["live"]["ask"])
        self.write(main, asked + [answer, ask("q2", "<form><p>Ship it now?</p></form>", 30)])
        q2 = self.board()["hub"]["live"]["ask"]
        self.assertEqual((q2["text"], q2["body"], q2["options"]), ("Ship it now?", None, []))
        # A turn that ended asks nothing.
        self.write(main, asked + [answer, ask("q2", "<form><p>Ship it now?</p></form>", 30),
                                  msg("assistant", [{"type": "text", "text": "Stopped."}], 0, stopReason="stop")])
        self.assertIsNone(self.board()["hub"]["live"]["ask"])

    def test_board_hub_sides_are_the_running_second_orchestrators_oldest_first(self):
        sides = self.home / ".omp" / "agent" / "hub-side-sessions" / "demo"
        shop = sides / "2026-11-30T10-00-00-000Z_shop.jsonl"
        map_ = sides / "2026-11-30T11-00-00-000Z_map.jsonl"
        ended = sides / "2026-11-30T09-00-00-000Z_ended.jsonl"
        self.write(shop, [{"type": "title", "title": "Shop"}, {"type": "session", "timestamp": iso(900)},
                          msg("user", "Plan the shop", 800),
                          msg("assistant", [{"type": "toolCall", "id": "q1", "name": "ask",
                                             "arguments": {"html": "<form><p>Ship the shop?</p></form>"}}], 30,
                              stopReason="toolUse")])
        self.write(shop.with_suffix("") / "Icons.jsonl", [{"type": "session", "timestamp": iso(300)},
                                                         msg("user", "Draw icons", 300), msg("assistant", [], 5, stopReason="toolUse")])
        self.write(map_, [{"type": "title", "title": "Map"}, {"type": "session", "timestamp": iso(300)},
                          msg("user", "Build the map", 200), msg("assistant", [], 5, stopReason="toolUse")])
        self.write(ended, [{"type": "session", "timestamp": iso(3000)}, msg("user", "Old work", 2900)])
        # The older session wrote last: sides go by when a session started.
        os.utime(map_, (time.time() - 100, time.time() - 100))
        self.verify("start", "a", "--title", "A")
        self.assertEqual(self.board()["hub"]["sides"], [], "no omp runs them")
        self.hold(map_, pane=7)
        self.hold(shop, shop.with_suffix("") / "Icons.jsonl")
        hub = self.board()["hub"]
        self.assertIsNone(hub["live"], "the main orchestrator has no session")
        got = [(s["pane"], s["live"]["file"], s["live"]["name"], s["live"]["busy"]) for s in hub["sides"]]
        self.assertEqual(got, [(None, str(shop), "Shop", True), (7, str(map_), "Map", True)], "the ended one is left out")
        self.assertEqual(hub["sides"][0]["live"]["ask"]["text"], "Ship the shop?")
        self.assertEqual([a["name"] for a in hub["sides"][0]["live"]["agents"]], ["Icons"])
        self.assertEqual(hub["sides"][1]["live"]["pane"], 7)

    def ask_slice(self):
        """Slice `a`, whose owner session (pane PANE) has waited 21 minutes on
        a question form, with nothing else written since."""
        form = ('<form><p>The check fails until the sync runs.</p><fieldset><legend>Production sync</legend>'
                '<label><input type="radio" name="s" value="run"> Run it</label>'
                '<label><input type="radio" name="s" value="skip"> Skip it</label></fieldset></form>')
        self.verify("start", "a", "--title", "A")
        self.write(self.session, [msg("user", "Build it", 1400), msg("assistant", [
            {"type": "toolCall", "id": "q1", "name": "ask", "arguments": {"html": form}}], 1300, stopReason="toolUse")], append=True)
        self.run_session()
        self.set_tern_panes([PANE])
        data = self.board_file()
        data["slices"][0]["updated"] = iso(1300)
        (self.media / "verify.json").write_text(json.dumps(data))
        os.utime(self.session, (time.time() - 1260, time.time() - 1260))

    def test_a_slice_at_a_question_form_says_so_and_is_not_called_stalled(self):
        self.ask_slice()
        a = self.slices()["a"]
        self.assertEqual((a["status"], a["stale"]), ("working", False))
        ask = a["ask"]
        self.assertEqual((ask["text"], ask["body"], ask["options"], ask["pane"]),
                         ("Production sync", "The check fails until the sync runs.", ["Run it", "Skip it"], PANE))
        self.assertTrue(1290 <= ask["ago"] < 1360, ask)
        digest = self.verify("hub-digest").stdout
        self.assertIn("AT A QUESTION FORM", digest)
        self.assertRegex(digest, r'WAITS ON A QUESTION FORM in its own tab for 2[12]m: "Production sync" choices: Run it \| Skip it')
        self.assertIn("1 at a question form in its own tab", self.verify("list").stdout)
        # Answered in its tab, the slice is quiet like any other again.
        self.write(self.session, [msg("toolResult", [{"type": "text", "text": "skip"}], 1250, toolCallId="q1", toolName="ask")],
                   append=True)
        os.utime(self.session, (time.time() - 1250, time.time() - 1250))
        a = self.slices()["a"]
        self.assertEqual((a.get("ask"), a["stale"]), (None, True))

    def test_a_slice_waiting_for_its_background_job_is_not_called_stalled(self):
        self.verify("start", "a", "--title", "A")
        # The job is the running omp's own: one from before it started is gone.
        job = self.job_lines("bg_1", "c1", 0)
        wait = msg("assistant", [{"type": "toolCall", "id": "w1", "name": "wait", "arguments": {"i": "Waiting for the training run"}}],
                   0, stopReason="toolUse")

        def quiet(lines):
            self.write(self.session, lines)
            data = self.board_file()
            data["slices"][0]["updated"] = iso(1300)
            (self.media / "verify.json").write_text(json.dumps(data))
            os.utime(self.session, (time.time() - 1260, time.time() - 1260))
            return self.slices()["a"]["stale"]

        self.run_session()
        self.set_tern_panes([PANE])
        head = [{"type": "session", "timestamp": iso(1500), "cwd": str(self.main)}, msg("user", "Train it", 1450)]
        # In a `wait` call for a job that runs: 21 quiet minutes are expected.
        self.assertFalse(quiet(head + job[:2] + [wait]))
        # Between turns, with the job still running: omp wakes it when it reports.
        self.assertFalse(quiet(head + job))
        # A turn stuck in anything else has stalled, job or not.
        hung = msg("assistant", [{"type": "toolCall", "id": "b1", "name": "bash", "arguments": {"command": "x"}}], 0, stopReason="toolUse")
        self.assertTrue(quiet(head + job[:2] + [hung]))
        # The job reported and nothing followed.
        done = msg("toolResult", [{"type": "text", "text": "done"}], 0, toolCallId="w1", toolName="wait",
                   details={"jobs": [{"jobId": "bg_1", "status": "completed"}]})
        self.assertTrue(quiet(head + job[:2] + [wait, done]))

    def test_a_slice_whose_agent_ended_its_turn_without_posting_is_stopped_after_three_minutes(self):
        self.verify("start", "a", "--title", "A")
        head = [{"type": "session", "timestamp": iso(1500), "cwd": str(self.main)}, msg("user", "Build it", 1450)]
        said = msg("assistant", [{"type": "text", "text": "Done, I think."}], 0, stopReason="stop")
        call = msg("assistant", [{"type": "toolCall", "id": "b1", "name": "bash", "arguments": {"command": "x"}}], 0, stopReason="toolUse")

        def card(lines, quiet):
            self.write(self.session, lines)
            data = self.board_file()
            data["slices"][0]["updated"] = iso(quiet)
            (self.media / "verify.json").write_text(json.dumps(data))
            os.utime(self.session, (time.time() - quiet, time.time() - quiet))
            return self.slices()["a"]

        self.run_session()
        self.set_tern_panes([PANE])
        a = card(head + [said], 240)
        self.assertEqual((a["stale"], 235 <= a["stopped"]["ago"] < 300), (True, True), a)
        digest = self.verify("hub-digest").stdout
        self.assertIn("[working, STOPPED,", digest)
        self.assertIn("its agent ended its turn 4m ago without posting ready, blocked or failed", digest)
        self.assertIn("STOPPED: its agent ended its turn without posting, 4m ago", self.verify("list").stdout)
        # Two quiet minutes are not yet a stop.
        self.assertEqual((card(head + [said], 120)["stale"], "stopped" in self.slices()["a"]), (False, False))
        # Silence inside a running turn waits the full STALE_S.
        a = card(head + [call], 240)
        self.assertEqual((a["stale"], "stopped" in a), (False, False))
        a = card(head + [call], 21 * 60)
        self.assertEqual((a["stale"], "stopped" in a), (True, False))
        # Between turns with a background job running: omp wakes it when the job reports.
        a = card(head + self.job_lines("bg_1", "c1", 0), 21 * 60)
        self.assertEqual((a["stale"], "stopped" in a), (False, False))
        # A background agent of its session still works.
        worker = self.sdir / self.session.stem / "Worker.jsonl"
        self.write(worker, [{"type": "session", "timestamp": iso(300)}, msg("user", "Write the tests", 300), call])
        p = subprocess.Popen([sys.executable, "-c", "import sys, time\nf = open(sys.argv[1])\nprint(1, flush=True)\ntime.sleep(120)",
                              str(worker)], env=self.env, stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)
        os.utime(worker, (time.time() - 240, time.time() - 240))
        a = card(head + [said], 240)
        self.assertEqual((a["stale"], "stopped" in a), (False, False))

    def ended(self, reason, quiet=120, after=(), kind="signal"):
        """Slice `a`, whose owner session's last omp exited `quiet` seconds
        ago inside a turn, with omp's exit record for `reason`."""
        if not (self.media / "verify.json").exists():
            self.verify("start", "a", "--title", "A")
        call = msg("assistant", [{"type": "toolCall", "id": "b1", "name": "bash", "arguments": {"command": "x"}}], 400, stopReason="toolUse")
        record = {"type": "custom", "customType": "session_exit", "timestamp": iso(quiet),
                  "data": {"reason": reason, "kind": kind, "pendingToolCalls": [{"toolName": "bash", "toolCallId": "b1"}]}}
        self.write(self.session, [{"type": "session", "timestamp": iso(1500), "cwd": str(self.main)}, msg("user", "Build it", 500), call,
                                  *([record, msg("assistant", [], quiet, stopReason="aborted")] if reason else []), *after])
        data = self.board_file()
        data["slices"][0]["updated"] = iso(1300)
        (self.media / "verify.json").write_text(json.dumps(data))
        os.utime(self.session, (time.time() - quiet, time.time() - quiet))
        return self.slices()["a"]

    def paseo_record(self, index, role, repo="demo", **extra):
        self.env.update(VERIFY_BACKEND="paseo", PASEO_HOME=str(self.home / ".paseo"),
                        VERIFY_PASEO=str(self.home / "bin" / "no-live-daemon"))
        aid = f"00000000-0000-0000-0000-{index:012d}"
        labels = {"verify": "1", "verify_role": role, "verify_repo": repo}
        if role == "slice":
            labels["verify_slice"] = "a"
        record = {"id": aid, "provider": "omp", "labels": labels, "lastStatus": "idle", **extra}
        folder = self.home / ".paseo" / "agents" / "fixture"
        folder.mkdir(parents=True, exist_ok=True)
        (folder / f"{aid}.json").write_text(json.dumps(record))
        return aid

    def setup_paseo_send(self):
        self.env["TMPDIR"] = str(self.home)
        self.env.pop("VERIFY_HUB", None)
        cli = self.home / "bin" / "no-live-daemon"
        cli.write_text(
            '#!/usr/bin/env python3\nimport json, os, sys\nfrom pathlib import Path\n'
            'home = Path(os.environ["HOME"])\n'
            'if (home / "reject").exists(): sys.exit("send rejected")\n'
            'args = sys.argv[1:]\n'
            'prompt = Path(args[args.index("--prompt-file") + 1]).read_text()\n'
            'with (home / "sent").open("a") as log: print(json.dumps([args[:-2], prompt]), file=log)\n')
        cli.chmod(0o755)

    def ready_for_feedback(self, session=True):
        self.setup_paseo_send()
        if session:
            self.verify("start", "a", "--title", "Door", "--worktree", str(self.main))
            self.verify("checked", "a", "--", "git", "diff", "--check", "HEAD")
        self.verify("ready", "a", "--title", "Door", "--change", "A brighter handle", "--test", "Open the door",
                    "--worktree", str(self.main), session=session)

    def test_approval_without_lander_reaches_idle_owner_once(self):
        owner = self.paseo_record(1, "spawn", persistence={"nativeHandle": str(self.session)})
        self.paseo_record(2, "slice")
        self.ready_for_feedback()
        before = self.board_file()
        (self.home / "reject").touch()
        self.assertIn("send rejected", self.verify("approve", "--notify", "a", check=False).stderr)
        self.assertEqual(self.board_file(), before)
        (self.home / "reject").unlink()
        self.verify("approve", "--notify", "--land", "pr", "a", "Keep the title", session=False)
        self.assertEqual(self.board_file()["slices"][0]["landing"]["state"], "handed")
        self.assertNotEqual(self.verify("approve", "--notify", "a", check=False).returncode, 0)
        self.verify("land-pending")
        self.assertEqual(json.loads(self.verify("notify-claim", "--session-file", str(self.session)).stdout), [])
        args, prompt = json.loads((self.home / "sent").read_text())
        self.assertEqual(args[1], owner)
        self.assertIn("pull request", prompt)
        self.assertIn("Keep the title", prompt)
        self.assertIn("verify merged a", prompt)

    def test_land_pending_recovers_unclaimed_approval_for_stored_chat(self):
        owner = self.paseo_record(1, "slice", lastStatus="closed", persistence={"nativeHandle": str(self.session)})
        self.ready_for_feedback()
        self.env["VERIFY_BACKEND"] = "tern"
        self.verify("approve", "--notify", "a")
        self.env["VERIFY_BACKEND"] = "paseo"
        self.verify("land-pending")
        self.verify("land-pending")
        args, _ = json.loads((self.home / "sent").read_text())
        self.assertEqual(args[1], owner)
        self.assertEqual(self.board_file()["slices"][0]["notify"], "sent")

    def test_feedback_steers_the_idle_spawn_once_by_session_not_slice_label(self):
        owner = self.paseo_record(1, "spawn", persistence={"nativeHandle": str(self.session)})
        self.paseo_record(2, "slice")
        self.ready_for_feedback()
        note = "--notify\nMatch this image: /tmp/a screenshot.png"
        self.verify("feedback", "--notify", "--", "a", note, session=False)
        card = self.board_file()["slices"][0]
        self.assertEqual((card["status"], card["feedback"]), ("working", note))
        self.assertNotEqual(self.verify("feedback", "--notify", "--", "a", note, check=False).returncode, 0)
        [(args, prompt)] = [json.loads(line) for line in (self.home / "sent").read_text().splitlines()]
        self.assertEqual(args, ["send", owner, "--no-wait", "--behavior", "steer"])
        self.assertIn(note, prompt)
        self.assertIn(str(self.main), prompt)
        self.assertIn("verify submit a", prompt)
        self.assertEqual(json.loads(self.verify("notify-claim", "--session-file", str(self.session)).stdout), [])

    def test_feedback_reaches_a_native_chat_but_chat_bookkeeping_does_not_send_again(self):
        owner = self.paseo_record(1, "slice", provider="codex", lastStatus="running")
        self.ready_for_feedback(session=False)
        self.verify("feedback", "--notify", "--", "a", "-fix the handle", session=False)
        self.assertEqual(self.board_file()["slices"][0]["status"], "working")
        self.ready_for_feedback(session=False)
        self.verify("send", "--json", owner, "--", "--notify", session=False)
        self.verify("feedback", "--", "a", "--notify", session=False)
        card = self.board_file()["slices"][0]
        self.assertEqual((card["status"], card["feedback"]), ("working", "--notify"))
        [(args, prompt), (chat_args, chat)] = [json.loads(line) for line in (self.home / "sent").read_text().splitlines()]
        self.assertEqual((args[1], chat_args[1], chat), (owner, owner, "--notify"))
        self.assertIn("-fix the handle", prompt)
        self.assertEqual(json.loads(self.verify("notify-claim", "--session-file", str(self.session)).stdout), [])

    def test_feedback_on_an_ownerless_card_starts_a_slice_agent_with_the_feedback(self):
        self.env.update(VERIFY_BACKEND="paseo", PASEO_HOME=str(self.home / ".paseo"),
                        VERIFY_PASEO=str(self.home / "bin" / "no-live-daemon"))
        self.ready_for_feedback(session=False)
        (self.home / "bin" / "no-live-daemon").write_text(
            '#!/usr/bin/env python3\nimport json, os, sys\nfrom pathlib import Path\n'
            'args = sys.argv[1:]\n'
            'if args[:2] == ["workspace", "ls"]: print("[]")\n'
            'elif args[:2] == ["workspace", "create"]: print(json.dumps({"workspaceId": "ws1"}))\n'
            'elif args[0] == "run":\n'
            '    with (Path(os.environ["HOME"]) / "started").open("a") as log: print(json.dumps(args), file=log)\n'
            '    print(json.dumps({"agentId": "00000000-0000-0000-0000-000000000009"}))\n'
            'else: sys.exit("unexpected " + " ".join(args))\n')
        self.verify("feedback", "--notify", "a", "Rename it to Triggerbot", session=False)
        card = self.board_file()["slices"][0]
        self.assertEqual((card["status"], card.get("notify")), ("working", None))
        [args] = [json.loads(line) for line in (self.home / "started").read_text().splitlines()]
        self.assertIn("verify_slice=a", args)
        self.assertIn(str(self.main), args)
        self.assertTrue(any("Rename it to Triggerbot" in a for a in args))

    def test_feedback_without_a_session_requires_one_active_slice_owner(self):
        self.paseo_record(1, "spawn")
        self.ready_for_feedback(session=False)
        before = self.board_file()
        for count in (2,):
            with self.subTest(matches=count):
                for i in range(count):
                    self.paseo_record(i + 2, "slice", provider="codex" if i else "omp")
                result = self.verify("feedback", "--notify", "a", "Fix the handle", check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.board_file(), before)
                self.assertFalse((self.home / "sent").exists())

    def test_feedback_does_not_reassign_an_unavailable_owner_or_lose_a_failed_send(self):
        self.paseo_record(2, "slice", provider="codex")  # Not the stamped owner.
        self.ready_for_feedback()
        before = self.board_file()
        for attrs in ({"repo": "elsewhere"}, {"archivedAt": iso(1)}, {"lastStatus": "closed"},
                      {"lastStatus": "error"}, {"crashRecovery": {"status": "checking"}},
                      {"crashRecovery": {"status": "exhausted"}}):
            with self.subTest(attrs=attrs):
                self.paseo_record(1, "spawn", persistence={"nativeHandle": str(self.session)}, **attrs)
                result = self.verify("feedback", "--notify", "a", "Fix the handle", check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.board_file(), before)
        self.assertFalse((self.home / "sent").exists())
        self.paseo_record(1, "spawn", persistence={"nativeHandle": str(self.session)})
        (self.home / "reject").touch()
        result = self.verify("feedback", "--notify", "a", "Fix the handle", check=False)
        self.assertIn("send rejected", result.stderr)
        self.assertEqual(self.board_file(), before)

    def test_recovery_events_are_scoped_to_the_owning_project_and_never_steer_a_crashed_hub(self):
        crash = {"id": "one", "at": iso(5), "status": "checking", "reason": "SIGTERM", "attempts": 1}
        self.paseo_record(1, "slice", crashRecovery=crash)
        hub = self.paseo_record(2, "hub")
        self.paseo_record(3, "hub", repo="other")
        self.paseo_record(4, "slice", repo="other", archivedAt=iso(1), crashRecovery=crash)
        self.paseo_record(5, "slice", repo="other")
        events = json.loads(self.verify("recovery-events").stdout)
        self.assertEqual([(e["name"], e["hub"], e["reason"]) for e in events], [("a", hub, "SIGTERM")])
        by = str(self.home / "other-session.jsonl")
        self.paseo_record(1, "slice", crashRecovery=crash, launchEnv={"VERIFY_SPAWNED_BY": by})
        side = self.paseo_record(6, "hub-side", persistence={"nativeHandle": by})
        self.assertEqual(json.loads(self.verify("recovery-events").stdout)[0]["hub"], side)
        self.paseo_record(6, "hub-side", archivedAt=iso(1), persistence={"nativeHandle": by})
        self.paseo_record(2, "hub", crashRecovery={**crash, "id": "hub", "status": "exhausted", "attempts": 2})
        events = json.loads(self.verify("recovery-events").stdout)
        self.assertEqual({e["id"] for e in events}, {"one", "hub"})
        self.assertFalse(any(e.get("hub") for e in events))

    def test_idle_spawn_needs_user_attention_and_resumes_once_per_reply(self):
        self.setup_paseo_send()
        aid = self.paseo_record(1, "spawn", persistence={"nativeHandle": str(self.session)})
        self.verify("start", "a", "--title", "Door")
        self.write(self.session, [msg("user", "Fix it", 50), *Trace.call("commit", "eval", 30, 25, 20),
                                  {"type": "custom", "customType": "session_exit", "timestamp": iso(19),
                                   "data": {"kind": "normal"}}], append=True)
        a = self.slices()["a"]
        self.assertEqual((a["needs_attention"], a["owner_pane"], a["stale"]), (True, aid, False))
        self.assertIn("Needs attention", self.verify("hub-digest").stdout)
        resume = ("resume-slice", "a", aid)
        self.env["VERIFY_HUB"] = "demo"
        for args in [resume, ("msg", "a", "continue")]:
            self.assertNotEqual(self.verify(*args, check=False).returncode, 0)
        self.env.pop("VERIFY_HUB")
        self.assertNotEqual(self.verify("resume-slice", "a", "wrong", check=False).returncode, 0)
        (self.home / "reject").touch()
        self.assertIn("send rejected", self.verify(*resume, check=False).stderr)
        (self.home / "reject").unlink()
        self.verify(*resume)
        self.assertNotIn("needs_attention", self.slices()["a"])
        self.assertNotEqual(self.verify(*resume, check=False).returncode, 0)
        [(args, prompt)] = [json.loads(line) for line in (self.home / "sent").read_text().splitlines()]
        self.assertEqual(args, ["send", aid, "--no-wait", "--behavior", "steer"])
        self.assertIn("verify submit a", prompt)
        self.write(self.session, [msg("user", prompt, 10), *Trace.call("check", "bash", 7, 6, 5)], append=True)
        self.assertTrue(self.slices()["a"]["needs_attention"])
        self.verify("status", "a", "blocked", "--note", "Need access")
        self.assertNotIn("needs_attention", self.slices()["a"])
        self.assertNotEqual(self.verify(*resume, check=False).returncode, 0)

    def test_paseo_attention_excludes_pauses_and_recovery(self):
        self.setup_paseo_send()
        handle = {"nativeHandle": str(self.session)}
        aid = self.paseo_record(1, "slice", persistence=handle)
        self.verify("start", "a", "--title", "Door")
        self.write(self.session, [msg("user", "Build", 30), *Trace.call("commit", "eval", 25, 22, 20)], append=True)
        for attrs in ({"lastStatus": "running"}, {"lastStatus": "closed"}, {"archivedAt": iso(1)},
                      *({"crashRecovery": {"status": status, "attempts": 1, "reason": "exit"}}
                        for status in ("pending", "checking", "exhausted"))):
            self.paseo_record(1, "slice", persistence=handle, **attrs)
            self.assertNotIn("needs_attention", self.slices()["a"])
            self.assertNotEqual(self.verify("resume-slice", "a", aid, check=False).returncode, 0)
        self.paseo_record(1, "slice", persistence=handle)
        self.write(self.session, [msg("user", "Again", 10), msg("assistant", [], 5, stopReason="aborted")], append=True)
        self.assertNotIn("needs_attention", self.slices()["a"])
        self.assertNotEqual(self.verify("resume-slice", "a", aid, check=False).returncode, 0)
        self.assertFalse((self.home / "sent").exists())

    def test_paseo_exhaustion_is_visible_but_not_a_hub_retry_and_user_stops_stay_stopped(self):
        crash = {"id": "one", "at": iso(5), "status": "exhausted", "reason": "SIGTERM", "attempts": 2}
        owner = {"nativeHandle": str(self.session)}
        self.paseo_record(1, "slice", persistence=owner, crashRecovery=crash)
        a = self.ended("sigterm", quiet=1500)
        self.assertEqual((a["status"], a["recovery"]), ("working", crash))
        self.assertIn("2 failed restarts", a["note"])
        self.assertNotIn("reopen", a)
        self.assertNotIn("closed", a)
        self.assertFalse(a["stale"])
        self.assertNotIn("hub_resume", self.verify("hub-digest").stdout)
        self.env["VERIFY_HUB"] = "demo"
        for args in [("resume-tab", str(self.session), "--restore"), ("msg", "a", "retry")]:
            r = self.verify(*args, check=False)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("Paseo", r.stderr)
        self.env.pop("VERIFY_HUB")
        for attrs in [{"lastStatus": "idle"}, {"lastStatus": "closed"}, {"archivedAt": iso(1)}]:
            self.paseo_record(1, "slice", persistence=owner, **attrs)
            a = self.slices()["a"]
            self.assertFalse(a["stale"])
            self.assertFalse(set(a).intersection({"reopen", "closed", "stopped", "recovery"}))
            self.env["VERIFY_HUB"] = "demo"
            self.assertIn("Paseo", self.verify("msg", "a", "go on", check=False).stderr)
            self.env.pop("VERIFY_HUB")
        self.assertEqual(json.loads(self.verify("recovery-events").stdout), [])

    def test_a_working_slice_whose_session_was_killed_mid_turn_says_so_at_once_and_is_restored(self):
        a = self.ended("sigterm")
        self.assertTrue(a["stale"], "two minutes after the kill, not twenty")
        self.assertEqual((a["closed"]["reason"], a["closed"]["mid_turn"], a["closed"]["how"]),
                         ("sigterm", True, "a sigterm signal killed it in the middle of a turn"))
        self.assertTrue(115 <= a["closed"]["ago"] < 180, a["closed"])
        key = a["reopen"].pop("key")
        self.assertEqual(a["reopen"], {"session": str(self.session), "cwd": str(self.main), "restore": True})
        digest = self.verify("hub-digest").stdout
        self.assertIn("SESSION CLOSED", digest)
        self.assertIn("a sigterm signal killed it in the middle of a turn. The board is restoring it", digest)
        self.assertIn("SESSION CLOSED 2m ago: a sigterm signal killed it in the middle of a turn; the board is restoring it",
                      self.verify("list").stdout)
        # Each exit is restored once: a second kill is another exit.
        self.assertNotEqual(self.ended("sigterm", quiet=90)["reopen"]["key"], key)
        # A session being reopened does not run for a moment either.
        self.assertNotIn("closed", self.ended("sigterm", quiet=20))

    def test_a_closed_tab_is_flagged_but_never_reopened_by_the_board(self):
        a = self.ended("sighup")
        self.assertEqual((a["stale"], a["closed"]["how"]), (True, "its tab was closed in the middle of a turn"))
        self.assertNotIn("reopen", a, "the user may have closed it on purpose")
        self.assertIn("until it is reopened (hub_resume)", self.verify("hub-digest").stdout)
        # Explicit /exit mid-turn is deliberate too: flagged, not reopened.
        a = self.ended("exit", kind="normal")
        self.assertEqual((a["closed"]["how"], "reopen" in a), ("omp exited in the middle of a turn", False))
        # No exit record (SIGKILL, OOM) or fatal crash mid-turn: restored, keyed by mtime/exit time.
        a = self.ended(None)
        self.assertEqual((a["closed"]["how"], a["reopen"]["restore"]), ("it left no exit record in the middle of a turn", True))
        no_rec_key = a["reopen"]["key"]
        self.assertNotEqual(self.ended(None, quiet=90)["reopen"]["key"], no_rec_key)
        a = self.ended("uncaughtException", kind="fatal")
        self.assertEqual((a["closed"]["how"], a["reopen"]["restore"]), ("omp crashed in the middle of a turn", True))
        # An omp runs it again: the old exit record means nothing.
        self.run_session()
        self.set_tern_panes([PANE])
        a = self.ended("sigterm")
        self.assertEqual((a.get("closed"), a.get("reopen")), (None, None))

    def spawn_pane_proc(self, pane, hold=None):
        code = ("import sys, time\nf = open(sys.argv[1])\nprint(1, flush=True)\ntime.sleep(120)" if hold
                else "import time\nprint(1, flush=True)\ntime.sleep(120)")
        argv = [sys.executable, "-c", code, *([str(hold)] if hold else [])]
        p = subprocess.Popen(argv, env=dict(self.env, TERN_PANE=str(pane)), stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)

    def test_a_session_lost_to_a_tern_daemon_restart_is_restored_in_place(self):
        ls = json.loads((self.home / "tern-ls.json").read_text())
        ls["sessions"][0]["tabs"][0]["blocks"].append({
            "id": 99, "title": "A", "cwd": str(self.main), "program": "/bin/bash", "live": True,
            "args": ["-c", 'builtin exec -a "$1" -- "$r" "${@:2}"', "tern", "/home/u/.local/bin/omp",
                     "--config", "/x/quiet.yml", "--session-dir", str(self.sdir)],
            "command": f"bash -lc 'exec \"$@\"' bash {VERIFY} spawn-run --repo demo --slice a"})
        (self.home / "tern-ls.json").write_text(json.dumps(ls))
        self.spawn_pane_proc(99)
        a = self.ended("sighup")
        self.assertEqual(a["closed"]["how"], "the Tern daemon stopped it and lost it on restart in the middle of a turn")
        self.assertEqual(a["reopen"]["restore"], True)
        self.assertEqual(a["reopen"]["replace"], 99)
        # resume-tab --replace swaps pane 99 in place (split + rename + close), no new tab.
        self.log.unlink()
        out = json.loads(self.verify("resume-tab", str(self.session), "--restore", "--replace", "99", "--pane", "5", "--json").stdout)
        self.assertEqual(out, {"ok": True, "pane": 88})
        cmds = [argv[0] for _, argv in self.calls()]
        self.assertEqual(cmds, ["ls", "ls", "split", "rename", "close", "ls"])
        split_argv = next(argv for _, argv in self.calls() if argv[0] == "split")
        self.assertEqual(split_argv[:6], ["split", "99", "right", "--cwd", str(self.main), "--json"])
        self.assertEqual(split_argv[-4:], [VERIFY, "resume", str(self.session), "--restore"])
        self.assertIn(["close", "99"], [argv for _, argv in self.calls()])
        # If the user started typing in the lost pane (it now holds a transcript),
        # the lost session is still restored, but in a new tab without closing pane 99.
        other = self.sdir / "2026-11-23T11-00-00-000Z_other.jsonl"
        self.write(other, [{"type": "session", "timestamp": iso(5), "cwd": str(self.main)}])
        self.spawn_pane_proc(99, hold=other)
        a = self.ended("sighup")
        self.assertTrue(a["reopen"]["restore"])
        self.assertNotIn("replace", a["reopen"])
        self.log.unlink()
        out = json.loads(self.verify("resume-tab", str(self.session), "--restore", "--replace", "99", "--pane", "5", "--json").stdout)
        self.assertEqual(out, {"ok": True, "pane": 77})
        self.assertNotIn("close", [argv[0] for _, argv in self.calls()])

    def test_a_crash_looping_session_stops_restoring_after_the_hourly_budget(self):
        for _ in range(3):
            self.verify("resume-tab", str(self.session), "--restore", "--pane", "5", "--json")
        a = self.ended("sigterm")
        self.assertNotIn("reopen", a, "three restores in an hour leaves it to a person")
        self.assertIn("(restored 3 times in the last hour)", a["closed"]["how"])
        # Once those restores are over an hour old, restoring works again.
        rec = self.home / ".cache" / "verify" / "restores.json"
        rec.write_text(json.dumps({os.path.realpath(self.session): [time.time() - 7200] * 3}))
        self.assertTrue(self.ended("sigterm")["reopen"]["restore"])
    def test_resume_restore_runs_omp_restore(self):
        (self.home / "bin" / "omp").write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
        (self.home / "bin" / "omp").chmod(0o755)
        self.assertEqual(self.verify("resume", "--restore", str(self.session)).stdout.splitlines()[2:], ["--restore", str(self.session)])
        self.assertEqual(self.verify("resume", str(self.session)).stdout.splitlines()[2:], ["--resume", str(self.session)])

    def test_the_chat_shows_a_brief_file_as_the_message_it_holds(self):
        self.verify("start", "a", "--title", "A")
        wrapped = (f'<file name="{self.media}/briefs/0123456789ab.md">\nAdd a rope\n\n(Started from the verify board for demo.)\n\n</file>\n'
                   "The file above is your brief. Carry it out.")
        self.write(self.session, [{"type": "session", "timestamp": iso(100), "cwd": str(self.main)},
                                  msg("user", [{"type": "text", "text": wrapped}], 90),
                                  msg("assistant", [{"type": "text", "text": "On it."}], 80, stopReason="stop")])
        chat = self.slices()["a"]["live"]["chat"]
        self.assertEqual(chat[0]["text"], "Add a rope\n\n(Started from the verify board for demo.)")

    def test_a_message_to_a_slice_at_a_form_is_queued_and_says_it_waits_for_the_answer(self):
        self.ask_slice()
        out = json.loads(self.verify("msg", "--json", "--", "a", "Skip it for now").stdout)
        self.assertIn('waits on a question form in its tab ("Production sync")', out["note"])
        s = self.board_file()["slices"][0]
        self.assertEqual((s["notify"], s["notify_kind"], s["notify_text"]), ("pending", "message", "Skip it for now"))
        self.assertIsNotNone(self.slices()["a"].get("ask"), "the form stays open for the user")

    def test_hub_runs_omp_with_the_quiet_settings(self):
        (self.home / "bin" / "omp").write_text('#!/bin/sh\nprintf "%s\\n" "$@"\n')
        (self.home / "bin" / "omp").chmod(0o755)
        argv = self.verify("hub").stdout.splitlines()
        self.assertEqual(argv[0], "--config", "the board notifies for an orchestrator, not its own tab")
        self.assertIn("programStatus: false", Path(argv[1]).read_text())
        self.assertNotIn("--model", argv)
        self.assertEqual(argv[2:4], ["--session-dir", str(self.home / ".omp" / "agent" / "hub-sessions" / "demo")])

    def test_hub_side_runs_a_fresh_session_on_the_orchestrators_model(self):
        (self.home / "bin" / "omp").write_text('#!/bin/sh\nprintf "%s\\n" "$@"\necho "side=$VERIFY_HUB_SIDE"\n')
        (self.home / "bin" / "omp").chmod(0o755)
        hub = self.home / ".omp" / "agent" / "hub-sessions" / "demo" / "s.jsonl"
        self.write(hub, [{"type": "session"}, {"type": "model_change", "model": "anthropic/claude-opus-5-5"}])
        out = self.verify("hub", "--side").stdout.splitlines()
        self.assertEqual(out[2:6], ["--model", "anthropic/claude-opus-5-5",
                                    "--session-dir", str(self.home / ".omp" / "agent" / "hub-side-sessions" / "demo")])
        self.assertNotIn("--continue", out, "each second orchestrator starts a new conversation")
        self.assertEqual(out[-1], "side=1")
        self.assertEqual(self.verify("hub").stdout.splitlines()[-1], "side=", "the repo's own orchestrator is not one")

    def test_resume_tab_opens_resume_in_a_background_tab(self):
        out = json.loads(self.verify("resume-tab", str(self.session), "--pane", "5", "--json").stdout)
        self.assertEqual(out, {"ok": True, "pane": 77})
        new = [argv for _, argv in self.calls() if argv[0] == "new"]
        self.assertEqual(new, [["new", "tab", "Board", "--cwd", str(self.main), "--json", "--",
                                "bash", "-lc", 'exec "$@"', "bash", VERIFY, "resume", str(self.session)]])
        self.verify("resume-tab", "--restore", str(self.session), "--pane", "5", "--json")
        self.assertEqual([argv for _, argv in self.calls() if argv[0] == "new"][-1][-4:],
                         [VERIFY, "resume", str(self.session), "--restore"])
        self.assertIn(["rename", "77", "Demo orchestrator"], [argv for _, argv in self.calls()])
        self.assertNotIn("focus", [argv[0] for _, argv in self.calls()])

    def test_resume_tab_returns_the_pane_already_running_it(self):
        self.run_session()
        out = json.loads(self.verify("resume-tab", str(self.session), "--pane", "5", "--json").stdout)
        self.assertEqual(out, {"ok": True, "pane": PANE})
        self.assertEqual(self.calls(), [])

    def test_resume_tab_sees_an_idle_resumed_omp(self):
        # A resumed omp opens its transcript only on its first write.
        self.run_session(resumed=True)
        out = json.loads(self.verify("resume-tab", str(self.session), "--pane", "5", "--json").stdout)
        self.assertEqual(out, {"ok": True, "pane": PANE})
        self.assertEqual(self.calls(), [])


class Split(Hub):
    """`verify split`, which quick actions use to open an agent beside the
    board, with a fake tern that logs each call (TERN_PANE, then its argv).
    A board block shows any game, so its cwd is often home."""

    def setUp(self):
        super().setUp()
        self.log = self.home / "tern-calls.jsonl"
        (self.home / "bin" / "tern").write_text(
            '#!/usr/bin/env python3\nimport json, os, sys\n'
            'home = os.environ["HOME"]\n'
            'open(os.path.join(home, "tern-calls.jsonl"), "a").write(json.dumps([os.environ.get("TERN_PANE"), sys.argv[1:]]) + "\\n")\n'
            'if sys.argv[1] == "ls": print(open(os.path.join(home, "tern-ls.json")).read())\n')

    def calls(self):
        return [json.loads(line) for line in self.log.read_text().splitlines()] if self.log.exists() else []

    def set_ls(self, tabs):
        (self.home / "tern-ls.json").write_text(json.dumps({"sessions": [
            {"id": 1, "name": "Games", "tabs": tabs}], "detached": []}))

    def block(self, i, program="/bin/bash", cwd=None, cols=80, rows=50, exited=None):
        return {"id": i, "program": program, "cwd": cwd or str(self.home), "cols": cols, "rows": rows, "exited": exited}

    def split(self, *args, pane=None):
        env = dict(self.env, **({"VERIFY_PANE": str(pane)} if pane is not None else {}))
        return subprocess.run([sys.executable, VERIFY, "split", *args], cwd=self.main, env=env,
                              capture_output=True, text=True, timeout=60)

    def test_splits_the_largest_live_block_beside_the_board_that_ran_it(self):
        self.set_ls([{"id": 8, "blocks": None},
                     {"id": 9, "blocks": [self.block(5, "verify-board.board", cols=200, rows=60), self.block(6, cols=50, rows=50),
                                          self.block(7, cols=200, rows=50), self.block(3, cols=300, rows=90, exited=0)]}])
        r = self.split("--", "omp", "Cut a release.", pane=5)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.calls()[-1], ["5", ["split", "7", "right", "--cwd", str(self.main), "--", "omp", "Cut a release."]])

    def test_without_a_pane_it_finds_the_tab_by_a_block_in_the_repo(self):
        self.set_ls([{"id": 9, "blocks": [self.block(5, "verify-board.board"), self.block(6, cwd=str(self.main / "src"))]}])
        self.assertEqual(self.split("--dry-run").stdout, "6 down\n")

    def test_no_tab_for_the_repo_opens_a_new_tab(self):
        self.set_ls([{"id": 9, "blocks": [self.block(5)]}])
        r = self.split("--", "omp", "x", pane=404)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.calls()[-1][1][:5], ["new", "tab", "--cwd", str(self.main), "--"])


FAKE_TERN = r'''#!/usr/bin/env python3
import json, os, sys
home = os.environ["HOME"]
p = os.path.join(home, "tern-ls.json")
a = sys.argv[1:]
open(os.path.join(home, "tern-calls.jsonl"), "a").write(json.dumps([os.environ.get("TERN_PANE"), a]) + "\n")
d = json.load(open(p))


def tabs():
    return [(s, t) for s in d["sessions"] for t in s["tabs"]]


def take(i):
    for s, t in tabs():
        for b in t["blocks"]:
            if b["id"] == i:
                t["blocks"].remove(b)
                if not t["blocks"]:
                    s["tabs"].remove(t)
                    # A window drops the emptied session, after `ls` saw it.
                    s["gone"] = not s["tabs"] and d.get("window_drops", False)
                return b
    sys.exit("no block %d" % i)


if a[0] == "ls":
    print(json.dumps(d))
    sys.exit()
if a[0] == "new":
    d["sessions"] = [s for s in d["sessions"] if not s.get("gone")]
    s = next((s for s in d["sessions"] if s["name"] == a[2]), None)
    if (a[1] == "tab") != bool(s):
        sys.exit("no session is called that" if a[1] == "tab" else "a session is already called that")
    if not s:
        s = {"id": len(d["sessions"]) + 1, "name": a[2], "tabs": []}
        d["sessions"].append(s)
    d["next"] = d.get("next", 76) + 1
    s["tabs"].append({"id": d["next"] + 1000, "blocks": [{"id": d["next"], "focused": True}]})
    print(json.dumps({"block": d["next"]}))
if a[0] == "move":
    b = take(int(a[1]))
    next(t for _, t in tabs() if any(x["id"] == int(a[3]) for x in t["blocks"]))["blocks"].append(b)
if a[0] == "close":
    take(int(a[1]))
json.dump(d, open(p, "w"))
'''


class Restyle(Hub):
    """`restyle`, with a fake tern whose `inspect` lists the clients in
    tern-clients.json and which logs every other call."""

    def setUp(self):
        super().setUp()
        self.log = self.home / "tern-calls.log"
        (self.home / "bin" / "tern").write_text(
            '#!/bin/sh\nif [ "$1" = inspect ]; then cat "$HOME/tern-clients.json"; else echo "$*" >> "$HOME/tern-calls.log"; fi\n')
        self.state = self.home / ".cache" / "verify" / "restyle.json"

    def restyle(self, *clients):
        (self.home / "tern-clients.json").write_text(json.dumps({"clients": [
            {"conn": conn, "kind": kind, "since": conn * 1000, "identity": {"hops": [{"principal": who}]}}
            for conn, kind, who in clients]}))
        self.log.unlink(missing_ok=True)
        out = self.verify("restyle").stdout.strip()
        return out, self.log.read_text().split("\n")[:-1] if self.log.exists() else []

    def test_a_remote_window_that_comes_back_gets_the_sheet_once(self):
        reload = ["plugin reload verify-board"]
        # Windows on this machine read the sheet from disk themselves.
        self.assertEqual(self.restyle((2, "window", "me"), (3, "cli", "me")), ("current", []))
        # A remote window attaches: it may hold any sheet.
        self.assertEqual(self.restyle((2, "window", "me"), (7, "remote", "phone")), ("reloaded", reload))
        self.assertEqual(self.restyle((2, "window", "me"), (7, "remote", "phone")), ("current", []))
        # It leaves and comes back on a new connection with the sheet unchanged.
        self.assertEqual(self.restyle((2, "window", "me")), ("current", []))
        self.assertEqual(self.restyle((8, "remote", "phone")), ("current", []))
        # Another remote window attaches.
        self.assertEqual(self.restyle((8, "remote", "phone"), (9, "remote", "laptop")), ("reloaded", reload))
        # The sheet changes after the last reload the phone was attached
        # for. A window still attached had the change as it happened; the
        # phone gets one reload when it comes back, however many connections
        # it holds, and the laptop, attached for that reload, needs none.
        state = json.loads(self.state.read_text())
        state["phone"]["at"] = 0
        self.state.write_text(json.dumps(state))
        self.assertEqual(self.restyle((8, "remote", "phone"), (9, "remote", "laptop")), ("current", []))
        self.assertEqual(self.restyle((10, "remote", "phone"), (11, "remote", "phone"), (9, "remote", "laptop")),
                         ("reloaded", reload))
        self.assertEqual(self.restyle((10, "remote", "phone"), (11, "remote", "phone"), (12, "remote", "laptop")),
                         ("current", []))


class Dock(Hub):
    """`hub --dock` and `hub-tend`, with a fake tern that logs each call
    (TERN_PANE, then its argv) and applies `new`, `move` and `close` to its
    `tern ls` state: board pane 5 is alone in the shown tab of the session
    Games, and new blocks are numbered from 77."""

    def setUp(self):
        super().setUp()
        self.log = self.home / "tern-calls.jsonl"
        self.set_blocks([5])
        (self.home / "bin" / "tern").write_text(FAKE_TERN)
        self.hub_file = self.home / ".omp" / "agent" / "hub-sessions" / "demo" / "s.jsonl"

    def set_blocks(self, ids):
        (self.home / "tern-ls.json").write_text(json.dumps({"sessions": [{"id": 1, "name": "Games", "shown": True, "tabs": [
            {"id": 9, "shown": True, "blocks": [{"id": i, "focused": i == 5} for i in ids]}]}], "detached": []}))

    def tabs(self):
        ls = json.loads((self.home / "tern-ls.json").read_text())
        return {s["name"]: [[b["id"] for b in t["blocks"]] for t in s["tabs"]] for s in ls["sessions"]}

    def calls(self, *verbs):
        lines = self.log.read_text().splitlines() if self.log.exists() else []
        return [argv for _, argv in map(json.loads, lines) if not verbs or argv[0] in verbs]

    def dock(self, *args):
        return json.loads(self.verify("hub", "--dock", "--pane", "5", "--json", *args).stdout)

    def tend(self):
        return json.loads(self.verify("hub-tend", "--pane", "5", "--json").stdout)

    def hub_spoke(self, ago):
        self.write(self.hub_file, [{"type": "session", "timestamp": iso(ago)}])
        os.utime(self.hub_file, (time.time() - ago, time.time() - ago))

    def test_dock_starts_the_orchestrator_and_puts_it_beside_the_board(self):
        self.assertEqual(self.dock(), {"ok": True, "docked": True, "pane": 77})
        self.assertEqual(self.tabs(), {"Games": [[5, 77]], "Orchestrators": []})
        self.assertEqual(self.calls("new"), [["new", "session", "Orchestrators", "--cwd", str(self.main), "--json", "--",
                                              "bash", "-lc", 'exec "$@"', "bash", VERIFY, "hub", "--repo", "demo"]])
        self.assertIn(["rename", "77", "Orchestrator · demo"], self.calls())
        self.assertEqual(self.calls("move", "focus"), [["move", "77", "right-of", "5"], ["focus", "77"]])
        self.assertEqual(json.loads((self.media / "hub.json").read_text())["pane"], 77)
        # Already beside the board: nothing opens or moves.
        self.assertEqual(self.dock()["pane"], 77)
        self.assertEqual(len(self.calls("new", "move")), 2)

    def test_dock_swaps_out_another_games_orchestrator_after_taking_its_side(self):
        other = self.home / "worktrees" / "other" / "_media"
        other.mkdir(parents=True)
        (other / "verify.json").write_text(json.dumps(
            {"version": 1, "repo": "other", "integration": {"path": None, "branch": None}, "slices": []}))
        (other / "hub.json").write_text(json.dumps({"pane": 60, "at": 1}))
        self.set_blocks([5, 60])
        self.assertEqual(self.dock("--follow"), {"ok": True, "docked": True, "pane": 77})
        self.assertEqual(self.tabs(), {"Games": [[5, 77]], "Orchestrators": [[60]]})
        # The other's tab opens first, then the new one goes beside the old
        # before the old leaves, so the split keeps its width.
        self.assertEqual([argv[:3] for argv in self.calls("new", "move")],
                         [["new", "session", "Orchestrators"], ["new", "tab", "Orchestrators"],
                          ["move", "77", "right-of"], ["move", "60", "right-of"]])
        self.assertEqual(self.calls("move"), [["move", "77", "right-of", "60"], ["move", "60", "right-of", "78"]])
        self.assertIn(["rename", "60", "Orchestrator · other"], self.calls())
        self.assertEqual(self.calls("focus"), [], "following a tab switch leaves the keyboard focus alone")

    def test_dock_swap_never_leaves_the_orchestrators_session_empty(self):
        # This game's orchestrator is the last one in the Orchestrators
        # session. A window drops a session its last tab left, so the other
        # game's tab opens there before this one moves out.
        other = self.home / "worktrees" / "other" / "_media"
        other.mkdir(parents=True)
        (other / "verify.json").write_text(json.dumps(
            {"version": 1, "repo": "other", "integration": {"path": None, "branch": None}, "slices": []}))
        (other / "hub.json").write_text(json.dumps({"pane": 60, "at": 1}))
        self.media.mkdir(parents=True)
        (self.media / "hub.json").write_text(json.dumps({"pane": 61, "at": 1}))
        (self.home / "tern-ls.json").write_text(json.dumps({"window_drops": True, "detached": [], "sessions": [
            {"id": 1, "name": "Games", "shown": True, "tabs": [{"id": 9, "shown": True, "blocks": [
                {"id": 5, "focused": True}, {"id": 60, "focused": False}]}]},
            {"id": 2, "name": "Orchestrators", "shown": False, "tabs": [{"id": 10, "blocks": [{"id": 61}]}]}]}))
        self.assertEqual(self.dock("--follow"), {"ok": True, "docked": True, "pane": 61})
        self.assertEqual(self.tabs(), {"Games": [[5, 61]], "Orchestrators": [[60]]})
        self.assertEqual([argv[0] for argv in self.calls()], ["ls", "new", "move", "move", "close", "rename"])
        self.assertEqual(self.calls("new")[0][:3], ["new", "tab", "Orchestrators"])

    def test_dock_opens_the_orchestrators_session_again_when_a_window_dropped_it(self):
        # `tern ls` still lists the session a window has just dropped.
        other = self.home / "worktrees" / "other" / "_media"
        other.mkdir(parents=True)
        (other / "verify.json").write_text(json.dumps(
            {"version": 1, "repo": "other", "integration": {"path": None, "branch": None}, "slices": []}))
        (other / "hub.json").write_text(json.dumps({"pane": 60, "at": 1}))
        self.media.mkdir(parents=True)
        (self.media / "hub.json").write_text(json.dumps({"pane": 61, "at": 1}))
        (self.home / "tern-ls.json").write_text(json.dumps({"detached": [], "sessions": [
            {"id": 1, "name": "Games", "shown": True, "tabs": [{"id": 9, "shown": True, "blocks": [
                {"id": 5, "focused": True}, {"id": 60, "focused": False}, {"id": 61, "focused": False}]}]},
            {"id": 2, "name": "Orchestrators", "shown": False, "gone": True, "tabs": []}]}))
        self.assertEqual(self.dock("--follow"), {"ok": True, "docked": True, "pane": 61})
        self.assertEqual(self.tabs(), {"Games": [[5, 61]], "Orchestrators": [[60]]})
        self.assertEqual([argv[:3] for argv in self.calls("new")],
                         [["new", "tab", "Orchestrators"], ["new", "session", "Orchestrators"]])

    def test_dock_follow_leaves_a_board_with_no_orchestrator_alone(self):
        self.assertEqual(self.dock("--follow"), {"ok": True, "docked": False})
        self.assertEqual([argv[0] for argv in self.calls()], ["ls"])

    def test_tend_starts_an_orchestrator_for_open_work_and_closes_it_when_idle(self):
        self.assertEqual(self.tend(), {"ok": True, "started": [], "closed": [], "retired": []})
        self.verify("start", "a", "--title", "A")
        self.assertEqual(self.tend()["started"], ["demo"])
        self.assertEqual(self.tabs(), {"Games": [[5]], "Orchestrators": [[77]]})
        self.assertEqual(self.tend()["started"], [], "it is running")
        self.hub_spoke(3600)
        self.assertEqual(self.tend()["closed"], [], "its repo still has open work")
        self.verify("drop", "a")
        self.hub_spoke(60)
        self.assertEqual(self.tend()["closed"], [], "it spoke a minute ago")
        self.hub_spoke(3600)
        self.assertEqual(self.tend()["closed"], [], "no orchestrator process runs in the recorded pane")
        p = subprocess.Popen([sys.executable, "-c", "import time\nprint(1, flush=True)\ntime.sleep(120)"],
                             env=dict(self.env, TERN_PANE="77", VERIFY_HUB="demo"), stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)
        self.assertEqual(self.tend()["closed"], ["demo"])
        self.assertEqual(self.tabs()["Orchestrators"], [])

    def test_tend_closes_an_idle_orchestrator_that_never_took_a_turn(self):
        self.verify("start", "a", "--title", "A")
        self.tend()
        self.verify("drop", "a")
        p = subprocess.Popen([sys.executable, "-c", "import time\nprint(1, flush=True)\ntime.sleep(120)"],
                             env=dict(self.env, TERN_PANE="77", VERIFY_HUB="demo"), stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)
        self.assertEqual(self.tend()["closed"], [], "it has no session yet and started just now")
        rec = json.loads((self.media / "hub.json").read_text())
        (self.media / "hub.json").write_text(json.dumps(dict(rec, at=rec["at"] - 3600)))
        self.assertEqual(self.tend()["closed"], ["demo"])

    def test_tend_keeps_an_orchestrator_whose_background_agent_still_works(self):
        self.verify("start", "a", "--title", "A")
        self.tend()
        self.verify("drop", "a")
        self.hub_spoke(3600)
        agent = self.hub_file.with_suffix("") / "Mockups.jsonl"
        self.write(agent, [{"type": "session", "timestamp": iso(3600)}, msg("user", "Draw four mockups", 3600)])
        p = subprocess.Popen([sys.executable, "-c", "import sys, time\nf = open(sys.argv[1])\nprint(1, flush=True)\ntime.sleep(120)",
                              str(agent)], env=dict(self.env, TERN_PANE="77", VERIFY_HUB="demo"), stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)
        self.assertEqual(self.tend()["closed"], [], "its agent wrote just now")
        os.utime(agent, (time.time() - 3600, time.time() - 3600))
        self.assertEqual(self.tend()["closed"], ["demo"])

    def test_tend_keeps_an_idle_orchestrator_that_sits_beside_the_board(self):
        self.dock()
        self.hub_spoke(3600)
        self.assertEqual(self.tend(), {"ok": True, "started": [], "closed": [], "retired": []})
        self.assertEqual(self.tabs()["Games"], [[5, 77]])

    def test_tend_ignores_an_unmerged_approval_too_old_for_the_board(self):
        self.verify("start", "a", "--title", "A")
        path = self.media / "verify.json"
        board = json.loads(path.read_text())
        one = board["slices"][0]
        old = dict(one, id="old", status="approved", updated=iso(86400))
        newer = [dict(one, id=f"s{i}", status="approved", merged="abc123", updated=iso(60 + i)) for i in range(60)]
        board["slices"] = newer + [old]
        path.write_text(json.dumps(board))
        self.assertEqual(self.tend()["started"], [])
        board["slices"] = [old]
        path.write_text(json.dumps(board))
        self.assertEqual(self.tend()["started"], ["demo"])

    def test_tend_does_not_start_an_orchestrator_that_exits_in_a_loop(self):
        self.verify("start", "a", "--title", "A")
        self.tend()
        self.set_blocks([5])  # its omp exited and the tab closed
        self.assertEqual(self.tend()["started"], [])
        rec = json.loads((self.media / "hub.json").read_text())
        (self.media / "hub.json").write_text(json.dumps(dict(rec, at=rec["at"] - 3600)))
        self.assertEqual(self.tend()["started"], ["demo"])


class Every(Hub):
    """`board --json --every`: every repo's board wherever it runs, the ones
    off screen from a short cache."""

    def every(self, *args, cwd=None):
        r = subprocess.run([sys.executable, VERIFY, "board", "--json", "--every", *args], cwd=cwd or self.home,
                           env=self.env, capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        return json.loads(r.stdout)

    def test_every_board_inside_a_repo_and_outside(self):
        self.verify("start", "a", "--title", "A")
        idle = self.home / "worktrees" / "idle" / "_media"
        idle.mkdir(parents=True)
        (idle / "verify.json").write_text(json.dumps(
            {"version": 1, "repo": "idle", "integration": {"path": None, "branch": None}, "slices": []}))
        out = self.every(cwd=self.main)
        self.assertEqual((out["active"], [b["repo"] for b in out["boards"]]), ("demo", ["demo", "idle"]))
        out = self.every()
        self.assertEqual((out["active"], [b["repo"] for b in out["boards"]]), (None, ["demo", "idle"]))
        # How long each game has had nothing going on: none with work open,
        # else since its board or its orchestrator's session last changed.
        os.utime(idle / "verify.json", (time.time() - 900, time.time() - 900))
        ages = {b["repo"]: b["idle_s"] for b in self.every()["boards"]}
        self.assertEqual(ages["demo"], 0)
        self.assertTrue(900 <= ages["idle"] < 960, ages)
        # An orchestrator that just opened counts: omp writes a new session's
        # file only with its first reply.
        (idle / "hub.json").write_text(json.dumps({"pane": 7, "at": int(time.time())}))
        ages = {b["repo"]: b["idle_s"] for b in self.every()["boards"]}
        self.assertLess(ages["idle"], 60, ages)
        os.utime(idle / "hub.json", (time.time() - 900, time.time() - 900))
        # So does a session it starts, even on a cached board that has not read it.
        self.every()
        hub = self.home / ".omp" / "agent" / "hub-sessions" / "idle" / "s.jsonl"
        self.write(hub, [{"type": "session", "timestamp": iso(120)}])
        ages = {b["repo"]: b["idle_s"] for b in self.every()["boards"]}
        self.assertLess(ages["idle"], 60, ages)
        for p in (hub, hub.parent):
            os.utime(p, (time.time() - 120, time.time() - 120))
        (self.home / ".cache" / "verify" / "boards" / "idle.json").unlink()
        ages = {b["repo"]: b["idle_s"] for b in self.every()["boards"]}
        self.assertTrue(120 <= ages["idle"] < 180, ages)
        # A repo with no board yet joins the others as an empty board.
        fresh = self.home / "Games" / "fresh"
        fresh.mkdir()
        subprocess.run(["git", "-C", str(fresh), "init", "-q", "-b", "main"], check=True, env=self.env)
        out = self.every(cwd=fresh)
        self.assertEqual((out["active"], [b["repo"] for b in out["boards"]]), ("fresh", ["demo", "fresh", "idle"]))
        self.assertEqual(out["boards"][1]["slices"], [])

    def test_a_board_carries_its_games_name_in_lower_case_with_hyphens(self):
        self.verify("start", "a", "--title", "A")
        games = self.home / ".config" / "games" / "games.json"
        games.parent.mkdir(parents=True)
        games.write_text(json.dumps({"games": [{"id": "dm", "name": "The Demo: Game", "repo": "Owner/Demo", "aliases": ["the-demo"]},
                                               {"id": "none", "name": "None", "repo": None, "aliases": None}]}))
        self.assertEqual([b["name"] for b in self.every()["boards"]], ["the-demo-game"])
        games.unlink()
        self.assertEqual([b["name"] for b in self.every()["boards"]], ["demo"], "a repo that is no listed game keeps its name")

    def test_a_board_carries_its_games_icon_once_fetched(self):
        self.verify("start", "a", "--title", "A")
        icons = self.home / ".cache" / "verify" / "icons"
        icons.mkdir(parents=True)
        (icons / "index.json").write_text(json.dumps({"at": time.time(), "icons": {"demo": "1-ab.jpg"}}))
        self.assertEqual(self.every()["boards"][0]["icon"], str(icons / "1-ab.jpg"))
        (icons / "stale.jpg").write_bytes(b"x")
        self.verify("game-icons")
        index = json.loads((icons / "index.json").read_text())
        self.assertEqual(index["icons"], {"demo": None}, "a repo with no production universe has no icon")
        self.assertFalse((icons / "stale.jpg").exists(), "icon files the index no longer names are removed")
        self.assertNotIn("icon", self.every()["boards"][0])

    def test_the_newer_of_the_boards_own_icon_and_the_roblox_one_shows(self):
        self.verify("start", "a", "--title", "A")
        icons = self.home / ".cache" / "verify" / "icons"
        icons.mkdir(parents=True)
        (icons / "index.json").write_text(json.dumps({"at": time.time(), "icons": {"demo": "1-ab.jpg"}}))
        prod = icons / "1-ab.jpg"
        prod.write_bytes(b"x")
        own = self.media / "icon-0123456789.jpg"
        own.write_bytes(b"y")
        os.utime(prod, (time.time() - 3600, time.time() - 3600))
        self.assertEqual(self.every()["boards"][0]["icon"], str(own), "an icon set after the Roblox one wins")
        os.utime(own, (time.time() - 7200, time.time() - 7200))
        self.assertEqual(self.every()["boards"][0]["icon"], str(prod),
                         "a Roblox icon the game got after its own icon was set replaces it")

    def cache(self, repo):
        return self.home / ".cache" / "verify" / "boards" / f"{repo}.json"

    def mark(self, repo, age=0.0):
        """Make the cached board tell itself from a fresh one, read `age` seconds ago."""
        c = json.loads(self.cache(repo).read_text())
        c["view"]["approved_total"] = 99
        c["at"] = time.time() - age
        self.cache(repo).write_text(json.dumps(c))

    def totals(self, *args):
        return {b["repo"]: b["approved_total"] for b in self.every(*args)["boards"]}

    def test_a_board_off_screen_comes_from_the_cache_until_it_changes(self):
        self.verify("start", "a", "--title", "A")
        self.every()
        self.mark("demo")
        self.assertEqual(self.totals(), {"demo": 99}, "served from the cache")
        self.assertEqual(self.totals("--focus", "demo"), {"demo": 0}, "the board on screen is read every time")
        self.mark("demo")
        self.verify("start", "b", "--title", "B")
        self.assertEqual(sorted(s["id"] for s in self.every()["boards"][0]["slices"]), ["a", "b"], "a change shows at once")

    def test_one_stale_board_is_read_again_per_call_the_oldest_first(self):
        self.verify("start", "a", "--title", "A")
        idle = self.home / "worktrees" / "idle" / "_media"
        idle.mkdir(parents=True)
        (idle / "verify.json").write_text(json.dumps(
            {"version": 1, "repo": "idle", "integration": {"path": None, "branch": None}, "slices": []}))
        self.every()
        self.mark("demo", 100)
        self.mark("idle", 200)
        self.assertEqual(self.totals(), {"demo": 99, "idle": 0})
        self.assertEqual(self.totals(), {"demo": 0, "idle": 0})
        # A board with nothing open may be older than one with work.
        self.mark("demo", 10)
        self.mark("idle", 10)
        self.assertEqual(self.totals(), {"demo": 0, "idle": 99})

    def test_a_board_with_a_tab_to_close_is_read_every_time(self):
        self.verify("start", "a", "--title", "A")
        self.run_session()
        self.set_tern_panes([PANE])
        self.verify("drop", "a", session=False)
        self.assertEqual(len(self.every()["boards"][0]["close"]), 1)
        self.mark("demo")
        self.assertEqual(self.totals(), {"demo": 0})


class Spawns(Hub):
    def test_spawns_show_until_claimed_or_closed(self):
        self.verify("start", "grapple", "--title", "Grapple hook")
        self.run_session()  # the owner of grapple runs in PANE
        now = int(time.time())
        self.media.mkdir(parents=True, exist_ok=True)
        (self.media / "spawns.json").write_text(json.dumps([
            {"id": "open", "at": now - 600, "title": "Open", "prompt": "p", "pane": 11},
            {"id": "dead", "at": now - 600, "title": "Dead", "prompt": "p", "pane": 12},
            {"id": "fresh", "at": now - 5, "title": "Fresh", "prompt": "p", "pane": 13},
            {"id": "claimed", "at": now - 600, "title": "Claimed", "prompt": "p", "pane": PANE},
        ]))
        self.set_tern_panes([11, PANE])
        spawns = self.board()["spawns"]
        self.assertEqual([(s["id"], s["pane"], s["live"]) for s in spawns], [("open", 11, None)])
        self.assertEqual([e["id"] for e in json.loads((self.media / "spawns.json").read_text())], ["open"])


class Closing(Hub):
    def setUp(self):
        super().setUp()
        self.verify("start", "a", "--title", "A")
        self.verify("start", "b", "--title", "B")
        self.run_session()
        self.set_tern_panes([PANE])

    def closing(self):
        return json.loads((self.media / "closing.json").read_text())

    def test_merged_and_drop_record_the_owner_pane(self):
        self.verify("merged", "a", "abc123", session=False)
        [e] = self.closing()
        self.assertEqual((e["slice"], e["pane"], e["session"]), ("a", PANE, str(self.session)))
        # The session still owns b: its tab stays.
        self.assertEqual(self.board()["close"], [])
        self.verify("drop", "b", session=False)
        close = self.board()["close"]
        self.assertEqual([(c["pane"], c["session"]) for c in close], [(PANE, str(self.session))])
        self.assertEqual({e["slice"] for e in self.closing()}, {"a", "b"})

    def test_closed_and_expired_entries_are_pruned(self):
        self.verify("merged", "a", session=False)
        self.verify("merged", "b", session=False)
        entries = self.closing()
        entries[0]["at"] -= 31 * 60
        (self.media / "closing.json").write_text(json.dumps(entries))
        self.assertEqual([c["slice"] for c in self.board()["close"]], ["b"])
        self.assertEqual([e["slice"] for e in self.closing()], ["b"])
        for p in self.holders:
            p.kill()
            p.wait()
        self.holders = []
        self.set_tern_panes([])
        self.assertEqual(self.board()["close"], [])
        self.assertEqual(self.closing(), [])

    def test_no_close_once_omp_exited_in_the_pane(self):
        self.verify("merged", "a", session=False)
        self.verify("drop", "b", session=False)
        self.assertEqual([c["pane"] for c in self.board()["close"]], [PANE])
        # The user quit omp there: the tab is a shell now and stays open.
        for p in self.holders:
            p.kill()
            p.wait()
        self.holders = []
        self.assertEqual(self.board()["close"], [])
        self.assertEqual({e["slice"] for e in self.closing()}, {"a", "b"})

    def test_landing_records_the_owner_pane(self):
        # The lander lands the slice without `verify merged`: it closes all the same.
        self.verify("approve", "a", session=False)
        landed = 'import json; print(json.dumps({"status": "landed", "pr": {"url": "https://x/pr/1"}}))'
        self.verify("land-run", "a", "--", sys.executable, "-c", landed, session=False)
        self.assertEqual([(e["slice"], e["pane"]) for e in self.closing()], [("a", PANE)])
        self.verify("approve", "b", session=False)
        self.verify("landing", "b", "landed", "--url", "https://x/pr/2", session=False)
        self.assertEqual({e["slice"] for e in self.closing()}, {"a", "b"})
        [c] = self.board()["close"]
        self.assertEqual(c["pane"], PANE)
        self.assertFalse(c["busy"])
        self.assertIsInstance(c["idle_s"], int)
        # Mid-turn (the user's message has no answer yet): the board waits.
        self.write(self.session, [msg("user", "one more thing", 1)], append=True)
        self.assertTrue(self.board()["close"][0]["busy"])

    def test_no_owner_pane_records_nothing(self):
        for p in self.holders:
            p.kill()
            p.wait()
        self.holders = []
        self.verify("merged", "a", session=False)
        self.assertFalse((self.media / "closing.json").exists())


class Thumbs(Hub):
    def test_stale_unreferenced_live_thumbs_are_pruned_hourly(self):
        self.verify("start", "a", "--title", "A")
        thumbs = self.media / ".thumbs"
        thumbs.mkdir(parents=True)
        old = time.time() - 4 * 86400
        for name in ("live-old.jpg", "live-new.jpg", "shot.jpg"):
            (thumbs / name).write_bytes(b"x")
        for name in ("live-old.jpg", "shot.jpg"):
            os.utime(thumbs / name, (old, old))
        self.board()
        self.assertEqual(sorted(p.name for p in thumbs.glob("*.jpg")), ["live-new.jpg", "shot.jpg"])
        # Within the hour nothing is pruned again.
        (thumbs / "live-old2.jpg").write_bytes(b"x")
        os.utime(thumbs / "live-old2.jpg", (old, old))
        self.board()
        self.assertTrue((thumbs / "live-old2.jpg").exists())
        os.utime(thumbs / ".live-pruned", (old, old))
        self.board()
        self.assertFalse((thumbs / "live-old2.jpg").exists())


class Digest(Hub):
    def test_digest_lists_open_slices_spawns_and_approved(self):
        self.verify("start", "grapple", "--title", "Grapple hook", "--note", "rope first")
        self.verify("start", "old", "--title", "Old thing")
        self.verify("merged", "old", session=False)
        out = self.verify("hub-digest").stdout
        self.assertIn("demo verify board: 1 open (1 working), 1 approved.", out)
        self.assertIn("- grapple [working, updated just now] Grapple hook", out)
        self.assertIn("note: rope first", out)
        self.assertIn("Approved and merged: 1; newest: Old thing", out)

    def test_notes_command_makes_the_file_and_prints_a_section(self):
        p = Path(self.verify("notes").stdout.strip())
        self.assertEqual(p, self.media / "notes.md")
        self.assertEqual(p.read_text(), "## Open asks\n\n## Decisions\n\n")
        p.write_text("Dvi's line\n## Decisions\n- keep it\n## Findings\n- x\n")
        self.assertEqual(self.verify("notes", "--section", "Decisions").stdout, "- keep it\n")
        self.assertEqual(self.verify("notes", "--section", "Open asks").stdout, "\n")

    def test_digest_carries_the_notes_and_failed_main_merges(self):
        self.verify("start", "grapple", "--title", "Grapple hook")
        self.verify("start", "old", "--title", "Old thing")
        self.media.joinpath("sync.json").write_text(json.dumps({
            "grapple": {"at": time.time() - 120, "main": "abcdef123", "result": "conflict", "detail": "src/rope.luau"},
            "old": {"at": time.time(), "main": "abcdef123", "result": "checks_failed", "detail": "x"}}))
        self.verify("merged", "old", session=False)
        long_ask = "- 2026-12-01: " + "status " * 300
        self.media.joinpath("notes.md").write_text(f"## Open asks\n- Which color?\n{long_ask}\n\n## Decisions\n- Blue.\n"
                                                   + "- y\n" * 2000 + "- Last rule.\n\n## Findings\n- old\n")
        out = self.verify("hub-digest").stdout
        self.assertIn("Main did not merge into these slices:\n- grapple: merging main (abcdef1) gave conflict 2m ago: src/rope.luau", out)
        self.assertNotIn("- old:", out, "only open slices")
        self.assertIn(f"Hub notes ({self.media / 'notes.md'}), whole:", out)
        self.assertIn(":\n## Open asks\n- Which color?", out)
        self.assertIn("- Last rule.", out, "a long file is never cut")
        self.assertIn("sections beyond Open asks and Decisions (Findings)", out)
        self.assertIn("Open asks hold ", out)

    def test_digest_stays_quiet_about_short_notes(self):
        self.verify("start", "grapple", "--title", "Grapple hook")
        self.media.joinpath("notes.md").write_text("## Open asks\n- 2026-12-01: pull D1 retention on 12-03.\n\n## Decisions\n- Blue.\n")
        out = self.verify("hub-digest").stdout
        self.assertNotIn("sections beyond", out)
        self.assertNotIn("Open asks hold", out)


class Helpers(unittest.TestCase):
    """spark/verify's helpers for spawn briefs and the digest's git counts, called directly."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(os.path.realpath(self.tmp.name))
        self.env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        with mock.patch.dict(os.environ):
            os.environ.pop("VERIFY_HUB_MODEL", None)
            self.v = load_verify()

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, cwd, *args):
        subprocess.run(["git", "-C", str(cwd), *args], check=True, env=self.env, capture_output=True)

    def files(self, base: Path, files: dict[str, str]):
        for rel, body in files.items():
            (base / rel).parent.mkdir(parents=True, exist_ok=True)
            (base / rel).write_text(body)

    def test_paseo_hub_uses_omp_default_unless_overridden_or_resuming(self):
        v = self.v
        v.HOME = self.root
        v.HUB_SESSIONS = self.root / "hubs"
        self.files(self.root, {".omp/agent/config.yml": "modelRoles:\n  default: chosen/model:auto\n"})
        with mock.patch.object(v, "paseo_start") as launch, mock.patch.object(v, "game_name", return_value="Demo"):
            v.paseo_hub("demo", self.root, False)
            self.assertEqual(launch.call_args.kwargs["model"], "chosen/model")
            with mock.patch.object(v, "HUB_MODEL", "override/model"):
                v.paseo_hub("demo", self.root, False)
                self.assertEqual(launch.call_args.kwargs["model"], "override/model")
                self.files(v.HUB_SESSIONS, {"demo/session.jsonl": '{"type":"model_change","model":"saved/model"}\n'})
                v.paseo_hub("demo", self.root, False)
                self.assertEqual(launch.call_args.kwargs["model"], "saved/model")

    def test_paseo_reuses_only_the_archived_chat_with_the_current_full_history(self):
        v = self.v
        v.WORKTREES = self.root / "worktrees"
        v.PASEO_HOME = self.root / "paseo"
        v.HUB_SESSIONS = self.root / "hubs"
        aid = "00000000-0000-4000-8000-000000000001"
        v.record_hub("demo", aid)
        self.files(v.HUB_SESSIONS, {"demo/session.jsonl": '{"type":"model_change","model":"main/model"}\n'})
        transcript = v.HUB_SESSIONS / "demo/session.jsonl"
        os.utime(transcript, (100, 100))
        labels = {"verify_role": "hub", "verify_repo": "demo"}
        rec = {"id": aid, "cwd": str(self.root), "provider": "omp", "labels": labels,
               "archivedAt": "2026-12-01T00:00:00Z", "persistence": {"nativeHandle": str(transcript)}}
        record = f"agents/demo/{aid}.json"
        self.files(v.PASEO_HOME, {record: json.dumps(rec)})
        self.assertIsNone(v.archived_hub("demo", self.root, transcript))
        labels["verify_history"] = "full"
        self.files(v.PASEO_HOME, {record: json.dumps(rec)})
        os.utime(transcript, (1796083201, 1796083201))  # session_exit after archivedAt
        os.utime(v.PASEO_HOME / record, (1796083202, 1796083202))
        with mock.patch.object(v, "paseo_cli") as cli:
            self.assertEqual(v.paseo_hub("demo", self.root, False), aid)
            cli.assert_called_once_with("agent", "reload", aid, timeout=120)
        self.assertIsNone(v.archived_hub("demo", self.root, transcript.with_name("other.jsonl")))
        os.utime(transcript, (1900000000, 1900000000))
        self.assertIsNone(v.archived_hub("demo", self.root, transcript))

    def test_paseo_opens_the_card_transcript_and_keeps_side_chats_separate(self):
        v = self.v
        v.WORKTREES = self.root / "worktrees"
        v.HUB_SESSIONS = self.root / "hubs"
        v.HUB_SIDE_SESSIONS = self.root / "sides"
        self.files(v.HUB_SESSIONS, {
            "demo/first.jsonl": '{"type":"model_change","model":"main/model"}\n',
            "demo/second.jsonl": '{"type":"model_change","model":"old/model"}\n',
            "demo/first/child.jsonl": '{"type":"model_change","model":"child/model"}\n',
        })
        main = v.HUB_SESSIONS / "demo/first.jsonl"
        os.utime(main, (100, 100))
        os.utime(main.with_name("second.jsonl"), (50, 50))
        with mock.patch.object(v, "paseo_start") as launch, mock.patch.object(v, "game_name", return_value="Demo"):
            v.paseo_hub("demo", self.root, False)
            self.assertEqual(launch.call_args.kwargs["fresh_args"], ["--session", str(main)])
            self.assertEqual(launch.call_args.kwargs["model"], "main/model")
            v.paseo_hub("demo", self.root, True)
            self.assertEqual(launch.call_args.kwargs["fresh_args"], [])
            self.assertEqual(launch.call_args.kwargs["model"], "main/model")

    def test_brief_targets_are_existing_repo_files_and_qualified_symbols(self):
        self.files(self.root, {"src/Shared/Rope.luau": "", "tools/check.ts": "", "tests/test_rope.py": "", "a.json": ""})
        text = ("Fix `src/Shared/Rope.luau:12-40` and tools/check.ts, see ./tests/test_rope.py and src/Shared/Rope.luau "
                "again. Not /abs/src/Shared/Rope.luau, https://x.dev/tools/check.ts or missing/Gone.luau. "
                "Call Rope.attach and Rope:detach (not Rope.luau, Rope.server.luau or Roblox.com), then RopeService.Pull.")
        files, symbols = self.v.extract_brief_targets(text, self.root)
        self.assertEqual(files, ["src/Shared/Rope.luau", "tools/check.ts", "tests/test_rope.py"])
        self.assertEqual(symbols, ["Rope.attach", "Rope:detach", "RopeService.Pull"])

    def test_brief_targets_stop_at_six_of_each(self):
        names = [f"m{i}.luau" for i in range(8)]
        self.files(self.root, {n: "" for n in names})
        files, symbols = self.v.extract_brief_targets(" ".join(names) + " " + " ".join(f"M.f{i}" for i in range(8)), self.root)
        self.assertEqual(files, names[:6])
        self.assertEqual(symbols, [f"M.f{i}" for i in range(6)])

    def test_preload_is_empty_without_targets_or_look(self):
        self.files(self.root, {"src/a.luau": "return 1\n"})
        self.v.LOOK_TS = self.root / "no-look.ts"
        self.assertEqual(self.v.preload_look_context(self.root, "Edit src/a.luau"), "")
        self.v.LOOK_TS = self.root / "src" / "a.luau"
        self.assertEqual(self.v.preload_look_context(self.root, "Nothing named here."), "")

    @unittest.skipUnless(shutil.which("bun"), "needs bun")
    def test_preload_asks_look_for_symbols_and_small_files_or_their_heads(self):
        self.files(self.root, {"src/small.luau": "x\n" * 80, "src/long.luau": "x\n" * 81, "look.ts":
                               "export async function look(p, o) { return { text: `[src/small.luau#ABCD]\\n${JSON.stringify(p)}\\n${o.cwd}`, details: {} }; }\n"})
        self.v.LOOK_TS = self.root / "look.ts"
        out = self.v.preload_look_context(self.root, "Edit src/small.luau and src/long.luau for Rope.attach", max_lines=90)
        heading, _, rest = out.partition("\n")
        self.assertEqual(heading, "## Preloaded context (edit anchors ready)")
        body = rest.split("\n\n", 1)[1].splitlines()
        self.assertEqual(body[0], "[src/small.luau#ABCD]")
        self.assertEqual(json.loads(body[1]), {"symbols": ["Rope.attach"], "ranges": ["src/small.luau", "src/long.luau:1-40"],
                                               "worktree": str(self.root), "max_lines": 90, "callers": False, "tests": False})
        self.assertEqual(body[2], str(self.root), "look runs in the worktree, so its paths are the slice's own")
        (self.root / "look.ts").write_text("export async function look() { throw new Error('boom'); }\n")
        self.assertEqual(self.v.preload_look_context(self.root, "Edit src/small.luau"), "", "a failing look never breaks a spawn")

    def test_git_counts_give_ahead_behind_and_dirty_per_worktree(self):
        main, wt = self.root / "main", self.root / "rope"
        main.mkdir()
        self.git(main, "init", "-q", "-b", "main")
        self.git(main, "commit", "-q", "--allow-empty", "-m", "init")
        self.git(main, "worktree", "add", "-q", "-b", "rope", str(wt))
        self.git(wt, "commit", "-q", "--allow-empty", "-m", "rope 1")
        self.git(wt, "commit", "-q", "--allow-empty", "-m", "rope 2")
        self.git(main, "commit", "-q", "--allow-empty", "-m", "main moved")
        (wt / "new.luau").write_text("")
        counts = self.v.slice_git_counts({"rope": str(wt), "gone": str(self.root / "gone")}, "main", budget_s=30)
        self.assertEqual(counts, {"rope": {"behind": 1, "ahead": 2, "dirty": 1}})
        self.assertEqual(self.v.git_counts_text(counts["rope"]), " (+2/-1 dirty=1)")
        self.assertEqual(self.v.git_counts_text({"behind": 0, "ahead": 0, "dirty": 0}), "", "a slice level with main says nothing")
        self.assertEqual(self.v.git_counts_text({"behind": 3, "ahead": 0}), " (+0/-3)")
        self.assertEqual(self.v.git_counts_text(None), "")
        self.v.DIGEST_GIT_S = 30
        slices = [{"id": "rope", "worktree": str(wt)}, {"id": "home", "worktree": str(main)}, {"id": "none"}]
        self.assertEqual(self.v.digest_git_counts(str(main), slices), {"rope": {"behind": 1, "ahead": 2, "dirty": 1}},
                         "the integration checkout itself is no slice worktree")


if __name__ == "__main__":
    unittest.main()
