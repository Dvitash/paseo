// Only talk to the fork's known RPC surfaces. In particular we never evaluate
// a plugin's client bundle or install/enable something on the remote machine.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  HIDDEN_ACTIONS,
  MODELS,
  THINKING,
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
  hubPane,
  inPlay,
  isAgent,
  oneLine,
  openSlices,
  sections,
  slicePane,
  waitsOn,
} from "../../scripts/spark/verify-board/client/model.ts";
import { reloadRetry } from "../../scripts/spark/verify-board/client/reload.ts";
import { installAdhoc } from "./adhoc.mjs";
import { desktopSettings } from "./desktop.mjs";

const BOARD = "verify-board",
  STATS = "machine-stats",
  LOOK = "omp-look";
const ids = [BOARD, STATS, LOOK];
const grants = join(
  process.env.XDG_CONFIG_HOME || join(homedir(), ".config"),
  "paseo-native",
  "allowed",
);
const retry = reloadRetry(0);
const errorText = (e) => (e instanceof Error ? e.message : String(e));
const pct = (value) => (value == null ? "–" : `${Math.round(value * 100)}%`);
const mb = (bytes) => (bytes == null ? "–" : `${(bytes / 1048576).toFixed(1)} MB/s`);
const agent = (pane) => (isAgent(pane) ? pane : null);

const stateRank = { stalled: 0, needs: 1, working: 2, idle: 3 };

function projectStrip(boards, focus) {
  const projects = [];
  let needs = 0;
  for (const board of boards) {
    const attention = attentionCount(board);
    needs += attention;
    if (board.repo !== focus && !inPlay(board)) continue;
    projects.push({
      repo: board.repo,
      name: boardName(board),
      hub: hubPane(board),
      status: gameState(board),
      attention,
      open: openSlices(board).length,
    });
  }
  projects.sort(
    (a, b) => stateRank[a.status] - stateRank[b.status] || a.name.localeCompare(b.name),
  );
  return { type: "plugin.sidebar", projects, needs, focus };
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
    activity: waitsOn(b) || doing(b) || open[0]?.title,
    merged: b.merged_total,
  };
}

function projectTitle(name) {
  return name
    .split(/[-_\s]+/)
    .map((word, i) => {
      if (/^(?:\d+[a-z]+|[a-z]+\d+|qu|ai)$/i.test(word)) return word.toUpperCase();
      if (i && /^(?:a|an|of|the|and|to|in)$/i.test(word)) return word;
      return word.charAt(0).toUpperCase() + word.slice(1);
    })
    .join(" ");
}

function busyAgents(board) {
  const active = new Set();
  for (const worker of [board.hub, ...board.hub.sides, ...board.spawns, ...board.slices]) {
    if (worker.live?.busy)
      active.add(worker.live.pane || worker.pane || worker.owner_pane || worker);
  }
  return active.size;
}

