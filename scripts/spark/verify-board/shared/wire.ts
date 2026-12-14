import type { Board, BoardsDelta, BoardsEvent } from "./board";

// The board feed for clients that ask for deltas: each board goes out whole once and then as a
// patch against what that client has, so a change to one card sends that card's change. Ages
// (TIMES) travel as the Spark time they count from, under `key@`, which does not move with the
// clock: a board whose only change is time sends nothing. A port of verify's wire_settle,
// wire_diff and wire_apply (scripts/spark/verify); the client form already keeps trace times
// absolute, so traces need nothing of their own.
//
// A patch is {"=": value} (replace), {d: {key: patch}, x: [deleted keys]} (an object),
// {i: {o?: [ids in order], m?: {id: patch}}} (a list of objects with distinct string ids),
// {l: [drop, keep, tail]} (old[drop:drop+keep] + tail: a list that dropped its oldest and grew)
// or {p: [head, keep, tail]} (head + old[:keep] + tail: a list grown at the front).

// verify's WIRE_TIMES: ages it measures from now.
const TIMES: Record<string, true> = {
  ago: true,
  updated_ago: true,
  heard_s: true,
  idle_s: true,
  quiet_s: true,
  turn_s: true,
  owner_idle: true,
  agent_idle: true,
  elapsed: true,
  waited_s: true,
  approved_ago: true,
  stuck_for: true,
};
// Times this close count as the same: each read rounds its ages to whole seconds.
const SLACK = 1.5;
// With nothing changed a feed still goes out this often, so ages drawn as sent stay near.
const HEARTBEAT_S = 15;

type Obj = Record<string, unknown>;
type Keyed = Obj & { id: string };

export type Patch =
  | { "=": unknown }
  | { d: Record<string, Patch>; x?: string[] }
  | { i: { o?: string[]; m?: Record<string, Patch> } }
  | { l: [number, number, unknown[]] }
  | { p: [unknown[], number, unknown[]] };

const isObj = (v: unknown): v is Obj => typeof v === "object" && v !== null && !Array.isArray(v);

function keyed(xs: unknown[]): xs is Keyed[] {
  const ids = new Set<string>();
  for (const x of xs) {
    if (!isObj(x) || typeof x.id !== "string" || ids.has(x.id)) return false;
    ids.add(x.id);
  }
  return true;
}

function byId(xs: Keyed[]): Map<string, Keyed> {
  return new Map(xs.map((x) => [x.id, x]));
}

// `v` (read at `at`) with each age as the time it counts from.
export function encodeTimes(v: unknown, at: number): unknown {
  if (Array.isArray(v)) return v.map((x) => encodeTimes(x, at));
  if (!isObj(v)) return v;
  const out: Obj = {};
  for (const [k, x] of Object.entries(v)) {
    if (TIMES[k] === true && typeof x === "number") out[`${k}@`] = Math.round(at - x);
    else out[k] = encodeTimes(x, at);
  }
  return out;
}

// encodeTimes undone: the ages as of `at`.
export function decodeTimes(v: unknown, at: number): unknown {
  if (Array.isArray(v)) return v.map((x) => decodeTimes(x, at));
  if (!isObj(v)) return v;
  const out: Obj = {};
  for (const [k, x] of Object.entries(v)) {
    if (k.endsWith("@") && typeof x === "number")
      out[k.slice(0, -1)] = Math.max(0, Math.round(at - x));
    else out[k] = decodeTimes(x, at);
  }
  return out;
}

// `next` with each part equal to `prev`'s (times within SLACK) replaced by prev's object, and
// `prev` itself when all of it is: diff then finds what is unchanged by identity, and a time
// read a second apart stays put. `timed`: the numbers here are times.
export function settle(next: unknown, prev: unknown, timed = false): unknown {
  if (next === prev) return prev;
  if (timed && typeof next === "number" && typeof prev === "number")
    return Math.abs(next - prev) <= SLACK ? prev : next;
  if (Array.isArray(next)) return Array.isArray(prev) ? settleList(next, prev, timed) : next;
  if (isObj(next)) return isObj(prev) ? settleObject(next, prev) : next;
  return next;
}

