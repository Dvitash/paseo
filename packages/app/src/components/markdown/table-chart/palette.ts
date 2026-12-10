import type { Theme } from "@/styles/theme";

/**
 * The theme colors a chart's figure tokens (`var(--name)`) stand for, after omp's
 * `figurePalette`: text, muted labels, hairlines, the accent, status tones, the band
 * surface, and six series hues led by the accent.
 */
export function chartPalette(theme: Theme): Record<string, string> {
  const { colors } = theme;
  return {
    fg: colors.foreground,
    muted: colors.foregroundMuted,
    border: colors.borderAccent,
    accent: colors.accent,
    success: colors.statusSuccess,
    warning: colors.statusWarning,
    error: colors.statusDanger,
    surface: colors.surface2,
    c1: colors.accent,
    c2: colors.statusDotRunning,
    c3: colors.statusDotWarning,
    c4: colors.statusMerged,
    c5: colors.statusDotDanger,
    c6: colors.terminal.cyan,
  };
}
