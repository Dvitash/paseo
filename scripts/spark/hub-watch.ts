/* oxlint-disable complexity, no-nested-ternary */
// What the orchestrator's board watcher (verify-hub.ts) raises, and when.
// Pure: it takes board reads, the hub's acts and a clock, and returns notes,
// so tests/hub-watch.test.ts drives it with snapshots and made-up times.

// A card that needs the orchestrator (blocked, failed, stopped landing) and
// that it has not acted on since the note is raised again this often. A card
// that is checking or ready is the user's: it raises nothing and is never
// reminded. The orchestrator coordinates the work; it does not judge it.
export const REMIND_MS = 5 * 60_000;

// The hub tools that count as acting on a slice: each names it in `slice`.
export const ACTS: Record<string, true> = {
  hub_slice: true,
  hub_approve: true,
  hub_message: true,
  hub_pick: true,
  hub_drop: true,
};

// The parts of `verify board --json` (one board) and _media/sync.json read here.
interface BoardSlice {
  id: string;
  title?: string;
  status: string;
  note?: string;
  updated?: string;
  stale?: boolean;
  stopped?: { ago?: number };
  closed?: { how?: string };
  reopen?: unknown;
  landing?: { state?: string; reason?: string };
  stuck?: boolean;
  stuck_for?: number;
  merged?: unknown;
  owner_pane?: number | string;
  pick?: { ask?: string; options?: { id: string }[] };
  ask?: { text?: string; body?: string; options?: string[] };
  // The second orchestrator's session that spawned it, while that one runs (`verify spawn --by`).
  by?: string;
}
export interface BoardView {
  slices?: BoardSlice[];
  spawns?: { id: string | number; title?: string; pane?: number | string; by?: string }[];
}

// The part of the board one orchestrator watches. The repo's own (`side`
// false) leaves out what a running second orchestrator spawned; a second one
// (`verify hub --side`, session `self`) watches only what it spawned.
export function scoped(
  view: BoardView | undefined,
  side: boolean,
  self?: string,
): BoardView | undefined {
  if (!view) return view;
  const mine = (by?: string) => (side ? !!self && by === self : !by);
  return {
    ...view,
    slices: view.slices?.filter((s) => mine(s.by)),
    spawns: view.spawns?.filter((s) => mine(s.by)),
  };
}
export interface SyncEntry {
  result?: string;
  main?: string;
  at?: number;
  detail?: string;
}

export interface SliceSnap {
  title: string;
  status: string;
  note?: string;
  // When the card last changed (ms), for how long it has waited.
  since?: number;
  stale: boolean;
  // Seconds since its agent ended its turn without posting (`stopped` in verify).
  stopped?: number;
  closed?: string;
  landing?: string;
  reason?: string;
  // Seconds since approval for an approved card not in main past STUCK_S.
  stuck?: number;
  merged: boolean;
  pane?: number | string;
  ask?: string;
  options?: string;
  form?: string;
  formMore?: string;
  // A failed merge of main into it from _media/sync.json: `sync` tells one
  // failure from the next, `syncText` says what failed.
  sync?: string;
  syncText?: string;
}

// What the watcher compares between two reads of the board.
export interface Snap {
  slices: Map<string, SliceSnap>;
  spawns: Map<string, { title: string; pane?: number | string }>;
}

// `act`: the note starts an orchestrator turn.
export type ChangeKind =
  | "blocked"
  | "failed"
  | "landing"
  | "stuck"
  | "stopped"
  | "stale"
  | "asking"
  | "form"
  | "sync"
  | "landed";
export interface Change {
  text: string;
  act: boolean;
  slice?: string;
  kind?: ChangeKind;
}

