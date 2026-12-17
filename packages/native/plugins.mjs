// Only talk to the fork's known RPC surfaces. In particular we never evaluate
// a plugin's client bundle or install/enable something on the remote machine.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  HIDDEN_ACTIONS,
  SECTION_TITLES,
  ago,
  initials,
  plainText,
  short,
  attentionCount,
  boardName,
  doing,
  gameDir,
  gameState,
  hubAsks,
  hubPane,
  inPlay,
  isAgent,
  needsResume,
  oneLine,
  openSlices,
  resumePane,
  sectionOf,
  sections,
  slicePane,
  waitsOn,
} from "../../scripts/spark/verify-board/client/model.ts";
import { reloadRetry } from "../../scripts/spark/verify-board/client/reload.ts";
import { installAdhoc } from "./adhoc.mjs";
import { desktopSettings } from "./desktop.mjs";
import { withBoardFiles } from "./history-files.mjs";

const BOARD = "verify-board",
  STATS = "machine-stats",
  LOOK = "omp-look";
const ids = [BOARD, STATS, LOOK];
const grants = join(
  process.env.XDG_CONFIG_HOME || join(homedir(), ".config"),
  "paseo-native",
  "allowed"
);
const retry = reloadRetry(0);
const errorText = (e) => (e instanceof Error ? e.message : String(e));
// A write that reached the transport but lost its response (connection
// dropped, or no answer in time) may already have run in verify.
const unknownOutcome = (e) =>
  e?.outcome === "unknown" || e?.code === "DAEMON_REQUEST_TIMEOUT";
const pct = (value) => (value == null ? "–" : `${Math.round(value * 100)}%`);
const mb = (bytes) =>
  bytes == null ? "–" : `${(bytes / 1048576).toFixed(1)} MB/s`;
const agent = (pane) => (isAgent(pane) ? pane : null);

const stateRank = { stalled: 0, needs: 1, working: 2, idle: 3 };

// Open cards by where they wait, one bucket each: an asking card counts as an
// ask, not as work, and a stopped one that needs Resume as blocked. Asks also
// count the orchestrator's and spawned agents'.
export function sliceCounts(board) {
  const counts = {
    working: 0,
    ready: 0,
    blocked: 0,
    asks:
      hubAsks(board).length +
      board.spawns.filter((spawn) => spawn.live?.ask).length,
  };
  for (const slice of openSlices(board)) {
    const section = sectionOf(slice);
    if (section === "attention") counts.blocked++;
    else if (section in counts) counts[section]++;
  }
  return counts;
}

// Adds one project's counts to the strip's total and returns the project's.
function addCounts(total, counts) {
  for (const key of Object.keys(total)) total[key] += counts[key];
  return counts;
}

// A Ready card's review, results first. Checks are bound to the submitted
// revision by verify; `again` marks one that also passed on the version the
// user sent back. Feedback and previous proof exist only after a send-back.
export function reviewOf(review) {
  if (!review) return undefined;
  const checks = review.checks.map(({ label, ok, again }) => ({
    label: oneLine(label, 160),
    ok,
    again,
  }));
  const again = checks.filter((check) => check.again).length;
  const failed = checks.filter((check) => !check.ok).length;
  const previous = review.previous;
  let result = null;
  if (failed) result = `${failed} of ${checks.length} checks failed`;
  else if (checks.length === 1) result = "Check passed";
  else if (checks.length) result = `All ${checks.length} checks passed`;
  if (result && again) result += ` · ${again} passed again`;
  return {
    result,
    ok: failed === 0,
    checks,
    feedback: plainText(review.feedback, 600) || null,
    feedbackAgo: ago(review.feedback_ago),
    unchanged: review.unchanged,
    previous: previous && {
      shots: previous.shots,
      videos: previous.videos,
      changes: firstPoint(previous.changes),
      test: firstPoint(previous.test),
    },
  };
}

