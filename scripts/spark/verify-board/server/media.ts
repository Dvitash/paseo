import { createHash } from "node:crypto";
import { mkdir, readFile, realpath, stat } from "node:fs/promises";
import { extname, join } from "node:path";
import type { RpcInput } from "@getpaseo/plugin";
import type { mediaAudio, mediaImage } from "../shared/rpc";
import { HOME, run } from "./exec";
import { boardWatcher } from "./watch";

// Files pasted into a board composer: the app uploads them into the daemon's uploads directory.
const UPLOADS = join(process.env.PASEO_HOME ?? join(HOME, ".paseo"), "uploads");
// Only board media leaves the daemon: files a board points at, or under the worktrees, verify's
// cache (game icons, the watcher's own thumbnails) and pasted uploads.
const ROOTS = [join(HOME, "worktrees") + "/", join(HOME, ".cache", "verify") + "/", UPLOADS + "/"];
const CACHE = join(HOME, ".cache", "verify", "paseo-board");
// Larger files are re-encoded smaller before they travel (a phone on mobile data).
const LIMITS = { thumb: { bytes: 160_000, width: 480 }, full: { bytes: 1_500_000, width: 1920 } };
const IMAGE_MIME: Record<string, string> = {
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".webp": "image/webp",
  ".gif": "image/gif",
};
const AUDIO_MIME: Record<string, string> = { ".mp3": "audio/mpeg", ".wav": "audio/wav" };

export async function allowedPath(path: string): Promise<string> {
  const real = await realpath(path);
  if (!boardWatcher.references(path) && !ROOTS.some((root) => real.startsWith(root)))
    throw new Error(`Not board media: ${path}`);
  return real;
}

// A copy re-encoded by ffmpeg, cached by path, mtime and settings.
async function transcoded(path: string, ext: string, args: readonly string[]): Promise<Buffer> {
  const st = await stat(path);
  const key = createHash("sha1")
    .update(`${path}:${st.mtimeMs}:${args.join(" ")}`)
    .digest("hex")
    .slice(0, 20);
  const out = join(CACHE, `${key}${ext}`);
  try {
    return await readFile(out);
  } catch {
    await mkdir(CACHE, { recursive: true });
    const r = await run("ffmpeg", ["-nostdin", "-v", "error", "-y", "-i", path, ...args, out], {
      timeoutMs: 60_000,
    });
    if (r.code !== 0) throw new Error(r.stderr.trim() || "ffmpeg failed");
    return readFile(out);
  }
}

export async function readImage({ path, size }: RpcInput<typeof mediaImage>) {
  const real = await allowedPath(path);
  const mime = IMAGE_MIME[extname(real).toLowerCase()];
  if (!mime) throw new Error(`Not an image: ${path}`);
  const limit = LIMITS[size];
  if ((await stat(real)).size <= limit.bytes)
    return { mime, base64: (await readFile(real)).toString("base64") };
  const scaled = await transcoded(real, ".jpg", [
    "-frames:v",
    "1",
    "-vf",
    `scale='min(${limit.width},iw)':-2`,
    "-q:v",
    "4",
  ]);
  return { mime: "image/jpeg", base64: scaled.toString("base64") };
}

// Every client plays MP3 and WAV; anything else is made an MP3 first.
export async function readAudio({ path }: RpcInput<typeof mediaAudio>) {
  const real = await allowedPath(path);
  const mime = AUDIO_MIME[extname(real).toLowerCase()];
  if (mime) return { mime, base64: (await readFile(real)).toString("base64") };
  const mp3 = await transcoded(real, ".mp3", ["-vn", "-codec:a", "libmp3lame", "-q:a", "4"]);
  return { mime: "audio/mpeg", base64: mp3.toString("base64") };
}

// A pasted file path from a client, checked to be one the app uploaded.
export async function pastedFile(path: string): Promise<string> {
  const [real, root] = await Promise.all([realpath(path), realpath(UPLOADS)]);
  if (!real.startsWith(root + "/")) throw new Error(`Not a pasted file: ${path}`);
  return real;
}