function settleObject(next: Obj, prev: Obj): Obj {
  const keys = Object.keys(next);
  let same = keys.length === Object.keys(prev).length;
  const out: Obj = {};
  for (const k of keys) {
    const had = Object.hasOwn(prev, k);
    out[k] = had ? settle(next[k], prev[k], k.endsWith("@")) : next[k];
    same &&= had && out[k] === prev[k];
  }
  return same ? prev : out;
}

function settleList(next: unknown[], prev: unknown[], timed: boolean): unknown[] {
  if (!next.length || !prev.length) return !next.length && !prev.length ? prev : next;
  let out: unknown[];
  if (keyed(next) && keyed(prev)) {
    const by = byId(prev);
    out = next.map((x) => {
      const old = by.get(x.id);
      return old === undefined ? x : settle(x, old, timed);
    });
  } else {
    const shift = lineUp(next, prev, timed);
    out = next.map((x, i) => {
      const j = i + shift;
      return j >= 0 && j < prev.length ? settle(x, prev[j], timed) : x;
    });
  }
  return out.length === prev.length && out.every((x, i) => x === prev[i]) ? prev : out;
}

// Where prev lines up with next (next[i] is prev[i + shift]): the same, its oldest dropped (a
// list growing at the end), or the newest added at the front.
function lineUp(next: unknown[], prev: unknown[], timed: boolean): number {
  const fits = (i: number, j: number) => settle(next[i], prev[j], timed) === prev[j];
  if (fits(0, 0)) return 0;
  for (let j = 1; j < Math.min(prev.length, 64); j += 1) if (fits(0, j)) return j;
  for (let i = 1; i < Math.min(next.length, 64); i += 1) if (fits(i, 0)) return -i;
  return 0;
}

// The patch from `prev` to `next` (settled against it), null when nothing changed.
export function diff(prev: unknown, next: unknown): Patch | null {
  if (next === prev) return null;
  if (isObj(next) && isObj(prev)) return diffObject(prev, next);
  if (Array.isArray(next) && Array.isArray(prev) && next.length && prev.length) {
    if (keyed(next) && keyed(prev)) return diffKeyed(prev, next);
    const grown = diffGrown(prev, next);
    if (grown) return grown;
  }
  return { "=": next };
}

function diffObject(prev: Obj, next: Obj): Patch | null {
  const d: Record<string, Patch> = {};
  for (const [k, x] of Object.entries(next)) {
    const p = Object.hasOwn(prev, k) ? diff(prev[k], x) : { "=": x };
    if (p) d[k] = p;
  }
  const gone = Object.keys(prev).filter((k) => !Object.hasOwn(next, k));
  if (gone.length) return { d, x: gone };
  return Object.keys(d).length ? { d } : null;
}

function diffKeyed(prev: Keyed[], next: Keyed[]): Patch | null {
  const by = byId(prev);
  const m: Record<string, Patch> = {};
  for (const x of next) {
    const p = diff(by.get(x.id), x);
    if (p) m[x.id] = p;
  }
  const order = next.map((x) => x.id);
  const moved = order.length !== prev.length || order.some((id, i) => id !== prev[i]?.id);
  const changed = Object.keys(m).length > 0;
  if (!changed && !moved) return null;
  return { i: { ...(moved ? { o: order } : {}), ...(changed ? { m } : {}) } };
}

// A list that dropped its oldest and grew at the end, or grew at the front.
function diffGrown(prev: unknown[], next: unknown[]): Patch | null {
  const j = prev.indexOf(next[0]);
  if (j >= 0) {
    let k = 0;
    while (k < next.length && j + k < prev.length && prev[j + k] === next[k]) k += 1;
    return { l: [j, k, next.slice(k)] };
  }
  const i = next.indexOf(prev[0]);
  if (i >= 0) {
    let k = 0;
    while (i + k < next.length && k < prev.length && prev[k] === next[i + k]) k += 1;
    return { p: [next.slice(0, i), k, next.slice(i + k)] };
  }
  return null;
}

