import { useMemo } from "react";
import { View } from "react-native";
import { SvgXml } from "react-native-svg";
import { withUnistyles } from "react-native-unistyles";
import { chartPalette } from "./palette";
import { chartSize, resolveChartSvg } from "./table-chart";

export { splitTableCharts } from "./table-chart";

/** A table's chart, drawn in the live theme at the message width (never past its own). */
export const TableChart = withUnistyles(
  function TableChart({ svg, palette }: { svg: string; palette: Record<string, string> }) {
    const xml = useMemo(() => resolveChartSvg(svg, palette), [svg, palette]);
    const box = useMemo(() => {
      const { width, height } = chartSize(svg);
      return { width: "100%" as const, maxWidth: width, aspectRatio: width / height };
    }, [svg]);
    return (
      <View style={box} testID="table-chart">
        <SvgXml xml={xml} width="100%" height="100%" />
      </View>
    );
  },
  (theme) => ({ palette: chartPalette(theme) }),
);
