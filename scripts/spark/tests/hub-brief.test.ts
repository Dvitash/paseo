import { expect, test } from "bun:test";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { HubBrief, requestBrief } from "../hub-brief.ts";

const digest = `Demo verify board: 2 open (1 working, 1 ready), 1 approved. Checkout /demo (main).
- badges [ready, updated 1m ago] Unlock badges
  said: The daily reward is unrelated.
- login [working, STALE, updated 5m ago] Daily rewards (a second orchestrator's: it watches this one)
Approved and merged: 1; newest: Replace daily rewards
Hub notes (/worktrees/demo/_media/notes.md), whole: standing rules
## Decisions
- Keep daily rewards free.
- Make the lobby green.
## Open asks
- Deploy once daily rewards land.`;

test("matches CamelCase source paths, open cards and standing decisions, not chat or completed work", async () => {
  const brief = new HubBrief(async () => [
    "src/Rewards.luau",
    "src/client/DailyRewardPanel.luau",
    "src/Badges.luau",
    "Packages/DailyReward.luau",
    "node_modules/rewards/index.ts",
    "assets/DailyReward.png",
  ]);
  const result = requestBrief(await brief.match("Can you fix daily rewards?", "/demo"), digest);
  expect(result).toContain("Likely paths: src/client/DailyRewardPanel.luau, src/Rewards.luau");
  expect(result).toContain("Related open slices: login [working]");
  expect(result).toContain("Keep daily rewards free.");
  expect(result).not.toMatch(/badges|Packages|node_modules|assets|green|Deploy|Replace|unrelated/i);
});

test("no lookup or hint for watcher wakes, empty, ambiguous or board-management turns", async () => {
  let reads = 0;
  const brief = new HubBrief(async () => {
    reads++;
    return ["DailyRewards.ts"];
  });
  for (const prompt of [
    undefined,
    " ",
    "Verify board: login (Fix daily rewards) is ready.",
    "Verify board:\n- Waiting when I started: login (Add daily rewards) is blocked.",
    "Resume working.",
    "fix it please",
    "thanks",
    "approve the daily rewards fix",
    "Did you fix daily rewards?",
  ]) {
    expect(requestBrief(await brief.match(prompt, "/demo"), digest)).toBe("");
  }
  expect(reads).toBe(0);
});

test("reuses the checkout index across turns but never reuses stale cards or rules", async () => {
  let now = 0;
  let reads = 0;
  const brief = new HubBrief(
    async () => [`src/${++reads}/Reward.ts`],
    () => now,
  );
  const match = () => brief.match("Daily rewards are broken", "/demo");
  const [first, second] = await Promise.all([match(), match()]);
  expect(requestBrief(first, digest)).toContain("login [working]");
  expect(requestBrief(second, "")).not.toMatch(/login|free/);
  expect(requestBrief(await match(), "")).toContain("src/1/Reward.ts");
  expect(reads).toBe(1);
  now += 180_000;
  expect(requestBrief(await match(), "")).toContain("src/2/Reward.ts");
});

test("bounded hints prioritize a named path, not every lexical hit", async () => {
  const files = Array.from({ length: 50 }, (_, i) => `src/${i}/ShopPanel.ts`);
  const brief = new HubBrief(async () => files);
  const cards = files.map((_, i) => `- shop-${i} [working, updated now] Shop panel`);
  const rules = files.map((_, i) => `- Shop panel rule ${i}`);
  const board = [...cards, "Hub notes (/notes.md), whole:", "## Decisions", ...rules].join("\n");
  const result = requestBrief(await brief.match("Rework src/49/ShopPanel.ts", "/demo"), board);
  expect(result).toContain("Likely paths: src/49/ShopPanel.ts");
  expect(result.match(/ShopPanel.ts/g)).toHaveLength(5);
  expect(result.match(/\[working\]/g)).toHaveLength(3);
  expect(result.match(/Shop panel rule/g)).toHaveLength(2);
});

test("only names in the integration checkout's git index reach the model", async () => {
  const cwd = mkdtempSync(join(tmpdir(), "hub-brief-"));
  try {
    execFileSync("git", ["init", "-q"], { cwd });
    writeFileSync(join(cwd, "ShopPanel.ts"), "private text");
    writeFileSync(join(cwd, "ShopDraft.ts"), "draft");
    execFileSync("git", ["update-index", "--add", "ShopPanel.ts"], { cwd });
    const result = requestBrief(await new HubBrief().match("Fix the shop", cwd), "");
    expect(result).toContain("ShopPanel.ts");
    expect(result).not.toMatch(/private|draft/i);
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
});

test("git failure still allows board matches and no matches add nothing", async () => {
  const brief = new HubBrief();
  const missing = "/dev/null/no-checkout";
  expect(requestBrief(await brief.match("fix daily rewards", missing), digest)).toContain(
    "login [working]",
  );
  expect(requestBrief(await brief.match("add parachutes", missing), digest)).toBe("");
});
