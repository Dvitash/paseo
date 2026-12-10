import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { z } from "zod";

import type { AgentBackgroundWorkInput } from "../../background-work/index.js";

export const OMP_BACKGROUND_WORK_STATUS_KEY = "paseo:background-work";
export const OMP_COMPOSER_PREDICTIONS_STATUS_KEY = "paseo:next-prompt";

/** Reply the prediction prompt asks for when the model has no confident guess. */
const PREDICTION_SKIP_REPLY = "NO_PREDICTION";
/** Most alternatives one prediction asks for and the composer offers. */
const MAX_PREDICTION_CHOICES = 4;
/** Longer replies are rambling, not a message the user would type; dropped. */
const MAX_PREDICTION_LENGTH = 500;

// OMP's own composer prediction prompt (`composer-prediction-user.md`) rendered with alternatives on.
const PREDICTION_PROMPT = `<composer-prediction>
Predict the user's next message in this conversation. Reply with up to ${MAX_PREDICTION_CHOICES} different messages they might send next, one per line, most likely first, each exactly as the user would type it.
- Write as the user: their voice, language, tone, and typical length, judged only from messages they typed themselves. Mirror how they phrase requests.
- Follow up on the latest assistant reply: approve, redirect, ask for the next step, or report a result.
- Make each line a different next step or intent, never a rewording of another line. Include only plausible ones; fewer lines is fine.
- One message per line. No numbering, bullets, quotes, preamble, or markdown.
- Keep each short; usually under 20 words.
- The user is the person at the keyboard. Messages attributed to another agent, session, or tool are relayed, not theirs: \`<irc>\` blocks, and pasted notes headed with a sender (e.g. "Note from the build session: …", "From LEAD: …"). Never predict a relay or write in its sender's voice.
- No confident guess: reply exactly ${PREDICTION_SKIP_REPLY}
</composer-prediction>`;

/**
 * Port of OMP's `parseComposerPredictions`, run inside the extension. Exported from the generated
 * module so tests exercise the exact source OMP loads.
 */
const PREDICTION_PARSER_SOURCE = String.raw`
const SKIP_REPLY = ${JSON.stringify(PREDICTION_SKIP_REPLY)};
const MAX_PREDICTION_LENGTH = ${MAX_PREDICTION_LENGTH};
const MAX_PREDICTION_CHOICES = ${MAX_PREDICTION_CHOICES};
// One pair of double quotes, curly quotes or backticks around the whole reply.
const WRAPPING_QUOTES = /^(?:"([^"]*)"|\u201c([^\u201c\u201d]*)\u201d|\x60([^\x60]*)\x60)$/;
// A list marker some models put before each alternative despite the prompt.
const LIST_MARKER = /^\s*(?:[-*\u2022]|\d{1,2}[.)])\s+/;
// Everything but letters and digits, so alternatives differing only in case or punctuation fold together.
const NON_WORD = /[^\p{L}\p{N}]+/gu;
const ANSI_ESCAPE = /\u001b\[[0-9;?]*[ -\/]*[@-~]/g;
const CONTROL = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/g;
// OMP secret placeholders: a prediction must never offer one as text to type.
const SECRET_PLACEHOLDER = /\$\$(?:[A-Z0-9]+_)?[A-Z0-9]{4,}(?::[ULCM])?\$\$/;

function parseComposerPrediction(reply) {
  let text = reply.replace(ANSI_ESCAPE, "").replace(CONTROL, "").replace(/\s+/g, " ").trim();
  const quoted = WRAPPING_QUOTES.exec(text);
  if (quoted) text = (quoted[1] ?? quoted[2] ?? quoted[3] ?? "").trim();
  if (!text || text.includes(SKIP_REPLY) || text.length > MAX_PREDICTION_LENGTH) return undefined;
  if (SECRET_PLACEHOLDER.test(text)) return undefined;
  return text;
}

export function parseComposerPredictions(reply, max = MAX_PREDICTION_CHOICES) {
  if (typeof reply !== "string") return undefined;
  const lines = reply
    .split(/\r?\n/)
    .map((raw) => raw.replace(LIST_MARKER, ""))
    .filter((line) => line.trim());
  const choices = [];
  const seen = new Set();
  for (const [i, line] of lines.entries()) {
    if (choices.length === max) break;
    // A skip in place of the most likely message declines the whole prediction.
    if (choices.length === 0 && line.includes(SKIP_REPLY)) return undefined;
    const text = parseComposerPrediction(line);
    if (!text) continue;
    // "Here are some options:" introducing the alternatives below it.
    if (i === 0 && i < lines.length - 1 && text.endsWith(":")) continue;
    // Lines with no letters or digits fold to nothing; compare those verbatim.
    const key = text.toLowerCase().replace(NON_WORD, " ").trim() || text;
    if (seen.has(key)) continue;
    seen.add(key);
    choices.push(text);
  }
  return choices.length > 0 ? choices : undefined;
}
`;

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
