import { buildToolCallDisplayModel } from "@getpaseo/protocol/tool-call-display";
import { TimelineProjection } from "../server/src/server/agent/timeline-projection.ts";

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
      row.text = display(d.output);
      break;
  }
  if (errorText && errorText !== row.text) {
    row.text = [row.text, errorText].filter(Boolean).join("\n");
  }
  return row;
}

function content(item) {
  switch (item.type) {
    case "user_message": {
      const files = item.images?.map((image) => image.fileName).join(", ");
      return {
        kind: "user",
        text: files ? [item.text, files].filter(Boolean).join("\n") : item.text,
      };
    }
    case "assistant_message":
      return { kind: "assistant", text: item.text };
    case "reasoning":
      return { kind: "thought", text: item.text };
    case "tool_call":
      return toolRow(item);
    case "notification":
    case "error":
      return { kind: "system", status: item.level ?? "error", text: item.message };
    case "todo":
      return {
        kind: "system",
        text: item.items.map((task) => `[${task.completed ? "x" : " "}] ${task.text}`).join("\n"),
      };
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

// Use the daemon's projection for both history and live chunks. Its seqStart is
// the stable display anchor even for interleaved, multi-update tool calls.
export class AgentTimeline {
  projection = new TimelineProjection();
  pending = new Map();
  permissions = new Map();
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
      case "turn_completed":
        if (event.metrics?.length)
          this.queue(this.projection.stampTurnMetrics(event.metrics, event.turnId));
        break;
      case "turn_failed":
        this.error(event.error, "turn");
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
        title: request.title || request.name,
        detail: [request.description, display(request.input ?? request.detail)]
          .filter(Boolean)
          .join("\n"),
      })),
    });
  }

  row(entry) {
    return {
      id: `${this.epoch}:${entry.seqStart}`,
      ...content(entry.item),
      metrics: entry.turnMetrics,
    };
  }

  history() {
    this.pending.clear();
    this.emit({
      type: "history",
      rows: this.entries().map((entry) => this.row(entry)),
      hasMore: this.hasMore,
    });
  }

  queue(entry) {
    if (!entry) return;
    this.pending.set(entry.seqStart, entry);
    this.timer ??= setTimeout(() => {
      this.timer = null;
      if (!this.pending.size) return;
      this.emit({ type: "rows", rows: Array.from(this.pending.values(), (row) => this.row(row)) });
      this.pending.clear();
    }, FLUSH_MS);
  }

  close() {
    this.closed = true;
    this.revision++;
    clearTimeout(this.timer);
    this.subscription?.();
  }
}
