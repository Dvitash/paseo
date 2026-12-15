import { expect, onTestFinished, test, vi } from "vitest";

import type { AgentSession, AgentStreamEvent, PendingSteer } from "../../agent-sdk-types.js";
import type { OmpAgentMessage } from "./rpc-types.js";
import { OmpAgentClient } from "./agent.js";
import { FakeOmp, type FakeOmpSession } from "./test-utils/fake-omp.js";
import { createTestLogger } from "../../../../test-utils/test-logger.js";
import { isolatePaseoHome } from "../../../../test-utils/isolated-paseo-home.js";

isolatePaseoHome();

const ABORTED_TERMINAL_RESPONSE: OmpAgentMessage = {
  role: "assistant",
  content: [],
  responseId: "chatcmpl-aborted",
  stopReason: "aborted",
  errorMessage: "Interrupted by user",
};

async function runningTurn(): Promise<{
  session: AgentSession;
  omp: FakeOmpSession;
  events: AgentStreamEvent[];
  turnId: string;
}> {
  const runtime = new FakeOmp();
  const client = new OmpAgentClient({ logger: createTestLogger(), runtime });
  const session = await client.createSession({ provider: "omp", cwd: process.cwd() });
  onTestFinished(() => session.close());
  const events: AgentStreamEvent[] = [];
  session.subscribe((event) => events.push(event));
  const omp = runtime.latestSession();
  const { turnId } = await session.startTurn("work");
  omp.emit({ type: "agent_start" });
  omp.beginTurn();
  omp.acceptPrompt("work");
  return { session, omp, events, turnId };
}

function latestPending(events: AgentStreamEvent[]): PendingSteer[] {
  const updates = events.filter(
    (event): event is Extract<AgentStreamEvent, { type: "pending_steers" }> =>
      event.type === "pending_steers",
  );
  return updates.at(-1)?.steers ?? [];
}

function outcomes(events: AgentStreamEvent[]): AgentStreamEvent[] {
  return events.filter(
    (event) =>
      event.type === "turn_completed" ||
      event.type === "turn_canceled" ||
      event.type === "turn_failed",
  );
}

test("an accepted steer stays pending until OMP takes it at a boundary", async () => {
  const { session, omp, events, turnId } = await runningTurn();

  const result = await session.steerActiveTurn!("look here", {
    expectedTurnId: turnId,
    clientMessageId: "steer-1",
  });

  expect(result).toEqual({ status: "accepted" });
  expect(latestPending(events)).toEqual([
    { messageId: "steer-1", text: "look here", state: "steering" },
  ]);
  omp.emit({ type: "queue_update", steering: ["look here"], followUp: [] });
  expect(latestPending(events)).toHaveLength(1);
  // The boundary: OMP took it into the next request.
  omp.emit({ type: "queue_update", steering: ["look here"], followUp: [], liveSteered: 1 });
  expect(latestPending(events)).toEqual([]);
});

test("a queue_update from before OMP saw the steer does not drop it", async () => {
  const { session, omp, events, turnId } = await runningTurn();
  omp.onSteer = () => omp.emit({ type: "queue_update", steering: [], followUp: [] });

  await session.steerActiveTurn!("late admit", {
    expectedTurnId: turnId,
    clientMessageId: "steer-1",
  });

  expect(latestPending(events)).toEqual([
    { messageId: "steer-1", text: "late admit", state: "steering" },
  ]);
});

test("a forced steer interrupts once and the continuation finishes the same turn", async () => {
  const { session, omp, events, turnId } = await runningTurn();
  await session.steerActiveTurn!("stop and do this", {
    expectedTurnId: turnId,
    clientMessageId: "steer-1",
  });
  omp.emit({ type: "queue_update", steering: ["stop and do this"], followUp: [] });
  // OMP aborts the run, then starts the continuation with the queued steer before answering.
  omp.onAbortAndDeliverQueue = () => {
    expect(latestPending(events)).toEqual([
      { messageId: "steer-1", text: "stop and do this", state: "forcing" },
    ]);
    omp.emit({ type: "agent_end", messages: [ABORTED_TERMINAL_RESPONSE] });
    omp.emit({ type: "agent_start" });
    omp.beginTurn();
  };

  const [first, duplicate] = await Promise.all([session.forceSteer!(), session.forceSteer!()]);

  expect(first).toEqual({ forced: ["steer-1"] });
  expect(duplicate).toEqual({ forced: [], reason: "none_pending" });
  expect(omp.abortAndDeliverQueueRequests).toBe(1);
  omp.emit({ type: "queue_update", steering: [], followUp: [] });
  expect(latestPending(events)).toEqual([]);
  expect(await session.forceSteer!()).toEqual({ forced: [], reason: "none_pending" });
  expect(omp.abortAndDeliverQueueRequests).toBe(1);

  omp.streamAssistantText("on it", "omp-assistant-2");
  omp.finishTurn({
    role: "assistant",
    content: [{ type: "text", text: "on it" }],
    responseId: "omp-assistant-2",
  });
  await vi.waitFor(() => expect(outcomes(events)).toHaveLength(1));
  expect(outcomes(events)).toEqual([expect.objectContaining({ type: "turn_completed", turnId })]);
});

