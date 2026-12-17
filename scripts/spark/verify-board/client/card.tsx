/* oxlint-disable complexity, no-nested-ternary, react-perf/jsx-no-new-array-as-prop, react-perf/jsx-no-new-function-as-prop, react-perf/jsx-no-new-object-as-prop, react/no-array-index-key */
import { openExternalUrl, useAgent, useRpc } from "@getpaseo/plugin/client";
import { ScrollView } from "@getpaseo/plugin/client/ui";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { Pressable, View } from "react-native";
import type { Ask, Board, Live, Slice, Spawn } from "../shared/board";
import { prChecks } from "../shared/rpc";
import { AudioButton, Thumb, VideoModal } from "./media";
import {
  ago,
  boardName,
  dur,
  gameDir,
  hubPane,
  isAgent,
  LANDING,
  needsResume,
  oneLine,
  plainText,
  resumePane,
  short,
  slicePane,
} from "./model";
import { reloadRetry } from "./reload";
import { aged, Lanes, NowLine, nowS, StepLine, useSecond } from "./trace";
import { Badge, Btn, Bullets, Card, Dot, Row, T, useBoard, type ZoomItem } from "./ui";

function StatusBadge({ sl }: { sl: Slice }) {
  const { theme } = useBoard();
  const c = theme.colors;
  if (sl.status === "asking" || sl.ask || sl.live?.ask)
    return <Badge label="asks you" color={c.statusWarning} />;
  if (sl.status === "ready") return <Badge label="ready" color={c.statusSuccess} />;
  if (sl.status === "failed") return <Badge label="gave up" color={c.statusDanger} />;
  if (sl.status === "blocked") return <Badge label="blocked" color={c.statusDanger} />;
  if (sl.status === "checking") return <Badge label="checking" color={c.accent} />;
  if (needsResume(sl)) return <Badge label="needs attention" color={c.statusWarning} />;
  if (sl.status === "working")
    return (
      <Badge
        label={sl.live?.stale ? "stalled" : "working"}
        color={sl.live?.stale ? c.statusDanger : c.accent}
      />
    );
  return <Badge label={sl.merged ? "merged" : sl.status} color={c.foregroundMuted} />;
}

// Resume for a slice whose agent stopped without posting Ready or a blocker: verify nudges its
// agent to finish verification and post Ready, or report the blocker.
function ResumeBtn({ b, sl }: { b: Board; sl: Slice }) {
  const { act, busy } = useBoard();
  const pane = resumePane(sl);
  if (!pane) return null;
  return (
    <Btn
      small
      primary
      label="Resume"
      busy={busy.has(`${b.repo}:resume-slice:${sl.id}`)}
      onPress={() => void act(b.repo, { op: "resume-slice", id: sl.id, pane }, "Resume sent")}
    />
  );
}

export function AskRow({ title, ask, onAnswer }: { title: string; ask: Ask; onAnswer(): void }) {
  const { theme } = useBoard();
  return (
    <View
      style={{
        gap: 4,
        padding: 10,
        borderRadius: 8,
        borderWidth: 1,
        borderColor: theme.colors.statusWarning,
        backgroundColor: theme.colors.surface0,
      }}
    >
      <Row>
        <Badge label="asks you" color={theme.colors.statusWarning} />
        <T weight="600" lines={1} style={{ flex: 1 }}>
          {title}
        </T>
        {ask.ago !== null ? (
          <T muted size={12}>
            {ago(ask.ago)}
          </T>
        ) : null}
        <Btn small primary label="Answer" onPress={onAnswer} />
      </Row>
      <T>{oneLine(ask.text, 400)}</T>
      {ask.body ? (
        <T muted size={12}>
          {oneLine(ask.body, 800)}
        </T>
      ) : null}
    </View>
  );
}

// What an agent is doing now: its intent, else its last words, with its todo progress.
export function LiveLine({ live }: { live: Live | null }) {
  if (!live) return null;
  const text = live.intent || live.said;
  const todo = live.todo?.total
    ? ` · ${live.todo.done ?? 0}/${live.todo.total}${
        live.todo.current ? ` ${oneLine(live.todo.current, 80)}` : ""
      }`
    : "";
  if (!text && !todo) return null;
  const state = live.busy
    ? "working"
    : live.idle_s !== null
      ? `idle ${ago(live.idle_s).replace(" ago", "")}`
      : "idle";
  return <T muted size={12} lines={2}>{`${state} · ${oneLine(text, 200)}${todo}`}</T>;
}

