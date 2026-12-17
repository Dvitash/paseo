#!/usr/bin/env bun
/* oxlint-disable complexity */
// The board watcher for T3 orchestrators: what verify-hub.ts does inside an omp
// hub, as one background service for every project whose orchestrator is a T3
// thread. hub-watch.ts decides what to raise; this file reads the boards, holds
// notes until the hub can take them and sends each actionable batch, with a
// fresh `verify hub-digest`, as one message to the hub thread.
//
// - Only active T3 hubs: ~/worktrees/<repo>/_media/t3.json (verify_t3.py's
//   registry) with a hub that the user has not stopped. Nothing here starts,
//   restarts or stops a hub or a slice; hubs start only from the board
//   (`verify hub --dock/--restart`). Paseo's tender (`hub-tend`) skips every
//   repo with a T3 hub, and this service touches no other repo.
// - A batch wakes the hub only when one of its notes needs it (hub-watch `act`);
//   quieter notes (approved, landed with nothing waiting) ride along with the
//   next wake. Checking and Ready cards raise nothing.
// - The hub is never interrupted: notes wait while its turn runs or it waits on
//   the user, and while the user's Stop holds (status "interrupted") until the
//   user writes to it again. A slice whose thread the user stopped raises no
//   stopped, stalled or closed note.
// - Hub acts on a slice (msg, diff, approve…; t3-acts.jsonl, written by verify)
//   end its reminders, as hub tools do in omp.
// - Recovery: the watcher's memory and undelivered notes persist per hub thread
//   in $T3_HUBS_STATE, so a restart neither repeats nor loses a note; a failed
//   send is retried with backoff.
//
// Run: bun scripts/spark/t3-hubs.ts [--once] [--dry-run]
// Env: TERN_WORKTREES, VERIFY (the verify CLI; default the one next to this
// file), T3_HUBS_STATE (default ~/.local/state/verify-t3-hubs), T3_HUBS_POLL_MS.

import { execFile } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  realpathSync,
  renameSync,
  statSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  type BoardView,
  type Change,
  type SliceSnap,
  type Snap,
  Watch,
  openAskLines,
  pruneBatch,
  snapshot,
} from "./hub-watch.ts";

export const POLL_MS = 3_000;
// Staleness and git-detected landings change no file stat'd here.
export const RECHECK_MS = 60_000;
// Notes collect until none has arrived for this long.
export const BATCH_MS = 5_000;
// After a wake, the hub's turn may not show as running at once.
export const SETTLE_MS = 30_000;
// A hub that can't take notes now is asked again after this long.
export const HOLD_MS = 10_000;
const RETRY_MS = 15_000;
const RETRY_MAX_MS = 5 * 60_000;
const CONTEXT_MAX = 12;
// One argv string (the message) stays under Linux's 128 KiB MAX_ARG_STRLEN.
const MESSAGE_MAX = 100_000;

export interface Run {
  ok: boolean;
  out: string;
  err: string;
}
export type VerifyFn = (args: string[], timeout?: number) => Promise<Run>;

// The part of verify_t3.py's t3.json read here.
interface Registry {
  repo?: string;
  hub?: { threadId?: string; stopped?: boolean; started_at?: number } | null;
  threads?: Record<string, { role?: string; slice?: string | null; stopped?: boolean }>;
}

// `verify t3 overlay --json` statuses: send only to an idle hub, or to one whose
// last turn failed (its next turn may go through); hold for the rest.
const SENDABLE: Record<string, true> = { idle: true, error: true };
// The hub is gone or the user stopped it: drop what waits for it.
const GONE: Record<string, true> = { stopped: true, archived: true, missing: true };

const THREAD_ID = /^[A-Za-z0-9][A-Za-z0-9_-]{0,127}$/;

