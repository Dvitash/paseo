import { createHash, randomUUID } from "node:crypto";
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { readFile, stat } from "node:fs/promises";
import { basename } from "node:path";
import { createInterface } from "node:readline";
import { debuglog } from "node:util";
import { createPaseoApi } from "@getpaseo/client";
import { DaemonClient } from "@getpaseo/client/internal/daemon-client";
import { PARENT_AGENT_ID_LABEL } from "@getpaseo/protocol/agent-labels";
import { createNodeDeflateRawCodec } from "@getpaseo/protocol/node-frame-codec";
import { getMimeTypeFromPath } from "../app/src/attachments/file-types.ts";
import {
  FILE_UPLOAD_MAX_BYTES,
  IMAGE_UPLOAD_MAX_BYTES,
} from "../app/src/attachments/upload-limit.ts";
import { AgentTimeline, subagentActivity } from "./agent-timeline.mjs";
import { agentAlerts, boardAlerts, createAlerts } from "./alerts.mjs";
import { installHistoryFiles, queuePreview, withHistoryFiles } from "./history-files.mjs";
import { accessPatch, launchAccess } from "./access.mjs";
import { featuresFromControls } from "../protocol/src/option-controls.ts";
import { installVoice } from "./voice.mjs";
import { handleExplorer } from "./explorer.mjs";
import { handleSchedules } from "./schedules.mjs";
import { install as installTerminal } from "./terminal.mjs";
import { install as installPlugins } from "./plugins.mjs";
import { ForceGate, SteerBands, SteerSends, pendingSteers } from "./steers.mjs";

// stdout is the native client's JSON-lines transport. SDK logs go to stderr.
const trace = debuglog("paseo-native");
const core = new DaemonClient({
  url: process.env.PASEO_URL || "ws://127.0.0.1:6767/ws",
  password: process.env.PASEO_PASSWORD,
  clientId: `paseo-native-${randomUUID()}`,
  clientType: "cli",
  frameCodecs: [createNodeDeflateRawCodec()],
  reconnect: { enabled: true },
  logger: { debug: trace, info: trace, warn: console.warn, error: console.error },
});
const client = createPaseoApi(core);
let closing = false;
const historyFiles = installHistoryFiles(core, emit);

function emit(event) {
  if (!closing) process.stdout.write(`${JSON.stringify(event)}\n`);
}

function error(cause, command) {
  const message = cause instanceof Error ? cause.message : String(cause);
  emit({ type: "error", id: command?.id, command: command?.type, message });
}

// Persist references, never conversation content, auth, prompts or local attachment paths.
let layoutPath;
let layout;
const shells = new Map();
function restoreLayout() {
  const server = core.getLastServerInfoMessage()?.serverId;
  if (!server || layoutPath) return;
  const base = process.env.XDG_STATE_HOME || join(homedir(), ".local", "state");
  const dir = join(base, "paseo-native");
  const file = join(dir, createHash("sha256").update(server).digest("hex") + ".json");
  try {
    mkdirSync(dir, { recursive: true, mode: 0o700 });
    layoutPath = file;
    if (layout) return saveLayout();
    const saved = JSON.parse(readFileSync(file, "utf8"));
    for (const tab of saved.tabs) if (tab.id.startsWith("pty:")) shells.set(tab.id, tab);
    publishDirectory();
    emit({ ...saved, type: "layout" });
  } catch (cause) {
    if (cause.code !== "ENOENT") error(cause);
  }
}
function saveLayout() {
  if (!layout || !layoutPath) return;
  const tab = (id) => shells.get(id) ?? (id.startsWith("local:") ? null : { id });
  const tabs = layout.tabs.map(tab).filter(Boolean);
  const visible = layout.visible
    .map(tab)
    .filter(Boolean)
    .map((t) => t.id);
  const state = {
    tabs,
    visible,
    active: layout.active && tab(layout.active)?.id,
    forks: layout.forks,
    display: layout.display,
  };
  const temp = `${layoutPath}.${process.pid}.tmp`;
  try {
    writeFileSync(temp, JSON.stringify(state), { mode: 0o600 });
    renameSync(temp, layoutPath);
  } catch (cause) {
    error(cause);
  }
}
const terminal = installTerminal(
  client,
  (event) => {
    if (event.type === "terminal.bound") {
      shells.set(event.id, { id: `pty:${event.terminalId}`, cwd: event.cwd });
      saveLayout();
    }
    emit(event);
  },
  core,
  openWorkspace,
);
// A click on a desktop alert opens its chat or card in this running window.
const alerts = createAlerts({
  onOpen: (open) => emit({ type: "alert.open", ...open }),
  stateDir: join(process.env.XDG_STATE_HOME || join(homedir(), ".local", "state"), "paseo-native"),
});
const cardAlerts = boardAlerts();
const plugins = installPlugins(emit, core, upload, (boards) => {
  for (const alert of cardAlerts(boards)) alerts.deliver(alert);
});
let voiceId;
const voice = installVoice(core, (event) => {
  if (event.state === "idle" && voiceId === event.id) voiceId = undefined;
  emit(event);
});
const chats = new Map();
const configurations = new Map();
const agents = new Map();
const workspaces = new Map();
let workspacesReady = false;
const projects = new Map();
let cwd;
let directoryTimer;
let directorySource;
let agentsReady = false;
let trackFeed;

