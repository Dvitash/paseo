import type { AgentStreamEvent } from "../../agent-sdk-types.js";
import { OmpHistoryMapper } from "./message-history.js";
import { OMP_HISTORY_MAPPER_HOOKS } from "./history-hooks.js";
import type { OmpRuntimeSession } from "./runtime.js";
import { formatOmpSubagentTitle } from "./subagent-title.js";
import type { OmpSubagentLifecyclePayload, OmpSubagentProgressPayload } from "./rpc-types.js";

interface OmpSubagentState {
  title: string;
  description: string | null;
  resolvedModel: string | null;
  toolCallId: string | null;
  status: "running" | "completed" | "failed" | "canceled";
  /** Created on the first transcript page, once the blob directory is known. */
  mapper: OmpHistoryMapper | null;
  /** Session-file offset of the first transcript line not read yet. */
  nextByte: number;
  pulling: boolean;
  /** Set while a pull is in flight to read again once it lands. */
  stale: boolean;
}

export interface OmpSubagentTranscriptSink {
  blobDirectory(): Promise<string | undefined>;
  publish(events: AgentStreamEvent[]): void;
}

export class OmpSubagentIndex {
  private readonly statesByParent = new WeakMap<object, Map<string, OmpSubagentState>>();

  handleLifecycle(parent: object, payload: OmpSubagentLifecyclePayload): AgentStreamEvent[] {
    const state = this.stateFor(parent, payload.id, payload.agent);
    state.title = payload.agent || state.title;
    state.description = payload.description ?? state.description;
    state.toolCallId = payload.parentToolCallId ?? state.toolCallId;
    state.status = mapLifecycleStatus(payload.status);
    return [this.upsert(payload.id, state.status, state)];
  }

  handleProgress(parent: object, payload: OmpSubagentProgressPayload): AgentStreamEvent[] {
    const id = payload.progress.id;
    const state = this.stateFor(parent, id, payload.agent);
    state.title = payload.agent || state.title;
    state.description = payload.progress.description ?? payload.assignment ?? state.description;
    if (payload.progress.resolvedModel?.trim()) {
      state.resolvedModel = payload.progress.resolvedModel;
    }
    state.toolCallId = payload.parentToolCallId ?? state.toolCallId;
    state.status = mapProgressStatus(payload.progress.status);
    return [this.upsert(id, state.status, state)];
  }

  /**
   * Reads the subagent's new transcript messages from its session file and publishes them.
   * Pulling replaces OMP's `events` subscription, which forwards every subagent event, base64
   * images included, and can outrun the daemon until OMP's output spool overflows and it exits.
   * Calls made during a pull coalesce into one more pull.
   */
  async syncTranscript(
    parent: OmpRuntimeSession,
    id: string,
    sink: OmpSubagentTranscriptSink,
  ): Promise<void> {
    const states = this.statesByParent.get(parent);
    const state = states?.get(id);
    if (!state) return;
    if (state.pulling) {
      state.stale = true;
      return;
    }
    state.pulling = true;
    try {
      do {
        state.stale = false;
        const page = await parent.getSubagentMessages({ subagentId: id, fromByte: state.nextByte });
        if (page.reset) state.mapper = null;
        state.mapper ??= new OmpHistoryMapper(
          "omp",
          [],
          OMP_HISTORY_MAPPER_HOOKS,
          undefined,
          await sink.blobDirectory(),
        );
        state.nextByte = page.nextByte;
        const mapped = await state.mapper.mapMessages(page.messages);
        // `clear` drops a replaced or closed runtime's subagents; their pages are stale.
        if (this.statesByParent.get(parent) !== states) return;
        sink.publish(
          mapped.flatMap((event) =>
            event.type === "timeline"
              ? [
                  {
                    type: "provider_subagent" as const,
                    provider: "omp",
                    event: {
                      type: "timeline" as const,
                      id,
                      item: event.item,
                      ...(event.timestamp ? { timestamp: event.timestamp } : {}),
                    },
                  },
                ]
              : [],
          ),
        );
      } while (state.stale);
    } finally {
      state.pulling = false;
    }
  }

  terminalizeRunning(parent: object): AgentStreamEvent[] {
    const states = this.statesByParent.get(parent);
    if (!states) {
      return [];
    }
    const events: AgentStreamEvent[] = [];
    for (const [id, state] of states) {
      if (state.status !== "running") {
        continue;
      }
      state.status = "canceled";
      events.push(this.upsert(id, state.status, state));
    }
    return events;
  }

  clear(parent: object): void {
    this.statesByParent.delete(parent);
  }

  private stateFor(parent: object, id: string, title: string): OmpSubagentState {
    const states = this.statesByParent.get(parent) ?? new Map<string, OmpSubagentState>();
    const existing = states.get(id);
    if (existing) return existing;
    const state: OmpSubagentState = {
      title,
      description: null,
      resolvedModel: null,
      toolCallId: null,
      status: "running",
      mapper: null,
      nextByte: 0,
      pulling: false,
      stale: false,
    };
    states.set(id, state);
    this.statesByParent.set(parent, states);
    return state;
  }

  private upsert(
    id: string,
    status: "running" | "completed" | "failed" | "canceled",
    state: OmpSubagentState,
  ): AgentStreamEvent {
    return {
      type: "provider_subagent",
      provider: "omp",
      event: {
        type: "upsert",
        id,
        title: formatOmpSubagentTitle(state.title, state.resolvedModel),
        description: state.description,
        status,
        toolCallId: state.toolCallId,
      },
    };
  }
}

function mapLifecycleStatus(
  status: OmpSubagentLifecyclePayload["status"],
): "running" | "completed" | "failed" | "canceled" {
  if (status === "started") return "running";
  return status === "aborted" ? "canceled" : status;
}

function mapProgressStatus(
  status: OmpSubagentProgressPayload["progress"]["status"],
): "running" | "completed" | "failed" | "canceled" {
  if (status === "completed" || status === "failed") return status;
  return status === "aborted" ? "canceled" : "running";
}
