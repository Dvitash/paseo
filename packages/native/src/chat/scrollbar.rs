use super::{INK, px};
use gpui::{
    Bounds, Context, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Task, Window, canvas, div, fill, point, prelude::*, rgb, size,
};
use std::time::{Duration, Instant};

pub(super) const TRACK_WIDTH: f32 = 12.;
const HOLD: Duration = Duration::from_secs(1);
const FADE: Duration = Duration::from_millis(300);

struct Thumb {
    top: Pixels,
    height: Pixels,
    travel: Pixels,
    range: Pixels,
}

impl Thumb {
    fn for_list(list: &ListState) -> Option<Self> {
        let viewport = list.viewport_bounds();
        let range = list.max_offset_for_scrollbar().height;
        let track = viewport.size.height - px(4.);
        if range <= px(0.) || track <= px(0.) {
            return None;
        }
        let fraction = viewport.size.height / (viewport.size.height + range);
        let height = (track * fraction).max(px(32.).min(track * 0.5));
        let travel = track - height;
        let progress = (-list.scroll_px_offset_for_scrollbar().y / range).clamp(0., 1.);
        Some(Self {
            top: viewport.top() + px(2.) + travel * progress,
            height,
            travel,
            range,
        })
    }
}

pub(super) struct ChatScrollbar {
    list: ListState,
    last_scroll: Option<Instant>,
    wake: Option<Task<()>>,
    hovered: bool,
    grab: Option<Pixels>,
    transition: Option<Instant>,
}

impl ChatScrollbar {
    pub(super) fn new(list: ListState, cx: &mut Context<Self>) -> Self {
        // An incoming message can change the measured height without a scroll.
        list.set_scroll_handler(cx.listener(|this, _, _, cx| this.flash(cx)));
        Self {
            list,
            last_scroll: None,
            wake: None,
            hovered: false,
            grab: None,
            transition: None,
        }
    }

    pub(super) fn flash(&mut self, cx: &mut Context<Self>) {
        self.last_scroll = Some(Instant::now());
        cx.notify();
    }

    fn active(&self) -> bool {
        self.hovered || self.grab.is_some()
    }

    fn visibility(&mut self, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        if self.active() {
            return 1.;
        }
        let Some(last) = self.last_scroll else {
            return 0.;
        };
        let elapsed = last.elapsed();
        if elapsed < HOLD {
            // Share one wakeup across a burst of wheel events.
            self.wake.get_or_insert_with(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(HOLD - elapsed).await;
                    let _ = this.update(cx, |this, cx| {
                        this.wake = None;
                        cx.notify();
                    });
                })
            });
            return 1.;
        }
        if elapsed < HOLD + FADE {
            window.request_animation_frame();
            return 1. - (elapsed - HOLD).as_secs_f32() / FADE.as_secs_f32();
        }
        0.
    }

    fn seek(&self, y: Pixels, window: &mut Window) {
        if let (Some(grab), Some(thumb)) = (self.grab, Thumb::for_list(&self.list)) {
            let y = y - self.list.viewport_bounds().top() - px(2.) - grab;
            let offset = thumb.range * (y / thumb.travel).clamp(0., 1.);
            self.list.set_offset_from_scrollbar(point(px(0.), -offset));
            window.refresh();
        }
    }

    fn release(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.grab.take().is_some() {
            self.list.scrollbar_drag_ended();
            let viewport = self.list.viewport_bounds();
            self.hovered = viewport.contains(&event.position)
                && event.position.x >= viewport.right() - px(TRACK_WIDTH);
            if !self.hovered {
                self.transition = Some(Instant::now());
            }
            self.flash(cx);
        }
    }
}

impl Render for ChatScrollbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let opacity = self.visibility(window, cx);
        let t = self
            .transition
            .map_or(1., |start| (start.elapsed().as_secs_f32() / 0.12).min(1.));
        if t < 1. {
            window.request_animation_frame();
        }
        let active = if self.active() { t } else { 1. - t };
        let list = self.list.clone();
        let drag = self.grab.map(|_| {
            cx.listener(|this, event: &MouseMoveEvent, window, _| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.seek(event.position.y, window);
                }
            })
        });
        div()
            .id("chat-scrollbar")
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(px(TRACK_WIDTH))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.hovered = *hovered;
                if this.grab.is_none() {
                    this.transition = Some(Instant::now());
                    this.flash(cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let Some(thumb) = Thumb::for_list(&this.list) else {
                        return;
                    };
                    cx.stop_propagation();
                    this.list.scrollbar_drag_started();
                    let grab = event.position.y - thumb.top;
                    if (px(0.)..=thumb.height).contains(&grab) {
                        this.grab = Some(grab);
                    } else {
                        this.grab = Some(thumb.height * 0.5);
                        this.seek(event.position.y, window);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if let Some(drag) = drag {
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, w, cx| {
                                if phase.capture() {
                                    drag(event, w, cx);
                                }
                            });
                        }
                        // Read the list after layout, including newly measured rows.
                        if opacity > 0.
                            && let Some(thumb) = Thumb::for_list(&list)
                        {
                            let width = px(6. + 2. * active);
                            let origin = point(bounds.right() - px(2.) - width, thumb.top);
                            let rect = Bounds::new(origin, size(width, thumb.height));
                            let mut color = rgb(INK());
                            color.a = (0.32 + 0.14 * active) * opacity;
                            window.paint_quad(fill(rect, color).corner_radii(width * 0.5));
                        }
                    },
                )
                .size_full(),
            )
    }
}
