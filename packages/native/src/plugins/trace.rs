use super::{AMBER, BLUE, GREEN, MUTED, Plugins, RED, list, style, text};
use crate::style::px;
use gpui::{prelude::*, *};
use serde_json::Value;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const LANES: [(&str, fn() -> u32); 6] = [
    ("read", MUTED),
    ("edit", GREEN),
    ("bash", AMBER),
    ("studio", BLUE),
    ("agent", style::VIOLET),
    ("other", MUTED),
];
const WINDOWS: [f64; 7] = [15., 30., 60., 120., 240., 480., 900.];
const LEAD: f64 = 1.;
const ROW: f32 = 15.;
const BAR: f32 = 12.;
const GUTTER: f32 = 44.;

// The static scroller and animated canvases are siblings. GPUI marks all ancestors of
// an animating view dirty, so nesting the canvases would rebuild every card per frame.
pub(super) struct Project(WeakEntity<Plugins>);

impl Project {
    pub(super) fn new(cx: &mut Context<Plugins>) -> Entity<Self> {
        let owner = cx.entity();
        cx.new(|cx| {
            cx.observe(&owner, |_, _, cx| cx.notify()).detach();
            Self(owner.downgrade())
        })
    }
}

impl Render for Project {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0
            .update(cx, |plugins, cx| {
                div()
                    .id(SharedString::from(format!(
                        "project:{}",
                        plugins.repo.as_deref().unwrap_or_default()
                    )))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&plugins.view.scroll)
                    .p_3()
                    .child(plugins.project(cx))
            })
            .expect("project belongs to the plugins view")
    }
}

#[derive(Clone, Copy)]
struct Clock {
    received: Instant,
    daemon: f64,
}

impl Clock {
    fn now(self) -> f64 {
        self.daemon + self.received.elapsed().as_secs_f64()
    }
}

#[derive(Default)]
pub(super) struct Timelines {
    charts: HashMap<String, Entity<Chart>>,
    clock: Option<Clock>,
}

impl Timelines {
    pub(super) fn project(&self, project: &Entity<Project>) -> Div {
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(AnyView::from(project.clone()).cached(StyleRefinement::default().size_full()))
            .children(self.charts.values().cloned())
    }

    pub(super) fn project_data(
        &mut self,
        event: &Value,
        project: EntityId,
        cx: &mut Context<Plugins>,
    ) -> Value {
        let (Some(traces), Some(daemon)) = (event["traces"].as_object(), event["now"].as_f64())
        else {
            self.charts.clear();
            return event.clone();
        };
        // Keep the least delayed sample, unless the daemon's clock stepped backwards.
        let clock = self
            .clock
            .filter(|c| (0.0..=5.0).contains(&(c.now() - daemon)))
            .unwrap_or(Clock {
                received: Instant::now(),
                daemon,
            });
        self.clock = Some(clock);
        self.charts.retain(|key, _| traces.contains_key(key));
        for (key, trace) in traces {
            let chart = Chart::new(trace, clock, project);
            if let Some(view) = self.charts.get(key) {
                view.update(cx, |old, _| {
                    *old = Chart {
                        scale: old.scale,
                        slot: old.slot,
                        tick: old.tick.take(),
                        ..chart
                    }
                });
            } else {
                self.charts.insert(key.clone(), cx.new(|_| chart));
            }
        }
        // Keep the board's ordinary fields without copying the entire trace history again.
        Value::Object(
            event
                .as_object()
                .unwrap()
                .iter()
                .filter(|(key, _)| key.as_str() != "traces")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        )
    }

    pub fn slot(&self, card: &Value, cx: &App) -> Option<Canvas<()>> {
        let view = self.charts.get(card["trace"].as_str()?)?.clone();
        let chart = view.read(cx);
        if chart.latest < chart.clock.now() + LEAD - WINDOWS[6] {
            return None;
        }
        let height = chart.height() + px(16.);
        Some(
            canvas(
                move |bounds, window, cx| {
                    let clip = bounds.intersect(&window.content_mask().bounds);
                    view.update(cx, |chart, _| {
                        chart.slot = (!clip.is_empty()).then_some((bounds, clip));
                    });
                },
                |_, _, _, _| (),
            )
            .w_full()
            .flex_none()
            .h(height),
        )
    }
}

struct Call {
    lane: Option<usize>,
    start: f64,
    ran: f64,
    end: Option<f64>,
    failed: bool,
    label: SharedString,
}

