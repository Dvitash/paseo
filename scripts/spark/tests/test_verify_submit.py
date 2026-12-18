"""`verify checked --summary/--json` and `verify submit` in spark/verify, plus
the run, summary and proof helpers in spark/submit.py.

Integration tests get a private HOME and TERN_WORKTREES with one repository,
~/Games/demo, and one slice worktree, ~/worktrees/demo/menu, whose committed
change is server-only (no media needed).
"""

import hashlib
import json
import os
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import unittest
import zlib
from pathlib import Path
from unittest import mock

SPARK = Path(__file__).resolve().parents[1]
VERIFY = SPARK / "verify"
sys.path.insert(0, str(SPARK))
import submit  # noqa: E402

CARD = ("-c", "The shop shows prices in coins", "--test", "Open the shop")


def png() -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"\x00\xff\x00\x00")) + chunk(b"IEND", b""))


# The capture under test: its mode file says what this run does.
CAPTURE = r'''
import json, os, pathlib, sys
home = pathlib.Path(sys.argv[1])
with open(home / "capture-runs", "a") as f:
    f.write("x")
mode = (home / "capture-mode").read_text().strip()
if mode == "fail":
    print("loading place", file=sys.stderr)
    print("Error: renderer crashed at frame 12", file=sys.stderr)
    sys.exit(2)
if mode == "ok":
    shot = home / "shots" / "fresh.png"
    shot.parent.mkdir(exist_ok=True)
    shot.write_bytes((home / "pixel.png").read_bytes())
    print("rendering 1 shot")
    print(json.dumps({"status": "ok", "artifacts": [{"path": str(shot), "label": "Shop"}]}))
elif mode == "report":
    old = home / "old.png"
    sha = hashlib.sha256(old.read_bytes()).hexdigest()
    print(json.dumps({"ok": True, "reuse_report": "earlier.json", "provenance": {"version": 1, "commit": "0" * 40},
                      "captures": [{"ok": True, "index": 1, "kind": "shot", "label": "Old", "path": str(old),
                                    "provenance": {"version": 1, "media_sha256": sha}}]}))
else:
    print(json.dumps({"status": "ok", "artifacts": [{"path": str(home / "old.png"), "label": "Old",
                                                    "reused": mode == "reused"}]}))
'''.replace("import json, os", "import hashlib, json, os")

# Stands in for verify_capture's proof_check: its verdict file says ok or
# stale, and it notes the report and worktree it was asked about.
CHECKER = r'''
import json, pathlib, sys
verdict = pathlib.Path(sys.argv[1])
args = sys.argv[2:]
(verdict.parent / "checked").write_text(json.dumps([args[args.index("--report") + 1], args[args.index("--worktree") + 1]]))
if verdict.read_text().strip() == "ok":
    print(json.dumps({"status": "ok", "captures": [{"index": 1, "label": "Old", "valid": True, "reasons": []}]}))
else:
    print(json.dumps({"status": "stale", "errors": [], "recovery": "recapture the shop",
                      "captures": [{"index": 1, "label": "Old", "valid": False,
                                    "reasons": ["inputs changed: src/ui/Shop.luau"]}]}))
    sys.exit(1)
'''


def fake_checker(home: Path, verdict: str) -> str:
    """A VERIFY_PROOF_CHECK command whose verdict is `verdict` until rewritten."""
    (home / "checker.py").write_text(CHECKER)
    (home / "verdict").write_text(verdict)
    return shlex.join([sys.executable, str(home / "checker.py"), str(home / "verdict")])


