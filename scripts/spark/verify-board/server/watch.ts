/* oxlint-disable oxc/no-map-spread */
import { createHash } from "node:crypto";
import { accessSync, constants, statSync } from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import {
  BoardsEventSchema,
  type Board,
  type BoardsDelta,
  type BoardsEvent,
  type Live,
} from "../shared/board";
import { DeltaEncoder } from "../shared/wire";
import { BOARD_WAIT, HOME, isRecord, run } from "./exec";
import { clientSlice } from "./recovery";

// One long poll for every subscriber: the board watcher (`verify board-watch`) answers on its
// socket when a board changes or after WAIT_S, so an idle board costs one request per WAIT_S.
const WAIT_S = 25;
const MERGED_KEPT = 12;

function socketPath(): string {
  const runDir = process.env.XDG_RUNTIME_DIR || `/run/user/${process.getuid?.() ?? 1000}`;
  let base = join(HOME, ".cache", "verify");
  try {
    if (statSync(runDir).isDirectory()) {
      accessSync(runDir, constants.W_OK);
      base = join(runDir, "verify");
    }
  } catch {
    // no runtime dir: the watcher uses ~/.cache/verify too
  }
  const key = createHash("sha1")
    .update(`${HOME}\0${join(HOME, "worktrees")}`)
    .digest("hex")
    .slice(0, 10);
  return join(base, `board-watch-${key}.sock`);
}

// One request to the watcher; resolves with its JSON line.
function ask(
  request: Record<string, unknown>,
  timeoutS: number,
  signal: AbortSignal,
): Promise<unknown> {
  const { promise, resolve, reject } = Promise.withResolvers<unknown>();
  const sock = connect(socketPath());
  const chunks: Buffer[] = [];
  const stop = () => sock.destroy(new Error("aborted"));
  signal.addEventListener("abort", stop, { once: true });
  sock.setTimeout((timeoutS + 10) * 1000, () => sock.destroy(new Error("board watcher timed out")));
  sock.on("connect", () => sock.write(`${JSON.stringify(request)}\n`));
  sock.on("data", (chunk) => chunks.push(chunk));
  sock.on("error", (error) => {
    signal.removeEventListener("abort", stop);
    reject(error);
  });
  sock.on("close", () => {
    signal.removeEventListener("abort", stop);
    const text = Buffer.concat(chunks).toString("utf8");
    if (!text.endsWith("\n")) {
      reject(new Error("board watcher closed early"));
      return;
    }
    try {
      resolve(JSON.parse(text));
    } catch (error) {
      reject(error);
    }
  });
  return promise;
}

async function waitBoards(
  since: number,
  focus: string | null,
  timeoutS: number,
  signal: AbortSignal,
): Promise<unknown> {
  const request = { op: "wait", since, focus, timeout: timeoutS, cwd: HOME, repo: null };
  try {
    return await ask(request, timeoutS, signal);
  } catch (error) {
    if (signal.aborted) throw error;
    // No watcher: board-wait starts one, or reads the boards itself.
    const argv = [
      "--since",
      String(since),
      "--timeout",
      String(timeoutS),
      ...(focus ? ["--focus", focus] : []),
    ];
    const r = await run(BOARD_WAIT, argv, { timeoutMs: (timeoutS + 60) * 1000 });
    if (r.code !== 0)
      throw new Error(r.stderr.trim() || `board-wait exited ${r.code}`, { cause: error });
    return JSON.parse(r.stdout);
  }
}

// Approved and merged cards are most of every board (hundreds a game): only the newest few
// travel, with the count. The schema then drops every field the client does not draw.
function slim(raw: unknown): BoardsEvent | null {
  if (!isRecord(raw) || typeof raw.version !== "number" || !Array.isArray(raw.boards)) return null;
  const boards = raw.boards.filter(isRecord).map((board) => {
    const slices = Array.isArray(board.slices) ? board.slices.filter(isRecord) : [];
    const merged = slices.filter((s) => s.merged && s.status === "approved" && !s.stuck);
    const kept = new Set(merged.slice(-MERGED_KEPT));
    return {
      ...board,
      merged_total: merged.length,
      slices: slices.filter((s) => !merged.includes(s) || kept.has(s)).map(clientSlice),
    };
  });
  return BoardsEventSchema.parse({ version: raw.version, at: Date.now() / 1000, boards });
}

function untraced(live: Live | null): Live | null {
  return live?.trace ? { ...live, trace: null } : live;
}

// Traces are most of a board's bytes and only the open game draws them, so every other board
// travels without its own.
function untracedBoard(b: Board): Board {
  return {
    ...b,
    hub: {
      ...b.hub,
      live: untraced(b.hub.live),
      sides: b.hub.sides.map((s) => ({ ...s, live: untraced(s.live) })),
    },
    spawns: b.spawns.map((sp) => ({ ...sp, live: untraced(sp.live) })),
    slices: b.slices.map((sl) => (sl.trace ? { ...sl, trace: null } : sl)),
  };
}

// What a delta subscriber (a phone, a browser) gets of every game but the open one: the cards and
// counts its sidebar, needs list and project tiles draw. Merged cards, board buttons, copy buttons
// and unreleased commits only show inside the game.
function leanBoard(b: Board): Board {
  const board = untracedBoard(b);
  return {
    ...board,
    slices: board.slices.filter((s) => !(s.merged && s.status === "approved" && !s.stuck)),
    actions: [],
    copies: [],
    unreleased: board.unreleased && { ...board.unreleased, commits: [] },
  };
}

