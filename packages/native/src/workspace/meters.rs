use super::*;

// Paseo's dark status colors (distinct from the action and destructive colors).
const SUCCESS: u32 = 0x6cb17b;
const WARNING: u32 = 0xc09664;
const DANGER: u32 = 0xd8847b;

fn percent(share: Option<f64>) -> String {
    share.map_or_else(|| "–".into(), |v| format!("{}%", (100. * v).round()))
}

fn busy(share: Option<f64>, danger: f64) -> u32 {
    match share {
        Some(v) if v >= danger => DANGER,
        Some(v) if v >= 0.75 => WARNING,
        _ => SOFT,
    }
}

fn row() -> Div {
    h_flex().w_full().flex_wrap().gap_y(px(6.))
}

fn quiet(color: u32) -> Rgba {
    if color == SOFT {
        rgba((SOFT << 8) | 0x99)
    } else {
        rgb(color)
    }
}

fn suffix(text: impl Into<SharedString>, color: u32) -> Div {
    div()
        .flex_none()
        .ml(px(-1.))
        .text_size(px(9.))
        .text_color(quiet(color))
        .child(text.into())
}

enum Glyph<'a> {
    Icon(&'static str),
    Initial(&'a str),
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
    let glyph = match glyph {
        Glyph::Icon(name) => icon(name, 12.).text_color(quiet).into_any_element(),
        Glyph::Initial(name) => div()
            .flex_none()
            .w(px(12.))
            .text_center()
            .text_size(px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(quiet)
            .child(
                name.chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_default(),
            )
            .into_any_element(),
    };
    let position = |v: f64| relative(v.clamp(0., 1.) as f32);
    // Shared columns for both rows, wrapping at the plugin's minimum cell width.
    v_flex()
        .flex_none()
        .w(relative(0.2))
        .min_w(px(60.))
        .flex_grow()
        .pr(px(4.))
        .gap(px(2.))
        .child(
            h_flex()
                .w_full()
                .h(px(16.))
                .gap(px(3.))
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
                        .rounded(px(1.))
                        .bg(rgba((FG << 8) | 0x14))
                        .when_some(fill, |track, v| {
                            track.child(div().h_full().w(position(v)).rounded(px(1.)).bg(quiet))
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
                            .bg(rgba((FG << 8) | 0x8c)),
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

fn provider(p: &Value) -> Div {
    let glyph = match string(p, "brand") {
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
    };
    let left = p["left"].as_f64();
    let color = match left {
        Some(v) if v <= 0.1 => DANGER,
        Some(v) if v <= 0.3 => WARNING,
        _ => SOFT,
    };
    let pace = p["pace"].as_f64();
    let arrow = pace.filter(|v| (v.abs() * 100.).round() > 0.).map(|v| {
        if v > 0. {
            suffix("▲", SUCCESS)
        } else {
            suffix("▼", WARNING)
        }
    });
    // Pace is share left minus the share of the reset window still to run.
    let mark = left.zip(pace).map(|(remaining, delta)| remaining - delta);
    cell(glyph, percent(left), arrow, color, left, mark)
}

impl Workspace {
    pub(super) fn meters(&self, cx: &Context<Self>) -> Div {
        let sample = &self.stats["sample"];
        let providers = self
            .strip_usage
            .as_array()
            .filter(|entries| !entries.is_empty());
        if !sample.is_object() && providers.is_none() {
            return div();
        }
        div().flex_none().w_full().child(
            v_flex()
                .id("machine-stats")
                .w_full()
                .border_t_1()
                .border_color(rgb(LINE))
                .bg(rgb(SIDE))
                .px(px(14.))
                .py(px(10.5))
                .gap(px(6.))
                .text_size(px(12.))
                .line_height(px(16.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(HOVER)))
                .when(sample.is_object(), |s| s.child(machine(sample)))
                .when_some(providers, |s, entries| {
                    s.child(row().children(entries.iter().map(provider)))
                })
                .on_click(cx.listener(|s, _, w, c| s.show_board("machine", None, false, w, c))),
        )
    }
}
