"""Read a slice's brief, recent checks and committed changes for the Ready reviewer."""

from __future__ import annotations

import json
import re
import subprocess
from collections import deque
from datetime import datetime
from pathlib import Path


# Do not forward whole transcripts, commands with credentials, or untracked files.
_SECRET = re.compile(
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\Z)"
    r"|_\|WARNING:-DO-NOT-SHARE\S+|\b(?:gh[pousr]_|github_pat_|sk-|xox[abprs]-|AKIA|AIza)[\w-]{16,}"
    r"|\beyJ[\w-]+\.[\w-]+\.[\w-]+|\bBearer\s+\S+"
    r'''|[\w.-]*(?:token|secret|password|api[_-]?key|cookie|credential|authorization|signature)[\w.-]*["']?\s*[:=]\s*(?:"[^"\n]*"|'[^'\n]*'|[^\s&,]+)''',
    re.I | re.S,
)
_ANSI = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")
_SKIP = re.compile(r"(?:^|/)(?:\.env|\.agents/|_media/|node_modules/|dist/|target/|id_rsa|id_ed25519)"
                   r"|(?:secrets?|credentials?|\.lock|lock\.json|\.pem|\.key|\.p12|\.model\.json|\.rbxlx)", re.I)
_CHECK = re.compile(
    r"(?:^|[\s'\"`;&|])(?:lune (?:run )?(?:tools/check|tests/)|(?:studio|ree|rur|ror) |verify_capture\b|"
    r"(?:pytest|unittest|vitest|jest|stylua|selene|tsc|luau-lsp|eslint|pyright|ruff)\b|rojo build|"
    r"(?:bun|npm|pnpm|yarn|cargo|go|make|node|git) (?:run )?(?:--test|test|check|build|lint|typecheck|diff --check)\b)"
)
_RESULT = re.compile(r"pass(?:ed)?\b|fail(?:ed|ure|s)?\b|error|warning|\btests?\b|\bspecs?\b|\bOK\b|assertion|checks? green", re.I)
_ADMISSION = re.compile(r"\b(?:couldn't|didn't|unable to|not verified|untested|unverified|never saw|still failing|failed to|could not|did not)\b", re.I)
_REFUSAL = "verify: ready refused by review:"


def scrub(text: str) -> str:
    return _SECRET.sub("[redacted]", _ANSI.sub("", text))


def review_images(paths: list[str], folder: Path) -> list[str]:
    """Sample across the submission. Send only pixels, with private, predictable names."""
    if not paths:
        return []
    from PIL import Image, ImageOps

    if len(paths) > 6:
        paths = [paths[round(i * (len(paths) - 1) / 5)] for i in range(6)]
    images = []
    for i, path in enumerate(paths):
        with Image.open(path) as source:
            source.thumbnail((1440, 1440), Image.Resampling.LANCZOS)
            name = f"proof-{i + 1}.jpg"
            ImageOps.exif_transpose(source).convert("RGB").save(folder / name, quality=87)
            images.append("@" + name)
    return images


def _text(blocks) -> str:
    if isinstance(blocks, str):
        return blocks
    return "\n".join(b.get("text", "") for b in blocks or [] if isinstance(b, dict) and b.get("type") == "text")


def _prompt(text: str) -> str:
    text = re.sub(r"<system-reminder>.*?</system-reminder>", "", text, flags=re.S).strip()
    if text.startswith(("<irc", "I approved this on the verify board", "Resume working")):
        return ""
    text = re.sub(r'^<file name="[^"]*">\s*', '', text)
    return text.split("(Started from the verify board")[0].split("</file>")[0].split(_REFUSAL)[0].strip()