// hub-watch.ts words its notes for omp's hub tools; a T3 hub runs the verify CLI.
const T3_WORDS: [RegExp, string][] = [
  [
    /no hub_slice, hub_message, hub_approve, hub_pick or hub_drop on it/g,
    "no `verify diff`, `msg`, `pick-answer`, `approve` or `drop` on it",
  ],
  [/reopen it with hub_resume and tell it to go on/g, "message it (`verify msg`) to go on"],
  [/\(hub_slice\)/g, "(`verify diff` and its card in `board --json`)"],
  [/\(hub_message\)/g, "(`verify msg`)"],
];
export function t3Words(c: Change): Change {
  let text = c.text;
  for (const [from, to] of T3_WORDS) text = text.replace(from, to);
  return text === c.text ? c : { ...c, text };
}

interface Persisted {
  thread: string;
  prev?: {
    slices: [string, SliceSnap][];
    spawns: [string, { title: string; pane?: number | string }][];
  };
  waits: [string, { need: string; since: number; last: number }][];
  actedAt: [string, number][];
  outbox: Change[];
  outboxAt: number;
  context: string[];
  sentAt: number;
  failures: number;
  retryAt: number;
}

// One active T3 hub: its watcher, notes not yet sent and the files it stats.
export class Hub {
  watch = new Watch();
  outbox: Change[] = [];
  outboxAt = 0;
  // Quieter notes held for the next wake.
  context: string[] = [];
  sentAt = 0;
  failures = 0;
  retryAt = 0;
  seen = "";
  lastRead = 0;
  actsSize = 0;
  stopped = new Set<string>();

  constructor(
    readonly repo: string,
    readonly thread: string,
    readonly media: string,
  ) {}

  post(found: Change[], now: number) {
    if (!found.length) return;
    // A note held while the hub can't take it replaces its older copy:
    // one line per slice and kind, however long the hub was busy.
    const key = (c: Change) => (c.slice && c.kind ? `${c.slice}\0${c.kind}` : `\0${c.text}`);
    const notes = found.map(t3Words);
    const fresh = new Set(notes.map(key));
    this.outbox = [...this.outbox.filter((c) => !fresh.has(key(c))), ...notes];
    this.outboxAt = now;
  }

  toJSON(): Persisted {
    const prev = this.watch.prev;
    return {
      thread: this.thread,
      prev: prev && { slices: [...prev.slices], spawns: [...prev.spawns] },
      waits: [...this.watch.waits],
      actedAt: [...this.watch.actedAt],
      outbox: this.outbox,
      outboxAt: this.outboxAt,
      context: this.context,
      sentAt: this.sentAt,
      failures: this.failures,
      retryAt: this.retryAt,
    };
  }

  restore(p: Persisted) {
    if (p.thread !== this.thread) return;
    if (p.prev)
      this.watch.prev = { slices: new Map(p.prev.slices), spawns: new Map(p.prev.spawns) };
    this.watch.waits = new Map(p.waits);
    this.watch.actedAt = new Map(p.actedAt);
    Object.assign(this, {
      outbox: p.outbox ?? [],
      outboxAt: p.outboxAt ?? 0,
      context: p.context ?? [],
      sentAt: p.sentAt ?? 0,
      failures: p.failures ?? 0,
      retryAt: p.retryAt ?? 0,
    });
  }
}

const mtime = (f: string) => {
  try {
    return statSync(f).mtimeMs;
  } catch {
    return 0;
  }
};

function readJson<T>(f: string): T | undefined {
  try {
    return JSON.parse(readFileSync(f, "utf8")) as T;
  } catch {
    return undefined;
  }
}

function writeJson(f: string, data: unknown) {
  mkdirSync(path.dirname(f), { recursive: true });
  const tmp = `${f}.${process.pid}.tmp`;
  writeFileSync(tmp, JSON.stringify(data));
  renameSync(tmp, f);
}

// The slices of the board this hub watches: drops cards a second (omp side)
// orchestrator spawned, keeps the ones this hub's own thread spawned.
function ownView(view: BoardView, thread: string): BoardView {
  const mine = (by?: string) => !by || by === thread || by === `t3:${thread}`;
  return {
    ...view,
    slices: view.slices?.filter((s) => mine(s.by)),
    spawns: view.spawns?.filter((s) => mine(s.by)),
  };
}

