import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, onTestFinished, test, vi } from "vitest";
import { createTestLogger } from "../../test-utils/test-logger.js";
import { AgentManager, type AgentAttentionEvent } from "./agent-manager.js";
import { AgentStorage } from "./agent-storage.js";
import { cancelAgentRunCommand } from "./lifecycle-command.js";
import { OmpAgentClient } from "./providers/omp/agent.js";
import { OmpPromptTransportError } from "./providers/omp/cli-runtime.js";
import { FakeOmp } from "./providers/omp/test-utils/fake-omp.js";
import { createRestartRecovery } from "./restart-recovery/index.js";

const logger = createTestLogger();
const death = {
  type: "process_exit",
  signal: "SIGTERM",
  error: "exit with private stderr",
} as const;

async function setup() {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const cwd = await mkdtemp(join(tmpdir(), "omp-crash-"));
  const registry = new AgentStorage(join(cwd, "agents"), logger);
  const runtime = new FakeOmp();
  const omp = new OmpAgentClient({ runtime, logger });
  vi.spyOn(omp, "isAvailable").mockResolvedValue(true);
  const attention: AgentAttentionEvent[] = [];
  const options = {
    clients: { omp },
    registry,
    logger,
    onAgentAttention: (e: AgentAttentionEvent) => attention.push(e),
  };
  const manager = new AgentManager(options);
  const agent = await manager.createAgent(
    { provider: "omp", cwd, model: "openai-codex/gpt-5.4" },
    undefined,
    {
      workspaceId: "workspace",
      env: { WORK_FLAG: "keep" },
      labels: { task: "current" },
    },
  );
  const { id } = agent;
  const original = runtime.latestSession();
  onTestFinished(async () => {
    manager.prepareForShutdown();
    await manager.flushForShutdown();
    await manager.closeAgent(id);
    await registry.flush();
    await rm(cwd, { recursive: true, force: true });
    vi.useRealTimers();
  });
  async function tick(ms: number, owner = manager) {
    await owner.flush();
    await vi.advanceTimersByTimeAsync(ms);
    await owner.flush();
    await registry.flush();
  }
  async function crash() {
    const turn = manager.streamAgent(id, "continue task");
    await turn.next();
    original.beginTurn();
    original.acceptPrompt("continue task");
    original.emit(death);
    for await (const _event of turn) {
      /* drain */
    }
    await tick(0);
    return (await registry.get(id))?.crashRecovery;
  }
  return { manager, runtime, original, registry, id, cwd, options, attention, tick, crash };
}

test("a real OMP exit reopens the same writer; echo and turn start are not proof of work", async () => {
  const { manager, runtime, registry, id, cwd, attention, tick, crash } = await setup();
  const marker = await crash();
  expect(marker).toMatchObject({ status: "pending", reason: "SIGTERM", attempts: 0 });
  await tick(1500);
  const resumed = runtime.latestSession();
  expect(runtime.recordedLaunches.at(-1)).toMatchObject({
    session: "/tmp/omp-session",
    cwd,
    env: { WORK_FLAG: "keep" },
  });
  expect(resumed.prompts).toHaveLength(1);
  resumed.beginTurn();
  resumed.acceptPrompt(resumed.prompts[0]!.message);
  await tick(6000);
  expect((await registry.get(id))?.crashRecovery).toEqual({
    ...marker,
    attempts: 1,
    status: "checking",
  });
  resumed.streamAssistantText("Inspecting changed files");
  await tick(5000);
  expect((await registry.get(id))?.crashRecovery?.status).toBe("recovered");
  resumed.finishTurn();
  await tick(0);
  expect(await registry.get(id)).toMatchObject({
    lastStatus: "idle",
    labels: { task: "current" },
    workspaceId: "workspace",
    crashRecovery: { ...marker, status: "recovered", attempts: 1 },
  });
  expect(attention.map((e) => e.reason)).toEqual(["finished"]);
  const next = manager.streamAgent(id, "new instruction");
  await next.next();
  await tick(0);
  expect((await registry.get(id))?.crashRecovery).toBeUndefined();
  await manager.cancelAgentRun(id);
  await next.return(undefined);
});

test("autonomous OMP work recovers; repeated immediate deaths share one bounded incident", async () => {
  const { manager, runtime, original, registry, id, tick, attention } = await setup();
  original.emit({ type: "agent_start" });
  original.beginTurn();
  original.emit(death);
  await tick(0);
  const marker = (await registry.get(id))?.crashRecovery;
  expect(marker?.status).toBe("pending");
  for (const delay of [1500, 5000]) {
    await tick(delay);
    const session = runtime.latestSession();
    session.beginTurn();
    session.streamAssistantText("working");
    session.emit(death);
    await tick(0);
  }
  await tick(120_000);
  expect(runtime.allSessions()).toHaveLength(3);
  expect((await registry.get(id))?.crashRecovery).toEqual({
    ...marker,
    status: "exhausted",
    attempts: 2,
  });
  expect(manager.getAgent(id)?.lifecycle).toBe("error");
  expect(attention.map((e) => e.reason)).toEqual(["error"]);
});

