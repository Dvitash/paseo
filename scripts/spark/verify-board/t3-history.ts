// Read-only Paseo history for T3's Projects board: a project's past orchestrators (hubs) and
// worker chats, listed with `paseo ls` by the labels verify stamps on them and read with
// `paseo logs --json`. It never sends, resumes, archives or starts anything; a chat is read
// only when the daemon can serve its timeline without starting the agent (`readable`).
import { execFile } from "node:child_process";
import { homedir } from "node:os";
import { join } from "node:path";

const AGENT_ID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const REPO = /^[A-Za-z0-9][\w.-]{0,99}$/;
const LIST_LIMIT = 30;
const LIST_MAX = 100;
const READ_LIMIT = 80;
const READ_MAX = 200;
// How far back a read may page: the newest this many timeline entries of a chat.
export const DEPTH_MAX = 2000;
const TEXT_MAX = 20_000;
const QUERY_MAX = 200;

// verify_role → which side of the board the chat belongs to.
const ROLES: Record<string, HistoryRole> = {
  hub: "hub",
  "hub-side": "hub",
  slice: "worker",
  spawn: "worker",
  resume: "worker",
};

export type HistoryRole = "hub" | "worker";

export interface HistoryChat {
  id: string;
  title: string;
  role: HistoryRole;
  kind: string; // verify's own role label: hub, hub-side, slice, spawn, resume
  slice: string | null;
  provider: string;
  status: string;
  archived: boolean;
  createdAt: string;
  updatedAt: string;
  lastMessageAt: string | null;
  cwd: string;
  readable: boolean;
}

export interface HistoryListResult {
  repo: string;
  total: number;
  offset: number;
  next: number | null;
  chats: HistoryChat[];
}

export interface HistoryEntry {
  kind: "user" | "assistant" | "thought" | "tool" | "error" | "note";
  text: string;
  tool?: string;
  status?: string;
}

export interface HistoryReadResult {
  chat: HistoryChat;
  page: number;
  more: boolean;
  entries: HistoryEntry[];
}

type Obj = Record<string, unknown>;