async function openWorkspace(path) {
  // Only reuse an unambiguous public directory. Let the host resolve aliases,
  // multiple workspaces at the same path, and cold or reconnecting directories.
  if (workspacesReady) {
    let match;
    for (const workspace of workspaces.values()) {
      if (workspace.background || workspace.workspaceDirectory !== path) continue;
      if (match || workspace.archivingAt) {
        match = undefined;
        break;
      }
      match = workspace;
    }
    if (match) return match;
  }
  const { workspace, error } = await core.openProject(path);
  if (error || !workspace?.workspaceDirectory) throw new Error(error ?? `Could not open ${path}`);
  return workspace;
}

function publishDirectory() {
  clearTimeout(directoryTimer);
  directoryTimer = null;
  const byPath = new Map();
  const info = core.getLastServerInfoMessage();
  function addProject(path, name, project) {
    if (!path || byPath.has(path)) return;
    const projectViewKey =
      project.projectKey ?? JSON.stringify([info?.serverId, project.projectId]);
    byPath.set(path, { cwd: path, name, projectViewKey });
  }
  for (const project of workspaces.values()) {
    addProject(
      project.workspaceDirectory,
      project.projectCustomName || project.projectDisplayName,
      project,
    );
  }
  for (const project of projects.values()) {
    addProject(project.projectRootPath, project.projectDisplayName, project);
  }
  const list = [...agents.values()].sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  for (const agent of list) {
    if (!agent.verify && !byPath.has(agent.cwd))
      byPath.set(agent.cwd, {
        cwd: agent.cwd,
        name: basename(agent.cwd) || agent.cwd,
        projectViewKey: agent.cwd,
      });
  }
  emit({
    type: "directory",
    ready: agentsReady && workspacesReady,
    cwd,
    agents: list.map((agent) => {
      const workspace = workspaces.get(agent.workspaceId);
      if (!workspace || agent.parentId) return agent;
      return { ...agent, workspaceTitle: workspace.name, workspaceStatus: workspace.status };
    }),
    hostname: info?.hostname,
    workspaces: [...byPath.values()],
  });
  plugins.directory(list);
}

function scheduleDirectory() {
  directoryTimer ??= setTimeout(publishDirectory, 50);
}

function agentSummary(agent) {
  const features = agent.controls ? featuresFromControls(agent) : (agent.features ?? []);
  return {
    id: agent.id,
    title: agent.title || `${agent.provider} · ${agent.id.slice(0, 8)}`,
    rawTitle: agent.title,
    createdAt: agent.createdAt,
    verify: agent.labels?.verify === "1",
    attentionReason: agent.attentionReason,
    backgroundWork: agent.backgroundWork,
    workspaceId: agent.workspaceId,
    features: features.filter((feature) => feature.id !== "auto_accept"),
    rewind: agent.capabilities?.supportsRewindConversation === true,
    contextUsed: agent.lastUsage?.contextWindowUsedTokens,
    contextMax: agent.lastUsage?.contextWindowMaxTokens,
    cwd: agent.cwd,
    status: agent.pendingPermissions?.length ? "waiting" : agent.status,
    attention: agent.requiresAttention === true,
    access: accessPatch(agent, features),
    updatedMs: Date.parse(agent.updatedAt),
    provider: agent.provider,
    model: agent.model ?? agent.runtimeInfo?.model,
    thinking: agent.thinkingOptionId ?? agent.effectiveThinkingOptionId,
    // OMP reports a startup effort before it has a prompt to assess.
    autoThinking: agent.lastUserMessageAt ? agent.runtimeInfo?.extra?.autoThinkingLevel : undefined,
    parentId: agent.parentAgentId ?? agent.labels?.[PARENT_AGENT_ID_LABEL],
    predictions: agent.composerPredictions,
    // omp's two-step Enter: steer a running turn, then force the waiting steers.
    steer:
      core.getLastServerInfoMessage()?.features?.forcedSteer === true &&
      agent.capabilities?.supportsForcedSteer === true,
    steers: pendingSteers(agent),
    updatedAt: agent.updatedAt,
  };
}

