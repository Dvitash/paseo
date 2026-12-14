/* oxlint-disable complexity, react-perf/jsx-no-new-array-as-prop, react-perf/jsx-no-new-function-as-prop, react-perf/jsx-no-new-object-as-prop */
import type { PluginTheme } from "@getpaseo/plugin";
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { Animated, Easing, Platform, Text, View } from "react-native";
import type { BoardsEvent, Call, Live, Slice, Trace } from "../shared/board";
import { oneLine, plural, short } from "./model";
import { Row, T, useBoard } from "./ui";

// --- Spark's clock on this device -------------------------------------------------------------

// How far this clock is ahead of the daemon's: the least (this clock − a push's `now`) over the
// pushes, which is the offset plus the quickest transfer. One more than 5 s past it is a stepped
// clock and is taken as it is. `at` is the daemon's time when the boards' ages were measured.
const clock: { skew: number | null; at: number } = { skew: null, at: 0 };

export function noteClock(event: BoardsEvent): void {
  const skew = Date.now() / 1000 - event.now;
  if (clock.skew === null || skew < clock.skew || skew - clock.skew > 5) clock.skew = skew;
  clock.at = event.at;
}

// Spark's time now, in seconds.
export function nowS(): number {
  return Date.now() / 1000 - (clock.skew ?? 0);
}

// An age the board measured, as of now.
export function aged(seconds: number): number {
  return seconds + Math.max(0, nowS() - clock.at);
}

// One timer for every clock on the board: each caller draws again once a second.
const ticks = new Set<() => void>();
let timer: ReturnType<typeof setInterval> | null = null;
let second = 0;

function onTick(listener: () => void): () => void {
  ticks.add(listener);
  timer ??= setInterval(() => {
    second += 1;
    for (const tick of ticks) tick();
  }, 1000);
  return () => {
    ticks.delete(listener);
    if (!ticks.size && timer) {
      clearInterval(timer);
      timer = null;
    }
  };
}

export function useSecond(): number {
  return useSyncExternalStore(onTick, () => second);
}

// --- A trace's calls as steps -------------------------------------------------------------------

type Lane = "read" | "edit" | "bash" | "studio" | "agent" | "other";
const LANES: Lane[] = ["read", "edit", "bash", "studio", "agent", "other"];
const LANE_OF: Record<string, Lane> = {
  read: "read",
  edit: "edit",
  bash: "bash",
  studio: "studio",
  agent: "agent",
};

// A call in Spark times: `a0` the model began on it, `ar` it ran, `a1` it returned (now while it
// runs). Its key is its start, so it keeps its element as the trace changes.
interface Step {
  key: string;
  call: Call;
  lane: Lane | "wait";
  a0: number;
  ar: number;
  a1: number;
  running: boolean;
}

type CallStep = Step & { lane: Lane };

function stepsOf(trace: Trace, now: number): Step[] {
  const seen: Record<string, number> = {};
  return trace.calls.map((call): Step => {
    const base = String(call.at);
    const n = (seen[base] = (seen[base] ?? -1) + 1);
    const ar = Math.min(now, call.at);
    return {
      key: n ? `${base}-${n}` : base,
      call,
      lane: call.kind === "wait" ? "wait" : (LANE_OF[call.kind] ?? "other"),
      a0: ar - (call.think ?? 0),
      ar,
      a1: call.d === null ? now : Math.min(now, ar + call.d),
      running: call.d === null,
    };
  });
}

function newest(steps: Step[], pick: (s: Step) => boolean): Step | null {
  return steps.reduce<Step | null>((m, s) => (pick(s) && (!m || s.ar > m.ar) ? s : m), null);
}

// --- What the agent does now --------------------------------------------------------------------

interface Doing {
  icon: string;
  head: string;
  tail: string;
  time: string;
  color: string;
}

