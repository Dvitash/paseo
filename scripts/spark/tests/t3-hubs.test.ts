// The T3 orchestrator watcher service (spark/t3-hubs.ts), driven with a fake
// verify CLI, a temporary worktrees folder and a made-up clock.
// Run: bun test tests/t3-hubs.test.ts
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import { appendFileSync, mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { REMIND_MS } from "../hub-watch.ts";
import { BATCH_MS, HOLD_MS, type Run, SETTLE_MS, T3Hubs } from "../t3-hubs.ts";

const T0 = Date.parse("2026-12-17T12:00:00Z");
const MIN = 60_000;
const REPO = "game";
const HUB = "thread-hub-1";

let dir: string;
let now: number;
let cards: Record<string, unknown>[];
let stamp: number;
let status: string;
let sendOk: boolean;
let sent: { args: string[]; text: string }[];
let boardReads: number;

// The cards verify reports, and a new verify.json mtime so the service reads them.
function board(...next: Record<string, unknown>[]) {
  cards = next;
  const f = path.join(media(), "verify.json");
  writeFileSync(f, "{}");
  stamp += 1;
  utimesSync(f, stamp, stamp);
}

const ok = (out: string): Run => ({ ok: true, out, err: "" });
const media = () => path.join(dir, "wt", REPO, "_media");
const registry = (hub: Record<string, unknown> | null, threads: Record<string, unknown> = {}) =>
  writeFileSync(
    path.join(media(), "t3.json"),
    JSON.stringify({ version: 1, repo: REPO, hub, threads, spawns: {} }),
  );
const card = (id: string, st: string, extra: Record<string, unknown> = {}) => ({
  id,
  title: id.toUpperCase(),
  status: st,
  updated: new Date(T0).toISOString(),
  ...extra,
});

async function fakeVerify(args: string[]): Promise<Run> {
  if (args[0] === "board") {
    boardReads += 1;
    return ok(JSON.stringify({ boards: [{ repo: REPO, slices: cards, spawns: [] }] }));
  }
  if (args.join(" ") === "t3 overlay --json")
    return ok(JSON.stringify({ [REPO]: { hub: { threadId: HUB, status } } }));
  if (args[0] === "hub-digest") return ok("DIGEST BODY");
  if (args[2] === "send") {
    if (!sendOk) return { ok: false, out: "", err: "t3 unreachable" };
    sent.push({ args: args.slice(0, 4), text: args[4] });
    return ok("");
  }
  throw new Error(`unexpected verify ${args.join(" ")}`);
}

const service = () =>
  new T3Hubs({
    worktrees: path.join(dir, "wt"),
    stateDir: path.join(dir, "state"),
    verify: fakeVerify,
    now: () => now,
    log: () => {},
  });

// Ticks until `ms` has passed, as the poll loop would.
async function run(svc: T3Hubs, ms: number) {
  const end = now + ms;
  for (; now <= end; now += 3_000) await svc.tick();
  now = end;
}

beforeEach(() => {
  dir = mkdtempSync(path.join(os.tmpdir(), "t3-hubs-"));
  mkdirSync(media(), { recursive: true });
  registry({ threadId: HUB, pane: `t3:${HUB}`, stopped: false });
  now = T0;
  cards = [];
  stamp = 1_000_000;
  status = "idle";
  sendOk = true;
  sent = [];
  boardReads = 0;
});
afterEach(() => rmSync(dir, { recursive: true, force: true }));

describe("t3-hubs", () => {
  test("a blocked card wakes the active hub once, with the digest", async () => {
    const svc = service();
    board(card("a", "working"));
    await run(svc, 3_000);
    board(card("a", "blocked", { note: "needs the asset id" }));
    await run(svc, BATCH_MS + 6_000);
    expect(sent).toHaveLength(1);
    expect(sent[0].args).toEqual(["--repo", REPO, "send", `t3:${HUB}`]);
    expect(sent[0].text).toStartWith("Verify board: a (A) is blocked: needs the asset id.");
    expect(sent[0].text).toContain("DIGEST BODY");
    await run(svc, 2 * MIN);
    expect(sent).toHaveLength(1);
  });

  test("checking and ready cards never wake it", async () => {
    const svc = service();
    board(card("a", "working"));
    await run(svc, 3_000);
    board(card("a", "checking"));
    await run(svc, 10_000);
    board(card("a", "ready"));
    await run(svc, REMIND_MS * 2);
    expect(sent).toHaveLength(0);
  });

  test("a stopped or missing hub is neither read nor woken", async () => {
    registry({ threadId: HUB, stopped: true });
    board(card("a", "blocked"));
    const svc = service();
    await run(svc, MIN);
    registry(null);
    await run(svc, MIN);
    expect(boardReads).toBe(0);
    expect(sent).toHaveLength(0);
  });

  test("notes wait while the hub runs or the user stopped it, then go as one batch", async () => {
    const svc = service();
    board(card("a", "working"), card("b", "working"));
    await run(svc, 3_000);
    status = "running";
    board(card("a", "blocked"), card("b", "working"));
    await run(svc, 20_000);
    status = "interrupted";
    board(card("a", "blocked"), card("b", "failed", { note: "tests" }));
    await run(svc, REMIND_MS + MIN);
    expect(sent).toHaveLength(0);
    status = "idle";
    await run(svc, HOLD_MS + 3_000);
    expect(sent).toHaveLength(1);
    const text = sent[0].text;
    // Each reminder replaced the first note on its card: one line per slice and kind.
    expect(text.match(/^- a \(A\)/gm)).toHaveLength(1);
    expect(text.match(/^- b \(B\) has waited 5m failed/gm)).toHaveLength(1);
    expect(text).toContain("`verify diff`, `msg`");
    expect(text).not.toContain("hub_slice");
  });

  test("an act in t3-acts.jsonl ends the reminders", async () => {
    const svc = service();
    board(card("a", "working"));
    await run(svc, 3_000);
    board(card("a", "blocked"));
    await run(svc, BATCH_MS + 6_000);
    expect(sent).toHaveLength(1);
    appendFileSync(
      path.join(media(), "t3-acts.jsonl"),
      `${JSON.stringify({ slice: "a", at: now / 1000, cmd: "diff" })}\n`,
    );
    await run(svc, REMIND_MS * 3);
    expect(sent).toHaveLength(1);
  });

  test("without an act, a waiting card is reminded", async () => {
    const svc = service();
    board(card("a", "working"));
    await run(svc, 3_000);
    board(card("a", "blocked"));
    await run(svc, REMIND_MS + MIN);
    expect(sent).toHaveLength(2);
    expect(sent[1].text).toContain("has waited");
  });

  test("quiet notes wake nobody and ride along with the next wake", async () => {
    const svc = service();
    board(card("a", "ready"), card("b", "working"));
    await run(svc, 3_000);
    board(card("a", "approved"), card("b", "working"));
    await run(svc, BATCH_MS + 6_000);
    expect(sent).toHaveLength(0);
    board(card("a", "approved"), card("b", "blocked"));
    await run(svc, BATCH_MS + 6_000);
    expect(sent).toHaveLength(1);
    expect(sent[0].text).toContain("Also since the last notice:\n- a (A) was approved.");
  });

  test("a slice the user stopped raises no stopped note", async () => {
    registry(
      { threadId: HUB, stopped: false },
      { "thread-a": { role: "slice", slice: "a", stopped: true } },
    );
    const svc = service();
    board(card("a", "working"), card("b", "working"));
    await run(svc, 3_000);
    board(
      card("a", "working", { stopped: { ago: 600 } }),
      card("b", "working", { stopped: { ago: 600 } }),
    );
    await run(svc, BATCH_MS + 6_000);
    expect(sent).toHaveLength(1);
    expect(sent[0].text).toContain("b (B) has stopped");
    expect(sent[0].text).not.toContain("a (A)");
  });

  test("a failed send is retried, and a restart neither repeats nor loses notes", async () => {
    sendOk = false;
    let svc = service();
    board(card("a", "blocked"));
    await run(svc, BATCH_MS + 6_000);
    expect(sent).toHaveLength(0);
    // The service restarts: the undelivered note comes back from its state file.
    svc = service();
    sendOk = true;
    await run(svc, MIN);
    expect(sent).toHaveLength(1);
    expect(sent[0].text).toContain("Waiting when I started");
    svc = service();
    await run(svc, MIN);
    expect(sent).toHaveLength(1);
  });

  test("a new hub thread starts with a fresh watcher", async () => {
    let svc = service();
    board(card("a", "blocked"));
    await run(svc, BATCH_MS + 6_000);
    expect(sent).toHaveLength(1);
    registry({ threadId: "thread-hub-2", stopped: false });
    svc = service();
    await run(svc, SETTLE_MS);
    expect(sent).toHaveLength(2);
    expect(sent[1].args[3]).toBe("t3:thread-hub-2");
    expect(sent[1].text).toContain("Waiting when I started");
  });
});
