import assert from "node:assert/strict";
import { test } from "node:test";
import { reviewOf, sliceCounts } from "./plugins.mjs";
import { SliceSchema } from "../../scripts/spark/verify-board/shared/board.ts";
import {
  attention,
  gameState,
  resumePane,
  sectionOf,
} from "../../scripts/spark/verify-board/client/model.ts";

const board = (slices, extra = {}) => ({
  hub: { live: null, sides: [] },
  spawns: [],
  slices,
  ...extra,
});

test("a legacy watch snapshot keeps proof and feedback but drops churn and history", () => {
  const card = SliceSchema.parse({
    id: "shop",
    status: "ready",
    diff: { add: 2, del: 0, files: 1 },
    history: [{ status: "working" }],
    shots: [{ path: "current.png" }],
    review: {
      feedback: "Show the price on the button.",
      previous: { shots: [{ path: "previous.png" }] },
      checks: [{ label: "Prices", ok: true, again: true }],
    },
  });
  const review = reviewOf(card.review);
  assert.equal("diff" in card, false);
  assert.equal("history" in card, false);
  assert.equal(card.shots[0].path, "current.png");
  assert.equal(review.previous.shots[0].path, "previous.png");
  assert.equal(review.feedback, "Show the price on the button.");
  assert.equal(review.checks[0].again, true);
});

test("review leads with the result and counts checks that passed again", () => {
  const review = reviewOf({
    checks: [
      { label: "lune run tests", ok: true, again: true },
      { label: "check --changed", ok: true, again: false },
    ],
    feedback: "**Move** the tag\n\nup a bit",
    feedback_ago: 600,
    unchanged: false,
    previous: { changes: ["", "Prices in coins"], test: "Open the shop", shots: [], videos: [] },
  });
  assert.equal(review.result, "All 2 checks passed · 1 passed again");
  assert.equal(review.ok, true);
  assert.equal(review.feedback, "Move the tag up a bit");
  assert.equal(review.feedbackAgo, "10m ago");
  assert.equal(review.previous.changes, "Prices in coins");
});

test("a failed check turns the result red and a card without checks has no result", () => {
  const failed = reviewOf({
    checks: [{ label: "a", ok: false, again: false }, { label: "b", ok: true, again: true }],
    previous: null,
  });
  assert.equal(failed.result, "1 of 2 checks failed · 1 passed again");
  assert.equal(failed.ok, false);
  assert.equal(failed.previous, null);
  const none = reviewOf({ checks: [], feedback: "Again", previous: { changes: [], shots: [], videos: [] } });
  assert.equal(none.result, null);
  assert.equal(none.feedback, "Again");
  assert.equal(reviewOf(null), undefined);
});

test("counts put each open card in one bucket and add hub and spawn asks", () => {
  const counts = sliceCounts(
    board(
      [
        { status: "working" },
        { status: "checking" },
        { status: "working", live: { ask: { text: "Which map?" } } },
        { status: "ready" },
        { status: "blocked" },
        { status: "failed" },
        { status: "approved", merged: true },
        { status: "approved", landing: { state: "landing" } },
      ],
      {
        hub: { live: { ask: { text: "Pick one" } }, sides: [{ live: null }] },
        spawns: [{ live: { ask: { text: "?" } } }, { live: null }],
      },
    ),
  );
  assert.deepEqual(counts, { working: 2, ready: 1, blocked: 2, asks: 3 });
});

test("a working card verify flags as needing attention waits on Resume, not as work", () => {
  const stopped = SliceSchema.parse({
    id: "shop",
    status: "working",
    needs_attention: true,
    owner_pane: "t7",
    live: { stale: true },
  });
  assert.equal(sectionOf(stopped), "attention");
  assert.equal(attention(stopped), true);
  assert.equal(resumePane(stopped), "t7");
  const b = board([stopped]);
  assert.equal(gameState(b), "needs");
  assert.deepEqual(sliceCounts(b), { working: 0, ready: 0, blocked: 1, asks: 0 });

  // Without a pane there is nothing to resume; once Ready the flag no longer applies.
  assert.equal(resumePane(SliceSchema.parse({ ...stopped, owner_pane: "" })), null);
  const ready = SliceSchema.parse({ ...stopped, status: "ready" });
  assert.equal(sectionOf(ready), "ready");
  assert.equal(resumePane(ready), null);
  // A board that never sends the flag keeps the card in progress.
  const legacy = SliceSchema.parse({ id: "shop", status: "working", owner_pane: "t7" });
  assert.equal(legacy.needs_attention, false);
  assert.equal(sectionOf(legacy), "working");
});
