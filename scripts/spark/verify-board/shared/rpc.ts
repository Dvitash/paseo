import { defineRpc, defineSubscription } from "@getpaseo/plugin";
import { z } from "zod";
import { BoardsDeltaSchema, BoardsEventSchema } from "./board";

export const boardWatch = defineSubscription({
  name: "board.watch",
  // `attempt` only changes to reopen a closed feed; the server ignores it. `delta` asks for
  // patches (BoardsDeltaSchema) and leaves out what only the open game draws on other boards;
  // clients that do not ask (older bundles, the native desktop) get every board whole.
  input: z.object({
    focus: z.string().nullable(),
    attempt: z.number().int().optional(),
    delta: z.boolean().optional(),
  }),
  event: z.union([BoardsDeltaSchema, BoardsEventSchema]),
});

export const DESKTOP_AUDIO_LIMIT = 512 * 1024;

export const DesktopAudioSchema = z.object({
  name: z
    .string()
    .max(255)
    .regex(/^[^/\\]+\.(wav|ogg|mp3|flac|opus)$/i)
    .refine((name) => !name.includes("\0")),
  base64: z
    .string()
    .min(1)
    .max(4 * Math.ceil(DESKTOP_AUDIO_LIMIT / 3)),
});

// Desktop alert kinds, each muted on its own (banner and sound alike).
export const DesktopAlertsSchema = z.object({
  completion: z.boolean(),
  blocked: z.boolean(),
  decisions: z.boolean(),
  permissions: z.boolean(),
});
export type DesktopAlerts = z.infer<typeof DesktopAlertsSchema>;

export const DesktopSettingsSchema = z.object({
  sound: z.boolean(),
  notifications: z.boolean(),
  alerts: DesktopAlertsSchema,
  pinned: z.array(z.string()),
  compact: z.boolean(),
  alphabetical: z.boolean(),
  audio: DesktopAudioSchema.nullable(),
});
export type DesktopSettings = z.infer<typeof DesktopSettingsSchema>;

export const desktopWatch = defineSubscription({
  name: "desktop.watch",
  input: z.object({}),
  event: DesktopSettingsSchema,
});

// `alerts` patches only the kinds it names, so two desktops toggling different kinds both stick.
const DesktopUpdateSchema = DesktopSettingsSchema.omit({ pinned: true })
  .extend({
    pin: z.object({ repo: z.string().min(1), pinned: z.boolean() }),
    alerts: DesktopAlertsSchema.partial().strict(),
  })
  .partial()
  .strict();
export type DesktopUpdate = z.infer<typeof DesktopUpdateSchema>;

export const desktopUpdate = defineRpc({
  name: "desktop.update",
  input: DesktopUpdateSchema,
  output: z.object({ ok: z.literal(true) }),
});

// Every `verify` call that changes the board, one op each.
export const ActOpSchema = z.discriminatedUnion("op", [
  z.object({ op: z.literal("approve"), id: z.string() }),
  z.object({ op: z.literal("feedback"), id: z.string(), note: z.string() }),
  z.object({ op: z.literal("spawn-done"), id: z.string() }),
  z.object({ op: z.literal("resume-slice"), id: z.string(), pane: z.string().min(1) }),
  z.object({ op: z.literal("peek"), id: z.string() }),
  z.object({
    op: z.literal("pick-answer"),
    id: z.string(),
    picks: z.array(z.string()),
    rejects: z.array(z.string()),
    note: z.string(),
  }),
  z.object({ op: z.literal("action-run"), id: z.string(), choice: z.string().nullable() }),
  z.object({
    op: z.literal("action-add"),
    label: z.string(),
    icon: z.string(),
    command: z.string(),
    old: z
      .object({
        id: z.string(),
        cwd: z.string().nullable(),
        perSlice: z.boolean(),
        choices: z.array(z.string()),
      })
      .nullable(),
  }),
  z.object({ op: z.literal("action-rm"), id: z.string() }),
  z.object({
    op: z.literal("copy-add"),
    label: z.string(),
    text: z.string(),
    id: z.string().nullable(),
  }),
  z.object({ op: z.literal("copy-rm"), id: z.string() }),
  // `files`: files pasted into the composer (the app's upload paths), attached to the first message.
  z.object({
    op: z.literal("spawn"),
    text: z.string(),
    provider: z.string().optional(),
    model: z.string(),
    thinking: z.string(),
    files: z.array(z.string()),
  }),
  z.object({ op: z.literal("unreleased") }),
  z.object({ op: z.literal("hub-start") }),
  z.object({ op: z.literal("hub-restart") }),
  z.object({
    op: z.literal("chat"),
    pane: z.string(),
    text: z.string(),
    readyId: z.string().nullable(),
  }),
]);
export type ActOp = z.infer<typeof ActOpSchema>;

