// Routing hints for a concrete request. Only filenames come from git; the current
// digest already has both the open cards (including other hubs') and the notes.
import { execFile } from "node:child_process";
import { promisify } from "node:util";

const ACTION =
  /\b(?:add|build|change|create|fix|implement|improve|make|move|reduce|refactor|remove|rename|replace|redesign|rework|spawn|tweak|update|adjust|increase|decrease|disable|enable|hide|restore|support|wire)\b/i;
const SYMPTOM =
  /\b(?:broken|bug|crashes|crashing|fails|failing|missing|stuck|doesn't work|not working|not showing)\b/i;
const IGNORE = new Set(
  "the and for with from that this these those can could would you please want need should like have just more when after before into all our how what why there here about also still now not new file files code src lua luau tsx slice agent game project board verify feature request issue problem work working doing".split(
    " ",
  ),
);

function terms(text: string): string[] {
  return (
    text
      .replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2")
      .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
      .toLowerCase()
      .match(/[a-z][a-z0-9]+/g)
      ?.map((word) => word.replace(/^(.{3,}[^s])s$/, "$1")) ?? []
  );
}

function requestTerms(prompt: string | undefined) {
  const text = prompt?.slice(0, 3000).trim();
  if (
    !text ||
    /^(?:Verify board:|Waiting when I started|<|\/|(?:how|did|what|where|why|status|approve|deploy|drop|resume)\b)/i.test(
      text,
    )
  )
    return;
  if (!ACTION.test(text) && !SYMPTOM.test(text)) return;
  const words = terms(text).filter(
    (w) =>
      (w.length >= 3 || w === "ui" || w === "xp") &&
      !IGNORE.has(w) &&
      !ACTION.test(w) &&
      !SYMPTOM.test(w),
  );
  if (words.length) return new Set(words.slice(0, 16));
}

const exec = promisify(execFile);

async function trackedFiles(cwd: string): Promise<string[]> {
  try {
    const { stdout } = await exec("git", ["-C", cwd, "ls-files", "-z"], {
      timeout: 300,
      maxBuffer: 2 * 1024 * 1024,
    });
    return stdout.split("\0", 15_000);
  } catch {
    // A missing checkout, timeout or oversized index shouldn't block a turn.
    return [];
  }
}

function indexFiles(files: string[]) {
  const index = new Map<string, string[]>();
  for (const file of files) {
    if (
      file.length > 140 ||
      !/^[\w./-]+\.(?:luau?|[jt]sx?|[mc]js|py|rs|go|sh|toml|json|ya?ml)$/i.test(file)
    )
      continue;
    if (
      /(?:^|\/)(?:node_modules|Packages|ServerPackages|vendor|dist|build|generated|\.git)\//.test(
        file,
      )
    )
      continue;
    for (const word of new Set(terms(file))) {
      const paths = index.get(word);
      if (paths) paths.push(file);
      else index.set(word, [file]);
    }
  }
  return index;
}

function best(scores: Map<string, number>, limit: number) {
  return [...scores]
    .sort(([a, x], [b, y]) => y - x || a.length - b.length)
    .slice(0, limit)
    .map(([item]) => item);
}

interface Matches {
  words: Set<string>;
  paths: string[];
}

// One integration checkout per hub. Cache even a failed lookup briefly and
// share the in-flight read when prompt preparation re-enters.
export class HubBrief {
  private cache?: { cwd: string; until: number; index: Promise<Map<string, string[]>> };

  constructor(
    private list = trackedFiles,
    private now = Date.now,
  ) {}

  async match(prompt: string | undefined, cwd: string): Promise<Matches | undefined> {
    const words = requestTerms(prompt);
    if (!words) return;
    const now = this.now();
    if (!this.cache || this.cache.cwd !== cwd || this.cache.until <= now) {
      this.cache = { cwd, until: now + 120_000, index: this.list(cwd).then(indexFiles) };
    }
    const index = await this.cache.index;
    const scores = new Map<string, number>();
    for (const word of words) {
      const hits = index.get(word);
      if (!hits) continue;
      const weight = 1 / Math.sqrt(hits.length);
      for (const file of hits) scores.set(file, (scores.get(file) ?? 0) + weight);
    }
    // A named file beats a shorter path with the same tokens.
    const text = prompt?.slice(0, 3000) ?? "";
    for (const file of scores.keys()) {
      if (text.includes(file)) scores.set(file, 100);
    }
    return { words, paths: best(scores, 5) };
  }
}

export function requestBrief(matches: Matches | undefined, digest: string): string {
  if (!matches) return "";
  const { words, paths } = matches;
  const cards = new Map<string, number>();
  const decisions = new Map<string, number>();
  let notes = false;
  let rules = false;
  for (const line of digest.slice(0, 128_000).split("\n")) {
    if (line.startsWith("Hub notes (")) notes = true;
    if (notes && line.startsWith("## ")) rules = /^## Decisions\s*$/i.test(line);
    if (/^(?:Paseo: |Open asks hold |The notes have sections beyond )/.test(line)) break;
    const card = !notes && /^- ([\w-]{1,64}) \[([\w-]{1,24}),[^\]]*\] (.*)$/.exec(line);
    if (!card && (!rules || line.length > 180 || /^(?:#|<!--)/.test(line))) continue;
    const label = card ? `${card[1]} [${card[2]}]` : line;
    const subject = card ? `${card[1]} ${card[3]}` : line;
    const score = [...new Set(terms(subject))].filter((w) => words.has(w)).length;
    if (score) (card ? cards : decisions).set(label, score);
  }
  const lines = [];
  if (paths.length) lines.push(`Likely paths: ${paths.join(", ")}`);
  if (cards.size) lines.push(`Related open slices: ${best(cards, 3).join(", ")}`);
  if (decisions.size) lines.push("Related Decisions:", ...best(decisions, 2));
  return lines.length
    ? `Request matches (hints only; check the full board and rules below):\n${lines.join("\n")}\n\n`
    : "";
}
