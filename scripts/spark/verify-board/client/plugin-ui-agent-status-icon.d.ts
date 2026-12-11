// AgentStatusIcon ships in the Dvitash/paseo fork (branch plugin-agent-status) after npm
// @getpaseo/plugin 0.20.3. Delete this file once the devDependency includes it.
import type { ComponentType } from "react";
import type { AgentRef } from "@getpaseo/plugin/client";

declare module "@getpaseo/plugin/client/ui" {
  export interface AgentStatusIconProps {
    agent: AgentRef;
    size?: number;
    selected?: boolean;
  }
  export const AgentStatusIcon: ComponentType<AgentStatusIconProps>;
}
