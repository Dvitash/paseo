import { continuesTimelineTurn, isTimelineTurnTrigger } from "@getpaseo/protocol/timeline-turn";
import { formatDuration, formatMessageTimestamp } from "../app/src/utils/time.ts";
import { buildToolCallDisplayModel } from "@getpaseo/protocol/tool-call-display";
import { TimelineProjection } from "../server/src/server/agent/timeline-projection.ts";
import { userMessage } from "./history-files.mjs";

const PAGE_SIZE = 80;
const FLUSH_MS = 32;

function display(value) {
  if (value == null) return "";
  return typeof value === "string" ? value : JSON.stringify(value, null, 2);
}

function editDiff(detail) {
  if (detail.unifiedDiff) return detail.unifiedDiff;
  const lines = [];
  if (detail.oldString) lines.push(detail.oldString.replace(/^/gm, "-"));
  if (detail.newString) lines.push(detail.newString.replace(/^/gm, "+"));
  return lines.join("\n");
}

function toolRow(item) {
  const { summary, displayName, errorText } = buildToolCallDisplayModel(item);
  const d = item.detail;
  const row = {
    kind: "tool",
    tool: item.name,
    toolType: d.type,
    intent: item.metadata?.intent,
    exitCode: d.exitCode,
    file: d.filePath,
    displayName,
    callId: item.callId,
    title: summary || displayName,
    status: item.status,
    text: "",
  };
  switch (d.type) {
    case "shell":
      row.detail = d.command;
      row.language = "bash";
      row.text = d.output ?? "";
      break;
    case "edit":
      row.text = editDiff(d);
      if (row.text) row.kind = "diff";
      break;
    case "write":
      row.detail = d.content;
      break;
    case "read":
      row.text = d.content ?? "";
      break;
    case "search":
      row.text = d.content ?? d.filePaths?.join("\n") ?? display(d.webResults);
      break;
    case "fetch":
      row.text = d.result ?? "";
      break;
    case "sub_agent":
    case "worktree_setup":
      row.text = d.log || display(d.actions);
      break;
    case "plain_text":
    case "plan":
      row.text = d.text ?? "";
      break;
    case "unknown":
      row.detail = display(d.input?.code ?? d.input?.command ?? d.input);
      row.language = d.input?.language;
      if (item.name !== "edit") row.text = display(d.output);
      break;
  }
  if (item.name === "edit") {
    const args = item.metadata?.editArgs ?? d.input;
    const results = d.output?.details?.perFileResults;
    const patch = args?.input ?? args?.diff;
    row.detail =
      typeof patch === "string"
        ? patch
        : Array.isArray(args?.edits)
          ? args.edits
              .map((e) =>
                editDiff({
                  oldString: e.oldText ?? e.old_text,
                  newString: e.newText ?? e.new_text,
                }),
              )
              .join("\n")
          : undefined;
    row.file ??= args?.path ?? results?.[0]?.path ?? row.detail?.match(/^@@:open (.+)/)?.[1];
    if (Array.isArray(results) && results.length)
      row.text = results
        .map((r) => (results.length === 1 ? r.diff : `--- ${r.path}\n${r.diff}`))
        .join("\n");
    else if (d.type === "unknown")
      row.text =
        d.output?.details?.diff ??
        (Array.isArray(d.output?.content)
          ? d.output.content.map((c) => c.text).join("\n")
          : display(d.output));
    if (row.text && item.status !== "failed") row.kind = "diff";
  }
  if (errorText && errorText !== row.text) {
    row.text = [row.text, errorText].filter(Boolean).join("\n");
  }
  return row;
}

function content(item) {
  switch (item.type) {
    case "user_message":
      return userMessage(item);
    case "assistant_message":
      return { kind: "assistant", text: item.text };
    case "reasoning":
      return { kind: "thought", text: item.text };
    case "tool_call":
      return toolRow(item);
    case "notification": {
      const job = /^Background job (\S+)(?: \((.*)\))? (?:has )?(\w+)\.?$/s.exec(item.message);
      if (job) {
        const [, name, command, state] = job;
        const status = /^(?:error|failed)$/.test(state)
          ? "failed"
          : /^(?:cancelled|canceled|stopped)$/.test(state)
            ? "canceled"
            : state;
        return {
          kind: "tool",
          tool: "background",
          toolType: "shell",
          displayName: "Background job",
          title: name,
          intent: name,
          language: "bash",
          detail: command,
          status,
          text: "",
        };
      }
      return { kind: "system", status: item.level, text: item.message };
    }
    case "error":
      return { kind: "system", status: item.level ?? "error", text: item.message };
    case "todo":
      return { kind: "todo", tasks: item.items };
    case "compaction":
      return {
        kind: "system",
        text: item.status === "loading" ? "Compacting context…" : "Context compacted",
      };
    case "provider_switch":
      return {
        kind: "system",
        text: `${item.fromProvider} → ${item.toProvider}${item.toModel ? ` · ${item.toModel}` : ""}`,
      };
    case "plugin":
      return { kind: "system", title: `${item.pluginId} · ${item.kind}`, text: display(item.data) };
  }
}

