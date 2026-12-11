/* oxlint-disable promise/always-return */
// Titles an untitled OMP session started by Paseo (rpc / rpc-ui mode, where omp's
// own TUI auto-title is off) the way omp does: from the session's first real user
// prompt, never from the conversation so far. Runs after a turn ends, through a
// one-shot `omp -p` on the tiny model role, and saves the title with
// pi.setSessionName() (session file + ~/.omp/agent/history.db).

import { execFile } from "node:child_process";
import { readFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join } from "node:path";

const TITLE_PROMPT = [
  "Generate a concise session title for the user request below.",
  'Reply with ONLY one XML tag in this exact format: <title emoji="X" code="CODE">Short title</title>',
  "- emoji: one relevant standard emoji",
  "- code: a 2-6 character uppercase ASCII tag (letters/digits), never longer than 6 characters, e.g. PASEO, UIFMT, SORT",
  "- Short title: 3-6 words, sentence case, no quotes or trailing period",
  "",
].join("\n");

const FALLBACK_TINY_MODEL = "anthropic/claude-haiku-5-5";
const OMP_CONFIG = join(homedir(), ".omp", "agent", "config.yml");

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

interface BranchEntry {
  type?: string;
  message?: { role?: string; content?: unknown };
}

interface ExtensionContext {
  agent?: { kind?: string };
  sessionManager?: {
    getSessionId?: () => string | undefined;
    getBranch?: () => BranchEntry[];
  };
}

interface ExtensionApi {
  getSessionName?: () => string | undefined;
  setSessionName?: (name: string) => Promise<unknown>;
  on: (event: string, handler: (event: unknown, ctx: ExtensionContext) => void) => void;
}

function isLowSignal(text: string): boolean {
  const words = text.toLowerCase().match(/[\p{L}\p{N}]+/gu);
  if (!words || words.length === 0) return true;
  return words.every((w) => Object.hasOwn(LOW_SIGNAL, w) || /^\d+$/.test(w));
}

function extractText(content: unknown): string {
  if (typeof content === "string") return content.trim();
  if (!Array.isArray(content)) return "";
  const parts: string[] = [];
  for (const part of content) {
    if (part && typeof part === "object" && part.type === "text" && typeof part.text === "string")
      parts.push(part.text);
  }
  return parts.join(" ").trim();
}

// The session's first user prompt that says something (skips "hi", "ok", ...).
function firstUserPrompt(ctx: ExtensionContext): string | null {
  const branch = ctx.sessionManager?.getBranch?.();
  if (!Array.isArray(branch)) return null;
  for (const entry of branch) {
    if (entry?.type !== "message" || entry.message?.role !== "user") continue;
    const text = extractText(entry.message.content);
    if (text && !isLowSignal(text)) return text.slice(0, 1200);
  }
  return null;
}

function parseCardTitle(reply: string): string | null {
  const match = TITLE_TAG_RE.exec(reply);
  if (!match) return null;
  const attrs: Record<string, string> = {};
  for (const m of (match[1] ?? "").matchAll(ATTR_RE))
    attrs[m[1].toLowerCase()] = (m[2] ?? m[3] ?? "").trim();
  const body = match[2]
    .replace(/\s+/g, " ")
    .replace(/^["'`]+|["'`]+$/g, "")
    .replace(/\.+$/, "")
    .trim();
  if (!body || body.length > 90) return null;
  const code = attrs.code?.toUpperCase();
  const emoji = attrs.emoji;
  return emoji && code && CODE_RE.test(code) && EMOJI_RE.test(emoji)
    ? `${emoji} ${code}: ${body}`
    : body;
}

async function tinyModel(): Promise<string> {
  try {
    const yml = await readFile(OMP_CONFIG, "utf8");
    const m = /^modelRoles:\s*\n(?:[ \t]+.*\n)*?[ \t]+tiny:[ \t]*(\S+)/m.exec(yml);
    if (m) return m[1].replace(/^["']|["']$/g, "");
  } catch {
    // No config: use the fallback.
  }
  return FALLBACK_TINY_MODEL;
}

async function generateTitle(prompt: string): Promise<string | null> {
  const model = await tinyModel();
  const { promise, resolve } = Promise.withResolvers<string | null>();
  const child = execFile(
    "omp",
    [
      "-p",
      "--no-session",
      "--no-tools",
      "--no-skills",
      "--no-title",
      "--model",
      model,
      `${TITLE_PROMPT}<user>\n${prompt}\n</user>`,
    ],
    { timeout: 25_000, maxBuffer: 1 << 20 },
    (error, stdout) => resolve(error ? null : parseCardTitle(String(stdout))),
  );
  // `omp -p` waits for stdin to close before it answers.
  child.stdin?.end();
  return promise;
}

export default function paseoOmpTitle(pi: ExtensionApi): void {
  const tried = new Set<string>();

  pi.on("agent_end", (_event, ctx) => {
    if (typeof pi.getSessionName !== "function" || typeof pi.setSessionName !== "function") return;
    if (pi.getSessionName()?.trim() || ctx?.agent?.kind === "sub") return;
    const sid = ctx.sessionManager?.getSessionId?.();
    if (!sid || tried.has(sid)) return;
    const prompt = firstUserPrompt(ctx);
    if (!prompt) return;
    tried.add(sid);
    void generateTitle(prompt)
      .then(async (title) => {
        if (!title || ctx.sessionManager?.getSessionId?.() !== sid || pi.getSessionName?.()?.trim())
          return;
        await pi.setSessionName?.(title);
      })
      .catch(() => {
        // A missing title never breaks the session; the board's fallback retries.
      });
  });
}
