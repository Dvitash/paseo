#!/usr/bin/python3 -SE
"""The Herdr verify board's small pictures (card tiles, filmstrips, posters, chat images,
icons), many in one call: one JSON line per PATH, in order,

  {"path", "data": base64 WebP}   or   {"path", "error"}   or   {"path", "later": true}

Each is a WebP at most BOX px wide or high (the board draws them at most ~200 px wide at
scale 1.25), made once per file (path, mtime, size) in ~/.cache/verify/small-images. The board
watcher makes them ahead (`verify board-watch` calls small() for the pictures a published card
gained), so the board's first ask finds them made. Once BUDGET characters of data went out, the
rest answer {"later": true} and are asked again, which keeps an answer far under herdr's 8 MiB
exec output. The board asks for full pictures (zoom, hover) one at a time, not through this.
"""
import base64
import hashlib
import json
import os
import sys
import time

BOX = 256
QUALITY = 80
BUDGET = 3 << 20
CACHE = os.path.expanduser("~/.cache/verify/small-images")
CACHE_KEEP = 5000
PRUNE_S = 3600


def key(path: str, st: os.stat_result) -> str:
    return hashlib.sha1(f"{os.path.realpath(path)}:{st.st_mtime_ns}:{st.st_size}:{BOX}".encode()).hexdigest()[:20]


def _pil():
    try:
        from PIL import Image
    except ImportError:  # run with -S: Debian's Pillow is in dist-packages
        sys.path.append("/usr/lib/python3/dist-packages")
        from PIL import Image
    return Image


def small(path: str) -> str:
    """The small WebP of the picture at `path`, made now unless it was made for this file
    before. Raises OSError (no file) or ValueError (not a picture)."""
    st = os.stat(path)
    out = os.path.join(CACHE, key(path, st) + ".webp")
    if os.path.exists(out):
        return out
    Image = _pil()
    os.makedirs(CACHE, exist_ok=True)
    tmp = f"{out}.{os.getpid()}.tmp"
    try:
        with Image.open(path) as im:
            im.draft("RGB", (BOX, BOX))  # JPEG: decodes at a fraction of its size
            alpha = im.mode in ("RGBA", "LA", "PA") or (im.mode == "P" and "transparency" in im.info)
            im = im.convert("RGBA" if alpha else "RGB")
            im.thumbnail((BOX, BOX))
            im.save(tmp, "WEBP", quality=QUALITY, method=4)
        os.replace(tmp, out)
    except Image.UnidentifiedImageError as e:
        raise ValueError("not a picture") from e
    except OSError:
        raise
    except Exception as e:
        raise ValueError(f"not a picture ({type(e).__name__})") from e
    finally:
        if os.path.exists(tmp):
            os.unlink(tmp)
    prune()
    return out


def prune() -> None:
    """Keeps the newest CACHE_KEEP files, at most once per PRUNE_S."""
    stamp = os.path.join(CACHE, ".pruned")
    try:
        if time.time() - os.stat(stamp).st_mtime < PRUNE_S:
            return
    except OSError:
        pass
    try:
        with open(stamp, "w"):
            pass
        files = sorted((e for e in os.scandir(CACHE) if e.name.endswith(".webp")), key=lambda e: e.stat().st_mtime)
    except OSError:
        return
    for e in files[:-CACHE_KEEP]:
        try:
            os.unlink(e.path)
        except OSError:
            pass


def answer(paths: list[str], budget: int = BUDGET) -> list[dict]:
    out, used = [], 0
    for path in paths:
        if used >= budget:
            out.append({"path": path, "later": True})
            continue
        try:
            with open(small(path), "rb") as f:
                data = base64.b64encode(f.read()).decode()
        except OSError as e:
            out.append({"path": path, "error": e.strerror or str(e)})
            continue
        except ValueError as e:
            out.append({"path": path, "error": str(e)})
            continue
        used += len(data)
        out.append({"path": path, "data": data})
    return out


def main() -> None:
    paths = sys.argv[1:]
    if not paths or paths[0].startswith("-"):
        print("usage: small_images.py PATH...", file=sys.stderr)
        sys.exit(2)
    sys.stdout.write("".join(json.dumps(a, separators=(",", ":")) + "\n" for a in answer(paths)))


if __name__ == "__main__":
    main()
