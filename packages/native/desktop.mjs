import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { configureAlerts, previewAlert } from "./alerts.mjs";

// esbuild embeds this glob in the standalone bridge. Cargo's unbundled
// `node --import tsx` path instead reads the same assets from the checkout.
const presets = ["marimba", "harp", "glass", "piano"].map((id) => {
  const name = `paseo-${id}.ogg`;
  const base64 =
    typeof require === "function"
      ? require(`./assets/sounds/${name}`)
      : readFileSync(new URL(`./assets/sounds/${name}`, import.meta.url), "base64");
  return { id, audio: { name, base64 } };
});

// Only the selected sound travels to the host. GPUI never needs the audio bytes.
export function desktopSettings(core, emit) {
  let dir, path, lastAudio;
  const previewPaths = new Map();
  function cache(name, audio) {
    dir ??= mkdtempSync(join(tmpdir(), "paseo-alert-"));
    const file = join(dir, name);
    writeFileSync(file, Buffer.from(audio.base64, "base64"), { mode: 0o600 });
    return file;
  }
  function cleanup() {
    if (dir) rmSync(dir, { recursive: true, force: true });
  }
  process.once("exit", cleanup);
  function apply({ audio, ...settings }) {
    if (lastAudio !== audio?.base64) {
      if (audio) {
        path = cache("completion", audio);
      } else {
        if (path) rmSync(path, { force: true });
        path = null;
      }
      lastAudio = audio?.base64;
    }
    configureAlerts({ ...settings, path });
    // A custom file may have the same name as a preset.
    const preset = presets.find(
      (p) => p.audio.name === audio?.name && p.audio.base64 === audio.base64,
    );
    return {
      type: "plugin.preferences",
      settings: {
        ...settings,
        audio: audio?.name,
        ding: audio ? (preset?.id ?? "custom") : "system",
      },
    };
  }
  async function handle({ patch, file, preview, ding }) {
    try {
      if (ding === "system") {
        if (preview) return await previewAlert(null);
        patch = { audio: null };
      } else if (ding && ding !== "custom") {
        const preset = presets.find((p) => p.id === ding);
        if (!preset) throw new Error("Unknown completion sound.");
        if (preview) {
          if (!previewPaths.has(ding)) previewPaths.set(ding, cache(ding, preset.audio));
          return await previewAlert(previewPaths.get(ding));
        }
        patch = { audio: preset.audio };
      } else if (preview) return await previewAlert(path);
      else if (file) {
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
