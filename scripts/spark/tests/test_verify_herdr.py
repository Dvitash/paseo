"""spark/verify on Herdr: panes are herdr-core (`hc`) terminal addresses.

Each test gets a private HOME with one repository, ~/Games/demo, and a fake
`hc` on PATH that models hc 0.1.23's JSON (`server status`, `ls`, `get`,
`run --bg`, `kill`, `rm`, `send`): it keeps its terminals in ~/hc-state.json
and logs each call's argv to ~/hc-calls.jsonl. A test sandbox (HOME under the
temp directory) runs as Tern unless VERIFY_BACKEND says otherwise, so the
subprocess tests set VERIFY_BACKEND=herdr; detection itself is tested in
process.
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
from unittest import mock

VERIFY = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "verify")
HC_VARS = ("HC_TERMINAL_ID", "HC_TERMINAL", "HERDR_TERMINAL")

FAKE_HC = r'''#!/usr/bin/env python3
import json, os, sys
home = os.environ["HOME"]
p = os.path.join(home, "hc-state.json")
a = sys.argv[1:]
open(os.path.join(home, "hc-calls.jsonl"), "a").write(json.dumps(a) + "\n")
d = json.load(open(p)) if os.path.exists(p) else {}
d.setdefault("next", 10)
terms = d.setdefault("terminals", {})


def save():
    json.dump(d, open(p, "w"))


def full(t):
    return {"address": t["address"], "argv": t["argv"], "cols": 200, "created_ms": 1, "cwd": t["cwd"],
            "die_with_parent": False, "exit_code": None, "finished_ms": None,
            "foreground": None if t["state"] != "live" else
            {"argv": t["argv"], "cwd": t["cwd"], "name": os.path.basename(t["argv"][0]), "pid": t.get("pid") or 999999},
            "identity": "ghostty 1.3.2-dev", "keep": True, "labels": t["labels"], "name": None, "notify": False,
            "parent": None, "pid": t.get("pid") or 999999, "reason": t.get("reason"), "reported": False, "rm": False,
            "rows": 120, "screen": "exact", "signal": None, "state": t["state"], "status": None, "status_ms": None,
            "template": None, "title": "", "turn": 0}


def missing(addr):
    print(json.dumps({"error": {"hint": "see `hc ls --all`", "kind": "not_found",
                                "message": "no terminal \"%s\"" % addr}}))
    sys.exit(3)


if a[:2] == ["server", "status"]:
    if d.get("down"):
        print(json.dumps({"error": {"kind": "not_running", "message": "the server is not running"}}))
        sys.exit(1)
    print(json.dumps({"core": {"id": "x", "name": "spark-test"}, "finished": 0, "live": len(terms),
                      "pid": 1, "version": "0.1.23"}))
elif a[0] == "ls":
    print(json.dumps({"hidden_finished": 0, "terminals": [
        {"address": t["address"], "agent": os.path.basename(t["argv"][0]), "cwd": t["cwd"], "state": "live", "turn": 0}
        for t in terms.values() if t["state"] == "live"]}))
elif a[0] == "get":
    t = terms.get(a[1])
    if not t:
        missing(a[1])
    print(json.dumps(full(t)))
elif a[0] == "run":
    at = a.index("--")
    opts, argv = a[1:at], a[at + 1:]
    labels, cwd = {}, os.getcwd()
    for i, o in enumerate(opts):
        if o == "--label":
            k, _, v = opts[i + 1].partition("=")
            labels[k] = v
        elif o == "--cwd":
            cwd = opts[i + 1]
    addr = "t%d" % d["next"]
    d["next"] += 1
    terms[addr] = {"address": addr, "argv": argv, "cwd": cwd, "labels": labels, "state": "live"}
    save()
    print(json.dumps({"address": addr, "agent": os.path.basename(argv[0]), "cwd": cwd, "state": "live", "turn": 0}))
elif a[0] == "kill":
    t = terms.get(a[1])
    if not t:
        missing(a[1])
    t.update(state="finished", reason="killed")
    save()
    print(json.dumps(full(t)))
elif a[0] == "rm":
    t = terms.get(a[1])
    if not t:
        missing(a[1])
    if t["state"] == "live":
        print(json.dumps({"error": {"kind": "live", "message": "kill it first"}}))
        sys.exit(1)
    del terms[a[1]]
    save()
    print(json.dumps({"removed": a[1]}))
elif a[0] == "send":
    if a[1] not in terms:
        missing(a[1])
    print(json.dumps({"started": None, "status": None, "turn": 0}))
else:
    sys.exit("fake hc: unknown command %r" % a)
'''


def load_verify():
    loader = importlib.machinery.SourceFileLoader("spark_verify_herdr", VERIFY)
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


def iso(ago: float) -> str:
    return datetime.fromtimestamp(time.time() - ago, timezone.utc).isoformat().replace("+00:00", "Z")


def msg(role, content, ago, **extra):
    return {"type": "message", "timestamp": iso(ago), "message": {"role": role, "content": content, **extra}}


class Detect(unittest.TestCase):
    """backend(): VERIFY_BACKEND, then the pane variables, a test sandbox,
    then whether herdr-core's daemon answers."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(os.path.realpath(self.tmp.name))
        self.hc = self.dir / "hc"
        self.hc.write_text(FAKE_HC)
        self.hc.chmod(0o755)
        self.v = load_verify()
        self.v.HC = str(self.hc)
        self.v.HOME = Path("/home/nobody")  # not a sandbox

    def tearDown(self):
        self.tmp.cleanup()

    def test_codex_switch_uses_paseo_status_only_for_matching_owner(self):
        v = self.v
        owner = str(self.dir / "old.jsonl")
        rec = {"id": "chat", "provider": "codex", "labels": {"verify_role": "slice", "verify_repo": "demo", "verify_slice": "lane"},
               "previousSessions": [{"nativeHandle": owner}], "lastActivityAt": iso(7), "lastUserMessageAt": iso(20)}
        with mock.patch.object(v, "backend", return_value="paseo"), mock.patch.object(
                v, "paseo_agents", return_value={"chat": rec}):
            for status in ("running", "idle"):
                rec["lastStatus"] = status
                live = v.card_live("demo", "lane", {"sub": None, "owner": owner}, False)["live"]
                self.assertEqual(live["busy"], status == "running")
                self.assertEqual(live["pane"], "chat")
            self.assertIsNone(v.native_slice("demo", "lane", "different.jsonl"))
            self.assertIsNone(v.native_slice("demo", "other", owner))

    def test_paseo_spawn_reads_current_omp_role_without_overriding_explicit_models(self):
        v = self.v
        v.HOME = self.dir
        config = self.dir / ".omp/agent/config.yml"
        config.parent.mkdir(parents=True)
        for model in ("openai-codex/gpt-6.3-astra", "other/new"):
            config.write_text(f"modelRoles:\n  default: '{model}:auto'\n")
            self.assertEqual(v.paseo_spawn_model("omp", None, None, self.dir), model)
        with mock.patch.object(v, "paseo_request", side_effect=lambda **kw: kw["model"]):
            self.assertEqual(v.paseo_spawn_model("omp", None, "high", self.dir), "other/new")
            self.assertEqual(v.paseo_spawn_model("omp", "chosen", None, self.dir), "chosen")
            self.assertIsNone(v.paseo_spawn_model("codex", None, None, self.dir))
        config.write_text("modelRoles: {}\n")
        with self.assertRaises(SystemExit):
            v.paseo_spawn_model("omp", None, None, self.dir)

    def test_slice_picker_bypasses_router_and_honors_unavailable_choices(self):
        v = self.v
        v.HOME = self.dir
        router = self.dir / ".omp/agent/router/slice.ts"
        router.parent.mkdir(parents=True)
        router.touch()
        with mock.patch.object(v, "paseo_request", side_effect=lambda **kw: kw["model"]):
            self.assertEqual(v.paseo_slice_selection("omp", "custom/model", None, self.dir, "work", []),
                             ("custom/model", None))
            self.assertEqual(v.paseo_slice_selection("codex", "chosen", "high", self.dir, "work", []),
                             ("chosen", "high"))
        with mock.patch.object(v, "paseo_request", return_value=[{"provider": "omp", "models": [
                {"id": "unavailable-effort", "thinking": ["low"]}]}]), self.assertRaises(SystemExit):
            v.paseo_slice_selection("omp", None, "high", self.dir, "work", [])

    def test_paseo_hub_spawn_routes_placeholders_but_validates_manual_pins(self):
        v = self.v
        v.HOME = self.dir
        router = self.dir / ".omp/agent/router/slice.ts"
        router.parent.mkdir(parents=True)
        router.touch()
        parser = v.build_parser()

        def spawn(*flags):
            args = parser.parse_args(["spawn", "--repo", "demo", "--json", "--slice", "lane", *flags, "--", "work"])
            args.fn(args)
            return args.provider, args.model, args.thinking

        with mock.patch.dict(os.environ, {"VERIFY_HUB": "demo"}), \
                mock.patch.object(v, "backend", return_value="paseo"), \
                mock.patch.object(v, "repo_main", return_value=self.dir), \
                mock.patch.object(v, "spawn_slice") as launch, \
                mock.patch.object(v, "paseo_route", return_value={"model": "chosen", "thinking": "high"}) as route, \
                mock.patch.object(v, "paseo_request", return_value="vendor/model") as validate:
            for value in (None, "a", "auto"):
                flags = [f"--{key}={value}" for key in ("provider", "model", "thinking")] if value else []
                self.assertEqual(spawn(*flags), (None, "chosen", "high"))
                route.assert_called_once_with(self.dir, "work", False, "slice", None)
                route.reset_mock()
            validate.assert_not_called()

            manual = ["--provider=omp", "--model=vendor/model", "--thinking=auto"]
            self.assertEqual(spawn(*manual), ("omp", "vendor/model", "auto"))
            validate.assert_called_once_with(action="validate", cwd=str(self.dir), provider="omp",
                                             model="vendor/model", thinking="auto")
            launch.reset_mock()
            validate.side_effect = SystemExit("unknown provider")
            with self.assertRaisesRegex(SystemExit, "unknown provider"):
                spawn("--provider=a", "--model=vendor/model", "--thinking=auto")
            del os.environ["VERIFY_HUB"]
            with self.assertRaisesRegex(SystemExit, "unknown provider"):
                spawn("--provider=a", "--model=a", "--thinking=a")
            route.assert_not_called()
            launch.assert_not_called()

    def test_native_spawn_tracks_provider_and_unlisted_effort(self):
        v = self.v
        rec = {"id": "chat", "provider": "custom", "lastStatus": "running",
               "labels": {"verify_role": "slice", "verify_repo": "demo", "verify_slice": "lane"}}
        with mock.patch.object(v, "backend", return_value="paseo"), mock.patch.object(
                v, "paseo_agents", return_value={"chat": rec}):
            self.assertEqual(v.card_live("demo", "lane", {"sub": None, "owner": None}, False)["live"]["pane"], "chat")
            self.assertIsNone(v.native_slice("other", "lane", None))
        with mock.patch.object(v, "paseo_workspace", return_value="ws"), mock.patch.object(
                v, "paseo_json", return_value={}) as launch, mock.patch.object(v, "agent_id_of", return_value="chat"):
            v.paseo_start(self.dir, "lane", "go", labels={}, provider="custom", model="m",
                          thinking="ultra", omp_args=["--config", "quiet"])
            argv = launch.call_args.args
            self.assertEqual(argv[argv.index("--provider") + 1], "custom")
            self.assertEqual(argv[argv.index("--thinking") + 1], "ultra")
            self.assertNotIn("--env", argv)

    def detect(self, env=None, tern=None, down=False, paseo=False):
        (self.dir / "hc-state.json").write_text(json.dumps({"down": down}))
        home = self.dir / ".paseo"
        home.mkdir(exist_ok=True)
        (home / "paseo.pid").write_text(json.dumps({"pid": os.getpid() if paseo else 2 ** 22 + 1}))
        base = {"PATH": os.environ.get("PATH", ""), "HOME": str(self.dir)}
        with mock.patch.dict(os.environ, {**base, **(env or {})}, clear=True), \
                mock.patch.object(self.v, "PASEO_HOME", home), \
                mock.patch.object(self.v.shutil, "which", lambda name, *a, **k: tern if name == "tern" else None):
            self.v.backend.cache_clear()
            try:
                return self.v.backend()
            finally:
                self.v.backend.cache_clear()

    def test_verify_backend_overrides_everything(self):
        self.assertEqual(self.detect({"VERIFY_BACKEND": "herdr", "TERN_PANE": "5"}), "herdr")
        self.assertEqual(self.detect({"VERIFY_BACKEND": "TERN", "HC_TERMINAL_ID": "t3"}), "tern")

    def test_a_tern_pane_is_terns(self):
        self.assertEqual(self.detect({"TERN_PANE": "5", "HC_TERMINAL_ID": "t3"}), "tern")

    def test_an_hc_terminal_is_herdrs_even_with_the_daemon_down(self):
        for k in HC_VARS:
            self.assertEqual(self.detect({k: "t3"}, tern="/usr/bin/tern", down=True), "herdr", k)

    def test_paseo_while_its_daemon_runs_or_inside_a_paseo_agent(self):
        self.assertEqual(self.detect({"HC_TERMINAL_ID": "t3"}, tern="/usr/bin/tern", paseo=True), "paseo")
        self.assertEqual(self.detect({"PASEO_AGENT_ID": "x"}, tern="/usr/bin/tern", down=True), "paseo")
        self.assertEqual(self.detect({"TERN_PANE": "5"}, paseo=True), "tern")

    def test_otherwise_herdr_when_hc_server_status_answers_else_tern(self):
        self.assertEqual(self.detect(tern="/usr/bin/tern"), "herdr")
        self.assertEqual(self.detect(tern="/usr/bin/tern", down=True), "tern")
        self.v.HC = str(self.dir / "no-hc")
        self.assertEqual(self.detect(), "tern", "no hc installed")

    def test_a_test_sandbox_is_terns(self):
        fake_tern = str(self.dir / "bin" / "tern")
        self.assertEqual(self.detect({"HC_TERMINAL_ID": "t3"}, tern=fake_tern), "tern", "a fake tern under the temp dir")
        self.v.HOME = self.dir
        self.assertEqual(self.detect({"HC_TERMINAL_ID": "t3"}, tern="/usr/bin/tern"), "tern", "a HOME under the temp dir")

    def test_pane_ids(self):
        v = self.v
        self.assertEqual([v.parse_pane(x) for x in ("7", " 42 ", "t7", "spark/t7", " t1b ")], [7, 42, "t7", "t7", "t1b"])
        self.assertEqual([v.hc_addr(x) for x in (7, "t7", "spark/t7")], ["t7", "t7", "t7"])
        self.assertEqual([v.is_pane_id(x) for x in (7, "t7", "", None, True, 1.5)], [True, True, False, False, False, False])


