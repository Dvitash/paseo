import { useSyncExternalStore } from "react";
import { getIsElectron, isWeb } from "@/constants/platform";
import { storeFetchedAgentDetail } from "@/panels/agent-detail";
import { getHostRuntimeStore } from "@/runtime/host-runtime";
import { selectVisibleAgentIds } from "@/screens/workspace/visible-agent-ids";
import { selectAgentTimelineState, useSessionStore } from "@/stores/session-store";
import {
  collectAllTabs,
  selectExplorerSidebarPaneId,
  useWorkspaceLayoutStore,
} from "@/stores/workspace-layout-store";
import { workspaceTabTargetsEqual } from "@/workspace-tabs/identity";
import { buildWorkspaceTabPersistenceKey, type WorkspaceTabTarget } from "@/workspace-tabs/model";

/** Long enough that a pointer sweeping across a list does not prefetch every row it crosses. */
export const HOVER_INTENT_DELAY_MS = getIsElectron() ? 24 : 80;

/**
 * One viewer of the timeline sync per host: the chats the pointer last rested on. They catch up
 * like a chat on screen, so opening one shows its history without a round trip.
 */
const HOVER_VIEWER_SOURCE_ID = "hover-prefetch";

/** Loads each agent the way its panel would on mount, then keeps its timeline catching up. */
function prefetchAgentTimelines(serverId: string, agentIds: string[]): void {
  if (!serverId || agentIds.length === 0) return;
  const runtime = getHostRuntimeStore();
  const session = useSessionStore.getState().sessions[serverId];
  const client = runtime.getClient(serverId);
  for (const agentId of agentIds) {
    void runtime.prepareAgentTimeline(serverId, agentId).catch(() => undefined);
    // Agents outside the host's directory load by id. The panel does that in an effect, which a
    // pre-rendered tab does not run.
    if (client && !session?.agents.has(agentId) && !session?.agentDetails.has(agentId)) {
      void fetchAgentDetail(client, serverId, agentId).catch(() => undefined);
    }
  }
  session?.viewedTimelineSync?.replaceVisibleAgentIds(HOVER_VIEWER_SOURCE_ID, agentIds);
}

async function fetchAgentDetail(
  client: NonNullable<ReturnType<ReturnType<typeof getHostRuntimeStore>["getClient"]>>,
  serverId: string,
  agentId: string,
): Promise<void> {
  const result = await client.fetchAgent({ agentId });
  if (result) storeFetchedAgentDetail({ serverId, result });
}

let prewarmedTab: { workspaceKey: string; tabId: string } | null = null;
const prewarmListeners = new Set<() => void>();

function prewarmTab(workspaceKey: string, tabId: string): void {
  if (prewarmedTab?.workspaceKey === workspaceKey && prewarmedTab.tabId === tabId) return;
  prewarmedTab = { workspaceKey, tabId };
  for (const listener of prewarmListeners) listener();
}

function subscribePrewarmedTab(listener: () => void): () => void {
  prewarmListeners.add(listener);
  return () => prewarmListeners.delete(listener);
}

/** The tab of this workspace the pointer last rested on, which its pane pre-renders. */
export function usePrewarmedTabId(
  workspaceKey: string | null,
  mounted: ReadonlySet<string>,
): string | null {
  return useSyncExternalStore(
    subscribePrewarmedTab,
    () =>
      workspaceKey !== null &&
      prewarmedTab?.workspaceKey === workspaceKey &&
      !mounted.has(prewarmedTab.tabId)
        ? prewarmedTab.tabId
        : null,
    () => null,
  );
}

/** Longest a hover waits for a chat's data before it gives up pre-rendering the chat's tab. */
const PREWARM_DATA_TIMEOUT_MS = 5_000;
let prewarmRequest = 0;

/**
 * Resolves once the panel of `agentId` would render its chat rather than a loading state. A hidden
 * Activity runs no effects, so its store subscriptions are not live: a tree rendered earlier keeps
 * its spinner until revealed, and revealing it renders the whole chat on click.
 */
async function whenAgentChatReady(serverId: string, agentId: string): Promise<boolean> {
  const isReady = () => {
    const session = useSessionStore.getState().sessions[serverId];
    if (!session?.viewedTimelineSync) return false;
    if (!session.agents.has(agentId) && !session.agentDetails.has(agentId)) return false;
    const timeline = selectAgentTimelineState(session, agentId);
    const { status } = timeline;
    // The visible panel can show these rows while the host confirms freshness.
    if (getIsElectron() && status !== "cold" && timeline.items.length > 0) return true;
    return (
      (status === "synced" || status === "painted") &&
      session.viewedTimelineSync.getAgentTimelineStatus(agentId) === "ready"
    );
  };
  const deadline = Date.now() + PREWARM_DATA_TIMEOUT_MS;
  while (!isReady()) {
    const remaining = deadline - Date.now();
    if (remaining <= 0) return false;
    await nextSessionChange(serverId, remaining);
  }
  return true;
}

