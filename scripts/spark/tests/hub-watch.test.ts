// What the orchestrator's board watcher raises (spark/hub-watch.ts), driven
// with board reads and a made-up clock. Run: bun test tests/hub-watch.test.ts
import { describe, expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  type BoardView,
  type Change,
  REMIND_MS,
  Watch,
  openAskLines,
  pruneBatch,
  scoped,
  seedActs,
  snapshot,
} from "../hub-watch.ts";
import { TurnCache, collectSliceImages, detectImageMime, slimSlicePayload } from "../verify-hub.ts";

const T0 = Date.parse("2026-12-01T12:00:00Z");
const MIN = 60_000;
const iso = (ms: number) => new Date(ms).toISOString();

type Card = NonNullable<BoardView["slices"]>[number];
const card = (id: string, status: string, extra: Partial<Card> = {}): Card => ({
  id,
  title: id.toUpperCase(),
  status,
  updated: iso(T0),
  ...extra,
});
const board = (...slices: Card[]) => snapshot({ slices, spawns: [] });
const texts = (cs: Change[]) => cs.map((c) => c.text);

// A watch that has read `cards` once at T0 (nothing waiting then).
function started(...cards: Card[]) {
  const w = new Watch();
  expect(w.read(board(...cards), T0)).toEqual([]);
  return w;
}

// Status history from the range-gun-racks resubmission on Dec 15.
test("a submitted card never starts a review turn, even on startup or a later reminder", () => {
  const id = "range-gun-racks";
  const submitted = board(card(id, "checking", { updated: "2026-12-15T13:20:03+00:00" }));
  const ready = board(card(id, "ready", { updated: "2026-12-15T13:20:05+00:00" }));
  const start = Date.parse("2026-12-15T13:20:03Z");
  const watch = new Watch();
  expect(watch.read(submitted, start)).toEqual([]);
  expect(watch.read(ready, start + 2_000)).toEqual([]);
  expect(watch.remind(start + 2 * REMIND_MS)).toEqual([]);
  expect(new Watch().read(ready, start + 2 * REMIND_MS)).toEqual([]);
});

describe("seen once, never handled", () => {
  test("a blocked card nobody opens is raised again after REMIND_MS, saying how long it waited", () => {
    const w = started(card("a", "working"));
    const [note] = w.read(board(card("a", "blocked")), T0 + MIN);
    expect(note).toEqual({
      text: "a (A) is blocked.",
      act: true,
      slice: "a",
      kind: "blocked",
    });
    expect(w.remind(T0 + MIN + REMIND_MS - 1)).toEqual([]);
    const [again] = w.remind(T0 + MIN + REMIND_MS);
    expect(again.act).toBe(true);
    expect(again.text).toContain("a (A) has waited 5m blocked, and nobody has opened it");
  });

  test("a waiting card that leaves the board stops being reminded", () => {
    const w = started(card("unpushed-main-eff3e08", "working"));
    w.read(board(card("unpushed-main-eff3e08", "blocked")), T0 + MIN);
    w.read(board(), T0 + 2 * MIN);
    expect(w.remind(T0 + MIN + 3 * REMIND_MS)).toEqual([]);
  });

  test("blocked, failed and a stopped landing get reminders; asking is the user's and gets none", () => {
    const w = started(
      card("b", "working"),
      card("f", "working"),
      card("l", "approved"),
      card("q", "working"),
    );
    w.read(
      board(
        card("b", "blocked", { note: "which map?" }),
        card("f", "failed"),
        card("l", "approved", { landing: { state: "needs-agent", reason: "conflict" } }),
        card("q", "asking", {
          pick: { ask: "Red or blue?", options: [{ id: "red" }, { id: "blue" }] },
        }),
      ),
      T0,
    );
    const due = texts(w.remind(T0 + REMIND_MS));
    expect(due).toHaveLength(3);
    expect(due[0]).toStartWith("b (B) has waited 5m blocked");
    expect(due[1]).toStartWith("f (F) has waited 5m failed");
    expect(due[2]).toStartWith("l (L) has waited 5m with its landing stopped");
  });

  test("a reminder goes out once per interval, not on every poll", () => {
    const w = started(card("a", "working"));
    w.read(board(card("a", "blocked")), T0);
    const polls = [];
    for (let t = T0; t <= T0 + 2 * REMIND_MS + 10_000; t += 3_000) polls.push(...w.remind(t));
    expect(texts(polls).map((t) => t.split(",")[0])).toEqual([
      "a (A) has waited 5m blocked",
      "a (A) has waited 10m blocked",
    ]);
  });

  test("acted on since the note: no reminder, even while the card stays blocked for the user", () => {
    const w = started(card("a", "working"));
    w.read(board(card("a", "blocked")), T0);
    w.acted("a", T0 + MIN);
    expect(w.remind(T0 + REMIND_MS)).toEqual([]);
    expect(w.remind(T0 + 10 * REMIND_MS)).toEqual([]);
  });

  test("an act before the note does not count, and a card that turns blocked again starts over", () => {
    const w = started(card("a", "working"));
    w.acted("a", T0 - MIN);
    w.read(board(card("a", "blocked")), T0);
    expect(w.remind(T0 + REMIND_MS)).toHaveLength(1);
    w.acted("a", T0 + REMIND_MS + 1);
    // Unblocked, working, blocked again: a new note, so a new wait.
    w.read(board(card("a", "working")), T0 + 2 * REMIND_MS);
    w.read(board(card("a", "blocked")), T0 + 3 * REMIND_MS);
    expect(w.remind(T0 + 4 * REMIND_MS)).toHaveLength(1);
  });
});

