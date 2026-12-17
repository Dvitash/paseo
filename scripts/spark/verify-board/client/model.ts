import type { Ask, Board, Live, Slice } from "../shared/board";

// The board model of the herdr board (herdr/mods/verify-board/api.js), for the Paseo screens.

export const NEEDS = "needs";
export const PROJECTS = "projects";

export type GameState = "stalled" | "needs" | "working" | "idle";

export const MODELS = [
  { id: "", label: "Router" },
  { id: "anthropic/claude-opus-5-5", label: "Opus" },
  { id: "anthropic/claude-sonnet-5-5", label: "Sonnet" },
  { id: "anthropic/claude-haiku-5-5", label: "Haiku" },
  { id: "antigravity-cli/gemini-4-neon", label: "Neon" },
];

export const THINKING = [
  { id: "", label: "auto" },
  { id: "low", label: "low" },
  { id: "medium", label: "med" },
  { id: "high", label: "high" },
  { id: "xhigh", label: "xhigh" },
];

export const LANDING: Record<string, string> = {
  pending: "Waiting for the main session to land it",
  queued: "Queued to land",
  landing: "Landing…",
  landed: "Landed",
  "needs-agent": "Needs its agent to land",
  handed: "Handed to its agent",
};

// Quick actions the board leaves off (the release has its own flow).
export const HIDDEN_ACTIONS: Record<string, true> = { "cut-release": true };

export function boardName(b: Board): string {
  return b.name || b.repo;
}

// A judge reviews the slice before it is Ready: In progress, never actionable, never stalled.
export function checking(sl: Slice): boolean {
  return sl.status === "checking" && !sl.merged;
}

// A working slice whose agent stopped without posting Ready or a blocker: it waits on Resume.
export function needsResume(sl: Slice): boolean {
  return sl.needs_attention && sl.status === "working" && !sl.merged;
}

// The pane Resume messages, only for a card that needs it.
export function resumePane(sl: Slice): string | null {
  return needsResume(sl) && sl.owner_pane ? sl.owner_pane : null;
}

export function attention(sl: Slice): boolean {
  if (sl.merged && sl.status === "approved") return false;
  if (sl.status === "checking") return false;
  return (
    ["ready", "blocked", "failed", "asking"].includes(sl.status) ||
    needsResume(sl) ||
    Boolean(sl.ask) ||
    Boolean(sl.live?.ask)
  );
}

export function openSlices(b: Board): Slice[] {
  return b.slices.filter((sl) => !sl.merged && sl.status !== "approved");
}

export function hubAsks(b: Board): Ask[] {
  return [b.hub.live?.ask, ...b.hub.sides.map((s) => s.live?.ask)].filter((a): a is Ask =>
    Boolean(a),
  );
}

export function attentionCount(b: Board): number {
  return (
    hubAsks(b).length +
    b.spawns.filter((sp) => sp.live?.ask).length +
    b.slices.filter(attention).length
  );
}

export function hubBusy(b: Board): boolean {
  return Boolean(b.hub.live?.busy) || b.hub.sides.some((s) => s.live?.busy);
}

export function gameState(b: Board): GameState {
  if (b.slices.some((sl) => sl.status === "working" && sl.live?.stale && !needsResume(sl)))
    return "stalled";
  if (attentionCount(b) > 0) return "needs";
  if (
    hubBusy(b) ||
    b.slices.some((sl) => sl.live?.busy || checking(sl)) ||
    b.spawns.some((sp) => sp.live?.busy)
  )
    return "working";
  return "idle";
}

export function inPlay(b: Board): boolean {
  return (
    openSlices(b).length > 0 || b.spawns.length > 0 || hubBusy(b) || (b.idle_s ?? Infinity) < 600
  );
}

// What the game waits on you for, in one line.
export function waitsOn(b: Board): string {
  const ask = hubAsks(b)[0];
  if (ask?.text) return `Asks: ${oneLine(ask.text, 120)}`;
  const count = (status: string) =>
    b.slices.filter((sl) => sl.status === status && !sl.merged).length;
  const resume = b.slices.filter(needsResume).length;
  const parts = [
    count("ready") && `${count("ready")} ready`,
    count("blocked") && `${count("blocked")} blocked`,
    count("failed") && `${count("failed")} failed`,
    resume && `${resume} ${resume === 1 ? "needs" : "need"} attention`,
    (b.slices.some((sl) => sl.ask || sl.live?.ask || sl.status === "asking") ||
      b.spawns.some((sp) => sp.live?.ask)) &&
      "an agent asks",
  ].filter((p): p is string => Boolean(p));
  return parts.join(" · ");
}

// What the orchestrator or the busiest agent is doing, in one line.
export function doing(b: Board): string {
  const live: Live | null | undefined = b.hub.live?.busy
    ? b.hub.live
    : b.slices.find((sl) => sl.live?.busy)?.live;
  return oneLine(live?.intent || live?.said || "", 120);
}

export type SectionId =
  | "asks"
  | "attention"
  | "blocked"
  | "landing"
  | "ready"
  | "working"
  | "approved"
  | "merged"
  | "other";