class Helpers(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = Path(os.path.realpath(self.tmp.name))

    def tearDown(self):
        self.tmp.cleanup()

    def test_failed_run_keeps_its_code_and_shows_only_useful_lines(self):
        script = "import sys\nfor i in range(300): print('noise', i)\nprint('Assertion' + 'Error: boom')\n" \
                 "print(1, 'failed,', 41, 'passed')\nsys.exit(3)"
        run = submit.run_logged([sys.executable, "-c", script], self.home, self.home / "l" / "a.log")
        self.assertEqual(run.code, 3)
        text = submit.summary("menu check", run)
        self.assertIn("FAILED (exit 3)", text)
        self.assertIn("AssertionError: boom", text)
        self.assertIn("1 failed, 41 passed", text)
        self.assertNotIn("noise 150", text)
        self.assertIn(str(run.log), text)
        self.assertIn("noise 150", run.log.read_text())  # the log keeps everything

    def test_secrets_and_colours_never_reach_the_summary(self):
        run = submit.run_logged([sys.executable, "-c", "print('\\x1b[31merror token=abcd1234secret\\x1b[0m'); exit(1)"],
                                self.home, self.home / "b.log")
        text = submit.summary("x", run)
        self.assertNotIn("abcd1234secret", text)
        self.assertNotIn("\x1b[", text)

    def test_timeout_and_missing_command_codes(self):
        run = submit.run_logged([sys.executable, "-c", "import time; time.sleep(30)"], self.home, self.home / "t.log",
                                timeout=0.5)
        self.assertEqual((run.code, run.timed_out), (124, True))
        self.assertLess(run.duration_s, 15)
        run = submit.run_logged(["no-such-command-xyz"], self.home, self.home / "m.log")
        self.assertEqual(run.code, 127)
        self.assertIn("could not start", submit.summary("x", run))

    def test_split_stdout_keeps_the_proof_apart_from_logging(self):
        run = submit.run_logged([sys.executable, "-c", "import sys; print('log', file=sys.stderr); print('{\"status\": \"ok\"}')"],
                                self.home, self.home / "s.log", split_stdout=True)
        self.assertEqual(submit.parse_proof(run.stdout), {"status": "ok"})
        self.assertIn("log", run.log.read_text())

    def old_report(self):
        old = self.home / "old.png"
        old.write_bytes(png())
        os.utime(old, (time.time() - 3600, time.time() - 3600))
        proof = {"ok": True, "reuse_report": "earlier.json", "provenance": {"version": 1},
                 "captures": [{"ok": True, "index": 1, "kind": "shot", "label": "Old", "path": str(old),
                               "provenance": {"media_sha256": hashlib.sha256(png()).hexdigest()}}]}
        report = self.home / "report.json"
        report.write_text(json.dumps(proof))
        return old, proof, report

    def test_old_media_needs_a_report_the_checker_accepts(self):
        old, proof, report = self.old_report()
        with self.assertRaisesRegex(submit.ProofError, "older than this capture"):
            submit.proof_media({"artifacts": [str(old)]}, self.home, time.time())
        with self.assertRaisesRegex(submit.ProofError, "alone proves nothing"):
            submit.proof_media({"artifacts": [{"path": str(old), "reused": True}]}, self.home, time.time())
        with self.assertRaisesRegex(submit.ProofError, "alone proves nothing"):
            submit.proof_media(proof, self.home, time.time())  # no report file to check
        with mock.patch.dict(os.environ, {submit.CHECKER_ENV: fake_checker(self.home, "ok")}):
            media = submit.proof_media(proof, self.home, time.time(), report)
            self.assertEqual([m["kind"] for m in media], ["shot"])
            self.assertEqual(json.loads((self.home / "checked").read_text()), [str(report), str(self.home)])
            self.assertTrue(submit.media_intact(media, self.home))
            (self.home / "verdict").write_text("stale")
            with self.assertRaisesRegex(submit.ProofError, "stale: Old: inputs changed"):
                submit.proof_media(proof, self.home, time.time(), report)

    def test_media_changed_after_the_capture_is_refused(self):
        old, proof, report = self.old_report()
        old.write_bytes(png() + b"edited")
        with mock.patch.dict(os.environ, {submit.CHECKER_ENV: fake_checker(self.home, "ok")}):
            with self.assertRaisesRegex(submit.ProofError, "changed since the capture"):
                submit.proof_media(proof, self.home, time.time(), report)
        del proof["captures"][0]["provenance"]
        with mock.patch.dict(os.environ, {submit.CHECKER_ENV: fake_checker(self.home, "ok")}):
            with self.assertRaisesRegex(submit.ProofError, "no recorded sha256"):
                submit.proof_media(proof, self.home, time.time(), report)

    def test_missing_checker_and_fatal_findings_refuse(self):
        _, proof, report = self.old_report()
        with mock.patch.dict(os.environ, {submit.CHECKER_ENV: str(self.home / "no-such-checker")}):
            with self.assertRaisesRegex(submit.ProofError, "cannot run the proof checker"):
                submit.proof_media(proof, self.home, time.time(), report)
        proof["captures"][0]["findings"] = [{"severity": "warning", "category": "missing_font", "renderer": "rur",
                                             "message": "fallback font"},
                                            {"severity": "fatal", "category": "script_error", "renderer": "rur",
                                             "message": "Shop.luau:4: attempt to index nil"}]
        with self.assertRaisesRegex(submit.ProofError, "fatal findings: rur script_error"):
            submit.proof_entries(proof)

    def test_failed_or_foreign_proof_is_refused(self):
        with self.assertRaisesRegex(submit.ProofError, "reported failure"):
            submit.proof_entries({"status": "error", "errors": ["Studio did not start"]})
        with self.assertRaisesRegex(submit.ProofError, "failed"):
            submit.proof_entries({"ok": True, "captures": [{"ok": False, "label": "Shop", "error": "timeout"}]})
        with self.assertRaisesRegex(submit.ProofError, "may only carry"):
            submit.proof_entries({"ready_args": ["--shot", "a.png", "-c", "Different wording"]})
        with self.assertRaisesRegex(submit.ProofError, "lists no"):
            submit.proof_entries({"status": "ok", "artifacts": ["report.json"]})
        story = self.home / "elsewhere" / "Shop.story.luau"
        story.parent.mkdir()
        story.write_text("return {}")
        wt = self.home / "wt"
        wt.mkdir()
        with self.assertRaisesRegex(submit.ProofError, "outside the slice worktree"):
            submit.proof_media({"artifacts": [str(story)]}, wt, 0)

    def test_verify_capture_report_and_ready_args_are_read(self):
        shot = self.home / "01-shop.png"
        shot.write_bytes(png())
        (self.home / "Shop.story.luau").write_text("return {}")
        report = {"ok": True, "captures": [{"ok": True, "index": 1, "kind": "story", "label": "Shop", "path": str(shot),
                                            "story": "Shop.story.luau"}]}
        kinds = [(m["kind"], m["path"]) for m in submit.proof_media(report, self.home, 0)]
        self.assertEqual(kinds, [("shot", str(shot)), ("story", "Shop.story.luau")])
        entries = submit.proof_entries({"ready_args": ["--video", "a.mp4", "--video-label", "Door", "--audio=b.ogg"]})
        self.assertEqual([(e["kind"], e.get("label")) for e in entries], [("video", "Door"), ("audio", None)])


class Flow(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.home = os.path.realpath(self.tmp.name)
        self.env = dict(os.environ, HOME=self.home, TERN_WORKTREES=os.path.join(self.home, "worktrees"),
                        GIT_CONFIG_GLOBAL=os.devnull, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@t",
                        GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@t")
        for k in ("PI_SESSION_FILE", "VERIFY_HUB"):
            self.env.pop(k, None)
        # The verify_capture tool's reports live under $TMPDIR.
        self.tmpdir = os.path.join(self.home, "tmp")
        os.makedirs(self.tmpdir)
        self.env["TMPDIR"] = self.tmpdir
        main = os.path.join(self.home, "Games", "demo")
        os.makedirs(main)
        self.git(main, "init", "-q", "-b", "main")
        self.git(main, "commit", "-q", "--allow-empty", "-m", "init")
        self.wt = os.path.join(self.home, "worktrees", "demo", "menu")
        self.git(main, "worktree", "add", "-q", "-b", "menu", self.wt)
        self.media = Path(self.home, "worktrees", "demo", "_media")
        self.verify("start", "-t", "Shop")
        self.commit("return 1\n")
        Path(self.home, "pixel.png").write_bytes(png())
        old = Path(self.home, "old.png")
        old.write_bytes(png())
        os.utime(old, (time.time() - 3600, time.time() - 3600))
        Path(self.home, "capture.py").write_text(CAPTURE)
        self.capture = shlex.join([sys.executable, os.path.join(self.home, "capture.py"), self.home])
        # The check counts its runs and passes on the committed content.
        self.check = [sys.executable, "-c",
                      f"open({os.path.join(self.home, 'check-runs')!r}, 'a').write('x'); import subprocess; "
                      "assert subprocess.check_output(['git', 'show', 'HEAD:src/server/Spawn.luau']).startswith(b'return')"]

    def tearDown(self):
        self.tmp.cleanup()

    def git(self, cwd, *args):
        subprocess.run(["git", "-C", cwd, *args], check=True, env=self.env, capture_output=True)

    def verify(self, *args, check=True, env=None):
        r = subprocess.run([sys.executable, str(VERIFY), *args], cwd=self.wt, env=env or self.env,
                           capture_output=True, text=True, timeout=120)
        if check and r.returncode != 0:
            self.fail(f"verify {' '.join(args)} exited {r.returncode}: {r.stderr}")
        return r

    def commit(self, body):
        p = Path(self.wt, "src", "server", "Spawn.luau")
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(body)
        self.git(self.wt, "add", "-A")
        self.git(self.wt, "commit", "-q", "-m", "change")

    def tip(self):
        return subprocess.run(["git", "-C", self.wt, "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()

    def card(self):
        return json.loads((self.media / "verify.json").read_text())["slices"][0]

    def runs(self, name):
        p = Path(self.home, name)
        return len(p.read_text()) if p.exists() else 0

    def mode(self, mode):
        Path(self.home, "capture-mode").write_text(mode)

    def submit(self, *extra, env=None):
        return self.verify("submit", "menu", *CARD, "--capture", self.capture, *extra, "--", *self.check,
                           check=False, env=env)

    # --- verify checked ------------------------------------------------------

    def test_summary_returns_the_real_exit_code_and_failing_lines(self):
        script = "import sys\nfor i in range(200): print('ok', i)\nprint('FAIL tests/shop.spec.luau:12: expected', 1 + 2, 'got', 4)\nsys.exit(3)"
        r = self.verify("checked", "menu", "--summary", "--", sys.executable, "-c", script, check=False)
        self.assertEqual(r.returncode, 3)
        self.assertIn("expected 3 got 4", r.stderr)
        self.assertIn("exit 3", r.stderr)
        self.assertNotIn("ok 100", r.stdout + r.stderr)
        log = next(line.split("log: ", 1)[1].split(" (")[0] for line in r.stderr.splitlines() if "log: " in line)
        self.assertIn("ok 100", Path(log).read_text())
        card = self.card()
        self.assertIsNone(card.get("checked_tip"))
        self.assertEqual([(c["tip"], c["ok"]) for c in card["check_log"]], [(self.tip(), False)])

    def test_summary_pass_records_the_checked_tip(self):
        r = self.verify("checked", "menu", "--summary", "--", *self.check)
        self.assertIn("check passed on", r.stdout)
        card = self.card()
        self.assertEqual(card["checked_tip"], self.tip())
        self.assertEqual((card["check_log"][-1]["tip"], card["check_log"][-1]["ok"]), (self.tip(), True))

    def test_json_result_for_a_failed_check(self):
        r = self.verify("checked", "menu", "--json", "--", sys.executable, "-c", "raise SystemExit(5)", check=False)
        self.assertEqual(r.returncode, 5)
        out = json.loads(r.stdout)
        self.assertEqual((out["status"], out["exit_code"], out["changed"]), ("failed", 5, True))
        self.assertTrue(Path(out["artifacts"][0]).is_file())
        self.assertTrue(out["recovery"])

    def test_preflight_revision_wants_a_check_on_the_tip(self):
        self.verify("checked", "menu", "--summary", "--", sys.executable, "-c", "raise SystemExit(1)", check=False)
        r = self.verify("preflight", "--revision", *CARD, check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("has no passing check", r.stderr)
        self.verify("checked", "menu", "--", *self.check)
        r = self.verify("preflight", "--revision", *CARD)
        self.assertIn("committed, checked and merges cleanly", r.stdout)

    # --- verify submit -------------------------------------------------------

    def test_failed_capture_resumes_without_rerunning_the_check(self):
        self.mode("fail")
        r = self.submit()
        self.assertEqual(r.returncode, 2)
        self.assertIn("capture failed (exit 2)", r.stderr)
        self.assertIn("renderer crashed", r.stderr)
        self.assertIn("kept for", r.stderr)
        self.assertNotEqual(self.card()["status"], "ready")
        self.assertEqual(self.card()["check_log"][-1]["ok"], True)
        self.mode("ok")
        r = self.submit()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("check: reused", r.stdout)
        self.assertEqual((self.runs("check-runs"), self.runs("capture-runs")), (1, 2))
        card = self.card()
        self.assertEqual((card["status"], card["tip"], card["checked_tip"]), ("ready", self.tip(), self.tip()))
        self.assertEqual(len(card["shots"]), 1)
        r = self.submit()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("already submitted", r.stdout)
        self.assertEqual((self.runs("check-runs"), self.runs("capture-runs")), (1, 2))

    def test_failed_check_stops_before_capture_and_keeps_its_code(self):
        self.mode("ok")
        r = self.verify("submit", "menu", *CARD, "--capture", self.capture, "--",
                        sys.executable, "-c", "print('error:', 1 + 1, 'tests failed'); raise SystemExit(4)", check=False)
        self.assertEqual(r.returncode, 4)
        self.assertIn("check failed (exit 4)", r.stderr)
        self.assertIn("2 tests failed", r.stderr)
        self.assertEqual(self.runs("capture-runs"), 0)
        self.assertNotEqual(self.card()["status"], "ready")

    def test_feedback_and_new_commits_rerun_the_check(self):
        self.mode("fail")
        self.submit()
        self.verify("feedback", "menu", "Make the coins bigger")
        self.submit()
        self.assertEqual(self.runs("check-runs"), 2)
        self.commit("return 2\n")
        self.mode("ok")
        r = self.submit()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual((self.runs("check-runs"), self.runs("capture-runs")), (3, 3))
        self.assertEqual(self.card()["checked_tip"], self.tip())

    def test_old_media_needs_provenance_the_checker_accepts(self):
        env = dict(self.env, VERIFY_PROOF_CHECK=fake_checker(Path(self.home), "stale"))
        for mode, problem in (("stale", "older than this capture run"), ("reused", "alone proves nothing"),
                              ("report", "proof check stale: Old: inputs changed")):
            self.mode(mode)
            r = self.submit(env=env)
            self.assertEqual(r.returncode, 1, mode)
            self.assertIn(problem, r.stderr)
            self.assertNotEqual(self.card()["status"], "ready")
        Path(self.home, "verdict").write_text("ok")
        r = self.submit(env=env)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.card()["status"], "ready")
        report, worktree = json.loads(Path(self.home, "checked").read_text())
        self.assertEqual(worktree, self.wt)
        # Captures in the same second get -capture-2, -capture-3... logs.
        self.assertRegex(report, r"-capture(-\d+)?\.proof\.json$")

    def test_reuse_report_is_checked_and_fails_closed(self):
        old = Path(self.home, "old.png")
        report = Path(self.home, "earlier.json")
        report.write_text(json.dumps({"ok": True, "provenance": {"version": 1}, "captures": [
            {"ok": True, "index": 1, "kind": "shot", "label": "Old", "path": str(old),
             "provenance": {"media_sha256": hashlib.sha256(old.read_bytes()).hexdigest()}}]}))
        args = ("submit", "menu", *CARD, "--reuse-report", str(report), "--", *self.check)
        r = self.verify(*args, check=False, env=dict(self.env, VERIFY_PROOF_CHECK=os.path.join(self.home, "missing")))
        self.assertEqual(r.returncode, 1)
        self.assertIn("cannot run the proof checker", r.stderr)
        self.assertNotEqual(self.card()["status"], "ready")
        r = self.verify(*args, check=False, env=dict(self.env, VERIFY_PROOF_CHECK=fake_checker(Path(self.home), "ok")))
        self.assertEqual(r.returncode, 0, r.stderr)
        checked = json.loads(Path(self.home, "checked").read_text())[0]
        self.assertNotEqual(checked, str(report))  # the checker saw the bytes verify parsed, copied aside
        self.assertEqual(Path(checked).read_bytes(), report.read_bytes())
        self.assertEqual(self.card()["shots"], [str(old)])

    def test_a_different_passing_command_does_not_stand_in_for_the_check(self):
        self.verify("checked", "menu", "--", sys.executable, "-c", "pass")
        self.assertEqual(self.card()["checked_tip"], self.tip())
        self.mode("ok")
        r = self.submit()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("[2/5] check: passed", r.stdout)
        self.assertEqual(self.runs("check-runs"), 1)

    def test_the_same_command_passed_by_verify_checked_is_reused(self):
        # Short enough that the card's check log keeps the whole command line.
        short = [sys.executable, "-c", f"open({os.path.join(self.home, 'check-runs')!r}, 'a').write('x')"]
        self.verify("checked", "menu", "--", *short)
        self.mode("ok")
        r = self.verify("submit", "menu", *CARD, "--capture", self.capture, "--", *short, check=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("[2/5] check: reused", r.stdout)
        self.assertEqual(self.runs("check-runs"), 1)

    def test_json_names_the_failed_stage_and_recovery(self):
        self.mode("fail")
        r = self.submit("--json")
        self.assertEqual(r.returncode, 2)
        out = json.loads(r.stdout)
        self.assertEqual((out["status"], out["failed_stage"], out["exit_code"], out["changed"]),
                         ("failed", "capture", 2, False))
        self.assertEqual([s["status"] for s in out["stages"]], ["passed", "passed", "failed"])
        self.assertIn("check", out["recovery"])
        self.assertTrue(all(Path(p).is_file() for p in out["artifacts"]))

    def fake_check_cli(self) -> dict:
        """An env whose `check` CLI notes each run's arguments and passes."""
        bin_dir = Path(self.home, "bin")
        bin_dir.mkdir(exist_ok=True)
        fake = bin_dir / "check"
        fake.write_text(f"#!{sys.executable}\nimport sys\nopen({os.path.join(self.home, 'check-args')!r}, 'a')"
                        ".write(' '.join(sys.argv[1:]) + '\\n')\n")
        fake.chmod(0o755)
        return dict(self.env, PATH=f"{bin_dir}{os.pathsep}{self.env['PATH']}")

    def check_args(self) -> list[str]:
        p = Path(self.home, "check-args")
        return p.read_text().splitlines() if p.exists() else []

    def test_default_check_is_the_full_check(self):
        env = self.fake_check_cli()
        r = self.verify("submit", "menu", *CARD, "--no-media", "server-only change", env=env, check=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.check_args(), ["--full"])
        self.assertEqual(self.card()["status"], "ready")

    def test_a_scoped_check_never_stands_in_for_the_full_check_but_a_full_run_is_collected(self):
        env = self.fake_check_cli()
        self.verify("checked", "menu", "--", "check", "--changed", env=env)
        submit = ("submit", "menu", *CARD, "--no-media", "server-only change")
        self.verify("checked", "menu", "--", "check", env=env)
        r = self.verify(*submit, env=env, check=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("[2/5] check: reused", r.stdout)
        self.assertIn("check (verify checked)", r.stdout)
        # check --changed, then the bare full run the submit collected; submit ran nothing itself.
        self.assertEqual(self.check_args(), ["--changed", ""])

    def saved_capture(self, *, tool_report: bool = False) -> Path:
        """A verify_capture capture directory of the slice with one shot and a
        report bound to it: preview's report.json in the directory, or the
        verify_capture tool's report under $TMPDIR."""
        folder = self.media / "menu" / "capture-20261217-120000"
        folder.mkdir(parents=True)
        shot = folder / "01-shop.png"
        shot.write_bytes(png())
        report = {"ok": True, "worktree": self.wt, "dir": str(folder), "provenance": {"version": 1},
                  "captures": [{"ok": True, "index": 1, "kind": "shot", "label": "Shop", "path": str(shot),
                                "provenance": {"media_sha256": hashlib.sha256(shot.read_bytes()).hexdigest()}}]}
        path = Path(self.tmpdir, "verify_capture-abc123", "report.json") if tool_report else folder / "report.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(report))
        return shot

    def ui_commit(self):
        p = Path(self.wt, "src", "client", "UI", "Shop.luau")
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text("return {}\n")
        self.git(self.wt, "add", "-A")
        self.git(self.wt, "commit", "-q", "-m", "ui")

    def test_saved_captures_the_proof_check_accepts_are_the_proof(self):
        self.ui_commit()
        env = dict(self.env, VERIFY_PROOF_CHECK=fake_checker(Path(self.home), "ok"))
        r = self.verify("submit", "menu", *CARD, "--", *self.check, env=env, check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("UI changed", r.stderr, "no media and nothing saved: refused before the check")
        self.assertEqual(self.runs("check-runs"), 0)
        for tool_report in (False, True):
            with self.subTest(tool_report=tool_report):
                shutil.rmtree(self.media / "menu", ignore_errors=True)
                shot = self.saved_capture(tool_report=tool_report)
                r = self.verify("submit", "menu", *CARD, "--restart", "--", *self.check, env=env, check=False)
                self.assertEqual(r.returncode, 0, r.stderr)
                self.assertIn("1 shot from saved captures the proof check accepts", r.stdout)
                card = self.card()
                self.assertEqual((card["status"], card["shots"]), ("ready", [str(shot)]))
                self.assertEqual(json.loads(Path(self.home, "checked").read_text())[1], self.wt)
                self.verify("feedback", "menu", "Bigger coins")

    def test_saved_captures_that_no_longer_prove_the_commit_are_refused(self):
        self.ui_commit()
        self.saved_capture()
        env = dict(self.env, VERIFY_PROOF_CHECK=fake_checker(Path(self.home), "stale"))
        r = self.verify("submit", "menu", *CARD, "--", *self.check, env=env, check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("capture: skipped: no --capture and no saved capture of this slice still proves", r.stdout)
        self.assertIn("inputs changed", r.stdout)
        self.assertIn("UI changed", r.stderr)
        self.assertNotEqual(self.card()["status"], "ready")

    def test_given_media_or_no_media_skips_saved_captures(self):
        self.saved_capture()
        env = dict(self.env, VERIFY_PROOF_CHECK=fake_checker(Path(self.home), "ok"))
        r = self.verify("submit", "menu", *CARD, "--no-media", "server-only change", "--", *self.check, env=env,
                        check=False)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("capture: skipped: no --capture: media from the command line", r.stdout)
        self.assertFalse(self.card().get("shots"))
        self.assertFalse(Path(self.home, "checked").exists())

    def test_uncommitted_work_and_bad_wording_fail_before_any_command(self):
        Path(self.wt, "src", "server", "Spawn.luau").write_text("return 3\n")
        self.mode("ok")
        r = self.submit()
        self.assertEqual(r.returncode, 1)
        self.assertIn("validate failed", r.stderr)
        self.assertEqual((self.runs("check-runs"), self.runs("capture-runs")), (0, 0))
        self.git(self.wt, "checkout", "--", ".")
        r = self.verify("submit", "menu", "-c", "Edit shop.lua", "--test", "Open", "--", *self.check, check=False)
        self.assertEqual(r.returncode, 1)
        self.assertIn("plain words", r.stderr)
        self.assertEqual(self.runs("check-runs"), 0)

    def test_orchestrator_cannot_submit(self):
        r = self.submit(env=dict(self.env, VERIFY_HUB="1"))
        self.assertEqual(r.returncode, 1)
        self.assertIn("worker session", r.stderr)


if __name__ == "__main__":
    unittest.main()