// A slice whose thread the user stopped waits on the user, not the hub.
export function quietStopped(snap: Snap, stopped: Set<string>): Snap {
  for (const id of stopped) {
    const c = snap.slices.get(id);
    if (c) snap.slices.set(id, { ...c, stopped: undefined, stale: false, closed: undefined });
  }
  return snap;
}

// The wake message: the actionable notes, the quieter ones held since the
// last wake, then the board as it is now.
export function wakeText(repo: string, batch: Change[], context: string[], digest: Run, at: Date) {
  const lines = batch.map((c) => c.text);
  const head =
    lines.length === 1
      ? `Verify board: ${lines[0]}`
      : `Verify board:\n${lines.map((l) => `- ${l}`).join("\n")}`;
  const also = context.length
    ? `\n\nAlso since the last notice:\n${context.map((l) => `- ${l}`).join("\n")}`
    : "";
  const hhmm = at.toTimeString().slice(0, 5);
  const body = digest.ok
    ? digest.out.trim()
    : `(the digest failed: ${digest.err.trim() || "no output"}; run \`verify --repo ${repo} hub-digest\`)`;
  const text = `${head}${also}\n\nVerify board for ${repo} as of ${hhmm} (sent with this notice; earlier copies are stale):\n\n${body}`;
  return text.length > MESSAGE_MAX
    ? `${text.slice(0, MESSAGE_MAX - 80)}\n… (cut; run \`verify --repo ${repo} hub-digest\` for the rest)`
    : text;
}

export interface Options {
  worktrees: string;
  stateDir: string;
  verify: VerifyFn;
  now?: () => number;
  log?: (msg: string) => void;
  dryRun?: boolean;
}

export class T3Hubs {
  hubs = new Map<string, Hub>();
  private now: () => number;
  private log: (msg: string) => void;

  constructor(private o: Options) {
    this.now = o.now ?? Date.now;
    this.log = o.log ?? ((m) => console.error(`t3-hubs: ${m}`));
  }

  private statePath(repo: string) {
    return path.join(this.o.stateDir, `${repo}.json`);
  }

  private save(hub: Hub) {
    if (!this.o.dryRun) writeJson(this.statePath(hub.repo), hub.toJSON());
  }

  // Active T3 hubs by repo from the registries, keeping each one's memory;
  // a hub stopped, removed or replaced by a new thread is forgotten.
  private discover() {
    const active = new Map<string, { thread: string; reg: Registry }>();
    let dirs: string[] = [];
    try {
      dirs = readdirSync(this.o.worktrees);
    } catch {
      return active;
    }
    for (const repo of dirs) {
      if (repo.startsWith(".")) continue;
      const reg = readJson<Registry>(path.join(this.o.worktrees, repo, "_media", "t3.json"));
      const thread = reg?.hub?.threadId;
      if (!reg?.hub || reg.hub.stopped || !thread || !THREAD_ID.test(thread)) continue;
      if (reg.repo && reg.repo !== repo) continue;
      active.set(repo, { thread, reg });
    }
    for (const [repo, hub] of this.hubs)
      if (active.get(repo)?.thread !== hub.thread) this.hubs.delete(repo);
    for (const [repo, { thread, reg }] of active) {
      let hub = this.hubs.get(repo);
      if (!hub) {
        hub = new Hub(repo, thread, path.join(this.o.worktrees, repo, "_media"));
        const p = readJson<Persisted>(this.statePath(repo));
        if (p) hub.restore(p);
        this.hubs.set(repo, hub);
      }
      hub.stopped = new Set(
        Object.values(reg.threads ?? {})
          .filter((t) => t?.role !== "hub" && t?.stopped && typeof t.slice === "string")
          .map((t) => t.slice as string),
      );
    }
    return active;
  }

  // New lines of t3-acts.jsonl: the hub acted on those slices.
  private readActs(hub: Hub) {
    const f = path.join(hub.media, "t3-acts.jsonl");
    let buf: Buffer;
    try {
      buf = readFileSync(f);
    } catch {
      return;
    }
    if (buf.length < hub.actsSize) hub.actsSize = 0; // rewritten
    const end = buf.lastIndexOf(10) + 1;
    if (end <= hub.actsSize) return;
    for (const line of buf.subarray(hub.actsSize, end).toString("utf8").split("\n")) {
      if (!line.trim()) continue;
      try {
        const a = JSON.parse(line);
        if (typeof a?.slice === "string" && typeof a.at === "number")
          hub.watch.acted(a.slice, a.at * 1000);
      } catch {
        // A torn or foreign line acts on nothing.
      }
    }
    hub.actsSize = end;
  }

