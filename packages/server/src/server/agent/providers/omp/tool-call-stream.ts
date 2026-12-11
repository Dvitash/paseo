import { parsePartialJsonObject } from "../partial-json.js";
import type { OmpAgentMessage, OmpAssistantMessageEvent } from "./rpc-types.js";

// omp streams each tool call's arguments as JSON text (`toolcall_delta`) while the model writes
// them, and only parses complete string values into the message's `arguments`. For the tools whose
// arguments are worth watching as they are written (a file's content, an edit's ops), this keeps
// each call's text and reads the arguments so far, including the string still being written.

export interface StreamedToolCall {
  id: string;
  toolName: string;
  args: Record<string, unknown>;
  /** The argument still being written (the last one read), or null once the JSON is complete. */
  writing: string | null;
}

interface StreamingCall {
  id: string;
  toolName: string;
  json: string;
}

export class OmpToolCallStream {
  private readonly calls = new Map<number, StreamingCall>();

  /** The call's arguments so far when `event` added to a streamed call's text, else null. */
  update(
    event: OmpAssistantMessageEvent,
    message: OmpAgentMessage | undefined,
  ): StreamedToolCall | null {
    const index = event.contentIndex;
    if (typeof index !== "number") return null;
    switch (event.type) {
      case "toolcall_start": {
        const block = message?.role === "assistant" ? message.content[index] : undefined;
        if (
          block?.type === "toolCall" &&
          block.id &&
          (block.name === "write" || block.name === "edit")
        ) {
          this.calls.set(index, { id: block.id, toolName: block.name, json: "" });
        } else {
          this.calls.delete(index);
        }
        return null;
      }
      case "toolcall_delta": {
        const call = this.calls.get(index);
        if (!call || !event.delta) return null;
        call.json += event.delta;
        const parsed = parsePartialJsonObject(call.json, { partialValues: true });
        if (!parsed) return null;
        return {
          id: call.id,
          toolName: call.toolName,
          args: parsed.value,
          writing: parsed.complete ? null : (Object.keys(parsed.value).at(-1) ?? null),
        };
      }
      case "toolcall_end":
        this.calls.delete(index);
        return null;
      default:
        return null;
    }
  }

  reset(): void {
    this.calls.clear();
  }
}

/**
 * The arguments to show for a streamed call, or null until they name what the call works on: a
 * write's whole path (its content defaults to empty), an edit's whole path or its patch input.
 */
export function streamedToolArgs(call: StreamedToolCall): Record<string, unknown> | null {
  const { args, writing } = call;
  const path = typeof args.path === "string" && args.path && writing !== "path" ? args.path : null;
  if (call.toolName === "write") {
    if (!path) return null;
    return { ...args, content: typeof args.content === "string" ? args.content : "" };
  }
  return path || typeof args.input === "string" ? args : null;
}
