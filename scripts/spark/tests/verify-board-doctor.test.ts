import { afterAll, beforeAll, expect, test } from "bun:test";
import { chmod, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DOCTOR_LIMITS, parseDoctor, readDoctor } from "../verify-board/server/doctor";
import { doctorReport } from "../verify-board/shared/rpc";

let dir = "";

async function fake(name: string, body: string): Promise<string> {
  const file = join(dir, name);
  await writeFile(file, `#!/bin/sh\n${body}\n`);
  await chmod(file, 0o755);
  return file;
}

beforeAll(async () => {
  dir = await mkdtemp(join(tmpdir(), "doctor-rpc-"));
});
afterAll(() => rm(dir, { recursive: true, force: true }));

test("skipped checks are hidden and unknown states read as errors", () => {
  const report = parseDoctor(
    JSON.stringify({
      status: "warn",
      duration_ms: 12,
      errors: [],
      recovery: ["chezmoi merge-all"],
      checks: [
        { name: "Spark", group: "machines", status: "ok", detail: "Healthy" },
        { name: "Desktop", group: "machines", status: "skip", detail: "n/a" },
        {
          name: "Dotfiles",
          group: "tools",
          status: "warn",
          detail: "2 conflicts",
          action: "chezmoi merge-all",
        },
        { name: "Zen sync", group: "tools", status: "broken", detail: "" },
      ],
    }),
  );
  expect(doctorReport.output.parse(report)).toEqual(report);
  expect(report.checks.map((c) => [c.name, c.status, c.detail])).toEqual([
    ["Spark", "ok", "Healthy"],
    ["Dotfiles", "warn", "2 conflicts"],
    ["Zen sync", "error", "Unknown"],
  ]);
  expect(report.checks[1].action).toBe("chezmoi merge-all");
  expect(report.cut).toBe(false);
});

test("long reports are cut to the row and text limits", () => {
  const checks = Array.from({ length: DOCTOR_LIMITS.checks + 5 }, (_, i) => ({
    name: `check ${i}`,
    group: "tools",
    status: "ok",
    detail: "x".repeat(1000),
  }));
  const report = parseDoctor(JSON.stringify({ status: "ok", checks, errors: Array(50).fill("e") }));
  expect(report.checks).toHaveLength(DOCTOR_LIMITS.checks);
  expect(report.cut).toBe(true);
  expect(report.checks[0].detail.length).toBe(DOCTOR_LIMITS.text);
  expect(report.errors).toHaveLength(DOCTOR_LIMITS.lines);
});

test("a findings exit still returns the JSON report, cached by default", async () => {
  const file = await fake(
    "findings",
    `printf '{"status":"warn","host":"%s","checks":[{"name":"Paseo","group":"tools","status":"warn","detail":"1 behind"}]}' "$*"; exit 1`,
  );
  const cached = await readDoctor({ fresh: false }, file);
  expect(cached.host).toBe("--json --cached");
  expect(cached.checks[0].detail).toBe("1 behind");
  expect((await readDoctor({ fresh: true }, file)).host).toBe("--json");
});

test("non-JSON output and oversized output are errors, not empty reports", async () => {
  const broken = await fake("broken", "echo 'Traceback: boom' >&2; echo oops; exit 2");
  await expect(readDoctor({ fresh: false }, broken)).rejects.toThrow("no JSON report");
  const loud = await fake(
    "loud",
    `head -c ${DOCTOR_LIMITS.stdoutBytes * 2} /dev/zero | tr '\\0' a`,
  );
  await expect(readDoctor({ fresh: false }, loud)).rejects.toThrow("KiB");
});

test("concurrent requests share one doctor run", async () => {
  const counter = join(dir, "runs");
  const file = await fake(
    "slow",
    `echo run >> '${counter}'; sleep 0.3; echo '{"status":"ok","checks":[]}'`,
  );
  const [a, b] = await Promise.all([
    readDoctor({ fresh: true }, file),
    readDoctor({ fresh: true }, file),
  ]);
  expect(a).toBe(b);
  expect((await Bun.file(counter).text()).trim().split("\n")).toHaveLength(1);
});
