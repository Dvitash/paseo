import { stripCwdPrefix } from "@getpaseo/protocol/path-utils";

/** A file tool's path split for its badge: the file stands out, its folder trails dimmed. */
export interface FilePathLabel {
  /** File name plus any line selector, e.g. `message.tsx:50-80`. */
  name: string;
  /** Folder holding the file, home shortened to `~`; absent for a file in the cwd. */
  location?: string;
}

interface LineWindow {
  offset?: number;
  limit?: number;
}

const URL_SCHEME = /^[a-z][a-z0-9+.-]*:\/\//i;
// omp read selectors, chainable: `:50`, `:50-80`, `:50-`, `:-60`, `:50+150`, `:5-16,960-973`, `:raw`, `:conflicts`.
const LINE_SELECTOR = /(?::(?:raw|conflicts|-?\d+(?:[-+]\d*)?(?:,\d+(?:[-+]\d*)?)*))+$/;
const HOME_DIR = /^(?:\/home\/[^/]+|\/Users\/[^/]+|\/root)(?=\/|$)/;

function formatLineWindow(lines: LineWindow | undefined): string {
  const offset = lines?.offset;
  const limit = lines?.limit;
  if (offset === undefined && limit === undefined) {
    return "";
  }
  const start = offset ?? 1;
  return limit === undefined ? `:${start}-` : `:${start}-${start + limit - 1}`;
}

export function formatFilePathLabel(
  filePath: string,
  cwd: string | undefined,
  lines?: LineWindow,
): FilePathLabel | null {
  if (URL_SCHEME.test(filePath)) {
    return null;
  }
  const selectorMatch = LINE_SELECTOR.exec(filePath);
  const selector =
    selectorMatch && selectorMatch.index > 0 ? selectorMatch[0] : formatLineWindow(lines);
  const bare =
    selectorMatch && selectorMatch.index > 0 ? filePath.slice(0, selectorMatch.index) : filePath;

  const shown = stripCwdPrefix(bare, cwd)
    .replace(HOME_DIR, "~")
    .replace(/(.)[\\/]+$/, "$1");
  const split = Math.max(shown.lastIndexOf("/"), shown.lastIndexOf("\\"));
  const name = shown.slice(split + 1);
  if (!name) {
    return null;
  }
  if (split < 0) {
    return { name: name + selector };
  }
  return { name: name + selector, location: split === 0 ? "/" : shown.slice(0, split) };
}