def _transcript(path: Path, until: str | None) -> tuple[str, list[str], list[str]]:
    """Pair actual check results by call ID. An old failed attempt isn't a current failure."""
    cutoff = datetime.fromisoformat(until).timestamp() if until else None
    brief = ""
    corrections = deque(maxlen=5)
    runs = deque(maxlen=6)
    admissions = deque(maxlen=3)
    pending = {}
    with path.open(errors="replace") as f:
        for line in f:
            if '"message"' not in line[:128]:
                continue
            try:
                entry = json.loads(line)
            except ValueError:  # an append may still be in progress
                continue
            msg = entry.get("message")
            if entry.get("type") != "message" or not isinstance(msg, dict):
                continue
            if cutoff is not None and entry.get("timestamp") and datetime.fromisoformat(entry["timestamp"]).timestamp() > cutoff:
                break
            role, blocks = msg.get("role"), msg.get("content")
            if role == "user" and not msg.get("parentIrc") and msg.get("attribution") in (None, "user"):
                text = _prompt(_text(blocks))
                if text and not brief:
                    brief = text[:5000]
                elif text:
                    corrections.append(text[:750])
            elif role == "assistant" and isinstance(blocks, list):
                for b in blocks:
                    if b.get("type") == "text":
                        for sentence in re.split(r"(?<=[.!?])\s+|\n", b.get("text", "").split(_REFUSAL)[0]):
                            if _ADMISSION.search(sentence):
                                admissions.append(sentence[:300])
                    if b.get("type") != "toolCall":
                        continue
                    name = b.get("name")
                    if name in ("edit", "write", "ast_edit", "task"):
                        runs.clear()
                        admissions.clear()
                    if name not in ("bash", "eval", "verify_capture"):
                        continue
                    args = b.get("arguments") or {}
                    command = args.get("command") or args.get("code") or name
                    match = _CHECK.search(command)
                    if match and b.get("id") and "--help" not in command and "verify ready" not in command:
                        pending[b["id"]] = command[match.start():].strip().splitlines()[0][:140]
            elif role == "toolResult" and (cmd := pending.pop(msg.get("toolCallId"), None)):
                output = _text(blocks)
                if _REFUSAL in output or "board: not posted:" in output:
                    continue
                summary = [line[:200] for line in output.splitlines() if _RESULT.search(line)][-4:]
                if summary:
                    runs.append(f"{cmd}: " + "\n".join(summary))
    proof = list(runs)
    proof.extend(f"Worker: {text}" for text in admissions)
    return brief, list(corrections), proof


def _diff(wt: Path, base: str, tip: str) -> str:
    """Only committed paths, never an unrelated checkout or an untracked file."""
    if not all(re.fullmatch(r"[0-9a-f]{7,64}", rev) for rev in (base, tip)):
        return ""
    cmd = ["git", "--literal-pathspecs", "-C", str(wt), "diff", "--no-renames", "--no-ext-diff", "--no-textconv"]
    stat = subprocess.run([*cmd, "--numstat", "-z", base, tip], capture_output=True, timeout=5, check=True)
    names, summary = [], []
    for row in stat.stdout.decode(errors="replace").split("\0"):
        if not row:
            continue
        added, removed, path = row.split("\t", 2)
        if _SKIP.search(path):
            continue
        summary.append(f"{path} +{added} -{removed}")
        if added.isdigit() and len(names) < 12:
            names.append(path)
    parts = summary[:50]
    if names:
        # Keep large generated files from crowding out changes in the other modules.
        for name in names:
            with subprocess.Popen([*cmd, "-U1", base, tip, "--", name], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as proc:
                excerpt = proc.stdout.read(3000)
                proc.stdout.close()
            parts.append(excerpt.decode(errors="replace"))
    return scrub("\n".join(parts))[:16000]


def evidence(card: dict, transcript: Path | None, worktree: Path | None, base: str | None) -> dict:
    brief, corrections, proof = "", [], []
    if transcript and transcript.is_file():
        brief, corrections, proof = _transcript(transcript, card.get("evidence_until"))
    if card.get("feedback") and card["feedback"] not in corrections:
        corrections.append(card["feedback"][:1000])
    request = _prompt(card.get("request") or brief) or card["title"]
    if corrections:
        request = request[:4500] + "\nLater user messages, newest last:\n" + "\n".join(corrections)[-3400:]
    diff = _diff(worktree, base, card["tip"]) if worktree and base and card.get("tip") else ""
    return {"request": scrub(request[:8000]), "proof": scrub("\n".join(proof))[-6000:], "diff": diff}