// Provider children are not addressable Paseo chats. Read their projected tail only
// on inspection, without streaming their tool output or attachments into the parent.
export async function subagentActivity(core, parentId, id) {
  const { rows } = await core.fetchProviderSubagentTimeline(parentId, id, {
    direction: "tail",
    limit: 12,
  });
  const lines = [];
  for (const { item } of rows) {
    if (item.type === "tool_call") {
      const { summary, displayName, errorText } = buildToolCallDisplayModel(item);
      lines.push(`${item.status} · ${errorText || summary || displayName}`);
    } else if (item.type === "assistant_message") {
      lines.push(item.text);
    } else if (item.type === "notification" || item.type === "error") {
      lines.push(item.message);
    }
  }
  return lines.join("\n\n").slice(-6000);
}

// Use the daemon's projection for both history and live chunks. Its seqStart is
// the stable display anchor even for interleaved, multi-update tool calls.
export class AgentTimeline {
  projection = new TimelineProjection();
  pending = new Map();
  permissions = new Map();
  turns = new Map();
  closed = false;
  loading = false;
  hasMore = false;
  revision = 0;

  constructor(id, client, emit, error) {
    this.id = id;
    this.emit = (event) => emit({ id, ...event });
    this.error = (cause, command = "open") => error(cause, { type: command, id });
    this.timeline = client.agents.ref(id).timeline;
    this.subscribe();
  }

  subscribe() {
    this.subscription = this.timeline.subscribe((message) => this.receive(message));
    this.refresh();
  }

  async refresh() {
    if (!this.subscription) return this.subscribe();
    const revision = ++this.revision;
    this.buffer = [];
    this.loading = true;
    try {
      await this.subscription.ready;
      if (this.revision !== revision) return;
      const page = await this.timeline.refetch({
        direction: "tail",
        projection: "projected",
        limit: Math.max(PAGE_SIZE, this.projection.size),
      });
      if (this.revision !== revision) return;
      this.projection = new TimelineProjection(page.entries);
      this.epoch = page.epoch;
      this.bounds = page.window;
      this.cursor = page.startCursor;
      this.hasMore = page.hasOlder;
      this.setTurn(page.agent?.activeTurn);
      this.setPermissions(page.agent?.pendingPermissions ?? []);
      const buffer = this.buffer;
      this.buffer = null;
      for (const message of buffer) {
        this.receive(message);
        if (this.revision !== revision) return;
      }
      this.history();
    } catch (cause) {
      if (this.revision === revision) this.error(cause);
    } finally {
      if (this.revision === revision) {
        this.buffer = null;
        this.loading = false;
      }
    }
  }

  entries() {
    return this.projection.selectPage({ direction: "tail", bounds: this.bounds }).entries;
  }

  async older() {
    if (this.loading || !this.hasMore || !this.cursor) return;
    const revision = this.revision;
    this.loading = true;
    try {
      const page = await this.timeline.refetch({
        direction: "before",
        cursor: this.cursor,
        projection: "projected",
        limit: PAGE_SIZE,
      });
      if (revision !== this.revision) return;
      if (page.reset || page.epoch !== this.epoch) return this.refresh();
      // Read the current tail *after* the await so in-flight deltas survive pagination.
      this.projection = new TimelineProjection(page.entries.concat(this.entries()));
      this.cursor = page.startCursor;
      this.hasMore = page.hasOlder;
      this.history();
    } catch (cause) {
      if (revision === this.revision) {
        this.history();
        this.error(cause, "older");
      }
    } finally {
      if (revision === this.revision) this.loading = false;
    }
  }

