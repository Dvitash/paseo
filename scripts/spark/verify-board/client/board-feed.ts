import { useSubscription, type PluginSubscriptionState } from "@getpaseo/plugin/client";
import { useEffect, useRef, useState } from "react";
import type { BoardsEvent } from "../shared/board";
import { boardWatch } from "../shared/rpc";
import { DeltaDecoder } from "../shared/wire";

// The sidebar already receives all projects. Seed a newly opened screen from that
// snapshot while its focused subscription brings in the detailed activity.
export const boardSnapshotKey = ["verify-board", "sidebar-snapshot"] as const;

const RETRY_MS = 3000;

// The board feed, reopened whenever the daemon closes it. A plugin reload or daemon restart ends
// every subscription and the host never reopens one, so a view mounted for good (the sidebar)
// would otherwise keep its last boards forever. It travels as deltas (shared/wire.ts); one that
// does not fit what this view has reopens the feed, which starts with every board whole.
export function useBoardFeed(
  focus: string | null,
  onEvent: (event: BoardsEvent) => void,
): PluginSubscriptionState {
  const [attempt, setAttempt] = useState(0);
  const decoder = useRef(new DeltaDecoder());
  const state = useSubscription(boardWatch, { focus, attempt, delta: true }, (event) => {
    if (!("delta" in event)) return onEvent(event);
    const boards = decoder.current.apply(event);
    if (boards) onEvent(boards);
    else setAttempt((n) => n + 1);
  });
  const down = state.status === "closed" || state.status === "error";
  useEffect(() => {
    if (!down) return;
    const timer = setTimeout(() => setAttempt((n) => n + 1), RETRY_MS);
    return () => clearTimeout(timer);
  }, [down, attempt]);
  return state;
}
