import { useCallback, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ImportSessionSheet } from "@/components/import-session-sheet";
import { useNavigateToImportedAgent } from "@/hooks/use-import-session";
import { useHostRuntimeClient } from "@/runtime/host-runtime";

/** Where a resumed session opened: in this workspace, or in the one at its own directory. */
export type ResumedSessionPlacement = "here" | "elsewhere";

interface ResumeSessionSheetInput {
  serverId: string;
  cwd: string | null;
  workspaceId: string | null;
  /** Only this provider's sessions are listed, as omp's own `/resume` lists only omp's. */
  providerId: string | null;
  onResumed: (agentId: string, placement: ResumedSessionPlacement) => void;
}

/**
 * `/resume`: the session picker omp's `/resume` opens. It lists the provider's past sessions in this
 * directory, newest first ("Show all" widens it to the host); typing filters, the arrows move and
 * Enter resumes. The picked session comes back as an agent. One from this workspace reports
 * `"here"` so the caller can put it in the tab; one from another directory reports `"elsewhere"`
 * and then opens in its own workspace.
 */
export function useResumeSessionSheet({
  serverId,
  cwd,
  workspaceId,
  providerId,
  onResumed,
}: ResumeSessionSheetInput): { open: () => void; sheet: ReactNode } {
  const { t } = useTranslation();
  const [visible, setVisible] = useState(false);
  const client = useHostRuntimeClient(serverId);
  const navigateToImportedAgent = useNavigateToImportedAgent(serverId);

  const open = useCallback(() => setVisible(true), []);
  const close = useCallback(() => setVisible(false), []);
  const handleResumedHere = useCallback(
    (agentId: string) => onResumed(agentId, "here"),
    [onResumed],
  );
  const handleResumedElsewhere = useCallback(
    (agent: { id: string; cwd: string }) => {
      onResumed(agent.id, "elsewhere");
      void navigateToImportedAgent(agent);
    },
    [navigateToImportedAgent, onResumed],
  );

  return {
    open,
    sheet: (
      <ImportSessionSheet
        visible={visible}
        client={client}
        serverId={serverId}
        cwd={cwd}
        workspaceId={workspaceId}
        providerId={providerId}
        title={t("importSession.resumeTitle")}
        onClose={close}
        onImportedAgent={handleResumedHere}
        onImported={handleResumedElsewhere}
      />
    ),
  };
}