// In one line: that it asked you, the running call (▶, for how long), waiting (⏸, on its
// subagents), or between calls its newest call (▷, how long ago), else idle or gone.
function doingOf(sl: Slice, c: PluginTheme["colors"], now: number): Doing {
  const live = sl.live;
  const ask = live?.ask ?? sl.ask;
  const none = { icon: "", tail: "", time: "", color: c.foregroundMuted };
  if (ask)
    return {
      ...none,
      icon: "💬",
      head: "asked you",
      tail: oneLine(ask.text, 200),
      color: c.statusWarning,
    };
  if (!live) {
    if (!sl.closed) return { ...none, head: "No live session" };
    return {
      ...none,
      head: `Session closed${sl.closed.reason ? `: ${sl.closed.reason}` : ""}`,
      time: sl.closed.ago ? `${short(aged(sl.closed.ago))} ago` : "",
    };
  }
  if (!live.busy) return { ...none, head: "Idle", time: short(aged(live.idle_s ?? 0)) };
  const steps = sl.trace ? stepsOf(sl.trace, now) : [];
  const run = newest(steps, (s) => s.running);
  if (run?.lane === "wait" || (live.waits && !run)) {
    const time = run ? short(now - run.ar) : "";
    if (live.agents.length) {
      return {
        ...none,
        icon: "⏸",
        head: `Waiting on ${plural(live.agents.length, "agent")}`,
        tail: live.agents.map((a) => a.name ?? "?").join(", "),
        time,
      };
    }
    return {
      ...none,
      icon: "⏸",
      head: run && /^wait/i.test(run.call.text ?? "") ? oneLine(run.call.text, 80) : "Waiting",
      time,
    };
  }
  if (run)
    return {
      ...none,
      icon: "▶",
      head: oneLine(run.call.text || run.call.tool || run.call.kind, 200),
      time: short(now - run.ar),
      color: c.foreground,
    };
  const last = newest(steps, () => true);
  if (!last) return { ...none, head: "Thinking" };
  return {
    ...none,
    icon: "▷",
    head: oneLine(last.call.text || last.call.tool || last.call.kind, 200),
    time: `${short(now - last.ar)} ago`,
    color: c.foreground,
  };
}

export function NowLine({ sl }: { sl: Slice }) {
  const { theme } = useBoard();
  const d = doingOf(sl, theme.colors, nowS());
  return (
    <Row gap={5} style={{ flex: 1, minWidth: 0 }}>
      {d.icon ? (
        <T size={12} color={d.color} style={{ width: 14 }}>
          {d.icon}
        </T>
      ) : null}
      <T size={12} color={d.color} lines={1} style={{ flexShrink: d.tail ? 0 : 1 }}>
        {d.head}
      </T>
      {d.tail ? (
        <>
          <T size={12} muted>
            ·
          </T>
          <T size={12} muted lines={1} style={{ flexShrink: 1 }}>
            {d.tail}
          </T>
        </>
      ) : null}
      {d.time ? (
        <>
          <T size={12} muted>
            ·
          </T>
          <T size={12} muted>
            {d.time}
          </T>
        </>
      ) : null}
    </Row>
  );
}

// The agent's plan item now: the one in progress, else the next pending one, as Step n/m.
export function StepLine({ live, maxWidth }: { live: Live | null; maxWidth?: `${number}%` }) {
  const tasks = live?.todo?.phases.flatMap((p) => p.tasks) ?? [];
  const at = tasks.findIndex((t) => t.status === "in_progress");
  const i = at < 0 ? tasks.findIndex((t) => t.status === "pending") : at;
  if (i < 0) return null;
  return (
    <Row gap={5} style={{ minWidth: 0, flexShrink: 1, maxWidth }}>
      <T size={12} muted>{`Step ${i + 1}/${tasks.length}`}</T>
      <T size={12} muted>
        ·
      </T>
      <T size={12} muted lines={1} style={{ flexShrink: 1 }}>
        {oneLine(tasks[i].content, 200)}
      </T>
    </Row>
  );
}

// --- Lanes --------------------------------------------------------------------------------------

// A lane's bar height and the gap between lanes, the lane names' column, an axis label's width,
// how far ahead of now the right edge is (seconds), the windows a row zooms through (seconds),
// the axis steps (seconds) and the least room between two labels.
const LANE_H = 12;
const LANE_GAP = 3;
const LANE_LW = 38;
const AXIS_LW = 44;
const LEAD = 1;
const WINDOWS = [15, 30, 60, 120, 240, 480, 900];
const AXIS_STEPS = [5, 10, 15, 30, 60, 120, 180, 300];
const AXIS_GAP = 64;
// A label inside a bar: its padding, a character's width, the fewest characters worth showing.
const BAR_PAD = 3;
const BAR_CHAR = 5.2;
const BAR_MIN = 12;
// How far a running bar reaches past the right edge, so it touches it until the next second.
const RUN_PAST = 30;
const NATIVE = Platform.OS !== "web";

// A bar's own label when the whole of it fits: its tool and as many whole words of its argument
// as fit, at least BAR_MIN characters; else none.
function barLabel(call: Call, w: number): string {
  const fit = Math.floor((w - 2 * BAR_PAD) / BAR_CHAR);
  if (fit < BAR_MIN) return "";
  let label = call.tool || call.kind;
  for (const word of oneLine(call.text, 200).split(" ")) {
    if (!word || label.length + 1 + word.length > fit) break;
    label += ` ${word}`;
  }
  return label.length >= BAR_MIN && label.length <= fit ? label : "";
}

