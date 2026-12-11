/* oxlint-disable max-depth, no-nested-ternary, promise/always-return */
import { execFile } from "node:child_process";
import { mkdir, readdir, readFile, rename, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

function execFileNoStdin(
  file: string,
  args: string[],
  options: { timeout?: number; maxBuffer?: number },
): Promise<{ stdout: string; stderr: string }> {
  const { promise, resolve, reject } = Promise.withResolvers<{ stdout: string; stderr: string }>();
  const child = execFile(file, args, options, (err, stdout, stderr) => {
    if (err) reject(err);
    else resolve({ stdout: String(stdout), stderr: String(stderr) });
  });
  child.stdin?.end();
  return promise;
}

const HOME = homedir();
const OMP_BIN = join(HOME, ".local", "bin", "omp");
const PASEO_BIN = join(HOME, ".local", "opt", "paseo-own", "bin", "paseo");
const OMP_CONFIG_PATH = join(HOME, ".omp", "agent", "config.yml");
const OMP_HISTORY_DB = join(HOME, ".omp", "agent", "history.db");
const PASEO_HOME = process.env.PASEO_HOME || join(HOME, ".paseo");
const PASEO_AGENTS_DIR = join(PASEO_HOME, "agents");
const TITLE_CACHE_PATH = join(HOME, ".cache", "verify", "omp-paseo-titles.json");

const FALLBACK_TINY_MODEL = "anthropic/claude-haiku-5-5";
const FALLBACK_GRACE_MS = 15_000;
const FAILED_RETRY_MS = 5 * 60_000;
const MAX_CONCURRENT_GENERATIONS = 2;

const TITLE_PROMPT_PREFIX = [
  "Generate a concise session title for the user request below.",
  'Reply with ONLY one XML tag in this exact format: <title emoji="X" code="CODE">Short title</title>',
  "- emoji: one relevant standard emoji",
  "- code: a 2-6 character uppercase ASCII tag (letters/digits), never longer than 6 characters, e.g. PASEO, UIFMT, SORT",
  "- Short title: 3-6 words, sentence case, no quotes or trailing period",
  "",
].join("\n");
const LOW_SIGNAL: Record<string, true> = {
  hi: true,
  hii: true,
  hey: true,
  hello: true,
  yo: true,
  sup: true,
  ok: true,
  okay: true,
  k: true,
  yes: true,
  yeah: true,
  yep: true,
  no: true,
  nope: true,
  thanks: true,
  thank: true,
  thx: true,
  ty: true,
  please: true,
  pls: true,
  sure: true,
  cool: true,
  nice: true,
  great: true,
  test: true,
  testing: true,
  ping: true,
  pong: true,
  hmm: true,
  uh: true,
  um: true,
};

const TITLE_TAG_RE = /<title(\s[^>]*?)?>([\s\S]*?)<\/title>/i;
const ATTR_RE = /(\w+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g;
const CODE_RE = /^[A-Z0-9]{2,6}$/;
const EMOJI_RE = /^\p{Extended_Pictographic}(?:\uFE0F|\u200D\p{Extended_Pictographic})*$/u;

interface AgentMeta {
  agentId: string;
  sessionId: string;
  sessionFile: string | null;
  paseoTitle: string | null;
  lastUserMessageAt: number | null;
  isVerify: boolean;
}

interface TitleCache {
  generated: Record<string, string>;
  synced: Record<string, string>;
}

let cacheState: TitleCache | null = null;
let cacheWriteChain: Promise<void> = Promise.resolve();
const generatingSessions = new Set<string>();
const failedGenerationAt = new Map<string, number>();
const syncingAgents = new Set<string>();
let activeGenerations = 0;

async function readOmpModelRole(role: string): Promise<string | null> {
  try {
    const raw = await readFile(OMP_CONFIG_PATH, "utf8");
    const lines = raw.split(/\r?\n/);
    let inModelRoles = false;
    const roleRe = new RegExp(`^\\s+${role}:\\s*["']?([^"'\\s#]+)["']?`);
    for (const line of lines) {
      if (/^modelRoles:\s*$/.test(line)) {
        inModelRoles = true;
        continue;
      }
      if (inModelRoles) {
        if (/^\S/.test(line)) break;
        const m = line.match(roleRe);
        if (m?.[1]) {
          // Strip optional :effort suffix (e.g. anthropic/claude-opus-5-5:auto -> anthropic/claude-opus-5-5)
          return m[1].replace(/:[^:/]+$/, "");
        }
      }
    }
  } catch {
    // Ignore missing/unreadable config
  }
  return null;
}

export async function readOmpDefaultModel(): Promise<{ model: string | null }> {
  return { model: await readOmpModelRole("default") };
}

async function loadTitleCache(): Promise<TitleCache> {
  if (cacheState) return cacheState;
  try {
    const raw = await readFile(TITLE_CACHE_PATH, "utf8");
    const parsed = JSON.parse(raw) as Partial<TitleCache>;
    cacheState = {
      generated:
        parsed.generated && typeof parsed.generated === "object" ? { ...parsed.generated } : {},
      synced: parsed.synced && typeof parsed.synced === "object" ? { ...parsed.synced } : {},
    };
  } catch {
    cacheState = { generated: {}, synced: {} };
  }
  return cacheState;
}

function saveTitleCache(): void {
  if (!cacheState) return;
  const snapshot = JSON.stringify(cacheState, null, 2);
  cacheWriteChain = cacheWriteChain
    .then(async () => {
      await mkdir(dirname(TITLE_CACHE_PATH), { recursive: true });
      const tmp = `${TITLE_CACHE_PATH}.tmp-${process.pid}-${Date.now()}`;
      await writeFile(tmp, snapshot, "utf8");
      await rename(tmp, TITLE_CACHE_PATH);
    })
    .catch(() => {});
}

async function resolveAgentMetas(agentIds: string[]): Promise<Map<string, AgentMeta>> {
  const result = new Map<string, AgentMeta>();
  if (agentIds.length === 0) return result;
  const remaining = new Set(agentIds);

  let subdirs: string[] = [];
  try {
    const entries = await readdir(PASEO_AGENTS_DIR, { withFileTypes: true });
    subdirs = entries.filter((e) => e.isDirectory()).map((e) => e.name);
  } catch {
    return result;
  }

  // Check "tmp" first since ad-hoc agents live there.
  subdirs.sort((a, b) => (a === "tmp" ? -1 : b === "tmp" ? 1 : a.localeCompare(b)));

  for (const dir of subdirs) {
    if (remaining.size === 0) break;
    await Promise.all(
      [...remaining].map(async (agentId) => {
        try {
          const raw = await readFile(join(PASEO_AGENTS_DIR, dir, `${agentId}.json`), "utf8");
          const parsed = JSON.parse(raw) as {
            provider?: string;
            title?: string | null;
            lastUserMessageAt?: string | null;
            labels?: Record<string, string>;
            runtimeInfo?: { sessionId?: string };
            persistence?: { sessionId?: string; nativeHandle?: string };
          };
          if (parsed.provider && parsed.provider !== "omp") {
            remaining.delete(agentId);
            return;
          }
          const sid = parsed.runtimeInfo?.sessionId ?? parsed.persistence?.sessionId;
          if (sid && /^[A-Za-z0-9_-]+$/.test(sid)) {
            const ts = parsed.lastUserMessageAt ? Date.parse(parsed.lastUserMessageAt) : NaN;
            result.set(agentId, {
              agentId,
              sessionId: sid,
              sessionFile:
                typeof parsed.persistence?.nativeHandle === "string"
                  ? parsed.persistence.nativeHandle
                  : null,
              paseoTitle: typeof parsed.title === "string" ? parsed.title.trim() || null : null,
              lastUserMessageAt: Number.isFinite(ts) ? ts : null,
              isVerify: parsed.labels?.verify === "1",
            });
            remaining.delete(agentId);
          }
        } catch {
          // Not in this subdir
        }
      }),
    );
  }
  return result;
}

async function queryHistoryDbTitles(sessionIds: string[]): Promise<Map<string, string>> {
  const titleBySession = new Map<string, string>();
  if (sessionIds.length === 0) return titleBySession;
  try {
    const inClause = sessionIds.map((id) => `'${id}'`).join(",");
    const sql = `SELECT session_id, title FROM session_titles WHERE session_id IN (${inClause});`;
    const { stdout } = await execFileAsync(
      "sqlite3",
      ["-readonly", OMP_HISTORY_DB, "-separator", "\t", sql],
      {
        timeout: 3000,
      },
    );
    for (const line of stdout.split(/\r?\n/)) {
      const tab = line.indexOf("\t");
      if (tab === -1) continue;
      const sid = line.slice(0, tab).trim();
      const title = line.slice(tab + 1).trim();
      if (sid && title) titleBySession.set(sid, title);
    }
  } catch {
    // Ignore sqlite errors
  }
  return titleBySession;
}

function isLowSignal(text: string): boolean {
  const words = text.toLowerCase().match(/[\p{L}\p{N}]+/gu);
  if (!words || words.length === 0) return true;
  return words.every((w) => Object.prototype.hasOwnProperty.call(LOW_SIGNAL, w) || /^\d+$/.test(w));
}

function extractMessageText(content: unknown): string {
  if (typeof content === "string") return content.trim();
  if (!Array.isArray(content)) return "";
  const parts: string[] = [];
  for (const part of content) {
    if (
      part &&
      typeof part === "object" &&
      "type" in part &&
      part.type === "text" &&
      "text" in part &&
      typeof part.text === "string"
    ) {
      parts.push(part.text);
    }
  }
  return parts.join(" ").trim();
}

async function readFirstUserPrompt(
  sessionFile: string | null,
  fallbackTitle: string | null,
): Promise<string | null> {
  if (sessionFile) {
    try {
      const raw = await readFile(sessionFile, "utf8");
      const lines = raw.split(/\r?\n/);
      // Scan head lines (user prompt is near the start of the session).
      const limit = Math.min(lines.length, 80);
      for (let i = 0; i < limit; i++) {
        const line = lines[i];
        if (!line || !line.includes('"user"')) continue;
        try {
          const entry = JSON.parse(line) as {
            type?: string;
            message?: { role?: string; content?: unknown };
          };
          if (entry.type === "message" && entry.message?.role === "user") {
            const text = extractMessageText(entry.message.content);
            if (text && !isLowSignal(text)) {
              return text.slice(0, 1200);
            }
          }
        } catch {
          // Ignore malformed line
        }
      }
    } catch {
      // Fall back to Paseo title if session file unreadable
    }
  }
  if (fallbackTitle && !isLowSignal(fallbackTitle)) {
    return fallbackTitle.slice(0, 600);
  }
  return null;
}

function parseCardTitle(reply: string): string | null {
  const match = TITLE_TAG_RE.exec(reply);
  if (!match) return null;
  const attrs: Record<string, string> = {};
  for (const m of (match[1] ?? "").matchAll(ATTR_RE)) {
    attrs[m[1].toLowerCase()] = (m[2] ?? m[3] ?? "").trim();
  }
  const body = match[2]
    .replace(/\s+/g, " ")
    .replace(/^["'`]+|["'`]+$/g, "")
    .replace(/\.+$/, "")
    .trim();
  if (!body || body.length > 90) return null;
  const code = attrs.code?.toUpperCase();
  const emoji = attrs.emoji;
  if (emoji && code && CODE_RE.test(code) && EMOJI_RE.test(emoji)) {
    return `${emoji} ${code}: ${body}`;
  }
  return body;
}

function syncPaseoAgentTitle(agentId: string, title: string, cache: TitleCache): void {
  if (syncingAgents.has(agentId)) return;
  syncingAgents.add(agentId);
  void execFileAsync(PASEO_BIN, ["agent", "update", agentId, "--name", title], {
    env: { ...process.env, PASEO_HOME },
    timeout: 10_000,
  })
    .then(() => {
      cache.synced[agentId] = title;
      saveTitleCache();
    })
    .catch(() => {
      // Non-fatal: sidebar still displays the title via omp.agent-titles RPC.
    })
    .finally(() => {
      syncingAgents.delete(agentId);
    });
}

function scheduleFallbackTitle(meta: AgentMeta, cache: TitleCache): void {
  const { sessionId, agentId } = meta;
  if (generatingSessions.has(sessionId)) return;
  if (activeGenerations >= MAX_CONCURRENT_GENERATIONS) return;
  const lastFailed = failedGenerationAt.get(sessionId);
  if (lastFailed !== undefined && Date.now() - lastFailed < FAILED_RETRY_MS) return;

  generatingSessions.add(sessionId);
  activeGenerations++;
  void (async () => {
    try {
      const promptText = await readFirstUserPrompt(meta.sessionFile, meta.paseoTitle);
      if (!promptText) {
        failedGenerationAt.set(sessionId, Date.now());
        return;
      }
      const tinyModel = (await readOmpModelRole("tiny")) ?? FALLBACK_TINY_MODEL;
      const fullPrompt = `${TITLE_PROMPT_PREFIX}<user>\n${promptText}\n</user>`;
      const { stdout } = await execFileNoStdin(
        OMP_BIN,
        [
          "-p",
          "--no-session",
          "--no-tools",
          "--no-skills",
          "--no-title",
          "--model",
          tinyModel,
          fullPrompt,
        ],
        { timeout: 25_000, maxBuffer: 1 << 20 },
      );
      const title = parseCardTitle(stdout);
      if (!title) {
        failedGenerationAt.set(sessionId, Date.now());
        return;
      }
      cache.generated[sessionId] = title;
      saveTitleCache();
      syncPaseoAgentTitle(agentId, title, cache);
    } catch {
      failedGenerationAt.set(sessionId, Date.now());
    } finally {
      generatingSessions.delete(sessionId);
      activeGenerations = Math.max(0, activeGenerations - 1);
    }
  })();
}

export async function readOmpAgentTitles({
  agentIds,
}: {
  agentIds: string[];
}): Promise<{ titles: Record<string, string> }> {
  const titles: Record<string, string> = {};
  const metas = await resolveAgentMetas(agentIds);
  const nonVerify = [...metas.values()].filter((m) => !m.isVerify);
  const sessionIds = [...new Set(nonVerify.map((m) => m.sessionId))];
  if (sessionIds.length === 0) return { titles };

  const [dbTitles, cache] = await Promise.all([queryHistoryDbTitles(sessionIds), loadTitleCache()]);

  const now = Date.now();
  for (const meta of nonVerify) {
    const resolved = dbTitles.get(meta.sessionId) ?? cache.generated[meta.sessionId] ?? null;
    if (resolved) {
      // Respect a user's manual rename in Paseo after we already synced this OMP title.
      if (
        cache.synced[meta.agentId] === resolved &&
        meta.paseoTitle &&
        meta.paseoTitle !== resolved
      ) {
        continue;
      }
      titles[meta.agentId] = resolved;
      if (meta.paseoTitle !== resolved && cache.synced[meta.agentId] !== resolved) {
        syncPaseoAgentTitle(meta.agentId, resolved, cache);
      }
    } else if (
      meta.lastUserMessageAt !== null &&
      now - meta.lastUserMessageAt >= FALLBACK_GRACE_MS
    ) {
      // Pre-existing / already-running sessions spawned without paseo-omp-title.ts,
      // or sessions whose in-process title-fork failed.
      scheduleFallbackTitle(meta, cache);
    }
  }

  return { titles };
}
