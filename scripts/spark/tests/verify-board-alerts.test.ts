import { expect, test } from "bun:test";
import { attentionCount, gameState, needsGroups, sections } from "../verify-board/client/model";
import { BoardSchema } from "../verify-board/shared/board";

const delayed = { status: "approved", stuck: true, landing: { state: "pending" } };

test("delayed approvals stay in Landing without alerting the user", () => {
  const slices = [
    { id: "a", ...delayed },
    { id: "b", ...delayed },
    { id: "c", ...delayed },
  ];
  const board = BoardSchema.parse({ repo: "game", slices });
  expect(board.slices).toHaveLength(3);
  expect(sections(board)).toEqual([{ id: "landing", slices: board.slices }]);
  expect(attentionCount(board)).toBe(0);
  expect(needsGroups([board])).toEqual([]);
  expect(gameState(board)).toBe("idle");
});

test("an explicit question still alerts the user during landing", () => {
  const board = BoardSchema.parse({
    repo: "game",
    slices: [
      { id: "a", ...delayed },
      { id: "b", ...delayed, live: { ask: { text: "Which version?" } } },
    ],
  });
  expect(attentionCount(board)).toBe(1);
  expect(needsGroups([board])[0].slices.map((slice) => slice.id)).toEqual(["b"]);
  expect(gameState(board)).toBe("needs");
});