  receive(message) {
    if (this.closed) return;
    const { event, epoch, seq, timestamp } = message;
    if (event.type === "error") {
      this.subscription = null;
      this.setTurn(null);
      this.revision++;
      this.buffer = null;
      this.loading = false;
      this.error(event.error);
      return;
    }
    if (["subscription_restored", "replacement", "rewind"].includes(event.type)) {
      return this.refresh();
    }
    if (this.buffer) {
      this.buffer.push(message);
      return;
    }
    switch (event.type) {
      case "timeline": {
        if (!this.bounds || epoch !== this.epoch || seq == null || seq > this.bounds.maxSeq + 1) {
          return this.refresh();
        }
        if (seq <= this.bounds.maxSeq) return;
        this.bounds.maxSeq = seq;
        this.queue(this.projection.append({ ...event, seq, timestamp }));
        break;
      }
      case "turn_started":
        this.setTurn({ turnId: event.turnId, startedAt: timestamp });
        this.queue();
        break;
      case "turn_completed":
      case "turn_canceled":
      case "turn_failed":
        if (!event.turnId || !this.active?.turnId || this.active.turnId === event.turnId) {
          this.setTurn(null);
        }
        this.queue(
          event.metrics?.length
            ? this.projection.stampTurnMetrics(event.metrics, event.turnId)
            : undefined,
        );
        if (event.type === "turn_failed") this.error(event.error, "turn");
        break;
      case "permission_requested":
        this.permissions.set(event.request.id, event.request);
        this.showPermissions();
        break;
      case "permission_resolved":
        this.resolved(event.requestId);
        break;
    }
  }

  setPermissions(requests) {
    if (!requests.length && !this.permissions.size && this.permissionsShown) return;
    this.permissions.clear();
    for (const request of requests) this.permissions.set(request.id, request);
    this.showPermissions();
  }

  resolved(requestId) {
    if (this.permissions.delete(requestId)) this.showPermissions();
  }

  showPermissions() {
    this.permissionsShown = true;
    this.emit({
      type: "permissions",
      requests: Array.from(this.permissions.values(), (request) => ({
        id: request.id,
        title: request.title ?? request.name,
        description: request.description,
        detail: display(request.input ?? request.detail),
        actions: request.actions?.length
          ? request.actions
          : [
              { id: "reject", label: "Deny", behavior: "deny" },
              {
                id: "accept",
                label: request.kind === "plan" ? "Implement" : "Accept",
                behavior: "allow",
                variant: "primary",
              },
            ],
      })),
    });
  }

  setTurn(active) {
    clearInterval(this.clock);
    this.active = active;
    this.startedAt = active?.startedAt ? Date.parse(active.startedAt) : null;
    if (this.startedAt != null) {
      this.clock = setInterval(() => this.queue(), 1000);
    }
  }

  row(entry) {
    const date = new Date(entry.timestamp);
    const trigger = isTimelineTurnTrigger(entry.item);
    // A later tool update reuses its original turn, not the turn currently streaming.
    let turn = this.turns.get(entry.seqStart);
    if (!turn) {
      if (!this.turn || !continuesTimelineTurn(this.lastTurnId, entry.turnId, trigger)) {
        this.turn = { seq: entry.seqStart, start: trigger ? date.getTime() : null };
      }
      turn = this.turn;
      this.turns.set(entry.seqStart, turn);
      this.lastTurnId = entry.turnId;
    }
    return {
      id: `${this.epoch}:${entry.seqStart}`,
      seq: entry.seqStart,
      end: entry.seqEnd,
      turn: turn.seq,
      turnId: entry.turnId,
      trigger,
      time: formatMessageTimestamp(date),
      duration: turn.start == null ? undefined : formatDuration(date.getTime() - turn.start),
      ...content(entry.item),
      metrics: entry.turnMetrics,
    };
  }

  publish(type, entries) {
    this.emit({
      type,
      epoch: this.epoch,
      rows: Array.from(entries, (entry) => this.row(entry)),
      hasMore: this.hasMore,
      running: Boolean(this.active),
      turnId: this.active?.turnId,
      elapsed: this.startedAt == null ? undefined : formatDuration(Date.now() - this.startedAt),
    });
  }

  history() {
    clearTimeout(this.timer);
    this.timer = null;
    this.pending.clear();
    this.turns.clear();
    this.turn = null;
    this.publish("history", this.entries());
  }

  queue(entry) {
    if (entry) this.pending.set(entry.seqStart, entry);
    this.timer ??= setTimeout(() => {
      this.timer = null;
      this.publish("rows", this.pending.values());
      this.pending.clear();
    }, FLUSH_MS);
  }

  close() {
    this.closed = true;
    this.setTurn(null);
    this.revision++;
    clearTimeout(this.timer);
    this.subscription?.();
  }
}
