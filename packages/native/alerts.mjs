import { execFile, spawn as spawnProcess } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { isAbsolute, join, win32 } from "node:path";
import { createInterface } from "node:readline";
import { promisify } from "node:util";
import { buildAgentAttentionNotificationPayload } from "../protocol/src/agent-attention-notification.ts";

const run = promisify(execFile);
const windowsDir = process.env.SystemRoot ?? "C:\\Windows";
const defaultSound =
  process.platform === "win32"
    ? win32.join(windowsDir, "Media", "Windows Notify System Generic.wav")
    : "/usr/share/sounds/freedesktop/stereo/complete.oga";
// Each kind mutes on its own; a kind the settings lack stays on.
export const ALERT_KINDS = ["completion", "blocked", "decisions", "permissions"];
const allOn = Object.fromEntries(ALERT_KINDS.map((kind) => [kind, true]));
let settings = { sound: true, notifications: true, path: null, alerts: allOn };

export function configureAlerts({ sound = true, notifications = true, path = null, alerts }) {
  settings = { sound, notifications, path, alerts: { ...allOn, ...alerts } };
}

export async function previewAlert(path) {
  const file = path ?? defaultSound;
  if (!isAbsolute(file)) throw new Error("Alert sound must be a local file.");
  if (process.platform === "win32") {
    // Windows has no ffplay. The desktop (bridge.rs) names itself, and plays the file
    // through its bundled libmpv with the same audio-only limits (video.rs play_sound).
    const exe = process.env.PASEO_NATIVE_EXE;
    if (!exe) throw new Error("Alert sounds play through the Paseo desktop.");
    await run(exe, ["--play-sound", file], { timeout: 15000, windowsHide: true });
    return;
  }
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

function clip(text, limit = 220) {
  const flat = String(text ?? "")
    .replace(/\s+/g, " ")
    .trim();
  return flat.length > limit ? `${flat.slice(0, limit - 1).trimEnd()}…` : flat;
}

// An alert: `kind` picks its mute, `key` the event (one banner per key), `slot` the subject
// (a later alert about the same chat or card replaces its banner) and `open` the click target.
function agentAlert(kind, id, key, title, body) {
  return {
    kind,
    key,
    slot: `agent:${id}`,
    title,
    body: clip(body),
    open: { target: "chat", agent: id },
  };
}

// One tracker per directory subscription. A snapshot arms in-progress turns and
// records pending permissions, but nothing that happened before it can ring.
// Verify agents report through their cards, and an agent's subagents through it.
export function agentAlerts() {
  const running = new Set();
  const asked = new Map();
  return (id, agent, { snapshot = false, permissions = [] } = {}) => {
    const alerts = [];
    if (!agent) {
      running.delete(id);
      asked.delete(id);
      return alerts;
    }
    const before = asked.get(id) ?? new Set();
    const now = new Set(permissions.map((p) => p.id));
    asked.set(id, now);
    if (!snapshot)
      for (const request of permissions) {
        if (before.has(request.id)) continue;
        const { body } = buildAgentAttentionNotificationPayload({
          reason: "permission",
          serverId: "",
          workspaceId: agent.workspaceId ?? "",
          agentId: id,
          permissionRequest: request,
        });
        alerts.push(
          agentAlert(
            "permissions",
            id,
            `permission:${id}:${request.id}`,
            `Permission needed · ${clip(agent.title, 80)}`,
            body,
          ),
        );
      }
    if (agent.status === "running") {
      running.add(id);
      return alerts;
    }
    // Waiting on a permission pauses the turn; it has not ended.
    if (agent.status === "waiting") return alerts;
    if (!running.delete(id) || snapshot || agent.verify || agent.parentId) return alerts;
    if (agent.attentionReason === "finished" && agent.status === "idle")
      alerts.push(
        agentAlert(
          "completion",
          id,
          `finished:${id}:${agent.updatedAt}`,
          "Agent finished",
          agent.title,
        ),
      );
    else if (agent.attentionReason === "error")
      alerts.push(
        agentAlert(
          "blocked",
          id,
          `error:${id}:${agent.updatedAt}`,
          "Agent stopped with an error",
          agent.title,
        ),
      );
    return alerts;
  };
}

function cardAlert(kind, board, slice, key, title, body, pick = false) {
  const name = board.name || board.repo;
  return {
    kind,
    key,
    slot: `card:${board.repo}:${slice.id}`,
    title: `${title} · ${clip(name, 60)}`,
    body: clip([slice.title || slice.id, body].filter(Boolean).join(" — ")),
    open: { target: "card", repo: board.repo, slice: slice.id, pick },
  };
}

// Verify board pushes: a card turning ready, blocked or failed, or asking for a pick. The first
// push only records the cards; a card first seen in a later push counts as a transition.
export function boardAlerts() {
  let cards = null;
  return ({ boards }) => {
    const alerts = [];
    const next = new Map();
    for (const board of boards ?? []) {
      for (const slice of board.slices ?? []) {
        if (slice.merged) continue;
        const id = `${board.repo}\0${slice.id}`;
        const ask = slice.pick?.ask ?? (slice.pick ? "" : null);
        next.set(id, { status: slice.status, ask });
        if (!cards) continue;
        const before = cards.get(id);
        const key = `card:${board.repo}:${slice.id}`;
        if (slice.status !== before?.status) {
          if (slice.status === "ready")
            alerts.push(
              cardAlert(
                "completion",
                board,
                slice,
                `${key}:ready:${slice.changes ?? ""}`,
                "Ready to review",
                slice.changes,
              ),
            );
          else if (slice.status === "blocked" || slice.status === "failed")
            alerts.push(
              cardAlert(
                "blocked",
                board,
                slice,
                `${key}:${slice.status}:${slice.note ?? ""}`,
                slice.status === "failed" ? "Gave up" : "Blocked",
                slice.note,
              ),
            );
        }
        if (ask !== null && ask !== before?.ask)
          alerts.push(
            cardAlert(
              "decisions",
              board,
              slice,
              `${key}:pick:${ask}`,
              "Decision needed",
              ask || `${slice.pick.options?.length ?? 0} options`,
              true,
            ),
          );
      }
    }
    cards = next;
    return alerts;
  };
}

// GVariant text for one string: JSON's escapes are a subset of GVariant's.
const gv = (text) => JSON.stringify(String(text).toWellFormed());
// Notification bodies support markup. Never interpret agent text as tags.
const markup = (text) =>
  text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
const NOTIFICATIONS = [
  "--dest",
  "org.freedesktop.Notifications",
  "--object-path",
  "/org/freedesktop/Notifications",
];
// `gdbus monitor` prints each signal as `PATH: INTERFACE.MEMBER (ARGS)`.
const SIGNAL =
  /^\/org\/freedesktop\/Notifications: org\.freedesktop\.Notifications\.(ActionInvoked|NotificationClosed) \(uint32 (\d+), /;
// Windows toasts through the built-in Windows PowerShell 5.1 (WinRT types; pwsh 7 has none).
// The text travels in the environment, never in the script. Registering the app ID names
// the banners "Paseo"; a toast with an existing tag replaces that banner.
const POWERSHELL = win32.join(windowsDir, "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
const TOAST_SCRIPT = `
$ErrorActionPreference = 'Stop'
$app = 'Paseo'
$key = "HKCU:\\Software\\Classes\\AppUserModelId\\$app"
if (-not (Test-Path $key)) {
  New-Item $key -Force | Out-Null
  New-ItemProperty $key -Name DisplayName -Value 'Paseo' -Force | Out-Null
}
[void][Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType=WindowsRuntime]
$notifications = [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType=WindowsRuntime]
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument
$xml.LoadXml($env:PASEO_TOAST)
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
$toast.Tag = $env:PASEO_TOAST_TAG
$toast.Group = 'paseo'
$notifications::CreateToastNotifier($app).Show($toast)
`;
const POWERSHELL_ARGS = [
  "-NoProfile",
  "-NonInteractive",
  "-ExecutionPolicy",
  "Bypass",
  "-EncodedCommand",
  Buffer.from(TOAST_SCRIPT, "utf16le").toString("base64"),
];
// XML 1.0 text: escape markup and drop characters XML cannot carry.
const xmlText = (text) =>
  String(text)
    .toWellFormed()
    .replace(/[\0-\x08\x0B\x0C\x0E-\x1F\uFFFE\uFFFF]/g, "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
// The alert sound plays on its own (or stays muted), so the toast never chimes.
const toastXml = (alert) =>
  `<toast><visual><binding template="ToastGeneric"><text>${xmlText(alert.title)}</text>` +
  `<text>${xmlText(alert.body)}</text></binding></visual><audio silent="true"/></toast>`;
// Toast tags hold at most 64 characters; slots can be longer.
const toastTag = (slot) => createHash("sha256").update(slot).digest("hex").slice(0, 32);
const DEDUPE_MS = 10 * 60 * 1000;
const SOUND_GAP_MS = 1500;
const MAX_TARGETS = 100;

function processAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
}

function report(error) {
  console.warn("Paseo alert failed:", error.stderr?.trim() || error.message || error.code);
}

// Desktop notifications over the freedesktop D-Bus API. Clicking one (its default action)
// calls `onOpen` with its target. Targets persist per desktop process (`owner`, the bridge's
// parent), so after the desktop re-execs itself, or after it exits and another starts, the
// running instance still opens what an older banner points at. A live instance's banners stay
// its own. Windows shows toasts instead, which replace by slot but open nothing on click.
export function createAlerts({
  onOpen,
  stateDir = null,
  owner = process.ppid,
  exec = run,
  spawn = spawnProcess,
  isAlive = processAlive,
  now = Date.now,
  play = previewAlert,
  platform = process.platform,
}) {
  const windows = platform === "win32";
  const targets = new Map();
  const recent = new Map();
  const file = stateDir && join(stateDir, `alerts-${owner}.json`);
  let monitor;
  let restart;
  let closed = false;
  let lastSound = -Infinity;

  function load() {
    if (!stateDir) return;
    let names = [];
    try {
      names = readdirSync(stateDir);
    } catch (error) {
      if (error.code !== "ENOENT") report(error);
      return;
    }
    for (const name of names) {
      const pid = Number(/^alerts-(\d+)\.json$/.exec(name)?.[1]);
      if (!pid || (pid !== owner && isAlive(pid))) continue;
      const path = join(stateDir, name);
      try {
        for (const [id, target] of JSON.parse(readFileSync(path, "utf8")).targets ?? [])
          targets.set(Number(id), target);
      } catch (error) {
        if (error.code !== "ENOENT") report(error);
      }
      if (pid !== owner) rmSync(path, { force: true });
    }
    save();
  }

  function save() {
    if (!file) return;
    while (targets.size > MAX_TARGETS) targets.delete(targets.keys().next().value);
    try {
      mkdirSync(stateDir, { recursive: true, mode: 0o700 });
      const temp = `${file}.${process.pid}.tmp`;
      writeFileSync(temp, JSON.stringify({ targets: [...targets] }), { mode: 0o600 });
      renameSync(temp, file);
    } catch (error) {
      report(error);
    }
  }

  function signal(line) {
    const match = SIGNAL.exec(line.trim());
    if (!match) return;
    const [, name, raw] = match;
    const id = Number(raw);
    const target = targets.get(id);
    if (!target) return;
    // The only action offered is the default one: a click on the banner.
    if (name === "ActionInvoked") {
      const { slot, ...open } = target;
      onOpen(open);
    } else {
      targets.delete(id);
      save();
    }
  }

  function watch() {
    if (closed || windows) return;
    monitor = spawn("gdbus", ["monitor", "--session", ...NOTIFICATIONS], {
      stdio: ["ignore", "pipe", "ignore"],
    });
    createInterface({ input: monitor.stdout }).on("line", signal);
    monitor.on("error", report);
    monitor.on("exit", () => {
      monitor = undefined;
      if (!closed) restart = setTimeout(watch, 5000);
    });
  }

  async function notify(alert) {
    if (windows) {
      await exec(POWERSHELL, POWERSHELL_ARGS, {
        timeout: 15000,
        windowsHide: true,
        env: { ...process.env, PASEO_TOAST: toastXml(alert), PASEO_TOAST_TAG: toastTag(alert.slot) },
      });
      return;
    }
    let replaces = 0;
    for (const [id, target] of targets) if (target.slot === alert.slot) replaces = id;
    const { stdout } = await exec(
      "gdbus",
      [
        "call",
        "--session",
        ...NOTIFICATIONS,
        "--method",
        "org.freedesktop.Notifications.Notify",
        gv("Paseo"),
        `uint32 ${replaces}`,
        gv("paseo"),
        gv(alert.title),
        gv(markup(alert.body)),
        "['default', 'Open']",
        `{'desktop-entry': <'paseo'>, 'category': <${gv(`x-paseo.${alert.kind}`)}>, 'suppress-sound': <true>}`,
        "int32 -1",
      ],
      { timeout: 5000 },
    );
    const id = Number(/uint32 (\d+)/.exec(stdout)?.[1]);
    if (!id) return;
    if (replaces && replaces !== id) targets.delete(replaces);
    targets.delete(id);
    targets.set(id, { ...alert.open, slot: alert.slot });
    save();
  }

  function deliver(alert) {
    if (settings.alerts[alert.kind] === false) return false;
    const at = now();
    for (const [key, time] of recent) if (at - time >= DEDUPE_MS) recent.delete(key);
    if (recent.has(alert.key)) return false;
    recent.set(alert.key, at);
    if (settings.notifications) notify(alert).catch(report);
    // A burst (a board push, a reconnect) rings once.
    if (settings.sound && at - lastSound >= SOUND_GAP_MS) {
      lastSound = at;
      play(settings.path).catch(report);
    }
    return true;
  }

  load();
  watch();
  return {
    deliver,
    close() {
      closed = true;
      clearTimeout(restart);
      monitor?.kill();
    },
  };
}