  private async readBoard(hub: Hub, now: number) {
    const f = (n: string) => path.join(hub.media, n);
    const stamp = (board = mtime(f("verify.json"))) =>
      [board, mtime(f("spawns.json")), mtime(f("sync.json")), mtime(f("t3.json"))].join(",");
    if (stamp() === hub.seen && now - hub.lastRead < RECHECK_MS) return;
    const before = mtime(f("verify.json"));
    const r = await this.o.verify(["board", "--json", "--repo", hub.repo]);
    let view: BoardView | undefined;
    try {
      view = r.ok
        ? (JSON.parse(r.out).boards as (BoardView & { repo?: string })[] | undefined)?.find(
            (b) => b.repo === hub.repo,
          )
        : undefined;
    } catch {
      view = undefined;
    }
    if (!r.ok) {
      this.log(`${hub.repo}: board read failed: ${r.err.trim().slice(0, 200)}`);
      return;
    }
    hub.seen = stamp(before);
    hub.lastRead = now;
    if (!view) return;
    let notes: string | undefined;
    try {
      notes = readFileSync(f("notes.md"), "utf8");
    } catch {
      notes = undefined;
    }
    const snap = quietStopped(
      snapshot(ownView(view, hub.thread), readJson(f("sync.json"))),
      hub.stopped,
    );
    hub.post(hub.watch.read(snap, now, { asks: openAskLines(notes) }), now);
  }

  // Hub statuses from verify's overlay, only when some hub has a batch due.
  private async statuses(): Promise<Record<string, { status?: string; error?: string }>> {
    const r = await this.o.verify(["t3", "overlay", "--json"]);
    if (!r.ok) {
      this.log(`overlay failed: ${r.err.trim().slice(0, 200)}`);
      return {};
    }
    try {
      const data = JSON.parse(r.out) as Record<
        string,
        { hub?: { status?: string; error?: string } }
      >;
      return Object.fromEntries(Object.entries(data).map(([repo, v]) => [repo, v?.hub ?? {}]));
    } catch {
      return {};
    }
  }

  private due(hub: Hub, now: number) {
    return (
      hub.outbox.length > 0 &&
      now - hub.outboxAt >= BATCH_MS &&
      now >= hub.retryAt &&
      now - hub.sentAt >= SETTLE_MS
    );
  }

  private async deliver(hub: Hub, status: string | undefined, now: number) {
    if (!status || !SENDABLE[status]) {
      if (status && GONE[status]) {
        hub.outbox = [];
        hub.context = [];
      } else hub.retryAt = now + HOLD_MS;
      return;
    }
    const batch = pruneBatch(hub.outbox, hub.watch.prev);
    const acts = batch.filter((c) => c.act);
    if (!acts.length) {
      // Nothing needs the hub: keep the quieter notes for the next wake.
      hub.context = [...hub.context, ...batch.map((c) => c.text)].slice(-CONTEXT_MAX);
      hub.outbox = [];
      return;
    }
    const quiet = batch.filter((c) => !c.act).map((c) => c.text);
    const context = [...hub.context, ...quiet].slice(-CONTEXT_MAX);
    const digest = await this.o.verify(["hub-digest", "--repo", hub.repo], 60_000);
    const text = wakeText(hub.repo, acts, context, digest, new Date(now));
    if (this.o.dryRun) {
      console.log(`--- ${hub.repo} → t3:${hub.thread}\n${text}\n`);
    } else {
      const r = await this.o.verify(["--repo", hub.repo, "send", `t3:${hub.thread}`, text], 60_000);
      if (!r.ok) {
        hub.failures += 1;
        hub.retryAt = now + Math.min(RETRY_MAX_MS, RETRY_MS * 2 ** (hub.failures - 1));
        this.log(
          `${hub.repo}: send failed (${hub.failures}), retry later: ${r.err.trim().slice(0, 200)}`,
        );
        return;
      }
    }
    this.log(`${hub.repo}: woke t3:${hub.thread} with ${acts.length} note(s)`);
    hub.outbox = [];
    hub.context = [];
    hub.sentAt = now;
    // A hub whose last turn failed gets the notes as a retry: if its turns keep
    // failing, the next wakes back off instead of starting one every SETTLE_MS.
    hub.failures = status === "error" ? hub.failures + 1 : 0;
    hub.retryAt = hub.failures
      ? now + Math.min(RETRY_MAX_MS, RETRY_MS * 2 ** (hub.failures - 1))
      : 0;
  }