/** Resolves on the next change to the session or its timeline sync, or after `timeoutMs`. */
async function nextSessionChange(serverId: string, timeoutMs: number): Promise<void> {
  let wake = () => {};
  const changed = new Promise<void>((resolve) => {
    wake = resolve;
  });
  const sync = useSessionStore.getState().sessions[serverId]?.viewedTimelineSync;
  const stopSession = useSessionStore.subscribe(() => wake());
  const stopSync = sync?.subscribe(() => wake());
  const timer = setTimeout(() => wake(), timeoutMs);
  try {
    await changed;
  } finally {
    clearTimeout(timer);
    stopSession();
    stopSync?.();
  }
}

async function prewarmTabWhenChatReady(input: {
  serverId: string;
  agentId: string;
  workspaceKey: string;
  tabId: string;
  request: number;
}): Promise<void> {
  const ready = await whenAgentChatReady(input.serverId, input.agentId);
  if (ready && input.request === prewarmRequest) prewarmTab(input.workspaceKey, input.tabId);
}

/**
 * Something that opens `target` in a workspace has the pointer on it: fetch the chat and, on the
 * web, pre-render its tab once the chat's data is in, when the workspace already has the tab. Only
 * the web pre-renders: it needs a pointer, and a hidden Activity hides with display:none.
 */
export function prefetchWorkspaceTarget(input: {
  serverId: string;
  workspaceId: string;
  target: WorkspaceTabTarget;
  tabId?: string;
}): void {
  const workspaceKey = buildWorkspaceTabPersistenceKey(input);
  if (!workspaceKey) return;
  const { target } = input;
  if (target.kind === "agent") prefetchAgentTimelines(input.serverId, [target.agentId]);
  if (!isWeb) return;
  const tabId = input.tabId ?? findTabId(workspaceKey, target);
  if (!tabId) return;
  const request = ++prewarmRequest;
  if (target.kind !== "agent") {
    prewarmTab(workspaceKey, tabId);
    return;
  }
  void prewarmTabWhenChatReady({
    serverId: input.serverId,
    agentId: target.agentId,
    workspaceKey,
    tabId,
    request,
  });
}

function findTabId(workspaceKey: string, target: WorkspaceTabTarget): string | null {
  const layout = useWorkspaceLayoutStore.getState().layoutByWorkspace[workspaceKey];
  if (!layout) return null;
  return (
    collectAllTabs(layout.root).find((tab) => workspaceTabTargetsEqual(tab.target, target))
      ?.tabId ?? null
  );
}

/** A workspace the pointer rests on: load it and the chats it would show. */
export function prefetchWorkspace(input: { serverId: string; workspaceId: string }): void {
  const workspaceKey = buildWorkspaceTabPersistenceKey(input);
  if (!workspaceKey) return;
  void getHostRuntimeStore()
    .prepareWorkspaceRoute(input.serverId, input.workspaceId)
    .catch(() => undefined);
  const state = useWorkspaceLayoutStore.getState();
  const layout = state.layoutByWorkspace[workspaceKey];
  if (!layout) return;
  prefetchAgentTimelines(
    input.serverId,
    selectVisibleAgentIds({
      layout,
      tabs: collectAllTabs(layout.root),
      routeFocused: true,
      focusedPaneOnly: false,
      explorerPaneId: selectExplorerSidebarPaneId(state, workspaceKey),
    }),
  );
}

let pendingPrefetch: ReturnType<typeof setTimeout> | undefined;

/**
 * Runs `prefetch` once no other call has replaced it for the hover delay, for callers that only
 * report pointer entry (plugin rows): the row the pointer rests on wins.
 */
export function schedulePrefetch(prefetch: () => void): void {
  clearTimeout(pendingPrefetch);
  pendingPrefetch = setTimeout(() => {
    pendingPrefetch = undefined;
    prefetch();
  }, HOVER_INTENT_DELAY_MS);
}

/** A click opens what was about to be prefetched: drop the pending prefetch. */
export function cancelScheduledPrefetch(): void {
  clearTimeout(pendingPrefetch);
  pendingPrefetch = undefined;
}
