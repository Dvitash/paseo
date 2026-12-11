import { PARENT_AGENT_ID_LABEL } from "@getpaseo/protocol/agent-labels";
import { useSessionStore, type Agent } from "@/stores/session-store";

/**
 * `/fork`: the daemon forks the agent's provider session and starts the fork as a new agent in
 * `workspaceId`, labelled as the agent's child so agent lists nest it under the agent. Returns the
 * fork's agent id.
 */
export async function forkAgentSession(input: {
  agent: Agent;
  workspaceId: string;
}): Promise<string> {
  const { agent, workspaceId } = input;
  const client = useSessionStore.getState().sessions[agent.serverId]?.client;
  if (!client) {
    throw new Error("This host is disconnected");
  }
  const sessionHandle = agent.persistence?.nativeHandle;
  if (!sessionHandle) {
    throw new Error("This chat has no saved session to fork yet");
  }
  const fork = await client.importAgent({
    providerId: agent.provider,
    providerHandleId: sessionHandle,
    cwd: agent.cwd,
    workspaceId,
    labels: { [PARENT_AGENT_ID_LABEL]: agent.id },
    fork: true,
  });
  return fork.id;
}
