import { createContext, useContext, useMemo, type CSSProperties } from "react";
import { useSettings } from "@/hooks/use-settings";
import { useSessionStore } from "@/stores/session-store";
import type { ChatColumnRailSurfaceProps, ChatOutlineRailState } from "./index";

export type { ChatColumnRailSurfaceProps, ChatOutlineRailState };

const DISABLED_CHAT_OUTLINE_RAIL: ChatOutlineRailState = Object.freeze({ enabled: false });

const SURFACE_STYLE: CSSProperties = {
  display: "flex",
  flexDirection: "column",
  flex: 1,
  minWidth: 0,
  minHeight: 0,
};

const ChatOutlineRailContext = createContext<ChatOutlineRailState>(DISABLED_CHAT_OUTLINE_RAIL);

// The outline rail overlays the chat's scrollbar, so no chat surface reserves a gutter for it.
export const CHAT_COLUMN_RAIL_DATASET: Record<string, string> | undefined = undefined;

/** Pane-level owner of the chat outline flag on web. */
export function ChatColumnRailSurface({ serverId, children }: ChatColumnRailSurfaceProps) {
  const chatOutlineEnabled = useSettings((settings) => settings.chatOutlineEnabled);
  const supportsChatOutline = useSessionStore(
    (state) => state.sessions[serverId]?.serverInfo?.features?.agentTimelinePromptIndex === true,
  );
  const enabled = supportsChatOutline && chatOutlineEnabled;
  const outlineRail = useMemo<ChatOutlineRailState>(
    () => (enabled ? { enabled } : DISABLED_CHAT_OUTLINE_RAIL),
    [enabled],
  );

  return (
    <ChatOutlineRailContext.Provider value={outlineRail}>
      <div style={SURFACE_STYLE}>{children}</div>
    </ChatOutlineRailContext.Provider>
  );
}

export function useChatOutlineRail(): ChatOutlineRailState {
  return useContext(ChatOutlineRailContext);
}