function PickPanel({ b, sl }: { b: Board; sl: Slice }) {
  const { act, busy, toast, openPrompt } = useBoard();
  const [picks, setPicks] = useState<string[]>([]);
  const [rejects, setRejects] = useState<string[]>([]);
  const [note, setNote] = useState("");
  const pick = sl.pick;
  if (!pick) return null;
  const mark = (id: string, want: "pick" | "reject") => {
    const [mine, setMine, other, setOther] =
      want === "pick"
        ? [picks, setPicks, rejects, setRejects]
        : [rejects, setRejects, picks, setPicks];
    if (mine.includes(id)) setMine(mine.filter((x) => x !== id));
    else {
      setMine([...(want === "pick" && !pick.multi ? [] : mine), id]);
      setOther(other.filter((x) => x !== id));
    }
  };
  const send = () => {
    if (!picks.length && !note) {
      toast.show("Rejecting every option needs a note saying what you want.", {
        variant: "warning",
      });
      return;
    }
    void act(b.repo, { op: "pick-answer", id: sl.id, picks, rejects, note }, "Answer sent");
  };
  return (
    <View style={{ gap: 8 }}>
      {pick.ask ? <T weight="600">{pick.ask}</T> : null}
      {pick.options.map((o) => (
        <View key={o.id} style={{ gap: 6 }}>
          {o.image || o.thumb ? (
            <PickImage path={o.image ?? o.thumb ?? ""} thumb={o.thumb} label={o.label ?? o.id} />
          ) : null}
          <T weight="500">{o.label ?? o.id}</T>
          {o.caption ? (
            <T muted size={12}>
              {o.caption}
            </T>
          ) : null}
          <Row>
            <Btn
              small
              on={picks.includes(o.id)}
              label={picks.includes(o.id) ? "✓ Picked" : "Pick"}
              onPress={() => mark(o.id, "pick")}
            />
            <Btn
              small
              on={rejects.includes(o.id)}
              danger={rejects.includes(o.id)}
              label={rejects.includes(o.id) ? "✗ Rejected" : "Reject"}
              onPress={() => mark(o.id, "reject")}
            />
          </Row>
        </View>
      ))}
      {note ? <T muted size={12}>{`Note: ${note}`}</T> : null}
      <Row>
        <Btn
          small
          label={note ? "Edit note" : "Note"}
          onPress={() =>
            openPrompt({
              title: "Note with the answer",
              fields: [
                {
                  key: "note",
                  label: pick.ask ?? "Note",
                  value: note,
                  placeholder: "What you want instead…",
                  rows: 3,
                },
              ],
              submit: "Save",
              onSubmit: ({ values }) => setNote((values.note ?? "").trim()),
            })
          }
        />
        <Btn
          small
          primary
          label="Send"
          busy={busy.has(`${b.repo}:pick-answer:${sl.id}`)}
          disabled={!picks.length && !rejects.length && !note}
          onPress={send}
        />
      </Row>
    </View>
  );
}

function PickImage({ path, thumb, label }: { path: string; thumb: string | null; label: string }) {
  const { openZoom, compact } = useBoard();
  const item = { path, thumb, label };
  return <Thumb item={item} width={compact ? 260 : 320} onPress={() => openZoom([item], 0)} />;
}

type Proof = Pick<Slice, "shots" | "videos" | "audio" | "previews" | "sheet">;

