use super::*;

// Paseo's dark status colors (distinct from the action and destructive colors).
use crate::style::{DANGER, SUCCESS, WARNING};

fn percent(share: Option<f64>) -> String {
    share.map_or_else(|| "–".into(), |v| format!("{}%", (100. * v).round()))
}

fn busy(share: Option<f64>, danger: f64) -> u32 {
    match share {
        Some(v) if v >= danger => DANGER(),
        Some(v) if v >= 0.75 => WARNING(),
        _ => SOFT(),
    }
}

fn row() -> Div {
    h_flex().w_full().flex_wrap().gap_y(space_px(6.))
}

fn quiet(color: u32) -> Rgba {
    if color == SOFT() {
        rgba((SOFT() << 8) | 0x99)
    } else {
        rgb(color)
    }
}

fn suffix(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex_none()
        .ml(space_px(-1.))
        .text_size(text_px(9.))
        .text_color(quiet(color))
        .child(text.into())
}

enum Glyph<'a> {
    Icon(&'static str),
    Initial(&'a str),
}

fn symbol(glyph: Glyph<'_>, quiet: Rgba) -> AnyElement {
    match glyph {
        Glyph::Icon(name) => icon(name, 12.).text_color(quiet).into_any_element(),
        Glyph::Initial(name) => div()
            .flex_none()
            .w(px(12.))
            .text_center()
            .text_size(text_px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(quiet)
            .child(
                name.chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default(),
            )
            .into_any_element(),
    }
}

fn cell(
    glyph: Glyph<'_>,
    value: String,
    tail: Option<Div>,
    color: u32,
    fill: Option<f64>,
    mark: Option<f64>,
) -> Div {
    let quiet = quiet(color);
    let glyph = symbol(glyph, quiet);
    let position = |v: f64| relative(v.clamp(0., 1.) as f32);
    // Shared columns for both rows, wrapping at the plugin's minimum cell width.
    v_flex()
        .flex_none()
        .w(relative(0.2))
        .min_w(px(60.))
        .flex_grow()
        .pr(space_px(4.))
        .gap(space_px(2.))
        .child(
            h_flex()
                .w_full()
                .h(px(16.))
                .gap(space_px(3.))
                .child(glyph)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(color))
                        .child(value),
                )
                .children(tail),
        )
        .child(
            h_flex()
                .w_full()
                .relative()
                .h(px(4.))
                .child(
                    div()
                        .w_full()
                        .h(px(2.))
                        .rounded(radius_px(1.))
                        .bg(rgba((FG() << 8) | 0x14))
                        .when_some(fill, |track, v| {
                            track.child(
                                div()
                                    .h_full()
                                    .w(position(v))
                                    .rounded(radius_px(1.))
                                    .bg(quiet),
                            )
                        }),
                )
                .when_some(mark, |track, v| {
                    track.child(
                        div()
                            .absolute()
                            .left(position(v))
                            .top_0()
                            .w(px(1.))
                            .h_full()
                            .bg(rgba((FG() << 8) | 0x8c)),
                    )
                }),
        )
}

fn network(net: &Value) -> Div {
    let rates = net["rx"].as_f64().zip(net["tx"].as_f64());
    let (label, unit) = if let Some((rx, tx)) = rates {
        let bytes = rx + tx;
        let (value, unit) = if bytes >= 1e9 {
            (bytes / 1e9, "G")
        } else if bytes >= 1e6 {
            (bytes / 1e6, "M")
        } else if bytes >= 1e3 {
            (bytes / 1e3, "K")
        } else {
            (bytes, "")
        };
        let label = if value < 10. && !unit.is_empty() {
            format!("{value:.1}")
        } else {
            value.round().to_string()
        };
        (label, unit)
    } else {
        ("–".into(), "")
    };
    // Full duplex: the label is combined traffic, the bar is the busier direction.
    let fill = rates
        .zip(net["speed"].as_f64().filter(|s| *s > 0.))
        .map(|((rx, tx), speed)| rx.max(tx) / speed);
    let color = busy(fill, 0.9);
    cell(
        Glyph::Icon("arrow-down-up"),
        label,
        (!unit.is_empty()).then(|| suffix(unit, color)),
        color,
        fill,
        None,
    )
}

