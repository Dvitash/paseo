// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { buildChart, planChart } from "./chart-plan";
import { analyzeTable } from "./table-data";
import { resolveChartSvg, splitTableCharts } from "./table-chart";

function table(header: string[], rows: string[][]): string {
  return [header, header.map(() => "---"), ...rows]
    .map((row) => `| ${row.join(" | ")} |`)
    .join("\n");
}

function chartKind(header: string[], rows: string[][]): string | undefined {
  const analysis = analyzeTable(header, rows);
  const plan = planChart(analysis);
  return plan && buildChart(analysis, plan)?.kind;
}

const MODEL_HEADER = ["Model", "Tokens", "Cost"];
const MODEL_ROWS = [
  ["opus", "12,400", "$0.93"],
  ["sonnet", "8,100", "$0.24"],
  ["haiku", "3,200", "$0.03"],
  ["gpt-5", "10,900", "$0.55"],
  ["gemini", "6,700", "$0.18"],
];
const MODELS = table(MODEL_HEADER, MODEL_ROWS);

describe("chart kinds", () => {
  it("bars one measure across categories", () => {
    expect(
      chartKind(
        ["Service", "p95 latency"],
        [
          ["api", "120 ms"],
          ["auth", "45 ms"],
          ["search", "380 ms"],
          ["billing", "95 ms"],
          ["cdn", "12 ms"],
        ],
      ),
    ).toBe("bar");
  });

  it("draws an ordered axis as lines", () => {
    expect(
      chartKind(
        ["Month", "Revenue", "Users"],
        [
          ["Jan", "1200", "300"],
          ["Feb", "1500", "340"],
          ["Mar", "1800", "390"],
          ["Apr", "2100", "450"],
          ["May", "2600", "520"],
          ["Jun", "3000", "600"],
        ],
      ),
    ).toBe("line");
  });

  it("draws percentages of a whole as a share", () => {
    expect(
      chartKind(
        ["Category", "Share"],
        [
          ["Direct", "45%"],
          ["Search", "30%"],
          ["Social", "15%"],
          ["Email", "10%"],
        ],
      ),
    ).toBe("share");
  });

  it("splits gains from losses", () => {
    expect(
      chartKind(
        ["Team", "Change"],
        [
          ["A", "+12%"],
          ["B", "-8%"],
          ["C", "+3%"],
          ["D", "-15%"],
          ["E", "+22%"],
        ],
      ),
    ).toBe("diverging");
  });

  it("gives measures of different units a panel each", () => {
    expect(chartKind(MODEL_HEADER, MODEL_ROWS)).toBe("multiples");
  });
});

describe("splitTableCharts", () => {
  it("cuts after a numeric table and draws a well-formed chart", () => {
    const markdown = `Costs so far:\n\n${MODELS}\n\nOpus costs the most.`;
    const segments = splitTableCharts(markdown);
    expect(segments.map((segment) => segment.kind)).toEqual(["markdown", "chart", "markdown"]);
    const [before, chart, after] = segments;
    expect(before).toEqual({ kind: "markdown", source: `Costs so far:\n\n${MODELS}` });
    expect(after).toEqual({ kind: "markdown", source: "\n\nOpus costs the most." });
    if (chart.kind !== "chart") throw new Error("expected a chart");
    const svg = new DOMParser().parseFromString(chart.svg, "image/svg+xml");
    expect(svg.getElementsByTagName("parsererror")).toHaveLength(0);
    expect(svg.documentElement.tagName).toBe("svg");
    expect(svg.documentElement.getAttribute("viewBox")).toMatch(/^0 0 720 \d+$/);
    expect(chart.svg).toContain("opus");
  });

  it("leaves a non-numeric table whole", () => {
    const markdown = table(
      ["Name", "Role", "Notes"],
      [
        ["Ann", "Lead", "owns infra"],
        ["Bob", "Dev", "frontend"],
        ["Cy", "QA", "tests"],
      ],
    );
    expect(splitTableCharts(markdown)).toEqual([{ kind: "markdown", source: markdown }]);
  });

  it("carries reference definitions to both sides of a chart", () => {
    const markdown = `See [docs][d].\n\n${MODELS}\n\nAgain [docs][d].\n\n[d]: https://example.com`;
    const prose = splitTableCharts(markdown).filter((segment) => segment.kind === "markdown");
    expect(prose).toHaveLength(2);
    for (const segment of prose)
      expect(segment.source.startsWith("[d]: <https://example.com>\n\n")).toBe(true);
  });
});

describe("resolveChartSvg", () => {
  it("resolves every figure token from the palette", () => {
    const [, chart] = splitTableCharts(MODELS);
    if (chart.kind !== "chart") throw new Error("expected a chart");
    const palette = Object.fromEntries(
      ["fg", "muted", "border", "accent", "success", "warning", "error", "surface"]
        .concat(["c1", "c2", "c3", "c4", "c5", "c6"])
        .map((name) => [name, "#123456"]),
    );
    const resolved = resolveChartSvg(chart.svg, palette);
    expect(resolved).not.toContain("var(--");
    expect(
      new DOMParser()
        .parseFromString(resolved, "image/svg+xml")
        .getElementsByTagName("parsererror"),
    ).toHaveLength(0);
  });
});
