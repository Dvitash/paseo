// The public SDK owns the workspace. The core on the same connection also
// exposes the PTY's binary stream, replay and size ownership protocol.
const defaultColors = { foreground: "#e3e7ef", background: "#101216", cursor: "#83b5ff" };

export function install(client, emit, core, openWorkspace) {
  const tabs = new Map();
  const pendingKills = new Set();
  let online = false;

  function state(tab, status, message) {
    tab.status = status;
    emit({ type: "terminal.state", id: tab.id, status, message });
  }

  async function kill(terminalId) {
    if (!online) {
      pendingKills.add(terminalId);
      return;
    }
    pendingKills.delete(terminalId);
    try {
      await core.killTerminal(terminalId);
    } catch (error) {
      if (!online) pendingKills.add(terminalId);
      else emit({ type: "error", message: `Could not close terminal: ${error.message}` });
    }
  }

  function release(tab) {
    const stream = tab.stream;
    tab.stream = null;
    if (stream) void stream.release().catch((error) => console.error("Terminal detach:", error));
  }

  function failed(tab, error) {
    release(tab);
    tab.pending = "";
    state(tab, "error", error.message ?? String(error));
  }

  function resize(tab) {
    core.sendTerminalInput(tab.terminalId, { type: "resize", ...tab.size, intent: "claim" });
  }

  function observe(tab) {
    const { id, terminalId } = tab;
    const stream = core.observeTerminal(terminalId, (event) => {
      if (tab.stream !== stream) return;
      const frame = event.type === "replay" ? event.replay : event;
      switch (frame.type) {
        case "begin":
          state(tab, "restoring", "Restoring terminal…");
          emit({ type: "terminal.reset", id, rows: frame.rows, cols: frame.cols });
          break;
        case "data":
        case "output": {
          const { buffer, byteOffset, byteLength } = frame.data;
          emit({
            type: "terminal.data",
            id,
            data: Buffer.from(buffer, byteOffset, byteLength).toString("base64"),
          });
          break;
        }
        case "end":
          resize(tab);
          state(tab, "ready");
          if (tab.pending) {
            core.sendTerminalInput(terminalId, { type: "input", data: tab.pending });
            tab.pending = "";
          }
          break;
      }
    });
    tab.stream = stream;
    // OwnedSubscription gets a fresh slot and full snapshot on reconnect.
    // An observer failure, unlike an ordinary disconnect, releases the handle.
    stream.subscribe({
      snapshot(payload) {
        if (payload.error) failed(tab, payload.error);
      },
      update(message) {
        if (message.type !== "terminal_stream_exit") return;
        if (message.payload.error) {
          failed(tab, message.payload.error);
        } else {
          release(tab);
          tab.terminalId = null;
          tab.pending = "";
          state(tab, "exited", "Shell exited");
        }
      },
      error: (error) => failed(tab, error),
    });
  }

  async function start(tab) {
    if (tab.starting || tab.stream || !online) return;
    tab.starting = true;
    state(tab, "opening", "Opening terminal…");
    const current = () => tabs.get(tab.id) === tab;
    try {
      if (tab.terminalId) {
        // On explicit retry, reattach rather than duplicate a still-running PTY.
        const existing = await client.terminals.ref(tab.terminalId).refresh();
        if (!current()) return;
        if (!existing) {
          tab.terminalId = null;
          state(tab, "exited", "Shell exited");
          return;
        }
      }
      if (!tab.terminalId) {
        const workspace = await openWorkspace(tab.cwd);
        if (!current()) return;
        const result = await core.createTerminal(tab.cwd, undefined, undefined, {
          workspaceId: workspace.id,
          size: tab.size,
          defaultColors,
        });
        if (!result.terminal) throw new Error(result.error ?? "Terminal creation failed");
        if (!current()) {
          await kill(result.terminal.id);
          return;
        }
        tab.terminalId = result.terminal.id;
      }
      emit({ type: "terminal.bound", id: tab.id, terminalId: tab.terminalId, cwd: tab.cwd });
      observe(tab);
    } catch (error) {
      if (current() && online) failed(tab, error);
    } finally {
      tab.starting = false;
    }
  }

  const unsubscribe = core.subscribeConnectionStatus(({ status }) => {
    online = status === "connected";
    if (online) for (const terminalId of pendingKills) void kill(terminalId);
    for (const tab of tabs.values()) {
      if (tab.status === "exited" || tab.status === "error") continue;
      if (!online) {
        tab.pending = "";
        state(tab, "offline", "Reconnecting…");
      } else if (!tab.stream) {
        void start(tab);
      }
    }
  });

  return {
    async handle({ type, id, cwd, rows, cols, data }) {
      const tab = tabs.get(id);
      if (type === "terminal.open" && !tab) {
        const next = {
          id,
          cwd,
          size: { rows, cols },
          pending: "",
          terminalId: id.startsWith("pty:") ? id.slice(4) : null,
        };
        tabs.set(id, next);
        if (online) await start(next);
        else state(next, "offline", "Waiting for connection…");
        return;
      }
      if (!tab) return;
      switch (type) {
        case "terminal.input":
          if (online && tab.status === "ready") {
            core.sendTerminalInput(tab.terminalId, { type: "input", data });
          } else if (online && (tab.status === "opening" || tab.status === "restoring")) {
            tab.pending += data;
          }
          break;
        case "terminal.resize":
          tab.size = { rows, cols };
          if (online && tab.status === "ready") resize(tab);
          break;
        case "terminal.retry":
          if (online) await start(tab);
          else state(tab, "offline", "Waiting for connection…");
          break;
        case "terminal.close":
          tabs.delete(id);
          release(tab);
          if (tab.terminalId) await kill(tab.terminalId);
          break;
      }
    },
    close() {
      unsubscribe();
      for (const tab of tabs.values()) release(tab);
      tabs.clear();
    },
  };
}
