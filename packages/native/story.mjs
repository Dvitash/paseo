// Embedded by story.rs. Only this process talks to the private Chromium pipe.
// argv[1] is a story URL, or "--visual": then the first stdin line is
// {"visual": "<html…>"}, shown offline in a sandboxed frame (see visualPage).
import { spawn } from "node:child_process";
import { accessSync, constants, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { createInterface } from "node:readline";

// Chrome, then Edge, which every Windows install has. Both live outside PATH.
function windowsBrowsers() {
  const roots = [process.env.PROGRAMFILES, process.env["PROGRAMFILES(X86)"], process.env.LOCALAPPDATA];
  return [
    ["Google", "Chrome", "Application", "chrome.exe"],
    ["Chromium", "Application", "chrome.exe"],
    ["Microsoft", "Edge", "Application", "msedge.exe"],
  ].flatMap((parts) => roots.filter(Boolean).map((root) => join(root, ...parts)));
}

function chromium() {
  if (process.env.PASEO_CHROMIUM) return process.env.PASEO_CHROMIUM;
  if (process.platform === "win32") {
    for (const path of windowsBrowsers()) {
      try {
        accessSync(path, constants.F_OK);
        return path;
      } catch {}
    }
    throw new Error("Install Chrome or Edge, or set PASEO_CHROMIUM to its executable.");
  }
  const paths = (process.env.PATH || "").split(delimiter).filter(Boolean);
  // Avoid Ubuntu's chromium-browser migration wrapper, which edits desktop preferences.
  const names = [
    "chromium",
    "google-chrome-stable",
    "google-chrome",
    "brave",
    "brave-browser",
  ];
  const candidates = names.flatMap((name) =>
    paths.map((dir) => join(dir, name))
  );
  candidates.push(
    "/snap/bin/chromium",
    ...paths.map((dir) => join(dir, "chromium-browser"))
  );
  for (const path of candidates) {
    try {
      accessSync(path, constants.X_OK);
      return path;
    } catch {}
  }
  throw new Error("Install Chromium or set PASEO_CHROMIUM to its executable.");
}

const visualMode = process.argv[1] === "--visual";
let visual;

// Visual replies are untrusted, self-contained HTML. Layers, outermost first:
// Chromium has no route out (dead proxy, no DNS, no loopback bypass, WebRTC
// UDP only through that proxy); the page's own requests are failed by Fetch;
// the page CSP, inherited by the srcdoc frame, allows only inline code and
// data:/blob: media; the frame is sandboxed to scripts alone, so it gets an
// opaque origin and no popups, downloads, dialogs, forms or top navigation.
const VISUAL_FLAGS = [
  "--mute-audio",
  "--proxy-server=http://proxy.invalid:9",
  "--proxy-bypass-list=<-loopback>",
  "--host-resolver-rules=MAP * ~NOTFOUND",
  "--webrtc-ip-handling-policy=disable_non_proxied_udp",
];
const VISUAL_URL = "https://visual.paseo.invalid/";
const VISUAL_CSP = [
  "default-src 'none'",
  "script-src 'unsafe-inline'",
  "style-src 'unsafe-inline'",
  "img-src data: blob:",
  "font-src data:",
  "media-src data: blob:",
  "form-action 'none'",
  "base-uri 'none'",
].join("; ");
const VISUAL_PERMISSIONS = [
  "bluetooth",
  "camera",
  "clipboard-read",
  "clipboard-write",
  "display-capture",
  "geolocation",
  "hid",
  "microphone",
  "midi",
  "payment",
  "publickey-credentials-get",
  "serial",
  "usb",
]
  .map((feature) => `${feature}=()`)
  .join(", ");
// Paseo's panel color; unstyled visuals render light text on it.
const VISUAL_BACKGROUND = "#1e2120";

function visualPage(html) {
  // Lowest-specificity dark default, so any author color-scheme still wins.
  // Links open "popups", which the sandbox drops, instead of replacing the
  // visual with an error page. After a doctype it stays in standards mode.
  const head =
    '<base target="_blank"><style>:where(:root){color-scheme:dark}</style>';
  const doctype = /^\s*<!doctype[^>]*>/i.exec(html)?.[0] ?? "";
  const srcdoc = (doctype + head + html.slice(doctype.length))
    .replaceAll("&", "&amp;")
    .replaceAll('"', "&quot;");
  return (
    `<!doctype html><meta charset="utf-8"><style>` +
    `:root{color-scheme:dark;background:${VISUAL_BACKGROUND}}` +
    `html,body{margin:0;height:100%;overflow:hidden}` +
    `iframe{display:block;width:100%;height:100%;border:0}</style>` +
    `<iframe sandbox="allow-scripts" autofocus srcdoc="${srcdoc}"></iframe>`
  );
}

const AUTO_ATTACH = {
  autoAttach: true,
  waitForDebuggerOnStart: true,
  flatten: true,
};

let browser, profile, session, target, startup, host, keys;
let closing = false;
let diagnostics = "";

function close(error) {
  if (closing) return;
  closing = true;
  clearTimeout(startup);
  process.stdin.destroy();
  if (error)
    process.stdout.write(
      `!${String(error.message || error).replace(/[\r\n]+/g, " ")}\n`
    );
  if (browser?.pid && browser.exitCode === null && !browser.signalCode) {
    browser.stdio[3].end('{"id":0,"method":"Browser.close"}\0');
    setTimeout(() => browser.kill("SIGKILL"), 2000).unref();
  }
}

process.once("exit", () => {
  if (profile) rmSync(profile, { recursive: true, force: true, maxRetries: 3 });
});
process.stdout.on("error", () => close());
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"])
  process.on(signal, () => close());

// CDP uses NUL-delimited JSON on child descriptors 3/4. Only setup calls
// need their results; input and screencast acknowledgments don't queue promises.
let nextId = 1;
const replies = new Map();
// Commands go to the story page unless given another session, or null for the browser.
function send(method, params = {}, sessionId = session) {
  if (closing) return;
  const id = nextId++;
  browser.stdio[3].write(
    JSON.stringify({ id, method, params, sessionId: sessionId ?? undefined }) +
      "\0"
  );
  return id;
}
function call(method, params) {
  return new Promise((resolve) => replies.set(send(method, params), resolve));
}

// Never build a backlog of stale frames while GPUI is drawing or hidden.
let painting = false;
let latest;
function paint() {
  if (painting || !latest) return;
  painting = true;
  process.stdout.write(latest + "\n");
  latest = undefined;
}

function receive({ id, result, error, method, params, sessionId: from }) {
  if (error) {
    // Fire-and-forget commands (resize, input, acks) can race a page that is
    // swapping renderers ("Not attached to an active page"). Only setup calls
    // that someone awaits are fatal; the startup timeout covers the rest.
    if (replies.has(id)) return close(error);
    // A screencast started mid-swap never streams; start it again.
    if (id === screencast) setTimeout(startScreencast, 100);
    return;
  }
  if (replies.has(id)) {
    replies.get(id)(result);
    replies.delete(id);
  } else if (
    method === "Page.frameNavigated" &&
    !params.frame.parentId &&
    !ready &&
    params.frame.url !== "about:blank"
  ) {
    // Page.navigate can resolve while Chromium is still swapping renderers.
    // Start the stream only once the story's main frame has committed.
    ready = true;
    resize();
    startScreencast();
  } else if (method === "Fetch.requestPaused") {
    // Serve the visual's host page once; nothing else is ever loaded.
    const page =
      host &&
      from === session &&
      params.frameId === target &&
      params.request.url === VISUAL_URL;
    if (page) {
      send("Fetch.fulfillRequest", {
        requestId: params.requestId,
        responseCode: 200,
        responseHeaders: [
          { name: "Content-Type", value: "text/html; charset=utf-8" },
          { name: "Content-Security-Policy", value: VISUAL_CSP },
          { name: "Permissions-Policy", value: VISUAL_PERMISSIONS },
          { name: "Cache-Control", value: "no-store" },
        ],
        body: Buffer.from(host).toString("base64"),
      });
      host = undefined;
    } else {
      send(
        "Fetch.failRequest",
        { requestId: params.requestId, errorReason: "BlockedByClient" },
        from
      );
    }
  } else if (method === "Target.attachedToTarget" && from) {
    // Auto-attached (visual mode): the sandboxed frame runs out of process.
    // Hold each such target until its requests are intercepted too, and send
    // keys to the visual's frame, as CDP delivers them to a session's own widget.
    const child = params.sessionId;
    if (from === session && params.targetInfo.type === "iframe") keys = child;
    send("Target.setAutoAttach", AUTO_ATTACH, child);
    send("Fetch.enable", { patterns: [{ urlPattern: "*" }] }, child);
    send("Runtime.runIfWaitingForDebugger", {}, child);
  } else if (method === "Target.detachedFromTarget") {
    if (params.sessionId === keys) keys = undefined;
  } else if (method === "Page.javascriptDialogOpening") {
    send("Page.handleJavaScriptDialog", { accept: false });
  } else if (
    method === "Target.targetCreated" &&
    params.targetInfo.type === "page" &&
    params.targetInfo.targetId !== target
  ) {
    send("Target.closeTarget", { targetId: params.targetInfo.targetId }, null);
  } else if (method === "Page.screencastFrame") {
    clearTimeout(startup);
    send("Page.screencastFrameAck", { sessionId: params.sessionId });
    latest = params.data;
    paint();
  } else if (
    from === session &&
    (method === "Inspector.targetCrashed" || method === "Inspector.detached")
  ) {
    close("The story page stopped.");
  }
}

let buffer = "";
function readPipe(chunk) {
  buffer += chunk;
  let end;
  while (!closing && (end = buffer.indexOf("\0")) !== -1) {
    receive(JSON.parse(buffer.slice(0, end)));
    buffer = buffer.slice(end + 1);
  }
}

let screencast;
function startScreencast() {
  screencast = send("Page.startScreencast", { format: "jpeg", quality: 92 });
}

let viewport,
  ready = false;
function resize() {
  send("Emulation.setDeviceMetricsOverride", {
    ...viewport,
    deviceScaleFactor: 1,
    mobile: false,
  });
}

async function start() {
  const exe = chromium();
  // The Chromium snap has a private /tmp that the helper can't clean up.
  let base = tmpdir();
  if (exe === "/snap/bin/chromium") {
    base = join(homedir(), "snap/chromium/common");
    mkdirSync(base, { recursive: true });
  }
  profile = mkdtempSync(join(base, "paseo-story-"));
  browser = spawn(
    exe,
    [
      "--headless=new",
      "--remote-debugging-pipe",
      `--user-data-dir=${profile}`,
      "--no-first-run",
      "--no-default-browser-check",
      "--disable-sync",
      "--disable-extensions",
      "--disable-background-networking",
      "--disable-dev-shm-usage",
      "--password-store=basic",
      ...(visualMode ? VISUAL_FLAGS : []),
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"] }
  );
  browser.on("error", close);
  browser.stderr.setEncoding("utf8").on("data", (s) => {
    diagnostics = (diagnostics + s).slice(-600);
  });
  browser.on("exit", (code, signal) =>
    close(`Chromium exited (${signal ?? `code ${code}`}). ${diagnostics.trim()}`)
  );
  const pipeError = (error) =>
    close(`Chromium: ${error.message}. ${diagnostics.trim()}`);
  browser.stdio[3].on("error", pipeError);
  browser.stdio[4]
    .on("error", pipeError)
    .setEncoding("utf8")
    .on("data", readPipe);
  startup = setTimeout(
    () => close("Timed out opening the story in Chromium."),
    30000
  );
  send("Browser.setDownloadBehavior", { behavior: "deny" });
  ({ targetId: target } = await call("Target.createTarget", {
    url: "about:blank",
  }));
  ({ sessionId: session } = await call("Target.attachToTarget", {
    targetId: target,
    flatten: true,
  }));
  send("Page.enable");
  resize();
  let url = process.argv[1];
  if (visualMode) {
    url = VISUAL_URL;
    host = visualPage(visual);
    // Close any other page (popups); ours is known by now.
    send("Target.setDiscoverTargets", { discover: true }, null);
    await call("Target.setAutoAttach", AUTO_ATTACH);
    await call("Fetch.enable", { patterns: [{ urlPattern: "*" }] });
  }
  const { errorText } = await call("Page.navigate", { url });
  if (errorText) close(`Cannot load the story: ${errorText}`);
}

// The story canvas uses KeyboardEvent.code for Roblox keys and .key for text.
const named = new Map(
  Object.entries({
    enter: ["Enter", 13, "\r"],
    tab: ["Tab", 9],
    backspace: ["Backspace", 8],
    space: ["Space", 32, " "],
    delete: ["Delete", 46],
    insert: ["Insert", 45],
    home: ["Home", 36],
    end: ["End", 35],
    pageup: ["PageUp", 33],
    pagedown: ["PageDown", 34],
    left: ["ArrowLeft", 37],
    up: ["ArrowUp", 38],
    right: ["ArrowRight", 39],
    down: ["ArrowDown", 40],
  })
);
const punctuation = [
  [";:", "Semicolon"],
  ["=+", "Equal"],
  [",<", "Comma"],
  ["-_", "Minus"],
  [".>", "Period"],
  ["/?", "Slash"],
  ["`~", "Backquote"],
  ["[{", "BracketLeft"],
  ["\\|", "Backslash"],
  ["]}", "BracketRight"],
  ["'\"", "Quote"],
];
function keyboard({ name, character, modifiers, down, repeat }) {
  let [code, vk, text] = named.get(name) || [];
  if (!code) {
    const digit = "0123456789".indexOf(name);
    const shifted = ")!@#$%^&*(".indexOf(name);
    if (/^[a-z]$/.test(name)) {
      code = `Key${name.toUpperCase()}`;
      vk = name.toUpperCase().charCodeAt(0);
    } else if (digit >= 0 || shifted >= 0) {
      const n = Math.max(digit, shifted);
      code = `Digit${n}`;
      vk = 48 + n;
    } else if (/^f\d{1,2}$/.test(name)) {
      code = name.toUpperCase();
      vk = 111 + Number(name.slice(1));
    } else {
      const i = punctuation.findIndex(([keys]) => keys.includes(name));
      if (i >= 0) {
        code = punctuation[i][1];
        vk = i < 7 ? 186 + i : 219 + i - 7;
      }
    }
    text = character;
  }
  const key =
    name === "space" ? " " : character || (name.length === 1 ? name : code);
  if (modifiers & 4 || (modifiers & 2 && !(modifiers & 1))) text = undefined;
  send(
    "Input.dispatchKeyEvent",
    {
      type: !down ? "keyUp" : text ? "keyDown" : "rawKeyDown",
      key,
      code,
      windowsVirtualKeyCode: vk,
      modifiers,
      autoRepeat: repeat,
      text: down && text ? text : undefined,
    },
    keys
  );
}

const input = createInterface({ input: process.stdin });
input.on("close", () => close());
input.on("line", (line) => {
  if (closing) return;
  const event = JSON.parse(line);
  if (event.visual !== undefined) {
    if (!visualMode || browser || typeof event.visual !== "string")
      return close("Visual HTML must be one string sent before the size.");
    visual = event.visual;
  } else if (event.size) {
    viewport = event.size;
    if (visualMode && visual === undefined)
      return close("Send the visual HTML before the size.");
    if (!browser) start().catch(close);
    else if (ready) resize();
  } else if (event.painted) {
    painting = false;
    paint();
  } else if (ready && event.mouse) {
    send("Input.dispatchMouseEvent", event.mouse);
  } else if (ready && event.key) {
    keyboard(event.key);
  }
});