function Media({ sl }: { sl: Proof }) {
  const { openZoom, compact } = useBoard();
  const [video, setVideo] = useState<{ url: string; label: string } | null>(null);
  const shots: ZoomItem[] = sl.shots.map((s) => ({
    path: s.path,
    thumb: s.thumb,
    label: s.name ?? s.path.split("/").pop() ?? "",
  }));
  const width = compact ? 150 : 200;
  if (!shots.length && !sl.videos.length && !sl.audio.length && !sl.previews.length && !sl.sheet)
    return null;
  return (
    <View style={{ gap: 8 }}>
      {shots.length || sl.videos.length ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          contentContainerStyle={{ gap: 8 }}
        >
          {sl.sheet ? (
            <Thumb
              width={width}
              item={{
                path: sl.sheet,
                thumb: null,
                label: `All ${shots.length} shots`,
              }}
              onPress={() =>
                openZoom(
                  [
                    {
                      path: sl.sheet ?? "",
                      thumb: null,
                      label: "Contact sheet",
                    },
                  ],
                  0,
                )
              }
            />
          ) : null}
          {shots.map((s, i) => (
            <Thumb key={s.path} width={width} item={s} onPress={() => openZoom(shots, i)} />
          ))}
          {sl.videos.map((v) => (
            <Thumb
              key={v.path}
              width={width}
              item={{
                path: v.poster ?? v.path,
                thumb: v.poster,
                label: `▶ ${v.label ?? "video"}${v.duration ? ` ${dur(v.duration)}` : ""}`,
              }}
              onPress={() => v.url && setVideo({ url: v.url, label: v.label ?? "Video" })}
            />
          ))}
        </ScrollView>
      ) : null}
      {sl.audio.length ? (
        <Row wrap>
          {sl.audio.map((a) => (
            <AudioButton
              key={a.path}
              path={a.path}
              label={a.label ?? a.name ?? "clip"}
              duration={a.duration}
            />
          ))}
        </Row>
      ) : null}
      {sl.previews.length ? (
        <Row wrap>
          {sl.previews.map((p) => (
            <Btn
              key={p.url}
              small
              label={`↗ ${p.name ?? "Preview"}`}
              onPress={() => void openExternalUrl(p.url)}
            />
          ))}
        </Row>
      ) : null}
      {video ? (
        <VideoModal url={video.url} label={video.label} onClose={() => setVideo(null)} />
      ) : null}
    </View>
  );
}

function PrChecks({ url }: { url: string }) {
  const { theme } = useBoard();
  const readChecks = useRpc(prChecks);
  const checks = useQuery({
    queryKey: ["verify-board", "pr", url],
    queryFn: () => readChecks({ url }),
    refetchInterval: 60_000,
    ...reloadRetry(3),
  });
  const c = checks.data;
  const color = !c
    ? theme.colors.foregroundMuted
    : c.fail
      ? theme.colors.statusDanger
      : c.pending
        ? theme.colors.statusWarning
        : theme.colors.statusSuccess;
  const text = !c
    ? "checks…"
    : [
        c.pass && `${c.pass} pass`,
        c.fail && `${c.fail} fail`,
        c.pending && `${c.pending} pending`,
        c.skip && `${c.skip} skipped`,
      ]
        .filter(Boolean)
        .join(" · ") || "no checks";
  return (
    <Row>
      <Btn small label={`PR #${url.split("/").pop()}`} onPress={() => void openExternalUrl(url)} />
      <T size={12} color={color}>
        {text}
      </T>
    </Row>
  );
}

function Review({ sl }: { sl: Slice }) {
  const { theme } = useBoard();
  const [showChecks, setShowChecks] = useState(false);
  const review = sl.review;
  const prior = review?.previous;
  const compare =
    prior && (prior.shots.length || prior.videos.length || sl.shots.length || sl.videos.length);
  const checks = review?.checks ?? [];
  const passed = checks.filter((check) => check.ok).length;
  const again = checks.filter((check) => check.ok && check.again).length;
  return (
    <View style={{ gap: 8 }}>
      {checks.length ? (
        <Row>
          <Btn
            small
            on={showChecks}
            label={`${passed}/${checks.length} checks passed${again ? ` · ${again} passed again` : ""}`}
            onPress={() => setShowChecks(!showChecks)}
          />
        </Row>
      ) : null}
      {showChecks
        ? checks.map((check, i) => (
            <T
              key={i}
              size={12}
              color={check.ok ? theme.colors.statusSuccess : theme.colors.statusDanger}
            >
              {`${check.ok ? "Passed" : "Failed"}${check.ok && check.again ? " again" : ""} · ${check.label}`}
            </T>
          ))
        : null}
      {review?.feedback ? (
        <T size={12.5} color={theme.colors.statusWarning}>{`Your feedback: ${review.feedback}`}</T>
      ) : null}
      {prior && compare ? (
        <View style={{ flexDirection: "row", gap: 8 }}>
          <View style={{ flex: 1, gap: 4 }}>
            <T muted size={12}>
              Before your feedback
            </T>
            <Media
              sl={{
                shots: prior.shots,
                videos: prior.videos,
                audio: [],
                previews: [],
                sheet: null,
              }}
            />
          </View>
          <View style={{ flex: 1, gap: 4 }}>
            <T muted size={12}>
              Now
            </T>
            <Media sl={sl} />
          </View>
        </View>
      ) : (
        <Media sl={sl} />
      )}
    </View>
  );
}