fn machine(sample: &Value) -> Div {
    let utilization = |name, share| {
        cell(
            Glyph::Icon(name),
            percent(share),
            None,
            busy(share, 0.9),
            share,
            None,
        )
    };
    let load = sample["load"][0].as_f64();
    let cores = sample["ncpu"].as_u64();
    let fill = load
        .zip(cores.filter(|n| *n > 0))
        .map(|(v, n)| v / n as f64);
    let color = busy(fill, 1.);
    row()
        .child(utilization("cpu", sample["cpu"].as_f64()))
        .child(utilization("memory-stick", sample["memUsed"].as_f64()))
        .child(cell(
            Glyph::Icon("activity"),
            load.map_or_else(|| "–".into(), |v| format!("{v:.1}")),
            cores.map(|n| suffix(format!("/{n}"), color)),
            color,
            fill,
            None,
        ))
        .when(sample["gpu"].is_object(), |r| {
            r.child(utilization("gpu", sample["gpu"]["util"].as_f64()))
        })
        .when(sample["net"].is_object(), |r| {
            r.child(network(&sample["net"]))
        })
}

fn provider_glyph(p: &Value) -> Glyph<'_> {
    match string(p, "brand") {
        "openai" => Glyph::Icon("codex"),
        "claude" => Glyph::Icon("claude"),
        "antigravity" => Glyph::Icon("antigravity"),
        "copilot" => Glyph::Icon("copilot"),
        "cursor" => Glyph::Icon("cursor"),
        "devin" => Glyph::Icon("devin"),
        "elevenlabs" => Glyph::Icon("elevenlabs"),
        "gemini" => Glyph::Icon("gemini"),
        "grok" => Glyph::Icon("grok"),
        "kimi" => Glyph::Icon("kimi"),
        "minimax" => Glyph::Icon("minimax"),
        "muse" => Glyph::Icon("muse"),
        "zai" => Glyph::Icon("zai"),
        _ => Glyph::Initial(string(p, "name")),
    }
}

fn remaining_color(left: Option<f64>, normal: u32) -> u32 {
    match left {
        Some(v) if v <= 0.1 => DANGER(),
        Some(v) if v <= 0.3 => WARNING(),
        _ => normal,
    }
}

fn provider(p: &Value) -> Div {
    let left = p["left"].as_f64();
    let color = remaining_color(left, SOFT());
    let pace = p["pace"].as_f64();
    let arrow = pace.filter(|v| (v.abs() * 100.).round() > 0.).map(|v| {
        if v > 0. {
            suffix("▲", SUCCESS())
        } else {
            suffix("▼", WARNING())
        }
    });
    // Pace is share left minus the share of the reset window still to run.
    let mark = left.zip(pace).map(|(remaining, delta)| remaining - delta);
    cell(provider_glyph(p), percent(left), arrow, color, left, mark)
}