struct Chart {
    clock: Clock,
    project: EntityId,
    labels: HashMap<usize, SharedString>,
    calls: Vec<Call>,
    ticks: Vec<(f64, bool)>,
    lanes: u8,
    first: f64,
    latest: f64,
    scale: usize,
    tick: Option<Task<()>>,
    slot: Option<(Bounds<Pixels>, Bounds<Pixels>)>,
}

impl Chart {
    fn new(trace: &Value, clock: Clock, project: EntityId) -> Self {
        let now = clock.now();
        let left = now + LEAD - WINDOWS[6];
        let mut first = now;
        let mut latest = f64::NEG_INFINITY;
        let mut lanes = 0;
        let mut calls = Vec::with_capacity(list(&trace["calls"]).len());
        for call in list(&trace["calls"]) {
            let Some(at) = call["at"].as_f64() else {
                continue;
            };
            let ran = at.min(now);
            let start = ran - call["think"].as_f64().unwrap_or_default();
            let end = call["d"].as_f64().map(|d| (ran + d).min(now));
            if end.is_some_and(|t| t < left) {
                continue;
            }
            let kind = text(&call["kind"]);
            let lane =
                (kind != "wait").then(|| LANES.iter().position(|(l, _)| *l == kind).unwrap_or(5));
            if let Some(i) = lane {
                lanes |= 1 << i;
            }
            first = first.min(start);
            latest = latest.max(end.unwrap_or(f64::INFINITY));
            calls.push(Call {
                lane,
                start,
                ran,
                end,
                failed: call["ok"] == false,
                label: SharedString::new(text(&call["label"])),
            });
        }
        let mut ticks = Vec::new();
        for (name, user) in [("ends", false), ("user", true)] {
            for at in list(&trace[name])
                .iter()
                .filter_map(Value::as_f64)
                .filter(|t| *t >= left)
            {
                first = first.min(at);
                if user {
                    latest = latest.max(at);
                }
                ticks.push((at, user));
            }
        }
        Self {
            clock,
            project,
            labels: HashMap::new(),
            calls,
            ticks,
            lanes,
            first,
            latest,
            scale: 0,
            tick: None,
            slot: None,
        }
    }

