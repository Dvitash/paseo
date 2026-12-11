import { getFileExtension, getMimeTypeFromPath } from "@/attachments/file-types";
import { copyDesktopAttachmentFile } from "@/desktop/attachments/desktop-file-commands";
import { invokeDesktopCommand } from "@/desktop/electron/invoke";
import { FILE_UPLOAD_MAX_BYTES, FILE_UPLOAD_MAX_LABEL } from "@/attachments/upload-limit";
import { i18n } from "@/i18n/i18next";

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

export async function readDesktopFileBytes(path: string): Promise<Uint8Array> {
  const { path: managedPath, byteSize } = await copyDesktopAttachmentFile({
    attachmentId: crypto.randomUUID(),
    sourcePath: path,
    extension: getFileExtension(path) || null,
  });
  if (byteSize > FILE_UPLOAD_MAX_BYTES) {
    throw new Error(
      i18n.t("composer.errors.fileTooLarge", {
        size: FILE_UPLOAD_MAX_LABEL,
        fileName: fileNameFromPath(path),
      }),
    );
  }
  // A single base64 string for a large video exceeds V8's string limit.
  const bytes = new Uint8Array(byteSize);
  for (let offset = 0; offset < byteSize; ) {
    const chunk = await invokeDesktopCommand<Uint8Array>("read_attachment_chunk", {
      path: managedPath,
      offset,
    });
    if (!chunk.byteLength) throw new Error("Unexpected end of attachment.");
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return bytes;
}
