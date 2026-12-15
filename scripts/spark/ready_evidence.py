"""Strip secrets from worker requests before recording them on the board."""

import re

_SECRET = re.compile(
    r"-----BEGIN [A-Z ]*PRIVATE KEY-----.*?(?:-----END [A-Z ]*PRIVATE KEY-----|\Z)"
    r"|_\|WARNING:-DO-NOT-SHARE\S+|\b(?:gh[pousr]_|github_pat_|sk-|xox[abprs]-|AKIA|AIza)[\w-]{16,}"
    r"|\beyJ[\w-]+\.[\w-]+\.[\w-]+|\bBearer\s+\S+"
    r'''|[\w.-]*(?:token|secret|password|api[_-]?key|cookie|credential|authorization|signature)[\w.-]*["']?\s*[:=]\s*(?:"[^"\n]*"|'[^'\n]*'|[^\s&,]+)''',
    re.I | re.S,
)
_ANSI = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]")


def scrub(text: str) -> str:
    return _SECRET.sub("[redacted]", _ANSI.sub("", text))
