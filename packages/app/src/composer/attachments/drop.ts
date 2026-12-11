import { isRasterImageFile, isRasterImagePath } from "@/attachments/file-types";
import {
  readDesktopFileBytes,
  selectedFileFromDesktopPath,
  selectedFileFromWebFile,
  type SelectedFile,
} from "@/attachments/selected-file";
import type { DroppedItem } from "@/components/file-drop/types";

interface DroppedAttachmentsRuntime {
  readDesktopFileBytes(path: string): Promise<Uint8Array>;
}

const defaultRuntime: DroppedAttachmentsRuntime = {
  readDesktopFileBytes,
};

export function droppedItemsToSelectedFiles(
  items: DroppedItem[],
  runtime: DroppedAttachmentsRuntime = defaultRuntime,
): SelectedFile[] {
  const files: SelectedFile[] = [];

  for (const item of items) {
    if (item.kind === "web-file") {
      if (isRasterImageFile(item.file)) {
        continue;
      }
      files.push(selectedFileFromWebFile(item.file));
      continue;
    }

    if (isRasterImagePath(item.path)) {
      continue;
    }
    files.push(selectedFileFromDesktopPath(item.path, runtime.readDesktopFileBytes));
  }

  return files;
}
