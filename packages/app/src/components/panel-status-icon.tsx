import type { ComponentType, ReactElement } from "react";
import { StyleSheet } from "react-native-unistyles";
import { StatusIcon } from "@/components/status-icon";
import type { PanelIconProps } from "@/panels/panel-registry";
import type { SidebarStateBucket } from "@/utils/sidebar-agent-state";
import type { SurfaceBackdrop } from "@/styles/surface-backdrop";

interface PanelStatusIconProps {
  icon: ComponentType<PanelIconProps>;
  statusBucket: SidebarStateBucket | null;
  active?: boolean;
  size?: number;
  strokeWidth?: number;
  statusDotBorderColor?: string;
  /** The surface the icon sits on, so the running ring can knock out of it. */
  backdrop: SurfaceBackdrop;
}

/**
 * A panel descriptor's icon with its status mark. The workspace tab bar and the plugin kit's
 * `AgentStatusIcon` both draw through it, so an agent looks the same everywhere.
 */
export function PanelStatusIcon({
  icon: Icon,
  statusBucket,
  active = false,
  size = 14,
  strokeWidth,
  statusDotBorderColor,
  backdrop,
}: PanelStatusIconProps): ReactElement {
  const iconColor = active ? styles.iconActive.color : styles.iconInactive.color;
  return (
    <StatusIcon
      statusBucket={statusBucket}
      size={size}
      statusDotBorderColor={statusDotBorderColor}
      backdrop={backdrop}
    >
      <Icon size={size} color={iconColor} strokeWidth={strokeWidth} />
    </StatusIcon>
  );
}

const styles = StyleSheet.create((theme) => ({
  iconActive: {
    color: theme.colors.foreground,
  },
  iconInactive: {
    color: theme.colors.foregroundMuted,
  },
}));
