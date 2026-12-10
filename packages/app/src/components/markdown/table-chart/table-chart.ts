// Ported from oh-my-pi (MIT, github.com/can1357/oh-my-pi) packages/coding-agent/src/session/transcript/table-chart.ts
// at fc690c544, under omp's `always` mode: the local plan charts every table it reads as numeric.
/**
 * Charts drawn under numeric tables in assistant answers. {@link splitTableCharts}
 * cuts a finished Markdown block after each top-level table that gets a chart;
 * the chart is planned, built and drawn once per table source and cached. Its
 * SVG keeps the figure tokens (`var(--accent)`, …) for the view to resolve
 * against the live theme ({@link resolveChartSvg}).
 */
import { fromMarkdown } from "mdast-util-from-markdown";
import { gfmTable } from "micromark-extension-gfm-table";
import { gfmTableFromMarkdown } from "mdast-util-gfm-table";
import type { Table, TableCell } from "mdast";
import { collectDefinitions, definitionsSource } from "../reference-definitions";
import { buildChart, planChart, worthCharting } from "./chart-plan";
import { renderChartSvg } from "./chart-svg";
import { analyzeTable } from "./table-data";

/** One run of a Markdown block: prose (ending at a charted table), or the chart drawn after that table. */
export type TableChartSegment =
  | { readonly kind: "markdown"; readonly source: string }
  | { readonly kind: "chart"; readonly svg: string };

/** Tables cached per source; a long session keeps its recent charts without growing without bound. */
const CACHE_LIMIT = 256;
/** A GFM delimiter row (`|---|:--:|`), the cheap test before parsing a block. */
const DELIMITER_ROW = /^ {0,3}\|?[ \t]*:?-+:?[ \t]*\|/m;

/** Each table's chart SVG, or `null` for a table that stays a table. */
const charts = new Map<string, string | null>();

/** Whether `markdown` may hold a table {@link splitTableCharts} would chart. */
export function hasChartTable(markdown: string): boolean {
  return markdown.includes("|") && DELIMITER_ROW.test(markdown);
}

/**
 * Split finished `markdown` after each top-level table that has a chart. Call it only on
 * closed blocks: a table still streaming may gain rows. When it cuts, every prose run carries
 * the block's reference-link definitions, so a reference on one side of a chart resolves
 * against a definition on the other.
 */
export function splitTableCharts(markdown: string): TableChartSegment[] {
  if (!hasChartTable(markdown)) return [{ kind: "markdown", source: markdown }];
  const tree = fromMarkdown(markdown, {
    extensions: [gfmTable()],
    mdastExtensions: [gfmTableFromMarkdown()],
  });
  const segments: TableChartSegment[] = [];
  let cursor = 0;
  for (const node of tree.children) {
    if (node.type !== "table" || !node.position) continue;
    const end = node.position.end.offset!;
    const svg = tableChart(markdown.slice(node.position.start.offset!, end), node, markdown);
    if (svg === null) continue;
    segments.push(
      { kind: "markdown", source: markdown.slice(cursor, end) },
      { kind: "chart", svg },
    );
    cursor = end;
  }
  if (segments.length === 0) return [{ kind: "markdown", source: markdown }];
  const rest = markdown.slice(cursor);
  if (rest.trim()) segments.push({ kind: "markdown", source: rest });
  const definitions = definitionsSource(collectDefinitions(tree.children).values());
  if (!definitions) return segments;
  return segments.map((segment) =>
    segment.kind === "markdown"
      ? { kind: "markdown", source: `${definitions}\n\n${segment.source}` }
      : segment,
  );
}

/** The chart for the table at `key` (its source), read once per source. */
function tableChart(key: string, table: Table, markdown: string): string | null {
  const cached = charts.get(key);
  if (cached !== undefined) {
    // Re-insert so eviction drops the least recently read table.
    charts.delete(key);
    charts.set(key, cached);
    return cached;
  }
  if (charts.size >= CACHE_LIMIT) charts.delete(charts.keys().next().value!);
  const chart = drawTable(table, markdown);
  charts.set(key, chart);
  return chart;
}

/** Plan, build and draw `table`; a local guess must also pass {@link worthCharting}. */
function drawTable(table: Table, markdown: string): string | null {
  const [head, ...body] = table.children.map((row) =>
    row.children.map((cell) => cellText(cell, markdown)),
  );
  if (!head) return null;
  // GFM gives every row the header's width: missing cells are empty, extra cells dropped.
  const rows = body.map((row) => head.map((_, at) => row[at] ?? ""));
  const analysis = analyzeTable(head, rows);
  const plan = planChart(analysis);
  if (!plan) return null;
  const spec = buildChart(analysis, plan);
  if (!spec || !worthCharting(spec)) return null;
  return renderChartSvg(spec);
}

/** A cell's inline source, trimmed and with escaped pipes read as pipes (a lexer's `cell.text`). */
function cellText(cell: TableCell, markdown: string): string {
  const first = cell.children[0]?.position;
  const last = cell.children[cell.children.length - 1]?.position;
  if (!first || !last) return "";
  return markdown.slice(first.start.offset!, last.end.offset!).trim().replaceAll("\\|", "|");
}

const VAR_REFERENCE = /var\(\s*--([\w-]+)\s*(?:,\s*([^)]*))?\)/g;

/**
 * `svg` with its figure tokens (`var(--name)`) resolved from `palette`, as omp's `prepareSvg`
 * does: an unknown token takes its fallback, else the text color.
 */
export function resolveChartSvg(svg: string, palette: Readonly<Record<string, string>>): string {
  const fg = palette.fg ?? "currentColor";
  return svg.replace(
    VAR_REFERENCE,
    (_match, name: string, fallback: string | undefined) =>
      palette[name] ?? (fallback?.trim() || fg),
  );
}

/** The chart's drawn size in user units, from the root `viewBox` {@link renderChartSvg} writes. */
export function chartSize(svg: string): { width: number; height: number } {
  const [, width, height] = /viewBox="0 0 ([\d.]+) ([\d.]+)"/.exec(svg)!;
  return { width: Number(width), height: Number(height) };
}