  async tick() {
    this.discover();
    const now = this.now();
    for (const hub of this.hubs.values()) {
      this.readActs(hub);
      if (hub.watch.prev) hub.post(hub.watch.remind(now), now);
      try {
        await this.readBoard(hub, now);
      } catch (e) {
        this.log(`${hub.repo}: ${(e as Error).message}`);
      }
    }
    const ready = [...this.hubs.values()].filter((h) => this.due(h, this.now()));
    if (ready.length) {
      const st = await this.statuses();
      for (const hub of ready) {
        try {
          await this.deliver(hub, st[hub.repo]?.status, this.now());
        } catch (e) {
          this.log(`${hub.repo}: ${(e as Error).message}`);
        }
      }
    }
    for (const hub of this.hubs.values()) this.save(hub);
  }
}

// TERN_WORKTREES, else ~/worktrees, or ~/Worktrees when only that exists (as verify does).
export function worktreesDir(env = process.env) {
  if (env.TERN_WORKTREES) return env.TERN_WORKTREES;
  const lower = path.join(os.homedir(), "worktrees");
  const upper = path.join(os.homedir(), "Worktrees");
  return !existsSync(lower) && existsSync(upper) ? upper : lower;
}

export function cliVerify(bin: string): VerifyFn {
  return (args, timeout = 30_000) => {
    const { promise, resolve } = Promise.withResolvers<Run>();
    execFile(
      bin,
      args,
      {
        timeout,
        maxBuffer: 64 * 1024 * 1024,
        env: { ...process.env, VERIFY_HUB_COORDINATOR: "1" },
      },
      (err, stdout, stderr) =>
        resolve({ ok: !err, out: String(stdout ?? ""), err: String(stderr || err?.message || "") }),
    );
    return promise;
  };
}

// One service per state dir: a second would send every wake twice.
function lockOrExit(stateDir: string) {
  mkdirSync(stateDir, { recursive: true });
  const pidFile = path.join(stateDir, "t3-hubs.pid");
  const old = Number(readJson<number>(pidFile));
  if (old && old !== process.pid) {
    try {
      process.kill(old, 0);
      console.error(`t3-hubs: already running as pid ${old}`);
      process.exit(1);
    } catch {
      // stale pid file
    }
  }
  writeFileSync(pidFile, String(process.pid));
}

if (import.meta.main) {
  const argv = new Set(process.argv.slice(2));
  const dryRun = argv.has("--dry-run") || process.env.T3_HUBS_DRY_RUN === "1";
  const stateDir =
    process.env.T3_HUBS_STATE || path.join(os.homedir(), ".local", "state", "verify-t3-hubs");
  const bin =
    process.env.VERIFY ||
    path.join(path.dirname(realpathSync(fileURLToPath(import.meta.url))), "verify");
  const svc = new T3Hubs({ worktrees: worktreesDir(), stateDir, verify: cliVerify(bin), dryRun });
  if (argv.has("--once")) {
    await svc.tick();
  } else {
    if (!dryRun) lockOrExit(stateDir);
    const poll = Number(process.env.T3_HUBS_POLL_MS) || POLL_MS;
    for (;;) {
      try {
        await svc.tick();
      } catch (e) {
        console.error("t3-hubs: tick failed", e);
      }
      await Bun.sleep(poll);
    }
  }
}
