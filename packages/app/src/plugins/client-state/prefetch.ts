import type { AgentRef, TerminalRef, WorkspaceRef } from "@getpaseo/plugin/client";
import { prefetchWorkspace, prefetchWorkspaceTarget, schedulePrefetch } from "@/hover-prefetch";
import type { createPluginClientStateSource } from "./source";

/** A plugin row under the pointer: once it rests there, load what opening `ref` shows. */
export function prefetchPluginRef(
  ref: WorkspaceRef | AgentRef | TerminalRef,
  state: ReturnType<typeof createPluginClientStateSource>,
): void {
  schedulePrefetch(() => {
    if (ref.kind === "workspace") {
      prefetchWorkspace({ serverId: ref.hostId, workspaceId: ref.id });
      return;
    }
    const entity = ref.kind === "agent" ? state.getAgent(ref) : state.getTerminal(ref);
    if (!entity) return;
    prefetchWorkspaceTarget({
      serverId: ref.hostId,
      workspaceId: entity.workspace.id,
      target:
        ref.kind === "agent"
          ? { kind: "agent", agentId: ref.id }
          : { kind: "terminal", terminalId: ref.id },
    });
  });
}