// Only send the list or the selected project's display data, never the tool traces.
function boardEvent({ boards }, focus) {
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
      (a, b) => b.attention - a.attention || b.open - a.open || a.name.localeCompare(b.name),
    );
    return { type: "plugin.board", focus, projects };
  }
  const b = boards.find((board) => board.repo === focus);
  if (!b) return { type: "plugin.board", focus, missing: true };
  const worker = (item, title) => ({
    id: item.id,
    title,
    pane: item.pane || item.live?.pane,
    agent: agent(item.pane || item.live?.pane),
    busy: !!item.live?.busy,
    activity: plainText(
      item.live?.ask?.text || item.live?.todo?.current || item.live?.intent || item.live?.said,
      320,
    ),
    elapsed: item.live?.busy && item.live.turn_s != null ? short(item.live.turn_s) : null,
    todo: item.live?.todo && { done: item.live.todo.done, total: item.live.todo.total },
  });
  const groups = sections(b).map((group) => ({
    id: group.id,
    title: SECTION_TITLES[group.id],
    slices: group.slices.map((s) => ({
      id: s.id,
      title: s.title || s.id,
      status: s.landing?.state || s.status,
      worktree: s.worktree,
      pane: slicePane(s),
      agent: agent(slicePane(s)),
      branch: s.branch,
      diff: s.diff,
      stacked: s.stacked_on,
      merged: s.merged,
      ready: s.status === "ready",
      working: s.status === "working",
      ask: s.ask?.body || s.ask?.text || s.live?.ask?.body || s.live?.ask?.text,
      activity: plainText(s.live?.todo?.current || s.live?.intent || s.live?.said, 320),
      updated: ago(s.updated_ago),
      todo: s.live?.todo,
      where: s.where,
      changes: s.changes,
      checks: s.checks,
      tests: typeof s.test === "string" ? [s.test] : s.test,
      note: s.note,
      feedback: s.feedback,
      reason: s.landing?.reason || s.closed?.reason,
      shots: s.shots,
      sheet: s.sheet,
      videos: s.videos,
      previews: s.previews,
      pick: s.pick,
      pr: s.landing?.url,
    })),
  }));
  return {
    type: "plugin.board",
    focus,
    ...projectInfo(b),
    cwd: gameDir(b),
    groups,
    hub: worker({ ...b.hub, pane: hubPane(b) }, "Orchestrator"),
    sides: b.hub.sides.map((side, i) => worker(side, `Side agent ${i + 1}`)),
    spawns: b.spawns.map((sp) => worker(sp, sp.title || sp.id)),
    actions: b.actions.filter((a) => !HIDDEN_ACTIONS[a.id]),
    copies: b.copies,
    unreleased: b.unreleased,
    models: MODELS,
    thinking: THINKING,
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
  if (!detail || !s) return { type: "plugin.stats", sample, error };
  const metrics = [
    ["CPU", pct(s.cpu), `${s.ncpu} cores`, s.cpu],
    [
      "Memory",
      pct(s.memUsed),
      `${((s.mem.total - s.mem.available) / 1048576).toFixed(1)} / ${(s.mem.total / 1048576).toFixed(1)} GiB`,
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
      ["Upload", mb(tx), iface, speed && tx / speed],
    );
  }
  return {
    type: "plugin.stats",
    sample,
    error,
    host: s.host,
    metrics,
    cores: s.cores,
    cpu: procs?.groupsByCpu,
    memory: procs?.groupsByMem,
    count: procs?.count,
  };
}

