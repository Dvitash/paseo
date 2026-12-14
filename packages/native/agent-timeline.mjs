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

function findText(value) {
  if (typeof value === "string") return value.trim();
  if (Array.isArray(value?.content)) {
    const text = value.content
      .map((part) => part?.text)
      .filter((s) => typeof s === "string")
      .join("\n");
    if (text) return text;
  }
  return (
    [value?.content, value?.text, value?.message, value?.output].find(
      (s) => typeof s === "string" && s.trim(),
    ) ?? ""
  );
}

function findOutput(output, result, error) {
  const hits = Array.isArray(result?.hits)
    ? result.hits.filter((h) => typeof h?.rel === "string" && h.rel)
    : [];
  const unavailable = result?.coverage === "unavailable";
  if (!hits.length) {
    // Provider prose explains timeouts, disabled judges and incomplete coverage.
    const plain = findText(output);
    if (plain) return plain;
    if (!unavailable && (error || !Array.isArray(result?.hits))) return error;
  }
  const count = hits.length ? `${hits.length} hit(s)` : "no hits";
  const summary = [unavailable ? "find unavailable" : count];
  if (Number.isFinite(result.threshold)) summary.push(`τ ${result.threshold.toFixed(2)}`);
  if (hits.length) summary.push("strongest first");
  const lines = [summary.join(" · ")];
  findWarnings(lines, result);
  for (const hit of hits) appendHit(lines, hit);
  findFooter(lines, result, error);
  return lines.join("\n");
}

function findWarnings(lines, result) {
  const stats = result.stats;
  if (result.timeout) lines.push("partial: timed out");
  if (result.coverage === "partial") {
    if (Number.isFinite(stats?.failed) && stats.failed > 0 && Number.isFinite(stats.requests)) {
      lines.push(`partial: ${stats.failed} of ${stats.requests} judge requests failed`);
    } else if (!result.timeout) lines.push("partial results");
  }
}

function appendHit(lines, hit) {
  const score = hit.contentScore;
  let prefix = "";
  if (Number.isFinite(score)) {
    const bars = Math.round(Math.max(0, Math.min(1, score)) * 6);
    prefix = `${"━".repeat(bars)}${"─".repeat(6 - bars)} ${score.toFixed(2)}  `;
  }
  const judged = Number.isFinite(hit.linesSeen) ? `  ${hit.linesSeen} lines judged` : "";
  lines.push(`${prefix}${hit.rel}${judged}${hit.truncated ? ", partial" : ""}`);
  if (!Array.isArray(hit.ranges)) return;
  for (const range of hit.ranges.slice(0, 3)) {
    if (!Number.isInteger(range?.start)) continue;
    const span =
      Number.isInteger(range.end) && range.start !== range.end
        ? `${range.start}-${range.end}`
        : range.start;
    const p = Number.isFinite(range.p) ? `${range.p.toFixed(2)}  ` : "";
    lines.push(`  └─ ${hit.rel}:${span}  ${p}${findText(range.snippet)}`);
  }
}

function findFooter(lines, result, error) {
  const stats = result.stats;
  if (
    result.coverage === "unavailable" &&
    Array.isArray(result.lexicalFallback) &&
    result.lexicalFallback.length
  ) {
    lines.push("unranked literal keyword matches (not semantically judged):");
    for (const hit of result.lexicalFallback) {
      if (typeof hit?.rel === "string" && Number.isInteger(hit.line))
        lines.push(`  ${hit.rel}:${hit.line}  ${findText(hit.snippet)}`);
    }
  }
  const footer = [
    Number.isFinite(stats?.filesRead) && `${stats.filesRead} files read`,
    Number.isFinite(stats?.windowsJudged) && `${stats.windowsJudged} passages verified`,
    Number.isFinite(result.elapsedMs) && `${Math.round(result.elapsedMs)} ms`,
  ].filter(Boolean);
  if (footer.length) lines.push(footer.join(" · "));
  if (Array.isArray(stats?.failures)) {
    for (const failure of stats.failures) {
      const text = findText(failure);
      if (text) lines.push(text);
    }
  }
  if (error && !lines.includes(error)) lines.push(error);
}

function findRow(item) {
  const { input, output, query, content: body } = item.detail ?? {};
  const result = output?.details;
  const title =
    findText(input?.query) ||
    findText(result?.query) ||
    findText(query) ||
    findText(item.metadata?.intent);
  const path = findText(input?.path) || findText(result?.scopePath);
  const keywords = Array.isArray(input?.grep_keywords)
    ? input.grep_keywords.filter((s) => typeof s === "string").join(" · ")
    : "";
  return {
    kind: "tool",
    tool: item.name,
    toolType: item.detail?.type,
    displayName: "Find",
    callId: item.callId,
    title: title || "Find",
    intent: title,
    status: item.status,
    detail: [path, keywords].filter(Boolean).join("\n"),
    text: findOutput(output ?? body, result, findText(item.error)),
  };
}

