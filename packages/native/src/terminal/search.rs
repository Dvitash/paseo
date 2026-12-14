use super::*;
use alacritty_terminal::{
    index::{Column, Direction},
    term::search::{RegexIter, RegexSearch},
};
use gpui::{AppContext, Div, Entity, Focusable, KeyDownEvent, Stateful, Task};
use gpui_component::{
    input::{self, Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use std::time::Duration;

pub(super) struct Search {
    pub(super) matches: Vec<Match>,
    pub(super) active: usize,
    pub(super) open: bool,
    input: Entity<InputState>,
    regex: Option<RegexSearch>,
    pending: Option<Task<()>>,
}

impl Search {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Terminal>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in terminal"));
        cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) && this.search.open {
                this.search_query(cx);
            }
        })
        .detach();
        Self {
            matches: Vec::new(),
            active: 0,
            open: false,
            input,
            regex: None,
            pending: None,
        }
    }

    fn scan(&mut self, term: &Term<VoidListener>) {
        self.pending = None;
        self.matches.clear();
        if let Some(regex) = &mut self.regex {
            self.matches.extend(RegexIter::new(
                CellPos::new(term.topmost_line(), Column(0)),
                CellPos::new(term.bottommost_line(), term.last_column()),
                Direction::Right,
                term,
                regex,
            ));
        }
        self.active = self.active.min(self.matches.len().saturating_sub(1));
    }
}

impl Terminal {
    pub(super) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search.open {
            self.search.open = true;
            self.search_query(cx);
        }
        self.search
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        let focus = self.search.input.focus_handle(cx);
        window.on_next_frame(move |window, cx| {
            if focus.is_focused(window) {
                focus.dispatch_action(&input::SelectAll, window, cx);
            }
        });
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.open = false;
        self.search.pending = None;
        self.search.regex = None;
        self.search.matches = Vec::new();
        self.search.active = 0;
        self.focus.focus(window);
        cx.notify();
    }

    fn search_query(&mut self, cx: &mut Context<Self>) {
        let query = self.search.input.read(cx).value();
        self.search.regex = if query.is_empty() {
            None
        } else {
            RegexSearch::new(&regex::escape(&query)).ok()
        };
        self.search.scan(&self.term);
        // Prefer the latest hit in or above the current viewport, wrapping at the top.
        let bottom = self.term.bottommost_line().0 - self.term.grid().display_offset() as i32;
        self.search.active = self
            .search
            .matches
            .partition_point(|hit| hit.start().line.0 <= bottom)
            .checked_sub(1)
            .unwrap_or_else(|| self.search.matches.len().saturating_sub(1));
        self.reveal_match();
        cx.notify();
    }

    pub(super) fn refresh_search(&mut self, cx: &mut Context<Self>) {
        if self.search.regex.is_none() || self.search.pending.is_some() {
            return;
        }
        // Coalesce output bursts without postponing updates indefinitely on a busy shell.
        self.search.pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.search.scan(&this.term);
                cx.notify();
            });
        }));
    }

    fn reveal_match(&mut self) {
        if let Some(hit) = self.search.matches.get(self.search.active) {
            // Keep the first line below the floating bar when scrolling up, but
            // don't push the end of a wrapped match out of a short viewport.
            let mut start = *hit.start();
            let rows = hit.end().line.0 - start.line.0 + 1;
            let spare = (self.term.screen_lines() as i32 - rows).max(0);
            start.line.0 -= spare.min((px(46.) / self.line).ceil() as i32);
            self.term.scroll_to_point(*hit.end());
            self.term.scroll_to_point(start);
        }
    }

    fn step_match(&mut self, previous: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.pending.is_some() {
            self.search.scan(&self.term);
        }
        let count = self.search.matches.len();
        if count > 0 {
            let step = if previous { count - 1 } else { 1 };
            self.search.active = (self.search.active + step) % count;
            self.reveal_match();
        }
        self.search
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    pub(super) fn search_bar(&self, cx: &mut Context<Self>) -> Div {
        let count = self.search.matches.len();
        let label = if self.search.input.read(cx).text().len() == 0 {
            String::new()
        } else if self.search.regex.is_none() {
            "Too long".into()
        } else if count == 0 {
            "0 / 0".into()
        } else {
            format!("{} / {count}", self.search.active + 1)
        };
        div()
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .w(gpui::relative(0.96))
            .max_w(px(368.))
            .h(px(38.))
            .flex()
            .items_center()
            .gap(space_px(4.))
            .pl(space_px(10.))
            .pr(space_px(5.))
            .rounded(radius_px(8.))
            .bg(rgb(style::PANEL()))
            .border_1()
            .border_color(rgb(style::BORDER()))
            .shadow_md()
            .occlude()
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                this.close_search(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::Enter, window, cx| {
                cx.stop_propagation();
                this.step_match(false, window, cx);
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" && event.keystroke.modifiers.shift {
                    cx.stop_propagation();
                    this.step_match(true, window, cx);
                }
            }))
            .child(style::icon("search", 14.))
            .child(
                div().min_w_0().flex_1().child(
                    Input::new(&self.search.input)
                        .appearance(false)
                        .px_0()
                        .text_size(text_px(14.))
                        .text_color(rgb(FG())),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(text_px(12.))
                    .text_color(rgb(style::SOFT()))
                    .child(label),
            )
            .child(
                search_button("chevron-up", "Previous match · Shift+Enter")
                    .on_click(cx.listener(|this, _, w, c| this.step_match(true, w, c))),
            )
            .child(
                search_button("chevron-down", "Next match · Enter")
                    .on_click(cx.listener(|this, _, w, c| this.step_match(false, w, c))),
            )
            .child(
                search_button("x", "Close · Escape")
                    .on_click(cx.listener(|this, _, w, c| this.close_search(w, c))),
            )
    }
}

fn search_button(icon: &'static str, hint: &'static str) -> Stateful<Div> {
    div()
        .id(icon)
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius_px(5.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(style::BORDER())))
        .child(style::icon(icon, 16.))
        .tooltip(move |w, cx| Tooltip::new(hint).build(w, cx))
}