describe("stuck approvals", () => {
  test("raised once when the card turns stuck, with the landing's state and reason", () => {
    const landing = { state: "landing", reason: "push gate" };
    const w = started(card("s", "approved", { landing }));
    const stuck = card("s", "approved", { landing, stuck: true, stuck_for: 11 * 60 });
    const found = w.read(board(stuck), T0 + MIN);
    expect(found).toHaveLength(1);
    expect(found[0].act).toBe(true);
    expect(found[0].text).toStartWith(
      "s (S) is stuck: approved 11m ago and still not in main; landing landing: push gate.",
    );
    expect(w.read(board({ ...stuck, stuck_for: 20 * 60 }), T0 + 10 * MIN)).toEqual([]);
    expect(w.remind(T0 + 30 * MIN)).toEqual([]);
  });
});

describe("cards already waiting at the first read", () => {
  test("one turn-starting note lists every waiting card; working, asking and ready cards are left out", () => {
    const w = new Watch();
    const found = w.read(
      board(
        card("r", "ready", { updated: iso(T0 - 30 * MIN) }),
        card("b", "blocked", { note: "needs a key", updated: iso(T0 - 30 * MIN) }),
        card("f", "failed"),
        card("l", "approved", { landing: { state: "needs-agent", reason: "tests failed" } }),
        card("s", "approved", { stuck: true, stuck_for: 900 }),
        card("st", "working", { stale: true }),
        card("x", "working", { stale: true, stopped: { ago: 240 } }),
        card("w", "working"),
        card("q", "asking"),
      ),
      T0,
    );
    expect(found).toHaveLength(1);
    expect(found[0].act).toBe(true);
    expect(found[0].text.split("\n")).toEqual([
      "Waiting when I started:",
      "  - b (B): blocked: needs a key, waiting 30m",
      "  - f (F): failed, waiting 1m",
      "  - l (L): stopped landing: tests failed, waiting 1m",
      "  - s (S): stuck: approved 15m ago and still not in main; landing not started, waiting 1m",
      "  - st (ST): stalled: no activity for a while, waiting 1m",
      "  - x (X): its agent ended its turn 4m ago without posting ready, blocked or failed, and its session sits idle with nothing to wake it, waiting 1m",
    ]);
    // Its wait runs from when the card went up: the reminder says so.
    expect(texts(w.remind(T0 + REMIND_MS))[0]).toStartWith("b (B) has waited 35m blocked");
  });

  test("a card the orchestrator handled before it restarted is listed, starts no turn and gets no reminder", () => {
    const w = new Watch();
    seedActs(w, [
      {
        type: "message",
        timestamp: iso(T0 - 5 * MIN),
        message: {
          role: "assistant",
          content: [
            { type: "toolCall", id: "c1", name: "hub_slice", arguments: { slice: "r" } },
            {
              type: "toolCall",
              id: "c2",
              name: "hub_message",
              arguments: { slice: "b", text: "x" },
            },
          ],
        },
      },
      {
        type: "message",
        timestamp: iso(T0 - 5 * MIN),
        message: { role: "toolResult", toolCallId: "c1", toolName: "hub_slice" },
      },
      // A failed call is no act.
      {
        type: "message",
        timestamp: iso(T0 - 5 * MIN),
        message: { role: "toolResult", toolCallId: "c2", toolName: "hub_message", isError: true },
      },
    ]);
    const [note] = w.read(board(card("r", "blocked", { updated: iso(T0 - 10 * MIN) })), T0);
    expect(note.act).toBe(false);
    expect(note.text).toContain("you acted on it since");
    expect(w.remind(T0 + 3 * REMIND_MS)).toEqual([]);
    const w2 = new Watch();
    seedActs(w2, [
      {
        type: "message",
        timestamp: iso(T0 - 5 * MIN),
        message: {
          role: "assistant",
          content: [
            {
              type: "toolCall",
              id: "c2",
              name: "hub_message",
              arguments: { slice: "b", text: "x" },
            },
          ],
        },
      },
      {
        type: "message",
        timestamp: iso(T0 - 5 * MIN),
        message: { role: "toolResult", toolCallId: "c2", toolName: "hub_message", isError: true },
      },
    ]);
    expect(w2.read(board(card("b", "blocked", { updated: iso(T0 - 10 * MIN) })), T0)[0].act).toBe(
      true,
    );
  });

  test("a slice first seen later raises its own note when it already waits", () => {
    const w = started(card("a", "working"));
    expect(
      w.read(board(card("a", "working"), card("n", "blocked"), card("m", "working")), T0 + MIN),
    ).toEqual([
      {
        text: "New on the board and already waiting: n (N): blocked, waiting 1m.",
        act: true,
        slice: "n",
        kind: "blocked",
      },
    ]);
    expect(w.remind(T0 + MIN + REMIND_MS)).toHaveLength(1);
  });

  test("nothing waiting at the first read raises nothing", () => {
    expect(
      new Watch().read(board(card("w", "working"), card("d", "approved", { merged: "abc" })), T0),
    ).toEqual([]);
  });
});

