import { expect, test } from "bun:test";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { clientSlice, reportRecoveries } from "../verify-board/server/recovery";
import { attentionCount, gameState, needsGroups, sections } from "../verify-board/client/model";
import { BoardSchema } from "../verify-board/shared/board";

const delayed = { status: "approved", stuck: true, landing: { state: "pending" } };

const incident = {
  agentId: "owner",
  repo: "game",
  name: "a",
  hub: "orchestrator",
  id: "crash1",
  reason: "RPC process exited (SIGTERM)",
  at: "2026-12-12T12:00:00Z",
  attempts: 1,
  status: "checking" as const,
};

test("recovery reaches Needs You only after the second failure", () => {
  for (const status of ["pending", "checking", "exhausted", "recovered"]) {
    const raw = { id: "a", status: "working", recovery: { ...incident, status, attempts: 2 } };
    const board = BoardSchema.parse({ repo: "game", slices: [clientSlice(raw)] });
    expect(raw.status).toBe("working");
    if (status === "exhausted")
      expect(board.slices[0].note).toContain("2 restarts failed: RPC process exited (SIGTERM)");
    expect(attentionCount(board)).toBe(status === "exhausted" ? 1 : 0);
    expect(sections(board)[0].id).toBe(status === "exhausted" ? "blocked" : "working");
  }
});

test("hub gets evidence once and a rate-limited user alert retries independently across reloads", async () => {
  const dir = await mkdtemp(join(tmpdir(), "verify-recovery-"));
  try {
    const file = join(dir, "receipts.json");
    const hubs: string[] = [];
    const alerts: unknown[] = [];
    const report = (events: Parameters<typeof reportRecoveries>[0]) =>
      reportRecoveries(
        events,
        file,
        {
          send: async (input) => {
            alerts.push(input);
            return alerts.length === 1
              ? { status: "rate_limited" }
              : { status: "sent", notificationId: "n" };
          },
        },
        async (id, text) => {
          hubs.push(`${id}: ${text}`);
        },
      );
    await report([{ ...incident, hub: undefined }]);
    await report([incident]);
    await report([{ ...incident, attempts: 2 }]);
    expect(hubs).toHaveLength(1);
    expect(hubs[0]).toContain("orchestrator: Verify board: game/a crashed");
    expect(hubs[0]).toContain("SIGTERM");
    expect(hubs[0]).toContain("Progress not yet confirmed");
    expect(alerts).toEqual([]);
    const exhausted = { ...incident, attempts: 2, status: "exhausted" as const };
    await report([exhausted]);
    await report([exhausted]);
    await report([exhausted]);
    expect(hubs).toHaveLength(2);
    expect(hubs[1]).toContain("Automatic recovery stopped");
    expect(alerts).toHaveLength(2);
    expect(alerts[1]).toMatchObject({
      key: "recovery:crash1",
      open: { type: "agent", agentId: "owner" },
      body: expect.stringContaining("2 restarts failed"),
    });
    await report([{ ...incident, id: "crash2", status: "recovered" }]);
    expect(hubs[2]).toContain("confirmed progress");
    expect(alerts).toHaveLength(2);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});

test("delayed approvals stay in Landing without alerting the user", () => {
  const slices = [
    { id: "a", ...delayed },
    { id: "b", ...delayed },
    { id: "c", ...delayed },
  ];
  const board = BoardSchema.parse({ repo: "game", slices });
  expect(board.slices).toHaveLength(3);
  expect(sections(board)).toEqual([{ id: "landing", slices: board.slices }]);
  expect(attentionCount(board)).toBe(0);
  expect(needsGroups([board])).toEqual([]);
  expect(gameState(board)).toBe("idle");
});

test("an explicit question still alerts the user during landing", () => {
  const board = BoardSchema.parse({
    repo: "game",
    slices: [
      { id: "a", ...delayed },
      { id: "b", ...delayed, live: { ask: { text: "Which version?" } } },
    ],
  });
  expect(attentionCount(board)).toBe(1);
  expect(needsGroups([board])[0].slices.map((slice) => slice.id)).toEqual(["b"]);
  expect(gameState(board)).toBe("needs");
});
