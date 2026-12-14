/* oxlint-disable complexity, no-nested-ternary, typescript/no-explicit-any */
// The verify board's per-project orchestrator. `verify hub --repo R` starts
// omp with this extension, hub-prompt.md and VERIFY_HUB=R; without that
// variable the extension does nothing.
// - Before each prompt it adds a fresh `verify hub-digest` of the board to the
//   context (hidden from the transcript), so the model always sees the board
//   as it is now.
// - A watcher posts one note per batch of board changes: a slice ready,
//   blocked, failed, asking the user a question, approved, landed, stopped
//   landing, stalled, stopped (its agent ended its turn without posting),
//   stuck (approved, not in main) or failing to merge main, and a board spawn
//   that became a slice. A batch with a slice that needs someone, or one that
//   landed (work may wait on it), starts a turn, so the orchestrator acts on
//   it without being asked. The first read raises every card already waiting
//   ("Waiting when I started"), and a card that needs the orchestrator and
//   that it has not acted on since the note is raised again every REMIND_MS
//   (hub-watch.ts decides all of it).
// - Tools let it read the board and slices and act through the `verify` CLI
//   next to this file: message a slice agent, send feedback, answer a pick
//   the user chose, spawn a slice, approve (which lands), drop, run quick
//   actions, reopen a closed session.
// Main session only: subagents it starts get none of this.
// @ts-nocheck