test("a stalled recovery is interrupted before a retry, and an empty second turn exhausts", async () => {
  const { runtime, registry, id, tick, crash, attention } = await setup();
  const marker = await crash();
  await tick(1500);
  const stalled = runtime.latestSession();
  stalled.beginTurn();
  stalled.acceptPrompt(stalled.prompts[0]!.message);
  await tick(90_000);
  expect(stalled.abortRequested).toBe(true);
  await tick(5000);
  const retried = runtime.latestSession();
  expect(retried).not.toBe(stalled);
  retried.beginTurn();
  retried.finishTurn();
  await tick(0);
  expect((await registry.get(id))?.crashRecovery).toEqual({
    ...marker,
    status: "exhausted",
    attempts: 2,
  });
  expect(attention.map((e) => e.reason)).toEqual(["error"]);
});

test("failed reloads count even while the live agent is absent and raise durable error attention", async () => {
  const { manager, runtime, registry, id, tick, crash, attention } = await setup();
  const marker = await crash();
  for (const delay of [1500, 5000]) {
    runtime.failNextStart(new Error("cannot reopen"));
    await tick(delay);
    expect(manager.getAgent(id)).toBeNull();
  }
  expect(await registry.get(id)).toMatchObject({
    lastStatus: "error",
    attentionReason: "error",
    requiresAttention: true,
    crashRecovery: { ...marker, status: "exhausted", attempts: 2 },
    persistence: { nativeHandle: "/tmp/omp-session" },
    launchEnv: { WORK_FLAG: "keep" },
  });
  expect(attention.map((e) => e.reason)).toEqual(["error"]);
});

test("a wrong-session reopen never receives a prompt or replaces the stored handle", async () => {
  const { runtime, registry, id, crash, tick } = await setup();
  const marker = await crash();
  runtime.queueSessionSetup((session) => {
    session.state = { ...session.state, sessionId: "wrong", sessionFile: "/tmp/wrong" };
  });
  await tick(1500);
  expect(runtime.latestSession().prompts).toEqual([]);
  expect(runtime.latestSession().closed).toBe(true);
  expect((await registry.get(id))?.persistence?.nativeHandle).toBe("/tmp/omp-session");
  await tick(5000);
  const resumed = runtime.latestSession();
  expect(resumed.prompts).toHaveLength(1);
  resumed.beginTurn();
  resumed.streamAssistantText("done");
  resumed.finishTurn();
  await tick(0);
  expect((await registry.get(id))?.crashRecovery).toEqual({
    ...marker,
    attempts: 2,
    status: "recovered",
  });
});

test("a recovery prompt transport failure uses the remaining attempt, not a new incident", async () => {
  const { runtime, registry, id, tick, crash, attention } = await setup();
  const marker = await crash();
  runtime.queueSessionSetup((session) => {
    vi.spyOn(session, "prompt").mockRejectedValueOnce(new OmpPromptTransportError("closed"));
  });
  await tick(1500);
  await tick(0);
  expect((await registry.get(id))?.crashRecovery).toEqual({
    ...marker,
    attempts: 1,
    status: "pending",
  });
  await tick(5000);
  const retried = runtime.latestSession();
  expect(retried.prompts).toHaveLength(1);
  retried.beginTurn();
  retried.streamAssistantText("finished");
  retried.finishTurn();
  await tick(0);
  expect((await registry.get(id))?.crashRecovery).toEqual({
    ...marker,
    attempts: 2,
    status: "recovered",
  });
  expect(attention.map((e) => e.reason)).toEqual(["finished"]);
});

test("a provider rejection during recovery raises attention without retrying", async () => {
  const { runtime, registry, id, tick, crash, attention } = await setup();
  const marker = await crash();
  await tick(1500);
  const resumed = runtime.latestSession();
  resumed.beginTurn();
  resumed.finishTurn({
    role: "assistant",
    content: [],
    stopReason: "error",
    errorMessage: "not authorized",
  });
  await tick(0);
  await tick(120_000);
  expect(runtime.allSessions()).toHaveLength(2);
  expect((await registry.get(id))?.crashRecovery).toEqual({
    ...marker,
    attempts: 1,
    status: "exhausted",
  });
  expect(attention.map((e) => e.reason)).toEqual(["error"]);
});

