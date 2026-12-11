import {
  PREDICTION_PROMPT,
  PREDICTION_PARSER_SOURCE,
  MAX_PREDICTION_CHOICES,
  MAX_PREDICTION_LENGTH,
} from "../../composer-predictions.js";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { z } from "zod";

import type { AgentBackgroundWorkInput } from "../../background-work/index.js";

export const OMP_BACKGROUND_WORK_STATUS_KEY = "paseo:background-work";
export const OMP_COMPOSER_PREDICTIONS_STATUS_KEY = "paseo:next-prompt";

export interface OmpIntegrationExtensionFile {
  path: string;
  cleanup(): Promise<void>;
}

const SAFE_JOB_ID_PATTERN = /^[A-Za-z0-9_.:-]+$/;

const jobSchema = z.object({
  id: z.string(),
  type: z.string(),
  label: z.string(),
  intent: z.string().optional(),
  command: z.string().optional(),
});

const statusSchema = z.object({
  v: z.literal(1),
  jobs: z.array(jobSchema),
});

type OmpBackgroundJob = z.infer<typeof jobSchema>;

const composerPredictionsStatusSchema = z.object({
  v: z.literal(1),
  choices: z
    .array(z.string().trim().min(1).max(MAX_PREDICTION_LENGTH))
    .min(1)
    .max(MAX_PREDICTION_CHOICES),
});

function renderExtension(systemPrompt: string | undefined): string {
  return `const STATUS_KEY = ${JSON.stringify(OMP_BACKGROUND_WORK_STATUS_KEY)};
const PREDICTION_STATUS_KEY = ${JSON.stringify(OMP_COMPOSER_PREDICTIONS_STATUS_KEY)};
const PREDICTION_PROMPT = ${JSON.stringify(PREDICTION_PROMPT)};
// OMP's default \`composer.predictionTimeoutMs\`.
const PREDICTION_TIMEOUT_MS = 15000;
const POLL_INTERVAL_MS = 250;
${PREDICTION_PARSER_SOURCE}
export default function paseoIntegration(pi) {
  let ctx;
  let timer;
  let lastText;
  // The in-flight prediction side turn, and the context that published the shown prediction.
  let prediction;
  let predictionCtx;

  function clearPrediction() {
    prediction?.abort();
    prediction = undefined;
    const shownIn = predictionCtx;
    predictionCtx = undefined;
    if (!shownIn) return;
    try {
      shownIn.ui.setStatus(PREDICTION_STATUS_KEY, undefined);
    } catch {
      // Prediction display must never break the OMP session.
    }
  }

  function finalAssistant(messages) {
    if (!Array.isArray(messages)) return undefined;
    for (let i = messages.length - 1; i >= 0; i--) {
      if (messages[i]?.role === "assistant") return messages[i];
    }
    return undefined;
  }

  // Like OMP's TUI: predict only after a run that settled with a reply, not one that will go on,
  // failed, or was stopped.
  function shouldPredict(event, sessionCtx) {
    if (event.willContinue === true) return false;
    if (typeof sessionCtx?.runEphemeralTurn !== "function") return false;
    // A subagent's "user" is its parent agent, not the person at the composer.
    if (sessionCtx.agent?.kind === "sub") return false;
    const last = finalAssistant(event.messages);
    return last !== undefined && last.stopReason !== "error" && last.stopReason !== "aborted";
  }

  function startPrediction(sessionCtx) {
    clearPrediction();
    const abort = new AbortController();
    prediction = abort;
    const deadline = setTimeout(() => abort.abort(), PREDICTION_TIMEOUT_MS);
    deadline.unref?.();
    // Not awaited: the side turn must never hold up the run's end.
    Promise.resolve()
      .then(() =>
        sessionCtx.runEphemeralTurn({
          promptText: PREDICTION_PROMPT,
          minimizeEffort: true,
          purpose: "composer-prediction",
          signal: abort.signal,
        }),
      )
      .then((result) => {
        if (prediction !== abort || abort.signal.aborted) return;
        const choices = parseComposerPredictions(result?.replyText);
        if (!choices) return;
        sessionCtx.ui.setStatus(PREDICTION_STATUS_KEY, JSON.stringify({ v: 1, choices }));
        predictionCtx = sessionCtx;
      })
      .catch(() => {
        // A failed, cancelled or timed-out prediction offers nothing.
      })
      .finally(() => {
        clearTimeout(deadline);
        if (prediction === abort) prediction = undefined;
      });
  }

  function stop() {
    clearInterval(timer);
    timer = undefined;
    ctx = undefined;
    lastText = undefined;
    clearPrediction();
  }

  function publish() {
    try {
      const running = ctx.getAsyncJobSnapshot()?.running ?? [];
      const jobs = running.map((job) => ({
        id: job.id,
        type: job.type,
        label: job.label,
        intent: job.intent,
        command: job.command,
      }));
      const text = JSON.stringify({ v: 1, jobs });
      if (text === lastText) return;
      ctx.ui.setStatus(STATUS_KEY, text);
      lastText = text;
    } catch {
      // Background-work display must never break the OMP session.
    }
  }

  function start(sessionCtx) {
    stop();
    if (typeof sessionCtx.getAsyncJobSnapshot !== "function") return;
    ctx = sessionCtx;
    publish();
    timer = setInterval(publish, POLL_INTERVAL_MS);
    timer.unref?.();
  }

  ${
    systemPrompt
      ? `// Let OMP discover its own APPEND_SYSTEM.md before adding Paseo's instructions.
  pi.on("before_agent_start", (event) => {
    const append = ${JSON.stringify(systemPrompt)};
    return {
      systemPrompt: Array.isArray(event.systemPrompt)
        ? [...event.systemPrompt, append]
        : event.systemPrompt + "\\n\\n" + append,
    };
  });`
      : ""
  }
  pi.on("session_start", (_event, sessionCtx) => start(sessionCtx));
  pi.on("session_switch", (_event, sessionCtx) => start(sessionCtx));
  pi.on("session_shutdown", () => stop());
  // A new run makes the prediction stale, whether the user sent it or something else started it.
  pi.on("agent_start", () => clearPrediction());
  pi.on("agent_end", (event, sessionCtx) => {
    try {
      if (shouldPredict(event, sessionCtx)) startPrediction(sessionCtx);
    } catch {
      // Prediction must never break the OMP session.
    }
  });
}
`;
}