const steerBands = new SteerBands(emit, (id) => chats.has(id));
const steerSends = new SteerSends();
const forceGate = new ForceGate(steerSends);

function setAgent(agent) {
  if (agent.archivedAt || agent.internal || agent.background) agents.delete(agent.id);
  else agents.set(agent.id, agentSummary(agent));
  steerBands.publish(agent.id, agents.get(agent.id)?.steers ?? []);
  chats.get(agent.id)?.setPermissions(agent.pendingPermissions);
}

function agentUpdate(update, track) {
  const id = update.kind === "remove" ? update.agentId : update.agent.id;
  if (update.kind === "remove") {
    agents.delete(id);
    steerBands.publish(id, []);
  } else setAgent(update.agent);
  // Observe every push, even when a whole turn fits inside the UI's 50 ms batch.
  track(id, agents.get(id), { permissions: update.agent?.pendingPermissions ?? [] });
}

function workspaceUpdate(update) {
  if (update.kind === "remove") {
    workspaces.delete(update.id);
    if (update.removedProjectId) projects.delete(update.removedProjectId);
    if (update.emptyProject) projects.set(update.emptyProject.projectId, update.emptyProject);
  } else {
    const workspace = update.workspace;
    projects.delete(workspace.projectId);
    workspaces.set(workspace.id, workspace);
  }
}

// Subscribe on page one. Apply pushes received while paging *after* the
// snapshot, so neither later pages nor reconnects resurrect removed entries.
async function watchDirectory(signal, kind) {
  const isAgents = kind === "agent_update";
  const query = {
    ...(isAgents ? { scope: "active" } : {}),
    // Verify's hubs and slices live in background workspaces, not in the
    // Workspaces sidebar. Their agent snapshots still drive open chats.
    ...(isAgents && core.supportsBackgroundWorkspaces() ? { includeBackground: true } : {}),
    sort: [{ key: isAgents ? "updated_at" : "activity_at", direction: "desc" }],
    page: { limit: 200 },
  };
  const subscription = isAgents
    ? core.observeAgents({ ...query, signal })
    : core.observeWorkspaces({ ...query, signal });
  const alertsFor = isAgents ? agentAlerts() : null;
  const track = (id, agent, options) => {
    for (const alert of alertsFor(id, agent, options)) alerts.deliver(alert);
  };
  const update = isAgents ? (delta) => agentUpdate(delta, track) : workspaceUpdate;
  let queued = [];
  subscription.subscribe({
    snapshot() {},
    update(message) {
      if (signal.aborted || message.type !== kind) return;
      if (queued) queued.push(message.payload);
      else {
        update(message.payload);
        scheduleDirectory();
      }
    },
  });
  try {
    let page = await subscription.ready;
    const entries = [...page.entries];
    const emptyProjects = page.emptyProjects;
    while (!signal.aborted && page.pageInfo.hasMore && page.pageInfo.nextCursor) {
      const next = { ...query, page: { limit: 200, cursor: page.pageInfo.nextCursor } };
      page = await (isAgents ? core.fetchAgents(next) : core.fetchWorkspaces(next));
      entries.push(...page.entries);
    }
    if (signal.aborted) return;
    if (isAgents) {
      agents.clear();
      for (const { agent } of entries) {
        setAgent(agent);
        track(agent.id, agents.get(agent.id), {
          snapshot: true,
          permissions: agent.pendingPermissions ?? [],
        });
      }
      steerBands.retain((id) => agents.has(id));
      agentsReady = true;
      restoreLayout();
    } else {
      workspaces.clear();
      projects.clear();
      for (const workspace of entries) workspaces.set(workspace.id, workspace);
      for (const project of emptyProjects) projects.set(project.projectId, project);
      workspacesReady = true;
    }
  } finally {
    if (!signal.aborted) {
      for (const delta of queued) update(delta);
      if (isAgents && agentsReady) trackFeed?.hydrate();
      scheduleDirectory();
    }
    queued = null;
  }
}

