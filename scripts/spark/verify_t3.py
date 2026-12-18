"""The T3 Code backend of spark/verify: slice agents and orchestrators as T3
threads (native Codex or Claude, no omp), driven through t3_threads.

Two things make verify use it, and nothing else does:
  - t3 mode, `mode()`: VERIFY_BACKEND=t3 (the T3 service's environment) or a
    command run by a T3 agent (T3 sets T3CODE_THREAD_ID on every agent
    shell). In t3 mode `spawn`, `hub --dock|--restart|--side --dock` start
    T3 threads. verify's own backend() (Paseo, Tern or Herdr) is unchanged,
    so board reads and every legacy owner behave as before.
  - T3 ownership, per card: a card whose `t3` field holds a thread id gets
    its feedback, approval, board messages and pick answers in that thread,
    whatever process sends them. A T3 thread that runs `verify start`,
    `ready`, `set` or `status` on a card becomes its owner (`stamp`).

Per repository, ~/worktrees/<repo>/_media/t3.json (written only here, under
t3.lock) records which threads are the repo's:
  {"version": 1, "repo": R,
   "hub": {"threadId", "pane", "cwd", "provider", "model", "started_at",
           "stopped", "stopped_at"} | null,
   "threads": {ID: {"role": "hub"|"hub-side"|"hub-retired"|"slice",
                    "slice", "cwd", "provider", "model", "by",
                    "started_at", "stopped", "stopped_at"}},
   "spawns": {KEY: {"slice", "at"}}}
`stopped` is a user stop (`verify t3 stop`): nothing automatic sends to that
thread again until the user does (`verify send` without
VERIFY_T3_AUTOMATION, or `hub --dock` for the hub).

`verify t3 overlay --json` gives every repo's T3 owners and their live
status for a board service to lay over `board --json`; status is one of
STATUSES. A hub thread's successful verify commands naming a slice are
appended to _media/t3-acts.jsonl as {"slice", "at", "cmd"}.
"""

from __future__ import annotations

import contextlib
import fcntl
import hashlib
import json
import os
import re
import shutil
import time
from pathlib import Path

# The spark/verify module, bound by verify's t3x() before each use.
V = None

PREFIX = "t3:"
# The provider (a T3 provider instance id, such as codex or claudeAgent) and
# model of new hubs and slices, unless the command names a provider.
DEFAULT_PROVIDER = "codex"
HUB_PROMPT = Path(__file__).resolve().with_name("t3-hub-prompt.md")
# The overlay's status of a thread. T3's run statuses map onto them; a user
# stop recorded here wins over everything T3 says.
STATUSES = ("running", "waiting", "idle", "interrupted", "error", "stopped", "archived", "missing", "unknown")
RUNNING = frozenset(("preparing", "queued", "starting", "running"))
ERRORS = frozenset(("failed", "rolled_back"))
INTERRUPTED = frozenset(("interrupted", "cancelled"))
# A board double-click spawns once.
SPAWN_DEDUP_S = 120
SPAWN_KEEP_S = 86400
# verify commands an orchestrator thread acting on a slice runs (t3-acts.jsonl).
ACTS = frozenset(("msg", "approve", "feedback", "pick-answer", "drop", "send", "spawn", "set", "status", "start",
                  "diff", "peek"))
# Set by adopt_env when this process runs in one of a repo's orchestrator threads: (repo, threadId).
HUB: tuple[str, str] | None = None


def threads():
    import t3_threads
    return t3_threads


# --- identity ---------------------------------------------------------------


def own_thread() -> str | None:
    """The T3 thread this command runs in, if any."""
    tid = os.environ.get("T3CODE_THREAD_ID", "").strip()
    return tid if tid and threads().is_thread_id(tid) else None


def mode() -> bool:
    return os.environ.get("VERIFY_BACKEND", "").strip().lower() == "t3" or bool(os.environ.get("T3CODE_THREAD_ID"))


def pane(tid: str) -> str:
    return PREFIX + tid


def thread_of(p: object) -> str | None:
    """The thread id of a `t3:<id>` pane; None for any other pane."""
    if not isinstance(p, str) or not p.startswith(PREFIX):
        return None
    tid = p[len(PREFIX):]
    if not threads().is_thread_id(tid):
        V.die(f"{p!r} names no T3 thread")
    return tid


