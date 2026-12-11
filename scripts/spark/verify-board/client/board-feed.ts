import { useSubscription, type PluginSubscriptionState } from "@getpaseo/plugin/client";
import { useEffect, useState } from "react";
import type { BoardsEvent } from "../shared/board";
import { boardWatch } from "../shared/rpc";

// The sidebar already receives all projects. Seed a newly opened screen from that
// snapshot while its focused subscription brings in the detailed activity.
export const boardSnapshotKey = ["verify-board", "sidebar-snapshot"] as const;

const RETRY_MS = 3000;

// The board feed, reopened whenever the daemon closes it. A plugin reload or daemon restart ends
// every subscription and the host never reopens one, so a view mounted for good (the sidebar)
// would otherwise keep its last boards forever.
export function useBoardFeed(
  focus: string | null,
  onEvent: (event: BoardsEvent) => void,
): PluginSubscriptionState {
  const [attempt, setAttempt] = useState(0);
  const state = useSubscription(boardWatch, { focus, attempt }, onEvent);
  const down = state.status === "closed" || state.status === "error";
  useEffect(() => {
    if (!down) return;
    const timer = setTimeout(() => setAttempt((n) => n + 1), RETRY_MS);
    return () => clearTimeout(timer);
  }, [down, attempt]);
  return state;
}