const providerModes = new Map();
function publishModels({ entries }) {
  providerModes.clear();
  const providers = [];
  for (const entry of entries) {
    if (!entry.enabled || entry.status === "unavailable" || entry.status === "error") continue;
    const selectable = entry.models?.filter((model) => model.isSelectable !== false) ?? [];
    providerModes.set(entry.provider, entry.modes);
    providers.push({
      id: entry.provider,
      defaultModel: selectable.find((model) => model.isDefault)?.id,
      models: selectable.map((model) => ({
        id: model.id,
        name: model.label,
        defaultThinking: model.defaultThinkingOptionId,
        thinking: model.thinkingOptions?.map((option) => option.id) ?? [],
      })),
    });
  }
  emit({
    type: "models",
    providers,
    switching: core.getLastServerInfoMessage()?.features?.providerSwitching === true,
  });
}

async function watchModels(signal) {
  const subscription = core.observeEvents(["providers_snapshot_update"], { signal });
  let pending = new Map();
  subscription.subscribe({
    snapshot() {},
    update({ type, payload }) {
      if (type !== "providers_snapshot_update") return;
      if (pending) pending.set(payload.cwd, payload);
      else if (payload.cwd === cwd) publishModels(payload);
    },
  });
  try {
    await subscription.ready;
    if (signal.aborted) return;
    // This asks the daemon (not the client computer) to expand its home path.
    const snapshot = await client.providers.snapshot({ cwd: "~" });
    if (signal.aborted) return;
    cwd = snapshot.cwd;
    const latest = pending.get(cwd);
    publishModels(latest && latest.generatedAt > snapshot.generatedAt ? latest : snapshot);
    scheduleDirectory();
  } finally {
    pending = null;
  }
}