function AgentModel({ id }: { id: string }) {
  const label = useAgent(id, ({ model, thinkingOptionId }) =>
    model ? `${model.split("/").pop()} · ${thinkingOptionId || "default"}` : thinkingOptionId,
  );
  return label ? (
    <T muted size={12} lines={1} style={{ marginLeft: "auto", flexShrink: 1 }}>
      {label}
    </T>
  ) : null;
}

export function SliceCard({ b, sl }: { b: Board; sl: Slice }) {
  const { theme, act, busy, openTerminal, openChat, openPrompt } = useBoard();
  const pane = slicePane(sl);
  const key = (op: string) => `${b.repo}:${op}:${sl.id}`;
  const ask = sl.live?.ask ?? sl.ask;
  const tests = typeof sl.test === "string" ? [sl.test] : (sl.test ?? []);
  const [expanded, setExpanded] = useState(false);
  const open = !(sl.status === "approved" && sl.merged);
  const hasDetails = Boolean(
    (sl.title && sl.title.length > 80) ||
    sl.note ||
    sl.feedback ||
    sl.landing?.reason ||
    sl.closed?.reason ||
    (open && (sl.changes.length || tests.length || sl.checks.length)),
  );
  const accent =
    sl.status === "ready"
      ? theme.colors.statusSuccess
      : ask || needsResume(sl)
        ? theme.colors.statusWarning
        : undefined;
  const approveLabel = sl.stacked_on.length
    ? `Approve + land ${sl.stacked_on.length + 1}`
    : "Approve";
  return (
    <Card accent={accent}>
      <Row style={{ alignItems: "flex-start" }}>
        <StatusBadge sl={sl} />
        <T weight="600" size={14} lines={expanded ? undefined : 2} style={{ flex: 1 }}>
          {sl.title || sl.id}
        </T>
        {hasDetails ? (
          <Btn
            small
            on={expanded}
            label={expanded ? "Less" : "Details"}
            onPress={() => setExpanded(!expanded)}
          />
        ) : null}
        <T muted size={12}>
          {ago(sl.updated_ago)}
        </T>
      </Row>
      <T muted size={12} lines={1}>
        {sl.branch ?? sl.id}
      </T>
      {open ? <LiveLine live={sl.live} /> : null}
      {ask && sl.status !== "asking" ? (
        <AskRow
          title="Question form"
          ask={ask}
          onAnswer={() => openTerminal(gameDir(b), ask.pane ?? pane, sl.title || sl.id)}
        />
      ) : null}
      {sl.status === "asking" && sl.pick ? <PickPanel b={b} sl={sl} /> : null}
      {sl.status === "asking" && !sl.pick && ask ? <T>{oneLine(ask.text, 400)}</T> : null}
      {sl.feedback ? (
        <T
          size={12.5}
          lines={expanded ? undefined : 1}
          color={theme.colors.statusWarning}
        >{`Your feedback: ${expanded ? sl.feedback : oneLine(sl.feedback, 160)}`}</T>
      ) : null}
      {sl.note && (expanded || !sl.feedback) ? (
        <T muted size={12.5} lines={expanded ? undefined : 1}>
          {expanded ? sl.note : oneLine(sl.note, 160)}
        </T>
      ) : null}
      {expanded && sl.changes.length && open ? (
        <View style={{ gap: 3 }}>
          <T weight="600" size={12}>
            What changed
          </T>
          <Bullets items={sl.changes} />
        </View>
      ) : null}
      {expanded && tests.length && open ? (
        <View style={{ gap: 3 }}>
          <T weight="600" size={12}>
            How to test
          </T>
          <Bullets items={tests} />
        </View>
      ) : null}
      {expanded && sl.checks.length && open ? <Bullets items={sl.checks} /> : null}
      {sl.status === "ready" ? <Review sl={sl} /> : null}
      {sl.landing?.state && !sl.merged ? (
        <T muted size={12} lines={expanded ? undefined : 1}>
          {LANDING[sl.landing.state] ?? sl.landing.state}
          {sl.landing.reason ? ` · ${sl.landing.reason}` : ""}
        </T>
      ) : null}
      {sl.landing?.url && !sl.merged && sl.landing.state !== "landed" ? (
        <PrChecks url={sl.landing.url} />
      ) : null}
      {sl.closed ? (
        <T muted lines={expanded ? undefined : 1} size={12}>{`Closed ${ago(
          sl.closed.ago,
        )}${sl.closed.reason ? ` · ${sl.closed.reason}` : ""}`}</T>
      ) : null}
      {open ? (
        <Row wrap>
          {sl.status === "ready" ? (
            <>
              <Btn
                primary
                label={approveLabel}
                busy={busy.has(key("approve"))}
                onPress={() => void act(b.repo, { op: "approve", id: sl.id }, `Approved ${sl.id}`)}
              />
              <Btn
                label="Needs changes"
                busy={busy.has(key("feedback"))}
                onPress={() =>
                  openPrompt({
                    title: `Needs changes · ${sl.title || sl.id}`,
                    fields: [
                      {
                        key: "note",
                        label: "What to change",
                        placeholder: "What is wrong, what you want instead…",
                        rows: 4,
                      },
                    ],
                    hint: "It goes to the slice's agent and the card goes back to In progress.",
                    submit: "Send",
                    onSubmit: ({ values }) => {
                      const note = (values.note ?? "").trim();
                      if (note) void act(b.repo, { op: "feedback", id: sl.id, note }, "Sent back");
                    },
                  })
                }
              />
            </>
          ) : null}
          <ResumeBtn b={b} sl={sl} />
          {sl.status === "working" && sl.worktree ? (
            <Btn
              small
              label="Peek"
              busy={busy.has(key("peek"))}
              onPress={() => void act(b.repo, { op: "peek", id: sl.id })}
            />
          ) : null}
          {isAgent(pane) ? null : (
            <Btn
              small
              label="Terminal"
              onPress={() => openTerminal(gameDir(b), pane, sl.title || sl.id)}
            />
          )}
          <Btn
            small
            label="Chat"
            onPress={() =>
              openChat({
                repo: b.repo,
                name: sl.title || sl.id,
                pane,
                readyId: sl.status === "ready" ? sl.id : null,
                said: sl.live?.said ?? null,
              })
            }
          />
          {sl.where ? (
            <Btn small label="Desktop" onPress={() => void openExternalUrl(sl.where ?? "")} />
          ) : null}
          {isAgent(pane) ? <AgentModel id={pane} /> : null}
        </Row>
      ) : null}
    </Card>
  );
}