def owner(s: dict | None) -> str | None:
    """The thread that owns a card."""
    tid = (s or {}).get("t3")
    return tid if isinstance(tid, str) and tid else None


# --- the registry -----------------------------------------------------------


def reg_path(repo: str) -> Path:
    return V.board_path(repo).parent / "t3.json"


def empty(repo: str) -> dict:
    return {"version": 1, "repo": repo, "hub": None, "threads": {}, "spawns": {}}


def load(repo: str) -> dict:
    try:
        data = json.loads(reg_path(repo).read_text())
    except (OSError, ValueError):
        return empty(repo)
    return {**empty(repo), **data} if isinstance(data, dict) else empty(repo)


@contextlib.contextmanager
def locked(repo: str):
    p = reg_path(repo)
    p.parent.mkdir(parents=True, exist_ok=True)
    with open(p.with_suffix(".lock"), "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        reg = load(repo)
        before = json.dumps(reg, sort_keys=True)
        yield reg
        if json.dumps(reg, sort_keys=True) != before:
            tmp = p.with_name(f"{p.name}.{os.getpid()}.tmp")
            tmp.write_text(json.dumps(reg, indent=1) + "\n")
            os.replace(tmp, p)


@contextlib.contextmanager
def launching(repo: str):
    """One thread launch per repo at a time, so two spawns of one slice or
    two docks of one hub never both start a thread."""
    p = V.board_path(repo).parent / "t3-launch.lock"
    p.parent.mkdir(parents=True, exist_ok=True)
    with open(p, "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        yield


def repos() -> list[str]:
    return sorted(p.parent.parent.name for p in V.WORKTREES.glob("*/_media/t3.json"))


def claimed(repo: str) -> bool:
    """The repo's orchestrator is T3's (started once, stopped or not): Paseo's
    hub-tend leaves it alone."""
    return load(repo).get("hub") is not None


def locate(tid: str) -> tuple[str, dict] | None:
    """The repo whose registry lists the thread, and its entry."""
    for repo in repos():
        e = load(repo)["threads"].get(tid)
        if isinstance(e, dict):
            return repo, e
    return None


def record(reg: dict, tid: str, **fields) -> dict:
    e = reg["threads"].setdefault(tid, {"started_at": int(time.time()), "stopped": False, "stopped_at": None})
    e.update({k: v for k, v in fields.items() if v is not None})
    return e


def set_stopped(repo: str, tid: str, stopped: bool) -> None:
    with locked(repo) as reg:
        at = int(time.time()) if stopped else None
        if tid in reg["threads"]:
            reg["threads"][tid].update(stopped=stopped, stopped_at=at)
        if (reg.get("hub") or {}).get("threadId") == tid:
            reg["hub"].update(stopped=stopped, stopped_at=at)


def stopped(repo: str | None, tid: str) -> bool:
    found = (repo, load(repo)["threads"].get(tid)) if repo else locate(tid)
    return bool(found and (found[1] or {}).get("stopped"))


def adopt_env() -> None:
    """A command run in a repo's T3 orchestrator thread acts as `verify hub`
    does: VERIFY_HUB (and VERIFY_HUB_SIDE for a second one) set, so every hub
    guard applies; T3 can't give one thread an environment of its own."""
    global HUB
    tid = own_thread() if os.environ.get("T3CODE_THREAD_ID") else None
    if not tid:
        return
    found = locate(tid)
    if not found or found[1].get("role") not in ("hub", "hub-side"):
        return
    repo, e = found
    HUB = (repo, tid)
    os.environ.setdefault("VERIFY_HUB", repo)
    os.environ.setdefault("VERIFY_HUB_NAME", V.game_name(repo))
    if e["role"] == "hub-side":
        os.environ["VERIFY_HUB_SIDE"] = "1"


def log_act(args) -> None:
    """An orchestrator thread's command naming a slice, for t3-hubs.ts's
    reminders (the hub has acted on the card)."""
    sid = getattr(args, "slice", None)
    if HUB is None or args.cmd not in ACTS or not isinstance(sid, str) or not sid:
        return
    p = V.board_path(HUB[0]).parent / "t3-acts.jsonl"
    with open(p, "a") as f:
        f.write(json.dumps({"slice": sid, "at": int(time.time()), "cmd": args.cmd}) + "\n")


def stamp(board: dict, s: dict, force: bool) -> bool:
    """A T3 thread running start, ready (force) or set, status (only when the
    card has no owner) takes the card: its `t3`, replacing a legacy session
    owner so nothing is delivered twice. True when the caller is a T3 thread
    (verify then stamps no omp session); an orchestrator thread stamps nothing."""
    tid = own_thread() if os.environ.get("T3CODE_THREAD_ID") else None
    if not tid:
        return False
    if HUB is not None:
        return True
    if force or not (owner(s) or s.get("session")):
        s["t3"] = tid
        s.pop("session", None)
        with locked(board["repo"]) as reg:
            record(reg, tid, role="slice", slice=s["id"], cwd=os.getcwd())
    return True


# --- live status ------------------------------------------------------------


_UNREAD = object()


def status(tid: str, entry: dict | None, r=_UNREAD) -> dict:
    """{status, t3_status, waiting, error} of a thread (see STATUSES); `r`
    is its read() result or T3Error when already read."""
    if (entry or {}).get("stopped"):
        return {"status": "stopped", "t3_status": None, "waiting": False, "error": None}
    if r is _UNREAD:
        try:
            r = threads().read(tid)
        except threads().T3Error as e:
            r = e
    if isinstance(r, Exception):
        return {"status": "unknown", "t3_status": None, "waiting": False, "error": str(r)[:300]}
    if r is None:
        return {"status": "missing", "t3_status": None, "waiting": False, "error": None}
    raw = r.get("status")
    waiting = bool(r.get("waiting")) or raw == "waiting"
    st = ("archived" if r.get("archived") else "waiting" if waiting else "running" if raw in RUNNING
          else "error" if raw in ERRORS or r.get("error") and raw not in ("idle", "completed")
          else "interrupted" if raw in INTERRUPTED else "idle")
    return {"status": st, "t3_status": raw, "waiting": waiting, "error": r.get("error"),
            "said": r.get("said"), "startedAt": r.get("startedAt"), "updatedAt": r.get("updatedAt")}


def overlay(only: str | None = None) -> dict:
    """Every repo's T3 hub, second hubs and slice owners with live status:
    {"repos": {R: {"hub", "sides", "slices": {ID: ...}}}}, each owner
    {pane, threadId, status, t3_status, waiting, error}. Retired cards
    (merged) are left out. Live threads are read in one read_many; should
    that fail as a whole, each reads "unknown" with its error."""
    jobs: list[tuple[str, str, str | None, dict | None]] = []  # repo, kind, slice, entry
    tids: list[str] = []
    out: dict[str, dict] = {}
    names = [only] if only else sorted(set(repos()) | set(V.board_repos()))
    for repo in names:
        reg = load(repo)
        board = V.load(repo) or {"slices": []}
        hub = reg.get("hub") or None
        cards = [s for s in board["slices"] if owner(s) and not s.get("merged")]
        sides = [t for t, e in reg["threads"].items() if e.get("role") == "hub-side" and not e.get("stopped")]
        if not hub and not cards and not sides:
            continue
        out[repo] = {"hub": None, "sides": [], "slices": {}}
        if hub:
            jobs.append((repo, "hub", None, {**reg["threads"].get(hub["threadId"], {}), "stopped": hub.get("stopped")}))
            tids.append(hub["threadId"])
        for t in sides:
            jobs.append((repo, "side", None, reg["threads"][t]))
            tids.append(t)
        for s in cards:
            jobs.append((repo, "slice", s["id"], reg["threads"].get(s["t3"])))
            tids.append(s["t3"])
    live = list(dict.fromkeys(t for t, j in zip(tids, jobs) if not (j[3] or {}).get("stopped")))
    try:
        reads = threads().read_many(live) if live else {}
    except threads().T3Error as e:
        reads = dict.fromkeys(live, e)
    states = [status(t, j[3], reads.get(t)) for t, j in zip(tids, jobs)]
    for (repo, kind, sid, _), tid, st in zip(jobs, tids, states):
        view = {"pane": pane(tid), "threadId": tid, **st}
        if kind == "hub":
            out[repo]["hub"] = {**view, "stopped": st["status"] == "stopped"}
        elif kind == "side":
            out[repo]["sides"].append(view)
        else:
            out[repo]["slices"][sid] = {**view, "owner_pane": view["pane"]}
    return {"repos": out}


# --- sending ----------------------------------------------------------------


def usable(repo: str | None, tid: str, *, hub_write: bool = False, working: bool = False) -> dict:
    """The thread's status when a message may go to it now; else dies, sending
    nothing. An orchestrator (hub_write) also leaves alone a working card's
    thread that stopped, errored or ended its turn, as with Paseo: only the
    user restarts it."""
    entry = (load(repo)["threads"].get(tid) if repo else (locate(tid) or (None, None))[1]) or {}
    st = status(tid, entry)
    if st["status"] in ("stopped", "archived", "missing", "unknown"):
        why = {"stopped": "the user stopped it", "archived": "it is archived", "missing": "T3 has no such thread",
               "unknown": f"T3 did not answer ({st['error']})"}[st["status"]]
        V.die(f"{pane(tid)}: {why}. Nothing was sent.")
    if hub_write and working and st["status"] in ("idle", "interrupted", "error"):
        V.die(f"{pane(tid)}: this T3 agent is stopped. Leave it to the user.")
    return st


def send(tid: str, text: str) -> None:
    try:
        threads().send(tid, text)
    except threads().T3Error as e:
        V.die(f"T3 send to {pane(tid)} failed: {e}")


def send_pane(p: str, text: str) -> str:
    """`verify send t3:<id> TEXT`: queue TEXT in the thread (never steers or
    interrupts; a thread waiting on one question takes it as the answer).
    A user's send restarts a thread they stopped; automation
    (VERIFY_T3_AUTOMATION, an orchestrator) never sends to one."""
    tid = thread_of(p)
    found = locate(tid)
    repo = found[0] if found else None
    if found and found[1].get("stopped"):
        if automation():
            V.die(f"{p}: the user stopped it. Nothing was sent.")
        set_stopped(repo, tid, False)
    usable(repo, tid)
    send(tid, text)
    return pane(tid)


def automation() -> bool:
    """A sender that is not the user: an orchestrator, or a service such as
    t3-hubs.ts (VERIFY_T3_AUTOMATION or VERIFY_HUB_COORDINATOR)."""
    return any(os.environ.get(k) for k in ("VERIFY_T3_AUTOMATION", "VERIFY_HUB_COORDINATOR", "VERIFY_HUB"))


def guard_hub_write(repo: str, card: dict) -> None:
    if os.environ.get("VERIFY_HUB") and (tid := owner(card)):
        usable(repo, tid, hub_write=True, working=card.get("status") == "working")


def deliver(repo: str, s: dict, text: str) -> None:
    """A board message or pick answer straight to the owning thread, marked
    sent so no notify-claim takes it."""
    tid = owner(s)
    usable(repo, tid, hub_write=bool(os.environ.get("VERIFY_HUB")), working=s.get("status") == "working")
    send(tid, text)
    s["notify"], s["notify_kind"], s["notify_sent_at"] = "sent", "message", time.time()
    s.pop("notify_text", None)


def feedback(repo: str, s: dict, text: str | None) -> None:
    """Needs changes on a T3 card: to its thread; when T3 lost the thread
    (archived, deleted), a new thread in the worktree takes the slice with
    the feedback as its first message. A user-stopped thread gets nothing."""
    sid = s["id"]
    if s.get("status") != "ready" or s.get("merged"):
        V.die(f"{sid} is no longer ready for review")
    tid = owner(s)
    where = f" in {s['worktree']}" if s.get("worktree") else ""
    request = f"I asked for changes to {sid} on the verify board" + (f": {text}" if text else ".")
    st = status(tid, load(repo)["threads"].get(tid))
    if st["status"] not in ("archived", "missing"):
        usable(repo, tid)
        send(tid, f"{request}\n\nMake the changes{where}, commit, and post the slice again with "
                  f"`verify submit {sid}` and the same final check for review.")
        return
    wt = s.get("worktree")
    if not wt or not os.path.isdir(wt):
        V.die(f"{sid}: its T3 thread is gone and so is its worktree. Nothing was sent.")
    prompt = (f"{request}\n\nThe agent that built this slice is gone, so you take it over. You are in its "
              f"worktree, {wt}. Make the changes, commit on its branch, and post it again with "
              f"`verify submit {sid}` for review (that makes you its owner).\n\n{rules(repo, sid)}")
    s["t3"] = launch(repo, Path(wt), s.get("title") or sid, prompt, role="slice", slice=sid)


def approval(repo: str, board: dict, s: dict, lander: dict | None = None) -> None:
    """An approval with no local lander, or one the lander handed back, to
    the owning thread; the card shows it handed. Under the board lock."""
    tid = owner(s)
    usable(repo, tid)
    sid = s["id"]
    into = V.main_branch(board["integration"].get("path")) or "the integration branch"
    how = {"pr": " through a pull request", "merge": " by direct merge"}.get(s.get("notify_land"), "")
    note = f"\nApproval note: {s['notify_text']}" if s.get("notify_text") else ""
    report = (f"\n\nThe lander could not finish it ({lander.get('reason') or lander.get('status')}). "
              f"Its report:\n{json.dumps(lander)[:3000]}") if lander else ""
    send(tid, f"I approved {sid} on the verify board.{note}{report}\n\nLand branch {s['branch']} into {into}{how}, "
              f"push, and record the merge with `verify merged {sid}`. The board already shows it as approved.")
    s["notify"], s["notify_sent_at"] = "sent", time.time()
    s["landing"] = {"state": "handed", "at": int(s["notify_sent_at"]), **({"lander": lander} if lander else {})}


def user_stop(p: str) -> dict:
    """`verify t3 stop t3:<id>`: the user's stop. Interrupts its turn and
    marks it stopped, so nothing automatic sends to it."""
    tid = thread_of(p)
    found = locate(tid)
    if not found:
        V.die(f"{p} is no verify thread")
    set_stopped(found[0], tid, True)
    try:
        threads().stop(tid)
    except threads().T3Error as e:
        V.die(f"marked {p} stopped, but T3 did not interrupt it: {e}")
    return {"ok": True, "repo": found[0], "pane": pane(tid), "threadId": tid, "stopped": True}


# --- starting threads -------------------------------------------------------


def selection(provider: str | None, model: str | None) -> tuple[str, str | None]:
    """The caller's --provider (with its --model, else that provider's
    favourite model), else T3_VERIFY_PROVIDER and T3_VERIFY_MODEL, else Codex."""
    if provider:
        return provider, model
    return (os.environ.get("T3_VERIFY_PROVIDER") or DEFAULT_PROVIDER,
            model or os.environ.get("T3_VERIFY_MODEL") or None)


def launch(repo: str, cwd: Path, title: str, prompt: str, *, role: str, slice: str | None = None,
           provider: str | None = None, model: str | None = None, thinking: str | None = None,
           files: list[str] | None = None, by: str | None = None) -> str:
    provider, model = selection(provider, model)
    try:
        r = threads().launch(str(cwd), prompt, title=title, provider=provider, model=model,
                             options=threads().thinking_options(provider, thinking) or None, files=files or None)
    except threads().T3Error as e:
        V.die(f"T3 could not start the thread: {e}")
    tid = r["threadId"]
    with locked(repo) as reg:
        record(reg, tid, role=role, slice=slice, cwd=str(cwd), provider=provider, model=model, by=by)
    return tid


def rules(repo: str, sid: str) -> str:
    """How a T3 slice agent works with the board (its brief's end)."""
    out = [f"Never push the branch, open a PR or merge it: `{sid}` lands only after the user approves its card. "
           "Commit on the slice branch with git, only your slice's changes.",
           f"While iterating, after a commit run `verify checked {sid} --summary -- COMMAND` with the project's "
           "relevant tests or build (no pipe into tail or head; it prints failures, the log and the real exit code).",
           f"Post with one command: `verify submit {sid} --change \"...\" --test \"...\" -- COMMAND` with the "
           "project's full final tests or build as COMMAND, plus `--shot PATH` of the result or `--no-media REASON`. "
           "It skips a check that already passed on the commit; after a failure, fix it and rerun the same command "
           "(passed stages are kept). Run any other gate the task names with verify checked first. Report blockers "
           "with `verify status blocked --note \"...\"`.",
           "Stop only processes you started, by PID."]
    if shutil.which("slice-sync"):
        out.append("Other slices run at the same time: before editing shared modules and before posting, run "
                   "`slice-sync overlap` and agree overlapping lines with that slice.")
    decisions = V.notes_section(repo, "Decisions")
    if decisions:
        out += [f"Project rules ({V.notes_path(repo)}); ignore model or provider choices there:", decisions]
    return "\n".join(out)


def unique_slice(board: dict, repo: str, title: str) -> str:
    base = (V.slug(title) or "slice")[:40].strip("-") or "slice"
    taken = {s["id"] for s in board["slices"]}
    sid, n = base, 2
    while sid in taken or (V.WORKTREES / repo / sid).exists():
        sid, n = f"{base}-{n}", n + 1
    return sid


def spawn(args, repo: str, checkout: Path, title: str, prompt: str, files: list[str]) -> None:
    """`spawn` in t3 mode: always a slice (T3 agents have no slice_start),
    named by --slice or after the title. The card goes up at once; a
    detached `spawn-run` makes the worktree and starts its thread, whose
    pane the overlay then shows. The same request again within
    SPAWN_DEDUP_S is the same spawn."""
    key = hashlib.sha1(json.dumps([repo, args.slice, title, prompt, files]).encode()).hexdigest()[:16]
    with launching(repo):
        now = time.time()
        reg = load(repo)
        seen = reg["spawns"].get(key)
        if seen and now - seen["at"] < SPAWN_DEDUP_S:
            tid = next((t for t, e in reg["threads"].items() if e.get("slice") == seen["slice"]), None)
            print(json.dumps({"ok": True, "id": seen["slice"], "slice": seen["slice"], "pane": tid and pane(tid),
                              "duplicate": True}) if args.json else f"already spawned {seen['slice']}")
            return
        if not args.slice:
            args.slice = unique_slice(V.load(repo) or {"slices": []}, repo, title)
        # spawn-run is a t3-mode command of its own, never a command of the thread that asked.
        if HUB is not None:
            os.environ["VERIFY_T3_BY"] = HUB[1]
        os.environ["VERIFY_BACKEND"] = "t3"
        for k in ("T3CODE_THREAD_ID", "VERIFY_HUB", "VERIFY_HUB_NAME", "VERIFY_HUB_SIDE"):
            os.environ.pop(k, None)
        V.spawn_slice(args, repo, checkout, title, prompt, files)
        with locked(repo) as reg:
            reg["spawns"] = {k: v for k, v in reg["spawns"].items() if now - v.get("at", 0) < SPAWN_KEEP_S}
            reg["spawns"][key] = {"slice": args.slice, "at": int(now)}


def spawn_run(repo: str, sid: str, args, wt: Path, report: dict, prompt: str) -> None:
    """spawn-run's end in t3 mode: start the slice's thread in its worktree,
    unless one already owns it, and make it the card's owner."""
    files = list(args.file or [])
    brief = [prompt] if prompt else []
    brief.append(f"(Started from the verify board for {repo}.)")
    brief.append(f"Slice `{sid}` exists: its worktree is {wt} (your cwd) on branch {report.get('branch') or sid}. "
                 "Work only there.")
    brief += [line for line in (report.get("brief_header") or "").splitlines() if not line.startswith("Worktree: ")]
    brief.append(rules(repo, sid))
    title = (V.find(V.load(repo) or {"slices": []}, sid) or {}).get("title") or sid
    with launching(repo):
        card = V.find(V.load(repo) or {"slices": []}, sid) or {}
        if owner(card) or any(e.get("slice") == sid and e.get("role") == "slice" for e in load(repo)["threads"].values()):
            print(f"slice {sid}: a T3 thread owns it already", flush=True)
            return
        try:
            tid = launch(repo, wt, title, "\n\n".join(brief), role="slice", slice=sid, provider=args.provider,
                         model=args.model, thinking=args.thinking, files=files, by=os.environ.get("VERIFY_T3_BY"))
        except SystemExit:
            with V.locked(repo, wt) as board:
                if s := V.find(board, sid):
                    V.transition(s, "failed", "its T3 thread failed to start (see _media/spawn-logs)")
            raise
        finally:
            if args.brief:
                Path(args.brief).unlink(missing_ok=True)
        with V.locked(repo, wt) as board:
            if s := V.find(board, sid):
                s["t3"] = tid
                s.pop("session", None)
    print(f"slice {sid}: T3 thread {tid}", flush=True)


def hub_prompt(repo: str, checkout: Path, side: bool) -> str:
    try:
        base = HUB_PROMPT.read_text().strip()
    except OSError:
        base = ("You orchestrate one project's verify board (`R` below: the repository named after this). Read it "
                "with `verify --repo R hub-digest`, start work with `verify --repo R spawn --slice NAME -- PROMPT`, "
                "message a slice's agent with `verify --repo R msg SLICE TEXT`. Only the user reviews Ready cards.")
    who = "a second orchestrator" if side else "the orchestrator"
    return (f"{base}\n\nYou are {who} for {repo} ({V.game_name(repo)}); its main checkout is {checkout} (never edit "
            f"there). Run `verify --repo {repo} hub-digest` now, act on what needs you, then wait for board notices.")


def hub(args, repo: str, checkout: Path) -> dict:
    """`hub --dock` (the board's Orchestrator: the live T3 hub, else a new
    one; the user's dock lifts their stop), `--follow` (only report one),
    `--restart` (a new hub thread; the old one is interrupted and retired)
    and `--side --dock` (another second orchestrator each call)."""
    side = bool(args.side) and not args.restart
    with launching(repo):
        reg = load(repo)
        old = (reg.get("hub") or {}).get("threadId")
        if not args.restart and not side and old:
            st = status(old, None)
            if st["status"] not in ("archived", "missing"):
                if reg["hub"].get("stopped") and not args.follow:
                    set_stopped(repo, old, False)
                return {"ok": True, "docked": True, "repo": repo, "pane": pane(old), "threadId": old}
        if args.follow:
            return {"ok": True, "docked": False, "repo": repo}
        if args.restart and old:
            with locked(repo) as r:
                record(r, old, role="hub-retired", stopped=True, stopped_at=int(time.time()))
            with contextlib.suppress(threads().T3Error):
                threads().stop(old)
        name = V.game_name(repo)
        tid = launch(repo, checkout, f"Orchestrator{' 2' if side else ''} · {name}", hub_prompt(repo, checkout, side),
                     role="hub-side" if side else "hub")
        if not side:
            e = load(repo)["threads"][tid]
            with locked(repo) as r:
                r["hub"] = {"threadId": tid, "pane": pane(tid), "cwd": str(checkout), "provider": e.get("provider"),
                            "model": e.get("model"), "started_at": e["started_at"], "stopped": False,
                            "stopped_at": None}
    return {"ok": True, "docked": True, "repo": repo, "pane": pane(tid), "threadId": tid}


def digest_lines(repo: str) -> list[str]:
    """hub-digest's T3 lines: each T3 owner's live state."""
    view = overlay(repo)["repos"].get(repo)
    if not view:
        return []
    out = ["T3 agents (their threads' state):"] if view["slices"] else []
    for sid, v in sorted(view["slices"].items()):
        extra = " (user stopped it: leave it)" if v["status"] == "stopped" else f": {v['error']}" if v["error"] else ""
        out.append(f"  {sid}: thread {v['status']}{extra}")
    return out


def digest_hint(repo: str) -> str:
    return (f"T3: start work with `verify --repo {repo} spawn --slice NAME -- PROMPT` (Codex unless the user names "
            f"--provider, --model or --thinking); message a slice's agent with `verify --repo {repo} msg SLICE TEXT`. "
            "Never message a thread the user stopped.")


def cmd(args) -> None:
    """`verify t3 overlay|state|stop`."""
    if args.t3_cmd == "overlay":
        print(json.dumps(overlay(args.repo), separators=(",", ":")))
    elif args.t3_cmd == "state":
        repo, _ = V.ctx(args)
        print(json.dumps(load(repo), indent=1))
    else:
        r = user_stop(args.pane)
        print(json.dumps(r) if args.json else f"stopped {r['pane']}")
