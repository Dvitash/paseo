import type { CodeToken } from "@getpaseo/plugin/client/ui";
import { tokenizeToLines } from "@/utils/highlight-cache";

/**
 * Paseo's highlighter for a plugin: the cached tokens file previews and tool-call blocks use. The
 * plugin colors them from `theme.colors.syntax`, so a theme change reaches it through the theme
 * prop it already gets.
 */
export function highlightCode(
  code: string,
  filePath: string,
): readonly (readonly CodeToken[])[] | null {
  return tokenizeToLines(code, filePath);
}