fn reset_in(ms: f64) -> String {
    let minutes = (ms / 60_000.).ceil() as i64;
    match minutes {
        ..=0 => "now".into(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h {}m", minutes / 60, minutes % 60),
        _ => format!("{}d {}h", minutes / 1440, minutes / 60 % 24),
    }
}

fn heading(label: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .truncate()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(text_px(13.))
        .text_color(rgb(FG()))
        .child(label.into())
}

fn limit_row(label: Div, left: Div, pace: Div, reset: Div) -> Div {
    h_flex()
        .h(px(21.))
        .gap(space_px(8.))
        .child(label)
        .child(left.w(px(40.)).text_right())
        .child(pace.w(px(40.)).text_right())
        .child(reset.w(px(68.)).text_right())
}

fn limits(p: &Value, elapsed_ms: f64) -> Div {
    let accounts = p["accounts"].as_u64().unwrap_or_default();
    let mut group = v_flex().mt(space_px(6.)).child(
        h_flex()
            .gap(space_px(6.))
            .h(px(22.))
            .child(symbol(provider_glyph(p), rgb(FG())))
            .child(heading(string(p, "name").to_owned()))
            .when(accounts > 1, |s| {
                s.child(format!("{accounts} accounts, pooled"))
            }),
    );
    for limit in p["limits"].as_array().into_iter().flatten() {
        let left = limit["left"].as_f64();
        let pace = limit["pace"].as_f64().map(|v| (100. * v).round() as i32);
        let reset = limit["resetsIn"].as_f64();
        group = group.child(limit_row(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(string(limit, "label").to_owned()),
            div()
                .text_color(rgb(remaining_color(left, FG())))
                .child(percent(left)),
            div().when_some(pace, |s, points| match points.cmp(&0) {
                std::cmp::Ordering::Greater => {
                    s.text_color(rgb(SUCCESS())).child(format!("▲{points}"))
                }
                std::cmp::Ordering::Less => {
                    s.text_color(rgb(WARNING())).child(format!("▼{}", -points))
                }
                std::cmp::Ordering::Equal => s.child("0"),
            }),
            div().child(reset.map_or_else(|| "–".into(), |ms| reset_in(ms - elapsed_ms))),
        ));
    }
    group
}

impl Workspace {
    fn strip_providers(&self) -> &[Value] {
        self.strip_usage.as_array().map_or(&[], Vec::as_slice)
    }

    pub(super) fn has_meters(&self) -> bool {
        self.stats["sample"].is_object() || !self.strip_providers().is_empty()
    }

    fn meter_details(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mut body = v_flex().flex_none().w_full().p(space_px(12.)).child(
            h_flex()
                .gap(space_px(8.))
                .mb(space_px(4.))
                .child(heading("Machine"))
                .child(
                    div()
                        .max_w(px(230.))
                        .truncate()
                        .child(string(&self.stats, "host").to_owned()),
                ),
        );
        if let Some(error) = self.stats["error"].as_str() {
            body = body.child(div().text_color(rgb(DANGER())).child(error.to_owned()));
        } else if self.stats["metrics"].is_null() {
            body = body.child("Waiting for a sample…");
        }
        for metric in self.stats["metrics"].as_array().into_iter().flatten() {
            let field = |i: usize| metric[i].as_str().unwrap_or_default().to_owned();
            let color = busy(
                metric[3].as_f64(),
                if metric[0] == "Load" { 1. } else { 0.9 },
            );
            body = body.child(
                h_flex()
                    .h(px(22.))
                    .gap(space_px(8.))
                    .child(div().w(px(72.)).child(field(0)))
                    .child(
                        div()
                            .text_color(rgb(if color == SOFT() { FG() } else { color }))
                            .child(field(1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_right()
                            .child(field(2)),
                    ),
            );
        }
        body = body.child(
            div()
                .mt(space_px(9.))
                .pt(space_px(8.))
                .border_t_1()
                .border_color(rgb(BORDER()))
                .child(limit_row(
                    heading("OMP limits"),
                    div().child("Left"),
                    div().child("Pace"),
                    div().child("Resets in"),
                )),
        );
        if let Some(error) = &self.strip_error {
            body = body.child(div().text_color(rgb(DANGER())).child(error.clone()));
        } else if self.strip_providers().is_empty() {
            body = body.child(if self.strip_usage.is_null() {
                "Reading provider limits…"
            } else {
                "No usage data."
            });
        }
        let elapsed_ms = self.strip_updated.elapsed().as_secs_f64() * 1000.;
        let popup = div()
            .id("meter-details")
            .occlude()
            .w(px(360.))
            .max_h(px(420.))
            .overflow_y_scroll()
            .bg(rgb(PANEL()))
            .border_1()
            .border_color(rgb(BORDER()))
            .rounded(radius_px(10.))
            .shadow_lg()
            .text_size(text_px(12.))
            .line_height(text_px(17.))
            .text_color(rgb(SOFT()))
            .on_mouse_down_out(cx.listener(|s, _, _, c| {
                s.meters_open = false;
                c.notify();
            }))
            .child(body.children(self.strip_providers().iter().map(|p| limits(p, elapsed_ms))));
        deferred(
            anchored()
                .anchor(Corner::BottomLeft)
                .offset(point(px(8.), px(-5.)))
                .snap_to_window_with_margin(px(8.))
                .child(popup),
        )
        .with_priority(1)
    }

    pub(super) fn meters(&self, cx: &Context<Self>) -> Div {
        if !self.has_meters() {
            let Some(key) = self.plugins.read(cx).stats_grant_key() else {
                return div();
            };
            return div()
                .flex_none()
                .w_full()
                .border_t_1()
                .border_color(rgb(LINE()))
                .child(
                    div()
                        .id("machine-stats-access")
                        .px(space_px(14.))
                        .py(space_px(8.))
                        .cursor_pointer()
                        .text_color(rgb(ACCENT()))
                        .hover(|s| s.bg(rgb(HOVER())))
                        .child("Allow machine stats and usage on this device")
                        .on_click(cx.listener(move |s, _, _, _| {
                            s.sender.send(json!({
                                "type": "plugin.allow", "key": key, "allow": true
                            }));
                        })),
                );
        }
        let sample = &self.stats["sample"];
        let providers = self.strip_providers();
        let was_open = self.meters_open;
        div()
            .relative()
            .flex_none()
            .w_full()
            .child(
                v_flex()
                    .id("machine-stats")
                    .w_full()
                    .border_t_1()
                    .border_color(rgb(LINE()))
                    .bg(rgb(SIDE()))
                    .px(space_px(14.))
                    .py(space_px(10.5))
                    .gap(space_px(6.))
                    .text_size(text_px(12.))
                    .line_height(text_px(16.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER())))
                    .when(sample.is_object(), |s| s.child(machine(sample)))
                    .when(!providers.is_empty(), |s| {
                        s.child(row().children(providers.iter().map(provider)))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |s, _, w, c| {
                            w.prevent_default();
                            s.meters_open = !was_open;
                            c.notify();
                        }),
                    ),
            )
            .when(was_open, |s| {
                s.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .child(self.meter_details(cx)),
                )
            })
    }
}
