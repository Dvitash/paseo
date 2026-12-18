"""Logged command runs, failure summaries, capture proof and resumable state
for `verify checked` and `verify submit`.

A check, build, upload or render runs with its output in a log file. The
caller prints a short summary (the failing lines, the elapsed time, the log
and the command's own exit code) and exits with that code, so a failure never
hides behind a pipe into `tail`.
"""

from __future__ import annotations

import collections
import hashlib
import json
import os
import re
import selectors
import shlex
import signal
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path

from ready_evidence import scrub

# A line worth showing from a failed run: errors, failed assertions, stack
# frames (path:line) and test runner verdicts.
FAILURE = re.compile(
    r"\b(?:errors?|fail(?:ed|ure|ures|s)?|exception|traceback|panic(?:ked)?|assert(?:ion)?\w*|fatal|"
    r"denied|refused|not ok|timed? ?out|expected|unexpected|cannot|could not|couldn't|no such|"
    r"undefined|invalid|missing|attempt to)\b"
    r"|[✗✖❌]|\S+\.(?:luau?|py|ts|tsx|js|mjs|rs|go|json|toml):\d+",
    re.I)
FIRST_FAILURES = 12
LAST_FAILURES = 8
TAIL_LINES = 6
MAX_SHOWN = 240
LOGS_KEPT = 30
TIMEOUT_CODE = 124
# A fresh capture's files must be written after the capture started; allow for
# filesystems with coarse timestamps.
MTIME_SLACK_S = 2.0

IMAGE_EXTS = (".png", ".jpg", ".jpeg", ".webp")
VIDEO_EXTS = (".mp4", ".webm", ".mov", ".mkv")
AUDIO_EXTS = (".ogg", ".mp3", ".wav")
STORY_EXTS = (".story.luau", ".story.lua")
OK_STATUS = (None, "ok", "passed", "pass", "success", "succeeded", "done")


@dataclass
class Run:
    argv: list[str]
    code: int
    duration_s: float
    log: Path
    lines: int = 0
    first: list[tuple[int, str]] = field(default_factory=list)
    last: collections.deque = field(default_factory=lambda: collections.deque(maxlen=LAST_FAILURES))
    matched: int = 0
    tail: collections.deque = field(default_factory=lambda: collections.deque(maxlen=TAIL_LINES))
    stdout: str = ""
    timed_out: bool = False
    start_error: str | None = None

    @property
    def ok(self) -> bool:
        return self.code == 0

    @property
    def duration_ms(self) -> int:
        return int(self.duration_s * 1000)


def safe_name(sid: str) -> str:
    return re.sub(r"[^\w.-]", "-", sid)


def log_path(root: Path, sid: str, stage: str) -> Path:
    """A new log file under root/<slice>/ named by time and stage; older files
    (logs and the proofs kept beside them) beyond the newest LOGS_KEPT go."""
    folder = root / safe_name(sid)
    folder.mkdir(parents=True, exist_ok=True)
    old = sorted((p for p in folder.iterdir() if p.is_file()), key=lambda p: p.stat().st_mtime)
    for p in old[:max(0, len(old) - LOGS_KEPT + 1)]:
        p.unlink(missing_ok=True)
    stamp = datetime.now(timezone.utc).strftime("%Y%m%d-%H%M%S")
    path = folder / f"{stamp}-{safe_name(stage)}.log"
    n = 1
    while path.exists():
        n += 1
        path = folder / f"{stamp}-{safe_name(stage)}-{n}.log"
    return path


def _stop(proc: subprocess.Popen) -> None:
    """Stop the command and everything it started (its own process group)."""
    for sig, wait_s in ((signal.SIGTERM, 5), (signal.SIGKILL, 5)):
        try:
            os.killpg(proc.pid, sig)
        except ProcessLookupError:
            return
        try:
            proc.wait(wait_s)
            return
        except subprocess.TimeoutExpired:
            continue