// The task feeds are host-wide, not part of the parent's chat timeline. Subscribe once,
// then hydrate only visible parents. In particular, an OMP task card describes just
// its first child; provider descriptors carry every child and its actual lifecycle.
async function watchTracks(signal) {
  const features = core.getLastServerInfoMessage()?.features;
  const events = [];
  if (features?.providerSubagents) events.push("agent.provider_subagents.update");
  if (features?.agentBackgroundWork) events.push("agent.background_work.update");
  if (!events.length && !features?.agentMessageQueue) return;
  const parents = new Map();
  const subscription = events.length ? core.observeEvents(events, { signal }) : null;

  // Unlike the task feeds, a queue subscription belongs to one visible agent.
  function watchQueue(id, current) {
    const store = core.agentQueue(id);
    const busy = new Map();
    function publishQueue() {
      if (!current()) return;
      const { status, data, error: cause } = store.getSnapshot();
      if (status === "error") return error(cause, { type: "queue", id });
      if (status !== "ready") return;
      emit({
        type: "queue",
        id,
        held: data.meta.held,
        items: data.items.map((item) => {
          const { sender } = item;
          const text = sender.kind === "change_request_update" ? sender.url : queuePreview(item);
          return {
            id: item.id,
            state: busy.get(item.id) ?? item.state,
            text: text
              .match(/^.{0,320}/su)[0]
              .replace(/\s+/g, " ")
              .trim(),
            attachments: item.attachments?.length,
            provider: item.providerSwitch?.provider,
            sender: sender.title || sender.agentId,
          };
        }),
      });
    }
    const unsubscribe = store.subscribe(publishQueue);
    publishQueue();
    return {
      unsubscribe,
      async run({ type, messageId }) {
        if (busy.has(messageId)) return;
        const withdraw = type === "queue.withdraw";
        busy.set(messageId, withdraw ? "withdrawing" : "promoting");
        publishQueue();
        try {
          const result = withdraw
            ? await core.withdrawAgentQueueItem(id, messageId)
            : await core.promoteAgentQueueItem(id, messageId, "steer");
          if (result.reason === "already_dispatching")
            throw new Error("Already sending this message");
          if (result.reason === "not_found") throw new Error("This message has left the queue");
        } finally {
          busy.delete(messageId);
          publishQueue();
        }
      },
    };
  }

  function publish(id, state) {
    emit({ type: "subagents", id, items: [...state.children.values()] });
  }

  function background(id, items) {
    emit({
      type: "background",
      id,
      items: items.map(({ id, kind, description, command, startedAt }) => ({
        id,
        kind,
        description,
        command,
        startedAt,
      })),
    });
  }

  // Host support doesn't imply an inventory for every agent. Wait for this
  // connection's directory, and only list work the agent actually advertises.
  function hydrate(id, state) {
    if (!features.agentBackgroundWork || !agentsReady || state.hasBackground) return;
    if (!agents.get(id)?.backgroundWork?.count) return background(id, []);
    const current = () => !signal.aborted && parents.get(id) === state && !state.hasBackground;
    core
      .listAgentBackgroundWork(id)
      .then((items) => {
        if (current()) background(id, items);
      })
      .catch((cause) => {
        if (current()) error(cause, { id, type: "background" });
      });
  }

  function open(id) {
    const state = { children: new Map(), pending: new Set(), hasBackground: false };
    parents.set(id, state);
    const current = () => !signal.aborted && parents.get(id) === state;
    if (features.agentMessageQueue) state.queue = watchQueue(id, current);
    if (features.providerSubagents) {
      core
        .listProviderSubagents(id)
        .then(({ subagents }) => {
          if (!current()) return;
          // A push racing this list (including a removal) wins for that child.
          for (const child of subagents) {
            if (!state.pending.has(child.id)) state.children.set(child.id, child);
          }
          state.pending = null;
          publish(id, state);
        })
        .catch((cause) => {
          if (!current()) return;
          state.pending = null;
          error(cause, { id, type: "subagents" });
        });
    }
    hydrate(id, state);
  }

  subscription?.subscribe({
    snapshot() {},
    update({ type, payload }) {
      if (signal.aborted) return;
      if (type === "agent.background_work.update") {
        const state = parents.get(payload.agentId);
        if (state) {
          state.hasBackground = true;
          background(payload.agentId, payload.items);
        }
        return;
      }
      if (type !== "agent.provider_subagents.update" || payload.kind === "timeline") return;
      const next = payload.subagent;
      const id = next?.parentAgentId ?? payload.parentAgentId;
      const state = parents.get(id);
      if (!state) return;
      const key = next?.id ?? payload.subagentId;
      state.pending?.add(key);
      if (next) {
        const old = state.children.get(key);
        state.children.set(key, next);
        // OMP sends progress upserts even when only the timestamp changed.
        if (
          old &&
          old.status === next.status &&
          old.title === next.title &&
          old.description === next.description &&
          old.subtitle === next.subtitle &&
          old.parentSubagentId === next.parentSubagentId
        )
          return;
      } else {
        state.children.delete(key);
      }
      publish(id, state);
    },
  });
  await subscription?.ready;
  if (signal.aborted) return;
  function close(id) {
    parents.get(id)?.queue?.unsubscribe();
    parents.delete(id);
  }
  signal.addEventListener(
    "abort",
    () => {
      for (const id of parents.keys()) close(id);
    },
    { once: true },
  );
  trackFeed = {
    open,
    close,
    hydrate() {
      for (const [id, state] of parents) hydrate(id, state);
    },
    queue: (id) => parents.get(id)?.queue,
  };
  for (const id of chats.keys()) open(id);
}

function refreshDirectory() {
  directorySource?.abort();
  agentsReady = false;
  workspacesReady = false;
  trackFeed = null;
  directorySource = new AbortController();
  const { signal } = directorySource;
  for (const job of [
    watchDirectory(signal, "agent_update"),
    watchDirectory(signal, "workspace_update"),
    watchModels(signal),
    watchTracks(signal),
  ]) {
    job.catch((cause) => {
      if (!signal.aborted) error(cause, { type: "refresh" });
    });
  }
}