describe("an agent that stopped without posting", () => {
  test("raised once, saying it ended its turn without posting", () => {
    const w = started(card("a", "working"));
    const found = w.read(
      board(card("a", "working", { stale: true, stopped: { ago: 200 } })),
      T0 + 4 * MIN,
    );
    expect(found).toHaveLength(1);
    expect(found[0].act).toBe(true);
    expect(found[0].text).toStartWith(
      "a (A) has stopped: its agent ended its turn 3m ago without posting",
    );
    expect(
      w.read(board(card("a", "working", { stale: true, stopped: { ago: 400 } })), T0 + 7 * MIN),
    ).toEqual([]);
    // Stopped cards are nudged by the note, not reminded: no card status waits on the orchestrator.
    expect(w.remind(T0 + 30 * MIN)).toEqual([]);
  });

  test("a plain stall still says stalled", () => {
    const w = started(card("a", "working"));
    expect(texts(w.read(board(card("a", "working", { stale: true })), T0 + MIN))).toEqual([
      "a (A) has stalled: no activity for a while.",
    ]);
  });
});

describe("a failed sync", () => {
  const view = (sync: Record<string, object>) =>
    snapshot({ slices: [card("a", "working"), card("m", "approved", { merged: "x" })] }, sync);

  test("raised once per failure, naming the slice; merged slices and clean merges stay quiet", () => {
    const w = new Watch();
    expect(w.read(view({}), T0)).toEqual([]);
    const conflict = {
      a: { result: "conflict", main: "1234567890", at: 1, detail: "src/a.ts" },
      m: { result: "conflict", main: "1" },
    };
    const found = w.read(view(conflict), T0 + MIN);
    expect(found).toEqual([
      {
        text: "Main did not merge into a (A): merging main (1234567) gave conflict: src/a.ts. Message only that slice (hub_message) to merge main and fix it.",
        act: true,
        slice: "a",
        kind: "sync",
      },
    ]);
    expect(w.read(view({ ...conflict, a: { ...conflict.a, at: 2 } }), T0 + 2 * MIN)).toEqual([]);
    expect(w.read(view({ a: { result: "merged", main: "2" } }), T0 + 3 * MIN)).toEqual([]);
    expect(
      texts(w.read(view({ a: { result: "checks_failed", main: "abcdef12" } }), T0 + 4 * MIN))[0],
    ).toStartWith("Main did not merge into a (A): merging main (abcdef1) gave checks_failed.");
  });
});

