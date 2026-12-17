// T3's read-only Paseo history (verify-board/t3-history.ts), driven with a fake paseo CLI
// that serves fixture agents and timelines from a temporary folder.
// Run: bun test tests/t3-history.test.ts
import { afterAll, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { DEPTH_MAX, historyList, historyRead } from "../verify-board/t3-history.ts";

const REPO = "game";
const id = (n: number) => `0000000${n}-0000-4000-8000-000000000000`;
const HUB_OLD = id(1);
const HUB_NEW = id(2);
const WORKER = id(3);
const SLEEPER = id(4); // closed, unarchived, never messaged: reading would resume it
const OTHER = id(5); // another project's hub
const PLAIN = id(6); // not a verify agent

let dir: string;
const saved: Record<string, string | undefined> = {};

function agent(
  agentId: string,
  labels: Record<string, string>,
  extra: Record<string, unknown> = {},
) {
  return {
    id: agentId,
    name: `chat ${agentId.slice(0, 8)}`,
    provider: "omp/anthropic/claude",
    status: "closed",
    cwd: "~/Games/game",
    createdAt: "2026-12-01T00:00:00.000Z",
    updatedAt: "2026-12-01T00:00:00.000Z",
    lastUserMessageAt: null,
    archivedAt: null,
    labels,
    ...extra,
  };
}

function calls(): string[][] {
  try {
    return readFileSync(path.join(dir, "calls"), "utf8")
      .trim()
      .split("\n")
      .filter(Boolean)
      .map((l) => JSON.parse(l));
  } catch {
    return [];
  }
}

beforeAll(() => {
  dir = mkdtempSync(path.join(os.tmpdir(), "t3-history-"));
  const hub = { verify: "1", verify_role: "hub", verify_repo: REPO };
  writeFileSync(
    path.join(dir, "ls.json"),
    JSON.stringify([
      agent(HUB_OLD, hub, { archivedAt: "2026-12-02T00:00:00.000Z" }),
      agent(
        HUB_NEW,
        { ...hub, verify_role: "hub-side" },
        { status: "idle", lastUserMessageAt: "2026-12-10T00:00:00.000Z" },
      ),
      agent(
        WORKER,
        { verify: "1", verify_role: "slice", verify_repo: REPO, verify_slice: "fix-ui" },
        { name: "-", lastUserMessageAt: "2026-12-05T00:00:00.000Z" },
      ),
      agent(
        SLEEPER,
        { verify: "1", verify_role: "spawn", verify_repo: REPO },
        { provider: "codex/gpt" },
      ),
      agent(OTHER, { ...hub, verify_repo: "elsewhere" }),
      agent(PLAIN, { verify_repo: REPO, verify_role: "hub" }),
    ]),
  );
  // 250 timeline items: user/assistant pairs, a tool call and some kinds the view skips.
  const items: unknown[] = [];
  for (let i = 0; i < 250; i++) {
    if (i === 249)
      items.push({
        type: "tool_call",
        name: "bash",
        status: "failed",
        error: "exit 1",
        detail: { type: "shell", command: "ls" },
      });
    else if (i === 248) items.push({ type: "todo", items: [{ text: "ship", completed: true }] });
    else if (i === 247) items.push({ type: "compaction", status: "loading" });
    else items.push({ type: i % 2 ? "assistant_message" : "user_message", text: `m${i}` });
  }
  writeFileSync(path.join(dir, "timeline.json"), JSON.stringify(items));
  const fake = path.join(dir, "paseo");
  writeFileSync(
    fake,
    `#!/usr/bin/env bun
const fs = require("node:fs");
const dir = ${JSON.stringify(dir)};
const args = process.argv.slice(2);
fs.appendFileSync(dir + "/calls", JSON.stringify(args) + "\\n");
fs.writeFileSync(dir + "/env", JSON.stringify({ home: process.env.PASEO_HOME, agent: process.env.PASEO_AGENT_ID ?? null }));
if (fs.existsSync(dir + "/fail")) {
  console.log(JSON.stringify({ error: { code: "X", message: "daemon not running\\nmore" } }));
  process.exit(1);
}
if (args[0] === "ls") console.log(fs.readFileSync(dir + "/ls.json", "utf8"));
else if (args[0] === "logs") {
  const tail = Number(args[args.indexOf("--tail") + 1]);
  const items = JSON.parse(fs.readFileSync(dir + "/timeline.json", "utf8"));
  console.log(JSON.stringify({ agentId: args[1], items: items.slice(-tail) }));
} else process.exit(2);
`,
  );
  chmodSync(fake, 0o755);
  for (const key of ["VERIFY_PASEO", "PASEO_HOME", "PASEO_AGENT_ID"]) saved[key] = process.env[key];
  process.env.VERIFY_PASEO = fake;
  process.env.PASEO_HOME = path.join(dir, "paseo-home");
  process.env.PASEO_AGENT_ID = "caller-agent";
});

afterAll(() => {
  for (const [key, value] of Object.entries(saved)) {
    if (value === undefined) delete process.env[key];
    else process.env[key] = value;
  }
  rmSync(dir, { recursive: true, force: true });
});

beforeEach(() => {
  rmSync(path.join(dir, "calls"), { force: true });
  rmSync(path.join(dir, "fail"), { force: true });
});

describe("historyList", () => {
  test("lists only this project's verify chats, newest activity first", async () => {
    const result = await historyList({ repo: REPO });
    expect(result.chats.map((c) => c.id)).toEqual([HUB_NEW, WORKER, HUB_OLD, SLEEPER]);
    expect(result.total).toBe(4);
    expect(result.next).toBeNull();
    const worker = result.chats[1]!;
    expect(worker).toMatchObject({
      role: "worker",
      kind: "slice",
      slice: "fix-ui",
      title: "fix-ui",
      readable: true,
    });
    expect(result.chats.find((c) => c.id === HUB_OLD)).toMatchObject({
      role: "hub",
      archived: true,
      readable: true,
    });
    expect(result.chats.find((c) => c.id === SLEEPER)?.readable).toBe(false);
    expect(calls()).toEqual([
      ["ls", "-a", "-g", "--label", "verify=1", "--label", `verify_repo=${REPO}`, "--json"],
    ]);
    // The daemon is reached as a top-level client of the configured home, not as the caller.
    expect(JSON.parse(readFileSync(path.join(dir, "env"), "utf8"))).toEqual({
      home: path.join(dir, "paseo-home"),
      agent: null,
    });
  });

  test("filters by role and query and pages", async () => {
    expect((await historyList({ repo: REPO, role: "hub" })).chats.map((c) => c.id)).toEqual([
      HUB_NEW,
      HUB_OLD,
    ]);
    expect((await historyList({ repo: REPO, query: "FIX" })).chats.map((c) => c.id)).toEqual([
      WORKER,
    ]);
    const first = await historyList({ repo: REPO, limit: 3 });
    expect(first.next).toBe(3);
    const second = await historyList({ repo: REPO, offset: first.next, limit: 3 });
    expect(second.chats.map((c) => c.id)).toEqual([SLEEPER]);
    expect(second.next).toBeNull();
  });

  test("rejects bad input before running paseo", async () => {
    await expect(historyList({ repo: "../etc" })).rejects.toThrow("repo");
    await expect(historyList({ repo: REPO, limit: 1000 })).rejects.toThrow("limit");
    await expect(historyList({ repo: REPO, role: "admin" })).rejects.toThrow("role");
    expect(calls()).toEqual([]);
  });

  test("reports the CLI's own error", async () => {
    writeFileSync(path.join(dir, "fail"), "");
    await expect(historyList({ repo: REPO })).rejects.toThrow("paseo ls: daemon not running");
  });
});

describe("historyRead", () => {
  test("pages back from the newest entries, oldest first within a page", async () => {
    const newest = await historyRead({ repo: REPO, id: WORKER, limit: 100 });
    expect(newest.more).toBe(true);
    expect(newest.chat.id).toBe(WORKER);
    // Items 150..249; the loading compaction is dropped.
    expect(newest.entries).toHaveLength(99);
    expect(newest.entries[0]).toEqual({ kind: "user", text: "m150" });
    expect(newest.entries.at(-2)).toEqual({ kind: "note", text: "[x] ship" });
    expect(newest.entries.at(-1)).toEqual({
      kind: "tool",
      tool: "bash",
      status: "failed",
      text: "ls\nexit 1",
    });
    expect(calls().at(-1)).toEqual(["logs", WORKER, "--tail", "101", "--json"]);

    const oldest = await historyRead({ repo: REPO, id: WORKER, page: 2, limit: 100 });
    expect(oldest.more).toBe(false);
    expect(oldest.entries.map((e) => e.text)).toEqual(
      Array.from({ length: 50 }, (_, i) => `m${i}`),
    );
  });

  test("reads archived OMP hubs and loaded chats", async () => {
    expect((await historyRead({ repo: REPO, id: HUB_OLD, limit: 5 })).entries).toHaveLength(4);
    expect((await historyRead({ repo: REPO, id: HUB_NEW, limit: 5 })).entries).toHaveLength(4);
  });

  test("never reads a chat outside the project or one Paseo would have to start", async () => {
    await expect(historyRead({ repo: REPO, id: OTHER })).rejects.toThrow("No such chat");
    await expect(historyRead({ repo: REPO, id: PLAIN })).rejects.toThrow("No such chat");
    await expect(historyRead({ repo: REPO, id: SLEEPER })).rejects.toThrow("open it in Paseo");
    expect(calls().every(([command]) => command === "ls")).toBe(true);
  });

  test("bounds paging and validates ids", async () => {
    await expect(
      historyRead({ repo: REPO, id: WORKER, page: DEPTH_MAX / 100, limit: 100 }),
    ).rejects.toThrow(String(DEPTH_MAX));
    await expect(historyRead({ repo: REPO, id: "abc" })).rejects.toThrow("agent id");
    await expect(historyRead({ repo: REPO, id: WORKER, limit: 500 })).rejects.toThrow("limit");
    expect(calls()).toEqual([]);
  });
});
