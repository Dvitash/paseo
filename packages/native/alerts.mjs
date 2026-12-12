import { execFile } from "node:child_process";
import { isAbsolute } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);
const defaultSound = "/usr/share/sounds/freedesktop/stereo/complete.oga";
let settings = { sound: true, notifications: true, path: null };

export function configureAlerts({ sound = true, notifications = true, path = null }) {
  settings = { sound, notifications, path };
}

export async function previewAlert(path) {
  const file = path ?? defaultSound;
  if (!isAbsolute(file)) throw new Error("Alert sound must be a local file.");
  // Cached sounds have no extension. Probe their bytes, but never follow a
  // playlist or network URL embedded in a synced file.
  await run(
    "ffplay",
    [
      "-nodisp",
      "-autoexit",
      "-loglevel",
      "error",
      "-protocol_whitelist",
      "file",
      "-format_whitelist",
      "wav,mp3,flac,ogg",
      "-t",
      "10",
      "-i",
      file,
    ],
    { timeout: 15000 },
  );
}

function notify(title) {
  // Notification bodies support markup. Never interpret an agent title as tags.
  const body = title.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  return run(
    "notify-send",
    ["-a", "Paseo", "-h", "boolean:suppress-sound:true", "--", "Agent finished", body],
    { timeout: 5000 },
  );
}

function report(error) {
  console.warn("Paseo completion alert failed:", error.stderr?.trim() || error.code);
}

// One tracker per directory subscription. A snapshot can arm an in-progress
// turn, but an unread finish from an earlier connection cannot ring.
export function watchCompletions() {
  const running = new Set();
  return (id, agent, snapshot = false) => {
    if (agent?.status === "running") {
      running.add(id);
      return;
    }
    if (!running.delete(id) || snapshot) return;
    if (agent?.status !== "idle" || agent.attentionReason !== "finished") return;
    if (settings.notifications) notify(agent.title).catch(report);
    if (settings.sound) previewAlert(settings.path).catch(report);
  };
}