function axisText(age: number): string {
  if (age < 60) return `−${age}s`;
  return age < 600 && age % 60
    ? `−${Math.floor(age / 60)}m${age % 60}s`
    : `−${Math.round(age / 60)}m`;
}

// An agent's trace as the herdr board draws it: a thin lane per tool kind it used, each call a
// bar in its kind's colour from when the model began on it (faint) to when it returned (fuller;
// red when it failed, pulsing while it runs), waits a faint band behind every lane, your
// messages and its turn ends as ticks, over a time axis. Everything sits at its Spark time in
// one layer that slides left with the clock, so the row moves smoothly between pushes. The
// window is the smallest of WINDOWS that holds the history, a smaller one only once the history
// fits in half of it. Nothing when the trace holds no calls or messages.
export function Lanes({ trace }: { trace: Trace | null }) {
  const { theme } = useBoard();
  const c = theme.colors;
  useSecond();
  const [width, setWidth] = useState(0);
  const row = useRef({ win: 0, W: 0, pps: 0, origin: 0 });
  const shift = useRef(new Animated.Value(0)).current;
  const pulse = useRef(new Animated.Value(0.7)).current;
  const now = nowS();
  const steps = trace ? stepsOf(trace, now) : [];
  const first = Math.min(
    ...steps.map((s) => s.a0),
    ...(trace?.user.map((u) => u.at) ?? []),
    ...(trace?.ends ?? []),
  );
  const W = Math.max(120, Math.floor(width - LANE_LW - 6));
  const r = row.current;
  const need = now + LEAD - first;
  if (need > r.win || need < (WINDOWS[WINDOWS.indexOf(r.win) - 1] ?? 0) / 2)
    r.win = WINDOWS.find((w) => w >= need) ?? 900;
  const pps = W / r.win;
  // Positions count from `origin`, set again only when the scale changes; the layer's shift
  // puts Spark time T at W − (now + LEAD − T) · pps.
  if (r.W !== W || r.pps !== pps) Object.assign(r, { W, pps, origin: now });
  const origin = r.origin;
  const running = steps.some((s) => s.running && s.lane !== "wait");

  // Layout effect: the shift must match the new scale before the first paint, or the bars show
  // for one frame at the wrong place (a flicker on mount and on every rescale).
  useLayoutEffect(() => {
    let anim: Animated.CompositeAnimation | null = null;
    const slide = () => {
      const from = W - (nowS() + LEAD - origin) * pps;
      shift.setValue(from);
      anim = Animated.timing(shift, {
        toValue: from - 60 * pps,
        duration: 60_000,
        easing: Easing.linear,
        useNativeDriver: NATIVE,
      });
      anim.start(({ finished }) => {
        if (finished) slide();
      });
    };
    slide();
    return () => anim?.stop();
  }, [shift, W, pps, origin]);

  useEffect(() => {
    if (!running) return;
    const half = { duration: 450, easing: Easing.inOut(Easing.ease), useNativeDriver: NATIVE };
    const loop = Animated.loop(
      Animated.sequence([
        Animated.timing(pulse, { ...half, toValue: 0.35 }),
        Animated.timing(pulse, { ...half, toValue: 0.8 }),
      ]),
    );
    loop.start();
    return () => loop.stop();
  }, [pulse, running]);

  if (!trace || (!trace.calls.length && !trace.user.length)) return null;
  const colors: Record<Lane, string> = {
    read: c.foregroundMuted,
    edit: c.statusSuccess,
    bash: c.statusWarning,
    studio: c.accent,
    agent: c.foreground,
    other: c.foregroundMuted,
  };
  const x = (t: number) => (t - origin) * pps;
  const edge = now + LEAD;
  const left = edge - r.win - 4 / pps;
  const end = (s: Step) => (s.running ? edge + RUN_PAST : s.a1);
  const shown = steps.filter((s) => end(s) > left);
  const calls = shown.filter((s): s is CallStep => s.lane !== "wait");
  const names = LANES.filter((l) => calls.some((s) => s.lane === l));
  const H = Math.max(1, names.length) * (LANE_H + LANE_GAP) - LANE_GAP;
  const tick = (key: string, at: number, color: string, opacity: number) => (
    <View
      key={key}
      style={{
        position: "absolute",
        left: x(at),
        top: 0,
        width: 1,
        height: H,
        backgroundColor: color,
        opacity,
      }}
    />
  );
  const step = AXIS_STEPS.find((a) => a * pps >= AXIS_GAP) ?? 300;
  const marks: number[] = [];
  for (let age = step; W - age * pps >= AXIS_LW / 2; age += step) marks.push(age);
  const label = {
    position: "absolute",
    top: 3,
    width: AXIS_LW,
    fontSize: 9,
    color: c.foregroundMuted,
  } as const;

  return (
    <View onLayout={(e) => setWidth(e.nativeEvent.layout.width)} style={{ gap: 2 }}>
      {width ? (
        <>
          <View style={{ flexDirection: "row", gap: 6 }}>
            <View style={{ width: LANE_LW, gap: LANE_GAP }}>
              {(names.length ? names : [""]).map((n) => (
                <Text
                  key={n}
                  style={{
                    height: LANE_H,
                    lineHeight: LANE_H,
                    fontSize: 9,
                    textAlign: "right",
                    color: c.foregroundMuted,
                  }}
                >
                  {n}
                </Text>
              ))}
            </View>
            <View style={{ width: W, height: H, overflow: "hidden" }}>
              {(names.length ? names : [""]).map((n, i) => (
                <View
                  key={n}
                  style={{
                    position: "absolute",
                    left: 0,
                    top: i * (LANE_H + LANE_GAP),
                    width: W,
                    height: LANE_H,
                    borderRadius: 3,
                    backgroundColor: c.surface2,
                  }}
                />
              ))}
              <Animated.View
                style={{
                  position: "absolute",
                  left: 0,
                  top: 0,
                  width: W,
                  height: H,
                  transform: [{ translateX: shift }],
                }}
              >
                {shown
                  .filter((s) => s.lane === "wait")
                  .map((s) => (
                    <View
                      key={`w${s.key}`}
                      style={{
                        position: "absolute",
                        left: x(s.a0),
                        top: 0,
                        width: Math.max(2, x(end(s)) - x(s.a0)),
                        height: H,
                        borderRadius: 3,
                        backgroundColor: c.foregroundMuted,
                        opacity: 0.13,
                      }}
                    />
                  ))}
                {calls.map((s) => {
                  const x0 = x(s.a0);
                  const x1 = x(end(s));
                  const w = Math.max(3, x1 - x0);
                  const runW = Math.min(w, Math.max(2, x1 - x(s.ar)));
                  const color = colors[s.lane];
                  const text = barLabel(s.call, Math.min(x1, x(edge)) - x0);
                  const ran = {
                    position: "absolute",
                    left: w - runW,
                    top: 0,
                    width: runW,
                    height: LANE_H,
                    backgroundColor: s.call.ok === false ? c.statusDanger : color,
                  } as const;
                  return (
                    <View
                      key={s.key}
                      style={{
                        position: "absolute",
                        left: x0,
                        top: names.indexOf(s.lane) * (LANE_H + LANE_GAP),
                        width: w,
                        height: LANE_H,
                        borderRadius: 3,
                        overflow: "hidden",
                      }}
                    >
                      <View
                        style={{
                          position: "absolute",
                          left: 0,
                          top: 0,
                          width: w,
                          height: LANE_H,
                          backgroundColor: color,
                          opacity: 0.2,
                        }}
                      />
                      {s.running ? (
                        <Animated.View style={[ran, { opacity: pulse }]} />
                      ) : (
                        <View style={[ran, { opacity: 0.7 }]} />
                      )}
                      {text ? (
                        <Text
                          numberOfLines={1}
                          style={{
                            position: "absolute",
                            left: BAR_PAD,
                            top: 0,
                            lineHeight: LANE_H,
                            fontSize: 9,
                            color: c.foreground,
                          }}
                        >
                          {text}
                        </Text>
                      ) : null}
                    </View>
                  );
                })}
                {trace.ends
                  .filter((at) => at > left)
                  .map((at) => tick(`e${at}`, at, c.foregroundMuted, 0.6))}
                {trace.user
                  .filter((u) => u.at > left)
                  .map((u) => tick(`u${u.at}`, u.at, c.foreground, 0.85))}
              </Animated.View>
            </View>
          </View>
          <View style={{ marginLeft: LANE_LW + 6, width: W, height: 14 }}>
            <View
              style={{
                position: "absolute",
                left: W - 1,
                top: 0,
                width: 1,
                height: 2,
                backgroundColor: c.border,
              }}
            />
            <Text style={[label, { left: W - AXIS_LW, textAlign: "right" }]}>now</Text>
            {marks.map((age) => {
              const px = W - age * pps;
              return (
                <View key={age} style={{ position: "absolute", left: 0, top: 0 }}>
                  <View
                    style={{
                      position: "absolute",
                      left: px,
                      top: 0,
                      width: 1,
                      height: 2,
                      backgroundColor: c.border,
                    }}
                  />
                  <Text
                    style={[
                      label,
                      {
                        left: Math.max(0, Math.min(W - AXIS_LW, px - AXIS_LW / 2)),
                        textAlign: "center",
                      },
                    ]}
                  >
                    {axisText(age)}
                  </Text>
                </View>
              );
            })}
          </View>
        </>
      ) : null}
    </View>
  );
}