function isObj(value: unknown): value is Obj {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function text(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function clip(value: string): string {
  return value.length > TEXT_MAX
    ? `${value.slice(0, TEXT_MAX)}\n… (${value.length - TEXT_MAX} more characters)`
    : value;
}

function count(value: unknown, name: string, fallback: number, max: number): number {
  if (value === undefined || value === null) return fallback;
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0 || value > max)
    throw new Error(`${name} must be a whole number from 0 to ${max}`);
  return value;
}

function repoOf(input: Obj): string {
  const repo = input.repo;
  if (typeof repo !== "string" || !REPO.test(repo)) throw new Error("repo must be a project name");
  return repo;
}

// The paseo CLI verify uses (VERIFY_PASEO overrides it, as for verify), on this machine's
// daemon and never as the calling agent: a top-level client, not a subagent of anything.
function paseo(args: readonly string[], timeoutMs: number): Promise<unknown> {
  const home = homedir();
  const env: NodeJS.ProcessEnv = { ...process.env };
  for (const key of ["PASEO_AGENT_ID", "PASEO_AGENT_CWD", "PASEO_WORKSPACE_ID", "PASEO_HOST"])
    delete env[key];
  env.PASEO_HOME = process.env.PASEO_HOME || join(home, ".paseo");
  env.PATH = `${join(home, ".local/opt/node/bin")}:${process.env.PATH ?? ""}`;
  const file = process.env.VERIFY_PASEO || join(home, ".local/opt/paseo-own/bin/paseo");
  const { promise, resolve, reject } = Promise.withResolvers<unknown>();
  execFile(
    file,
    args,
    { env, cwd: home, timeout: timeoutMs, maxBuffer: 64 << 20, encoding: "utf8" },
    (error, stdout, stderr) => {
      const out = stdout.trim();
      let parsed: unknown;
      try {
        parsed = out ? JSON.parse(out) : null;
      } catch {
        parsed = undefined;
      }
      if (!error && parsed !== undefined) return resolve(parsed);
      const said = isObj(parsed) && isObj(parsed.error) ? text(parsed.error.message) : "";
      const first = (said || stderr.trim() || out || error?.message || "no JSON")
        .split("\n")
        .find(Boolean);
      reject(new Error(`paseo ${args[0]}: ${first}`));
    },
  );
  return promise;
}

// The daemon serves a timeline without starting anything when the agent is loaded, has a
// stored timeline (a user message is only recorded once its timeline row is committed), or is
// an archived OMP chat (read from its session file by a history session that cannot run a
// turn). Any other chat it would resume to read, so it stays listed but closed.
function readable(agent: Obj): boolean {
  if (agent.status !== "closed") return true;
  if (text(agent.lastUserMessageAt)) return true;
  return Boolean(agent.archivedAt) && /^omp(\/|$)/.test(text(agent.provider));
}

function toChat(agent: Obj, repo: string): HistoryChat | null {
  const labels = isObj(agent.labels) ? agent.labels : {};
  const kind = text(labels.verify_role);
  const role = ROLES[kind];
  const id = text(agent.id);
  if (!role || labels.verify !== "1" || labels.verify_repo !== repo || !AGENT_ID.test(id))
    return null;
  const slice = text(labels.verify_slice) || null;
  const name = text(agent.name);
  return {
    id,
    title: name && name !== "-" ? name : (slice ?? (role === "hub" ? "Orchestrator" : "Worker")),
    role,
    kind,
    slice,
    provider: text(agent.provider),
    status: text(agent.status),
    archived: Boolean(agent.archivedAt),
    createdAt: text(agent.createdAt),
    updatedAt: text(agent.updatedAt),
    lastMessageAt: text(agent.lastUserMessageAt) || null,
    cwd: text(agent.cwd),
    readable: readable(agent),
  };
}

// Every verify chat of `repo`, archived ones included, newest activity first.
async function chatsOf(repo: string): Promise<HistoryChat[]> {
  const listed = await paseo(
    ["ls", "-a", "-g", "--label", "verify=1", "--label", `verify_repo=${repo}`, "--json"],
    30_000,
  );
  if (!Array.isArray(listed)) throw new Error("paseo ls: no agent list");
  const chats = listed.flatMap((agent) => (isObj(agent) ? (toChat(agent, repo) ?? []) : []));
  const at = (chat: HistoryChat) => Date.parse(chat.lastMessageAt ?? chat.updatedAt) || 0;
  return chats.sort((a, b) => at(b) - at(a));
}

// input: { repo, role?: "hub" | "worker" | "all", query?, offset?, limit? }
export async function historyList(input: unknown): Promise<HistoryListResult> {
  if (!isObj(input)) throw new Error("history.list takes { repo }");
  const repo = repoOf(input);
  const role = input.role ?? "all";
  if (role !== "all" && role !== "hub" && role !== "worker")
    throw new Error("role must be hub, worker or all");
  const query = text(input.query).trim().toLowerCase().slice(0, QUERY_MAX);
  const offset = count(input.offset, "offset", 0, 100_000);
  const limit = Math.max(1, count(input.limit, "limit", LIST_LIMIT, LIST_MAX));
  const chats = (await chatsOf(repo)).filter(
    (chat) =>
      (role === "all" || chat.role === role) &&
      (!query ||
        [chat.title, chat.slice ?? "", chat.id].some((field) =>
          field.toLowerCase().includes(query),
        )),
  );
  const next = offset + limit < chats.length ? offset + limit : null;
  return { repo, total: chats.length, offset, next, chats: chats.slice(offset, offset + limit) };
}

function toolSummary(item: Obj): string {
  const detail = isObj(item.detail) ? item.detail : {};
  const said =
    text(detail.command) ||
    text(detail.filePath) ||
    text(detail.query) ||
    text(detail.url) ||
    text(detail.description) ||
    text(detail.label) ||
    text(detail.text);
  const failed =
    item.status === "failed" && item.error
      ? `\n${typeof item.error === "string" ? item.error : JSON.stringify(item.error)}`
      : "";
  return said + failed;
}

function toEntry(item: unknown): HistoryEntry | null {
  if (!isObj(item)) return null;
  switch (item.type) {
    case "user_message":
      return { kind: "user", text: clip(text(item.text)) };
    case "assistant_message":
      return { kind: "assistant", text: clip(text(item.text)) };
    case "reasoning":
      return { kind: "thought", text: clip(text(item.text)) };
    case "tool_call":
      return {
        kind: "tool",
        tool: text(item.name),
        status: text(item.status),
        text: clip(toolSummary(item)),
      };
    case "error":
      return { kind: "error", text: clip(text(item.message)) };
    case "notification":
      return { kind: "note", text: clip(text(item.message)) };
    case "todo":
      return {
        kind: "note",
        text: clip(
          (Array.isArray(item.items) ? item.items : [])
            .map((task) =>
              isObj(task) ? `${task.completed ? "[x]" : "[ ]"} ${text(task.text)}` : "",
            )
            .join("\n"),
        ),
      };
    case "compaction":
      return item.status === "completed" ? { kind: "note", text: "Context compacted" } : null;
    default:
      return null;
  }
}

// input: { repo, id, page?, limit? }. Page 0 is the newest `limit` timeline entries, page 1 the
// ones before them, and so on back to DEPTH_MAX; entries come oldest first within a page.
export async function historyRead(input: unknown): Promise<HistoryReadResult> {
  if (!isObj(input)) throw new Error("history.read takes { repo, id }");
  const repo = repoOf(input);
  const id = input.id;
  if (typeof id !== "string" || !AGENT_ID.test(id)) throw new Error("id must be a Paseo agent id");
  const page = count(input.page, "page", 0, DEPTH_MAX);
  const limit = Math.max(1, count(input.limit, "limit", READ_LIMIT, READ_MAX));
  const want = (page + 1) * limit;
  if (want > DEPTH_MAX) throw new Error(`History reaches back ${DEPTH_MAX} entries at most`);
  // The id must be one of this project's chats: never read another project's agent.
  const chat = (await chatsOf(repo)).find((c) => c.id === id);
  if (!chat) throw new Error("No such chat in this project's history");
  if (!chat.readable)
    throw new Error("Paseo would have to start this chat to read it; open it in Paseo instead");
  const logs = await paseo(["logs", id, "--tail", String(want + 1), "--json"], 60_000);
  const items = isObj(logs) && Array.isArray(logs.items) ? logs.items : [];
  // One more than asked shows whether older entries exist past this page.
  const end = Math.max(0, items.length - page * limit);
  const start = Math.max(0, end - limit);
  return {
    chat,
    page,
    more: start > 0 && want < DEPTH_MAX,
    entries: items.slice(start, end).flatMap((item) => toEntry(item) ?? []),
  };
}
