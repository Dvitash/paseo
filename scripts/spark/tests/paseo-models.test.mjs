import { test } from "node:test";
import assert from "node:assert/strict";
import { catalog, sliceSettings, validate } from "../paseo-models.mjs";

function fixture() {
  const agent = {
    id: "a",
    cwd: "/work",
    provider: "omp",
    model: "vendor/model",
    thinkingOptionId: "high",
    labels: { verify: "1", verify_repo: "game", verify_role: "slice", verify_slice: "lane" },
  };
  const entries = [
    {
      provider: "omp",
      enabled: true,
      models: [{ id: agent.model, thinkingOptions: [{ id: "high" }] }],
    },
    {
      provider: "codex",
      enabled: false,
      models: [{ id: "model", thinkingOptions: [{ id: "ultra" }] }],
    },
    { provider: "extra", enabled: true, models: [{ id: "new" }] },
  ];
  const client = {
    getProvidersSnapshot: async () => ({ entries }),
    listAvailableProviders: async () => ({
      providers: entries.map((p) => ({ provider: p.provider, available: true })),
    }),
    listProviderModels: async (provider) => entries.find((p) => p.provider === provider),
    fetchAgent: async () => ({ agent: { ...agent } }),
  };
  return { client, entries, agent };
}
const input = {
  repo: "game",
  slice: "lane",
  agentId: "a",
  provider: "codex",
  model: "model",
  thinking: "ultra",
  prompt: "Continue",
};

test("provider toggles and custom models are read on each call", async () => {
  const { client, entries } = fixture();
  assert.equal((await catalog(client, {}))[1].models, undefined);
  await assert.rejects(validate(client, input), /disabled/);
  entries[1].enabled = true;
  assert.equal(await validate(client, input), "model");
  assert.deepEqual((await catalog(client, { provider: "codex" }))[0].models[0].thinking, ["ultra"]);
  assert.deepEqual((await catalog(client, {}))[2].models[0].thinking, []);
  await assert.rejects(validate(client, { ...input, provider: "omp" }), /exact model/);
  await assert.rejects(validate(client, { ...input, thinking: "high" }), /ultra/);
  entries[1].enabled = false;
  await assert.rejects(validate(client, input), /disabled/);
});

test("switch is scoped, preserves chat identity and reports the observed result", async () => {
  const { client, entries, agent } = fixture();
  entries[1].enabled = true;
  await assert.rejects(sliceSettings(client, { ...input, repo: "other" }), /matching/);
  await assert.rejects(sliceSettings(client, { ...input, prompt: undefined }), /prompt/);
  client.switchAgentProvider = async (id, opts) => {
    assert.equal(id, "a");
    assert.equal(opts.activeTurnBehavior, "queue");
    return { deliveryStatus: "queued" };
  };
  assert.equal((await sliceSettings(client, input)).outcome, "queued");
  client.switchAgentProvider = async () => ({});
  assert.equal((await sliceSettings(client, input)).outcome, "mismatch");
  client.switchAgentProvider = async (_, opts) => Object.assign(agent, opts);
  assert.equal((await sliceSettings(client, input)).outcome, "confirmed");
});

test("a continuation waits for matching settings and queues once on the same chat", async () => {
  const { client, entries, agent } = fixture();
  const change = { ...input, provider: "omp", model: "vendor/next", thinking: "adaptive" };
  entries[0].models.push({ id: change.model, thinkingOptions: [{ id: change.thinking }] });
  client.setAgentModel = async (_, model) => { agent.model = model; };
  client.setAgentThinkingOption = async () => {};
  const sent = [];
  client.sendAgentMessage = async (...args) => {
    sent.push(args);
    return { deliveryStatus: "queued" };
  };
  assert.equal((await sliceSettings(client, change)).outcome, "mismatch");
  assert.deepEqual(sent, []);
  client.setAgentThinkingOption = async (_, thinking) => { agent.thinkingOptionId = thinking; };
  assert.equal((await sliceSettings(client, change)).outcome, "queued");
  assert.deepEqual(sent, [["a", "Continue", { activeTurnBehavior: "queue" }]]);
});

test("Continue reaches a chat already on the requested model and effort", async () => {
  const { client, agent } = fixture();
  const sent = [];
  client.sendAgentMessage = async (id, text) => {
    sent.push([id, text]);
    return {};
  };
  const result = await sliceSettings(client, {
    ...input, provider: "omp", model: agent.model, thinking: "high",
  });
  assert.equal(result.outcome, "confirmed");
  assert.deepEqual(sent, [["a", "Continue"]]);
});

test("same-provider updates use exact IDs and re-read the effort", async () => {
  const { client, entries, agent } = fixture();
  entries[0].models.push({ id: "vendor/next", thinkingOptions: [{ id: "adaptive" }] });
  client.setAgentModel = async (_, model, options) => {
    assert.equal(options.expectedProvider, "omp");
    agent.model = model;
  };
  client.setAgentThinkingOption = async (_, thinking) => {
    agent.thinkingOptionId = thinking;
  };
  const result = await sliceSettings(client, {
    ...input,
    prompt: undefined,
    provider: "omp",
    model: "vendor/next",
    thinking: "adaptive",
  });
  assert.equal(result.outcome, "confirmed");
  assert.equal(result.thinking, "adaptive");
});

test("a spawn that owns the slice is accepted only by role, repo and its OMP session", async () => {
  const { client, agent } = fixture();
  Object.assign(agent, {
    labels: { verify: "1", verify_repo: "game", verify_role: "spawn" },
    persistence: { provider: "omp", sessionId: "s", nativeHandle: "/sessions/owner.jsonl" },
  });
  const spawn = { agentId: "a", repo: "game", slice: "lane", role: "spawn", session: "/sessions/owner.jsonl" };
  assert.equal((await sliceSettings(client, spawn)).agentId, "a");
  await assert.rejects(sliceSettings(client, { ...spawn, session: "/sessions/other.jsonl" }), /matching/);
  await assert.rejects(sliceSettings(client, { ...spawn, session: undefined }), /matching/);
  await assert.rejects(sliceSettings(client, { ...spawn, repo: "other" }), /matching/);
  await assert.rejects(sliceSettings(client, { ...spawn, role: "slice" }), /matching/);
  agent.labels.verify_role = "hub";
  await assert.rejects(sliceSettings(client, spawn), /matching/);
});

test("a spawn already switched off OMP keeps its labels and is not relabelled", async () => {
  const { client, entries, agent } = fixture();
  entries[1].enabled = true;
  Object.assign(agent, {
    provider: "codex",
    model: "model",
    thinkingOptionId: "ultra",
    labels: { verify: "1", verify_repo: "game", verify_role: "spawn" },
    persistence: { provider: "codex", sessionId: "c", nativeHandle: "codex-thread" },
  });
  const spawn = { agentId: "a", repo: "game", slice: "lane", role: "spawn", session: "/sessions/owner.jsonl" };
  assert.equal((await sliceSettings(client, spawn)).provider, "codex");
  await assert.rejects(sliceSettings(client, { ...spawn, repo: "other" }), /matching/);
  const result = await sliceSettings(client, { ...spawn, provider: "codex", model: "model", thinking: "ultra" });
  assert.equal(result.outcome, "confirmed");
  assert.deepEqual(agent.labels, { verify: "1", verify_repo: "game", verify_role: "spawn" });
});
