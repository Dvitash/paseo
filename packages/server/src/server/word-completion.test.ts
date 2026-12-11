import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, expect } from "vitest";
import { observePrompt, completeWord } from "./word-completion.js";

test("OMP's n-gram engine learns from submitted prompts and accepts feedback", async () => {
  const home = await mkdtemp(join(tmpdir(), "paseo-words-"));
  await observePrompt(home, "run the tests");
  await observePrompt(home, "run the tests");
  const query = { before: "run the ", prefix: "te" };
  expect(await completeWord(home, query)).toBe("sts");
  expect(await completeWord(home, { ...query, acceptedSuffix: "sts" })).toBeNull();
});
