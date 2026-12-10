import type { AgentStatusIconProps } from "@getpaseo/plugin/client/ui";
import { useAgentDescriptor } from "@/agent-presentation";
import { PanelStatusIcon } from "@/components/panel-status-icon";

/**
 * The agent tab's icon for a plugin: the same descriptor (`useAgentDescriptor`) and the same
 * drawing (`PanelStatusIcon`) as the workspace tab bar. Plugin sidebar views sit on the sidebar
 * surface, and their selected rows fill with `surface2`.
 */
export function AgentStatusIcon({ agent, size = 14, selected = false }: AgentStatusIconProps) {
  const descriptor = useAgentDescriptor(
    { kind: "agent", agentId: agent.id },
    { serverId: agent.hostId },
  );
  return (
    <PanelStatusIcon
      icon={descriptor.icon}
      statusBucket={descriptor.statusBucket}
      active={selected}
      size={size}
      backdrop={selected ? "surface2" : "surfaceSidebar"}
    />
  );
}