export function install(_client, emit, core) {
  let visible = false,
    page = "board",
    focus = null;
  let connection,
    catalog = [],
    usageTimer,
    usageRequest,
    discoveryTimer;
  const feeds = new Map();
  const allowed = (id) => catalog.some((p) => p.id === id && p.allowed && p.status === "running");
  let agents = [];
  let lastStrip;
  const adhoc = installAdhoc(core, emit, query);
  const preferences = desktopSettings(core, emit);
  const needDetail = () => visible && page === "machine" && allowed(STATS);
  const report = (source, message) => emit({ type: "plugin.error", source, message });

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

  function stopFeed(method) {
    const feed = feeds.get(method);
    if (!feed) return;
    feeds.delete(method);
    clearTimeout(feed.timer);
    feed.controller.abort();
    void feed.subscription?.release().catch(() => {});
  }

  function watch(id, method, input, enabled, project) {
    const key = JSON.stringify([input, method === "board.watch" && visible && page === "board"]);
    if (enabled && feeds.get(method)?.key === key) return;
    stopFeed(method);
    if (!enabled) return;
    const feed = { key, controller: new AbortController() };
    feeds.set(method, feed);
    const closed = (error) => {
      if (feeds.get(method) !== feed || feed.timer) return;
      const message = `${errorText(error || "Plugin stopped")} · Reconnecting…`;
      if (method === "desktop.watch") emit({ type: "plugin.preference-error", message });
      else report(id, message);
      feed.timer = setTimeout(() => {
        stopFeed(method);
        sync();
      }, 3000);
    };
    try {
      const sub = core.observePluginRpc(id, method, input, { signal: feed.controller.signal });
      feed.subscription = sub;
      sub.subscribe({
        snapshot() {},
        update(message) {
          if (feeds.get(method) !== feed) return;
          if (message.type === "plugin.rpc.closed") return closed(message.payload.error);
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
      const { providers } = await query(STATS, "usage.strip", {}, request.signal);
      emit({ type: "plugin.usage", providers });
    } catch (error) {
      if (!request.signal.aborted) report("usage", errorText(error));
    } finally {
      if (usageRequest === request) usageTimer = setTimeout(usage, 15000);
    }
  }

  function sync() {
    const detail = needDetail();
    adhoc.sync(allowed(BOARD), agents);
    const repo = visible && page === "board" ? focus : null;
    watch(BOARD, "board.watch", { focus: repo }, allowed(BOARD), (event) => {
      const strip = projectStrip(event.boards, repo);
      const key = JSON.stringify(strip);
      if (lastStrip !== key) {
        lastStrip = key;
        emit(strip);
      }
      if (visible && page === "board") return boardEvent(event, repo);
    });
    if (!allowed(BOARD)) lastStrip = undefined;
    watch(BOARD, "desktop.watch", {}, allowed(BOARD), preferences.apply);
    watch(STATS, "stats.watch", { detail }, allowed(STATS), (event) => statsEvent(event, detail));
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
        return { id, path, status, error, key, allowed: existsSync(join(grants, key)) };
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
    catalog = [];
    publish();
  }
  const unsubscribe = core.subscribeConnectionStatus(({ status }) => {
    if (status === "connected" && !connection) {
      connection = new AbortController();
      void discover();
    } else if (status !== "connected" && connection) disconnect();
  });

  async function handle(c) {
    if (c.type.startsWith("adhoc.")) {
      if (!allowed(BOARD)) throw new Error("Allow Projects in plugin access first.");
      return adhoc.handle(c);
    }
    if (c.type === "plugin.visible") {
      visible = c.visible;
      sync();
      return;
    }
    if (c.type === "plugin.page") {
      page = c.page;
      focus = c.repo ?? null;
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
      if (!plugin) return report("catalog", "Plugin changed. Refresh Access and try again.");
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
      const result = { type: "plugin.look", id, callId, running: c.running === true };
      if (c.running) result.command = command;
      try {
        if (!signal) throw new Error("Not connected");
        if (c.running) {
          const shell = await query(LOOK, "look.shell-view", { command }, signal);
          if (allowed(LOOK)) emit({ ...result, shell });
          return;
        }
        const args = { agentId: id, callId };
        const get = (method, more) => query(LOOK, method, { ...args, ...more }, signal);
        // Paseo can mark the call done just before OMP flushes the JSONL row.
        let toolCall, shell;
        for (let attempt = 0; attempt <= 15; attempt++) {
          [toolCall, shell] = await Promise.all([
            !toolCall || toolCall.pending ? get("look.tool-call", { lean: true }) : toolCall,
            command && (!shell || shell.pending) ? get("look.shell-view", { command }) : shell,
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
    try {
      if (!allowed(id) || !signal) throw new Error(`${id} unavailable. Check Projects → Access.`);
      let output;
      if (
        ["notes.read", "slice.history", "diff.meta", "diff.patch", "media.image"].includes(method)
      ) {
        output = await query(id, method, input, signal);
      } else if (["board.act", "stats.refresh", "notes.write"].includes(method)) {
        output = await core.invokePluginRpc(id, method, input);
        if (method === "board.act") {
          const op = input.action.op;
          output = {
            agent: ["spawn", "hub-start", "hub-restart"].includes(op) ? agent(output.pane) : null,
            message: ["unreleased", "peek"].includes(op) ? "" : oneLine(output.message, 300),
          };
        }
      } else throw new Error("Unknown native RPC");
      if (!signal.aborted && allowed(id)) emit({ ...result, output });
    } catch (error) {
      emit({ ...result, error: errorText(error) });
    }
  }
  return {
    handle,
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
