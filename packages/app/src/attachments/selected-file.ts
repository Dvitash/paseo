import { getFileExtension, getMimeTypeFromPath } from "@/attachments/file-types";
import { copyDesktopAttachmentFile } from "@/desktop/attachments/desktop-file-commands";
import { readDesktopFileBase64 } from "@/desktop/attachments/desktop-preview-url";

export interface SelectedFile {
  fileName: string;
  mimeType: string;
  readBytes(): Promise<Uint8Array>;
}

/** A browser `File`, or anything shaped like one (a plugin's clipboard file). */
export type WebFileLike = Pick<File, "name" | "type" | "arrayBuffer">;

export function selectedFileFromWebFile(file: WebFileLike): SelectedFile {
  return {
    fileName: file.name,
    mimeType: file.type || getMimeTypeFromPath(file.name),
    readBytes: async () => new Uint8Array(await file.arrayBuffer()),
  };
}

function fileNameFromPath(path: string): string {
  const segments = path.split(/[/\\]/);
  for (let index = segments.length - 1; index >= 0; index -= 1) {
    const segment = segments[index];
    if (segment) {
      return segment;
    }
  }
  return path;
}

/** A file on the desktop app's machine, read through the desktop bridge when uploaded. */
export function selectedFileFromDesktopPath(
  path: string,
  readBytes: (path: string) => Promise<Uint8Array> = readDesktopFileBytes,
): SelectedFile {
  return {
    fileName: fileNameFromPath(path),
    mimeType: getMimeTypeFromPath(path),
    readBytes: () => readBytes(path),
  };
}

function base64ToUint8Array(base64: string): Uint8Array {
  const binaryString = atob(base64);
  const bytes = new Uint8Array(binaryString.length);
  for (let i = 0; i < binaryString.length; i++) {
    bytes[i] = binaryString.charCodeAt(i);
  }
  return bytes;
}

export async function readDesktopFileBytes(path: string): Promise<Uint8Array> {
  const { path: managedPath } = await copyDesktopAttachmentFile({
    attachmentId: crypto.randomUUID(),
    sourcePath: path,
    extension: getFileExtension(path) || null,
  });
  const base64 = await readDesktopFileBase64(managedPath);
  return base64ToUint8Array(base64);
}
