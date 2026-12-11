import { execFile } from "node:child_process";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { realpathSync } from "node:fs";

export const HOME = homedir();
export const VERIFY = join(HOME, ".local/bin/verify");
export const HC = join(HOME, ".local/bin/hc");
export const BOARD_WAIT = join(dirname(realpathSync(VERIFY)), "board-wait");

export interface ExecResult {
  code: number;
  stdout: string;
  stderr: string;
}

// Runs a program without a shell; a non-zero exit is a result, not a throw.
export function run(
  file: string,
  args: readonly string[],
  options: { timeoutMs?: number; cwd?: string; input?: string } = {},
): Promise<ExecResult> {
  const { promise, resolve, reject } = Promise.withResolvers<ExecResult>();
  const child = execFile(
    file,
    args,
    {
      cwd: options.cwd ?? HOME,
      timeout: options.timeoutMs ?? 30_000,
      maxBuffer: 64 << 20,
      encoding: "utf8",
    },
    (error, stdout, stderr) => {
      if (error && typeof error.code !== "number") {
        reject(new Error(`${file.split("/").pop()} ${args[0] ?? ""}: ${error.message}`));
        return;
      }
      resolve({ code: error && typeof error.code === "number" ? error.code : 0, stdout, stderr });
    },
  );
  if (options.input !== undefined) child.stdin?.end(options.input);
  return promise;
}

// `verify [--poke] [--repo R] args…`: stdout, or an error carrying verify's first line of complaint.
// `poke` (the call changes the board) has the board watcher publish the change before it returns.
export async function verify(
  repo: string | null,
  args: readonly string[],
  { poke = false, timeoutMs = 30_000 } = {},
): Promise<string> {
  const argv = [...(poke ? ["--poke"] : []), ...(repo ? ["--repo", repo] : []), ...args];
  const r = await run(VERIFY, argv, { timeoutMs });
  if (r.code !== 0) {
    const first = (r.stderr.trim() || r.stdout.trim()).split("\n").find(Boolean);
    throw new Error(first ?? `verify ${args[0]} exited ${r.code}`);
  }
  return r.stdout;
}

// verify's --json output: the whole text, else its last line (some commands log before it).
export function parseJson(text: string): unknown {
  const trimmed = text.trim();
  if (!trimmed) return null;
  try {
    return JSON.parse(trimmed);
  } catch {
    return JSON.parse(trimmed.split("\n").findLast(Boolean) ?? "null");
  }
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
