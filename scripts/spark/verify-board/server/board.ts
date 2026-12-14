/* oxlint-disable complexity */
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import type { RpcInput } from "@getpaseo/plugin";
import type { PluginServerContext } from "@getpaseo/plugin/server";
import type {
  boardAct,
  diffMeta,
  diffPatch,
  notesRead,
  notesWrite,
  prChecks,
  sliceHistory,
} from "../shared/rpc";
import { isRecord, HOME, parseJson, run, verify } from "./exec";
import { pastedFile } from "./media";
import { reportRecoveries } from "./recovery";

const PATCH_LIMIT = 120_000;

function paneOf(value: unknown): string | null {
  return isRecord(value) && typeof value.pane === "string" ? value.pane : null;
}

// The board's buttons, as the herdr board runs them (herdr/mods/verify-board/api.js).
export async function act({ repo, action }: RpcInput<typeof boardAct>) {
  const poke = { poke: true };
  switch (action.op) {
    case "approve":
      return {
        pane: null,
        message: await verify(repo, ["approve", "--notify", action.id], {
          poke: true,
          timeoutMs: 60_000,
        }),
      };
    case "feedback":
      return {
        pane: null,
        message: await verify(repo, ["feedback", "--notify", "--", action.id, action.note], poke),
      };
    case "spawn-done":
      return {
        pane: paneOf(parseJson(await verify(repo, ["spawn-done", action.id, "--json"], poke))),
        message: "",
      };
    case "peek":
      return {
        pane: null,
        message: await verify(repo, ["peek", action.id, "--json"], {
          poke: true,
          timeoutMs: 90_000,
        }),
      };
    case "pick-answer":
      return {
        pane: null,
        message: await verify(
          repo,
          [
            "pick-answer",
            "--json",
            ...action.picks.map((p) => `--pick=${p}`),
            ...action.rejects.map((p) => `--reject=${p}`),
            ...(action.note ? [`--note=${action.note}`] : []),
            "--",
            action.id,
          ],
          poke,
        ),
      };
    case "action-run":
      return {
        pane: null,
        message: await verify(
          repo,
          [
            "action",
            "run",
            action.id,
            "--pane",
            "board",
            ...(action.choice ? ["--choice", action.choice] : []),
          ],
          poke,
        ),
      };
    case "action-add": {
      const old = action.old;
      return {
        pane: null,
        message: await verify(
          repo,
          [
            "action",
            "add",
            action.label,
            ...(action.icon ? ["--icon", action.icon] : []),
            ...(old
              ? [
                  "--id",
                  old.id,
                  "--replace",
                  ...(old.cwd ? ["--cwd", old.cwd] : []),
                  ...(old.perSlice ? ["--per-slice"] : []),
                  ...old.choices.flatMap((c) => ["--choice", c]),
                ]
              : []),
            "--",
            action.command,
          ],
          poke,
        ),
      };
    }
    case "action-rm":
      return { pane: null, message: await verify(repo, ["action", "rm", action.id], poke) };
    case "copy-add":
      return {
        pane: null,
        message: await verify(
          repo,
          [
            "copy",
            "add",
            action.label,
            ...(action.id ? ["--id", action.id] : []),
            "--",
            action.text,
          ],
          poke,
        ),
      };
    case "copy-rm":
      return { pane: null, message: await verify(repo, ["copy", "rm", action.id], poke) };
    case "spawn": {
      const files = await Promise.all(action.files.map(pastedFile));
      const out = parseJson(
        await verify(
          repo,
          [
            "spawn",
            "--json",
            ...(action.provider ? ["--provider", action.provider] : []),
            ...(action.model ? ["--model", action.model] : []),
            ...(action.thinking ? ["--thinking", action.thinking] : []),
            ...files.flatMap((f) => ["--file", f]),
            "--",
            action.text,
          ],
          { poke: true, timeoutMs: 120_000 },
        ),
      );
      return {
        pane: paneOf(out),
        message: isRecord(out) && typeof out.id === "string" ? out.id : "",
      };
    }
    case "unreleased":
      return {
        pane: null,
        message: await verify(repo, ["unreleased", "--refresh", "--json"], {
          poke: true,
          timeoutMs: 120_000,
        }),
      };
    case "hub-start":
      return {
        pane: paneOf(
          parseJson(
            await verify(repo, ["hub", "--dock", "--json"], { poke: true, timeoutMs: 90_000 }),
          ),
        ),
        message: "",
      };
    case "hub-restart":
      return {
        pane: paneOf(
          parseJson(
            await verify(repo, ["hub", "--restart", "--json"], { poke: true, timeoutMs: 120_000 }),
          ),
        ),
        message: "",
      };
    case "chat": {
      // `verify send` steers a Paseo agent (`paseo send`) or types into a Herdr terminal (`hc send`).
      await verify(repo, ["send", "--json", action.pane, "--", action.text], {
        timeoutMs: 240_000,
      });
      // A message to a ready card sends it back to In progress, as on the herdr board.
      if (action.readyId && !action.text.startsWith("/"))
        await verify(repo, ["feedback", "--", action.readyId, action.text], poke);
      return { pane: action.pane, message: "" };
    }
  }
}

