/* oxlint-disable max-nested-callbacks, react-perf/jsx-no-new-function-as-prop, react-perf/jsx-no-new-object-as-prop */
import * as PluginClient from "@getpaseo/plugin/client";
import { useEffect, useState, type ReactNode } from "react";
import { ActivityIndicator, Pressable, View } from "react-native";
import { RemoteImage } from "./media";
import { T, useBoard } from "./ui";
import { listen, webDocument, type WebClipboard } from "./web";

export interface PastedFile {
  name: string;
  mime: string;
  // Where the host stored it on Spark, for the agent to read.
  path: string;
}

interface UploadedFile {
  fileName: string;
  mimeType: string;
  path: string;
}

type PasteUpload = (clipboard: WebClipboard | null) => Promise<readonly UploadedFile[]> | null;

// The host uploads what a paste carries: clipboard files, and on the desktop app files copied in a
// file manager. Paseo builds before usePasteUpload lack it; the composers then take text only.
const usePasteUpload: (() => PasteUpload) | undefined = Reflect.get(PluginClient, "usePasteUpload");

export interface PastedFileState {
  files: PastedFile[];
  saving: boolean;
  remove(path: string): void;
}

function useHostPastedFiles(upload: PasteUpload): PastedFileState {
  const { toast } = useBoard();
  const [files, setFiles] = useState<PastedFile[]>([]);
  const [saving, setSaving] = useState(0);
  useEffect(
    () =>
      listen("paste", (e) => {
        const pending = upload(e.clipboardData);
        if (!pending) return;
        e.preventDefault();
        setSaving((n) => n + 1);
        void pending
          .then((uploaded) =>
            setFiles((old) => [
              ...old,
              ...uploaded
                .filter((u) => !old.some((f) => f.path === u.path))
                .map((u) => ({ name: u.fileName, mime: u.mimeType, path: u.path })),
            ]),
          )
          .catch((error: unknown) =>
            toast.error(
              `Could not paste: ${error instanceof Error ? error.message : String(error)}`,
            ),
          )
          .finally(() => setSaving((n) => n - 1));
      }),
    [upload, toast],
  );
  return {
    files,
    saving: saving > 0,
    remove: (path) => setFiles((old) => old.filter((f) => f.path !== path)),
  };
}

const NO_PASTE: PastedFileState = { files: [], saving: false, remove: () => undefined };

// Files pasted (Ctrl+V) while a composer is open, uploaded to Spark; their paths go to the agent.
export const usePastedFiles: () => PastedFileState = usePasteUpload
  ? () => useHostPastedFiles(usePasteUpload())
  : () => NO_PASTE;

// The lines that hand pasted files to an agent with the message.
export function pastedFileLines(files: PastedFile[]): string[] {
  return files.map((f) => `(${f.mime.startsWith("image/") ? "Image" : "File"}: ${f.path})`);
}

function RemoveButton({ label, onPress }: { label: string; onPress(): void }) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      onPress={onPress}
      style={{
        position: "absolute",
        top: 2,
        right: 2,
        width: 18,
        height: 18,
        borderRadius: 9,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: "rgba(0,0,0,0.7)",
      }}
    >
      <T size={11} color="#fff">
        ✕
      </T>
    </Pressable>
  );
}

export function PastedFiles({ files, saving, remove }: PastedFileState) {
  const { theme } = useBoard();
  if (!files.length && !saving)
    return usePasteUpload && webDocument ? (
      <T muted size={12}>
        Paste images or files with Ctrl+V.
      </T>
    ) : null;
  const tile = (f: PastedFile, body: ReactNode) => (
    <View key={f.path}>
      {body}
      <RemoveButton label={`Remove ${f.name}`} onPress={() => remove(f.path)} />
    </View>
  );
  return (
    <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8, alignItems: "center" }}>
      {files.map((f) =>
        f.mime.startsWith("image/")
          ? tile(
              f,
              <RemoteImage
                path={f.path}
                style={{
                  width: 96,
                  height: 64,
                  borderRadius: 6,
                  backgroundColor: theme.colors.surface2,
                }}
              />,
            )
          : tile(
              f,
              <View
                style={{
                  height: 64,
                  maxWidth: 200,
                  justifyContent: "center",
                  paddingLeft: 10,
                  paddingRight: 26,
                  borderRadius: 6,
                  backgroundColor: theme.colors.surface2,
                }}
              >
                <T size={12} lines={2}>
                  {f.name}
                </T>
              </View>,
            ),
      )}
      {saving ? <ActivityIndicator size="small" color={theme.colors.foregroundMuted} /> : null}
    </View>
  );
}