// An in-progress slice as the herdr board draws it: its title line (state, title, branch, plan,
// peek, age), what its agent does now with its plan step, its last words, its trace.
export function WorkingCard({ b, sl }: { b: Board; sl: Slice }) {
  const { theme, compact, act, busy, openTerminal, openChat } = useBoard();
  const c = theme.colors;
  useSecond();
  const live = sl.live;
  const todo = live?.todo;
  const pane = slicePane(sl);
  const judging = sl.status === "checking";
  const resume = needsResume(sl);
  const stale = !judging && !resume && Boolean(sl.stale || live?.stale);
  const peeking = busy.has(`${b.repo}:peek:${sl.id}`);
  const updated = sl.updated ? Date.parse(sl.updated) / 1000 : NaN;
  const age = Number.isFinite(updated) ? nowS() - updated : aged(sl.updated_ago ?? 0);
  const said = plainText(live?.said);
  const ids = [
    sl.id,
    sl.branch && sl.branch !== sl.id ? `⎇ ${sl.branch}` : "",
    sl.stacked_on.length ? `on ${sl.stacked_on.join(", ")}` : "",
  ];
  const pill = {
    flexDirection: "row",
    alignItems: "center",
    gap: 5,
    height: 20,
    paddingHorizontal: 6,
    borderRadius: 5,
    backgroundColor: c.surface2,
  } as const;
  const pills = (
    <>
      {todo?.total ? (
        <View style={pill}>
          <View
            style={{
              width: 24,
              height: 4,
              borderRadius: 2,
              backgroundColor: c.surface0,
            }}
          >
            <View
              style={{
                width: Math.round((24 * Math.min(todo.done ?? 0, todo.total)) / todo.total),
                height: 4,
                borderRadius: 2,
                backgroundColor: c.statusSuccess,
              }}
            />
          </View>
          <T size={11} muted>{`${todo.done ?? 0}/${todo.total}`}</T>
        </View>
      ) : null}
      {sl.worktree && !judging ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Peek: one screenshot of its Studio"
          disabled={peeking}
          onPress={() => void act(b.repo, { op: "peek", id: sl.id })}
          style={({ pressed }) => [pill, { opacity: pressed || peeking ? 0.6 : 1 }]}
        >
          <T size={12}>{peeking ? "👁 …" : "👁"}</T>
        </Pressable>
      ) : null}
    </>
  );
  return (
    <Card accent={stale ? c.statusDanger : resume ? c.statusWarning : undefined}>
      <View style={{ gap: 4 }}>
        <Row>
          <Dot
            state={
              resume ? "needs" : stale ? "stalled" : live?.busy || judging ? "working" : "idle"
            }
          />
          {judging ? <Badge label="checking" color={c.accent} /> : null}
          {resume ? <Badge label="needs attention" color={c.statusWarning} /> : null}
          <View
            style={{
              flex: 1,
              minWidth: 0,
              flexDirection: compact ? "column" : "row",
              alignItems: compact ? "flex-start" : "baseline",
              gap: compact ? 1 : 10,
            }}
          >
            <T weight="600" size={13.5} lines={1} style={{ flexShrink: 1 }}>
              {sl.title || sl.id}
            </T>
            <T size={11.5} muted lines={1} style={{ flexShrink: 1000, fontFamily: "monospace" }}>
              {ids.filter(Boolean).join("  ·  ")}
            </T>
          </View>
          {compact ? null : pills}
          <T size={12} muted>
            {short(age)}
          </T>
        </Row>
        {compact ? (
          <Row gap={6} style={{ paddingLeft: 16 }}>
            {pills}
          </Row>
        ) : null}
        <View
          style={{
            paddingLeft: 16,
            flexDirection: compact ? "column" : "row",
            alignItems: compact ? "stretch" : "center",
            gap: compact ? 2 : 16,
          }}
        >
          <NowLine sl={sl} />
          <StepLine live={live} maxWidth={compact ? undefined : "45%"} />
        </View>
        {said ? (
          <T size={11} muted lines={2} style={{ paddingLeft: 16, opacity: 0.8 }}>
            {said}
          </T>
        ) : null}
      </View>
      {sl.feedback ? (
        <T
          size={12.5}
          color={c.statusWarning}
          lines={1}
        >{`Your feedback: ${oneLine(sl.feedback, 400)}`}</T>
      ) : null}
      {sl.note ? (
        <T muted size={12.5} lines={1}>
          {oneLine(sl.note, 400)}
        </T>
      ) : null}
      <Lanes trace={sl.trace} />
      <Row wrap>
        <ResumeBtn b={b} sl={sl} />
        {isAgent(pane) ? null : (
          <Btn
            small
            label="Terminal"
            onPress={() => openTerminal(gameDir(b), pane, sl.title || sl.id)}
          />
        )}
        <Btn
          small
          label="Chat"
          onPress={() =>
            openChat({
              repo: b.repo,
              name: sl.title || sl.id,
              pane,
              readyId: null,
              said: live?.said ?? null,
            })
          }
        />
        {sl.where ? (
          <Btn small label="Desktop" onPress={() => void openExternalUrl(sl.where ?? "")} />
        ) : null}
        {isAgent(pane) ? <AgentModel id={pane} /> : null}
      </Row>
    </Card>
  );
}

