// Drives story.mjs exactly as story.rs launches it, against a real Chromium.
// The Chromium wrapper adds a DevTools port so the test can look inside pages;
// story.mjs itself only ever uses its private pipe.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { createSocket } from "node:dgram";
import {
  accessSync,
  chmodSync,
  constants,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { after, test } from "node:test";

const source = readFileSync(new URL("./story.mjs", import.meta.url), "utf8");

function findChromium() {
  if (process.env.PASEO_CHROMIUM) return process.env.PASEO_CHROMIUM;
  const root = join(homedir(), ".cache/ms-playwright");
  let builds = [];
  try {
    builds = readdirSync(root).filter((name) => /^chromium-\d+$/.test(name));
  } catch {}
  builds.sort((a, b) => b.split("-")[1] - a.split("-")[1]);
  for (const build of builds)
    for (const dir of ["chrome-linux", "chrome-linux64", "chrome-linux-arm64"]) {
      const exe = join(root, build, dir, "chrome");
      try {
        accessSync(exe, constants.X_OK);
        return exe;
      } catch {}
    }
}
const chromium = findChromium();
const needsChromium = chromium
  ? {}
  : { skip: "No Chromium: set PASEO_CHROMIUM or install Playwright's chromium." };

const scratch = mkdtempSync(join(tmpdir(), "paseo-story-test-"));
after(() => rmSync(scratch, { recursive: true, force: true }));

// The OS sandbox is Chromium's, not story.mjs's, and isn't under test. Hosts
// that refuse it (AppArmor blocking user namespaces) still run the web-platform
// restrictions these tests check, so only there the wrapper turns it off.
let extra = "";
if (chromium) {
  const probe = spawnSync(
    chromium,
    ["--headless=new", `--user-data-dir=${join(scratch, "probe")}`, "--dump-dom", "about:blank"],
    { encoding: "utf8", timeout: 20000 }
  );
  if (!probe.stdout.includes("<html>")) {
    extra = "--no-sandbox";
    console.error("story.test: Chromium's OS sandbox is unavailable here; testing with --no-sandbox.");
  }
}
const wrapper = join(scratch, "chromium");
writeFileSync(
  wrapper,
  `#!/bin/sh\nexec '${chromium}' ${extra} --remote-debugging-port=0 "$@"\n`
);
chmodSync(wrapper, 0o755);

async function until(check, what, ms = 15000) {
  const end = Date.now() + ms;
  for (;;) {
    const value = await check();
    if (value) return value;
    if (Date.now() > end) throw new Error(`Timed out waiting for ${what}`);
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

// Spawns the helper like story.rs: `node --input-type=module --eval <src> -- <arg>`.
function helper(arg) {
  const tmp = mkdtempSync(join(scratch, "run-"));
  const child = spawn(
    process.execPath,
    ["--input-type=module", "--eval", source, "--", arg],
    {
      stdio: ["pipe", "pipe", "inherit"],
      env: { ...process.env, PASEO_CHROMIUM: wrapper, TMPDIR: tmp },
    }
  );
  const run = { child, tmp, frames: 0, errors: [], exited: false };
  child.on("exit", () => (run.exited = true));
  run.write = (event) => child.stdin.write(JSON.stringify(event) + "\n");
  createInterface({ input: child.stdout }).on("line", (line) => {
    if (line.startsWith("!")) return run.errors.push(line.slice(1));
    assert.match(line, /^\/9j\//, "frames are base64 JPEG");
    run.frames++;
    run.write({ painted: true });
  });
  run.stop = async () => {
    child.stdin.end();
    await until(() => run.exited, "the helper to exit", 5000);
  };
  return run;
}

// A minimal CDP client over the wrapper's DevTools port.
async function devtools(run) {
  const port = await until(() => {
    try {
      const profile = readdirSync(run.tmp).find((n) => n.startsWith("paseo-story-"));
      return readFileSync(join(run.tmp, profile, "DevToolsActivePort"), "utf8");
    } catch {}
  }, "DevToolsActivePort");
  const [number, path] = port.trim().split("\n");
  const socket = new WebSocket(`ws://127.0.0.1:${number}${path}`);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });
  let id = 0;
  const pending = new Map();
  const contexts = [];
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    if (pending.has(message.id)) {
      const { resolve, reject } = pending.get(message.id);
      pending.delete(message.id);
      if (message.error) reject(new Error(message.error.message));
      else resolve(message.result);
    } else if (message.method === "Runtime.executionContextCreated") {
      contexts.push({ ...message.params.context, sessionId: message.sessionId });
    } else if (message.method === "Runtime.executionContextDestroyed") {
      forget((c) => c.uniqueId === message.params.executionContextUniqueId);
    } else if (
      message.method === "Runtime.executionContextsCleared" ||
      message.method === "Target.detachedFromTarget"
    ) {
      const session = message.params?.sessionId ?? message.sessionId;
      forget((c) => c.sessionId === session);
    } else if (message.method === "Target.attachedToTarget") {
      // Sandboxed frames may run in their own (out-of-process) target.
      call("Runtime.enable", {}, message.params.sessionId).catch(() => {});
    }
  };
  function forget(match) {
    for (let i = contexts.length - 1; i >= 0; i--)
      if (match(contexts[i])) contexts.splice(i, 1);
  }
  function call(method, params = {}, sessionId) {
    return new Promise((resolve, reject) => {
      pending.set(++id, { resolve, reject });
      socket.send(JSON.stringify({ id, method, params, sessionId }));
    });
  }
  const pages = async () =>
    (await call("Target.getTargets")).targetInfos.filter((t) => t.type === "page");
  const page = await until(
    async () => (await pages()).find((t) => t.url !== "about:blank"),
    "the story page"
  );
  const { sessionId } = await call("Target.attachToTarget", {
    targetId: page.targetId,
    flatten: true,
  });
  await call(
    "Target.setAutoAttach",
    { autoAttach: true, waitForDebuggerOnStart: false, flatten: true },
    sessionId
  );
  await call("Runtime.enable", {}, sessionId);
  // Evaluates in the main world of the page (frame = false) or its one child frame.
  async function evaluate(expression, frame) {
    const context = await until(
      () =>
        contexts.findLast(
          (c) =>
            c.auxData?.isDefault &&
            (c.auxData.frameId === page.targetId) !== frame
        ),
      "an execution context"
    );
    const { result, exceptionDetails } = await call(
      "Runtime.evaluate",
      { expression, contextId: context.id, awaitPromise: true, returnByValue: true },
      context.sessionId
    );
    if (exceptionDetails) throw new Error(exceptionDetails.text);
    return result.value;
  }
  return { evaluate, pages, close: () => socket.close() };
}

function click(run, x, y) {
  const mouse = { x, y, button: "left", clickCount: 1 };
  run.write({ mouse: { ...mouse, type: "mousePressed" } });
  run.write({ mouse: { ...mouse, type: "mouseReleased" } });
}
function press(run, name, character) {
  run.write({ key: { name, character, modifiers: 0, down: true, repeat: false } });
  run.write({ key: { name, character, modifiers: 0, down: false, repeat: false } });
}

// Records every request or datagram that reaches the host.
async function listeners() {
  const hits = [];
  const http = createServer((request, response) => {
    hits.push(`http ${request.url}`);
    response.end("reached");
  });
  http.on("upgrade", (request, socket) => {
    hits.push(`upgrade ${request.url}`);
    socket.destroy();
  });
  http.on("connect", (request, socket) => {
    hits.push(`connect ${request.url}`);
    socket.destroy();
  });
  await new Promise((resolve) => http.listen(0, "127.0.0.1", resolve));
  const udp = createSocket("udp4");
  udp.on("message", () => hits.push("udp"));
  await new Promise((resolve) => udp.bind(0, "127.0.0.1", resolve));
  return {
    hits,
    http: http.address().port,
    udp: udp.address().port,
    close: () => {
      http.closeAllConnections();
      http.close();
      udp.close();
    },
  };
}

const LOG = `
  window.log = { mouse: [], keys: [] };
  addEventListener("mousedown", (e) => log.mouse.push([e.clientX, e.clientY]));
  addEventListener("keydown", (e) => log.keys.push(e.code + ":" + e.key));
`;

function visualHtml(http, udp) {
  const origin = `http://127.0.0.1:${http}`;
  const svg =
    "data:image/svg+xml," +
    encodeURIComponent(
      "<svg xmlns='http://www.w3.org/2000/svg' width='8' height='6'><rect width='8' height='6' fill='red'/></svg>"
    );
  return `<!DOCTYPE html><html><head><title>t</title></head><body>
<a id="link" href="${origin}/link" style="position:fixed;left:0;top:0;width:60px;height:30px">link</a>
<p id="text" title='say "hi"'>Tom &amp; "Jerry" & co</p>
<img id="svg" src="${svg}">
<img id="remote" src="${origin}/img">
<canvas width="40" height="40"></canvas>
<script>
${LOG}
log.violations = [];
log.probes = {};
addEventListener("securitypolicyviolation", (e) => log.violations.push(e.effectiveDirective));
const probe = (name, run) =>
  Promise.resolve()
    .then(run)
    .then((v) => (log.probes[name] = "ok:" + v), (e) => (log.probes[name] = "err:" + (e && e.name)));
const rtc = async () => {
  const pc = new RTCPeerConnection({ iceServers: [{ urls: "stun:127.0.0.1:${udp}" }] });
  const found = [];
  pc.onicecandidate = (e) => e.candidate && e.candidate.candidate && found.push(e.candidate.candidate);
  pc.createDataChannel("x");
  await pc.setLocalDescription(await pc.createOffer());
  await new Promise((done) => {
    pc.onicegatheringstatechange = () => pc.iceGatheringState === "complete" && done();
    setTimeout(done, 4000);
  });
  pc.close();
  return found.filter((c) => / srflx | relay /.test(c)).length;
};
log.ready = Promise.all([
  probe("fetch", () => fetch("${origin}/fetch").then((r) => r.status)),
  probe("xhr", () => new Promise((ok, no) => {
    const x = new XMLHttpRequest();
    x.open("GET", "${origin}/xhr");
    x.onload = () => ok(x.status);
    x.onerror = () => no(new Error("blocked"));
    x.send();
  })),
  probe("websocket", () => new Promise((ok, no) => {
    const ws = new WebSocket("ws://127.0.0.1:${http}/ws");
    ws.onopen = () => ok("open");
    ws.onerror = () => no(new Error("blocked"));
  })),
  probe("beacon", () => navigator.sendBeacon("${origin}/beacon", "x")),
  probe("popup", () => window.open("${origin}/popup") === null),
  probe("alert", () => (alert("x"), confirm("y"), "returned")),
  probe("top", () => { top.location = "${origin}/top"; return "assigned"; }),
  probe("download", () => {
    const a = document.createElement("a");
    a.href = "data:text/plain,x";
    a.download = "x.txt";
    document.body.append(a);
    a.click();
    return "clicked";
  }),
  probe("geolocation", () => navigator.permissions.query({ name: "geolocation" }).then((s) => s.state)),
  probe("clipboard", () => navigator.clipboard.writeText("x")),
  probe("rtc", rtc),
  probe("svg", () => new Promise((ok) => {
    const img = document.getElementById("svg");
    if (img.complete) ok(img.naturalWidth);
    else img.onload = () => ok(img.naturalWidth);
  })),
]).then(() => true);
</script></body></html>`;
}

test("visual mode needs its HTML before the first size", async () => {
  const run = helper("--visual");
  run.write({ size: { width: 200, height: 100 } });
  await until(() => run.exited, "the helper to exit", 5000);
  assert.deepEqual(run.errors, ["Send the visual HTML before the size."]);
});

test("visual mode renders offline, sandboxed and interactive", needsChromium, async () => {
  const net = await listeners();
  const run = helper("--visual");
  let cdp;
  try {
    run.write({ visual: visualHtml(net.http, net.udp) });
    run.write({ size: { width: 320, height: 200 } });
    await until(() => run.frames > 0 || run.errors.length, "the first frame");
    assert.deepEqual(run.errors, []);
    cdp = await devtools(run);
    const frame = (expression) => cdp.evaluate(expression, true);
    await until(() => frame("window.log && log.ready"), "the probes");
    const probes = await frame("log.probes");

    assert.equal(probes.svg, "ok:8", "data:image/svg+xml images load");
    assert.equal(await frame("document.getElementById('remote').naturalWidth"), 0);
    assert.equal(
      await frame("document.getElementById('text').textContent"),
      'Tom & "Jerry" & co'
    );
    assert.equal(await frame("document.getElementById('text').title"), 'say "hi"');
    assert.equal(await frame("document.compatMode"), "CSS1Compat");
    assert.equal(
      await frame("getComputedStyle(document.documentElement).colorScheme"),
      "dark"
    );
    assert.equal(await frame("getComputedStyle(document.body).color"), "rgb(255, 255, 255)");
    assert.equal(
      await cdp.evaluate("getComputedStyle(document.documentElement).backgroundColor", false),
      "rgb(30, 33, 32)"
    );
    assert.equal(await frame("origin"), "null", "opaque origin");
    assert.match(probes.fetch, /^err:/);
    assert.match(probes.xhr, /^err:/);
    assert.match(probes.websocket, /^err:/);
    assert.equal(probes.popup, "ok:true");
    assert.equal(probes.alert, "ok:returned", "dialogs never block the page");
    assert.match(probes.top, /^err:/);
    assert.notEqual(probes.geolocation, "ok:granted");
    assert.match(probes.clipboard, /^err:/);
    assert.equal(probes.rtc, "ok:0", "no server-reflexive or relay candidates");
    const violations = await frame("log.violations");
    for (const directive of ["connect-src", "img-src"])
      assert.ok(violations.includes(directive), `CSP ${directive} applies in the frame`);

    // Input reaches the frame; keys go to it once clicked or autofocused.
    click(run, 30, 150);
    press(run, "a", "a");
    press(run, "enter");
    await until(async () => (await frame("log.keys")).length >= 2, "key events");
    assert.deepEqual(await frame("log.mouse"), [[30, 150]]);
    assert.deepEqual(await frame("log.keys"), ["KeyA:a", "Enter:Enter"]);

    // Resizing reaches the frame and frames keep coming.
    const before = run.frames;
    run.write({ size: { width: 400, height: 240 } });
    await until(async () => (await frame("innerWidth")) === 400, "the resize");
    assert.equal(await frame("innerHeight"), 240);
    await until(() => run.frames > before, "frames after the resize");

    // Clicked links go nowhere and leave the visual in place.
    click(run, 20, 15);
    await new Promise((resolve) => setTimeout(resolve, 1000));
    assert.equal(await frame("document.getElementById('text') !== null"), true);
    assert.equal((await cdp.pages()).length, 1, "no popups");

    // A script can only swap the frame for an error page, never load a URL.
    await frame(`location.href = "http://127.0.0.1:${net.http}/nav"; 1`).catch(() => {});
    await new Promise((resolve) => setTimeout(resolve, 1000));
    assert.equal((await cdp.pages()).length, 1, "no popups");
    assert.deepEqual(net.hits, [], "nothing reached the host");
    assert.deepEqual(run.errors, []);
  } finally {
    cdp?.close();
    await run.stop();
    net.close();
  }
});

test("story mode still loads URLs and forwards input", needsChromium, async () => {
  const server = createServer((request, response) => {
    response.setHeader("Content-Type", "text/html");
    response.end(`<!doctype html><body style="margin:0"><script>${LOG}</script>`);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const run = helper(`http://127.0.0.1:${server.address().port}/?wt=a&story=b`);
  let cdp;
  try {
    run.write({ size: { width: 300, height: 150 } });
    await until(() => run.frames > 0 || run.errors.length, "the first frame");
    assert.deepEqual(run.errors, []);
    cdp = await devtools(run);
    const page = (expression) => cdp.evaluate(expression, false);
    await until(() => page("innerWidth === 300"), "the viewport");
    click(run, 10, 20);
    press(run, "b", "b");
    await until(async () => (await page("log.keys")).length >= 1, "key events");
    assert.deepEqual(await page("log.mouse"), [[10, 20]]);
    assert.deepEqual(await page("log.keys"), ["KeyB:b"]);
    run.write({ size: { width: 200, height: 120 } });
    await until(() => page("innerWidth === 200 && innerHeight === 120"), "the resize");

    // Visual HTML is only accepted with --visual.
    run.write({ visual: "<p>x</p>" });
    await until(() => run.exited, "the helper to exit", 5000);
    assert.deepEqual(run.errors, ["Visual HTML must be one string sent before the size."]);
  } finally {
    cdp?.close();
    await run.stop();
    server.close();
  }
});