export const boardAct = defineRpc({
  name: "board.act",
  input: z.object({ repo: z.string(), action: ActOpSchema }),
  output: z.object({ pane: z.string().nullable(), message: z.string() }),
});

export const gameIcons = defineRpc({
  name: "board.game-icons",
  input: z.object({}),
  output: z.object({ ok: z.boolean() }),
});

export const ImageSchema = z.object({ mime: z.string(), base64: z.string() });

export const mediaImage = defineRpc({
  name: "media.image",
  input: z.object({ path: z.string(), size: z.enum(["thumb", "full"]) }),
  output: ImageSchema,
});

export const mediaAudio = defineRpc({
  name: "media.audio",
  input: z.object({ path: z.string() }),
  output: ImageSchema,
});

export const notesRead = defineRpc({
  name: "notes.read",
  input: z.object({ repo: z.string() }),
  output: z.object({ path: z.string(), text: z.string() }),
});

export const notesWrite = defineRpc({
  name: "notes.write",
  input: z.object({ repo: z.string(), text: z.string() }),
  output: z.object({ ok: z.boolean() }),
});

export const prChecks = defineRpc({
  name: "pr.checks",
  input: z.object({ url: z.string() }),
  output: z.object({ pass: z.number(), fail: z.number(), pending: z.number(), skip: z.number() }),
});

export const ompRouteChat = defineRpc({
  name: "omp.route-chat",
  input: z.object({ cwd: z.string(), text: z.string().max(4096), images: z.boolean() }),
  output: z.object({
    provider: z.literal("omp"),
    model: z.string(),
    thinking: z.string().nullable(),
  }),
});

export const ompDefaultModel = defineRpc({
  name: "omp.default-model",
  input: z.object({}),
  output: z.object({ model: z.string().nullable() }),
});

// Spark's `doctor --json` report, trimmed to what the desktop draws. `fresh` probes the machines;
// otherwise doctor's cached report (it refreshes itself when stale).
export const DoctorCheckSchema = z.object({
  name: z.string(),
  group: z.enum(["machines", "tools"]),
  status: z.enum(["ok", "warn", "error", "pending"]),
  detail: z.string(),
  action: z.string().nullable(),
});

export const doctorReport = defineRpc({
  name: "doctor.report",
  input: z.object({ fresh: z.boolean() }),
  output: z.object({
    status: z.enum(["ok", "warn", "error"]),
    duration_ms: z.number(),
    changed: z.literal(false),
    errors: z.array(z.string()),
    artifacts: z.array(z.string()),
    recovery: z.array(z.string()),
    generated_at: z.number().nullable(),
    cached: z.boolean(),
    age_s: z.number().nullable(),
    host: z.string(),
    checks: z.array(DoctorCheckSchema),
    cut: z.boolean(),
  }),
});

export const ompAgentTitles = defineRpc({
  name: "omp.agent-titles",
  input: z.object({ agentIds: z.array(z.string()) }),
  output: z.object({ titles: z.record(z.string(), z.string()) }),
});