class Herdr(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))
        bin_dir = self.home / "bin"
        bin_dir.mkdir()
        (bin_dir / "hc").write_text(FAKE_HC)
        (bin_dir / "hc").chmod(0o755)
        self.env = dict(os.environ, HOME=str(self.home), TERN_WORKTREES=str(self.home / "worktrees"),
                        PATH=f"{bin_dir}:{os.environ['PATH']}", GIT_CONFIG_GLOBAL=os.devnull, VERIFY_BACKEND="herdr",
                        GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        for k in ("PI_SESSION_FILE", "TMUX", "TERN_PANE", "VERIFY_PANE", *HC_VARS):
            self.env.pop(k, None)
        self.main = self.home / "Games" / "demo"
        self.main.mkdir(parents=True)
        self.git("init", "-q", "-b", "main")
        self.git("commit", "-q", "--allow-empty", "-m", "init")
        self.media = self.home / "worktrees" / "demo" / "_media"
        self.sdir = self.home / ".omp" / "agent" / "sessions" / "-Games-demo"
        self.sdir.mkdir(parents=True)
        self.session = self.sdir / "2026-11-23T10-00-00-000Z_main.jsonl"
        self.write(self.session, [{"type": "title", "title": "Demo work"},
                                  {"type": "session", "timestamp": iso(3600), "cwd": str(self.main)}])
        self.hub_file = self.home / ".omp" / "agent" / "hub-sessions" / "demo" / "s.jsonl"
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

    def verify(self, *args, session=True, check=True):
        env = dict(self.env, PI_SESSION_FILE=str(self.session)) if session else self.env
        r = subprocess.run([sys.executable, VERIFY, "--repo", "demo", *args], cwd=self.main, env=env,
                           capture_output=True, text=True, timeout=60)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def state(self):
        p = self.home / "hc-state.json"
        return json.loads(p.read_text()) if p.exists() else {"terminals": {}}

    def terminals(self):
        return self.state()["terminals"]

    def add_terminal(self, addr, argv=("bash",), labels=None, pid=None):
        d = self.state()
        d["terminals"][addr] = {"address": addr, "argv": list(argv), "cwd": str(self.home), "labels": labels or {},
                                "state": "live", **({"pid": pid} if pid else {})}
        (self.home / "hc-state.json").write_text(json.dumps(d))

    def calls(self, *verbs):
        log = self.home / "hc-calls.jsonl"
        lines = log.read_text().splitlines() if log.exists() else []
        return [a for a in map(json.loads, lines) if not verbs or a[0] in verbs]

    def run_args(self):
        """Each `hc run`: its options as (flags, labels) and its command."""
        out = []
        for a in self.calls("run"):
            at = a.index("--")
            opts = a[1:at]
            labels = dict(opts[i + 1].partition("=")[::2] for i, o in enumerate(opts) if o == "--label")
            out.append((opts, labels, a[at + 1:]))
        return out

    def board_json(self):
        return json.loads(self.verify("board", "--json").stdout)

    def hold(self, env, f=None):
        """A process holding transcript `f` open (as a running omp does), with `env` added."""
        code = ("import sys, time\nf = open(sys.argv[1]) if len(sys.argv) > 1 else None\nprint(1, flush=True)\n"
                "time.sleep(120)")
        p = subprocess.Popen([sys.executable, "-c", code, *([str(f)] if f else [])], env=dict(self.env, **env),
                             stdout=subprocess.PIPE)
        p.stdout.readline()
        self.holders.append(p)
        return p


class Tabs(Herdr):
    def test_spawn_runs_omp_in_a_kept_background_hc_terminal(self):
        out = json.loads(self.verify("spawn", "--title", "Rope", "--json", "--", "Add a rope").stdout)
        self.assertEqual(out["pane"], "t10")
        [(opts, labels, argv)] = self.run_args()
        for flag in ("--bg", "--keep", "--no-parent", "--no-notify", "--outlive-parent", "--json"):
            self.assertIn(flag, opts)
        self.assertEqual(opts[opts.index("--cwd") + 1], str(self.main))
        self.assertEqual(labels, {"verify": "1", "verify_title": "Rope", "verify_role": "spawn", "verify_repo": "demo"})
        self.assertEqual(argv[:4], ["bash", "-lc", 'exec omp "$@"', "omp"])
        self.assertEqual(argv[-1], "The file above is your brief. Carry it out.")
        self.assertNotIn("rope", " ".join(argv), "the brief stays off the command line")
        rec = json.loads((self.media / "spawns.json").read_text())
        self.assertEqual([(e["id"], e["pane"]) for e in rec], [(out["id"], "t10")])
        data = self.board_json()
        self.assertEqual(data["backend"], "herdr")
        self.assertEqual([(s["id"], s["pane"]) for s in data["boards"][0]["spawns"]], [(out["id"], "t10")])
        # Its terminal gone, the spawn card goes too.
        d = self.state()
        del d["terminals"]["t10"]
        (self.home / "hc-state.json").write_text(json.dumps(d))
        self.assertEqual(self.board_json()["boards"][0]["spawns"], [])

    def test_spawn_slice_puts_the_card_up_and_labels_the_terminal(self):
        out = json.loads(self.verify("spawn", "--slice", "rope", "--pane", "spark/t3", "--json", "--", "Add a rope").stdout)
        self.assertEqual((out["slice"], out["pane"]), ("rope", "t10"))
        [(_, labels, argv)] = self.run_args()
        self.assertEqual((labels["verify_role"], labels["verify_slice"], labels["verify_repo"]), ("slice", "rope", "demo"))
        self.assertIn("spawn-run", argv)
        self.assertEqual(argv[argv.index("--slice") + 1], "rope")
        slices = {s["id"]: s for s in self.board_json()["boards"][0]["slices"]}
        self.assertEqual(slices["rope"]["status"], "working")

    def test_a_failed_hc_run_takes_the_slice_card_back_off(self):
        (self.home / "bin" / "hc").write_text("#!/bin/sh\necho 'no daemon' >&2\nexit 1\n")
        r = self.verify("spawn", "--slice", "rope", "--json", "--", "Add a rope", check=False)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("hc run failed", r.stderr)
        self.assertEqual(self.board_json()["boards"][0]["slices"], [])

    def test_open_runs_a_command_in_its_own_terminal(self):
        out = json.loads(self.verify("open", "--title", "Build", "--json", "--", "make", "build").stdout)
        self.assertEqual(out, {"ok": True, "pane": "t10", "terminal": "t10", "backend": "herdr"})
        [(_, labels, argv)] = self.run_args()
        self.assertEqual(argv, ["make", "build"])
        self.assertEqual((labels["verify_title"], labels["verify_role"], labels["verify_repo"]), ("Build", "open", "demo"))

    def test_split_opens_a_terminal_instead(self):
        r = subprocess.run([sys.executable, VERIFY, "split", "--", "omp", "Cut a release."], cwd=self.main,
                           env=dict(self.env, VERIFY_PANE="t3"), capture_output=True, text=True, timeout=60)
        self.assertEqual((r.returncode, r.stdout), (0, "t10\n"), r.stderr)
        self.assertEqual(self.run_args()[0][2], ["omp", "Cut a release."])

    def test_send_types_into_the_terminal(self):
        self.add_terminal("t5")
        out = json.loads(self.verify("send", "spark/t5", "make it green", "--json").stdout)
        self.assertEqual(out, {"ok": True, "pane": "t5"})
        self.assertEqual(self.calls("send"), [["send", "t5", "--", "make it green"]], "-- keeps any text a message")
        r = self.verify("send", "t404", "hello", check=False)
        self.assertNotEqual(r.returncode, 0, "a terminal hc doesn't know fails")
        self.assertNotEqual(self.verify("send", "t5", "  ", check=False).returncode, 0, "no empty message")

    def test_restyle_is_a_no_op(self):
        self.assertEqual(self.verify("restyle").stdout, "current\n")
        self.assertEqual(self.calls(), [])

    def test_a_second_orchestrators_spawns_are_tagged_with_it_while_it_runs(self):
        side = self.home / ".omp" / "agent" / "hub-side-sessions" / "demo" / "x.jsonl"
        self.write(side, [{"type": "session", "timestamp": iso(60)}])
        self.verify("spawn", "--slice", "rope", "--by", str(side), "--json", "--", "Add a rope")
        self.verify("spawn", "--by", str(side), "--json", "--", "Look into the bridge")
        for _, _, argv in self.run_args():
            self.assertEqual(argv[:2], ["env", f"VERIFY_SPAWNED_BY={side}"], "the cards its agent makes are tagged too")

        def tags():
            b = self.board_json()["boards"][0]
            return [s.get("by") for s in b["slices"]], [s.get("by") for s in b["spawns"]]

        self.assertEqual(tags(), ([None], [None]), "no omp runs that session: the repo's orchestrator watches them")
        self.assertNotIn("second orchestrator", self.verify("hub-digest").stdout)
        self.hold({}, side)
        self.assertEqual(tags(), ([str(side)], [str(side)]))
        self.assertIn("rope", self.verify("hub-digest").stdout)
        self.assertEqual(self.verify("hub-digest").stdout.count("(a second orchestrator's"), 2)
        self.assertEqual(self.verify("hub-digest", "--me", str(side)).stdout.count("(yours"), 2)

    def test_start_tags_the_card_for_an_agent_a_second_orchestrator_spawned(self):
        env = dict(self.env, VERIFY_SPAWNED_BY="/x/side.jsonl")
        subprocess.run([sys.executable, VERIFY, "--repo", "demo", "start", "a", "--title", "A"], cwd=self.main, env=env,
                       check=True, capture_output=True)
        self.assertEqual(json.loads((self.media / "verify.json").read_text())["slices"][0]["by"], "/x/side.jsonl")


class Resume(Herdr):
    def test_resume_tab_opens_a_terminal_resuming_the_session(self):
        out = json.loads(self.verify("resume-tab", str(self.session), "--json").stdout)
        self.assertEqual(out, {"ok": True, "pane": "t10"})
        [(opts, labels, argv)] = self.run_args()
        self.assertEqual(opts[opts.index("--cwd") + 1], str(self.main))
        self.assertEqual(argv[-2:], ["resume", str(self.session)])
        self.assertEqual((labels["verify_title"], labels["verify_role"]), ("Demo work", "resume"))
        self.assertEqual(self.calls("kill", "rm"), [])

    def test_resume_tab_returns_the_terminal_already_running_the_session(self):
        self.hold({"HC_TERMINAL_ID": "t42"}, self.session)
        self.assertEqual(json.loads(self.verify("resume-tab", str(self.session), "--json").stdout)["pane"], "t42")
        self.assertEqual(self.calls("run"), [])

    def test_replace_swaps_an_idle_verify_terminal_for_the_resumed_session(self):
        self.add_terminal("t5", labels={"verify": "1", "verify_role": "slice"})
        out = json.loads(self.verify("resume-tab", str(self.session), "--replace", "spark/t5", "--restore", "--json").stdout)
        self.assertEqual(out["pane"], "t10")
        self.assertEqual(self.run_args()[0][2][-3:], ["resume", str(self.session), "--restore"])
        self.assertEqual(self.calls("kill", "rm"), [["kill", "t5", "--json"], ["rm", "t5", "--json"]])
        self.assertEqual(sorted(self.terminals()), ["t10"])

    def test_replace_leaves_a_terminal_verify_did_not_open(self):
        self.add_terminal("t5")
        self.assertEqual(json.loads(self.verify("resume-tab", str(self.session), "--replace", "t5", "--json").stdout)["pane"],
                         "t10")
        self.assertEqual(self.calls("kill", "rm"), [])
        self.assertEqual(sorted(self.terminals()), ["t10", "t5"])


class Owners(Herdr):
    def owned_slice(self, env):
        self.verify("start", "a", "--title", "A")
        self.write(self.session, [msg("user", "Build it", 100),
                                  msg("assistant", [{"type": "text", "text": "On it"}], 90, stopReason="stop")], append=True)
        return self.hold(env, self.session)

    def test_owner_and_live_panes_are_hc_addresses(self):
        self.owned_slice({"HC_TERMINAL_ID": "t42"})
        a = {s["id"]: s for s in self.board_json()["boards"][0]["slices"]}["a"]
        self.assertEqual(a["owner_pane"], "t42")
        self.assertEqual(a["live"]["pane"], "t42")

    def test_a_process_without_hc_variables_is_found_by_its_terminals_pid(self):
        p = self.owned_slice({})
        self.add_terminal("t43", argv=("omp",), pid=p.pid)
        a = {s["id"]: s for s in self.board_json()["boards"][0]["slices"]}["a"]
        self.assertEqual(a["owner_pane"], "t43")


class Hub(Herdr):
    def dock(self, *args):
        return json.loads(self.verify("hub", "--dock", "--json", *args).stdout)

    def tend(self):
        return json.loads(self.verify("hub-tend", "--json").stdout)

    def hub_spoke(self, ago):
        self.write(self.hub_file, [{"type": "session", "timestamp": iso(ago)}])
        os.utime(self.hub_file, (time.time() - ago, time.time() - ago))

    def test_dock_follow_does_nothing_without_an_orchestrator(self):
        self.assertEqual(self.dock("--follow"), {"ok": True, "docked": False, "repo": "demo"})
        self.assertEqual(self.calls("run"), [])

    def test_dock_starts_the_orchestrator_once_and_records_its_terminal(self):
        want = {"ok": True, "docked": True, "repo": "demo", "pane": "t10", "terminal": "t10"}
        self.assertEqual(self.dock("--pane", "spark/t3"), want)
        [(opts, labels, argv)] = self.run_args()
        self.assertEqual(opts[opts.index("--cwd") + 1], str(self.main))
        self.assertEqual(labels, {"verify": "1", "verify_title": "Orchestrator · demo", "verify_role": "hub",
                                  "verify_repo": "demo"})
        self.assertEqual(argv, ["bash", "-lc", 'exec "$@"', "bash", VERIFY, "hub", "--repo", "demo"])
        self.assertEqual(json.loads((self.media / "hub.json").read_text())["pane"], "t10")
        self.assertEqual(self.dock(), want, "running: reused")
        self.assertEqual(self.dock("--follow"), want)
        self.assertEqual(len(self.calls("run")), 1)
        self.verify("init")  # a repo with no board shows an empty one, without its hub
        self.assertEqual(self.board_json()["boards"][0]["hub"]["pane"], "t10")

    def test_dock_adopts_the_terminal_running_the_orchestrators_session(self):
        self.hub_spoke(60)
        self.hold({"HC_TERMINAL_ID": "t7", "VERIFY_HUB": "demo"}, self.hub_file)
        self.assertEqual(self.dock()["pane"], "t7")
        self.assertEqual(self.calls("run"), [])
        self.assertEqual(json.loads((self.media / "hub.json").read_text())["pane"], "t7")

    def test_tend_starts_an_orchestrator_for_open_work_and_closes_it_when_idle(self):
        self.assertEqual(self.tend(), {"ok": True, "started": [], "closed": [], "retired": []})
        self.verify("start", "a", "--title", "A")
        self.assertEqual(self.tend()["started"], ["demo"])
        self.assertEqual(self.run_args()[0][1]["verify_role"], "hub")
        self.assertEqual(self.tend()["started"], [], "it is running")
        self.hub_spoke(3600)
        self.assertEqual(self.tend()["closed"], [], "its repo still has open work")
        self.verify("drop", "a")
        self.hub_spoke(60)
        self.assertEqual(self.tend()["closed"], [], "it spoke a minute ago")
        self.hub_spoke(3600)
        self.assertEqual(self.tend()["closed"], ["demo"])
        self.assertEqual(self.calls("kill", "rm"), [["kill", "t10", "--json"], ["rm", "t10", "--json"]])
        self.assertEqual(self.terminals(), {})

    def test_tend_closes_no_terminal_it_cannot_tell_is_the_orchestrator(self):
        self.media.mkdir(parents=True)
        (self.media / "verify.json").write_text(json.dumps(
            {"version": 1, "repo": "demo", "integration": {"path": str(self.main), "branch": "main"}, "slices": []}))
        (self.media / "hub.json").write_text(json.dumps({"pane": "t5", "at": 1}))
        self.add_terminal("t5")
        self.hub_spoke(3600)
        self.assertEqual(self.tend()["closed"], [], "a stale hub.json names a terminal of something else")
        self.hold({"HC_TERMINAL_ID": "t5", "VERIFY_HUB": "demo"})
        self.assertEqual(self.tend()["closed"], ["demo"], "an orchestrator process runs there")
        self.assertNotIn("t5", self.terminals())

    def test_tend_closes_a_retired_slices_owner_terminal_once_its_agent_is_idle(self):
        self.verify("start", "a", "--title", "A")
        self.write(self.session, [msg("user", "Build it", 100),
                                  msg("assistant", [{"type": "text", "text": "On it"}], 90, stopReason="stop")],
                   append=True)
        self.hold({"HC_TERMINAL_ID": "t42"}, self.session)
        self.add_terminal("t42", argv=("omp",))
        self.verify("drop", "a")
        self.assertEqual(json.loads((self.media / "closing.json").read_text())[0]["pane"], "t42")
        os.utime(self.session, (time.time() - 5, time.time() - 5))
        self.assertEqual(self.tend()["retired"], [], "its agent spoke 5 s ago")
        self.assertEqual(self.terminals()["t42"]["state"], "live")
        os.utime(self.session, (time.time() - 60, time.time() - 60))
        self.assertEqual(self.tend()["retired"], ["demo/a"])
        self.assertNotIn("t42", self.terminals())

    def test_side_dock_starts_a_second_orchestrator_that_tend_never_counts_or_closes(self):
        self.verify("start", "a", "--title", "A")
        side = json.loads(self.verify("hub", "--side", "--dock", "--json").stdout)
        self.assertEqual(side, {"ok": True, "repo": "demo", "pane": "t10", "terminal": "t10"})
        [(_, labels, argv)] = self.run_args()
        self.assertEqual((labels["verify_role"], labels["verify_repo"]), ("hub-side", "demo"))
        self.assertEqual(argv[-4:], ["hub", "--repo", "demo", "--side"])
        self.assertFalse((self.media / "hub.json").exists(), "it is not recorded as the repo's orchestrator")
        self.hold({"HC_TERMINAL_ID": "t10", "VERIFY_HUB": "demo", "VERIFY_HUB_SIDE": "1"})
        self.assertEqual(self.tend()["started"], ["demo"], "the second one is not the repo's orchestrator")
        self.assertEqual(self.dock()["pane"], "t11")
        self.verify("drop", "a")
        self.hub_spoke(3600)
        self.assertEqual(self.tend()["closed"], ["demo"])
        self.assertEqual(self.terminals()["t10"]["state"], "live", "tend never closes a second orchestrator")
        with mock.patch.dict(os.environ, self.env, clear=True):
            self.assertFalse(load_verify().hub_runs_in("demo", "t10"))


if __name__ == "__main__":
    unittest.main()