test("a force after the boundary took the steer interrupts nothing", async () => {
  const { session, omp, events, turnId } = await runningTurn();
  await session.steerActiveTurn!("already read", {
    expectedTurnId: turnId,
    clientMessageId: "steer-1",
  });
  omp.emit({ type: "queue_update", steering: ["already read"], followUp: [], liveSteered: 1 });

  expect(await session.forceSteer!()).toEqual({ forced: [], reason: "none_pending" });
  expect(omp.abortAndDeliverQueueRequests).toBe(0);
  expect(outcomes(events)).toEqual([]);
});

test("a force racing the boundary inside OMP reports nothing forced and clears the steer", async () => {
  const { session, omp, events, turnId } = await runningTurn();
  await session.steerActiveTurn!("race", { expectedTurnId: turnId, clientMessageId: "steer-1" });
  omp.abortAndDeliverQueueResult = false;

  expect(await session.forceSteer!()).toEqual({ forced: [], reason: "none_pending" });
  expect(omp.abortAndDeliverQueueRequests).toBe(1);
  expect(latestPending(events)).toEqual([]);
  expect(outcomes(events)).toEqual([]);
});

test("a force OMP cannot run leaves the steer queued for its boundary", async () => {
  const { session, omp, events, turnId } = await runningTurn();
  await session.steerActiveTurn!("old omp", { expectedTurnId: turnId, clientMessageId: "steer-1" });
  omp.abortAndDeliverQueueError = new Error("Unknown command: abort_and_deliver_queue");

  expect(await session.forceSteer!()).toEqual({ forced: [], reason: "unsupported" });
  expect(latestPending(events)).toEqual([
    { messageId: "steer-1", text: "old omp", state: "steering" },
  ]);
});

test("a forced turn whose continuation never starts ends as interrupted", async () => {
  const { session, omp, events, turnId } = await runningTurn();
  await session.steerActiveTurn!("gone", { expectedTurnId: turnId, clientMessageId: "steer-1" });
  omp.onAbortAndDeliverQueue = () => {
    omp.emit({ type: "agent_end", messages: [ABORTED_TERMINAL_RESPONSE] });
  };

  expect(await session.forceSteer!()).toEqual({ forced: ["steer-1"] });
  await vi.waitFor(() => expect(outcomes(events)).toHaveLength(1));
  expect(outcomes(events)).toEqual([
    expect.objectContaining({ type: "turn_canceled", turnId, reason: "interrupted" }),
  ]);
  expect(latestPending(events)).toEqual([]);
});

test("a force for a steer OMP already took leaves a later queued steer alone", async () => {
  const { session, omp, events, turnId } = await runningTurn();
  await session.steerActiveTurn!("first", { expectedTurnId: turnId, clientMessageId: "steer-1" });
  await session.steerActiveTurn!("second", { expectedTurnId: turnId, clientMessageId: "steer-2" });
  omp.emit({ type: "queue_update", steering: ["first", "second"], followUp: [], liveSteered: 1 });

  expect(await session.forceSteer!({ messageId: "steer-1" })).toEqual({
    forced: [],
    reason: "none_pending",
  });
  expect(omp.abortAndDeliverQueueRequests).toBe(0);
  expect(latestPending(events)).toEqual([
    { messageId: "steer-2", text: "second", state: "steering" },
  ]);
  expect(await session.forceSteer!({ messageId: "steer-2" })).toEqual({ forced: ["steer-2"] });
  expect(omp.abortAndDeliverQueueRequests).toBe(1);
});

test("forcing with no running turn is inactive", async () => {
  const runtime = new FakeOmp();
  const client = new OmpAgentClient({ logger: createTestLogger(), runtime });
  const session = await client.createSession({ provider: "omp", cwd: process.cwd() });
  onTestFinished(() => session.close());

  expect(await session.forceSteer!()).toEqual({ forced: [], reason: "inactive" });
  expect(runtime.latestSession().abortAndDeliverQueueRequests).toBe(0);
});
