import { useEffect, useState, type ReactNode } from "react";
import { Freeze } from "react-freeze";
import { useRetainedPanelActive } from "@/components/retained-panel";

// One budget across all panes and workspaces in this window. Only the evicted
// chat needs a render. Hidden chats still stop consuming stream chunks.
const recentChats = new Set<() => void>();
const MAX_RECENT_CHATS = 8;

export function RetainedChatContent({ children }: { children: ReactNode }) {
  const active = useRetainedPanelActive();
  const [frozen, setFrozen] = useState(!active);
  useEffect(() => {
    if (active) {
      setFrozen(false);
      return;
    }
    if (frozen) return;
    const freeze = () => setFrozen(true);
    recentChats.add(freeze);
    if (recentChats.size > MAX_RECENT_CHATS) {
      const oldest = recentChats.values().next().value;
      if (oldest) {
        recentChats.delete(oldest);
        oldest();
      }
    }
    return () => {
      recentChats.delete(freeze);
    };
  }, [active, frozen]);

  return <Freeze freeze={!active && frozen}>{children}</Freeze>;
}
