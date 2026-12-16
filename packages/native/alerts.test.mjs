import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { mkdtempSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { setImmediate } from "node:timers/promises";
import { test } from "node:test";
import { agentAlerts, boardAlerts, configureAlerts, createAlerts } from "./alerts.mjs";

const agent = (status, more = {}) => ({ title: "Fix login", status, updatedAt: "t1", ...more });
const permission = { id: "p1", provider: "omp", name: "bash", kind: "tool", title: "rm -rf build" };

test("a finished turn rings once; snapshots, verify agents and subagents never do", () => {
  const track = agentAlerts();
  assert.deepEqual(track("a", agent("idle", { attentionReason: "finished" }), { snapshot: true }), []);
  track("a", agent("running"), { snapshot: true });
  const [done] = track("a", agent("idle", { attentionReason: "finished" }));
  assert.equal(done.kind, "completion");
  assert.deepEqual(done.open, { target: "chat", agent: "a" });
  assert.deepEqual(track("a", agent("idle", { attentionReason: "finished" })), []);
  for (const extra of [{ verify: true }, { parentId: "parent" }]) {
    track("v", agent("running", extra));
    assert.deepEqual(track("v", agent("idle", { attentionReason: "finished", ...extra })), []);
  }
});

test("a permission pauses the turn, rings once per request, and the finish still rings", () => {
  const track = agentAlerts();
  track("a", agent("running"));
  const [ask] = track("a", agent("waiting"), { permissions: [permission] });
  assert.equal(ask.kind, "permissions");
  assert.match(ask.body, /rm -rf build/);
  assert.deepEqual(track("a", agent("waiting"), { permissions: [permission] }), []);
  track("a", agent("running"));
  assert.equal(track("a", agent("idle", { attentionReason: "finished" }))[0].kind, "completion");
  // A permission already pending at connect is not news.
  const fresh = agentAlerts();
  assert.deepEqual(fresh("b", agent("waiting"), { snapshot: true, permissions: [permission] }), []);
  assert.deepEqual(fresh("b", agent("waiting"), { permissions: [permission] }), []);
});

test("an errored turn is a blocked alert", () => {
  const track = agentAlerts();
  track("a", agent("running"));
  const [alert] = track("a", agent("error", { attentionReason: "error" }));
  assert.equal(alert.kind, "blocked");
});

const board = (slices) => ({ boards: [{ repo: "bac", name: "Be a Cheater", slices }] });
const slice = (id, status, more = {}) => ({ id, status, title: `Card ${id}`, ...more });

test("board cards ring on ready, blocked and new picks, never on the first push", () => {
  const track = boardAlerts();
  assert.deepEqual(track(board([slice("s1", "blocked"), slice("s2", "working")])), []);
  assert.deepEqual(track(board([slice("s1", "blocked"), slice("s2", "working")])), []);
  const alerts = track(
    board([
      slice("s1", "blocked"),
      slice("s2", "ready", { changes: "Adds a lobby" }),
      slice("s3", "failed", { note: "no GPU" }),
      slice("s4", "asking", { pick: { ask: "Which icon?", options: [] } }),
    ]),
  );
  assert.deepEqual(
    alerts.map((a) => [a.kind, a.open.slice, a.open.pick]),
    [
      ["completion", "s2", false],
      ["blocked", "s3", false],
      ["decisions", "s4", true],
    ],
  );
  assert.equal(alerts[2].open.repo, "bac");
  assert.match(alerts[1].body, /no GPU/);
  assert.deepEqual(
    track(board([slice("s4", "asking", { pick: { ask: "Which icon?", options: [] } })])),
    [],
  );
});

function harness(options = {}) {
  const calls = [];
  const opened = [];
  const monitors = [];
  let next = 40;
  const alerts = createAlerts({
    onOpen: (open) => opened.push(open),
    exec: async (cmd, args) => {
      calls.push(args);
      return { stdout: `(uint32 ${options.id ?? next++},)\n` };
    },
    spawn: () => {
      const child = new EventEmitter();
      child.stdout = new PassThrough();
      child.kill = () => {};
      monitors.push(child);
      return child;
    },
    play: async () => {},
    platform: "linux",
    owner: 100,
    isAlive: (pid) => pid === 200,
    ...options,
  });
  const signal = (line) => monitors.at(-1).stdout.write(`${line}\n`);
  return { alerts, calls, opened, signal };
}
const alert = (kind, key, slot = "agent:a") => ({
  kind,
  key,
  slot,
  title: "Agent finished",
  body: "<b>Fix</b> & ship",
  open: { target: "chat", agent: "a" },
});
const PATH = "/org/freedesktop/Notifications: org.freedesktop.Notifications";

test("muted kinds stay silent and each event key notifies once", async () => {
  configureAlerts({ alerts: { blocked: false } });
  const { alerts, calls } = harness();
  assert.equal(alerts.deliver(alert("blocked", "k0")), false);
  assert.equal(alerts.deliver(alert("completion", "k1")), true);
  assert.equal(alerts.deliver(alert("completion", "k1")), false);
  await setImmediate();
  assert.equal(calls.length, 1);
  // Markup is escaped before it becomes a GVariant string.
  assert.ok(calls[0].includes(JSON.stringify("&lt;b&gt;Fix&lt;/b&gt; &amp; ship")));
  alerts.close();
  configureAlerts({});
});

test("a later alert about the same chat replaces its banner; a click opens it", async () => {
  configureAlerts({});
  const { alerts, calls, opened, signal } = harness();
  alerts.deliver(alert("completion", "k1"));
  await setImmediate();
  alerts.deliver(alert("permissions", "k2"));
  await setImmediate();
  assert.ok(calls[0].includes("uint32 0"));
  assert.ok(calls[1].includes("uint32 40"));
  signal(`${PATH}.ActionInvoked (uint32 41, 'default')`);
  signal(`${PATH}.ActionInvoked (uint32 99, 'default')`);
  await setImmediate();
  assert.deepEqual(opened, [{ target: "chat", agent: "a" }]);
  signal(`${PATH}.NotificationClosed (uint32 41, uint32 2)`);
  signal(`${PATH}.ActionInvoked (uint32 41, 'default')`);
  await setImmediate();
  assert.equal(opened.length, 1);
  alerts.close();
});

test("Windows toasts carry agent text as XML text and replace by slot", async () => {
  configureAlerts({});
  const toasts = [];
  let monitors = 0;
  const alerts = createAlerts({
    onOpen: () => {},
    platform: "win32",
    exec: async (cmd, args, options) => {
      toasts.push({ cmd, args, ...options.env });
      return { stdout: "" };
    },
    spawn: () => monitors++,
    play: async () => {},
  });
  alerts.deliver({ ...alert("completion", "k1"), body: "<b>Fix</b> & \x1b[1mship" });
  alerts.deliver(alert("permissions", "k2"));
  alerts.deliver(alert("completion", "k3", "card:other"));
  await setImmediate();
  assert.equal(monitors, 0);
  assert.match(toasts[0].cmd, /WindowsPowerShell/);
  assert.ok(toasts[0].args.includes("-EncodedCommand"));
  assert.match(toasts[0].PASEO_TOAST, /<text>&lt;b&gt;Fix&lt;\/b&gt; &amp; \[1mship<\/text>/);
  assert.equal(toasts[0].PASEO_TOAST_TAG, toasts[1].PASEO_TOAST_TAG);
  assert.notEqual(toasts[0].PASEO_TOAST_TAG, toasts[2].PASEO_TOAST_TAG);
  assert.ok(toasts[0].PASEO_TOAST_TAG.length <= 64);
  alerts.close();
});

test("the running instance inherits banners of exited desktops, never a live one's", async () => {
  const dir = mkdtempSync(join(tmpdir(), "paseo-alerts-"));
  const target = (agentId) => ({ target: "chat", agent: agentId, slot: `agent:${agentId}` });
  writeFileSync(join(dir, "alerts-300.json"), JSON.stringify({ targets: [[7, target("gone")]] }));
  writeFileSync(join(dir, "alerts-200.json"), JSON.stringify({ targets: [[8, target("live")]] }));
  const { alerts, opened, signal } = harness({ stateDir: dir });
  assert.deepEqual(readdirSync(dir).sort(), ["alerts-100.json", "alerts-200.json"]);
  signal(`${PATH}.ActionInvoked (uint32 7, 'default')`);
  signal(`${PATH}.ActionInvoked (uint32 8, 'default')`);
  await setImmediate();
  assert.deepEqual(opened, [{ target: "chat", agent: "gone" }]);
  alerts.deliver(alert("completion", "k9"));
  await setImmediate();
  const saved = JSON.parse(readFileSync(join(dir, "alerts-100.json"), "utf8")).targets;
  assert.deepEqual(
    saved.map(([id]) => id),
    [7, 40],
  );
  alerts.close();
});
