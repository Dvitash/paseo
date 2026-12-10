import { useMemo } from "react";
import { withUnistyles } from "react-native-unistyles";
import { chartPalette } from "./palette";
import { chartSize, resolveChartSvg } from "./table-chart";

export { splitTableCharts } from "./table-chart";

/** A table's chart, drawn in the live theme at the message width (never past its own). */
export const TableChart = withUnistyles(
  function TableChart({ svg, palette }: { svg: string; palette: Record<string, string> }) {
    const markup = useMemo(
      () => ({
        // Scale to the box below: the root's own size is its viewBox's.
        __html: resolveChartSvg(svg, palette).replace(
          /^<svg([^>]*?) width="[\d.]+" height="[\d.]+"/,
          '<svg$1 width="100%" height="100%" style="display:block"',
        ),
      }),
      [svg, palette],
    );
    const box = useMemo(() => {
      const { width, height } = chartSize(svg);
      return { width: "100%", maxWidth: width, aspectRatio: `${width} / ${height}` };
    }, [svg]);
    // The SVG is drawn locally by renderChartSvg, its table text XML-escaped.
    return <div style={box} data-testid="table-chart" dangerouslySetInnerHTML={markup} />;
  },
  (theme) => ({ palette: chartPalette(theme) }),
);