function projectStrip(boards, focus, pinned) {
  const projects = [];
  const counts = { working: 0, ready: 0, blocked: 0, asks: 0 };
  let needs = 0;
  for (const board of boards) {
    const attention = attentionCount(board);
    needs += attention;
    if (board.repo !== focus && !pinned.has(board.repo) && !inPlay(board))
      continue;
    projects.push({
      repo: board.repo,
      name: boardName(board),
      hub: agent(hubPane(board)),
      status: gameState(board),
      attention,
      open: openSlices(board).length,
      counts: addCounts(counts, sliceCounts(board)),
    });
  }
  projects.sort(
    (a, b) =>
      stateRank[a.status] - stateRank[b.status] || a.name.localeCompare(b.name)
  );
  return { type: "plugin.sidebar", projects, needs, focus, counts };
}

function projectInfo(b) {
  const open = openSlices(b);
  return {
    name: boardName(b),
    initials: initials(boardName(b)),
    icon: b.icon,
    status: gameState(b),
    attention: attentionCount(b),
    open: open.length,
    counts: sliceCounts(b),
    activity: waitsOn(b) || doing(b) || open[0]?.title,
    merged: b.merged_total,
  };
}

function projectTitle(name) {
  return name
    .split(/[-_\s]+/)
    .map((word, i) => {
      if (/^(?:\d+[a-z]+|[a-z]+\d+|qu|ai)$/i.test(word))
        return word.toUpperCase();
      if (i && /^(?:a|an|of|the|and|to|in)$/i.test(word)) return word;
      return word.charAt(0).toUpperCase() + word.slice(1);
    })
    .join(" ");
}

function activity(live, question) {
  return plainText(
    question || live?.todo?.current || live?.intent || live?.said,
    320
  );
}

function firstPoint(value) {
  const entry = Array.isArray(value)
    ? value.find((line) => line.trim())
    : value;
  return plainText(entry?.trim().split("\n", 1)[0], 160);
}

function busyAgents(board) {
  const active = new Set();
  for (const worker of [
    board.hub,
    ...board.hub.sides,
    ...board.spawns,
    ...board.slices,
  ]) {
    if (worker.live?.busy)
      active.add(
        worker.live.pane || worker.pane || worker.owner_pane || worker
      );
  }
  return active.size;
}

