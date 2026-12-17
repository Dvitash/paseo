import { boardWatcher } from "./server/watch";
import { verify } from "./server/exec";
import { encodeTimes, settle } from "./shared/wire";
import type { Board, BoardsEvent, Live } from "./shared/board";

interface Thread {
  threadId: string;
  status: string;
  stopped?: boolean;
  error?: string;
  said?: string | null;
  startedAt?: string | null;
  updatedAt?: string | null;
}
interface Registry {
  hub: Thread | null;
  sides: Thread[];
  slices: Record<string, Thread>;
}
type Overlay = Record<string, Registry>;

function owner(t: Thread) {
  const busy = t.status === "running";
  const waiting = t.status === "waiting";
  const age = t.updatedAt
    ? Math.max(0, Math.round((Date.now() - Date.parse(t.updatedAt)) / 1000))
    : null;
  const live: Live = {
    busy,
    waits: waiting,
    stale: ["error", "unknown", "missing", "interrupted", "archived", "stopped"].includes(t.status),
    intent: t.error || t.status,
    name: null,
    pane: `t3:${t.threadId}`,
    file: null,
    said: t.said ?? null,
    agents: [],
    turn_s:
      busy && t.startedAt
        ? Math.max(0, Math.round((Date.now() - Date.parse(t.startedAt)) / 1000))
        : null,
    idle_s: busy ? null : age,
    quiet_s: age,
    ask: waiting
      ? {
          text: "Open the thread to respond in T3.",
          body: null,
          pane: `t3:${t.threadId}`,
          ago: age,
        }
      : null,
    todo: null,
    trace: null,
  };
  return { pane: `t3:${t.threadId}`, threadId: t.threadId, live };
}

// The shared watcher may have been started by an older desktop. Join the owner
// registry here instead of restarting it or inferring ownership from session files.
export function withThreads(board: Board, state?: Registry): Board {
  if (!state) return board;
  const hub = state.hub && !state.hub.stopped ? owner(state.hub) : board.hub;
  return {
    ...board,
    hub: {
      ...hub,
      sides: [
        ...board.hub.sides.filter((s) => !s.pane?.startsWith("t3:")),
        ...state.sides.filter((t) => !t.stopped).map(owner),
      ],
    },
    slices: board.slices.map((slice) => {
      const t = state.slices[slice.id];
      if (!t || slice.merged) return slice;
      const { pane, threadId, live } = owner(t);
      return {
        ...slice,
        owner_pane: pane,
        threadId,
        live,
        trace: null,
        closed: null,
        stale: live.stale,
      };
    }),
  };
}

// One status read for all connected desktops. A failed read keeps the last
// known owners; losing a connection must not turn an existing hub into a new one.
let registry: Overlay = {};
let timer: ReturnType<typeof setTimeout> | undefined;
let reading = false;
const clients = new Set<() => void>();
export async function updateOwners() {
  if (reading || !clients.size) return;
  reading = true;
  clearTimeout(timer);
  try {
    registry = JSON.parse(await verify(null, ["t3", "overlay", "--json"])).repos;
    for (const push of clients) push();
  } catch (error) {
    console.error("T3 status unavailable", error);
  } finally {
    reading = false;
    if (clients.size) timer = setTimeout(updateOwners, Object.keys(registry).length ? 5000 : 25000);
  }
}

export function boardStream(focus: string | null, signal: AbortSignal) {
  let release: (() => void) | undefined;
  return new ReadableStream<Uint8Array>({
    start(controller) {
      const encoder = new TextEncoder();
      let latest: BoardsEvent | undefined;
      let previous = new Map<string, unknown>();
      let lastOrder = "";
      let lastFull = 0;
      const send = (line: string) => controller.enqueue(encoder.encode(line + "\n\n"));
      function push() {
        if (!latest || signal.aborted) return;
        const next = new Map<string, unknown>();
        const updated: Board[] = [];
        const full = Date.now() - lastFull >= 60_000;
        for (const raw of latest.boards) {
          const board = withThreads(raw, registry[raw.repo]);
          const old = previous.get(raw.repo);
          const stable = settle(encodeTimes(board, latest.at), old);
          next.set(board.repo, stable);
          if (full || old !== stable) updated.push(board);
        }
        const repos = [...next.keys()];
        const order = JSON.stringify(repos);
        if (updated.length || order !== lastOrder) {
          send(`data: ${JSON.stringify({ repos, updated })}`);
          previous = next;
          lastOrder = order;
          if (full) lastFull = Date.now();
        }
      }
      const stop = boardWatcher.subscribe(
        async (event) => {
          if ("boards" in event) {
            latest = event;
            push();
          }
        },
        focus,
        false,
      );
      const keepAlive = setInterval(() => send(": ping"), 15_000);
      clients.add(push);
      void updateOwners();
      release = () => {
        clients.delete(push);
        if (!clients.size) clearTimeout(timer);
        clearInterval(keepAlive);
        stop();
      };
      signal.addEventListener("abort", release, { once: true });
    },
    cancel() {
      release?.();
    },
  });
}
