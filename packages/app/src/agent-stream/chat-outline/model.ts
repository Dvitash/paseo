import type { AgentTimelinePromptIndexPayload } from "@getpaseo/client/internal/daemon-client";

export type ChatOutlinePrompt = AgentTimelinePromptIndexPayload["prompts"][number];

export function shouldAcceptPromptIndexEpoch(timelineEpoch: string, indexEpoch: string): boolean {
  return timelineEpoch === indexEpoch;
}

export interface ChatOutlineReply {
  seq: number;
  messageId: string;
}

export type ChatOutlineMark =
  | { kind: "prompt"; seq: number; offset: number; index: number; preview: string }
  | { kind: "reply"; seq: number; offset: number; messageId: string };

/**
 * Places every mark on the rail by its timeline position, 0 at the first row and 1 at the
 * newest, the way a scrollbar places its thumb. Prompts come from the complete daemon index;
 * replies only from loaded history, one per turn (its first assistant message).
 */
export function layoutChatOutlineMarks(
  prompts: readonly ChatOutlinePrompt[],
  replies: readonly ChatOutlineReply[],
  latestSeq: number,
): ChatOutlineMark[] {
  if (prompts.length === 0) return [];
  const first = Math.min(prompts[0].seq, replies[0]?.seq ?? Number.POSITIVE_INFINITY);
  const last = Math.max(latestSeq, prompts[prompts.length - 1].seq);
  const span = last - first;
  const offsetOf = (seq: number) => (span <= 0 ? 0 : (seq - first) / span);
  const marks: ChatOutlineMark[] = [];
  let replyIndex = 0;
  for (let index = 0; index < prompts.length; index += 1) {
    const prompt = prompts[index];
    const nextPromptSeq = prompts[index + 1]?.seq ?? Number.POSITIVE_INFINITY;
    marks.push({
      kind: "prompt",
      seq: prompt.seq,
      offset: offsetOf(prompt.seq),
      index,
      preview: prompt.preview,
    });
    while (replyIndex < replies.length && replies[replyIndex].seq <= prompt.seq) replyIndex += 1;
    const reply = replies[replyIndex];
    if (reply && reply.seq < nextPromptSeq) {
      marks.push({
        kind: "reply",
        seq: reply.seq,
        offset: offsetOf(reply.seq),
        messageId: reply.messageId,
      });
    }
  }
  return marks;
}

/**
 * The prompt whose turn the reader is inside: the last indexed prompt at or before the
 * timeline position under the top of the viewport. It reads the complete daemon index,
 * so a prompt outside the loaded window still lights up while its turn is on screen.
 */
export function resolveActivePromptSeq(
  prompts: readonly ChatOutlinePrompt[],
  anchorSeq: number | null,
): number | null {
  if (anchorSeq === null) {
    return null;
  }
  let activeSeq: number | null = null;
  for (const prompt of prompts) {
    if (prompt.seq > anchorSeq) {
      break;
    }
    activeSeq = prompt.seq;
  }
  return activeSeq;
}

export interface ActivePromptSource {
  subscribe: (listener: () => void) => () => void;
  getActiveSeq: () => number | null;
}

export interface ActivePromptPublisher extends ActivePromptSource {
  publish: (seq: number | null) => void;
}

/**
 * The transcript reports its reading position on every scroll frame, far more often than
 * it re-renders. Keeping the active prompt outside React lets the rail subscribe to it
 * without dragging the transcript through a render on each frame.
 */
export function createActivePromptPublisher(): ActivePromptPublisher {
  const listeners = new Set<() => void>();
  let activeSeq: number | null = null;
  return {
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getActiveSeq: () => activeSeq,
    publish(seq) {
      if (seq === activeSeq) {
        return;
      }
      activeSeq = seq;
      for (const listener of listeners) {
        listener();
      }
    },
  };
}