// The entries under `## Open asks` in the hub notes, lowercased.
export function openAskLines(notes: string | undefined): string[] {
  if (!notes) return [];
  const lines = notes.replace(/<!--[\s\S]*?-->/g, "").split(/\r?\n/);
  const asks: string[] = [];
  let inSection = false;
  for (const raw of lines) {
    const line = raw.trim();
    if (/^##\s+/.test(line)) {
      if (inSection) break;
      if (/^##\s+open asks\b/i.test(line)) inSection = true;
      continue;
    }
    if (!inSection || !line) continue;
    const body = line.replace(/^[-*]\s*/, "").trim();
    if (body && !/^\(?none\)?$/i.test(body)) asks.push(body.toLowerCase());
  }
  return asks;
}

// Whether an open ask waits on this slice: it names the slice's id or title.
const waitsOn = (asks: string[], id: string, title: string) => {
  const i = id.toLowerCase();
  const t = title.toLowerCase();
  return asks.some((a) => a.includes(i) || (t.length >= 6 && a.includes(t)));
};

// A card at the user's checking stage (the judge runs, or it waits for them):
// nothing on it is the orchestrator's to raise.
const checking = (c: { status: string }) => c.status === "checking" || c.status === "ready";

// Drops queued notes that are already stale against the latest snapshot `cur`
// (e.g. a card turned blocked, then its agent got going again before BATCH_MS elapsed).
export function pruneBatch(batch: Change[], cur: Snap | undefined): Change[] {
  if (!cur) return batch;
  return batch.filter((c) => {
    if (!c.slice || !c.kind) return true;
    const s = cur.slices.get(c.slice);
    switch (c.kind) {
      case "blocked":
        return !!s && !s.merged && s.status === "blocked";
      case "failed":
        return !!s && !s.merged && s.status === "failed";
      case "landing":
        return !!s && !s.merged && s.landing === "needs-agent";
      case "stuck":
        return !!s && !s.merged && s.stuck != null;
      case "stopped":
        return !!s && !s.merged && s.status === "working" && s.stopped != null;
      case "stale":
        return !!s && !s.merged && s.status === "working" && s.stale;
      case "asking":
        return !!s && !s.merged && s.status === "asking";
      case "form":
        return !!s && !s.merged && !!s.form && !checking(s);
      case "sync":
        return !!s && !s.merged && !!s.sync && !checking(s);
      default:
        return true;
    }
  });
}

export interface ReadOptions {
  // openAskLines of the hub notes: a landing wakes the orchestrator only when one names the slice.
  asks?: string[];
}

const clip = (s: string, n: number) => {
  const t = s.split(/\s+/).join(" ").trim();
  return t.length > n ? `${t.slice(0, n - 1)}…` : t;
};

// Seconds as a short age: "4m", "2h".
export const ago = (s: number | undefined) =>
  s == null ? "" : s >= 3600 ? `${Math.round(s / 3600)}h` : `${Math.max(1, Math.round(s / 60))}m`;

// A pane id as Tern numbers it (7) or Herdr addresses it ("t7"): digits become
// a number, any other non-empty string stays as is, nothing usable is undefined.
export function normPane(v: number | string | null | undefined): number | string | undefined {
  if (v == null) return undefined;
  if (typeof v === "number") return Number.isFinite(v) ? v : undefined;
  const s = String(v).trim();
  if (!s) return undefined;
  return /^\d+$/.test(s) ? Number(s) : s;
}

// `view` is one board of `verify board --json`; `sync` is _media/sync.json.
export function snapshot(view: BoardView | undefined, sync?: Record<string, SyncEntry>): Snap {
  const slices = new Map<string, SliceSnap>();
  for (const s of view?.slices ?? []) {
    const entry = sync?.[s.id];
    const failed =
      !s.merged && (entry?.result === "conflict" || entry?.result === "checks_failed")
        ? entry
        : undefined;
    const updated = s.updated ? Date.parse(s.updated) : NaN;
    slices.set(s.id, {
      title: s.title || s.id,
      status: s.status,
      note: s.note || undefined,
      since: Number.isFinite(updated) ? updated : undefined,
      stale: !!s.stale,
      stopped: s.stopped ? Number(s.stopped.ago ?? 0) : undefined,
      // No omp runs the session that builds a working slice: what to tell the orchestrator.
      closed: s.closed
        ? `${s.closed.how ?? "it ended"}. ${
            s.reopen
              ? "The board is restoring it, and it goes on with that turn. Check in a minute that it works again, and find what killed it if you can."
              : "Nothing happens on this slice until its session runs again: reopen it with hub_resume and tell it to go on, unless the user closed it on purpose."
          }`
        : undefined,
      landing: s.landing?.state,
      reason: s.landing?.reason,
      stuck: s.stuck ? Number(s.stuck_for ?? 0) : undefined,
      merged: !!s.merged,
      pane: normPane(s.owner_pane),
      ask: s.pick?.ask,
      options: s.pick?.options?.map((o) => o.id).join(", "),
      // The question form its agent waits on in its own tab (omp's `ask`).
      form: s.ask?.text,
      formMore: [
        s.ask?.options?.length ? `choices: ${s.ask.options.join(" | ")}` : "",
        s.ask?.body ?? "",
      ]
        .filter(Boolean)
        .join("; "),
      sync: failed ? `${failed.result}@${failed.main ?? failed.at ?? ""}` : undefined,
      syncText: failed
        ? `merging main (${String(failed.main ?? "").slice(0, 7) || "?"}) gave ${failed.result}${failed.detail ? `: ${clip(String(failed.detail), 160)}` : ""}`
        : undefined,
    });
  }
  const spawns = new Map();
  for (const p of view?.spawns ?? [])
    spawns.set(String(p.id), { title: p.title || String(p.id), pane: normPane(p.pane) });
  return { slices, spawns };
}

const named = (id: string, c: SliceSnap) => `${id} (${c.title})`;

// What a card waits on the orchestrator for, by priority; none for a card that
// is the user's (asking, checking, ready, approved and landing) or still at work.
function need(c: SliceSnap): string | undefined {
  if (c.merged || checking(c)) return undefined;
  if (c.landing === "needs-agent") return "landing";
  if (["blocked", "failed"].includes(c.status)) return c.status;
  return undefined;
}

const stuckText = (c: SliceSnap) =>
  `stuck: approved ${ago(c.stuck)} ago and still not in main; landing ${c.landing ?? "not started"}${c.reason ? `: ${c.reason}` : ""}`;

const stoppedText = (c: SliceSnap) =>
  `its agent ended its turn ${ago(c.stopped)} ago without posting ready, blocked or failed, and its session sits idle with nothing to wake it`;

// Why a card first seen in this state waits on someone, or undefined.
function waiting(c: SliceSnap): string | undefined {
  if (checking(c)) return undefined;
  const why: string[] = [];
  if (c.landing === "needs-agent" && !c.merged)
    why.push(`stopped landing${c.reason ? `: ${c.reason}` : ""}`);
  if (c.stuck != null) why.push(stuckText(c));
  if (c.status === "blocked") why.push(`blocked${c.note ? `: ${c.note}` : ""}`);
  else if (c.status === "failed") why.push(`failed${c.note ? `: ${c.note}` : ""}`);
  if (c.closed) why.push(`session closed: ${c.closed}`);
  else if (c.stopped != null) why.push(stoppedText(c));
  else if (c.stale) why.push("stalled: no activity for a while");
  return why.length ? why.join("; ") : undefined;
}

// Notes for the slices seen in both reads.
export function changes(prev: Snap, cur: Snap, opts?: ReadOptions): Change[] {
  const out: Change[] = [];
  const note = (text: string, act = false, slice?: string, kind?: ChangeKind) =>
    out.push(slice && kind ? { text, act, slice, kind } : { text, act });
  // A spawn that left the board because a slice now owns its tab became that
  // slice (the slice may have shown up a read earlier, before it owned the tab).
  for (const [sid, sp] of prev.spawns) {
    if (cur.spawns.has(sid) || sp.pane == null) continue;
    const slice = [...cur.slices].find(([, c]) => c.pane === sp.pane);
    if (slice && !checking(slice[1]))
      note(`Spawn "${sp.title}" started slice ${slice[0]} (${slice[1].title}).`);
  }
  const asks = opts?.asks ?? [];
  for (const [id, c] of cur.slices) {
    const p = prev.slices.get(id);
    if (!p || checking(c)) continue;
    const name = named(id, c);
    if ((c.merged && !p.merged) || (c.landing === "landed" && p.landing !== "landed")) {
      note(`${name} landed.`, waitsOn(asks, id, c.title), id, "landed");
    } else if (c.landing === "needs-agent" && p.landing !== "needs-agent") {
      note(`${name} stopped landing${c.reason ? `: ${c.reason}` : ""}.`, true, id, "landing");
    } else if (c.status !== p.status) {
      if (c.status === "blocked")
        note(`${name} is blocked${c.note ? `: ${c.note}` : ""}.`, true, id, "blocked");
      else if (c.status === "failed")
        note(`${name} failed${c.note ? `: ${c.note}` : ""}.`, true, id, "failed");
      else if (c.status === "approved") note(`${name} was approved.`);
      else if (c.status === "asking")
        note(
          `${name} asks the user: "${c.ask ?? ""}" (options ${c.options ?? "?"}). The user answers on its card.`,
          true,
          id,
          "asking",
        );
      else if (p.status === "asking" && c.status === "working")
        note(`${name}: the user answered its question.`);
    }
    if (c.stuck != null && p.stuck == null && !c.merged) {
      note(
        `${name} is ${stuckText(c)}. Find out why (hub_slice) and get its owner session to finish the landing, or tell the user.`,
        true,
        id,
        "stuck",
      );
    }
    if (c.closed && !p.closed)
      note(`${name}'s session is closed while the slice is still working: ${c.closed}`, true);
    else if (c.stopped != null && p.stopped == null) {
      note(
        `${name} has stopped: ${stoppedText(c)}. Read it (hub_slice), then message it (hub_message) to post its card or go on.`,
        true,
        id,
        "stopped",
      );
    } else if (c.stale && !p.stale)
      note(`${name} has stalled: no activity for a while.`, true, id, "stale");
    if (c.form && (c.form !== p.form || checking(p))) {
      note(
        `${name} waits on a question form in its own tab, which the user does not watch: "${c.form}"${c.formMore ? ` (${c.formMore})` : ""}. The board shows it under Needs you, with a button that opens that tab. Tell the user what it asks, now. It reads no hub_message until the form is answered there.`,
        true,
        id,
        "form",
      );
    }
    if (c.sync && (c.sync !== p.sync || checking(p))) {
      note(
        `Main did not merge into ${name}: ${c.syncText}. Message only that slice (hub_message) to merge main and fix it.`,
        true,
        id,
        "sync",
      );
    }
  }
  return out;
}

interface Wait {
  need: string;
  since: number;
  last: number;
}

// The watcher's memory: the last read, the cards waiting on the orchestrator
// and when it last acted on each slice.
export class Watch {
  prev?: Snap;
  waits = new Map<string, Wait>();
  actedAt = new Map<string, number>();

  // The orchestrator acted on `slice` at `at` (ms): it called one of ACTS on it.
  acted(slice: string, at: number) {
    if (at > (this.actedAt.get(slice) ?? -Infinity)) this.actedAt.set(slice, at);
  }

  private handled(id: string, w: Wait) {
    return (this.actedAt.get(id) ?? -Infinity) >= w.since;
  }

  // One read of the board at `now` (ms): the notes it raises. The first read
  // raises every card already waiting in one note, and a slice first seen
  // later raises its own when it waits.
  read(cur: Snap, now: number, opts?: ReadOptions): Change[] {
    const first = !this.prev;
    const out = first ? [] : changes(this.prev!, cur, opts);
    const started: string[] = [];
    let startAct = false;
    // A card that left the board (dropped, retired, or a pseudo-slice such as
    // unpushed-main-<sha> whose commits moved off main) waits on no one, and
    // no hub tool can act on it any more.
    for (const id of this.waits.keys()) if (!cur.slices.has(id)) this.waits.delete(id);
    for (const [id, c] of cur.slices) {
      const seen = !first && this.prev!.slices.has(id);
      const n = need(c);
      const w = this.waits.get(id);
      if (!n) this.waits.delete(id);
      else if (!w || w.need !== n) {
        // A card first seen waits since it last changed; one that changed
        // between reads, since now, the note about it.
        this.waits.set(id, {
          need: n,
          since: seen ? now : Math.min(c.since ?? now, now),
          last: now,
        });
      }
      if (seen) continue;
      const why = waiting(c);
      if (!why) continue;
      const wait = this.waits.get(id);
      const done = wait && this.handled(id, wait);
      const age = c.since != null ? `, waiting ${ago(Math.max(0, (now - c.since) / 1000))}` : "";
      const line = `${named(id, c)}: ${why}${age}${done ? " (you acted on it since; leave it unless something changed)" : ""}`;
      if (first) {
        started.push(line);
        startAct ||= !done;
      } else {
        const kind = wait?.need as ChangeKind | undefined;
        out.push(
          kind
            ? {
                text: `New on the board and already waiting: ${line}.`,
                act: !done,
                slice: id,
                kind,
              }
            : { text: `New on the board and already waiting: ${line}.`, act: !done },
        );
      }
    }
    if (started.length)
      out.unshift({
        text: `Waiting when I started:\n${started.map((l) => `  - ${l}`).join("\n")}`,
        act: startAct,
      });
    this.prev = cur;
    return out;
  }

  // Reminders due at `now`: each waiting card nobody acted on since its note,
  // once per REMIND_MS.
  remind(now: number): Change[] {
    const out: Change[] = [];
    for (const [id, w] of this.waits) {
      if (this.handled(id, w) || now - w.last < REMIND_MS) continue;
      w.last = now;
      const c = this.prev?.slices.get(id);
      const state = w.need === "landing" ? "with its landing stopped" : w.need;
      out.push({
        text: `${c ? named(id, c) : id} has waited ${ago((now - w.since) / 1000)} ${state}, and nobody has opened it since the note: no hub_slice, hub_message, hub_approve, hub_pick or hub_drop on it. Handle it now.`,
        act: true,
        slice: id,
        kind: w.need as ChangeKind,
      });
    }
    return out;
  }
}

// Seeds `watch` with the hub acts in a session's entries (omp's
// sessionManager.getBranch()), so a restarted orchestrator does not get
// reminded of a card it already handled. Only calls that succeeded count.
interface Entry {
  type?: string;
  timestamp?: string;
  message?: {
    role?: string;
    content?: unknown;
    toolCallId?: string;
    toolName?: string;
    isError?: boolean;
  };
}
interface Call {
  type?: string;
  id?: string;
  name?: string;
  arguments?: { slice?: unknown };
}
export function seedActs(watch: Watch, entries: Entry[]) {
  const calls = new Map<string, string>();
  for (const e of entries ?? []) {
    const m = e?.type === "message" ? e.message : undefined;
    if (m?.role === "assistant" && Array.isArray(m.content)) {
      for (const b of m.content as Call[]) {
        if (
          b?.type === "toolCall" &&
          b.id &&
          b.name &&
          ACTS[b.name] &&
          typeof b.arguments?.slice === "string"
        )
          calls.set(b.id, b.arguments.slice);
      }
    } else if (m?.role === "toolResult" && m.toolCallId && calls.has(m.toolCallId) && !m.isError) {
      const at = Date.parse(e.timestamp ?? "");
      if (Number.isFinite(at)) watch.acted(calls.get(m.toolCallId)!, at);
    }
  }
}