export const SECTION_TITLES: Record<SectionId, string> = {
  asks: "Asks you",
  attention: "Needs attention",
  blocked: "Blocked or gave up",
  landing: "Landing",
  ready: "Ready to check",
  working: "In progress",
  approved: "Approved, not merged",
  merged: "Merged",
  other: "Other",
};

export const SECTION_ORDER: SectionId[] = [
  "asks",
  "attention",
  "blocked",
  "landing",
  "ready",
  "working",
  "approved",
  "merged",
  "other",
];

export function sectionOf(sl: Slice): SectionId {
  if (sl.status === "checking") return "working";
  if (sl.status === "asking" || sl.ask || sl.live?.ask) return "asks";
  if (sl.status === "blocked" || sl.status === "failed") return "blocked";
  if (sl.status === "approved" && !sl.merged && sl.landing?.state && sl.landing.state !== "landed")
    return "landing";
  if (sl.status === "ready") return "ready";
  if (needsResume(sl)) return "attention";
  if (sl.status === "working") return "working";
  if (sl.status === "approved") return sl.merged ? "merged" : "approved";
  return "other";
}

export function sections(b: Board): { id: SectionId; slices: Slice[] }[] {
  const out = new Map<SectionId, Slice[]>();
  for (const sl of b.slices) {
    const id = sectionOf(sl);
    out.set(id, [...(out.get(id) ?? []), sl]);
  }
  return SECTION_ORDER.flatMap((id) => {
    const slices = out.get(id);
    return slices ? [{ id, slices: id === "merged" ? [...slices].toReversed() : slices }] : [];
  });
}

export interface NeedsGroup {
  board: Board;
  slices: Slice[];
  wait: number;
}

// The games that need you, the longest waiting first.
export function needsGroups(boards: Board[]): NeedsGroup[] {
  return boards
    .filter((b) => attentionCount(b) > 0)
    .map((b) => {
      const slices = b.slices
        .filter(attention)
        .sort((x, y) => (y.updated_ago ?? 0) - (x.updated_ago ?? 0));
      const wait = Math.max(
        0,
        ...slices.map((sl) => sl.updated_ago ?? 0),
        ...hubAsks(b).map((a) => a.ago ?? 0),
      );
      return { board: b, slices, wait };
    })
    .sort((x, y) => y.wait - x.wait);
}

// The terminal an agent of the board runs in (an hc address like "t7"), else null.
export function slicePane(sl: Slice): string | null {
  return sl.live?.pane || sl.ask?.pane || sl.owner_pane || null;
}

export function hubPane(b: Board): string | null {
  return b.hub.pane || b.hub.live?.pane || null;
}

// A pane that is a Paseo agent (its id), not a Herdr terminal: Paseo shows its chat, and it has no terminal.
export function isAgent(pane: string | null): pane is string {
  return (
    pane !== null && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(pane)
  );
}

// The folder a game's terminals open in: its main checkout, else its board folder.
export function gameDir(b: Board): string | null {
  return b.integration?.path || (b.path ? b.path.replace(/\/_media\/verify\.json$/, "") : null);
}

export function oneLine(text: string | null | undefined, max = 200): string {
  const flat = (text ?? "").replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max - 1)}…` : flat;
}

// Markdown as plain text on one line: no bold, code ticks, headings, list marks or link targets.
export function plainText(text: string | null | undefined, max = 1000): string {
  return oneLine(
    (text ?? "")
      .replace(/```[\s\S]*?```/g, " ")
      .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
      .replace(/^\s{0,3}(#{1,6}|[-*+>]|\d+[.)])\s+/gm, "")
      .replace(/(\*\*|__|~~)(?=\S)([^\n]*?\S)\1/g, "$2")
      .replace(/`/g, ""),
    max,
  );
}

export function ago(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined) return "";
  if (seconds < 60) return "just now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ago`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h ago`;
  return `${Math.floor(seconds / 86400)}d ago`;
}

export function dur(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined) return "";
  const s = Math.round(seconds);
  return s < 60
    ? `0:${String(s).padStart(2, "0")}`
    : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

// Seconds as the herdr board shows a duration: 8s, 28m, 1h 5m, 2d.
export function short(seconds: number): string {
  const s = Math.max(0, Math.round(seconds));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) {
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    return m ? `${h}h ${m}m` : `${h}h`;
  }
  return `${Math.floor(s / 86400)}d`;
}

export function plural(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

export function initials(name: string): string {
  return name
    .split(/[\s_-]+|(?=[A-Z][a-z])/)
    .filter(Boolean)
    .slice(0, 2)
    .map((w) => w[0]?.toUpperCase())
    .join("");
}

// Bullets under "## Open asks" in the game's notes.
export function openAsks(notes: string): number {
  const at = notes.search(/^##\s+Open asks/im);
  if (at < 0) return 0;
  const rest = notes.slice(at).split("\n").slice(1);
  const end = rest.findIndex((l) => /^##\s/.test(l));
  return (end < 0 ? rest : rest.slice(0, end)).filter((l) => /^\s*[-*]\s+\S/.test(l)).length;
}
