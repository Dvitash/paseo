import { createMarkdownParser } from "@/utils/markdown-parser";

/** A URL in the composer's draft, as UTF-16 offsets into it. */
export interface ComposerLink {
  start: number;
  end: number;
  url: string;
}

const linkify = createMarkdownParser({ linkify: true }).linkify;

/**
 * The links in a draft: only URLs written with their scheme (https://, mailto:). Bare domains
 * stay plain text, since drafts are full of file names like README.md that look like them.
 */
export function findComposerLinks(text: string): ComposerLink[] {
  if (!linkify.pretest(text)) return [];
  const matches = linkify.match(text) ?? [];
  return matches
    .filter((match) => match.schema !== "" && match.schema !== "//")
    .map((match) => ({ start: match.index, end: match.lastIndex, url: match.url }));
}