import { execFile } from "node:child_process";
import { existsSync, readFileSync, realpathSync, statSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { HubBrief, requestBrief } from "./hub-brief.ts";
import {
  ACTS,
  type Change,
  Watch,
  ago,
  hasOpenAsks,
  pruneBatch,
  scoped,
  seedActs,
  snapshot,
} from "./hub-watch.ts";

const REPO = process.env.VERIFY_HUB;
// The game's name (`verify hub` sets it), for the session's name.
const NAME = process.env.VERIFY_HUB_NAME || REPO;
// A second orchestrator for the game (`verify hub --side`): the same tools,
// and a watcher that raises only the slices it spawned.
const SIDE = process.env.VERIFY_HUB_SIDE === "1";
const SIDE_NOTE =
  "You are a SECOND orchestrator for this game, opened so the user can talk to you while the main orchestrator is busy. " +
  "The main orchestrator owns the board and watches every slice it or the user started; you hear only about the slices you spawn " +
  '(marked "yours" below). Before spawning, check the board below so you never duplicate a slice already in flight, and leave ' +
  "the other slices to the main orchestrator unless the user asks you about them.";

// This session's file as verify records it (`spawn --by`, `hub-digest --me`):
// omp writes it only with the first reply, so its folder is resolved instead.
function sessionPath(ctx): string | undefined {
  const f = ctx?.sessionManager?.getSessionFile?.();
  if (!f) return undefined;
  try {
    return path.join(realpathSync(path.dirname(f)), path.basename(f));
  } catch {
    return path.resolve(f);
  }
}

// `hub-digest`, with this side orchestrator's session so its cards read as its own.
function digestArgs(ctx): string[] {
  const me = SIDE ? sessionPath(ctx) : undefined;
  return ["hub-digest", "--repo", REPO, ...(me ? ["--me", me] : [])];
}
// The dev or live checkout this file sits in: its own spark/verify, so the
// hub always speaks the CLI version it was written against.
const VERIFY = path.join(path.dirname(realpathSync(fileURLToPath(import.meta.url))), "verify");
// This orchestrator's own tab, forwarded as --pane: Tern's pane number, else
// its Paseo agent id, else the Herdr terminal address (`hc run` sets HC_TERMINAL_ID).
const PANE =
  process.env.TERN_PANE ||
  process.env.PASEO_AGENT_ID ||
  process.env.HC_TERMINAL_ID ||
  process.env.HC_TERMINAL ||
  process.env.HERDR_TERMINAL;
// TERN_WORKTREES, else ~/worktrees, or ~/Worktrees when only that exists (as verify does).
const WORKTREES =
  process.env.TERN_WORKTREES ||
  (!existsSync(path.join(os.homedir(), "worktrees")) &&
  existsSync(path.join(os.homedir(), "Worktrees"))
    ? path.join(os.homedir(), "Worktrees")
    : path.join(os.homedir(), "worktrees"));

const POLL_MS = 3_000;
// Staleness and git-detected landings change nothing on disk the watcher
// stats, so the board is read in full this often regardless.
const RECHECK_MS = 60_000;
// Changes collect until none has arrived for this long, then go out as one note.
const BATCH_MS = 5_000;

interface Run {
  ok: boolean;
  out: string;
  err: string;
}

function run(args: string[], timeout = 30_000): Promise<Run> {
  const { promise, resolve } = Promise.withResolvers<Run>();
  execFile(VERIFY, args, { timeout, maxBuffer: 64 * 1024 * 1024 }, (err, stdout, stderr) =>
    resolve({ ok: !err, out: String(stdout ?? ""), err: String(stderr || err?.message || "") }),
  );
  return promise;
}

async function verify(args: string[], timeout?: number): Promise<string> {
  const r = await run(args, timeout);
  if (!r.ok) throw new Error(`verify ${args[0]} failed: ${r.err.trim() || "no output"}`);
  return r.out;
}

async function boardView(): Promise<any | undefined> {
  const r = await run(["board", "--json", "--repo", REPO]);
  if (!r.ok) return undefined;
  try {
    return JSON.parse(r.out).boards?.find((b) => b.repo === REPO);
  } catch {
    return undefined;
  }
}

function text(t: string, details?: unknown) {
  return { content: [{ type: "text", text: t }], details };
}

// hub_slice's git snapshot of a slice worktree: every git call shares this
// budget, and a slow or failed one only leaves its part out.
const GIT_SUMMARY_MS = 2_000;

interface Git {
  code: number | null;
  out: string;
}

// One git call in `cwd`: its exit code (null when it could not run or timed out) and stdout.
function git(cwd: string, args: string[], timeout: number): Promise<Git> {
  const { promise, resolve } = Promise.withResolvers<Git>();
  if (timeout <= 0) {
    resolve({ code: null, out: "" });
    return promise;
  }
  execFile("git", ["-C", cwd, ...args], { timeout, maxBuffer: 8 * 1024 * 1024 }, (err, stdout) => {
    const code = !err ? 0 : typeof err.code === "number" && !err.killed ? err.code : null;
    resolve({ code, out: String(stdout ?? "") });
  });
  return promise;
}

export interface GitSummary {
  base: string;
  ahead_of_base?: number;
  behind_base?: number;
  dirty_count?: number;
  diff_stat?: { files: number; added: number; deleted: number; paths: string[] };
  recent_commits?: string[];
  merge_conflict_with_base?: boolean;
  conflict_paths?: string[];
}

// merge-tree results by worktree, base and head commit: the same pair of
// commits always merges the same way, so a repeated hub_slice is instant.
const mergeCache = new Map<string, { conflict: boolean; paths: string[] }>();

// A compact git snapshot of a slice's worktree against its base branch
// (origin/<base> when the repository has it, else <base>), for hub_slice.
// Best effort within GIT_SUMMARY_MS; undefined when nothing could be read.
export async function sliceGitSummary(
  worktree: string,
  baseBranch?: string,
): Promise<GitSummary | undefined> {
  if (!worktree || !existsSync(worktree)) return undefined;
  const deadline = Date.now() + GIT_SUMMARY_MS;
  const left = () => deadline - Date.now();
  const [originHead, head, status] = await Promise.all([
    baseBranch
      ? Promise.resolve(undefined)
      : git(worktree, ["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"], left()),
    git(worktree, ["rev-parse", "--verify", "-q", "HEAD"], left()),
    git(worktree, ["status", "--porcelain"], left()),
  ]);
  const branch =
    baseBranch ||
    (originHead?.code === 0 && originHead.out.trim().replace(/^origin\//, "")) ||
    "main";
  const [origin, local] = await Promise.all([
    git(
      worktree,
      ["rev-parse", "--verify", "-q", `refs/remotes/origin/${branch}^{commit}`],
      left(),
    ),
    git(worktree, ["rev-parse", "--verify", "-q", `refs/heads/${branch}^{commit}`], left()),
  ]);
  const base = origin.code === 0 ? `origin/${branch}` : branch;
  const baseSha = (origin.code === 0 ? origin.out : local.code === 0 ? local.out : "").trim();
  const headSha = head.code === 0 ? head.out.trim() : "";
  const out: GitSummary = { base };
  if (status.code === 0) out.dirty_count = status.out.split("\n").filter((l) => l.trim()).length;
  if (!baseSha || !headSha) return out.dirty_count === undefined ? undefined : out;
  const key = `${worktree}\0${baseSha}\0${headSha}`;
  const [counts, numstat, log, merge] = await Promise.all([
    git(worktree, ["rev-list", "--left-right", "--count", `${baseSha}...${headSha}`], left()),
    git(worktree, ["diff", "--numstat", "--no-renames", `${baseSha}...${headSha}`], left()),
    git(worktree, ["log", "--oneline", "--no-decorate", "-5", `${baseSha}..${headSha}`], left()),
    mergeCache.has(key)
      ? Promise.resolve(undefined)
      : git(
          worktree,
          ["merge-tree", "--write-tree", "--name-only", "--no-messages", baseSha, headSha],
          left(),
        ),
  ]);
  const [behind, ahead] = counts.code === 0 ? counts.out.trim().split(/\s+/).map(Number) : [];
  if (Number.isInteger(ahead) && Number.isInteger(behind))
    Object.assign(out, { ahead_of_base: ahead, behind_base: behind });
  if (numstat.code === 0) {
    const rows = numstat.out
      .split("\n")
      .filter(Boolean)
      .map((r) => r.split("\t"));
    const stat = {
      files: rows.length,
      added: 0,
      deleted: 0,
      paths: rows.slice(0, 10).map((r) => r.slice(2).join("\t")),
    };
    // Binary files count "-" lines, which add nothing.
    for (const r of rows) {
      stat.added += Number(r[0]) || 0;
      stat.deleted += Number(r[1]) || 0;
    }
    out.diff_stat = stat;
  }
  if (log.code === 0) out.recent_commits = log.out.split("\n").filter(Boolean);
  // merge-tree exits 0 for a clean merge and 1 for conflicts, listing the
  // conflicted paths after the tree id; anything else (an old git) is unknown.
  if (merge && (merge.code === 0 || merge.code === 1)) {
    const paths =
      merge.code === 1
        ? [
            ...new Set(
              merge.out
                .split("\n")
                .slice(1)
                .map((l) => l.trim())
                .filter(Boolean),
            ),
          ]
        : [];
    mergeCache.set(key, { conflict: merge.code === 1, paths });
  }
  const cached = mergeCache.get(key);
  if (cached) {
    out.merge_conflict_with_base = cached.conflict;
    if (cached.conflict) out.conflict_paths = cached.paths.slice(0, 10);
  }
  return out;
}

// sliceGitSummary as the `Git summary:` block that opens hub_slice's text.
export function gitSummaryText(g: GitSummary): string {
  const lines: string[] = [];
  const counts: string[] = [];
  if (g.ahead_of_base !== undefined)
    counts.push(`${g.ahead_of_base} ahead, ${g.behind_base} behind`);
  if (g.dirty_count !== undefined)
    counts.push(`${g.dirty_count} uncommitted path${g.dirty_count === 1 ? "" : "s"}`);
  if (counts.length) lines.push(`- ${counts.join("; ")}`);
  const d = g.diff_stat;
  if (d)
    lines.push(
      `- diff: ${d.files} file${d.files === 1 ? "" : "s"}, +${d.added} -${d.deleted}${d.paths.length ? `: ${d.paths.join(", ")}${d.files > d.paths.length ? ", ..." : ""}` : ""}`,
    );
  if (g.recent_commits?.length)
    lines.push(`- commits (newest first): ${g.recent_commits.join(" | ")}`);
  if (g.merge_conflict_with_base !== undefined) {
    lines.push(
      g.merge_conflict_with_base
        ? `- merging ${g.base} CONFLICTS${g.conflict_paths?.length ? ` in ${g.conflict_paths.join(", ")}` : ""}`
        : `- merges cleanly with ${g.base}`,
    );
  }
  return `Git summary (against ${g.base}):\n${lines.join("\n") || "- nothing could be read"}\n\n`;
}

// Detect image MIME type from magic bytes; returns undefined for non-image or corrupt data.
export function detectImageMime(buf: Buffer): string | undefined {
  if (buf.length >= 8 && buf[0] === 0x89 && buf[1] === 0x50 && buf[2] === 0x4e && buf[3] === 0x47)
    return "image/png";
  if (buf.length >= 3 && buf[0] === 0xff && buf[1] === 0xd8 && buf[2] === 0xff) return "image/jpeg";
  if (
    buf.length >= 12 &&
    buf.subarray(0, 4).toString("ascii") === "RIFF" &&
    buf.subarray(8, 12).toString("ascii") === "WEBP"
  )
    return "image/webp";
  if (buf.length >= 6) {
    const h = buf.subarray(0, 6).toString("ascii");
    if (h === "GIF87a" || h === "GIF89a") return "image/gif";
  }
  return undefined;
}

export interface InlineImage {
  path: string;
  label: string;
  part: { type: "image"; data: string; mimeType: string };
}

const MAX_INLINE_IMAGES = 4;
const MAX_INLINE_IMAGE_BYTES = 4 * 1024 * 1024;

interface SliceMedia {
  pick?: { options?: { id?: string; image?: string; caption?: string }[] };
  shots?: { path?: string; name?: string; thumb?: string }[];
  videos?: { poster?: string; label?: string }[];
  live?: { images?: { path?: string; thumb?: string; label?: string }[] };
}

// Collect up to `maxImages` proof/pick images from a slice so `hub_slice` can
// attach them inline without forcing follow-up `read` round-trips.
export function collectSliceImages(
  s: SliceMedia | null | undefined,
  maxImages = MAX_INLINE_IMAGES,
  maxBytes = MAX_INLINE_IMAGE_BYTES,
): {
  attached: InlineImage[];
  omitted: string[];
} {
  interface Cand {
    path: string;
    fallback?: string;
    label: string;
  }
  const cands: Cand[] = [];
  const seen = new Set<string>();
  const push = (p: unknown, label: string, fallback?: unknown) => {
    const primary = typeof p === "string" && p.trim() ? p.trim() : undefined;
    const fb =
      typeof fallback === "string" && fallback.trim() && fallback.trim() !== primary
        ? fallback.trim()
        : undefined;
    const key = primary || fb;
    if (!key || seen.has(key)) return;
    seen.add(key);
    cands.push({ path: key, fallback: primary ? fb : undefined, label });
  };

  for (const o of s?.pick?.options ?? []) {
    if (o?.image) push(o.image, `pick:${o.id ?? "option"}${o.caption ? ` (${o.caption})` : ""}`);
  }
  for (const sh of s?.shots ?? []) {
    push(sh?.path, sh?.name || "shot", sh?.thumb);
  }
  for (const v of s?.videos ?? []) {
    if (v?.poster) push(v.poster, `video:${v.label || "poster"}`);
  }
  if (!cands.length) {
    for (const img of (s?.live?.images ?? []).slice(0, 2)) {
      push(img?.path, img?.label || "live", img?.thumb);
    }
  }

  const attached: InlineImage[] = [];
  const omitted: string[] = [];
  const tryRead = (
    filePath: string | undefined,
  ): { path: string; part: InlineImage["part"] } | undefined => {
    if (!filePath) return undefined;
    try {
      const st = statSync(filePath);
      if (!st.isFile() || st.size === 0 || st.size > maxBytes) return undefined;
      const buf = readFileSync(filePath);
      const mimeType = detectImageMime(buf);
      if (!mimeType) return undefined;
      return { path: filePath, part: { type: "image", data: buf.toString("base64"), mimeType } };
    } catch {
      return undefined;
    }
  };

  for (const c of cands) {
    if (attached.length >= maxImages) {
      omitted.push(`${c.path} (${c.label})`);
      continue;
    }
    const loaded = tryRead(c.path) ?? tryRead(c.fallback);
    if (loaded) attached.push({ path: loaded.path, label: c.label, part: loaded.part });
  }
  return { attached, omitted };
}

// Trim GUI-only bloat (`trace`, `actions`) and oversized chat history from
// `hub_slice`'s JSON payload while preserving every decision-relevant field.
export function slimSlicePayload(s: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = { ...s };
  delete out.trace;
  delete out.actions;
  if (Array.isArray(out.shots)) {
    out.shots = out.shots.map((sh: unknown) => {
      if (!sh || typeof sh !== "object") return sh;
      const rec = sh as Record<string, unknown>;
      if (!rec.path) return sh;
      const { thumb: _thumb, ...rest } = rec;
      return rest;
    });
  }
  if (out.live && typeof out.live === "object") {
    const live: Record<string, unknown> = { ...(out.live as Record<string, unknown>) };
    delete live.images;
    if (Array.isArray(live.chat)) {
      live.chat = live.chat.slice(-4).map((m: unknown) => {
        if (!m || typeof m !== "object") return m;
        const rec = m as Record<string, unknown>;
        const entry: Record<string, unknown> = { role: rec.role, ago: rec.ago };
        if (typeof rec.text === "string" && rec.text)
          entry.text = rec.text.length > 400 ? `${rec.text.slice(0, 399)}…` : rec.text;
        if (Array.isArray(rec.tools) && rec.tools.length) entry.tools = rec.tools.slice(-6);
        return entry;
      });
    }
    if (Array.isArray(live.steps)) live.steps = live.steps.slice(-8);
    out.live = live;
  }
  return out;
}

interface CachedSlice {
  boardStamp: string;
  status: string;
  liveFile?: string;
  liveMtime: number;
  at: number;
}

// Per-turn dedup cache for `hub_board` and `hub_slice`: avoids repeating
// unchanged reads within the same turn while always returning fresh data the
// moment a board file, slice transcript, or hub write changes state.
export class TurnCache {
  lastBoardStamp = "";
  slices = new Map<string, CachedSlice>();

  reset(boardStamp: string, digestOk: boolean) {
    this.lastBoardStamp = digestOk ? boardStamp : "";
    this.slices.clear();
  }

  boardUnchanged(curStamp: string): boolean {
    return this.lastBoardStamp !== "" && curStamp === this.lastBoardStamp;
  }

  markBoardRead(curStamp: string) {
    this.lastBoardStamp = curStamp;
  }

  getSlice(slice: string): CachedSlice | undefined {
    return this.slices.get(slice);
  }

  sliceUnchanged(
    slice: string,
    curStamp: string,
    liveMtime: number,
    now: number,
  ): CachedSlice | undefined {
    const c = this.slices.get(slice);
    if (!c || c.boardStamp !== curStamp) return undefined;
    if (c.liveFile && liveMtime !== c.liveMtime) return undefined;
    if (c.status === "working" && now - c.at > 20_000) return undefined;
    return c;
  }

  markSliceRead(
    slice: string,
    boardStamp: string,
    status: string,
    liveFile: string | undefined,
    liveMtime: number,
    at: number,
  ) {
    this.slices.set(slice, { boardStamp, status, liveFile, liveMtime, at });
  }

  invalidateSlice(slice: string) {
    this.lastBoardStamp = "";
    this.slices.delete(slice);
  }

  invalidateAll() {
    this.lastBoardStamp = "";
    this.slices.clear();
  }
}

export default function (pi) {
  if (!REPO) return;
  const z = pi.zod;
  const media = path.join(WORKTREES, REPO, "_media");
  const mtime = (f: string) => {
    try {
      return statSync(f).mtimeMs;
    } catch {
      return 0;
    }
  };
  const boardFile = path.join(media, "verify.json"),
    spawnsFile = path.join(media, "spawns.json"),
    syncFile = path.join(media, "sync.json");
  const notesFile = path.join(media, "notes.md");
  const stamp = (board = mtime(boardFile)) => `${board},${mtime(spawnsFile)},${mtime(syncFile)}`;
  const readSync = () => {
    try {
      const data = JSON.parse(readFileSync(syncFile, "utf8"));
      return data && typeof data === "object" ? data : undefined;
    } catch {
      return undefined;
    }
  };
  const readNotes = () => {
    try {
      return readFileSync(notesFile, "utf8");
    } catch {
      return undefined;
    }
  };
  const turnCache = new TurnCache();
  const brief = new HubBrief();
  const SLICE_WRITES: Record<string, true> = {
    hub_model: true,
    hub_message: true,
    hub_feedback: true,
    hub_approve: true,
    hub_pick: true,
    hub_drop: true,
    hub_resume: true,
  };

  pi.on("before_agent_start", async (event, ctx) => {
    if (ctx.agent?.kind !== "main" || event.reason === "revive") return;
    const before = stamp();
    const [r, matches] = await Promise.all([
      run(digestArgs(ctx)),
      brief.match(event.prompt, ctx.cwd ?? process.cwd()),
    ]);
    turnCache.reset(before, r.ok);
    const at = new Date().toTimeString().slice(0, 5);
    const body = r.ok
      ? r.out.trim()
      : `(the digest failed: ${r.err.trim() || "no output"}; hub_board retries it)`;
    return {
      message: {
        customType: "verify-hub-digest",
        content: `${SIDE ? `${SIDE_NOTE}\n\n` : ""}Verify board for ${REPO} as of ${at} (refreshed before every turn; earlier copies are stale):\n\n${requestBrief(matches, body)}${body}`,
        display: false,
        attribution: "agent",
      },
    };
  });

  pi.on("session_start", async (_event, ctx) => {
    if (ctx.agent?.kind !== "main") return;
    // The terminal title is the session's name, and omp would make one up
    // from the first request. Named after the game, the pane beside the
    // board says whose orchestrator it is.
    const title = SIDE ? `${NAME} · orchestrator 2` : `${NAME} · orchestrator`;
    if (pi.getSessionName() !== title) await pi.setSessionName(title);

    // The watcher's memory, seeded with the hub acts already in this session
    // (it continues the last one), so a restart reminds of nothing handled.
    const watch = new Watch();
    seedActs(watch, ctx.sessionManager?.getBranch?.() ?? []);
    // A hub act on a slice (ACTS) that succeeds ends the reminders for it,
    // and any write tool invalidates the per-turn read cache.
    const register = (def) =>
      pi.registerTool({
        ...def,
        async execute(id, params, ...rest) {
          const out = await def.execute(id, params, ...rest);
          if (ACTS[def.name] && typeof params?.slice === "string")
            watch.acted(params.slice, Date.now());
          if (SLICE_WRITES[def.name] && typeof params?.slice === "string")
            turnCache.invalidateSlice(params.slice);
          else if (def.name === "hub_spawn" || (def.name === "hub_action" && params?.action))
            turnCache.invalidateAll();
          return out;
        },
      });

    register({
      name: "hub_board",
      label: "Hub board",
      description: `The ${REPO} verify board right now: every open slice (status, agent activity, todo progress, feedback, checks, landing) and pending spawns. The same digest already arrives before each turn; only call this mid-turn after state changes.`,
      parameters: z.object({
        force: z
          .boolean()
          .optional()
          .describe("force a full digest even if unchanged since turn start"),
      }),
      loadMode: "essential",
      approval: "read",
      async execute(_id, params) {
        const cur = stamp();
        if (!params?.force && turnCache.boardUnchanged(cur)) {
          return text(
            "Board unchanged since this turn's digest (no card, spawn, or sync changed). Use the digest above.",
          );
        }
        const out = await verify(digestArgs(ctx));
        turnCache.markBoardRead(cur);
        return text(out);
      },
    });

    register({
      name: "hub_slice",
      label: "Hub slice",
      description:
        "One slice (or pending spawn) with git summary, trimmed board JSON, and up to 4 proof/pick images attached inline. Inspect the attached images directly instead of calling `read` on them; only `read` extra paths listed under additional images if needed.",
      parameters: z.object({
        slice: z.string().describe("slice id (or spawn id) as the digest shows it"),
        force: z
          .boolean()
          .optional()
          .describe("force a full reload even if already inspected unchanged this turn"),
      }),
      loadMode: "essential",
      approval: "read",
      async execute(_id, params) {
        const cur = stamp();
        const prev = turnCache.getSlice(params.slice);
        const prevLiveMtime = prev?.liveFile ? mtime(prev.liveFile) : 0;
        const now = Date.now();
        if (
          !params.force &&
          prev &&
          turnCache.sliceUnchanged(params.slice, cur, prevLiveMtime, now)
        ) {
          return text(
            `Unchanged: ${params.slice} was already inspected earlier in this turn (status: ${prev.status}, board and session unchanged). Use the earlier hub_slice output, or pass force: true.`,
            { slice: params.slice, cached: true },
          );
        }
        const view = await boardView();
        if (!view) throw new Error(`could not read the ${REPO} board`);
        const s =
          view.slices?.find((v) => v.id === params.slice) ??
          view.spawns?.find((v) => String(v.id) === params.slice);
        if (!s) {
          const ids = [
            ...(view.slices ?? []).map((v) => v.id),
            ...(view.spawns ?? []).map((v) => `${v.id} (spawn)`),
          ];
          throw new Error(
            `no slice ${params.slice} on the ${REPO} board; it has: ${ids.join(", ") || "nothing"}`,
          );
        }
        // Never fails the tool: a slice with no worktree, or git that errs, gets no block.
        const gitSummary = s.worktree
          ? await sliceGitSummary(s.worktree).catch(() => undefined)
          : undefined;
        const { attached, omitted } = collectSliceImages(s);
        const attachedSet = new Set(attached.map((a) => a.path));
        const picks = (s.pick?.options ?? [])
          .filter((o) => o.image)
          .map(
            (o) =>
              `- ${o.id}: ${o.image}${o.caption ? ` (${o.caption})` : ""}${attachedSet.has(o.image) ? " [attached inline]" : ""}`,
          );
        const extraLive = (s.live?.images ?? [])
          .filter((i) => i?.path && !attachedSet.has(i.path))
          .map((i) => `- ${i.path} (${i.label ?? "image"}, ${ago(i.ago)} ago)`);
        const head =
          (gitSummary ? gitSummaryText(gitSummary) : "") +
          (attached.length
            ? `Attached inline (${attached.length} image${attached.length === 1 ? "" : "s"} — inspect directly, no need to \`read\`):\n${attached.map((a) => `- ${a.label}: ${a.path}`).join("\n")}\n\n`
            : "") +
          (omitted.length
            ? `Additional card images (open with \`read\` only if needed):\n${omitted.map((o) => `- ${o}`).join("\n")}\n\n`
            : "") +
          (picks.length
            ? `Options the slice asks the user to pick from ("${s.pick.ask}"):\n${picks.join("\n")}\n\n`
            : "") +
          (extraLive.length
            ? `Other images the agent looked at, newest first:\n${extraLive.join("\n")}\n\n`
            : "");
        const slim = slimSlicePayload(s);
        const liveFile = typeof s.live?.file === "string" ? s.live.file : undefined;
        turnCache.markSliceRead(
          params.slice,
          cur,
          s.status ?? "spawn",
          liveFile,
          liveFile ? mtime(liveFile) : 0,
          Date.now(),
        );
        return {
          content: [
            { type: "text", text: head + JSON.stringify(slim, null, 1) },
            ...attached.map((a) => a.part),
          ],
          details: {
            slice: params.slice,
            git_summary: gitSummary,
            attached_images: attached.map((a) => a.path),
          },
        };
      },
    });

    register({
      name: "hub_message",
      label: "Hub message",
      description:
        "Send a message to a slice's agent without changing its status. Its owner session gets it within seconds (folded into a running turn, or starting one) and relays it to the slice's subagent when one builds it. Use to steer, unblock, answer, or ask for status. To ask a ready slice for changes (new variations, fixes, a different take), use hub_feedback instead, so its card goes back to In progress.",
      parameters: z.object({
        slice: z.string().describe("slice id"),
        text: z.string().describe("the message, written to the slice agent"),
      }),
      loadMode: "essential",
      approval: "write",
      async execute(_id, params) {
        // Positionals after `--`: a text starting with "-" is not an option.
        const out = await verify([
          "msg",
          "--repo",
          REPO,
          "--json",
          "--",
          params.slice,
          params.text,
        ]);
        return text(`Queued for ${params.slice}'s agent.\n${out.trim()}`);
      },
    });

    register({
      name: "hub_feedback",
      label: "Hub feedback",
      description:
        "Send changes back on a slice that is ready for checking: the card returns to working and its agent gets the text as the user's requested changes. For a working or blocked slice use hub_message instead.",
      parameters: z.object({
        slice: z.string().describe("slice id"),
        text: z.string().describe("what should change"),
      }),
      loadMode: "essential",
      approval: "write",
      async execute(_id, params) {
        const out = await verify([
          "feedback",
          "--notify",
          "--repo",
          REPO,
          "--",
          params.slice,
          params.text,
        ]);
        return text(out.trim() || `Sent ${params.slice} back with feedback.`);
      },
    });

    register({
      name: "hub_pick",
      label: "Hub pick",
      description:
        "Answer a slice's open question (status asking) exactly as the card's Send does: the card returns to working and its agent gets the answer. Only when the user told you the choice, or a Decision in the notes file covers it; otherwise leave it to the user on the card. Give at least one pick, or reject every option with a note.",
      parameters: z.object({
        slice: z.string().describe("slice id"),
        picks: z
          .array(z.string())
          .describe("option ids picked (one unless the question allows several)"),
        rejects: z.array(z.string()).optional().describe("option ids rejected"),
        note: z
          .string()
          .optional()
          .describe("the user's words with the answer; needed when every option is rejected"),
      }),
      loadMode: "essential",
      approval: "write",
      async execute(_id, params) {
        // `--flag=value` and positionals after `--`: a value starting with "-" is not an option.
        const args = [
          "pick-answer",
          "--repo",
          REPO,
          "--json",
          ...params.picks.map((p) => `--pick=${p}`),
          ...(params.rejects ?? []).map((r) => `--reject=${r}`),
        ];
        if (params.note) args.push(`--note=${params.note}`);
        args.push("--", params.slice);
        const out = await verify(args);
        return text(`Answered ${params.slice}'s question.\n${out.trim()}`);
      },
    });

    const selection = {
      provider: z
        .string()
        .trim()
        .min(1)
        .optional()
        .describe("Exact Paseo provider ID from hub_models"),
      model: z
        .string()
        .trim()
        .min(1)
        .optional()
        .describe("Exact model ID under that provider, including any prefix"),
      thinking: z
        .string()
        .trim()
        .min(1)
        .optional()
        .describe("Thinking or effort ID offered by this model"),
    };
    function selectionArgs(params) {
      return Object.keys(selection).flatMap((key) =>
        params[key] ? [`--${key}=${params[key]}`] : [],
      );
    }

    register({
      name: "hub_models",
      label: "Paseo models",
      description:
        "Read current Paseo providers, availability, models and each model's exact effort IDs. Optionally filter by provider.",
      parameters: z.object({ provider: selection.provider }),
      loadMode: "essential",
      approval: "read",
      async execute(_id, params) {
        return text(
          await verify(["hub-models", "--repo", REPO, ...selectionArgs(params)], 130_000),
        );
      },
    });

    register({
      name: "hub_model",
      label: "Slice model",
      description:
        "Give just the slice to inspect its live Paseo settings. Change model or effort in place. A prompt starts a turn in the same chat or queues behind running work. Switching providers requires a model and prompt. Recheck queued or mismatched results.",
      parameters: z.object({
        slice: z
          .string()
          .trim()
          .min(1)
          .describe("Exact slice ID from the board, without notes or title"),
        ...selection,
        prompt: z
          .string()
          .trim()
          .min(1)
          .optional()
          .describe("Continue after applying settings. Omit for a settings-only change."),
      }),
      loadMode: "essential",
      approval: "write",
      async execute(_id, params) {
        const args = ["hub-model", "--repo", REPO, ...selectionArgs(params)];
        if (params.prompt) args.push("--prompt=" + params.prompt);
        return text(await verify([...args, "--", params.slice], 130_000));
      },
    });

    register({
      name: "hub_spawn",
      label: "Hub spawn",
      description: `Let the slice router choose a model. Omit provider, model and thinking (or pass null) unless the user requests an override for this task. Use exact hub_models IDs, never placeholders. Give each build a focused \`slice\` name, goal, scope and acceptance criteria. The board creates its worktree and card and supplies paths, checks, tool schemas and project rules. Only omit \`slice\` for a question or work that needs no worktree: that agent runs in the ${REPO} integration checkout.`,
      parameters: z.object({
        prompt: z.string().describe("the full brief for the new slice agent"),
        title: z
          .string()
          .optional()
          .describe("short tab and card title (default: the prompt's first words)"),
        slice: z
          .string()
          .regex(/^[a-z0-9][a-z0-9_-]{0,47}$/)
          .optional()
          .describe("slice name to make first (lowercase, digits, - and _; not on the board yet)"),
        base: z
          .string()
          .optional()
          .describe(
            "(slice) ref to branch from, such as another slice's branch to stack on (default: the main branch)",
          ),
        studio: z
          .boolean()
          .optional()
          .describe(
            "(slice) the slice is expected to need Studio; no Studio starts before the agent, which claims one with `studio claim` when a check needs it (default: no)",
          ),
        ui: z.boolean().optional().describe("(slice) a UI slice: story previews, no Studio"),
        // Strict tool callers may have to supply every key, even for an unpinned spawn.
        provider: selection.provider.nullable(),
        model: selection.model.nullable(),
        thinking: selection.thinking.nullable(),
      }),
      loadMode: "essential",
      approval: "write",
      async execute(_id, params) {
        const args = ["spawn", "--repo", REPO, "--json"];
        const by = SIDE ? sessionPath(ctx) : undefined;
        if (by) args.push("--by", by);
        if (params.title) args.push("--title", params.title);
        if (PANE) args.push("--pane", PANE);
        args.push(...selectionArgs(params));
        if (params.slice) {
          args.push("--slice", params.slice);
          if (params.base) args.push("--base", params.base);
          if (params.studio) args.push("--studio");
          if (params.ui) args.push("--ui");
        }
        args.push("--", params.prompt);
        const out = await verify(args, 190_000);
        return text(
          `Spawned a slice agent in a new tab${params.slice ? `; slice ${params.slice} is being made there` : ""}.\n${out.trim()}`,
        );
      },
    });

    register({
      name: "hub_approve",
      label: "Hub approve",
      description:
        "Approve a ready slice exactly as the board's Approve button does: its owner session lands it (with every unmerged slice it stacks on) into the integration branch by the repo's land mode. Use it when the user asks you to approve, or when a standing instruction from the user covers this slice and you have checked it (hub_slice, its images and checks).",
      parameters: z.object({
        slice: z.string().describe("slice id"),
        note: z.string().optional().describe("optional note recorded with the approval"),
      }),
      loadMode: "essential",
      approval: "write",
      async execute(_id, params) {
        const args = ["approve", "--notify", "--repo", REPO, "--", params.slice];
        if (params.note) args.push(params.note);
        const out = await verify(args);
        return text(out.trim() || `Approved ${params.slice}; its owner session lands it.`);
      },
    });

    register({
      name: "hub_drop",
      label: "Hub drop",
      description:
        "Remove a slice card from the board (abandoned, superseded or duplicate work). Its branch and worktree stay; nothing lands.",
      parameters: z.object({ slice: z.string().describe("slice id") }),
      loadMode: "essential",
      approval: "write",
      async execute(_id, params) {
        const out = await verify(["drop", "--repo", REPO, "--", params.slice]);
        return text(out.trim() || `Dropped ${params.slice}.`);
      },
    });

    register({
      name: "hub_action",
      label: "Hub action",
      description:
        "The board's quick actions (deploy to dev, sync main, cut release, ...). Without `action` it lists them with their last runs. With it, it runs one and waits for the result (up to 15 minutes); ACTION@SLICE runs a per-slice action, such as deploying that slice's branch to dev. Never run `play` or `play-dev`: they open the game on the user's machine and only he presses them; they are refused.",
      parameters: z.object({
        action: z.string().optional().describe("action id, or ACTION@SLICE for a per-slice action"),
        choice: z.string().optional().describe("for an action with choices: the label picked"),
      }),
      loadMode: "essential",
      approval: "write",
      async execute(_id, params) {
        if (!params.action) return text(await verify(["action", "list", "--repo", REPO]));
        const args = ["action", "run", "--repo", REPO, "--wait", params.action];
        if (params.choice) args.push("--choice", params.choice);
        const r = await run(args, 15 * 60_000);
        const output = `${r.out}\n${r.err}`.trim().split("\n").slice(-40).join("\n");
        return text(`${params.action} ${r.ok ? "finished" : "failed"}.\n${output}`);
      },
    });

    register({
      name: "hub_resume",
      label: "Hub resume",
      description:
        "Open a legacy terminal session for a pending message or approval. Not for Paseo sessions, crashes, pauses or user stops.",
      parameters: z.object({ slice: z.string().describe("slice id") }),
      loadMode: "essential",
      approval: "write",
      async execute(_id, params) {
        const view = await boardView();
        const s = view?.slices?.find((v) => v.id === params.slice);
        if (!s) throw new Error(`no slice ${params.slice} on the ${REPO} board`);
        if (s.paseo_managed || s.recovery)
          throw new Error(
            "Paseo owns this session. Do not retry or replace it; only the user may continue it.",
          );
        const session = s.reopen?.session ?? s.session;
        if (!session)
          throw new Error(
            `${params.slice} records no owner session, so there is none to reopen. Its approvals and messages go to the newest running main session of the integration checkout, which lands an approval itself.`,
          );
        const args = ["resume-tab", "--json", session];
        if (s.closed?.mid_turn) args.push("--restore");
        if (PANE) args.push("--pane", PANE);
        return text(`Resumed ${params.slice}'s session.\n${(await verify(args, 60_000)).trim()}`);
      },
    });

    // Watcher: stat the board files every POLL_MS and read the board only
    // when they changed (or every RECHECK_MS); `watch` says what to raise.
    let seen = "";
    let lastRead = 0;
    let reading = false;
    const outbox: Change[] = [];
    let outboxAt = 0;
    const post = (found: Change[]) => {
      if (!found.length) return;
      outbox.push(...found);
      outboxAt = Date.now();
    };

    ctx.setInterval(async () => {
      if (outbox.length && Date.now() - outboxAt >= BATCH_MS) {
        const batch = pruneBatch(outbox.splice(0), watch.prev);
        if (batch.length) {
          const lines = batch.map((c) => c.text);
          const content =
            lines.length === 1
              ? `Verify board: ${lines[0]}`
              : `Verify board:\n${lines.map((l) => `- ${l}`).join("\n")}`;
          // A slice that needs someone (ready, blocked, failed, stalled, stopped
          // landing) starts a turn so the orchestrator acts on it unasked, and
          // so does a landing when notes.md has an Open ask waiting on it.
          pi.sendMessage(
            { customType: "verify-hub", content, display: true },
            { triggerTurn: batch.some((c) => c.act) },
          );
        }
      }
      if (watch.prev) post(watch.remind(Date.now()));
      if (reading) return;
      const s = stamp();
      if (s === seen && Date.now() - lastRead < RECHECK_MS) return;
      reading = true;
      try {
        // verify.json is stat'd before the read, so a change written during
        // it triggers the next read; spawns.json after, since the board read
        // itself prunes it.
        const before = mtime(boardFile);
        const view = await boardView();
        seen = stamp(before);
        lastRead = Date.now();
        if (!view) return;
        post(
          watch.read(snapshot(scoped(view, SIDE, sessionPath(ctx)), readSync()), Date.now(), {
            openAsks: !SIDE && hasOpenAsks(readNotes()),
          }),
        );
      } finally {
        reading = false;
      }
    }, POLL_MS);
  });
}
