use crate::style::{BG, BORDER, BUBBLE, FG, PANEL, icon, px, radius_px, space_px};
use gpui::{prelude::*, *};
use gpui_component::{h_flex, tooltip::Tooltip, v_flex};

type Close<T> = fn(&mut T, &mut Window, &mut Context<T>);

const HEADER_HEIGHT: f32 = 48.;

pub(crate) fn body_height(panel_height: Pixels) -> Pixels {
    panel_height - px(HEADER_HEIGHT) - gpui::px(2.)
}

// A fixed-height body fills the frame; a form can instead size to its contents
// and scroll under the header. Workspace routes Escape to the topmost layer.
pub(crate) fn frame<T: 'static>(
    id: &'static str,
    window: &Window,
    width: Pixels,
    height: Option<Pixels>,
    header: impl IntoElement,
    body: impl IntoElement,
    cx: &Context<T>,
    close: Option<Close<T>>,
) -> Div {
    let viewport = window.viewport_size();
    let max_height = body_height(viewport.height - px(32.));
    let dismiss = move |s: &mut T, _: &ClickEvent, w: &mut Window, c: &mut Context<T>| {
        c.stop_propagation();
        if let Some(close) = close {
            close(s, w, c);
        }
    };
    let header = h_flex()
        .flex_none()
        .w_full()
        .h(px(HEADER_HEIGHT))
        .px_3()
        .gap(space_px(8.))
        .bg(rgb(PANEL()))
        .border_b_1()
        .border_color(rgb(BORDER()))
        .child(header)
        .when(close.is_some(), |row| {
            row.child(
                h_flex()
                    .id("pip-close")
                    .flex_none()
                    .size(px(30.))
                    .justify_center()
                    .rounded(radius_px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(BUBBLE())))
                    .tooltip(|w, cx| Tooltip::new("Close · Esc").build(w, cx))
                    .child(icon("x", 16.))
                    .on_click(cx.listener(dismiss)),
            )
        });
    let content = v_flex().id("pip-body").w_full().min_h_0().min_w_0();
    let content = match height {
        Some(height) => content.h(height.min(max_height)).overflow_hidden(),
        None => content.max_h(max_height).overflow_y_scroll(),
    };
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .absolute()
                .inset_0()
                .id((id, 0usize))
                .bg(rgba(0x000000a8))
                .occlude()
                .on_click(cx.listener(dismiss)),
        )
        .child(
            v_flex()
                .id(id)
                .w(width.min(viewport.width - px(32.)))
                .rounded_lg()
                .border_1()
                .border_color(rgb(BORDER()))
                // The shadow shader blurs the full area behind the opaque preview.
                .when(!crate::style::software_rendering(), |panel| {
                    panel.shadow_lg()
                })
                .bg(rgb(BG()))
                .text_color(rgb(FG()))
                .overflow_hidden()
                .occlude()
                .child(header)
                .child(content.child(body)),
        )
}