export function SpawnCard({ b, sp }: { b: Board; sp: Spawn }) {
  const { act, busy, openTerminal, openChat } = useBoard();
  const pane = sp.live?.pane || sp.pane;
  return (
    <Card>
      <T weight="600">{sp.title || "New slice"}</T>
      <LiveLine live={sp.live} />
      <Lanes trace={sp.live?.trace ?? null} />
      {sp.live?.ask ? (
        <AskRow
          title="New slice"
          ask={sp.live.ask}
          onAnswer={() => openTerminal(gameDir(b), pane, sp.title || sp.id)}
        />
      ) : null}
      <Row wrap>
        {isAgent(pane) ? null : (
          <Btn
            small
            label="Terminal"
            onPress={() => openTerminal(gameDir(b), pane, sp.title || sp.id)}
          />
        )}
        <Btn
          small
          label="Chat"
          onPress={() =>
            openChat({
              repo: b.repo,
              name: sp.title || "the new slice",
              pane,
              readyId: null,
              said: sp.live?.said ?? null,
            })
          }
        />
        <Btn
          small
          label="Done"
          busy={busy.has(`${b.repo}:spawn-done:${sp.id}`)}
          onPress={() => void act(b.repo, { op: "spawn-done", id: sp.id })}
        />
      </Row>
    </Card>
  );
}