function toolRow(item) {
  if (item.name === "find") return findRow(item);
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
      return { ...userMessage(item), messageId: item.messageId };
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

function incompleteTail(page, previousMax) {
  const { maxSeq } = page.window;
  if (page.hasNewer || (maxSeq && page.endCursor?.seq !== maxSeq)) return true;
  if (previousMax != null && maxSeq < previousMax) return true;
  if (page.entries.length) return page.entries[0].seqStart !== page.startCursor?.seq;
  return page.hasOlder || (maxSeq && !page.retirements?.length);
}

function hasGap(buffer, page) {
  let through = page.window.maxSeq;
  for (const { event, epoch, seq } of buffer) {
    if (event.type !== "timeline") continue;
    if (epoch !== page.epoch || seq == null || seq > through + 1) return true;
    through = Math.max(through, seq);
  }
  return false;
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

  constructor(id, client, emit, error, resume) {
    this.id = id;
    this.resume = resume;
    this.emit = (event) => emit({ id, ...event });
    this.error = (cause, command = "open") => error(cause, { type: command, id });
    this.timeline = client.agents.ref(id).timeline;
    this.subscribe();
  }

  subscribe() {
    this.subscription = this.timeline.subscribe((message) => this.receive(message));
    this.refresh();
  }

  async before(cursor) {
    const page = await this.timeline.refetch({
      direction: "before",
      cursor,
      projection: "projected",
      limit: PAGE_SIZE,
    });
    if (page.reset || page.epoch !== cursor.epoch) return null;
    if (
      !page.startCursor ||
      page.entries[0]?.seqStart !== page.startCursor.seq ||
      page.startCursor.seq >= cursor.seq ||
      page.endCursor?.seq !== cursor.seq - 1
    ) {
      throw new Error("Incomplete earlier conversation history");
    }
    return page;
  }

  async restoredWindow(page, revision) {
    const resume = this.resume?.epoch === page.epoch ? this.resume : null;
    if (incompleteTail(page, resume && (this.bounds?.maxSeq ?? resume.maxSeq))) {
      throw new Error("Incomplete conversation history");
    }
    let first = page;
    const pages = [page.entries];
    const oldest = resume?.seq ?? Infinity;
    while (first.hasOlder && first.startCursor.seq > oldest) {
      const earlier = await this.before(first.startCursor);
      if (this.revision !== revision || !earlier) return null;
      pages.push(earlier.entries);
      first = earlier;
    }
    return { first, entries: pages.length === 1 ? page.entries : pages.toReversed().flat() };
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
      // Limits count projected rows, not source events. Even an uncapped tail of
      // the previous size drops the reader's anchor when the hidden chat grows.
      const restored = await this.restoredWindow(page, revision);
      if (this.revision !== revision) return;
      if (!restored) return this.refresh();
      const { first, entries } = restored;
      // Check for a missed event before installing any new state. In particular,
      // replay must not queue deltas against a snapshot the tab never received.
      if (hasGap(this.buffer, page)) return this.refresh();
      // Publish one contiguous snapshot. A rewind can legitimately remove the
      // old anchor without changing the epoch, including retiring every row.
      this.projection = new TimelineProjection(entries);
      this.epoch = page.epoch;
      this.bounds = page.window;
      this.cursor = first.startCursor;
      this.hasMore = first.hasOlder;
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
      if (this.revision === revision) {
        this.olderRequested = false;
        this.error(cause, this.resume ? "refresh" : "open");
      }
    } finally {
      if (this.revision === revision) {
        this.buffer = null;
        this.loading = false;
        if (this.olderRequested) {
          this.olderRequested = false;
          this.older();
        }
      }
    }
  }

  entries() {
    return this.projection.selectPage({ direction: "tail", bounds: this.bounds }).entries;
  }

  async older() {
    // A retained history button is clickable while a tab is resubscribing.
    if (this.buffer) {
      this.olderRequested = true;
      return;
    }
    if (!this.bounds && this.resume) {
      this.olderRequested = true;
      return this.refresh();
    }
    if (this.loading || !this.hasMore || !this.cursor) return;
    const revision = this.revision;
    this.loading = true;
    try {
      const page = await this.before(this.cursor);
      if (revision !== this.revision) return;
      if (!page) return this.refresh();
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
        this.cursor ??= { epoch, seq };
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
        questions:
          request.kind === "question" && Array.isArray(request.input?.questions)
            ? request.input.questions
            : undefined,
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
    // The native tab owns this small checkpoint for exactly as long as it
    // retains the rendered rows. Hidden tabs keep no subscription or JS cache.
    const checkpoint = type === "history" || this.pending.size > 0;
    const resume = checkpoint
      ? this.cursor && { ...this.cursor, maxSeq: this.bounds.maxSeq }
      : undefined;
    this.emit({
      type,
      epoch: this.epoch,
      resume,
      rows: Array.from(entries, (entry) => this.row(entry)),
      hasMore: this.hasMore,
      running: Boolean(this.active),
      turnId: this.active?.turnId,
      elapsed: this.startedAt == null ? undefined : formatDuration(Date.now() - this.startedAt),
    });
    if (checkpoint) this.resume = resume;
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
