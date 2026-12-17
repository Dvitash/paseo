use gpui::{prelude::*, *};
use gpui_component::input::InputState;

use crate::preview::Preview;
use crate::style::{ACCENT, px};

const ADVANCE: f32 = 4.8;
/// assets/slots.ttf, registered at startup. Its only glyphs are blank slots.
pub(super) const FAMILY: &str = "Paseo Slots";
const MARKER: char = '\u{10e000}';

pub(crate) fn sent_pills(
    parts: &[serde_json::Value],
    preview: impl Fn(&str) -> Option<Entity<Preview>>,
) -> SlotText {
    let (text, entries) = sent_text(parts, preview);
    SlotText { text, entries }
}

#[derive(IntoElement)]
pub(crate) struct SlotText {
    text: String,
    entries: Vec<Marker>,
}

struct Marker {
    at: usize,
    preview: Option<Entity<Preview>>,
    label: SharedString,
}

impl RenderOnce for SlotText {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let len = self.text.len();
        let mut body = StyledText::new(self.text);
        // GPUI on Linux removes fonts without a Latin 'm' on explicit lookup.
        // Cosmic Text finds the bundled slots through fallback instead.
        if cfg!(windows) {
            body = body.with_runs(slot_runs(len, &self.entries, &window.text_style()));
        }
        let layout = body.layout().clone();
        div().relative().child(body).child(
            canvas(
                |_, _, _| (),
                move |_, _, window, cx| {
                    let left = layout.bounds().left();
                    let line_height = layout.line_height();
                    for Marker { at, preview, label } in self.entries {
                        let (Some(start), Some(end)) = (
                            layout.position_for_index(at),
                            layout.position_for_index(at + MARKER.len_utf8()),
                        ) else {
                            continue;
                        };
                        if let Some(slot) = slot_bounds(start, end, left, line_height) {
                            let chip = slot.inset(px(1.5));
                            window.with_content_mask(
                                Some(ContentMask { bounds: chip }),
                                |window| {
                                    paint(chip, preview.as_ref(), label, window, cx);
                                },
                            );
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        )
    }
}

fn sent_text(
    parts: &[serde_json::Value],
    preview: impl Fn(&str) -> Option<Entity<Preview>>,
) -> (String, Vec<Marker>) {
    let mut text = String::new();
    let mut markers = Vec::new();
    for part in parts {
        text.push_str(part["before"].as_str().unwrap_or_default());
        if let Some(label) = part["label"].as_str() {
            markers.push(Marker {
                at: text.len(),
                preview: part["id"].as_str().and_then(&preview),
                label: SharedString::new(label),
            });
            text.push(MARKER);
        }
    }
    (text, markers)
}

// Each marker gets its own run in the slot font. Font fallback can't be
// trusted to find it: DirectWrite only falls back to system fonts, so the
// marker shaped as a narrow tofu and the pill covered the following words.
fn slot_runs(len: usize, markers: &[Marker], style: &TextStyle) -> Vec<TextRun> {
    let mut slot = style.to_run(MARKER.len_utf8());
    slot.font.family = FAMILY.into();
    let mut runs = Vec::with_capacity(markers.len() * 2 + 1);
    let mut ix = 0;
    for &Marker { at, .. } in markers {
        if at > ix {
            runs.push(style.to_run(at - ix));
        }
        runs.push(slot.clone());
        ix = at + MARKER.len_utf8();
    }
    if ix < len {
        runs.push(style.to_run(len - ix));
    }
    runs
}

// The chip covers exactly the advance text layout reserved for its marker.
// gpui puts an index on a soft wrap at the end of the line above, so a marker
// that starts a wrapped line reports a start above its end.
fn slot_bounds(
    start: Point<Pixels>,
    end: Point<Pixels>,
    left: Pixels,
    line_height: Pixels,
) -> Option<Bounds<Pixels>> {
    let origin = if end.y > start.y {
        point(left, end.y)
    } else {
        start
    };
    (end.x > origin.x).then(|| Bounds::from_corners(origin, point(end.x, origin.y + line_height)))
}

pub(super) fn layer(
    input: Entity<InputState>,
    entries: Vec<(usize, Entity<Preview>, String)>,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            input.update(cx, |input, cx| {
                let mut scroll = None;
                for (start, preview, label) in entries {
                    let end = start + 2;
                    let Some(mut slot) = input.bounds_for_range(start..end, bounds, window, cx)
                    else {
                        continue;
                    };
                    if slot.size.width <= px(0.) {
                        // A soft wrap puts the end caret on the next line. Offscreen
                        // ranges instead collapse both endpoints to the same point.
                        let Some(after) = input.bounds_for_range(end..end, bounds, window, cx)
                        else {
                            continue;
                        };
                        if after.top() <= slot.top() {
                            continue;
                        }
                        let em = window.text_style().font_size.to_pixels(window.rem_size());
                        slot.size.width = em * ADVANCE;
                    }
                    if scroll.is_none() {
                        scroll = scroll_y(bounds, slot, |y| {
                            let p = point(bounds.left(), bounds.top() - y);
                            input.character_index_for_point(p, window, cx).is_some()
                        });
                    }
                    let Some(y) = scroll else { continue };
                    slot.origin.y -= y;
                    let chip = slot.inset(px(1.5));
                    let clip = chip.intersect(&bounds);
                    if !clip.is_empty() {
                        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                            paint(chip, Some(&preview), label.into(), window, cx);
                        });
                    }
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

// InputState's range bounds use document coordinates, but hit testing uses
// the scrolled text origin. Find that top edge once, searching only offsets
// that would put this marker in the viewport, even for a long wrapped line.
fn scroll_y(
    viewport: Bounds<Pixels>,
    slot: Bounds<Pixels>,
    mut hit: impl FnMut(Pixels) -> bool,
) -> Option<Pixels> {
    if !hit(px(0.125)) && hit(px(0.)) {
        return Some(px(0.));
    }
    let min = (slot.top() - viewport.bottom()).max(px(0.));
    let mut high = slot.bottom() - viewport.top();
    if hit(high) {
        return None;
    }
    while high > min {
        let mut low = (high - slot.size.height).max(min);
        if hit(low) {
            for _ in 0..8 {
                let mid = (low + high) / 2.;
                if hit(mid) {
                    low = mid;
                } else {
                    high = mid;
                }
            }
            return Some(low);
        }
        high = low;
    }
    None
}

fn paint(
    chip: Bounds<Pixels>,
    preview: Option<&Entity<Preview>>,
    label: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    // Sized from the chip, which follows the line height, so zoom and text
    // scale keep the icon and label inside it.
    let height = chip.size.height;
    let pad = height / 4.5;
    let accent = Hsla::from(rgb(ACCENT()));
    window.paint_quad(quad(
        chip,
        height / 3.,
        accent.opacity(0.14),
        px(1.),
        accent.opacity(0.35),
        BorderStyle::default(),
    ));
    let side = height * (8. / 9.);
    let icon = Bounds::new(
        point(chip.left() + pad, chip.center().y - side / 2.),
        size(side, side),
    );
    if let Some(image) = preview.and_then(|view| view.read(cx).thumbnail()) {
        let fitted = ObjectFit::Contain.get_bounds(icon, image.size(0));
        let _ = window.paint_image(fitted, (side / 8.).into(), image, 0, false);
    } else {
        let _ = window.paint_svg(icon, "file-text".into(), Default::default(), accent, cx);
    }
    let x = icon.right() + pad;
    let available = chip.right() - x - pad * 0.75;
    if available <= px(0.) {
        return;
    }
    let mut run = window.text_style().to_run(label.len());
    run.color = accent;
    let runs = [run];
    let font_size = height * (2. / 3.);
    let mut line = window
        .text_system()
        .shape_line(label, font_size, &runs, None);
    if line.width > available {
        let size = font_size * (available / line.width);
        line = window
            .text_system()
            .shape_line(line.text, size, &runs, None);
    }
    let _ = line.paint(point(x, chip.top()), height, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    fn parts() -> [serde_json::Value; 4] {
        [
            json!({"before": "𝄞 é ", "label": "Image 1", "id": "a"}),
            json!({"before": "", "label": "File 1"}),
            json!({"before": " then ", "label": "Image 1", "id": "a"}),
            json!({"before": " end"}),
        ]
    }

    #[test]
    fn sent_markers_follow_multibyte_text_and_adjacent_or_repeated_pills() {
        let parts = parts();
        let (text, markers) = sent_text(&parts, |_| None);
        assert_eq!(text, "𝄞 é \u{10e000}\u{10e000} then \u{10e000} end");
        assert_eq!(
            markers
                .iter()
                .map(|m| (m.at, m.label.as_ref()))
                .collect::<Vec<_>>(),
            [(8, "Image 1"), (12, "File 1"), (22, "Image 1")]
        );
    }

    #[test]
    fn only_markers_are_shaped_with_the_slot_font() {
        let style = TextStyle::default();
        let parts = parts();
        let (text, markers) = sent_text(&parts, |_| None);
        let spans = slot_runs(text.len(), &markers, &style)
            .iter()
            .scan(0, |ix, run| {
                let start = *ix;
                *ix += run.len;
                Some((start..*ix, run.font.family.as_ref() == FAMILY))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            spans,
            [
                (0..8, false),
                (8..12, true),
                (12..16, true),
                (16..22, false),
                (22..26, true),
                (26..30, false),
            ]
        );
        let (text, markers) = sent_text(&[json!({"label":"Image 1"})], |_| None);
        let lone = slot_runs(text.len(), &markers, &style);
        assert_eq!(lone.len(), 1);
        assert_eq!(lone[0].font.family.as_ref(), FAMILY);
    }

    #[cfg(windows)]
    #[test]
    fn directwrite_reserves_the_full_attachment_width() {
        let app = Application::headless();
        let system = app.text_system();
        system
            .add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
                "../../assets/slots.ttf"
            ))])
            .unwrap();
        let (text, markers) = sent_text(
            &[
                json!({"before":"right here: ", "label":"Image 1"}),
                json!({"before":" with a moon and sun icon"}),
            ],
            |_| None,
        );
        let runs = slot_runs(text.len(), &markers, &TextStyle::default());
        let font = system.resolve_font(&runs[1].font);
        for size in [10.5, 15., 24.] {
            let width = system.advance(font, gpui::px(size), MARKER).unwrap().width;
            assert!((width - gpui::px(size * ADVANCE)).abs() < gpui::px(0.1));
        }
    }

    #[test]
    fn chips_cover_only_their_marker_advance() {
        let p = |x: f32, y: f32| point(gpui::px(x), gpui::px(y));
        let (left, line) = (gpui::px(10.), gpui::px(21.));
        // Mid-line: the chip ends where the next word begins.
        assert_eq!(
            slot_bounds(p(90., 0.), p(162., 0.), left, line),
            Some(Bounds::from_corners(p(90., 0.), p(162., 21.)))
        );
        // Starting a soft-wrapped line, whose start gpui reports on the line above.
        assert_eq!(
            slot_bounds(p(300., 0.), p(82., 21.), left, line),
            Some(Bounds::from_corners(p(10., 21.), p(82., 42.)))
        );
        // A marker with no advance has no room for a chip.
        assert_eq!(slot_bounds(p(90., 0.), p(90., 0.), left, line), None);
    }
}
