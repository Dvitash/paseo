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
import { AgentTimeline } from "./agent-timeline.mjs";
import { installHistoryFiles, withHistoryFiles } from "./history-files.mjs";
import { featuresFromControls } from "../protocol/src/option-controls.ts";
import { installVoice } from "./voice.mjs";
import { handleExplorer } from "./explorer.mjs";
import { handleSchedules } from "./schedules.mjs";
import { install as installTerminal } from "./terminal.mjs";
import { install as installPlugins } from "./plugins.mjs";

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
);
const plugins = installPlugins(client, emit, core);
let voiceId;
const voice = installVoice(core, (event) => {
  if (event.state === "idle" && voiceId === event.id) voiceId = undefined;
  emit(event);
});
const chats = new Map();
const configurations = new Map();
const agents = new Map();
const workspaces = new Map();
const projects = new Map();
let cwd;
let directoryTimer;
let directorySource;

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
    if (!byPath.has(agent.cwd))
      byPath.set(agent.cwd, {
        cwd: agent.cwd,
        name: basename(agent.cwd) || agent.cwd,
        projectViewKey: agent.cwd,
      });
  }
  emit({
    type: "directory",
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
  return {
    id: agent.id,
    title: agent.title || `${agent.provider} · ${agent.id.slice(0, 8)}`,
    rawTitle: agent.title,
    createdAt: agent.createdAt,
    verify: agent.labels?.verify === "1",
    attentionReason: agent.attentionReason,
    backgroundWork: agent.backgroundWork,
    workspaceId: agent.workspaceId,
    features: agent.controls ? featuresFromControls(agent) : (agent.features ?? []),
    contextUsed: agent.lastUsage?.contextWindowUsedTokens,
    contextMax: agent.lastUsage?.contextWindowMaxTokens,
    cwd: agent.cwd,
    status: agent.pendingPermissions?.length ? "waiting" : agent.status,
    attention: agent.requiresAttention === true,
    mode: agent.currentModeId ?? agent.runtimeInfo?.modeId,
    updatedMs: Date.parse(agent.updatedAt),
    provider: agent.provider,
    model: agent.model ?? agent.runtimeInfo?.model,
    thinking: agent.thinkingOptionId ?? agent.effectiveThinkingOptionId,
    autoThinking: agent.runtimeInfo?.extra?.autoThinkingLevel,
    parentId: agent.parentAgentId ?? agent.labels?.[PARENT_AGENT_ID_LABEL],
    predictions: agent.composerPredictions,
    updatedAt: agent.updatedAt,
  };
}

function setAgent(agent) {
  if (agent.archivedAt || agent.internal || agent.background) agents.delete(agent.id);
  else agents.set(agent.id, agentSummary(agent));
  chats.get(agent.id)?.setPermissions(agent.pendingPermissions);
}

function agentUpdate(update) {
  if (update.kind === "remove") agents.delete(update.agentId);
  else setAgent(update.agent);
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
    sort: [{ key: isAgents ? "updated_at" : "activity_at", direction: "desc" }],
    page: { limit: 200 },
  };
  const subscription = isAgents
    ? core.observeAgents({ ...query, signal })
    : core.observeWorkspaces({ ...query, signal });
  const update = isAgents ? agentUpdate : workspaceUpdate;
  let queued = [];
  subscription.subscribe({
    snapshot() {},
    update(message) {
      if (message.type !== kind) return;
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
      for (const entry of entries) setAgent(entry.agent);
      restoreLayout();
    } else {
      workspaces.clear();
      projects.clear();
      for (const workspace of entries) workspaces.set(workspace.id, workspace);
      for (const project of emptyProjects) projects.set(project.projectId, project);
    }
  } finally {
    if (!signal.aborted) {
      for (const delta of queued) update(delta);
      scheduleDirectory();
    }
    queued = null;
  }
}

function publishModels({ entries }) {
  const providers = [];
  for (const entry of entries) {
    if (!entry.enabled || entry.status === "unavailable" || entry.status === "error") continue;
    const selectable = entry.models?.filter((model) => model.isSelectable !== false) ?? [];
    providers.push({
      id: entry.provider,
      modes: entry.modes?.map(({ id, label }) => ({ id, name: label })) ?? [],
      defaultMode: entry.defaultModeId,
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

function refreshDirectory() {
  directorySource?.abort();
  directorySource = new AbortController();
  const { signal } = directorySource;
  for (const job of [
    watchDirectory(signal, "agent_update"),
    watchDirectory(signal, "workspace_update"),
    watchModels(signal),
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

function created(id, agent) {
  const current = agents.get(agent.id);
  if (!current || agent.updatedAt > current.updatedAt) setAgent(agent);
  publishDirectory();
  emit({ type: "created", id, agentId: agent.id });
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
  created(id, agent);
}

// A send immediately following a model change must wait for the daemon's
// acknowledgement, not merely for the configure command to enter the socket.
async function configure({ id, model, thinking, mode, options }) {
  const previous = configurations.get(id);
  const provider = agents.get(id)?.provider;
  const change = (async () => {
    if (previous) await previous;
    const notice = options
      ? await core.setAgentOptions(id, options, { expectedProvider: provider })
      : await core.applyAgentConfig(
          id,
          { modelId: model, thinkingOptionId: thinking, modeId: mode },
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
    if (voiceId && !command.visible.includes(voiceId)) voice.close();
    return saveLayout();
  }
  if (type.startsWith("voice.")) {
    if (type === "voice.hide") return voice.close();
    if (type === "voice.start" || type === "voice.enable") voiceId = id;
    return voice.handle(command);
  }
  if (type.startsWith("plugin.") || type.startsWith("adhoc.")) return plugins.handle(command);
  if (type.startsWith("explorer.")) return handleExplorer(core, command, emit);
  if (type.startsWith("schedules.")) return handleSchedules(core, command, emit);
  if (type === "attachment.fetch") return historyFiles.handle(command);
  switch (type) {
    case "refresh":
      if (!core.isConnected) return core.ensureConnected();
      refreshDirectory();
      for (const chat of chats.values()) chat.refresh();
      return;
    case "open":
      if (!chats.has(id)) chats.set(id, new AgentTimeline(id, client, emit, error));
      return;
    case "close":
      chats.get(id)?.close();
      chats.delete(id);
      return;
    case "older":
      return chats.get(id)?.older();
  }
  if (!core.isConnected) throw new Error("Not connected to Paseo");
  switch (type) {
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
    case "read":
      return core.clearAgentAttention(id);
    case "stop":
      return core.cancelAgent(id);
    case "archive":
      await core.archiveAgent(id);
      agents.delete(id);
      emit({ type: "archived", id });
      scheduleDirectory();
      return;
    case "permission":
      await core.respondToPermissionAndWait(id, command.requestId, {
        behavior: command.allow === true ? "allow" : "deny",
        selectedActionId: command.selectedActionId,
      });
      chats.get(id)?.resolved(command.requestId);
      return;
    case "configure":
      return configure(command);
    case "sessions": {
      const result = await core.fetchRecentProviderSessions({
        cwd: command.cwd,
        providers: [provider],
        limit: 200,
      });
      if (result.providerErrors?.length && !result.entries.length) {
        throw new Error(result.providerErrors[0].message);
      }
      const sessions = result.entries.map((entry) => ({
        id: entry.providerHandleId,
        title:
          entry.title ||
          entry.firstPromptPreview ||
          entry.lastPromptPreview ||
          entry.providerHandleId,
      }));
      emit({ type: "sessions", id, sessions });
      return;
    }
    case "resume":
    case "fork":
      return importSession(command);
    case "create": {
      const files = await upload(command.files);
      const { text, attachments } = withHistoryFiles(
        command.text,
        command.context ? [command.context, ...(files ?? [])] : files,
      );
      const agent = await core.createAgent({
        config: {
          provider,
          cwd: command.cwd,
          model: model || undefined,
          thinkingOptionId: thinking || undefined,
          modeId: command.mode || undefined,
        },
        initialPrompt: text,
        clientMessageId: randomUUID(),
        attachments,
      });
      created(id, agent);
      return;
    }
    case "send": {
      await configurations.get(id);
      const { text, attachments } = withHistoryFiles(command.text, await upload(command.files));
      if (provider && provider !== agents.get(id)?.provider) {
        const result = await core.switchAgentProvider(id, {
          provider,
          model,
          modeId: command.mode,
          thinkingOptionId: thinking,
          text,
          attachments,
        });
        if (result.agent) {
          setAgent(result.agent);
          publishDirectory();
        }
      } else {
        await core.sendAgentMessage(id, text, { attachments });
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
    directorySource?.abort();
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
