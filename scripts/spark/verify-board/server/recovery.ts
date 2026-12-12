import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { dirname } from "node:path";
import type { PluginServerContext } from "@getpaseo/plugin/server";

interface Incident {
  id: string;
  agentId: string;
  name: string;
  repo: string | null;
  hub?: string;
  reason: string;
  at: string;
  attempts: number;
  status: "pending" | "checking" | "recovered" | "exhausted";
}

interface Receipt {
  id: string;
  hub?: "crash" | "recovered" | "exhausted";
  user?: boolean;
}

// Only client feeds get a blocked card. An orchestrator interprets a blocked
// card as a request to intervene and might otherwise undo the retry limit.
export function clientSlice(slice: Record<string, unknown>) {
  const recovery = slice.recovery as Incident | undefined;
  if (slice.merged || slice.status !== "working" || recovery?.status !== "exhausted") return slice;
  return {
    ...slice,
    status: "blocked",
    note: `${recovery.attempts} restarts failed: ${recovery.reason}. Automatic recovery stopped. Open the chat to continue.`,
  };
}

// The daemon owns the retry budget. Only observe it, even when the plugin restarts.
// Advance each channel independently, after acceptance; a missing hub or a rate
// limit must not swallow the other notification or replay one already delivered.
export async function reportRecoveries(
  events: Incident[],
  file: string,
  notifications: PluginServerContext["notifications"],
  sendHub: (agent: string, text: string) => Promise<void>,
) {
  if (!events.length) return;
  let receipts: Record<string, Receipt> = {};
  try {
    receipts = JSON.parse(await readFile(file, "utf8"));
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
  }
  const save = async () => {
    await mkdir(dirname(file), { recursive: true });
    const temp = `${file}.${process.pid}.tmp`;
    await writeFile(temp, JSON.stringify(receipts));
    await rename(temp, file);
  };
  for (const e of events) {
    const previous = receipts[e.agentId];
    const seen: Receipt = previous?.id === e.id ? previous : { id: e.id };
    receipts[e.agentId] = seen;
    const name = [e.repo, e.name].filter(Boolean).join("/");
    const reason = e.reason.replace(/\s+/g, " ").slice(0, 400);
    if (e.status === "exhausted" && !seen.user) {
      try {
        const result = await notifications.send({
          title: `Agent stopped: ${name}`.slice(0, 120),
          body: `${e.attempts} restarts failed. ${reason} Open the chat to decide how to continue.`,
          open: { type: "agent", agentId: e.agentId },
          key: `recovery:${e.id}`,
        });
        if (result.status !== "rate_limited") {
          seen.user = true;
          await save();
        }
      } catch (error) {
        console.error("verify-board: crash alert failed", e.agentId, error);
      }
    }
    const phase = e.status === "pending" || e.status === "checking" ? "crash" : e.status;
    if (!e.hub || seen.hub === phase) continue;
    let outcome: string;
    if (phase === "exhausted") {
      outcome = `${e.attempts} restarts failed. Automatic recovery stopped; only the user may continue it.`;
    } else if (phase === "recovered") {
      outcome = `Paseo confirmed progress after ${e.attempts} restart(s).`;
    } else {
      outcome = `Paseo is recovering the same session (attempts started: ${e.attempts}/2). Progress not yet confirmed.`;
    }
    try {
      await sendHub(
        e.hub,
        `Verify board: ${name} crashed at ${e.at} (agent ${e.agentId}). ` +
          `Reported reason: ${JSON.stringify(reason)}. ${outcome} ` +
          "Investigate the cause if useful. Do not retry, message, reload or replace the agent to continue this turn.",
      );
      seen.hub = phase;
      await save();
    } catch (error) {
      console.error("verify-board: hub crash notice failed", e.agentId, error);
    }
  }
}