// Only the focused project's active cards need a timeline.
function boardEvent({ boards, now }, focus) {
  if (focus == null) {
    const projects = boards.map((b) => ({
      repo: b.repo,
      ...projectInfo(b),
      title: projectTitle(boardName(b)),
      banner: b.banner,
      agents: busyAgents(b),
      idle: b.idle_s,
      lastActive: ago(b.idle_s),
    }));
    projects.sort(
      (a, b) =>
        b.attention - a.attention ||
        b.open - a.open ||
        a.name.localeCompare(b.name)
    );
    return { type: "plugin.board", focus, projects };
  }
  const b = boards.find((board) => board.repo === focus);
  if (!b) return { type: "plugin.board", focus, missing: true };
  const traces = {};
  function sliceTrace(slice) {
    if (["working", "checking"].includes(slice.status) && !slice.merged)
      return timeline(`slice:${slice.id}`, slice.trace);
  }
  function timeline(key, trace) {
    if (!trace || (!trace.calls.length && !trace.user.length)) return;
    traces[key] = {
      calls: trace.calls.map(({ at, d, kind, ok, think, tool, text }) => ({
        at,
        d,
        kind,
        ok,
        think,
        label: `${tool || kind} ${oneLine(text, 200)}`.trimEnd(),
      })),
      user: trace.user.map(({ at }) => at),
      ends: trace.ends,
    };
    return key;
  }
  const worker = (item, title, key) => ({
    trace: key && timeline(key, item.live?.trace),
    id: item.id,
    title,
    pane: item.pane || item.live?.pane,
    agent: agent(item.pane || item.live?.pane),
    busy: !!item.live?.busy,
    activity: activity(item.live, item.live?.ask?.text),
    elapsed:
      item.live?.busy && item.live.turn_s != null
        ? short(item.live.turn_s)
        : null,
    todo: item.live?.todo && {
      done: item.live.todo.done,
      total: item.live.todo.total,
    },
  });
  const groups = sections(b).map((group) => ({
    id: group.id,
    title: SECTION_TITLES[group.id],
    slices: group.slices.map((s) => ({
      id: s.id,
      actions: s.actions,
      title: s.title || s.id,
      status: s.landing?.state || s.status,
      worktree: s.worktree,
      pane: slicePane(s),
      agent: agent(slicePane(s)),
      branch: s.branch,
      stacked: s.stacked_on,
      merged: s.merged,
      ready: s.status === "ready",
      working: s.status === "working",
      checking: s.status === "checking",
      needsAttention: needsResume(s),
      resumePane: resumePane(s),
      trace: sliceTrace(s),
      ask: oneLine(
        s.ask?.text || s.ask?.body || s.live?.ask?.text || s.live?.ask?.body
      ),
      activity: ["working", "checking"].includes(s.status)
        ? activity(s.live)
        : undefined,
      updated: ago(s.updated_ago),
      todo:
        ["working", "checking"].includes(s.status) && s.live?.todo
          ? { done: s.live.todo.done, total: s.live.todo.total }
          : undefined,
      changes: s.status === "ready" ? firstPoint(s.changes) : undefined,
      test: s.status === "ready" ? firstPoint(s.test) : undefined,
      review: s.status === "ready" ? reviewOf(s.review) : undefined,
      // Evidence for a feedback send whose answer was lost (native reconcile).
      sentBack:
        s.status === "working" && s.feedback ? oneLine(s.feedback) : undefined,
      reason: oneLine(
        s.landing?.reason ||
          s.closed?.reason ||
          (["blocked", "failed"].includes(s.status) ? s.note : undefined)
      ),
      shots: s.shots,
      sheet: s.sheet,
      videos: s.videos,
      audio: s.audio,
      previews: s.previews,
      pick: s.pick,
      pr: s.landing?.url,
    })),
  }));
  return {
    type: "plugin.board",
    focus,
    now,
    traces,
    ...projectInfo(b),
    cwd: gameDir(b),
    groups,
    hub: worker({ ...b.hub, pane: hubPane(b) }, "Orchestrator"),
    sides: b.hub.sides.map((side, i) =>
      worker(
        side,
        `Side agent ${i + 1}`,
        `side:${side.pane || side.live?.pane || i}`
      )
    ),
    spawns: b.spawns.map((sp) =>
      worker(sp, sp.title || sp.id, `spawn:${sp.id}`)
    ),
    actions: b.actions.filter((a) => !HIDDEN_ACTIONS[a.id]),
    copies: b.copies,
    unreleased: b.unreleased,
  };
}

function statsEvent({ state: { sample: s, procs, error } }, detail) {
  const sample = s && {
    cpu: s.cpu,
    memUsed: s.memUsed,
    load: s.load,
    ncpu: s.ncpu,
    gpu: s.gpu,
    net: s.net,
  };
  if (!s) return { type: "plugin.stats", sample, error };
  const metrics = [
    ["CPU", pct(s.cpu), `${s.ncpu} cores`, s.cpu],
    [
      "Memory",
      pct(s.memUsed),
      `${((s.mem.total - s.mem.available) / 1048576).toFixed(1)} / ${(
        s.mem.total / 1048576
      ).toFixed(1)} GiB`,
      s.memUsed,
    ],
    [
      "Load",
      s.load[0]?.toFixed(2) ?? "–",
      `5m ${s.load[1] ?? "–"} · 15m ${s.load[2] ?? "–"}`,
      s.load[0] / s.ncpu,
    ],
  ];
  if (s.gpu)
    metrics.push([
      "GPU",
      pct(s.gpu.util),
      `${s.gpu.temp ?? "–"} °C · ${s.gpu.power ?? "–"} W`,
      s.gpu.util,
    ]);
  if (s.net) {
    const { iface, rx, tx, speed } = s.net;
    metrics.push(
      ["Download", mb(rx), iface, speed && rx / speed],
      ["Upload", mb(tx), iface, speed && tx / speed]
    );
  }
  const event = { type: "plugin.stats", sample, error, host: s.host, metrics };
  if (!detail) return event;
  return {
    ...event,
    cores: s.cores,
    cpu: procs?.groupsByCpu,
    memory: procs?.groupsByMem,
    count: procs?.count,
  };
}