def run_logged(argv: list[str], cwd: Path | str, log: Path, *, echo: bool = False, split_stdout: bool = False,
               timeout: float | None = None, env: dict | None = None) -> Run:
    """Run argv with stdout and stderr in `log` (and on our stdout too with
    echo). split_stdout also keeps the command's stdout apart in Run.stdout
    (a capture's JSON proof). The exit code is the command's own; 124 when it
    ran past timeout, 128+N when signal N stopped it, 127 when it could not
    start. Ctrl-C stops the command's whole process group."""
    run = Run(list(argv), 0, 0.0, log)
    started = time.monotonic()
    log.parent.mkdir(parents=True, exist_ok=True)
    with open(log, "wb") as out:
        out.write(f"$ {shlex.join(argv)}\n# cwd {cwd}\n".encode())
        try:
            proc = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE if split_stdout else subprocess.STDOUT,
                                    start_new_session=True)
        except OSError as exc:
            run.code, run.start_error = 127, f"could not start {argv[0]!r}: {exc.strerror or exc}"
            out.write(f"# {run.start_error}\n".encode())
            run.duration_s = time.monotonic() - started
            _note(run, run.start_error)
            return run
        streams = {proc.stdout.fileno(): b""}
        if split_stdout:
            streams[proc.stderr.fileno()] = b""
        stdout_fd = proc.stdout.fileno()
        captured = bytearray()
        sel = selectors.DefaultSelector()
        for fd in streams:
            sel.register(fd, selectors.EVENT_READ)
        deadline = started + timeout if timeout else None
        try:
            while streams:
                wait = None if deadline is None else max(0.0, deadline - time.monotonic())
                events = sel.select(wait)
                if not events and deadline is not None and time.monotonic() >= deadline:
                    run.timed_out = True
                    _stop(proc)
                    break
                for key, _ in events:
                    fd = key.fd
                    chunk = os.read(fd, 65536)
                    if not chunk:
                        sel.unregister(fd)
                        rest = streams.pop(fd)
                        if rest:
                            _note(run, rest.decode(errors="replace"))
                        continue
                    out.write(chunk)
                    if echo:
                        sys.stdout.buffer.write(chunk)
                        sys.stdout.buffer.flush()
                    if split_stdout and fd == stdout_fd:
                        captured += chunk
                    *whole, streams[fd] = (streams[fd] + chunk).split(b"\n")
                    for line in whole:
                        _note(run, line.decode(errors="replace"))
        except KeyboardInterrupt:
            _stop(proc)
            raise
        finally:
            sel.close()
            proc.stdout.close()
            if proc.stderr:
                proc.stderr.close()
        code = proc.wait()
        run.duration_s = time.monotonic() - started
        if run.timed_out:
            run.code = TIMEOUT_CODE
            _note(run, f"timed out after {timeout:g}s")
        else:
            run.code = 128 - code if code < 0 else code
        out.write(f"# exit {run.code} after {run.duration_s:.1f}s\n".encode())
    run.stdout = captured.decode(errors="replace")
    return run


def _note(run: Run, raw: str) -> None:
    line = scrub(raw.rstrip("\r")).strip()
    run.lines += 1
    if not line:
        return
    shown = (run.lines, line if len(line) <= MAX_SHOWN else line[:MAX_SHOWN - 1] + "…")
    run.tail.append(shown)
    if FAILURE.search(line):
        run.matched += 1
        if len(run.first) < FIRST_FAILURES:
            run.first.append(shown)
        else:
            run.last.append(shown)


def failure_lines(run: Run) -> list[tuple[int, str]]:
    """The lines a reader needs from a failed run, in log order: the first and
    last lines that look like failures, then the last lines of output (where
    runners print their verdict). Nothing for a passed run."""
    if run.ok:
        return []
    seen: dict[int, str] = {}
    for n, text in [*run.first, *run.last, *run.tail]:
        seen.setdefault(n, text)
    return sorted(seen.items())


def summary(label: str, run: Run) -> str:
    """`label: FAILED (exit 1) after 12.3s: cmd`, the log and its useful lines."""
    verdict = "passed" if run.ok else ("TIMED OUT" if run.timed_out else "FAILED")
    head = f"{label}: {verdict} (exit {run.code}) after {run.duration_s:.1f}s: {shown_command(run.argv)}"
    out = [head, f"  log: {run.log} ({run.lines} lines)"]
    lines = failure_lines(run)
    skipped = run.matched - len(run.first) - len(run.last)
    prev = 0
    for n, text in lines:
        if prev and n > prev + 1 and skipped > 0:
            out.append(f"  … {skipped} more failure lines in the log")
            skipped = 0
        out.append(f"  L{n}: {text}")
        prev = n
    return "\n".join(out)


def shown_command(argv: list[str]) -> str:
    """The command on one line, secrets removed, cut to MAX_SHOWN."""
    text = scrub(shlex.join(argv)).replace("\n", "\\n")
    return text if len(text) <= MAX_SHOWN else text[:MAX_SHOWN - 1] + "…"


def run_record(run: Run) -> dict:
    return {"command": run.argv, "exit_code": run.code, "duration_ms": run.duration_ms, "log": str(run.log),
            "timed_out": run.timed_out,
            "failures": [f"L{n}: {t}" for n, t in failure_lines(run)]}


