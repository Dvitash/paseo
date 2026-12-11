import { defineRpc, defineSubscription } from "@getpaseo/plugin";
import { z } from "zod";
import { BoardsEventSchema } from "./board";

export const boardWatch = defineSubscription({
  name: "board.watch",
  // `attempt` only changes to reopen a closed feed; the server ignores it.
  input: z.object({ focus: z.string().nullable(), attempt: z.number().int().optional() }),
  event: BoardsEventSchema,
});

// Every `verify` call that changes the board, one op each.
export const ActOpSchema = z.discriminatedUnion("op", [
  z.object({ op: z.literal("approve"), id: z.string() }),
  z.object({ op: z.literal("feedback"), id: z.string(), note: z.string() }),
  z.object({ op: z.literal("spawn-done"), id: z.string() }),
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

export const DiffFileSchema = z.object({
  path: z.string(),
  add: z.number().nullable(),
  del: z.number().nullable(),
  new: z.boolean(),
});
export type DiffFile = z.infer<typeof DiffFileSchema>;

export const diffMeta = defineRpc({
  name: "diff.meta",
  input: z.object({ repo: z.string(), id: z.string() }),
  output: z.object({ range: z.string(), files: z.array(DiffFileSchema) }),
});

export const diffPatch = defineRpc({
  name: "diff.patch",
  input: z.object({ repo: z.string(), id: z.string(), path: z.string() }),
  output: z.object({ patch: z.string(), cut: z.boolean() }),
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

export const HistorySchema = z.object({
  at: z.string(),
  status: z.string(),
  note: z.string().nullable(),
});
export type HistoryEntry = z.infer<typeof HistorySchema>;

export const sliceHistory = defineRpc({
  name: "slice.history",
  input: z.object({ repo: z.string(), id: z.string() }),
  output: z.object({ entries: z.array(HistorySchema) }),
});

export const prChecks = defineRpc({
  name: "pr.checks",
  input: z.object({ url: z.string() }),
  output: z.object({ pass: z.number(), fail: z.number(), pending: z.number(), skip: z.number() }),
});

export const ompDefaultModel = defineRpc({
  name: "omp.default-model",
  input: z.object({}),
  output: z.object({ model: z.string().nullable() }),
});

export const ompAgentTitles = defineRpc({
  name: "omp.agent-titles",
  input: z.object({ agentIds: z.array(z.string()) }),
  output: z.object({ titles: z.record(z.string(), z.string()) }),
});