async function upload(files) {
  if (!files?.length) return undefined;
  const attachments = [];
  // The SDK streams a binary upload from one buffer. Drain one file before
  // reading another, and never send a partial message on an upload failure.
  for (const path of files) {
    const fileName = basename(path);
    const mimeType = getMimeTypeFromPath(fileName);
    const image = mimeType.startsWith("image/");
    const info = await stat(path);
    if (!info.isFile()) throw new Error(`${fileName} is not a regular file`);
    if (info.size > (image ? IMAGE_UPLOAD_MAX_BYTES : FILE_UPLOAD_MAX_BYTES)) {
      throw new Error(`${fileName} exceeds the ${image ? "50 MB image" : "1 GB file"} limit`);
    }
    const result = await core.uploadFile({
      fileName,
      mimeType,
      bytes: await readFile(path),
      modifiedAt: info.mtime.toISOString(),
    });
    if (!result.file || result.error)
      throw new Error(result.error || `Could not upload ${fileName}`);
    attachments.push(image ? { ...result.file, role: "image" } : result.file);
  }
  return attachments;
}

async function prompt({ text, files, refs }) {
  return withHistoryFiles(text, await upload(files), refs);
}

function publishCreated(agent) {
  const current = agents.get(agent.id);
  if (!current || agent.updatedAt > current.updatedAt) setAgent(agent);
  publishDirectory();
}

function created(id, agent, fork = false) {
  publishCreated(agent);
  emit({ type: "created", id, agentId: agent.id, fork });
}

async function importSession({ id, type, provider, sessionId, cwd }) {
  const fork = type === "fork";
  const parent = fork ? (await core.fetchAgent(id))?.agent : null;
  const providerHandleId = fork ? parent?.persistence?.nativeHandle : sessionId;
  if (!providerHandleId) {
    throw new Error(
      fork ? "This chat has no saved session to fork yet" : "Choose a session to resume",
    );
  }
  const agent = await core.importAgent({
    providerId: parent?.provider ?? provider,
    providerHandleId,
    cwd: parent?.cwd ?? cwd,
    workspaceId: parent?.workspaceId,
    ...(fork ? { fork: true, labels: { [PARENT_AGENT_ID_LABEL]: id } } : {}),
  });
  created(id, agent, fork);
}

// A send immediately following a model change must wait for the daemon's
// acknowledgement, not merely for the configure command to enter the socket.
async function configure({ id, model, thinking, options }) {
  const previous = configurations.get(id);
  const provider = agents.get(id)?.provider;
  const change = (async () => {
    if (previous) await previous;
    const notice = options
      ? await core.setAgentOptions(id, options, { expectedProvider: provider })
      : await core.applyAgentConfig(
          id,
          { modelId: model, thinkingOptionId: thinking },
          { expectedProvider: provider },
        );
    if (notice?.type === "error") throw new Error(notice.message);
  })();
  configurations.set(id, change);
  try {
    await change;
  } finally {
    if (configurations.get(id) === change) configurations.delete(id);
  }
}