// hub-tend as herdr's board leader ran it: TEND_MS after the last run ends, the first a whole
// interval after load, so a plugin reload never tends at once. The daemon runs one plugin
// server, so this is the one tender while Paseo runs (verify skips hub-tend without --paseo-board).
const TEND_MS = 30_000;

export function tendHubs(server: PluginServerContext): () => void {
  let stopped = false;
  let timer: NodeJS.Timeout | undefined;
  let crashTimer: NodeJS.Timeout | undefined;
  let reporting = false;
  const receipts = join(
    process.env.PASEO_HOME || join(HOME, ".paseo"),
    "verify-board",
    "recovery.json",
  );
  // A failure hook may precede persistence. Coalesce bursts and reconcile again
  // on each regular tick, even if hub-tend fails or no client has the board open.
  function scan(delay: number) {
    if (stopped || crashTimer) return;
    crashTimer = setTimeout(async () => {
      crashTimer = undefined;
      if (reporting) return scan(1000);
      reporting = true;
      try {
        const events = JSON.parse(await verify(null, ["recovery-events"]));
        if (!stopped)
          await reportRecoveries(events, receipts, server.notifications, async (agent, text) => {
            await verify(null, ["send", "--json", agent, "--", text]);
          });
      } catch (error) {
        console.error("verify-board: recovery scan failed", error);
      } finally {
        reporting = false;
      }
    }, delay);
  }
  const unhook = server.addHook("agent.turn.after", async ({ agent, outcome }) => {
    if (agent.provider === "omp" && outcome.kind === "failed") scan(500);
  });
  scan(0);
  const tick = async () => {
    scan(0);
    try {
      await verify(null, ["hub-tend", "--paseo-board", "--json"], { timeoutMs: 60_000 });
    } catch (error) {
      console.error("verify-board: hub-tend failed", error);
    }
    if (!stopped) timer = setTimeout(() => void tick(), TEND_MS);
  };
  timer = setTimeout(() => void tick(), TEND_MS);
  return () => {
    stopped = true;
    unhook();
    clearTimeout(crashTimer);
    clearTimeout(timer);
  };
}

export async function refreshGameIcons() {
  await verify(null, ["game-icons"], { timeoutMs: 180_000 });
  return { ok: true };
}

async function notesPath(repo: string): Promise<string> {
  const out = (await verify(repo, ["notes"])).trim().split("\n").findLast(Boolean);
  if (!out) throw new Error("verify notes printed no path");
  return out;
}

export async function readNotes({ repo }: RpcInput<typeof notesRead>) {
  const path = await notesPath(repo);
  try {
    return { path, text: await readFile(path, "utf8") };
  } catch {
    return { path, text: "" };
  }
}