// Every file the boards point at. Agents save shots anywhere (/tmp, caches), so these, not a
// directory list, are what a client may read.
function mediaPaths(event: BoardsEvent): Set<string> {
  const paths = new Set<string>();
  const add = (path: string | null) => {
    if (path) paths.add(path);
  };
  for (const b of event.boards) {
    add(b.icon);
    add(b.banner);
    for (const s of b.slices) {
      add(s.sheet);
      for (const shot of s.shots) {
        add(shot.path);
        add(shot.thumb);
      }
      for (const video of s.videos) {
        add(video.poster);
        add(video.path);
      }
      for (const clip of s.audio) add(clip.path);
      for (const shot of s.review?.previous?.shots ?? []) {
        add(shot.path);
        add(shot.thumb);
      }
      for (const video of s.review?.previous?.videos ?? []) {
        add(video.poster);
        add(video.path);
      }
      for (const option of s.pick?.options ?? []) {
        add(option.image);
        add(option.thumb);
      }
    }
  }
  return paths;
}

type Listener = (event: BoardsEvent | BoardsDelta) => Promise<void>;

// One subscriber: its game, its delta state (null: whole boards) and whether a push to it is
// still on its way. A push that comes up meanwhile waits and goes out as the latest boards, so a
// slow client gets the boards as they are now, not a backlog.
interface Sub {
  focus: string | null;
  deltas: DeltaEncoder | null;
  sending: boolean;
  again: boolean;
}

class BoardWatch {
  private listeners = new Map<Listener, Sub>();
  private latest: BoardsEvent | null = null;
  private media = new Set<string>();
  private warmed = new Set<string>();
  private abort: AbortController | null = null;

  subscribe(listener: Listener, focus: string | null, delta: boolean): () => void {
    const sub: Sub = {
      focus,
      deltas: delta ? new DeltaEncoder() : null,
      sending: false,
      again: false,
    };
    this.listeners.set(listener, sub);
    this.send(listener, sub);
    if (focus) void this.refocus(focus);
    if (!this.abort) void this.loop();
    return () => {
      this.listeners.delete(listener);
      if (!this.listeners.size) {
        this.abort?.abort();
        this.abort = null;
      }
    };
  }

  // The boards as one subscriber gets them: traces for its game only, stamped with the
  // daemon's clock at the push so the client can set its own by it.
  private view(event: BoardsEvent, sub: Sub): BoardsEvent {
    const other = sub.deltas ? leanBoard : untracedBoard;
    return {
      ...event,
      now: Date.now() / 1000,
      boards: event.boards.map((b) => (b.repo === sub.focus ? b : other(b))),
    };
  }

  private send(listener: Listener, sub: Sub): void {
    if (!this.latest) return;
    if (sub.sending) {
      sub.again = true;
      return;
    }
    const view = this.view(this.latest, sub);
    const event = sub.deltas ? sub.deltas.next(view) : view;
    if (!event) return;
    sub.sending = true;
    listener(event)
      .catch((error: unknown) => console.error("verify-board: board push failed", error))
      .finally(() => {
        sub.sending = false;
        if (!sub.again || this.listeners.get(listener) !== sub) return;
        sub.again = false;
        this.send(listener, sub);
      });
  }

  // The focused game's board is re-read often by the watcher; a zero-timeout wait tells it.
  private async refocus(focus: string): Promise<void> {
    const controller = new AbortController();
    try {
      const event = slim(await waitBoards(-1, focus, 0, controller.signal));
      if (event) this.publish(event);
    } catch (error) {
      console.error("verify-board: refocus failed", error);
    }
  }

  private focus(): string | null {
    let focus: string | null = null;
    for (const sub of this.listeners.values()) focus = sub.focus ?? focus;
    return focus;
  }

  references(path: string): boolean {
    return this.media.has(path);
  }

  private publish(event: BoardsEvent): void {
    if (this.latest && event.version < this.latest.version) return;
    this.latest = event;
    this.media = mediaPaths(event);
    for (const [listener, sub] of this.listeners) this.send(listener, sub);
    this.warmPhoneCopies(event);
  }

  // story-preview makes a clip's phone copy (`?v=phone`, client/media.tsx VideoModal) on the
  // first ask, which takes seconds; asking for each open card's clips when they appear has it
  // ready by the time a phone plays one. story-preview encodes one at a time and caches on disk.
  private warmPhoneCopies(event: BoardsEvent): void {
    for (const b of event.boards)
      for (const s of b.slices) {
        if (s.merged) continue;
        for (const { url } of s.videos) {
          if (!url || this.warmed.has(url)) continue;
          this.warmed.add(url);
          fetch(`${url}${url.includes("?") ? "&" : "?"}v=phone`, { method: "HEAD" }).catch(
            (error: unknown) => console.error("verify-board: phone copy failed", url, error),
          );
        }
      }
  }

  private async loop(): Promise<void> {
    const controller = new AbortController();
    this.abort = controller;
    let failures = 0;
    while (!controller.signal.aborted) {
      try {
        const since = this.latest?.version ?? -1;
        const event = slim(await waitBoards(since, this.focus(), WAIT_S, controller.signal));
        failures = 0;
        if (event && event.version !== since) this.publish(event);
      } catch (error) {
        if (controller.signal.aborted) return;
        failures += 1;
        console.error("verify-board: board wait failed", error);
        await new Promise((resolve) => setTimeout(resolve, Math.min(30_000, 1000 * 2 ** failures)));
      }
    }
  }

  stop(): void {
    this.abort?.abort();
    this.abort = null;
    this.listeners.clear();
  }
}

export const boardWatcher = new BoardWatch();