export async function createOmpIntegrationExtensionFile(
  systemPrompt?: string,
): Promise<OmpIntegrationExtensionFile> {
  const dir = await mkdtemp(join(tmpdir(), "paseo-omp-integration-"));
  const path = join(dir, "paseo-integration.mjs");
  const cleanup = () => rm(dir, { recursive: true, force: true });
  try {
    await writeFile(path, renderExtension(systemPrompt), { mode: 0o600 });
  } catch (error) {
    await cleanup();
    throw error;
  }
  return { path, cleanup };
}

function parseStatusJson(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

function toBackgroundWork(job: OmpBackgroundJob, canStop: boolean): AgentBackgroundWorkInput {
  const description = job.intent ?? job.label;
  if (job.type === "bash") {
    return {
      id: job.id,
      kind: "shell",
      description,
      command: job.command ?? job.label,
      canStop,
    };
  }
  return {
    id: job.id,
    kind: job.type,
    description,
    ...(job.command === undefined ? {} : { command: job.command }),
    canStop,
  };
}

export function parseOmpBackgroundWorkStatus(
  text: unknown,
  { canStop }: { canStop: boolean },
): AgentBackgroundWorkInput[] | null {
  if (typeof text !== "string") return null;
  const result = statusSchema.safeParse(parseStatusJson(text));
  if (!result.success) return null;
  const supportedJobs = result.data.jobs.filter(
    (job) => job.type !== "task" && SAFE_JOB_ID_PATTERN.test(job.id),
  );
  return supportedJobs.map((job) => toBackgroundWork(job, canStop));
}

/** The composer predictions in an OMP status update, or null when it clears or is malformed. */
export function parseOmpComposerPredictionsStatus(text: unknown): string[] | null {
  if (typeof text !== "string") return null;
  const result = composerPredictionsStatusSchema.safeParse(parseStatusJson(text));
  return result.success ? result.data.choices : null;
}

export function ompBackgroundJobKillCommand(id: string): string {
  return `/jobs kill ${id}`;
}

const KILL_OUTPUT_PATTERN =
  /^(?:(?:Cancelled|Could not cancel) background job |No running background job with id |Async background jobs are unavailable)/;

/** True for the `command_output` text OMP prints in reply to `ompBackgroundJobKillCommand`. */
export function isOmpBackgroundJobKillOutput(text: string): boolean {
  return KILL_OUTPUT_PATTERN.test(text);
}
