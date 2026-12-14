use gpui::{prelude::*, *};
use gpui_component::input::InputState;

use crate::preview::Preview;
use crate::style::{ACCENT, px};

const ADVANCE: f32 = 4.8;

pub(crate) fn sent_pills(
    parts: &[serde_json::Value],
    preview: impl Fn(&str) -> Option<Entity<Preview>>,
) -> Div {
    let mut text = String::new();
    let mut entries = Vec::new();
    for part in parts {
        text.push_str(part["before"].as_str().unwrap_or_default());
        if let Some(label) = part["label"].as_str() {
            entries.push((
                text.len(),
                part["id"].as_str().and_then(&preview),
                SharedString::new(label),
            ));
            text.push('\u{10e000}');
        }
    }
    let body = StyledText::new(text);
    let layout = body.layout().clone();
    div().relative().child(body).child(
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                for (index, view, label) in entries {
                    if let Some(origin) = layout.position_for_index(index) {
                        let slot = Bounds::new(origin, size(px(15.) * ADVANCE, px(21.)));
                        paint(slot.inset(px(1.5)), view.as_ref(), label, window, cx);
                    }
                }
            },
        )
        .absolute()
        .inset_0(),
    )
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
    let accent = Hsla::from(rgb(ACCENT()));
    window.paint_quad(quad(
        chip,
        px(6.),
        accent.opacity(0.14),
        px(1.),
        accent.opacity(0.35),
        BorderStyle::default(),
    ));
    let icon = Bounds::new(
        point(chip.left() + px(4.), chip.center().y - px(8.)),
        size(px(16.), px(16.)),
    );
    if let Some(image) = preview.and_then(|view| view.read(cx).thumbnail()) {
        let fitted = ObjectFit::Contain.get_bounds(icon, image.size(0));
        let _ = window.paint_image(fitted, px(2.).into(), image, 0, false);
    } else {
        let _ = window.paint_svg(icon, "file-text".into(), Default::default(), accent, cx);
    }
    let mut run = window.text_style().to_run(label.len());
    run.color = accent;
    let runs = [run];
    let mut line = window.text_system().shape_line(label, px(12.), &runs, None);
    let x = icon.right() + px(4.);
    let available = chip.right() - x - px(3.);
    if line.width > available && available > px(0.) {
        let size = px(12.) * (available / line.width);
        line = window
            .text_system()
            .shape_line(line.text, size, &runs, None);
    }
    let _ = line.paint(point(x, chip.top()), chip.size.height, window, cx);
}
