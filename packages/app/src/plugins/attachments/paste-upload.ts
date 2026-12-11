import { useCallback } from "react";
import type { PluginClipboardData, PluginPasteUpload } from "@getpaseo/plugin/client";
import { pastedSelectedFiles } from "@/attachments/pasted-files";
import { uploadFileAttachments } from "@/composer/actions";
import { getIsElectron } from "@/constants/platform";
import { useHostRuntimeClient } from "@/runtime/host-runtime";
import { usePluginInstallationServerId } from "../installation-provider";

/** Backs the plugin client's `usePasteUpload`: uploads pasted files to the installation's host. */
export function usePasteUpload(): PluginPasteUpload {
  const serverId = usePluginInstallationServerId();
  const client = useHostRuntimeClient(serverId ?? "");
  return useCallback(
    (clipboard: PluginClipboardData | null) => {
      // Read the clipboard now: it is empty once the paste event returns.
      const files = pastedSelectedFiles(clipboard, getIsElectron());
      if (files.length === 0) return null;
      return (async () => {
        if (!client) throw new Error("The Paseo host is not connected.");
        const uploaded = await uploadFileAttachments({ client, files });
        return uploaded.map(({ attachment }) => ({
          fileName: attachment.fileName,
          mimeType: attachment.mimeType,
          size: attachment.size,
          path: attachment.path,
        }));
      })();
    },
    [client],
  );
}
