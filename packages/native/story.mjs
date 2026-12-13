// Embedded by story.rs. Only this process talks to the private Chromium pipe.
import { spawn } from "node:child_process";
import { accessSync, constants, mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

function chromium() {
  if (process.env.PASEO_CHROMIUM) return process.env.PASEO_CHROMIUM;
  const paths = (process.env.PATH || "").split(":").filter(Boolean);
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

let browser, profile, session, startup;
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
function send(method, params = {}) {
  if (closing) return;
  const id = nextId++;
  browser.stdio[3].write(
    JSON.stringify({ id, method, params, sessionId: session }) + "\0"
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

function receive({ id, result, error, method, params }) {
  if (error) {
    // Fire-and-forget commands (resize, input, acks) can race a page that is
    // swapping renderers ("Not attached to an active page"). Only setup calls
    // that someone awaits are fatal; the startup timeout covers the rest.
    if (replies.has(id)) return close(error);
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
    send("Page.startScreencast", { format: "jpeg", quality: 92 });
  } else if (method === "Page.screencastFrame") {
    clearTimeout(startup);
    send("Page.screencastFrameAck", { sessionId: params.sessionId });
    latest = params.data;
    paint();
  } else if (
    method === "Inspector.targetCrashed" ||
    method === "Inspector.detached"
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
      "about:blank",
    ],
    { stdio: ["ignore", "ignore", "pipe", "pipe", "pipe"] }
  );
  browser.on("error", close);
  browser.stderr.setEncoding("utf8").on("data", (s) => {
    diagnostics = (diagnostics + s).slice(-600);
  });
  browser.on("exit", () => close(`Chromium exited. ${diagnostics.trim()}`));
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
  const { targetId } = await call("Target.createTarget", {
    url: "about:blank",
  });
  const { sessionId } = await call("Target.attachToTarget", {
    targetId,
    flatten: true,
  });
  session = sessionId;
  send("Page.enable");
  resize();
  const { errorText } = await call("Page.navigate", { url: process.argv[1] });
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
  send("Input.dispatchKeyEvent", {
    type: !down ? "keyUp" : text ? "keyDown" : "rawKeyDown",
    key,
    code,
    windowsVirtualKeyCode: vk,
    modifiers,
    autoRepeat: repeat,
    text: down && text ? text : undefined,
  });
}

const input = createInterface({ input: process.stdin });
input.on("close", () => close());
input.on("line", (line) => {
  if (closing) return;
  const event = JSON.parse(line);
  if (event.size) {
    viewport = event.size;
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