async function handle(command) {
  const { id, type, provider, model, thinking } = command;
  if (cwd && (command.cwd === "~" || command.cwd?.startsWith("~/"))) {
    command.cwd = cwd + command.cwd.slice(1);
  }
  if (type.startsWith("terminal.")) {
    if (type === "terminal.close") shells.delete(id);
    return terminal.handle(command);
  }
  if (type === "layout") {
    layout = command;
    if (
      voiceId &&
      command.boardChat !== voiceId &&
      !command.watching?.includes(voiceId) &&
      !command.visible.includes(voiceId)
    )
      voice.close();
    return saveLayout();
  }
  if (type.startsWith("voice.")) {
    if (type === "voice.hide") return voice.close();
    if (type === "voice.start" || type === "voice.enable") voiceId = id;
    return voice.handle(command);
  }
  if (type.startsWith("plugin.")) return plugins.handle(command);
  if (type.startsWith("explorer.")) return handleExplorer(core, command, emit);
  if (type.startsWith("schedules.")) return handleSchedules(core, command, emit);
  if (type === "attachment.fetch") return historyFiles.handle(command);
  switch (type) {
    case "providers.refresh":
      // The daemon re-reads every provider's catalogue and pushes providers_snapshot_update.
      try {
        await client.providers.refresh({ cwd });
      } finally {
        emit({ type: "models.refreshed" });
      }
      return;
    case "refresh":
      if (!core.isConnected) return core.ensureConnected();
      refreshDirectory();
      for (const chat of chats.values()) chat.refresh();
      return;
    case "open":
      if (!chats.has(id)) {
        chats.set(id, new AgentTimeline(id, client, emit, error, command.resume));
        trackFeed?.open(id);
        steerBands.publish(id, agents.get(id)?.steers ?? [], true);
      }
      return;
    case "close":
      trackFeed?.close(id);
      chats.get(id)?.close();
      chats.delete(id);
      return;
    case "older":
      return chats.get(id)?.older();
  }
  if (!core.isConnected) throw new Error("Not connected to Paseo");
  switch (type) {
    case "subagent.inspect": {
      const { subagentId } = command;
      const chat = chats.get(id);
      if (!chat) return;
      const text = await subagentActivity(core, id, subagentId).catch(
        (cause) => `Could not load activity: ${cause.message}`,
      );
      if (chats.get(id) === chat) emit({ type: "subagent.detail", id, subagentId, text });
      return;
    }
    case "usage": {
      const { providers } = await core.listProviderUsage();
      emit({ type: "usage", providers });
      return;
    }
    case "forkTurn": {
      const result = await core.buildAgentForkContext(id, {
        boundaryCursor: command.boundaryCursor,
        boundaryMessageId: command.boundaryMessageId,
      });
      if (!result.attachment) throw new Error(result.error || "Could not attach the chat history");
      emit({ type: "forkDraft", id, attachment: result.attachment });
      return;
    }
    case "word": {
      // Ghost-text completion is best effort: an older daemon or a timeout just shows nothing.
      const suffix = await core
        .completeWord(command.before, command.prefix, command.accepted)
        .catch(() => null);
      if (command.accepted === undefined) emit({ type: "word", id, draft: command.draft, suffix });
      return;
    }
    case "read":
      return core.clearAgentAttention(id);
    case "stop":
      return core.cancelAgent(id);
    case "rewind":
      // The daemon cancels a running turn first, then replays the shortened
      // conversation on the live timeline as a rewind event.
      await core.rewindAgent(id, command.messageId, "conversation");
      emit({ type: "rewound", id, text: command.text });
      return;
    case "archive":
      await core.archiveAgent(id);
      agents.delete(id);
      emit({ type: "archived", id });
      scheduleDirectory();
      return;
    case "permission":
      await core.respondToPermissionAndWait(id, command.requestId, {
        behavior: command.allow === true ? "allow" : "deny",
        selectedActionId: command.selectedActionId || undefined,
        ...(command.answers && {
          updatedInput: {
            ...chats.get(id)?.permissions.get(command.requestId)?.input,
            answers: command.answers,
          },
        }),
      });
      chats.get(id)?.resolved(command.requestId);
      return;
    case "configure":
      return configure(command);
    case "sessions": {
      const ago = (iso) => {
        const s = Math.max(0, (Date.now() - Date.parse(iso)) / 1000);
        if (!Number.isFinite(s)) return "";
        for (const [unit, size] of [
          ["y", 31536000],
          ["mo", 2592000],
          ["d", 86400],
          ["h", 3600],
          ["m", 60],
        ]) {
          if (s >= size) return `${Math.floor(s / size)}${unit} ago`;
        }
        return "just now";
      };
      const result = await core.fetchRecentProviderSessions({
        cwd: command.cwd,
        providers: [provider],
        limit: 200,
      });
      if (result.providerErrors?.length && !result.entries.length) {
        throw new Error(result.providerErrors[0].message);
      }
      // Completed subagent transcripts live in `<session>/<Name>.jsonl`; they are not resumable chats.
      const nested = /[\\/]\d{4}-\d\d-\d\dT[^\\/]*_[0-9a-f-]+[\\/][^\\/]+\.jsonl$/;
      const sessions = result.entries
        .filter((entry) => !nested.test(entry.providerHandleId))
        .map((entry) => ({
          id: entry.providerHandleId,
          title:
            entry.title ||
            entry.firstPromptPreview ||
            entry.lastPromptPreview ||
            entry.providerHandleId,
          detail: ago(entry.lastActivityAt),
        }));
      emit({ type: "sessions", id, sessions });
      return;
    }
    case "resume":
    case "fork":
      return importSession(command);
    case "create": {
      const { text, attachments } = await prompt(command);
      const selection =
        provider === "router"
          ? await plugins.routeChat({
              cwd: command.cwd,
              text: text.slice(0, 4096),
              images: !!attachments?.some((file) => file.role === "image"),
            })
          : { provider, model, thinking };
      const agent = await core.createAgent({
        config: {
          provider: selection.provider,
          cwd: command.cwd,
          model: selection.model || undefined,
          thinkingOptionId: selection.thinking || undefined,
          ...(await launchAccess(
            core,
            { provider: selection.provider, cwd: command.cwd, model: selection.model },
            providerModes.get(selection.provider),
          )),
        },
        initialPrompt: text,
        clientMessageId: randomUUID(),
        attachments: command.context ? [command.context, ...(attachments ?? [])] : attachments,
      });
      created(id, agent);
      return;
    }
    case "steer.force": {
      const { messageId } = command;
      const forced = await forceGate.run(id, messageId, (agentId, steer) =>
        core.forceAgentSteer(agentId, { messageId: steer }),
      );
      emit({ type: "forced", id, messageId, forced });
      return;
    }
    case "queue.withdraw":
    case "queue.promote": {
      const queue = trackFeed?.queue(id);
      if (!queue) throw new Error("Message queue unavailable");
      return queue.run(command);
    }
    case "send": {
      // Registered before the first await: a force for this steer may be the
      // very next line on stdin and must wait for this send's answer.
      const settle =
        command.steer && command.messageId ? steerSends.begin(command.messageId) : null;
      let receipt = null;
      try {
        await configurations.get(id);
        if (command.queue) {
          const features = core.getLastServerInfoMessage()?.features;
          if (!features?.agentMessageQueue || !features.nonAgentMessageQueue) {
            throw new Error("Update the Paseo host to queue messages");
          }
        }
        const { text, attachments } = await prompt(command);
        const options = { attachments };
        if (command.queue) options.activeTurnBehavior = "queue";
        // Without host support a steer press stays the ordinary send it was.
        else if (settle && agents.get(id)?.steer) {
          options.activeTurnBehavior = "steer";
          options.messageId = command.messageId;
        }
        if (provider && provider !== agents.get(id)?.provider) {
          const result = await core.switchAgentProvider(id, {
            provider,
            model,
            ...(await launchAccess(
              core,
              { provider, cwd: agents.get(id)?.cwd ?? cwd, model },
              providerModes.get(provider),
            )),
            thinkingOptionId: thinking,
            text,
            ...options,
          });
          if (result.agent) {
            setAgent(result.agent);
            publishDirectory();
          }
        } else {
          const agent = agents.get(id);
          if (agent?.access) {
            const notice = await core.applyAgentConfig(id, agent.access, {
              expectedProvider: agent.provider,
            });
            if (notice?.type === "error" || notice?.type === "warning")
              throw new Error(notice.message);
          }
          const sent = await core.sendAgentMessage(id, text, options);
          if (options.activeTurnBehavior === "steer") receipt = sent;
        }
      } finally {
        settle?.(receipt);
      }
      emit({ type: "sent", id });
      return;
    }
    default:
      throw new Error(`Unrecognized bridge command: ${type}`);
  }
}

