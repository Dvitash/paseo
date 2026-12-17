import { z } from "zod";

// The board as the client draws it. Every field falls back instead of failing, so a field
// verify adds or changes never breaks the board, and parsing drops whatever is not listed
// (tails, history), which keeps each push small.
const str = z.string().nullable().catch(null);
const num = z.number().nullable().catch(null);
const flag = z.boolean().catch(false);
const truthy = z
  .unknown()
  .optional()
  .transform((v) => Boolean(v));
const strs = z.array(z.string()).catch([]);
const list = <T extends z.ZodType>(item: T) => z.array(item).catch([]);
const opt = <T extends z.ZodType>(item: T) => item.nullable().catch(null);

export const AskSchema = z.object({ text: str, body: str, ago: num, pane: str });

// One tool call of an agent: `at` the Spark time (epoch seconds) it ran, `d` how long it ran
// (null while it runs), `think` the model's time before it, `ok` false when it failed.
const CallSchema = z.object({
  at: z.number(),
  d: num,
  kind: z.string().catch("other"),
  ok: z.boolean().nullable().catch(null),
  text: str,
  think: num,
  tool: str,
});

// A trace as verify writes it: calls as rows [age, d, kind, ok, text, think, tool, at], your
// messages and turn ends as Spark times.
const VerifyTraceSchema = z.object({
  span: num,
  calls: list(z.array(z.unknown())),
  user_at: z.array(z.number()),
  user_text: list(z.string().nullable()),
  ends_at: list(z.number()),
});

// An agent's recent calls (its last `span` seconds), your messages and its turn ends, all by
// Spark time so the client moves them with its clock. The daemon turns verify's form into this
// one; the client's parse of the push finds no `user_at` and keeps it as it is.
export const TraceSchema = z.preprocess(
  (raw) => {
    const v = VerifyTraceSchema.safeParse(raw);
    if (!v.success) return raw;
    return {
      span: v.data.span,
      calls: v.data.calls.flatMap((r) =>
        typeof r[7] === "number"
          ? [{ at: r[7], d: r[1], kind: r[2], ok: r[3], text: r[4], think: r[5], tool: r[6] }]
          : [],
      ),
      user: v.data.user_at.map((at, i) => ({ at, text: v.data.user_text[i] ?? null })),
      ends: v.data.ends_at,
    };
  },
  z.object({
    span: num,
    calls: list(CallSchema),
    user: list(z.object({ at: z.number(), text: str })),
    ends: list(z.number()),
  }),
);

const TodoSchema = z.object({
  total: num,
  done: num,
  current: str,
  phases: list(z.object({ tasks: list(z.object({ content: str, status: str })) })),
});

export const LiveSchema = z.object({
  busy: flag,
  intent: str,
  turn_s: num,
  idle_s: num,
  quiet_s: num,
  stale: truthy,
  said: str,
  pane: str,
  file: str,
  name: str,
  waits: truthy,
  agents: list(z.object({ name: str, intent: str })),
  ask: opt(AskSchema),
  todo: opt(TodoSchema),
  trace: opt(TraceSchema),
});

const ShotSchema = z.object({ path: z.string(), thumb: str, name: str });
const VideoSchema = z.object({
  path: z.string(),
  label: str,
  duration: num,
  poster: str,
  url: str,
});
const AudioSchema = z.object({ path: z.string(), label: str, name: str, duration: num });
const LinkSchema = z.object({ name: str, url: z.string() });
// A Ready card's review, results first: the checks that ran on the submitted revision
// (`again` when the same check also passed on the version the user sent back) and, after
// feedback, that version's proof and the feedback, kept by verify before anything replaced it.
const ReviewSchema = z.object({
  checks: list(z.object({ label: z.string(), ok: flag, again: flag })),
  passed: z.number().catch(0),
  total: z.number().catch(0),
  feedback: str,
  feedback_ago: num,
  unchanged: flag,
  previous: opt(
    z.object({
      changes: strs,
      test: str,
      shots: list(ShotSchema),
      videos: list(VideoSchema),
    }),
  ),
});
const PickOptionSchema = z.object({
  id: z.string(),
  label: str,
  caption: str,
  image: str,
  thumb: str,
});