class OutOfStep extends Error {}

// `prev` with the patch `p` applied; `prev` is left as it was.
export function apply(prev: unknown, p: Patch): unknown {
  if ("=" in p) return p["="];
  if ("d" in p) {
    const out: Obj = { ...(isObj(prev) ? prev : {}) };
    for (const k of p.x ?? []) delete out[k];
    for (const [k, q] of Object.entries(p.d)) out[k] = apply(out[k], q);
    return out;
  }
  if (!Array.isArray(prev)) throw new OutOfStep("patch for a list the client lacks");
  if ("l" in p) {
    const [drop, keep, tail] = p.l;
    return [...prev.slice(drop, drop + keep), ...tail];
  }
  if ("p" in p) {
    const [head, keep, tail] = p.p;
    return [...head, ...prev.slice(0, keep), ...tail];
  }
  const by = byId(prev as Keyed[]);
  const m = p.i.m ?? {};
  return (p.i.o ?? [...by.keys()]).map((id) => {
    if (Object.hasOwn(m, id)) return apply(by.get(id), m[id]!);
    const old = by.get(id);
    if (old === undefined) throw new OutOfStep(`no ${id} to keep`);
    return old;
  });
}

// One subscriber's side of the daemon: what it was sent, and the next delta for a push.
export class DeltaEncoder {
  private sent: Map<string, unknown> | null = null;
  private seq = 0;
  private pushedAt = 0;

  next(event: BoardsEvent): BoardsDelta | null {
    const full = this.sent === null;
    const prev = this.sent ?? new Map<string, unknown>();
    const sent = new Map<string, unknown>();
    const b: Record<string, Patch> = {};
    let changed = full || prev.size !== event.boards.length;
    for (const board of event.boards) {
      const enc = encodeTimes(board, event.at);
      const old = prev.get(board.repo);
      const settled = old === undefined ? enc : settle(enc, old);
      sent.set(board.repo, settled);
      const p = old === undefined ? { "=": settled } : diff(old, settled);
      if (p) {
        b[board.repo] = p;
        changed = true;
      }
    }
    const repos = event.boards.map((x) => x.repo);
    const before = [...prev.keys()];
    changed ||= repos.some((r, i) => r !== before[i]);
    if (!changed && event.at - this.pushedAt < HEARTBEAT_S) return null;
    this.sent = sent;
    this.pushedAt = event.at;
    this.seq += 1;
    return {
      delta: true,
      seq: this.seq,
      full,
      version: event.version,
      at: event.at,
      now: event.now,
      repos,
      b,
    };
  }
}

// The client's side: the boards each delta rebuilds. null when a push went missing or does not
// fit; the caller then subscribes again for a full one.
export class DeltaDecoder {
  private boards = new Map<string, unknown>();
  private seq = 0;

  apply(delta: BoardsDelta): BoardsEvent | null {
    if (!delta.full && delta.seq !== this.seq + 1) return null;
    const boards = delta.full ? new Map<string, unknown>() : new Map(this.boards);
    try {
      for (const [repo, p] of Object.entries(delta.b))
        boards.set(repo, apply(boards.get(repo), p as Patch));
    } catch (error) {
      if (error instanceof OutOfStep) return null;
      throw error;
    }
    const kept = new Map<string, unknown>();
    for (const repo of delta.repos) {
      const board = boards.get(repo);
      if (board === undefined) return null;
      kept.set(repo, board);
    }
    this.boards = kept;
    this.seq = delta.seq;
    return {
      version: delta.version,
      at: delta.at,
      now: delta.now,
      boards: delta.repos.map((repo) => decodeTimes(kept.get(repo), delta.at) as Board),
    };
  }
}
