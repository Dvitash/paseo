import { describe, expect, it } from "vitest";
import {
  createActivePromptPublisher,
  layoutChatOutlineMarks,
  shouldAcceptPromptIndexEpoch,
  resolveActivePromptSeq,
  type ChatOutlinePrompt,
} from "./model";

describe("chat outline prompt index epoch", () => {
  it("accepts only the authoritative timeline epoch", () => {
    expect(shouldAcceptPromptIndexEpoch("epoch-2", "epoch-2")).toBe(true);
    expect(shouldAcceptPromptIndexEpoch("epoch-2", "epoch-1")).toBe(false);
  });
});

function prompt(seq: number): ChatOutlinePrompt {
  return { seq, timestamp: new Date(seq).toISOString(), preview: `prompt ${seq}` };
}

describe("layoutChatOutlineMarks", () => {
  it("places prompts and the first reply of each turn by timeline position", () => {
    const marks = layoutChatOutlineMarks(
      [prompt(0), prompt(10)],
      [
        { seq: 2, messageId: "a" },
        { seq: 5, messageId: "b" },
        { seq: 12, messageId: "c" },
      ],
      20,
    );
    expect(marks.map((mark) => [mark.kind, mark.seq, mark.offset])).toEqual([
      ["prompt", 0, 0],
      ["reply", 2, 0.1],
      ["prompt", 10, 0.5],
      ["reply", 12, 0.6],
    ]);
  });

  it("skips replies of turns outside the loaded history", () => {
    const marks = layoutChatOutlineMarks([prompt(4), prompt(8)], [{ seq: 9, messageId: "x" }], 9);
    expect(marks.filter((mark) => mark.kind === "reply").map((mark) => mark.seq)).toEqual([9]);
  });
});

describe("resolveActivePromptSeq", () => {
  const prompts = [prompt(2), prompt(9), prompt(20)];

  it("marks the prompt whose turn the reading position sits in", () => {
    expect(resolveActivePromptSeq(prompts, 9)).toBe(9);
    expect(resolveActivePromptSeq(prompts, 14)).toBe(9);
    expect(resolveActivePromptSeq(prompts, 20)).toBe(20);
    expect(resolveActivePromptSeq(prompts, 99)).toBe(20);
  });

  it("marks nothing above the first prompt or without a reading position", () => {
    expect(resolveActivePromptSeq(prompts, 1)).toBeNull();
    expect(resolveActivePromptSeq(prompts, null)).toBeNull();
    expect(resolveActivePromptSeq([], 42)).toBeNull();
  });
});

describe("createActivePromptPublisher", () => {
  it("notifies subscribers only when the active prompt changes", () => {
    const publisher = createActivePromptPublisher();
    let notifications = 0;
    const unsubscribe = publisher.subscribe(() => {
      notifications += 1;
    });

    publisher.publish(9);
    publisher.publish(9);
    publisher.publish(20);
    unsubscribe();
    publisher.publish(null);

    expect(notifications).toBe(2);
    expect(publisher.getActiveSeq()).toBeNull();
  });
});
