import { execFile } from "node:child_process";
import { join } from "node:path";
import type { RpcInput, RpcOutput } from "@getpaseo/plugin";
import type { doctorReport } from "../shared/rpc";
import { HOME } from "./exec";

// The only program this RPC runs, with one of two fixed argument lists. Doctor never repairs
// anything; `--cached` reads its last report (refreshed by doctor itself when stale), the plain
// form probes the machines (ssh to the laptops, 5-15 s).
export const DOCTOR = join(HOME, ".local/bin/doctor");
export const DOCTOR_LIMITS = {
  stdoutBytes: 256 * 1024,
  cachedMs: 15_000,
  freshMs: 45_000,
  checks: 48,
  lines: 20,
  text: 300,
};

type Report = RpcOutput<typeof doctorReport>;
type State = Report["checks"][number]["status"];
const STATES: ReadonlySet<unknown> = new Set<State>(["ok", "warn", "error", "pending"]);

const clip = (value: unknown, max = DOCTOR_LIMITS.text): string => {
  const text = typeof value === "string" ? value.replace(/\s+/g, " ").trim() : "";
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
};

const lines = (value: unknown): string[] =>
  (Array.isArray(value) ? value : [])
    .map((line) => clip(line))
    .filter(Boolean)
    .slice(0, DOCTOR_LIMITS.lines);

const number = (value: unknown): number | null =>
  typeof value === "number" && Number.isFinite(value) ? value : null;

// Doctor exits 1 for findings and 2 when it failed itself, with its JSON on stdout either way.
export function parseDoctor(stdout: string): Report {
  let raw: Record<string, unknown>;
  try {
    raw = JSON.parse(stdout);
  } catch {
    throw new Error("doctor printed no JSON report");
  }
  if (!raw || typeof raw !== "object" || Array.isArray(raw))
    throw new Error("doctor printed no JSON report");
  const all = Array.isArray(raw.checks) ? raw.checks : [];
  const checks: Report["checks"] = [];
  let cut = false;
  for (const check of all) {
    if (!check || typeof check !== "object") continue;
    const c = check as Record<string, unknown>;
    // "skip" means not applicable here; the row is not drawn.
    if (c.status === "skip") continue;
    const name = clip(c.name, 60);
    if (!name) continue;
    if (checks.length === DOCTOR_LIMITS.checks) {
      cut = true;
      break;
    }
    checks.push({
      name,
      group: c.group === "machines" ? "machines" : "tools",
      status: STATES.has(c.status) ? (c.status as State) : "error",
      detail: clip(c.detail) || (c.status === "ok" ? "OK" : "Unknown"),
      action: clip(c.action) || null,
    });
  }
  const status: Report["status"] =
    raw.status === "ok" || raw.status === "warn" ? raw.status : "error";
  return {
    status,
    duration_ms: number(raw.duration_ms) ?? 0,
    changed: false,
    errors: lines(raw.errors),
    artifacts: lines(raw.artifacts),
    recovery: lines(raw.recovery),
    generated_at: number(raw.generated_at),
    cached: raw.cached === true,
    age_s: number(raw.age_s),
    host: clip(raw.host, 80),
    checks,
    cut,
  };
}

function run(file: string, fresh: boolean): Promise<Report> {
  const { promise, resolve, reject } = Promise.withResolvers<Report>();
  execFile(
    file,
    fresh ? ["--json"] : ["--json", "--cached"],
    {
      cwd: HOME,
      timeout: fresh ? DOCTOR_LIMITS.freshMs : DOCTOR_LIMITS.cachedMs,
      killSignal: "SIGKILL",
      maxBuffer: DOCTOR_LIMITS.stdoutBytes,
      encoding: "utf8",
      env: { ...process.env, NO_COLOR: "1" },
    },
    (error, stdout) => {
      if (error && typeof error.code !== "number") {
        // Node kills the child for both limits, so test the buffer code first.
        let reason = `doctor: ${error.message}`;
        if (error.code === "ERR_CHILD_PROCESS_STDIO_MAXBUFFER") {
          reason = `doctor printed more than ${DOCTOR_LIMITS.stdoutBytes / 1024} KiB`;
        } else if (error.killed) {
          reason = `doctor took longer than ${(fresh ? DOCTOR_LIMITS.freshMs : DOCTOR_LIMITS.cachedMs) / 1000} s`;
        }
        reject(new Error(reason));
        return;
      }
      try {
        resolve(parseDoctor(stdout));
      } catch (e) {
        reject(e);
      }
    },
  );
  return promise;
}

// Repeated clicks share the probe already running instead of starting another.
const inflight = new Map<string, Promise<Report>>();

export function readDoctor(
  { fresh }: RpcInput<typeof doctorReport>,
  file: string = DOCTOR,
): Promise<Report> {
  const key = `${file}\0${fresh}`;
  const running = inflight.get(key);
  if (running) return running;
  const next = run(file, fresh).finally(() => inflight.delete(key));
  inflight.set(key, next);
  return next;
}