describe("Herdr terminal addresses as panes", () => {
  test("owner_pane and spawn pane keep a string address; digits still become numbers", () => {
    const s = snapshot({
      slices: [
        card("a", "working", { owner_pane: "t7" }),
        card("b", "working", { owner_pane: "12" }),
        card("c", "working", { owner_pane: 3 }),
        card("d", "working", { owner_pane: "  " }),
      ],
      spawns: [{ id: "s1", title: "S1", pane: "t12" }, { id: "s2", pane: "4" }, { id: "s3" }],
    });
    expect(s.slices.get("a")?.pane).toBe("t7");
    expect(s.slices.get("b")?.pane).toBe(12);
    expect(s.slices.get("c")?.pane).toBe(3);
    expect(s.slices.get("d")?.pane).toBeUndefined();
    expect(s.spawns.get("s1")?.pane).toBe("t12");
    expect(s.spawns.get("s2")?.pane).toBe(4);
    expect(s.spawns.get("s3")?.pane).toBeUndefined();
  });

  test("a spawn that left the board is matched to the slice owning its terminal address", () => {
    const w = new Watch();
    expect(
      w.read(
        snapshot({
          slices: [
            card("a", "working", { owner_pane: "t7" }),
            card("z", "working", { owner_pane: "t9" }),
          ],
          spawns: [{ id: "s1", title: "Fix it", pane: "t12" }],
        }),
        T0,
      ),
    ).toEqual([]);
    const found = w.read(
      snapshot({
        slices: [
          card("a", "working", { owner_pane: "t7" }),
          card("z", "working", { owner_pane: "t12" }),
        ],
        spawns: [],
      }),
      T0 + MIN,
    );
    expect(texts(found)).toEqual(['Spawn "Fix it" started slice z (Z).']);
  });
});

describe("landed wake gating and batch pruning", () => {
  test("openAskLines ignores empty, comment-only, and none sections", () => {
    expect(openAskLines(undefined)).toEqual([]);
    expect(openAskLines("## Open asks\n\n## Decisions\n- 2026-12-06: keep neon\n")).toEqual([]);
    expect(openAskLines("## Open asks\n<!-- note -->\n- (none)\n## Decisions\n- x")).toEqual([]);
    expect(
      openAskLines("## Open asks\n- 2026-12-06: Deploy once shop-v2 lands\n\n## Decisions\n- x"),
    ).toEqual(["2026-12-06: deploy once shop-v2 lands"]);
  });

  test("landed wakes only when an open ask names the slice's id or title", () => {
    const land = (asks: string[]) => {
      const w = started(card("shop-v2", "approved", { title: "Remake the shop" }));
      return w.read(
        board(card("shop-v2", "approved", { title: "Remake the shop", merged: "abc" })),
        T0 + MIN,
        { asks },
      )[0];
    };
    const text = "shop-v2 (Remake the shop) landed.";
    expect(land([])).toEqual({ text, act: false, slice: "shop-v2", kind: "landed" });
    expect(land(["put passes on sale once the release is live"]).act).toBe(false);
    expect(land(["deploy once shop-v2 lands"]).act).toBe(true);
    expect(land(["audit after remake the shop is in"]).act).toBe(true);
  });

  test("pruneBatch drops blocked/failed/landing notes resolved before flush", () => {
    const w = started(card("r", "working"), card("b", "working"), card("k", "working"));
    const batch = w.read(
      board(card("r", "failed"), card("b", "blocked", { note: "x" }), card("k", "blocked")),
      T0 + MIN,
    );
    // Before BATCH_MS elapses, `r` is dropped back to work and `b` unblocks; `k` stays blocked.
    const latest = board(card("r", "working"), card("b", "working"), card("k", "blocked"));
    const pruned = pruneBatch(batch, latest);
    expect(texts(pruned)).toEqual(["k (K) is blocked."]);
  });
});

