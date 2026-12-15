import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setImmediate } from "node:timers/promises";
import { test } from "node:test";

// Grants are read from XDG_CONFIG_HOME when the module loads.
process.env.XDG_CONFIG_HOME = mkdtempSync(join(tmpdir(), "paseo-plugins-"));
const { install } = await import("./plugins.mjs");

const approve = (token) => ({
  type: "plugin.rpc",
  token,
  method: "board.act",
  input: { repo: "game", action: { op: "approve", id: "fix-hud" } },
});

async function harness(invoke) {
  const events = [];
  const calls = [];
  let status;
  const stream = () => ({
    subscribe() {},
    ready: Promise.resolve(),
    release: async () => {},
  });
  const core = {
    subscribeConnectionStatus(callback) {
      status = callback;
      return () => {};
    },
    listPlugins: async () => [
      { id: "verify-board", path: "/plugins/verify-board", status: "running" },
    ],
    getLastServerInfoMessage: () => ({ serverId: "spark" }),
    observePluginRpc: stream,
    observeTerminals: stream,
    invokePluginRpc(id, method, input) {
      calls.push({ id, method, input });
      return invoke(method, input);
    },
  };
  const plugins = install((event) => events.push(event), core, async () => []);
  status({ status: "connected" });
  await setImmediate();
  const catalog = events.findLast((e) => e.type === "plugin.catalog");
  const board = catalog.plugins.find((p) => p.id === "verify-board");
  await plugins.handle({ type: "plugin.allow", key: board.key, allow: true });
  return {
    events,
    writes: () => calls.filter((c) => c.method === "board.act"),
    results: () => events.filter((e) => e.type === "plugin.result"),
    disconnect: () => status({ status: "disconnected" }),
    plugins,
  };
}

test("an approval whose response was lost is reported uncertain and never resent", async (t) => {
  const lost = Object.assign(new Error("Connection lost"), {
    code: "DAEMON_CONNECTION_LOST",
    outcome: "unknown",
  });
  const h = await harness(async () => {
    throw lost;
  });
  t.after(() => h.plugins.close());
  await h.plugins.handle(approve(4));
  assert.deepEqual(h.results(), [
    { type: "plugin.result", token: 4, error: "Connection lost", uncertain: true },
  ]);
  assert.equal(h.writes().length, 1);
});

test("a write that timed out waiting for its answer is uncertain", async (t) => {
  const h = await harness(async () => {
    throw Object.assign(new Error("No response"), {
      code: "DAEMON_REQUEST_TIMEOUT",
    });
  });
  t.after(() => h.plugins.close());
  await h.plugins.handle(approve(5));
  assert.equal(h.results()[0].uncertain, true);
});

test("a write the transport refused before sending is a plain failure", async (t) => {
  const h = await harness(async () => {
    throw Object.assign(new Error("Transport not connected"), {
      code: "DAEMON_CONNECTION_LOST",
    });
  });
  t.after(() => h.plugins.close());
  await h.plugins.handle(approve(6));
  assert.deepEqual(h.results(), [
    { type: "plugin.result", token: 6, error: "Transport not connected" },
  ]);
});

test("a disconnect keeps drafts offline and still delivers a write's late answer", async (t) => {
  let answer;
  const h = await harness(
    () => new Promise((resolve) => (answer = resolve))
  );
  t.after(() => h.plugins.close());
  const pending = h.plugins.handle(approve(7));
  await setImmediate();
  h.disconnect();
  const offline = h.events.findLast((e) => e.type === "plugin.catalog");
  assert.deepEqual(offline, { type: "plugin.catalog", plugins: [], offline: true });
  answer({ message: "Approved fix-hud" });
  await pending;
  assert.deepEqual(h.results(), [
    {
      type: "plugin.result",
      token: 7,
      output: { agent: null, message: "Approved fix-hud" },
    },
  ]);
});
