use super::*;
use gpui_component::tooltip::Tooltip;
use sidebar::Status;
use std::ops::Range;

fn spawn_button(glyph: &'static str, hint: &'static str, busy: bool) -> Stateful<Div> {
    h_flex()
        .id(hint)
        .size(px(26.))
        .flex_none()
        .justify_center()
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(BORDER))
        .bg(rgb(PANEL))
        .tooltip(move |w, c| Tooltip::new(hint).build(w, c))
        .when(!busy, |s| {
            s.cursor_pointer()
                .hover(|s| s.bg(rgb(SELECTED)))
                .child(icon(glyph, 15.).text_color(rgb(FG)))
        })
        .when(busy, |s| {
            s.opacity(0.6).child(spinner("starting", 14., SOFT))
        })
}

impl Workspace {
    pub(super) fn terminals(&self, cx: &Context<Self>) -> Div {
        let count = self.adhoc.as_array().map_or(0, Vec::len);
        let spawning = self.adhoc_spawning.is_some();
        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .text_color(rgb(SOFT))
            .child(
                h_flex()
                    .flex_none()
                    .px(px(11.))
                    .pt(px(9.))
                    .pb(px(6.))
                    .text_size(px(12.5))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("TERMINALS"))
                    .when(count > 0, |s| {
                        s.child(div().ml(px(6.)).child(count.to_string()))
                    })
                    .child(div().flex_1())
                    .child(
                        spawn_button("bot", "New agent in /tmp", spawning).when(!spawning, |s| {
                            s.on_click(cx.listener(|this, _, w, c| this.start_agent(w, c)))
                        }),
                    )
                    .child(
                        spawn_button("terminal", "New terminal in /tmp", false)
                            .ml(px(4.))
                            .on_click(cx.listener(|this, _, w, c| {
                                this.create("/tmp".into(), true, false, w, c);
                            })),
                    ),
            )
            .when(count == 0, |s| {
                s.child(
                    div()
                        .px(px(16.))
                        .py(px(6.))
                        .text_size(px(14.))
                        .child("No agents or terminals"),
                )
            })
            .child(
                uniform_list(
                    "adhoc-rows",
                    count,
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        range.map(|ix| this.adhoc_row(ix, cx)).collect()
                    }),
                )
                .track_scroll(self.adhoc_scroll.clone())
                .w_full()
                .min_h_0()
                .flex_1(),
            )
    }

    fn start_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The daemon accepts caller-selected IDs. Keep the same tab and editor
        // even if the directory push arrives before the creation response.
        let id = uuid::Uuid::new_v4().to_string();
        self.adhoc_spawning = Some(id.clone());
        self.sender.send(json!({"type":"adhoc.create", "id":id}));
        let tab = self.conversation(&id, "/tmp", false, window, cx);
        self.tabs.insert(id.clone(), tab);
        self.open(&id, false, window, cx);
    }

    fn adhoc_row(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let entry = &self.adhoc[ix];
        let id = string(entry, "id");
        let terminal = entry["kind"] == "terminal";
        let active = if terminal {
            self.pty_tabs
                .get(id)
                .is_some_and(|tab| self.nav.active() == Some(tab.as_str()))
        } else {
            self.nav.active() == Some(id)
        };
        let glyph = if terminal {
            "terminal"
        } else {
            provider_icon(string(entry, "provider"))
        };
        let color = match (active, terminal) {
            (true, true) => ACCENT,
            (true, false) => FG,
            _ => SOFT,
        };
        let status = Status::of(entry);
        let mark = h_flex()
            .relative()
            .size(px(16.))
            .justify_center()
            .flex_none()
            .child(icon(glyph, if terminal { 14. } else { 16. }).text_color(rgb(color)))
            .when(self.show_status && status != Status::Idle, |s| {
                s.child(status.corner(if active { SELECTED } else { SIDE }))
            });
        let depth = entry["depth"].as_u64().unwrap_or_default();
        let key = id.to_owned();
        let row = h_flex()
            .id(("adhoc", ix))
            .w_full()
            .min_w_0()
            .h(px(32.))
            .overflow_hidden()
            .pl(px(11. + 14. * depth.saturating_sub(1) as f32))
            .pr(px(10.))
            .gap(px(9.))
            .rounded(px(6.))
            .cursor_pointer()
            .text_size(px(15.))
            .text_color(rgb(FG))
            .when(active, |s| {
                s.bg(rgb(SELECTED)).font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |s| s.hover(|s| s.bg(rgb(HOVER))))
            .when(depth > 0, |s| {
                s.child(
                    div()
                        .w(px(10.))
                        .mr(px(-4.))
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(rgb(DIM))
                        .child(if entry["last"] == true { "└" } else { "├" }),
                )
            })
            .child(mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(string(entry, "title").to_owned()),
            );
        let row = if terminal {
            let cwd = string(entry, "cwd").to_owned();
            row.on_click(cx.listener(move |this, _, w, c| this.open_pty(&key, &cwd, w, c)))
        } else {
            row.on_click(cx.listener(move |this, _, w, c| this.open(&key, false, w, c)))
        };
        div()
            .w_full()
            .px(px(7.))
            .pb(px(2.))
            .child(row)
            .into_any_element()
    }
}