# --- capture proof -------------------------------------------------------------


class ProofError(Exception):
    pass


def parse_proof(stdout: str) -> dict:
    """The capture's JSON proof: all of stdout, else its last line holding a
    JSON object (a tool may log before it)."""
    text = stdout.strip()
    candidates = [text] + [line.strip() for line in reversed(text.splitlines()) if line.strip().startswith("{")]
    for c in candidates:
        try:
            data = json.loads(c)
        except ValueError:
            continue
        if isinstance(data, dict):
            return data
    raise ProofError("the capture printed no JSON proof on stdout: give it --json, or print "
                     '{"status": "ok", "artifacts": [{"path": ..., "label": ...}]}')


def sha256(path: Path | str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def media_kind(path: str) -> str | None:
    low = path.lower()
    if low.endswith(STORY_EXTS):
        return "story"
    ext = os.path.splitext(low)[1]
    if ext in IMAGE_EXTS:
        return "shot"
    if ext in VIDEO_EXTS:
        return "video"
    if ext in AUDIO_EXTS:
        return "audio"
    return None


_READY_MEDIA = {"--shot": "shot", "-s": "shot", "--video": "video", "--audio": "audio", "--story": "story"}
_READY_LABEL = {"--video-label": "video", "--audio-label": "audio"}


def ready_media_args(argv: list) -> list[dict]:
    """Media entries from `verify ready` arguments (verify_capture's board args
    and the like). Card wording and every other flag are refused: submit takes
    those from its own command line."""
    out: list[dict] = []
    items = [str(a) for a in argv]
    i = 0
    while i < len(items):
        flag, eq, value = items[i].partition("=")
        if not eq:
            if i + 1 >= len(items):
                raise ProofError(f"ready_args: {flag} has no value")
            value = items[i + 1]
            i += 1
        i += 1
        if flag in _READY_MEDIA:
            out.append({"path": value, "kind": _READY_MEDIA[flag]})
        elif flag in _READY_LABEL:
            if not out or out[-1]["kind"] != _READY_LABEL[flag]:
                raise ProofError(f"ready_args: {flag} must follow the {_READY_LABEL[flag]} it names")
            out[-1]["label"] = value
        else:
            raise ProofError(f"ready_args may only carry --shot, --video, --audio, --story and their labels, not {flag}")
    return out


def fatal_findings(entry: dict) -> list[str]:
    """capture_diagnostics findings that block a clean result."""
    return [f"{f.get('renderer', '?')} {f.get('category', '?')}: {f.get('message', '')}"
            for f in entry.get("findings") or [] if isinstance(f, dict) and f.get("severity") == "fatal"]


def proof_entries(proof: dict) -> list[dict]:
    """Every media entry of a proof: verify_capture `captures`, CLI-style
    `artifacts` (paths or {path, kind, label, story, reused, sha256,
    findings}) and media `ready_args`. A failed proof, a failed capture or a
    capture with a fatal finding is refused."""
    errors = [str(e) for e in (proof.get("errors") or [])]
    status = proof.get("status")
    if proof.get("ok") is False or (status if not isinstance(status, str) else status.lower()) not in OK_STATUS or errors:
        why = "; ".join(errors) or proof.get("error") or (f"status {status!r}" if status is not None else "ok: false")
        raise ProofError(f"the capture reported failure: {why}")
    reused_all = bool(proof.get("reused") or proof.get("reuse_report"))
    entries: list[dict] = []
    for c in proof.get("captures") or []:
        if not isinstance(c, dict) or c.get("ok") is not True or not isinstance(c.get("path"), str):
            c = c if isinstance(c, dict) else {"label": c}
            raise ProofError(f"capture {c.get('label')!r} failed or has no file" + (f": {c['error']}" if c.get("error") else ""))
        fatal = fatal_findings(c)
        if fatal:
            raise ProofError(f"capture {c.get('label')!r} has fatal findings: {'; '.join(fatal)}")
        entries.append({"path": c["path"], "kind": "video" if c.get("kind") == "video" else "shot",
                        "label": c.get("label"), "reused": reused_all or bool(c.get("reused")),
                        "sha256": c.get("sha256") or (c.get("provenance") if isinstance(c.get("provenance"), dict)
                                                      else {}).get("media_sha256")})
        if isinstance(c.get("story"), str) and c["story"]:
            entries.append({"path": c["story"], "kind": "story"})
    for a in proof.get("artifacts") or []:
        a = {"path": a} if isinstance(a, str) else a
        if not isinstance(a, dict) or not isinstance(a.get("path"), str):
            raise ProofError(f"artifact without a path: {a!r}")
        fatal = fatal_findings(a)
        if fatal or a.get("ok") is False:
            raise ProofError(f"artifact {a['path']} failed: {'; '.join(fatal) or a.get('error') or 'ok: false'}")
        kind = a.get("kind") if a.get("kind") in ("shot", "video", "audio", "story") else media_kind(a["path"])
        if kind is None:
            continue  # logs, reports and other non-media artifacts
        entries.append({"path": a["path"], "kind": kind, "label": a.get("label"),
                        "reused": reused_all or bool(a.get("reused")), "sha256": a.get("sha256")})
        if isinstance(a.get("story"), str) and a["story"]:
            entries.append({"path": a["story"], "kind": "story"})
    if proof.get("ready_args") is not None:
        if not isinstance(proof["ready_args"], list):
            raise ProofError("ready_args must be a list of arguments")
        entries += [dict(e, reused=reused_all) for e in ready_media_args(proof["ready_args"])]
    if not entries:
        raise ProofError("the capture's proof lists no shot, video, sound or story")
    return entries


# --- provenance: may media captured earlier stand for this revision? ----------
# Like a DVC stage (dvc.lock: cmd + dependency hashes) or a Bazel action key
# (command + input digest), earlier output is reused only when the inputs it
# was made from are provably the same. verify_capture records them (report
# "provenance" plus per-capture input digests and media_sha256), and its
# proof_check recomputes them; verify never trusts `reused: true` alone.

CHECKER_ENV = "VERIFY_PROOF_CHECK"
CHECKER_TIMEOUT_S = 300


def checker_argv() -> list[str]:
    """verify_capture's proof checker; $VERIFY_PROOF_CHECK replaces it."""
    custom = os.environ.get(CHECKER_ENV)
    if custom:
        return shlex.split(custom)
    return ["bun", str(Path.home() / ".omp" / "agent" / "tools" / "studio_workflows" / "proof_check.ts")]


def check_provenance(report: Path, worktree: Path) -> dict:
    """Raise ProofError unless proof_check finds every capture in `report`
    valid for `worktree` as it is now: inputs, media hashes, renderer
    versions, findings and ok. A checker that is missing, crashes or prints
    no verdict refuses too."""
    argv = [*checker_argv(), "--report", str(report), "--worktree", str(worktree)]
    try:
        r = subprocess.run(argv, capture_output=True, text=True, errors="replace", timeout=CHECKER_TIMEOUT_S,
                           stdin=subprocess.DEVNULL)
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise ProofError(f"cannot run the proof checker {shlex.join(argv[:2])}: {exc}") from None
    try:
        result = parse_proof(r.stdout)
    except ProofError:
        result = {}
    if r.returncode or result.get("status") != "ok":
        reasons = [f"{c.get('label') or c.get('path')}: {', '.join(map(str, c.get('reasons') or [])) or 'invalid'}"
                   for c in result.get("captures") or [] if isinstance(c, dict) and not c.get("valid")]
        why = reasons or [str(e) for e in result.get("errors") or []] or [scrub(r.stderr).strip()[-300:] or f"exit {r.returncode}"]
        raise ProofError(f"proof check {result.get('status') or 'failed'}: {'; '.join(why)}"
                         + (f" ({result['recovery']})" if result.get("recovery") else ""))
    return result


def proof_media(proof: dict, worktree: Path, started: float, report: Path | None = None) -> list[dict]:
    """The proof's media as checked files: [{kind, path, label, sha256}] for
    shots, videos and sounds (stories: {kind, path} relative to the worktree).
    A file must exist and be non-empty. One the capture did not mark reused
    must have been written since `started` (epoch seconds), so an old file
    can't pass as this revision's proof. Reused media, and any proof that
    carries provenance, must come from a report (`report`, the exact bytes
    parsed into `proof`) that check_provenance accepts, and each file must
    still hash to the media_sha256 the capture recorded."""
    out: list[dict] = []
    seen: set[tuple[str, str]] = set()
    root = worktree.resolve()
    entries = proof_entries(proof)
    bound = "provenance" in proof or any(e.get("reused") for e in entries)
    if bound:
        if not isinstance(proof.get("provenance"), dict) or report is None:
            raise ProofError("reused media needs a verify_capture report with provenance; \"reused\": true alone "
                             "proves nothing, so recapture it")
        check_provenance(report, worktree)
    for e in entries:
        p = Path(e["path"]).expanduser()
        p = (p if p.is_absolute() else worktree / p).resolve()
        if e["kind"] == "story":
            try:
                rel = str(p.relative_to(root))
            except ValueError:
                raise ProofError(f"story is outside the slice worktree: {e['path']}") from None
            if not p.is_file():
                raise ProofError(f"story not found: {e['path']}")
            key = ("story", rel)
            if key not in seen:
                seen.add(key)
                out.append({"kind": "story", "path": rel})
            continue
        if not p.is_file():
            raise ProofError(f"{e['kind']} not found: {e['path']}")
        st = p.stat()
        if st.st_size == 0:
            raise ProofError(f"{e['kind']} is an empty file: {e['path']}")
        if not e.get("reused") and st.st_mtime < started - MTIME_SLACK_S:
            raise ProofError(f"{e['kind']} {e['path']} is older than this capture run; a capture that reuses earlier "
                             "validated media must mark it (\"reused\": true or reuse_report)")
        digest = sha256(p)
        if bound and e.get("sha256") != digest:
            raise ProofError(f"{e['kind']} {e['path']} " + ("has no recorded sha256" if not e.get("sha256") else
                                                             "changed since the capture recorded its sha256"))
        key = (e["kind"], str(p))
        if key in seen:
            continue
        seen.add(key)
        out.append({"kind": e["kind"], "path": str(p), "label": e.get("label") or p.stem, "sha256": digest,
                    **({"reused": True} if e.get("reused") else {})})
    return out


def media_intact(media: list[dict], worktree: Path) -> bool:
    """True when every recorded file is still there with the same content."""
    for m in media:
        if m["kind"] == "story":
            if not (worktree / m["path"]).is_file():
                return False
            continue
        try:
            if sha256(m["path"]) != m.get("sha256"):
                return False
        except OSError:
            return False
    return True


# --- saved captures a submit picks up without --capture -------------------------
# verify_capture and `preview` render into _media/<slice>/capture-<stamp>/.
# preview writes report.json there; the verify_capture tool writes its report
# to $TMPDIR/verify_capture-XXXXXX/report.json, whose "dir" names the capture
# directory. These only find candidates: proof_check decides whether one still
# proves the revision.

CAPTURE_DIR = re.compile(r"^capture-\d{8}-\d{6}(-\d+)?$")
AUTO_REPORTS = 6
TOOL_REPORTS = "verify_capture-"


def capture_reports(slice_media: Path, worktree: Path, limit: int = AUTO_REPORTS) -> list[Path]:
    """The reports of the slice's `limit` newest capture directories, newest
    first, one per directory: its own report.json, else the newest
    verify_capture tool report for that directory and worktree."""
    try:
        dirs = [(d.stat().st_mtime, d) for d in slice_media.iterdir() if CAPTURE_DIR.match(d.name) and d.is_dir()]
    except OSError:
        return []
    dirs = [d for _, d in sorted(dirs, key=lambda x: x[0], reverse=True)[:limit]]
    if not dirs:
        return []
    root = str(worktree.resolve())
    missing = {str(d.resolve()) for d in dirs if not (d / "report.json").is_file()}
    tool: dict[str, tuple[float, Path]] = {}
    if missing:
        # A tool report is written after its captures, so older ones can't name these directories.
        oldest = min(d.stat().st_mtime for d in dirs) - MTIME_SLACK_S
        try:
            entries = [e for e in os.scandir(tempfile.gettempdir()) if e.name.startswith(TOOL_REPORTS)]
        except OSError:
            entries = []
        for e in entries:
            report = Path(e.path, "report.json")
            try:
                at = report.stat().st_mtime
                if at < oldest:
                    continue
                data = json.loads(report.read_bytes())
            except (OSError, ValueError):
                continue
            if not isinstance(data, dict) or not isinstance(data.get("dir"), str) or not isinstance(data.get("worktree"), str):
                continue
            key = str(Path(data["dir"]).resolve())
            if key in missing and str(Path(data["worktree"]).resolve()) == root and at > tool.get(key, (0.0,))[0]:
                tool[key] = (at, report)
    out = []
    for d in dirs:
        key = str(d.resolve())
        if key not in missing:
            out.append(d / "report.json")
        elif key in tool:
            out.append(tool[key][1])
    return out


# --- resumable submit state ----------------------------------------------------


def state_path(root: Path, sid: str) -> Path:
    return root / f"{safe_name(sid)}.json"


def load_state(path: Path) -> dict:
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError):
        return {}
    return data if isinstance(data, dict) else {}


def save_state(path: Path, state: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(f".{os.getpid()}.tmp")
    tmp.write_text(json.dumps(state, indent=1) + "\n")
    os.replace(tmp, path)
