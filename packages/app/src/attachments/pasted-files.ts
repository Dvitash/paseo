import {
  selectedFileFromDesktopPath,
  selectedFileFromWebFile,
  type SelectedFile,
  type WebFileLike,
} from "@/attachments/selected-file";
import { fileUriToPath } from "@/attachments/utils";

/** A paste event's clipboard data, or anything shaped like it (a plugin passes its own). */
export interface PastedClipboard {
  readonly files: ArrayLike<WebFileLike>;
  getData(format: string): string;
}

/**
 * Local paths of `file://` URIs a paste carries as text. Returns [] unless every line is a file
 * URI, so ordinary text (or a URI inside a sentence) stays text.
 */
export function pastedFilePaths(clipboard: Pick<PastedClipboard, "getData"> | null): string[] {
  const text = clipboard?.getData("text/uri-list") || clipboard?.getData("text/plain") || "";
  const lines = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line && !line.startsWith("#"));
  if (lines.length === 0 || !lines.every((line) => line.startsWith("file://"))) return [];
  return lines.map(fileUriToPath);
}

/**
 * Every file a paste carries: the clipboard's files (a file-manager copy arrives this way in
 * browsers and the desktop app), else on the desktop app file URIs pasted as text.
 */
export function pastedFiles(clipboard: PastedClipboard | null, isDesktop: boolean): SelectedFile[] {
  const files = Array.from(clipboard?.files ?? [], selectedFileFromWebFile);
  if (files.length > 0 || !isDesktop) return files;
  return pastedFilePaths(clipboard).map((path) => selectedFileFromDesktopPath(path));
}