export function HubCard({ b }: { b: Board }) {
  const { act, busy, compact, openTerminal, openChat, openPrompt } = useBoard();
  const pane = hubPane(b);
  const name = `${boardName(b)} · orchestrator`;
  const chat = (p: string | null) =>
    openChat({
      repo: b.repo,
      name,
      pane: p,
      readyId: null,
      said: b.hub.live?.said ?? null,
    });
  const terminal = async () => {
    if (pane) {
      openTerminal(gameDir(b), pane, name);
      return;
    }
    const started = await act(b.repo, { op: "hub-start" });
    if (isAgent(started?.pane ?? null)) chat(started?.pane ?? null);
    else if (started?.pane) openTerminal(gameDir(b), started.pane, name);
  };
  const restart = () =>
    openPrompt({
      title: `Restart ${name}?`,
      hint: "Its omp restarts on the same session as a Paseo agent; one Herdr runs is ended first.",
      submit: "Restart",
      onSubmit: () =>
        void act(b.repo, { op: "hub-restart" }, "Orchestrator restarted").then(
          (r) => r?.pane && chat(r.pane),
        ),
    });
  return (
    <Card>
      <Row>
        <T weight="600" style={{ flex: 1 }}>
          Orchestrator
        </T>
        <Btn small label="Chat" onPress={() => chat(pane)} />
        {isAgent(pane) || (!compact && !pane) ? null : (
          <Btn
            small
            label={pane ? "Terminal" : "Start orchestrator"}
            busy={busy.has(`${b.repo}:hub-start`)}
            onPress={() => void terminal()}
          />
        )}
        {pane ? (
          <Btn small label="Restart" busy={busy.has(`${b.repo}:hub-restart`)} onPress={restart} />
        ) : null}
      </Row>
      <LiveLine live={b.hub.live} />
      <Lanes trace={b.hub.live?.trace ?? null} />
      {b.hub.live?.ask ? (
        <AskRow
          title="Orchestrator"
          ask={b.hub.live.ask}
          onAnswer={() => (isAgent(pane) ? chat(pane) : void terminal())}
        />
      ) : null}
      {b.hub.sides.map((s, i) => {
        const side = s.pane || s.live?.pane || null;
        const label = `${name} ${i + 2}`;
        return (
          <View key={s.live?.file ?? i} style={{ gap: 4 }}>
            <Row>
              <T weight="500" style={{ flex: 1 }}>{`Orchestrator ${i + 2}`}</T>
              {isAgent(side) ? (
                <Btn
                  small
                  label="Chat"
                  onPress={() =>
                    openChat({
                      repo: b.repo,
                      name: label,
                      pane: side,
                      readyId: null,
                      said: s.live?.said ?? null,
                    })
                  }
                />
              ) : side ? (
                <Btn small label="Terminal" onPress={() => openTerminal(gameDir(b), side, label)} />
              ) : null}
            </Row>
            <LiveLine live={s.live} />
            <Lanes trace={s.live?.trace ?? null} />
            {s.live?.ask ? (
              <AskRow
                title={`Orchestrator ${i + 2}`}
                ask={s.live.ask}
                onAnswer={() => openTerminal(gameDir(b), side, label)}
              />
            ) : null}
          </View>
        );
      })}
    </Card>
  );
}
