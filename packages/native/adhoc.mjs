import { isDeepStrictEqual } from "node:util";
import { deriveAgentStateBucket } from "@getpaseo/protocol/agent-state-bucket";
import { deriveTerminalActivityStatusBucket } from "@getpaseo/protocol/terminal-activity";

const BOARD = "verify-board";
const newestFirst = (a, b) => (b.createdAt ?? "").localeCompare(a.createdAt ?? "");

function agentTree(directory) {
  // The shared directory already excludes background and archived agents.
  const agents = directory.filter((a) => !a.verify).sort(newestFirst);
  const listed = new Set(agents.map((a) => a.id));
  const children = new Map();
  for (const agent of agents) {
    if (!listed.has(agent.parentId)) continue;
    let group = children.get(agent.parentId);
    if (!group) children.set(agent.parentId, (group = []));
    group.push(agent);
  }
  const rows = [];
  const visit = (agent, depth, last) => {
    if (!listed.delete(agent.id)) return;
    const status = deriveAgentStateBucket({
      status: agent.status,
      pendingPermissionCount: agent.status === "waiting" ? 1 : 0,
      requiresAttention: agent.attention,
      attentionReason: agent.attentionReason,
      backgroundWork: agent.backgroundWork,
    });
    rows.push({
      kind: "agent",
      id: agent.id,
      cwd: agent.cwd,
      provider: agent.provider,
      title: ("rawTitle" in agent ? agent.rawTitle : agent.title)?.trim() || "Untitled agent",
      status,
      attention: status === "attention",
      depth,
      last,
    });
    children.get(agent.id)?.forEach((child, i, group) => {
      visit(child, depth + 1, i === group.length - 1);
    });
  };
  for (const agent of agents) if (!children.has(agent.parentId)) visit(agent, 0, true);
  // Even a cycle in the parent labels must not hide a conversation.
  for (const agent of agents) if (listed.has(agent.id)) visit(agent, 0, true);
  return rows;
}

function terminalRow({ id, cwd, name, title, activity }) {
  const status = deriveTerminalActivityStatusBucket(activity);
  return {
    kind: "terminal",
    id,
    cwd,
    title: (title ?? name).trim() || "Terminal",
    status,
    attention: status === "attention",
  };
}

export function installAdhoc(core, emit, query) {
  let session, poll, timer, pendingOpen;
  let agents = [],
    terminals = [],
    titleIds = [],
    titles = {};
  let spawning = false;

  function publish() {
    const rows = agents.map((row) => {
      const title = titles[row.id]?.trim();
      return title ? { ...row, title } : row;
    });
    rows.push(...terminals);
    emit({ type: "adhoc", rows, spawning });
  }

  function watchTitles(agentIds) {
    clearTimeout(timer);
    poll?.abort();
    titleIds = agentIds;
    if (!agentIds.length) {
      titles = {};
      return;
    }
    poll = new AbortController();
    const { signal } = poll;
    async function load() {
      try {
        const result = await query(BOARD, "omp.agent-titles", { agentIds }, signal);
        if (!signal.aborted && !isDeepStrictEqual(result.titles, titles)) {
          titles = result.titles;
          publish();
        }
      } catch (error) {
        // Titles are optional. Keep the last titles and refresh on the next tick.
        if (!signal.aborted) console.error("OMP titles:", error);
      }
      if (!signal.aborted) timer = setTimeout(load, 10_000);
    }
    void load();
  }

  function watchTerminals(signal) {
    const receive = (payload) => {
      if (signal.aborted) return;
      const next = payload.terminals
        .filter((t) => t.workspaceId && !t.isScript)
        .sort(newestFirst)
        .map(terminalRow);
      if (isDeepStrictEqual(next, terminals)) return;
      terminals = next;
      publish();
    };
    const failed = (error) => {
      if (!signal.aborted) {
        emit({ type: "error", message: `Could not list terminals: ${error.message}` });
      }
    };
    try {
      const stream = core.observeTerminals({ signal });
      stream.subscribe({
        snapshot: receive,
        update(message) {
          if (message.type === "terminals_changed") receive(message.payload);
        },
        error: failed,
      });
      void stream.ready.catch(() => {}); // The observer owns error delivery.
    } catch (error) {
      failed(error);
    }
  }

  // The directory push and the creation response can arrive in either order.
  function openWhenListed() {
    if (!pendingOpen || !titleIds.includes(pendingOpen)) return;
    emit({ type: "adhoc.open", id: pendingOpen });
    pendingOpen = undefined;
  }

  function sync(enabled, directory) {
    if (!enabled) return close();
    const starting = !session;
    if (starting) {
      session = new AbortController();
      watchTerminals(session.signal);
    }
    const next = agentTree(directory);
    if (!starting && isDeepStrictEqual(next, agents)) return;
    agents = next;
    const ids = agents.map((a) => a.id);
    if (!isDeepStrictEqual(ids, titleIds)) watchTitles(ids);
    publish();
    openWhenListed();
  }

  async function handle({ type }) {
    if (type !== "adhoc.create" || spawning) return;
    if (!session) throw new Error("Projects & Terminals is not connected");
    const { signal } = session;
    spawning = true;
    publish();
    try {
      const { workspace, error } = await core.openProject("/tmp");
      if (error || !workspace?.workspaceDirectory) throw new Error(error ?? "Could not open /tmp");
      let { model } = await query(BOARD, "omp.default-model", {}, signal).catch(() => ({
        model: null,
      }));
      signal.throwIfAborted();
      if (!model) {
        const { models } = await core.listProviderModels("omp");
        model = models?.find((m) => m.isDefault)?.id;
        if (!model) throw new Error("OMP did not report a default model.");
      }
      signal.throwIfAborted();
      const agent = await core.createAgent({
        workspaceId: workspace.id,
        config: { provider: "omp", model, cwd: workspace.workspaceDirectory },
      });
      if (!signal.aborted) pendingOpen = agent.id;
    } catch (error) {
      if (!signal.aborted) {
        throw new Error(`Could not start agent: ${error.message}`, { cause: error });
      }
    } finally {
      if (!signal.aborted) {
        spawning = false;
        publish();
        openWhenListed();
      }
    }
  }

  function close() {
    if (!session) return;
    session.abort();
    session = undefined;
    watchTitles([]);
    agents = [];
    terminals = [];
    pendingOpen = undefined;
    spawning = false;
    publish();
  }

  return { sync, handle, close };
}
