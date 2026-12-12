import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { configureAlerts, previewAlert } from "./alerts.mjs";

// The host owns the settings file. Only the selected sound travels, never the
// source path, and GPUI only needs its display name.
export function desktopSettings(core, emit) {
  let dir, path, lastAudio;
  function cleanup() {
    if (dir) rmSync(dir, { recursive: true, force: true });
  }
  process.once("exit", cleanup);
  function apply({ audio, ...settings }) {
    if (lastAudio !== audio?.base64) {
      if (audio) {
        dir ??= mkdtempSync(join(tmpdir(), "paseo-alert-"));
        path = join(dir, "completion");
        writeFileSync(path, Buffer.from(audio.base64, "base64"), { mode: 0o600 });
      } else {
        if (path) rmSync(path, { force: true });
        path = null;
      }
      lastAudio = audio?.base64;
    }
    configureAlerts({ ...settings, path });
    return { type: "plugin.preferences", settings: { ...settings, audio: audio?.name } };
  }
  async function handle({ patch, file, preview }) {
    try {
      if (preview) return await previewAlert(path);
      if (file) {
        const info = statSync(file);
        if (!info.isFile() || info.size > 512 * 1024)
          throw new Error("Choose an audio file up to 512 KB.");
        patch = { audio: { name: basename(file), base64: readFileSync(file, "base64") } };
      }
      await core.invokePluginRpc("verify-board", "desktop.update", patch);
    } catch (error) {
      emit({ type: "plugin.preference-error", message: error.message });
    }
  }
  return { apply, handle };
}
