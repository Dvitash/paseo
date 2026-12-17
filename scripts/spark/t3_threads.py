"""T3 Code thread adapter for verify: launch, read, message and stop T3 threads.

Talks to the T3 Code server running for this user (T3CODE_HOME, else ~/.t3):
- `t3 thread send` from the installed t3 CLI (VERIFY_T3, else ~/.local/bin/t3);
- t3_mcp_call.mts beside this file for tools that CLI has no command for (launch into an
  existing worktree, read, stop). It signs in exactly as `t3 thread` does and runs on Node
  (VERIFY_T3_NODE, else `node`) with T3's source checkout (T3CODE_SRC, else ~/Projects/t3code).

Threads start at their project's default runtime mode; nothing here raises a thread's mode.
Every failure raises T3Error with a stable `code`.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
from pathlib import Path

HELPER = Path(__file__).resolve().with_name("t3_mcp_call.mts")
PANE_PREFIX = "t3:"
# T3 thread ids are UUIDs, optionally prefixed by their source (`mcp:<uuid>`).
_THREAD_ID = re.compile(r"[A-Za-z0-9][A-Za-z0-9._:-]{0,199}")
# Codex and Claude name their reasoning option differently.
THINKING_OPTION = {"codex": "reasoningEffort", "claudeAgent": "effort"}
_GRACE = 15


class T3Error(Exception):
    def __init__(self, code: str, message: str):
        super().__init__(message)
        self.code = code


def is_thread_id(value: object) -> bool:
    return isinstance(value, str) and _THREAD_ID.fullmatch(value) is not None


def _thread_id(value: object) -> str:
    if not is_thread_id(value):
        raise T3Error("invalid_id", f"{value!r} is not a T3 thread id.")
    return value  # type: ignore[return-value]


def pane(thread_id: str) -> str:
    return PANE_PREFIX + _thread_id(thread_id)


def thread_of(value: object) -> str | None:
    """The thread id of a `t3:<threadId>` pane, else None."""
    if not isinstance(value, str) or not value.startswith(PANE_PREFIX):
        return None
    rest = value[len(PANE_PREFIX):]
    return rest if is_thread_id(rest) else None


def thinking_options(provider: str | None, thinking: str | None) -> dict[str, str]:
    """Model options for a thinking level ("" or None: the model's default)."""
    option = THINKING_OPTION.get(provider or "")
    return {option: thinking} if option and thinking else {}


def _executable(env: str, default: str) -> str:
    path = os.environ.get(env) or default
    found = shutil.which(path)
    if found is None:
        raise T3Error("cli_missing", f"{path} not found (set {env}).")
    return found


def _run(argv: list[str], stdin: str, timeout: float) -> subprocess.CompletedProcess[str]:
    env = dict(os.environ)
    env.setdefault("T3CODE_SRC", str(Path.home() / "Projects" / "t3code"))
    try:
        return subprocess.run(
            argv, input=stdin, capture_output=True, text=True, timeout=timeout, env=env
        )
    except subprocess.TimeoutExpired as error:
        raise T3Error("timeout", f"{Path(argv[0]).name} took longer than {timeout:g}s.") from error
    except OSError as error:
        raise T3Error("cli_missing", str(error)) from error


def call(
    tool: str,
    args: dict,
    *,
    cwd: str | None = None,
    files: list[str] | None = None,
    timeout: float = 60,
):
    """One T3 MCP tool call; returns its structured result."""
    request: dict = {"tool": tool, "args": args}
    if cwd is not None:
        request["cwd"] = cwd
    if files:
        request["files"] = files
    return _helper(request, tool, timeout)


def call_many(calls: list[tuple[str, dict]], *, timeout: float = 30) -> list:
    """Several T3 MCP tool calls in one helper run and one session. Returns each call's
    result or T3Error in order; a failure of the whole run raises T3Error."""
    if not calls:
        return []
    request = {"calls": [{"tool": tool, "args": args} for tool, args in calls]}
    results = _helper(request, f"{len(calls)} calls", timeout)
    if not isinstance(results, list) or len(results) != len(calls):
        raise T3Error("bad_output", "The helper returned the wrong number of results.")
    outcomes = []
    for (tool, _), reply in zip(calls, results):
        try:
            outcomes.append(_outcome(reply, tool))
        except T3Error as error:
            outcomes.append(error)
    return outcomes


def _helper(request: dict, label: str, timeout: float):
    request["timeoutMs"] = int(timeout * 1000)
    node = _executable("VERIFY_T3_NODE", "node")
    done = _run([node, str(HELPER)], json.dumps(request), timeout + _GRACE)
    lines = done.stdout.strip().splitlines()
    try:
        reply = json.loads(lines[-1])
    except (IndexError, json.JSONDecodeError):
        detail = (done.stderr.strip() or done.stdout.strip())[-500:]
        raise T3Error("bad_output", f"{label}: unreadable helper output: {detail}") from None
    return _outcome(reply, label)


def _outcome(reply, label: str):
    if not isinstance(reply, dict):
        raise T3Error("bad_output", f"{label}: unreadable helper output.")
    if reply.get("ok") is True:
        return reply.get("result")
    error = reply.get("error") or {}
    raise T3Error(str(error.get("code") or "error"), str(error.get("message") or f"{label} failed."))


def _model_selection(provider: str, model: str | None, options: dict | None, timeout: float) -> dict:
    if not model:
        # No model named: the provider's favorite, else the first it lists.
        capabilities = call("orchestrator_capabilities", {}, timeout=timeout)
        listed = next(
            (p for p in capabilities.get("providers", []) if p.get("providerInstanceId") == provider),
            None,
        )
        models = (listed or {}).get("models") or []
        if not models:
            constraint = "; ".join((listed or {}).get("constraints") or [])
            raise T3Error(
                "model_unavailable",
                f"T3 provider {provider} has no models." + (f" {constraint}" if constraint else ""),
            )
        model = next((m for m in models if m.get("favorite")), models[0])["id"]
    selection: dict = {"instanceId": provider, "model": model}
    if options:
        selection["options"] = [{"id": key, "value": value} for key, value in options.items()]
    return selection


def launch(
    cwd: str,
    prompt: str,
    *,
    title: str,
    provider: str | None = None,
    model: str | None = None,
    options: dict[str, str | bool] | None = None,
    files: list[str] | None = None,
    timeout: float = 120,
) -> dict:
    """Start a thread bound to `cwd`: its project's root or an existing git worktree of it.

    No provider: T3_VERIFY_PROVIDER, else the project's default model (options need a
    provider). No model for T3_VERIFY_PROVIDER's provider: T3_VERIFY_MODEL. Returns
    {threadId, projectId, runId, status, modelSelection}.
    """
    if not prompt.strip():
        raise T3Error("usage", "The prompt is empty.")
    if not title.strip():
        raise T3Error("usage", "The title is empty.")
    if not os.path.isdir(cwd):
        raise T3Error("usage", f"{cwd} is not a directory.")
    args: dict = {"title": title.strip(), "message": prompt}
    default_provider = os.environ.get("T3_VERIFY_PROVIDER") or None
    if not provider and not model:
        provider = default_provider
    if provider and not model and provider == default_provider:
        model = os.environ.get("T3_VERIFY_MODEL") or None
    if provider:
        args["modelSelection"] = _model_selection(provider, model, options, timeout)
    elif model or options:
        raise T3Error("usage", "A model or options need a provider.")
    result = call("t3_thread_launch", args, cwd=os.path.realpath(cwd), files=files, timeout=timeout)
    result.pop("link", None)
    return result


def read(thread_id: str, *, timeout: float = 30) -> dict | None:
    """The thread's state, or None when no such thread exists."""
    tid = _thread_id(thread_id)
    try:
        return _state(call("t3_thread_read", _read_args(tid), timeout=timeout))
    except T3Error as error:
        if error.code == "thread_not_found":
            return None
        raise


def read_many(thread_ids, *, timeout: float = 30) -> dict:
    """read() for many threads with one helper run: {threadId: state | None | T3Error}.
    One thread's failure, including an invalid id, never hides the others; a failure of
    the whole run (no server, timeout) becomes every thread's T3Error."""
    states: dict = {}
    valid = []
    for tid in dict.fromkeys(thread_ids):
        if is_thread_id(tid):
            valid.append(tid)
        else:
            states[tid] = T3Error("invalid_id", f"{tid!r} is not a T3 thread id.")
    try:
        outcomes = call_many([("t3_thread_read", _read_args(tid)) for tid in valid], timeout=timeout)
    except T3Error as error:
        outcomes = [error] * len(valid)
    for tid, outcome in zip(valid, outcomes):
        if isinstance(outcome, T3Error):
            states[tid] = None if outcome.code == "thread_not_found" else outcome
            continue
        try:
            states[tid] = _state(outcome)
        except (KeyError, TypeError):
            states[tid] = T3Error("bad_output", f"Unreadable state for thread {tid}.")
    return states


def _read_args(tid: str) -> dict:
    return {"threadId": tid, "limit": 1, "runLimit": 1}


def _state(page: dict) -> dict:
    thread = page["thread"]
    status = thread["status"]
    error = None
    if status in ("failed", "interrupted", "cancelled", "rolled_back"):
        error = f"Run {status}."
    return {
        "threadId": thread["threadId"],
        "projectId": thread["projectId"],
        "title": thread["title"],
        "status": status,
        "running": thread.get("activeRunId") is not None,
        "waiting": thread.get("pendingRequestCount", 0) > 0,
        "error": error,
        "cwd": thread.get("worktreePath"),
        "branch": thread.get("branch"),
        "provider": thread["providerInstanceId"],
        "model": thread["model"],
        "runtimeMode": thread.get("runtimeMode"),
        "archived": bool(thread.get("archived")),
        "latestRunId": thread.get("latestRunId"),
        "activeRunId": thread.get("activeRunId"),
        "updatedAt": thread.get("updatedAt"),
        "startedAt": next((run.get("startedAt") for run in page.get("recentRuns", [])
                            if run["runId"] == thread.get("activeRunId")), None),
        "said": next(((item.get("text") or "")[:600] for item in page.get("items", [])
                      if item.get("type") == "assistant_message"), None),
    }


def send(thread_id: str, text: str, *, timeout: float = 60) -> dict:
    """Queue a message as the thread's next turn, or answer its one pending question,
    with `t3 thread send`. Returns its JSON (`delivery`: started/queued/answered...)."""
    tid = _thread_id(thread_id)
    if not text.strip():
        raise T3Error("usage", "The message is empty.")
    t3 = _executable("VERIFY_T3", str(Path.home() / ".local" / "bin" / "t3"))
    done = _run([t3, "thread", "send", tid, "-", "--json"], text, timeout)
    if done.returncode != 0:
        detail = done.stderr.strip().splitlines()
        message = detail[-1] if detail else f"t3 thread send exited {done.returncode}."
        code = "thread_not_found" if "not found" in message.lower() else "send_failed"
        raise T3Error(code, message)
    try:
        return json.loads(done.stdout.strip().splitlines()[-1])
    except (IndexError, json.JSONDecodeError):
        raise T3Error("bad_output", f"t3 thread send printed: {done.stdout.strip()[-500:]}") from None


def stop(thread_id: str, *, timeout: float = 30) -> dict:
    """Stop the thread as its Stop button does; a no-op when idle.
    Returns {threadId, runId, status: interrupt_requested|no_active_run|...}."""
    tid = _thread_id(thread_id)
    return call("t3_thread_interrupt", {"threadId": tid, "stop": True}, timeout=timeout)