export async function writeNotes({ repo, text }: RpcInput<typeof notesWrite>) {
  await writeFile(await notesPath(repo), text, "utf8");
  return { ok: true };
}

interface DiffInfo {
  dir: string;
  range: string;
  files: { path: string; add: number | null; del: number | null; new: boolean }[];
}

// `verify diff ID --json`, kept a minute so each file's patch reuses it.
const diffCache = new Map<string, { at: number; info: DiffInfo }>();

async function diffInfo(repo: string, id: string): Promise<DiffInfo> {
  const key = `${repo}/${id}`;
  const hit = diffCache.get(key);
  if (hit && Date.now() - hit.at < 60_000) return hit.info;
  const raw = parseJson(await verify(repo, ["diff", id, "--json"], { timeoutMs: 60_000 }));
  if (!isRecord(raw) || typeof raw.dir !== "string" || typeof raw.range !== "string")
    throw new Error("verify diff gave no range");
  const files = (Array.isArray(raw.files) ? raw.files : []).filter(isRecord).flatMap((f) =>
    typeof f.path === "string"
      ? [
          {
            path: f.path,
            add: typeof f.add === "number" ? f.add : null,
            del: typeof f.del === "number" ? f.del : null,
            new: Boolean(f.new),
          },
        ]
      : [],
  );
  const info = { dir: raw.dir, range: raw.range, files };
  diffCache.set(key, { at: Date.now(), info });
  return info;
}

export async function readDiffMeta({ repo, id }: RpcInput<typeof diffMeta>) {
  const info = await diffInfo(repo, id);
  return { range: info.range, files: info.files };
}

export async function readDiffPatch({ repo, id, path }: RpcInput<typeof diffPatch>) {
  const info = await diffInfo(repo, id);
  const file = info.files.find((f) => f.path === path);
  if (!file) throw new Error(`${path} is not in this slice's diff`);
  const r = file.new
    ? await run(
        "git",
        ["-C", info.dir, "diff", "--no-color", "--no-index", "--", "/dev/null", path],
        { cwd: info.dir },
      )
    : await run("git", [
        "-C",
        info.dir,
        "diff",
        "--no-color",
        "--no-renames",
        info.range,
        "--",
        path,
      ]);
  if (r.code > 1) throw new Error(r.stderr.trim() || "git diff failed");
  return { patch: r.stdout.slice(0, PATCH_LIMIT), cut: r.stdout.length > PATCH_LIMIT };
}

// The card's history from the board file: verify's board view leaves it out.
export async function readHistory({ repo, id }: RpcInput<typeof sliceHistory>) {
  const raw: unknown = JSON.parse(
    await readFile(join(HOME, "worktrees", repo, "_media", "verify.json"), "utf8"),
  );
  const slices = isRecord(raw) && Array.isArray(raw.slices) ? raw.slices.filter(isRecord) : [];
  const history = slices.find((s) => s.id === id)?.history;
  const entries = (Array.isArray(history) ? history : [])
    .filter(isRecord)
    .flatMap((h) =>
      typeof h.at === "string" && typeof h.status === "string"
        ? [{ at: h.at, status: h.status, note: typeof h.note === "string" ? h.note : null }]
        : [],
    );
  return { entries };
}

const CHECK_STATE: Record<string, "pass" | "fail" | "pending" | "skip"> = {
  pass: "pass",
  fail: "fail",
  cancel: "fail",
  pending: "pending",
  skipping: "skip",
};

export async function readPrChecks({ url }: RpcInput<typeof prChecks>) {
  // gh exits 8 while checks are pending.
  const r = await run("gh", ["pr", "checks", url], { timeoutMs: 30_000 });
  if (r.code !== 0 && r.code !== 8) throw new Error(r.stderr.trim() || "gh pr checks failed");
  const counts = { pass: 0, fail: 0, pending: 0, skip: 0 };
  for (const line of r.stdout.split("\n")) {
    const state = CHECK_STATE[line.split("\t")[1] ?? ""];
    if (state) counts[state] += 1;
  }
  return counts;
}
