use super::{AMBER, BLUE, DANGER, MUTED, Plugins, list, style, text};
use crate::style::px;
use gpui::{prelude::*, *};
use serde_json::Value;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const LANES: [(&str, fn() -> u32); 6] = [
    ("read", MUTED),
    ("edit", style::SUCCESS),
    ("bash", AMBER),
    ("studio", BLUE),
    ("agent", style::VIOLET),
    ("other", MUTED),
];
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
                    .px(style::space_px(16.))
                    .py(style::space_px(14.))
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

    pub(super) fn project_data(&mut self, event: &Value, cx: &mut Context<Plugins>) -> Value {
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
            let chart = Chart::new(trace, clock);
            if let Some(view) = self.charts.get(key) {
                view.update(cx, |old, _| {
                    *old = Chart {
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
        if chart.calls.is_empty() && chart.ticks.is_empty() {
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
    labels: HashMap<usize, SharedString>,
    calls: Vec<Call>,
    ticks: Vec<(f64, bool)>,
    lanes: u8,
    first: f64,
    tick: Option<Task<()>>,
    slot: Option<(Bounds<Pixels>, Bounds<Pixels>)>,
}

impl Chart {
    fn new(trace: &Value, clock: Clock) -> Self {
        let now = clock.now();
        let mut first = now;
        let mut lanes = 0;
        let mut calls = Vec::with_capacity(list(&trace["calls"]).len());
        for call in list(&trace["calls"]) {
            let Some(at) = call["at"].as_f64() else {
                continue;
            };
            let ran = at.min(now);
            let start = ran - call["think"].as_f64().unwrap_or_default();
            let end = call["d"].as_f64().map(|d| (ran + d).min(now));
            let kind = text(&call["kind"]);
            let lane =
                (kind != "wait").then(|| LANES.iter().position(|(l, _)| *l == kind).unwrap_or(5));
            if let Some(i) = lane {
                lanes |= 1 << i;
            }
            first = first.min(start);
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
            for at in list(&trace[name]).iter().filter_map(Value::as_f64) {
                first = first.min(at);
                ticks.push((at, user));
            }
        }
        Self {
            clock,
            labels: HashMap::new(),
            calls,
            ticks,
            lanes,
            first,
            tick: None,
            slot: None,
        }
    }

    fn height(&self) -> Pixels {
        px(self.lanes.count_ones().max(1) as f32 * ROW - (ROW - BAR))
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.clock.now();
        // Align the clip, not the events. A fractional clip can discard a marker's edge.
        let scale = window.scale_factor();
        let snap = |x: Pixels| gpui::px((f32::from(x) * scale).round() / scale);
        let left = snap(bounds.left() + px(GUTTER));
        let right = snap(bounds.right());
        let width = right - left;
        if width <= Pixels::ZERO {
            return;
        }
        let axis = Axis {
            first: self.first,
            now,
            left,
            width,
        };
        let pps = axis.pixels_per_second();
        if !style::software_rendering() {
            window.request_animation_frame();
        } else if self.tick.is_none() {
            // Limit software rendering to 30 fps. Slow traces need fewer frames.
            let speed = f32::from(pps) * scale;
            let delay = Duration::from_secs_f32((0.1 / speed).clamp(1. / 30., 1.));
            self.tick = Some(cx.spawn(async move |chart, cx| {
                cx.background_executor().timer(delay).await;
                let _ = chart.update(cx, |chart, cx| {
                    chart.tick = None;
                    cx.notify();
                });
            }));
        }
        let top = bounds.top();
        let h = self.height();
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
            let track = Bounds::new(point(left, y), size(width, px(BAR)));
            window.paint_quad(fill(track, rgb(style::LINE())).corner_radii(px(3.)));
            y += px(ROW);
        }
        let plot = Bounds::new(point(left, top), size(width, h));
        window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
            for call in self.calls.iter().filter(|c| c.lane.is_none()) {
                let (a, b) = axis.interval(call.start, call.end, px(2.));
                rect(window, a, b, top, h, MUTED(), 0.13);
            }
            for call in &self.calls {
                let Some(i) = call.lane else { continue };
                let (a, b) = axis.interval(call.start, call.end, px(3.));
                let y = rows[i];
                let color = LANES[i].1();
                let run = axis.x(call.ran).min(b - px(2.)).max(a);
                rect(window, a, run, y, px(BAR), color, 0.2);
                rect(
                    window,
                    run,
                    b,
                    y,
                    px(BAR),
                    if call.failed { DANGER() } else { color },
                    if call.end.is_none() { 0.7 } else { 0.54 },
                );
                let space = b - a - px(6.);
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
                        let bounds = Bounds::new(origin, size(line.x_for_index(n), px(BAR)));
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            let _ = line.paint(origin, px(BAR), window, cx);
                        });
                    }
                }
            }
            for &(at, user) in &self.ticks {
                let (a, b) = axis.interval(at, Some(at), px(1.));
                let color = if user { style::FG() } else { MUTED() };
                rect(window, a, b, top, h, color, if user { 0.85 } else { 0.6 });
            }
        });
        let step = tick_step(px(64.) / pps);
        let mut age = 0;
        loop {
            let at = axis.x(now - age as f64);
            if age > 0 && at < left + px(22.) {
                break;
            }
            let label = self.labels.entry(age).or_insert_with(|| match age {
                0 => "now".into(),
                1..60 => format!("−{age}s").into(),
                _ if age % 86400 == 0 => format!("−{}d", age / 86400).into(),
                _ if age % 3600 == 0 => format!("−{}h", age / 3600).into(),
                _ if age % 60 == 0 => format!("−{}m", age / 60).into(),
                _ => format!("−{}m{}s", age / 60, age % 60).into(),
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

struct Axis {
    first: f64,
    now: f64,
    left: Pixels,
    width: Pixels,
}

impl Axis {
    fn pixels_per_second(&self) -> Pixels {
        self.width * (1. / (self.now - self.first).max(f64::EPSILON)) as f32
    }

    fn x(&self, at: f64) -> Pixels {
        // Bounds already include UI zoom. Only convert the time fraction to f32.
        let span = (self.now - self.first).max(f64::EPSILON);
        self.left + self.width * (((at - self.first) / span).clamp(0., 1.) as f32)
    }

    fn interval(&self, start: f64, end: Option<f64>, min_width: Pixels) -> (Pixels, Pixels) {
        let right = self.left + self.width;
        let min_width = min_width.min(self.width);
        let a = self.x(start).min(right - min_width);
        let b = end.map_or(right, |t| self.x(t)).max(a + min_width);
        (a, b)
    }
}

fn tick_step(seconds: f32) -> usize {
    let min = seconds.ceil() as usize;
    [
        1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 43200,
    ]
    .into_iter()
    .find(|&s| s >= min)
    .unwrap_or_else(|| min.div_ceil(86400) * 86400)
}

// GPUI clips fragments outside a quad before shading. Give both edge pixels
// their exact coverage so a narrow mark can cross a pixel without blinking.
fn coverage(start: f32, end: f32, mut paint: impl FnMut(f32, f32, f32)) {
    if end <= start {
        return;
    }
    let first = start.floor();
    if end <= first + 1. {
        paint(first, 1., end - start);
        return;
    }
    let inner = start.ceil();
    let last = end.floor();
    if inner > start {
        paint(first, 1., inner - start);
    }
    if last > inner {
        paint(inner, last - inner, 1.);
    }
    if end > last {
        paint(last, 1., end - last);
    }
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
    let scale = window.scale_factor();
    let color = Hsla::from(rgb(color));
    coverage(
        f32::from(x) * scale,
        f32::from(end) * scale,
        |x, w, alpha| {
            let bounds = Bounds::new(point(gpui::px(x / scale), y), size(gpui::px(w / scale), h));
            window.paint_quad(fill(bounds, color.opacity(opacity * alpha)));
        },
    );
}

#[cfg(test)]
mod tests {
    use super::{Axis, Chart, Clock, coverage, tick_step};
    use serde_json::json;
    use std::time::Instant;

    #[test]
    fn fits_the_first_event_through_now_without_window_jumps() {
        let now = 1_800_000_000.;
        let clock = Clock {
            received: Instant::now(),
            daemon: now,
        };
        for span in [0.25, 14.99, 15.01, 479., 481., 900., 3601., 172800.] {
            let start = now - span;
            let trace = json!({
                "calls": [
                    {"kind":"edit", "at":start + 0.125, "think":0.125, "d":0.},
                    {"kind":"bash", "at":now - span / 2.}
                ]
            });
            let chart = Chart::new(&trace, clock);
            assert_eq!(chart.calls.len(), 2);
            for width in [349., 999., 1350.] {
                let axis = Axis {
                    first: chart.first,
                    now,
                    left: gpui::px(54.),
                    width: gpui::px(width),
                };
                assert_eq!(axis.x(start), axis.left);
                let (a, b) = axis.interval(chart.calls[1].start, None, gpui::px(3.));
                assert_eq!(a, axis.left + axis.width * 0.5);
                assert_eq!(b, axis.left + axis.width);
            }
        }
    }

    #[test]
    fn old_markers_set_the_start_and_new_marks_stay_inside_the_plot() {
        let clock = Clock {
            received: Instant::now(),
            daemon: 3600.,
        };
        let chart = Chart::new(&json!({"user":[10.], "ends":[1200.]}), clock);
        assert_eq!(chart.ticks.len(), 2);
        let axis = Axis {
            first: chart.first,
            now: 3600.,
            left: gpui::px(12.),
            width: gpui::px(500.),
        };
        assert_eq!(axis.x(10.), axis.left);
        for at in [3599.99, 3600., 3601.] {
            let (a, b) = axis.interval(at, Some(at), gpui::px(1.));
            assert_eq!((a, b), (gpui::px(511.), gpui::px(512.)));
        }
        for span in [30., 900., 86400., 30. * 86400.] {
            let step = tick_step(span * 64. / 500.);
            assert!(step as f32 * 500. / span >= 64.);
        }
    }

    #[test]
    fn fractional_motion_preserves_ink_and_interpolates_between_pixels() {
        for width in [0.25, 1., 1.25, 2., 3.75, 47.5] {
            for phase in 0..=64 {
                let offset = phase as f32 / 64.;
                let mut ink = 0.;
                let mut leading = 0.;
                coverage(10. + offset, 10. + offset + width, |x, w, alpha| {
                    assert_eq!(x.fract(), 0.);
                    assert_eq!(w.fract(), 0.);
                    assert!(alpha > 0. && alpha <= 1.);
                    ink += w * alpha;
                    if x == 10. {
                        leading += alpha;
                    }
                });
                assert_eq!(ink, width);
                assert_eq!(leading, width.min(1. - offset));
            }
        }
    }
}