describe("hub_slice inline images, slimming, and TurnCache", () => {
  const PNG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00]);
  const JPG = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00]);

  test("detectImageMime inspects magic bytes and rejects non-images", () => {
    expect(detectImageMime(PNG)).toBe("image/png");
    expect(detectImageMime(JPG)).toBe("image/jpeg");
    expect(detectImageMime(Buffer.from("not an image"))).toBeUndefined();
  });

  test("collectSliceImages prioritizes pick > shots > video posters, caps at 4, falls back to thumb", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "hub-img-"));
    try {
      const p = (n: string, buf: Buffer) => {
        const f = path.join(dir, n);
        writeFileSync(f, buf);
        return f;
      };
      const pickImg = p("pick1", PNG);
      const s1 = p("s1.png", PNG);
      const s2Thumb = p("s2-thumb.jpg", JPG);
      const s3 = p("s3.png", PNG);
      const s4 = p("s4.png", PNG);
      const s5 = p("s5.png", PNG);
      const liveBlob = p("blob-noext", PNG);
      const res = collectSliceImages({
        pick: { options: [{ id: "a", image: pickImg, caption: "Option A" }] },
        shots: [
          { path: s1, name: "01.png" },
          { path: path.join(dir, "missing.png"), thumb: s2Thumb, name: "02.png" },
          { path: s3, name: "03.png" },
          { path: s4, name: "04.png" },
          { path: s5, name: "05.png" },
        ],
        live: { images: [{ path: liveBlob, label: "bash" }] },
      });
      expect(res.attached.map((a) => a.path)).toEqual([pickImg, s1, s2Thumb, s3]);
      expect(res.attached.map((a) => a.part.mimeType)).toEqual([
        "image/png",
        "image/png",
        "image/jpeg",
        "image/png",
      ]);
      expect(res.omitted).toHaveLength(2);

      // When no pick/shots exist, falls back to live images (even extensionless blobs).
      const fallback = collectSliceImages({
        live: { images: [{ path: liveBlob, label: "bash" }] },
      });
      expect(fallback.attached.map((a) => a.path)).toEqual([liveBlob]);
      expect(fallback.attached[0].part.mimeType).toBe("image/png");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("slimSlicePayload drops GUI trace/actions/live.images and clips chat & steps", () => {
    const slim = slimSlicePayload({
      id: "x",
      status: "ready",
      trace: { big: true },
      actions: [{ id: "deploy" }],
      shots: [{ path: "/a.png", thumb: "/t.jpg", name: "a.png" }],
      live: {
        images: [{ path: "/blob" }],
        steps: Array.from({ length: 12 }, (_, i) => i),
        chat: Array.from({ length: 6 }, (_, i) => ({
          role: "assistant",
          ago: i,
          text: "a".repeat(500),
          tools: [],
          images: ["/x"],
        })),
      },
    });
    expect(slim.trace).toBeUndefined();
    expect(slim.actions).toBeUndefined();
    expect(slim.shots).toEqual([{ path: "/a.png", name: "a.png" }]);
    const live = slim.live as Record<string, unknown>;
    expect(live.images).toBeUndefined();
    expect(live.steps as number[]).toEqual([4, 5, 6, 7, 8, 9, 10, 11]);
    const chat = live.chat as Record<string, unknown>[];
    expect(chat).toHaveLength(4);
    expect((chat[0].text as string).length).toBe(400);
    expect(chat[0].tools).toBeUndefined();
  });

  test("TurnCache short-circuits unchanged board/slice reads and invalidates on changes or writes", () => {
    const tc = new TurnCache();
    tc.reset("100,0,0", true);
    expect(tc.boardUnchanged("100,0,0")).toBe(true);
    expect(tc.boardUnchanged("101,0,0")).toBe(false);

    tc.markSliceRead("a", "100,0,0", "ready", "/tmp/s.jsonl", 500, T0);
    expect(tc.sliceUnchanged("a", "100,0,0", 500, T0 + 60_000)?.status).toBe("ready");
    expect(tc.sliceUnchanged("a", "101,0,0", 500, T0 + 1_000)).toBeUndefined();
    expect(tc.sliceUnchanged("a", "100,0,0", 501, T0 + 1_000)).toBeUndefined();

    // Working slices expire cache after 20s even with same stamp/mtime.
    tc.markSliceRead("w", "100,0,0", "working", "/tmp/w.jsonl", 500, T0);
    expect(tc.sliceUnchanged("w", "100,0,0", 500, T0 + 10_000)?.status).toBe("working");
    expect(tc.sliceUnchanged("w", "100,0,0", 500, T0 + 25_000)).toBeUndefined();

    tc.invalidateSlice("a");
    expect(tc.boardUnchanged("100,0,0")).toBe(false);
    expect(tc.sliceUnchanged("a", "100,0,0", 500, T0 + 1_000)).toBeUndefined();
  });
});

describe("scoped", () => {
  const view: BoardView = {
    slices: [
      { id: "a", status: "ready" },
      { id: "b", status: "ready", by: "/s/x.jsonl" },
      { id: "c", status: "ready", by: "/s/y.jsonl" },
    ],
    spawns: [{ id: "p" }, { id: "q", by: "/s/x.jsonl" }],
  };
  const ids = (v?: BoardView) => [v?.slices?.map((s) => s.id), v?.spawns?.map((s) => s.id)];

  test("the repo's orchestrator leaves out what a running second orchestrator spawned", () => {
    expect(ids(scoped(view, false, "/s/main.jsonl"))).toEqual([["a"], ["p"]]);
  });

  test("a second orchestrator watches only what it spawned, and nothing before it has a session", () => {
    expect(ids(scoped(view, true, "/s/x.jsonl"))).toEqual([["b"], ["q"]]);
    expect(ids(scoped(view, true, undefined))).toEqual([[], []]);
  });
});
