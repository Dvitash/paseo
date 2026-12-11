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
 * Local paths of files copied in a file manager. The desktop app's clipboard carries them as
 * `file://` URIs, not as clipboard files. Returns [] unless every line is a file URI, so pasting
 * ordinary text (or a URI inside a sentence) stays text.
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
 * Every file a paste carries: on the desktop app the file-manager copies (read from disk when
 * uploaded), elsewhere the clipboard's own files.
 */
export function pastedSelectedFiles(
  clipboard: PastedClipboard | null,
  isDesktop: boolean,
): SelectedFile[] {
  if (isDesktop) {
    return pastedFilePaths(clipboard).map((path) => selectedFileFromDesktopPath(path));
  }
  return Array.from(clipboard?.files ?? [], selectedFileFromWebFile);
}