// `onBoards` sees every board push, whether or not the board is on screen (desktop alerts).
export function install(emit, core, upload, onBoards) {
  let visible = false,
    page = "board",
    focus = null;
  let connection,
    catalog = [],
    usageTimer,
    usageRequest,
    discoveryTimer;
  const feeds = new Map();
  const hubRequests = new Map();
  let hub = { repo: null, agent: null };
  const allowed = (id) =>
    catalog.some((p) => p.id === id && p.allowed && p.status === "running");
  let agents = [];
  let latestBoard, lastStrip;
  const pinned = new Set();
  let warmed = new Set();
  const adhoc = installAdhoc(core, emit, query);
  const preferences = desktopSettings(core, emit);
  const needDetail = () => visible && page === "machine" && allowed(STATS);
  const report = (source, message) =>
    emit({ type: "plugin.error", source, message });

  // Retry queries across plugin reloads, not writes: after a lost response we
  // cannot tell if verify already started a job or approved a slice.
  async function query(id, method, input, signal) {
    for (let attempt = 0; ; attempt++) {
      signal.throwIfAborted();
      if (!allowed(id)) throw new Error(`Allow ${id} in Projects → Access`);
      try {
        const result = await core.invokePluginRpc(id, method, input);
        signal.throwIfAborted();
        return result;
      } catch (error) {
        if (!retry.retry(attempt, error)) throw error;
        await sleep(retry.retryDelay(attempt), undefined, { signal });
      }
    }
  }

  function dock(agent, error) {
    if (hub.agent === agent && hub.error === error) return;
    hub.agent = agent;
    hub.error = error;
    emit({ type: "plugin.hub", repo: hub.repo, agent, error });
  }

  // `hub-start` is verify hub --dock: locked, and returns the existing agent
  // if one is running. Unlike restart, it is safe to retry across plugin reloads.
  async function startHub(op = "hub-start") {
    const { repo } = hub;
    if (!visible || !repo || !allowed(BOARD) || hub.missing) return;
    if (hubRequests.has(repo))
      throw new Error("Orchestrator is already starting");
    const request = { target: hub, op };
    const { signal } = connection;
    hubRequests.set(repo, request);
    const current = () =>
      !signal.aborted &&
      allowed(BOARD) &&
      hub === request.target &&
      !hub.missing;
    dock(null);
    try {
      for (let attempt = 0; ; attempt++) {
        try {
          const result = await core.invokePluginRpc(BOARD, "board.act", {
            repo,
            action: { op },
          });
          if (!isAgent(result.pane))
            throw new Error("No Paseo orchestrator returned by verify");
          if (current() && !hub.agent) dock(result.pane);
          return;
        } catch (error) {
          if (op !== "hub-start" || !retry.retry(attempt, error)) throw error;
          await sleep(retry.retryDelay(attempt), undefined, { signal });
          if (!current() || hub.agent) return;
          if (!visible) {
            hub.pane = undefined; // Retry on the next visible snapshot, not while hidden.
            return;
          }
        }
      }
    } catch (error) {
      if (current() && !hub.agent) dock(null, errorText(error));
      if (op === "hub-restart") throw error;
    } finally {
      if (hubRequests.get(repo) === request) hubRequests.delete(repo);
    }
  }

  function observeHub(board) {
    hub.missing = !!board.missing;
    if (hub.missing) {
      hub.pane = undefined;
      return dock(null, "Project not found");
    }
    const request = hubRequests.get(hub.repo);
    if (request) request.target = hub; // Navigated away and back during the same request.
    const { pane, agent: live } = board.hub;
    const previous = hub.pane;
    hub.pane = pane ?? null;
    if (request?.op === "hub-restart") return;
    // The cached watch snapshot may predate the RPC. Once the feed has
    // acknowledged the docked ID, a transition to no pane means it stopped.
    if (live) {
      if (live !== previous || (!hub.agent && !request)) dock(live);
    } else if (pane) {
      dock(null, "Orchestrator is in a terminal. Restart it to use Paseo.");
    } else if (!request && previous !== null) {
      // A different ID means the restart response is ahead of this snapshot.
      if (!previous || !hub.agent || previous === hub.agent) void startHub();
    }
  }

  function stopFeed(method) {
    const feed = feeds.get(method);
    if (!feed) return;
    feeds.delete(method);
    clearTimeout(feed.timer);
    feed.controller.abort();
    void feed.subscription?.release().catch(() => {});
  }

  function watch(id, method, input, enabled, project) {
    const key = JSON.stringify([
      input,
      method === "board.watch" && visible && page === "board",
    ]);
    if (enabled && feeds.get(method)?.key === key) return;
    stopFeed(method);
    if (!enabled) return;
    const feed = { key, controller: new AbortController() };
    feeds.set(method, feed);
    const closed = (error) => {
      if (feeds.get(method) !== feed || feed.timer) return;
      const message = `${errorText(error || "Plugin stopped")} · Reconnecting…`;
      if (method === "desktop.watch")
        emit({ type: "plugin.preference-error", message });
      else report(id, message);
      feed.timer = setTimeout(() => {
        stopFeed(method);
        sync();
      }, 3000);
    };
    try {
      const sub = core.observePluginRpc(id, method, input, {
        signal: feed.controller.signal,
      });
      feed.subscription = sub;
      sub.subscribe({
        snapshot() {},
        update(message) {
          if (feeds.get(method) !== feed) return;
          if (message.type === "plugin.rpc.closed")
            return closed(message.payload.error);
          if (message.type !== "plugin.rpc.event") return;
          try {
            const event = project(message.payload.event);
            if (event) emit(event);
          } catch (error) {
            closed(error);
          }
        },
        error: closed,
      });
      sub.ready.catch(closed);
    } catch (error) {
      closed(error);
    }
  }

  async function usage() {
    const request = (usageRequest = new AbortController());
    try {
      const { providers } = await query(
        STATS,
        "usage.strip",
        {},
        request.signal
      );
      emit({ type: "plugin.usage", providers });
    } catch (error) {
      if (!request.signal.aborted) report("usage", errorText(error));
    } finally {
      if (usageRequest === request) usageTimer = setTimeout(usage, 15000);
    }
  }

  const focusedRepo = () => (visible && page === "board" ? focus : null);

  function publishStrip() {
    if (!latestBoard) return;
    const repo = focusedRepo();
    const strip = projectStrip(latestBoard.boards, repo, pinned);
    const key = JSON.stringify(strip);
    if (lastStrip === key) return;
    lastStrip = key;
    emit(strip);
    // Seed visible projects from the shared feed without extra subscriptions.
    const next = new Set(strip.projects.slice(0, 16).map((p) => p.repo));
    for (const id of next) {
      if (id === repo || warmed.has(id)) continue;
      const preview = boardEvent(latestBoard, id);
      preview.type = "plugin.boardPreview";
      emit(preview);
    }
    warmed = next;
  }

  function sync() {
    const detail = needDetail();
    adhoc.sync(allowed(BOARD), agents);
    const repo = focusedRepo();
    watch(BOARD, "board.watch", { focus: repo }, allowed(BOARD), (event) => {
      latestBoard = event;
      onBoards?.(event);
      publishStrip();
      if (visible && page === "board") {
        const board = boardEvent(event, repo);
        if (repo) observeHub(board);
        return board;
      }
    });
    if (!allowed(BOARD)) {
      latestBoard = undefined;
      pinned.clear();
      lastStrip = undefined;
      warmed.clear();
      hub.pane = undefined;
    }
    watch(BOARD, "desktop.watch", {}, allowed(BOARD), (settings) => {
      const repos = settings.pinned;
      if (repos.length !== pinned.size || repos.some((id) => !pinned.has(id))) {
        pinned.clear();
        for (const id of repos) pinned.add(id);
        publishStrip();
      }
      return preferences.apply(settings);
    });
    watch(STATS, "stats.watch", { detail }, allowed(STATS), (event) =>
      statsEvent(event, detail)
    );
    if (allowed(STATS) && !usageRequest) void usage();
    if (!allowed(STATS)) {
      emit({ type: "plugin.stats" });
      emit({ type: "plugin.usage", providers: [] });
      clearTimeout(usageTimer);
      usageRequest?.abort();
      usageRequest = null;
    }
  }

  function publish() {
    emit({ type: "plugin.catalog", plugins: catalog });
    sync();
  }

  async function discover() {
    const current = connection;
    if (!current) return;
    clearTimeout(discoveryTimer);
    try {
      const plugins = await core.listPlugins();
      if (current !== connection) return;
      const server = core.getLastServerInfoMessage()?.serverId;
      if (!server) throw new Error("Missing server identity");
      catalog = ids.map((id) => {
        const plugin = plugins.find((p) => p.id === id);
        if (!plugin) return { id, status: "not installed" };
        const { path, status, error, remote, npm } = plugin;
        const key = createHash("sha256")
          .update(JSON.stringify([server, id, path, remote, npm?.integrity]))
          .digest("hex");
        return {
          id,
          path,
          status,
          error,
          key,
          allowed: existsSync(join(grants, key)),
        };
      });
      publish();
    } catch (error) {
      if (current !== connection) return;
      report("catalog", errorText(error));
      discoveryTimer = setTimeout(discover, 5000);
    }
  }

  function disconnect() {
    clearTimeout(discoveryTimer);
    connection?.abort();
    connection = null;
    hubRequests.clear();
    catalog = [];
    // Offline, not revoked: the desktop keeps drafts and card state for reconnect.
    emit({ type: "plugin.catalog", plugins: catalog, offline: true });
    sync();
  }
  const unsubscribe = core.subscribeConnectionStatus(({ status }) => {
    if (status === "connected" && !connection) {
      connection = new AbortController();
      void discover();
    } else if (status !== "connected" && connection) disconnect();
  });

  async function handle(c) {
    if (c.type === "plugin.visible") {
      visible = c.visible;
      sync();
      return;
    }
    if (c.type === "plugin.page") {
      page = c.page;
      focus = page === "board" ? c.repo ?? null : null;
      if (focus !== hub.repo) hub = { repo: focus };
      sync();
      return;
    }
    if (c.type === "plugin.retryHub") {
      if (!visible || c.repo !== hub.repo || hubRequests.has(c.repo)) return;
      if (!hub.missing) return startHub();
      stopFeed("board.watch");
      sync();
      return;
    }
    if (c.type === "plugin.preferences") {
      if (!allowed(BOARD))
        return emit({
          type: "plugin.preference-error",
          message: "Allow Projects in plugin access to sync settings.",
        });
      return preferences.handle(c);
    }
    if (c.type === "plugin.refresh") return discover();
    if (c.type === "plugin.allow") {
      const plugin = catalog.find((p) => p.key && p.key === c.key);
      if (!plugin)
        return report(
          "catalog",
          "Plugin changed. Refresh Access and try again."
        );
      try {
        const marker = join(grants, plugin.key);
        if (c.allow) {
          mkdirSync(grants, { recursive: true, mode: 0o700 });
          writeFileSync(marker, "", { mode: 0o600 });
        } else rmSync(marker, { force: true });
        plugin.allowed = c.allow;
        publish();
      } catch (error) {
        report("catalog", errorText(error));
      }
      return;
    }
    const signal = connection?.signal;
    if (c.type === "plugin.look") {
      const { id, callId, command } = c;
      const result = {
        type: "plugin.look",
        id,
        callId,
        running: c.running === true,
      };
      if (c.running) result.command = command;
      try {
        if (!signal) throw new Error("Not connected");
        if (c.running) {
          const shell = await query(
            LOOK,
            "look.shell-view",
            { command },
            signal
          );
          if (allowed(LOOK)) emit({ ...result, shell });
          return;
        }
        const args = { agentId: id, callId };
        const get = (method, more) =>
          query(LOOK, method, { ...args, ...more }, signal);
        // Paseo can mark the call done just before OMP flushes the JSONL row.
        let toolCall, shell;
        for (let attempt = 0; attempt <= 15; attempt++) {
          [toolCall, shell] = await Promise.all([
            !toolCall || toolCall.pending
              ? get("look.tool-call", { lean: true })
              : toolCall,
            command && (!shell || shell.pending)
              ? get("look.shell-view", { command })
              : shell,
          ]);
          if (!allowed(LOOK)) return;
          const done = !(toolCall.pending || shell?.pending) || attempt === 15;
          if (attempt === 0 || done) emit({ ...result, toolCall, shell });
          if (done) break;
          await sleep(600, undefined, { signal });
        }
      } catch (error) {
        emit({ ...result, error: errorText(error) });
      }
      return;
    }
    if (c.type !== "plugin.rpc") return;
    const { method, input, token } = c;
    const id = method === "stats.refresh" ? STATS : BOARD;
    const result = { type: "plugin.result", token };
    let sent = false;
    try {
      if (!allowed(id) || !signal)
        throw new Error(`${id} unavailable. Check Projects → Access.`);
      let output;
      if (
        ["notes.read", "media.image", "media.audio", "doctor.report"].includes(
          method
        )
      ) {
        output = await query(id, method, input, signal);
      } else if (
        ["board.act", "stats.refresh", "notes.write"].includes(method)
      ) {
        const op = method === "board.act" && input.action.op;
        if (op === "hub-start" || op === "hub-restart") {
          if (!visible || input.repo !== hub.repo || hub.missing)
            throw new Error("Open this project to start its orchestrator");
          sent = true;
          await startHub(op);
          output = { message: "" };
        } else {
          // Only native composer commands supply local paths. Never derive
          // uploads from plugin responses, action payload text or references.
          if (
            ["spawn", "chat", "feedback", "pick-answer"].includes(op) &&
            input.action.files?.length
          ) {
            const files = await upload(input.action.files);
            signal.throwIfAborted();
            if (!allowed(id)) throw new Error("Project access was revoked.");
            input.action = withBoardFiles(input.action, files);
          }
          sent = true;
          output = await core.invokePluginRpc(id, method, input);
          if (op) {
            output = {
              agent: op === "spawn" ? agent(output.pane) : null,
              message: ["unreleased", "peek"].includes(op)
                ? ""
                : oneLine(output.message, 300),
            };
          }
        }
      } else throw new Error("Unknown native RPC");
      // A write's answer settles its card even if the connection dropped since.
      if (sent || (!signal.aborted && allowed(id))) emit({ ...result, output });
    } catch (error) {
      // Never retried here: the desktop reconciles it against the board.
      emit({
        ...result,
        error: errorText(error),
        ...(sent && unknownOutcome(error) ? { uncertain: true } : {}),
      });
    }
  }
  return {
    handle,
    async routeChat(input) {
      if (!connection || !allowed(BOARD))
        throw new Error("Allow Projects in plugin access or pick a model manually.");
      return query(BOARD, "omp.route-chat", input, connection.signal);
    },
    directory(list) {
      agents = list;
      adhoc.sync(allowed(BOARD), list);
    },
    close() {
      unsubscribe();
      disconnect();
      adhoc.close();
    },
  };
}