core.subscribeConnectionStatus(({ status, reason }) => {
  const connected = status === "connected";
  if (!connected) {
    workspacesReady = false;
    directorySource?.abort();
    trackFeed = null;
    voice.close();
  }
  if (status === "idle" || closing) return;
  emit({ type: "status", connected, message: reason || status });
  if (connected) {
    refreshDirectory();
    // Normal subscriptions restore themselves. A failed bootstrap releases
    // its subscription, so only those chats need a fresh one here.
    for (const chat of chats.values()) {
      if (!chat.subscription) chat.refresh();
    }
  }
});

const input = createInterface({ input: process.stdin, crlfDelay: Infinity, terminal: false });
input.on("line", (line) => {
  let command;
  try {
    command = JSON.parse(line);
  } catch (cause) {
    error(cause);
    return;
  }
  handle(command).catch((cause) => error(cause, command));
});

async function shutdown() {
  if (closing) return;
  closing = true;
  input.close();
  voice.close();
  alerts.close();
  directorySource?.abort();
  clearTimeout(directoryTimer);
  for (const chat of chats.values()) chat.close();
  await Promise.allSettled([
    historyFiles.close(),
    terminal.close(),
    plugins.close(),
    client.dispose(),
    core.close(),
  ]);
}
input.once("close", shutdown);
process.once("SIGTERM", shutdown);
process.once("SIGINT", shutdown);
process.stdout.on("error", (cause) => {
  if (cause.code !== "EPIPE") throw cause;
  void shutdown();
});
core.connect().catch((cause) => error(cause));
