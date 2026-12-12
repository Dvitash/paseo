import assert from "node:assert/strict";
import { setImmediate } from "node:timers/promises";
import { test } from "node:test";
import { TimelineProjection } from "../server/src/server/agent/timeline-projection.ts";
import { AgentTimeline } from "./agent-timeline.mjs";

// Use the daemon's actual projection and cursor semantics without opening a socket.
function conversation() {
  let projection = new TimelineProjection();
  let epoch = "first";
  let maxSeq = 0;
  let handler;
  let resume;
  const histories = [];
  const errors = [];
  const timeline = {
    limit: 80,
    subscribe(callback) {
      assert.equal(handler, undefined);
      handler = callback;
      return Object.assign(() => (handler = undefined), { ready: Promise.resolve() });
    },
    async refetch({ direction, cursor, limit }) {
      const window = { minSeq: 1, maxSeq, nextSeq: maxSeq + 1 };
      const page = projection.selectPage({
        direction,
        bounds: window,
        cursorSeq: cursor?.seq,
        limit: Math.min(limit, timeline.limit),
      });
      const result = {
        ...page,
        epoch,
        window,
        startCursor: page.startSeq && { epoch, seq: page.startSeq },
        endCursor: page.endSeq && { epoch, seq: page.endSeq },
      };
      timeline.onPage?.(direction, result);
      return result;
    },
  };
  const client = { agents: { ref: () => ({ timeline }) } };
  return {
    timeline,
    histories,
    errors,
    open() {
      return new AgentTimeline(
        "chat",
        client,
        (event) => {
          if (event.resume !== undefined) resume = event.resume;
          if (event.type === "history") histories.push(event.rows);
        },
        (error) => errors.push(error),
        resume,
      );
    },
    append(count, stream = false) {
      for (let i = 0; i < count; i++) {
        const seq = ++maxSeq;
        const timestamp = new Date().toISOString();
        const item = { type: "notification", message: `row ${seq}` };
        projection.append({ seq, timestamp, item });
        if (stream) handler({ epoch, seq, timestamp, event: { type: "timeline", item } });
      }
    },
    restore() {
      handler({ event: { type: "subscription_restored" } });
    },
    rewind(retireFromSeq) {
      const retirement = { seq: ++maxSeq, retireFromSeq };
      projection.retire(retirement);
      handler({ event: { type: "rewind", epoch, ...retirement } });
    },
    replace() {
      epoch = "second";
      projection = new TimelineProjection();
      maxSeq = 0;
      this.append(2);
      handler({ event: { type: "replacement", epoch } });
    },
  };
}

test("tab resume and reconnect keep older pages across a capped tail and concurrent stream", async () => {
  const feed = conversation();
  feed.append(200);
  const first = feed.open();
  await setImmediate();
  await first.older();
  assert.equal(feed.histories.at(-1)[0].seq, 41);
  first.close();
  feed.append(93);
  feed.timeline.limit = 1;
  feed.timeline.onPage = (direction) => {
    if (direction === "before") {
      feed.timeline.onPage = null;
      feed.append(2, true);
    }
  };
  const next = feed.open();
  await setImmediate();
  assert.equal(feed.histories.length, 3);
  assert.deepEqual(
    feed.histories.at(-1).map((row) => row.seq),
    Array.from({ length: 255 }, (_, i) => i + 41),
  );
  feed.append(3);
  feed.restore();
  await setImmediate();
  assert.equal(feed.histories.at(-1)[0].seq, 41);
  assert.equal(feed.histories.at(-1).at(-1).seq, 298);
  feed.rewind(270);
  await setImmediate();
  assert.equal(feed.histories.at(-1).at(-1).seq, 269);
  feed.rewind(1);
  await setImmediate();
  assert.deepEqual(feed.histories.at(-1), []);
  feed.replace();
  await setImmediate();
  assert.deepEqual(
    feed.histories.at(-1).map((row) => row.id),
    ["second:2"],
  );
  assert.deepEqual(feed.errors, []);
  next.close();
});

test("an interrupted backfill never replaces the retained tab with a partial snapshot", async () => {
  const feed = conversation();
  feed.append(100);
  const chat = feed.open();
  await setImmediate();
  feed.timeline.limit = 1;
  feed.timeline.onPage = (direction, page) => {
    if (direction === "before") page.endCursor = null;
  };
  await chat.refresh();
  assert.equal(feed.histories.length, 1);
  assert.equal(feed.errors.length, 1);
  feed.timeline.onPage = (_, page) => {
    page.entries = [];
  };
  await chat.refresh();
  assert.equal(feed.histories.length, 1);
  assert.equal(feed.errors.length, 2);
  feed.timeline.onPage = null;
  await chat.refresh();
  assert.equal(feed.histories.at(-1)[0].seq, 21);
  feed.timeline.onPage = (direction) => {
    if (direction === "before") chat.close();
  };
  await chat.refresh();
  assert.equal(feed.histories.length, 2);
});
