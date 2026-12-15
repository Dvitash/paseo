import assert from "node:assert/strict";
import { test } from "node:test";
import { ForceGate, SteerBands, SteerSends, pendingSteers } from "./steers.mjs";

function bands(open = () => true) {
  const events = [];
  return { events, bands: new SteerBands((event) => events.push(event), open) };
}

test("pending steers become one-line band items keyed by the sent messageId", () => {
  const items = pendingSteers({
    pendingSteers: [
      { messageId: "m1", text: "  check\n\tthe   tests ", state: "steering" },
      { messageId: "m2", text: "x".repeat(400), state: "forcing" },
    ],
  });
  assert.deepEqual(items[0], { id: "m1", text: "check the tests", state: "steering" });
  assert.equal(items[1].text.length, 320);
  assert.equal(items[1].state, "forcing");
  assert.deepEqual(pendingSteers({}), []);
});

test("a band is emitted once per change, cleared once, and re-sent to a fresh chat", () => {
  const { events, bands: band } = bands();
  const waiting = [{ id: "m1", text: "a", state: "steering" }];
  band.publish("agent", []);
  band.publish("agent", waiting);
  band.publish("agent", waiting); // duplicate agent_update
  band.publish("agent", [{ ...waiting[0], state: "forcing" }]);
  band.publish("agent", []); // delivered
  band.publish("agent", []); // late duplicate
  assert.deepEqual(
    events.map((event) => event.items.map((item) => item.state)),
    [["steering"], ["forcing"], []],
  );
  band.publish("agent", [], true);
  assert.deepEqual(events.at(-1), { type: "steer", id: "agent", items: [] });
});

test("closed chats get no band events but still see the latest on open", () => {
  let open = false;
  const { events, bands: band } = bands(() => open);
  const waiting = [{ id: "m1", text: "a", state: "steering" }];
  band.publish("agent", waiting);
  assert.equal(events.length, 0);
  open = true;
  band.publish("agent", waiting);
  assert.equal(events.length, 0, "unchanged snapshot is not re-sent by updates");
  band.publish("agent", waiting, true);
  assert.deepEqual(events, [{ type: "steer", id: "agent", items: waiting }]);
});

test("a directory reload clears bands of agents that left it", () => {
  const { events, bands: band } = bands();
  band.publish("gone", [{ id: "m1", text: "a", state: "steering" }]);
  band.publish("kept", [{ id: "m2", text: "b", state: "steering" }]);
  events.length = 0;
  band.retain((id) => id === "kept");
  assert.deepEqual(events, [{ type: "steer", id: "gone", items: [] }]);
});

function daemon() {
  const calls = [];
  const answers = [];
  const force = (agentId, messageId) => {
    calls.push([agentId, messageId]);
    return new Promise((resolve) => answers.push(resolve));
  };
  return { calls, answers, force };
}

const tick = () => new Promise((resolve) => setImmediate(resolve));

test("a force pressed before the steer's ack waits for it, then forces that steer once", async () => {
  const sends = new SteerSends();
  const gate = new ForceGate(sends);
  const { calls, answers, force } = daemon();
  const settle = sends.begin("m1");
  const first = gate.run("agent", "m1", force);
  const duplicate = gate.run("agent", "m1", force);
  await tick();
  assert.equal(calls.length, 0, "no force may reach the daemon before the steer");
  settle({ dispatch: "steered", messageId: "m1" });
  await tick();
  assert.deepEqual(calls, [["agent", "m1"]]);
  answers[0]({ forced: ["m0", "m1"] });
  assert.deepEqual(await Promise.all([first, duplicate]), [
    ["m0", "m1"],
    ["m0", "m1"],
  ]);
});

test("a latched force is dropped when its send fails or starts a turn instead", async () => {
  const sends = new SteerSends();
  const gate = new ForceGate(sends);
  const { calls, force } = daemon();
  const failed = sends.begin("m1");
  const started = sends.begin("m2");
  const forFailed = gate.run("agent", "m1", force);
  const forStarted = gate.run("agent", "m2", force);
  failed(null);
  started({ dispatch: "started" });
  assert.deepEqual(await Promise.all([forFailed, forStarted]), [[], []]);
  assert.equal(calls.length, 0, "an idle agent's new turn is never interrupted");
});

test("after the ack a force goes straight to the daemon, keyed by its steer", async () => {
  const sends = new SteerSends();
  const gate = new ForceGate(sends);
  const { calls, answers, force } = daemon();
  sends.begin("m1")({ dispatch: "steered" });
  assert.equal(sends.answer("m1"), undefined);
  const a = gate.run("agent", "m1", force);
  const b = gate.run("agent", "m2", force);
  await tick();
  assert.deepEqual(calls, [
    ["agent", "m1"],
    ["agent", "m2"],
  ]);
  answers[0]({ forced: ["m1"] });
  answers[1]({ forced: [], reason: "none_pending" });
  assert.deepEqual(await Promise.all([a, b]), [["m1"], []]);
});

test("a failed force releases the gate and surfaces the error", async () => {
  const gate = new ForceGate(new SteerSends());
  await assert.rejects(
    gate.run("agent", "m1", async () => {
      throw new Error("offline");
    }),
    /offline/,
  );
  assert.deepEqual(await gate.run("agent", "m1", async () => ({ forced: ["m1"] })), ["m1"]);
});