    fn height(&self) -> Pixels {
        px(self.lanes.count_ones().max(1) as f32 * ROW - (ROW - BAR))
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.clock.now();
        let edge = now + LEAD;
        let width = bounds.size.width - px(GUTTER);
        if self.latest < edge - WINDOWS[6] {
            self.slot = None;
            let project = self.project;
            window.on_next_frame(move |_, cx| cx.notify(project));
            return;
        }
        if width <= px(0.) {
            return;
        }
        if !style::software_rendering() {
            window.request_animation_frame();
        } else if self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |chart, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = chart.update(cx, |chart, cx| {
                    chart.tick = None;
                    cx.notify();
                });
            }));
        }
        let need = edge - self.first;
        if need > WINDOWS[self.scale] || (self.scale > 0 && need < WINDOWS[self.scale - 1] / 2.) {
            self.scale = WINDOWS.iter().position(|w| *w >= need).unwrap_or(6);
        }
        let pps = width * (1. / WINDOWS[self.scale] as f32);
        let left = bounds.left() + px(GUTTER);
        let right = bounds.right();
        let top = bounds.top();
        let h = self.height();
        // Slide in whole device pixels, all at once: the right edge's time advances only by
        // the time one pixel spans, so every bar keeps the same sub-pixel phase and the whole
        // chart steps left together instead of a few thin bars twitching each frame.
        let ppd = f64::from(f32::from(pps) * window.scale_factor());
        let edge = (edge * ppd).floor() / ppd;
        let scale = f64::from(window.scale_factor());
        let x = |t: f64| right - px((((edge - t) * ppd).round() / scale) as f32);
        let mut rows = [top; LANES.len()];
        let mut y = top;
        for (i, (name, _)) in LANES.iter().enumerate() {
            if self.lanes & (1 << i) == 0 && (self.lanes != 0 || i != 0) {
                continue;
            }
            rows[i] = y;
            if self.lanes != 0 {
                let line = shape((*name).into(), MUTED(), window);
                let _ = line.paint(point(left - px(6.) - line.width, y), px(BAR), window, cx);
            }
            rect(window, left, right, y, px(BAR), style::LINE(), 1.);
            y += px(ROW);
        }
        let plot = Bounds::new(point(left, top), size(width, h));
        window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
            for call in self.calls.iter().filter(|c| c.lane.is_none()) {
                let a = x(call.start);
                let b = call.end.map_or(right, x).max(a + px(2.));
                rect(window, a.max(left), b, top, h, MUTED(), 0.13);
            }
            let pulse = 0.38 + 0.14 * ((now % 0.9) * std::f64::consts::TAU / 0.9).cos() as f32;
            for call in &self.calls {
                let Some(i) = call.lane else { continue };
                let a = x(call.start);
                let b = call.end.map_or(right, x).max(a + px(3.));
                if b <= left {
                    continue;
                }
                let y = rows[i];
                let color = LANES[i].1();
                let run = x(call.ran).min(b - px(2.)).max(a);
                rect(window, a.max(left), b, y, px(BAR), color, 0.2);
                rect(
                    window,
                    run.max(left),
                    b,
                    y,
                    px(BAR),
                    if call.failed { RED() } else { color },
                    if call.end.is_none() { pulse } else { 0.42 },
                );
                let space = b.min(right) - a - px(6.);
                if space >= px(62.) {
                    let line = shape(call.label.clone(), style::FG(), window);
                    let n = line.index_for_x(space).map_or(line.len(), |i| {
                        if line.text.as_bytes().get(i) == Some(&b' ') {
                            i
                        } else {
                            line.text[..i].rfind(' ').unwrap_or(0)
                        }
                    });
                    if line.text[..n].chars().take(12).count() == 12 {
                        let origin = point(a + px(3.), y);
                        let origin = point(
                            px((f32::from(origin.x) * window.scale_factor()).round()
                                / window.scale_factor()),
                            origin.y,
                        );
                        let bounds = Bounds::new(origin, size(line.x_for_index(n), px(BAR)));
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            let _ = line.paint(origin, px(BAR), window, cx);
                        });
                    }
                }
            }
            for &(at, user) in &self.ticks {
                let at = x(at);
                if at >= left {
                    let color = if user { style::FG() } else { MUTED() };
                    rect(
                        window,
                        at,
                        at + px(1.),
                        top,
                        h,
                        color,
                        if user { 0.85 } else { 0.6 },
                    );
                }
            }
        });
        let step = [5, 10, 15, 30, 60, 120, 180, 300]
            .into_iter()
            .find(|s| pps * (*s as f32) >= px(64.))
            .unwrap_or(300);
        let mut age = 0;
        loop {
            let at = right - pps * age as f32;
            if age > 0 && at < left + px(22.) {
                break;
            }
            let label = self.labels.entry(age).or_insert_with(|| match age {
                0 => "now".into(),
                1..60 => format!("−{age}s").into(),
                _ if age % 60 != 0 => format!("−{}m{}s", age / 60, age % 60).into(),
                _ => format!("−{}m", age / 60).into(),
            });
            let line = shape(label.clone(), MUTED(), window);
            let start = (at - line.width * 0.5).min(right - line.width).max(left);
            let tick = at.min(right - px(1.));
            rect(
                window,
                tick,
                tick + px(1.),
                top + h + px(2.),
                px(2.),
                style::BUBBLE(),
                1.,
            );
            let _ = line.paint(point(start, top + h + px(4.)), px(BAR), window, cx);
            age += step;
        }
    }
}

impl Render for Chart {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                view.update(cx, |chart, cx| {
                    let Some((bounds, clip)) = chart.slot else {
                        return;
                    };
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        chart.paint(bounds, window, cx);
                    });
                });
            },
        )
        .absolute()
        .inset_0()
    }
}

fn shape(label: SharedString, color: u32, window: &Window) -> ShapedLine {
    let mut run = window.text_style().to_run(label.len());
    run.color = rgb(color).into();
    window.text_system().shape_line(label, px(9.), &[run], None)
}

fn rect(
    window: &mut Window,
    x: Pixels,
    end: Pixels,
    y: Pixels,
    h: Pixels,
    color: u32,
    opacity: f32,
) {
    // Snap to device pixels: bars slide a fraction of a pixel per frame, and an anti-aliased
    // edge at a changing fraction makes dense thin bars shimmer.
    let scale = window.scale_factor();
    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    // Round the width once and the left edge once: rounding both edges separately makes a
    // thin bar flip between two widths as it slides.
    let width = (end - x).max(px(0.));
    let end = snap(x) + px(((f32::from(width) * scale).round().max(1.)) / scale);
    let x = snap(x);
    if width > px(0.) && end > x {
        let bounds = Bounds::new(point(x, y), size(end - x, h));
        let r = px(3.).min((end - x) * 0.5).min(h * 0.5);
        window.paint_quad(fill(bounds, Hsla::from(rgb(color)).opacity(opacity)).corner_radii(r));
    }
}
