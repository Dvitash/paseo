import { test, expect } from "../support/fixtures";
import { gotoAppShell } from "../support/helpers/app";
import { openAgentRoute, seedMockAgentWorkspace } from "../support/helpers/mock-agent";

const ANSWER = [
  "Token spend by model this week:",
  "",
  "| Model | Tokens | Cost |",
  "| --- | ---: | ---: |",
  "| opus | 12,400 | $0.93 |",
  "| sonnet | 8,100 | $0.24 |",
  "| haiku | 3,200 | $0.03 |",
  "| gpt-5 | 10,900 | $0.55 |",
  "| gemini | 6,700 | $0.18 |",
  "",
  "Opus costs the most per token.",
].join("\n");

// Tall enough for the whole answer, so the scroll-to-bottom control stays hidden.
test.use({ viewport: { width: 1100, height: 1400 } });

test("draws a chart under a finished numeric table in each theme", async ({ page }, testInfo) => {
  test.setTimeout(120_000);
  const agent = await seedMockAgentWorkspace({
    repoPrefix: "table-chart-",
    title: "Table chart",
    featureValues: {
      mockStreamingAssistantResponse: ANSWER,
      mockStreamingAssistantIntervalMs: 10,
    },
  });
  try {
    const message = page.getByTestId("assistant-message").last();
    const table = message.locator("table");
    const chart = message.getByTestId("table-chart");
    const markup: string[] = [];

    for (const theme of ["light", "dark"]) {
      await test.step(`${theme} theme`, async () => {
        await gotoAppShell(page);
        await page.evaluate((name) => {
          localStorage.setItem("@paseo:app-settings", JSON.stringify({ theme: name }));
        }, theme);
        await openAgentRoute(page, agent);
        if (markup.length === 0) {
          await agent.client.sendAgentMessage(agent.agentId, "How much did each model cost?");
          await agent.client.waitForFinish(agent.agentId, 30_000);
        }
        await expect(chart.locator("svg")).toBeVisible({ timeout: 30_000 });
        await expect(chart).toContainText("opus");
        // The table stays whole, with the chart drawn below it.
        await expect(table.locator("tbody tr")).toHaveCount(5);
        await expect(table).toBeVisible();
        const tableBox = (await table.boundingBox())!;
        const chartBox = (await chart.boundingBox())!;
        expect(chartBox.y).toBeGreaterThanOrEqual(tableBox.y + tableBox.height);
        expect(chartBox.width).toBeGreaterThan(0);
        const html = await chart.innerHTML();
        expect(html).not.toContain("var(--");
        markup.push(html);
        await message.screenshot({ path: testInfo.outputPath(`table-chart-${theme}.png`) });
      });
    }
    // The chart takes its colors from the live theme.
    expect(markup[0]).not.toBe(markup[1]);
  } finally {
    await agent.cleanup();
  }
});