export const ActionSchema = z.object({
  id: z.string(),
  label: z.string().catch("?"),
  command: z.string().catch(""),
  cwd: str,
  icon: str,
  choices: strs,
  builtin: flag,
  per_slice: flag,
  confirm: z.union([z.string(), z.boolean()]).nullable().catch(null),
  run: opt(
    z
      .object({
        status: str,
        started: num,
        ended: num,
        exit: num,
        elapsed: num,
        runtime: num,
        tail: str,
      })
      .transform((run) => {
        run.tail = run.status === "failed" && run.tail ? run.tail.trim().slice(-500) : null;
        return run;
      }),
  ),
});

export const SliceSchema = z.object({
  id: z.string(),
  actions: list(ActionSchema),
  status: z.string().catch("working"),
  kind: str,
  derived: flag,
  branch: str,
  title: str,
  changes: strs,
  test: z
    .union([z.string(), z.array(z.string())])
    .nullable()
    .catch(null),
  checks: strs,
  note: str,
  feedback: str,
  worktree: str,
  session: str,
  merged: truthy,
  landing: opt(z.object({ state: str, url: str, reason: str, at: num })),
  updated: str,
  updated_ago: num,
  stuck: truthy,
  stuck_for: num,
  // verify found the slice's agent stopped without posting Ready or a blocker.
  needs_attention: truthy,
  stale: truthy,
  stacked_on: strs,
  closed: opt(z.object({ reason: str, ago: num })),
  shots: list(ShotSchema),
  sheet: str,
  videos: list(VideoSchema),
  audio: list(AudioSchema),
  previews: list(LinkSchema),
  review: opt(ReviewSchema),
  where: str,
  owner_pane: str,
  live: opt(LiveSchema),
  trace: opt(TraceSchema),
  ask: opt(AskSchema),
  pick: opt(z.object({ ask: str, multi: flag, options: list(PickOptionSchema) })),
});

export const SpawnSchema = z.object({
  id: z.string(),
  title: str,
  pane: str,
  live: opt(LiveSchema),
});

export const CopySchema = z.object({
  id: z.string(),
  label: z.string().catch("?"),
  text: z.string().catch(""),
});

export const BoardSchema = z.object({
  repo: z.string(),
  name: str,
  path: str,
  kind: str,
  icon: str,
  banner: str,
  idle_s: num,
  approved_total: num,
  merged_total: z.number().catch(0),
  integration: opt(z.object({ path: str })),
  hub: z
    .object({
      pane: str,
      live: opt(LiveSchema),
      sides: list(z.object({ pane: str, live: opt(LiveSchema) })),
    })
    .catch({ pane: null, live: null, sides: [] }),
  unreleased: opt(
    z.object({
      count: num,
      note: str,
      error: str,
      commits: list(z.object({ sha: str, pr: num, title: str, author: str })),
    }),
  ),
  actions: list(ActionSchema),
  copies: list(CopySchema),
  spawns: list(SpawnSchema),
  slices: list(SliceSchema),
});

// `at` is the daemon's time when the boards' ages were measured, `now` its time at the push.
export const BoardsEventSchema = z.object({
  version: z.number(),
  at: z.number().catch(0),
  now: z.number().catch(0),
  boards: z.array(BoardSchema),
});

// A feed asked for with `delta: true` (shared/wire.ts): `b` holds a patch per changed board in
// the wire form, `repos` every board in order, `seq` counts this subscription's pushes and
// `full` marks one that replaces everything.
export const BoardsDeltaSchema = z.object({
  delta: z.literal(true),
  seq: z.number(),
  full: z.boolean(),
  version: z.number(),
  at: z.number(),
  now: z.number(),
  repos: z.array(z.string()),
  b: z.record(z.string(), z.unknown()),
});

export type Ask = z.infer<typeof AskSchema>;
export type Live = z.infer<typeof LiveSchema>;
export type Trace = z.infer<typeof TraceSchema>;
export type Call = Trace["calls"][number];
export type Slice = z.infer<typeof SliceSchema>;
export type Spawn = z.infer<typeof SpawnSchema>;
export type Action = z.infer<typeof ActionSchema>;
export type Copy = z.infer<typeof CopySchema>;
export type Board = z.infer<typeof BoardSchema>;
export type BoardsEvent = z.infer<typeof BoardsEventSchema>;
export type BoardsDelta = z.infer<typeof BoardsDeltaSchema>;