test("manual Stop during a recovery turn removes the incident and cancels its watchdog", async () => {
  const { manager, runtime, registry, id, tick, crash } = await setup();
  await crash();
  await tick(1500);
  const resumed = runtime.latestSession();
  resumed.beginTurn();
  resumed.onAbort = () => resumed.emit(death);
  await cancelAgentRunCommand({ agentManager: manager, logger }, id);
  await tick(120_000);
  expect((await registry.get(id))?.crashRecovery).toBeUndefined();
  expect(runtime.allSessions()).toHaveLength(2);
});

test("Stop during an in-flight reopen cancels admission even without a live agent", async () => {
  const { manager, runtime, registry, id, tick, crash } = await setup();
  await crash();
  const ready = new Promise<() => void>((resolve) => {
    runtime.queueSessionSetup((session) => resolve(session.holdStateRequests()));
  });
  await vi.advanceTimersByTimeAsync(1500);
  const release = await ready;
  expect(manager.getAgent(id)).toBeNull();
  try {
    expect((await cancelAgentRunCommand({ agentManager: manager, logger }, id)).cancelled).toBe(
      true,
    );
  } finally {
    release();
  }
  await tick(120_000);
  expect(runtime.latestSession().prompts).toEqual([]);
  expect((await registry.get(id))?.crashRecovery).toBeUndefined();
});

test.each(["stop", "archive", "new prompt", "reload", "shutdown"])(
  "%s supersedes queued recovery",
  async (action) => {
    const { manager, runtime, registry, id, tick, crash } = await setup();
    await crash();
    if (action === "stop") await cancelAgentRunCommand({ agentManager: manager, logger }, id);
    if (action === "archive") await manager.archiveAgentForClient(id);
    if (action === "reload") await manager.reloadAgentSession(id);
    if (action === "shutdown") manager.prepareForShutdown();
    if (action === "new prompt") {
      const next = manager.streamAgent(id, "do something else");
      await next.next();
      await tick(0);
      await manager.cancelAgentRun(id);
      await next.return(undefined);
    }
    await tick(120_000);
    const prompts = runtime
      .allSessions()
      .flatMap((session) => session.prompts.map((p) => p.message));
    expect(prompts).toEqual(
      action === "new prompt" ? ["continue task", "do something else"] : ["continue task"],
    );
    if (action !== "shutdown") expect((await registry.get(id))?.crashRecovery).toBeUndefined();
  },
);

test.each(["idle", "stop", "provider rejection", "stop timeout"])(
  "%s never starts crash recovery",
  async (action) => {
    const { manager, original, runtime, id, tick } = await setup();
    if (action === "idle") original.emit(death);
    else {
      const turn = manager.streamAgent(id, "work");
      await turn.next();
      original.beginTurn();
      if (action === "stop") {
        original.onAbort = () => original.emit(death);
        await manager.cancelAgentRun(id);
      } else if (action === "stop timeout") original.emit({ ...death, stopTimedOut: true });
      else
        original.finishTurn({
          role: "assistant",
          content: [],
          stopReason: "error",
          errorMessage: "OMP process exited with code 143 and signal SIGTERM",
        });
      for await (const _event of turn) {
        /* drain */
      }
    }
    await tick(120_000);
    expect(manager.getAgent(id)?.crashRecovery).toBeUndefined();
    expect(runtime.allSessions()).toHaveLength(1);
  },
);

test("a daemon restart during an attempt carries its budget and does not send a second generic resume", async () => {
  const { manager, runtime, registry, options, id, tick, crash } = await setup();
  const marker = await crash();
  await tick(1500);
  manager.prepareForShutdown();
  await manager.closeAgent(id);
  const next = new AgentManager(options);
  const dispatch = vi.fn(async () => {});
  const recovery = createRestartRecovery({
    storage: registry,
    settings: () => ({ enabled: true, prompt: "resume" }),
    eligible: async () => true,
    dispatch,
    recoverCrash: (agentId) => next.recoverPendingCrash(agentId),
    report: (_id, error) => {
      throw error;
    },
  });
  await recovery.prepareStartup();
  recovery.resumePending();
  await recovery.waitForResume(id, new AbortController().signal);
  await tick(5000, next);
  expect(dispatch).not.toHaveBeenCalled();
  expect(runtime.latestSession().prompts).toHaveLength(1);
  runtime.latestSession().emit(death);
  await tick(120_000, next);
  expect((await registry.get(id))?.crashRecovery).toEqual({
    ...marker,
    status: "exhausted",
    attempts: 2,
  });
  await next.closeAgent(id);
});
