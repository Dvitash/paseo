use super::*;
use gpui_component::tooltip::Tooltip;
use sidebar::Status;
use std::ops::Range;

fn spawn_button(glyph: &'static str, hint: &'static str) -> Stateful<Div> {
    h_flex()
        .id(hint)
        .size(px(26.))
        .flex_none()
        .justify_center()
        .rounded(radius_px(5.))
        .border_1()
        .border_color(rgb(BORDER()))
        .bg(rgb(PANEL()))
        .tooltip(move |w, c| Tooltip::new(hint).build(w, c))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SELECTED())))
        .child(icon(glyph, 15.).text_color(rgb(FG())))
}

struct DragRow {
    id: String,
    title: String,
    glyph: &'static str,
}

/// The card that follows the pointer while a row is dragged.
struct DragPreview {
    title: String,
    glyph: &'static str,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .w(px(260.))
            .h(px(32.))
            .px(space_px(11.))
            .gap(space_px(9.))
            .rounded(radius_px(6.))
            .border_1()
            .border_color(rgb(ACCENT()))
            .bg(rgb(SELECTED()))
            .text_size(text_px(15.))
            .text_color(rgb(FG()))
            .shadow_md()
            .opacity(0.92)
            .child(icon(self.glyph, 16.).text_color(rgb(FG())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.title.clone()),
            )
    }
}

/// Sorts top-level rows by the saved order, keeping an agent's helpers right
/// after it. Rows not in the order are new and stay first in their given order.
pub(super) fn order_rows(rows: &mut Value, order: &[String]) {
    let Some(list) = rows.as_array_mut() else {
        return;
    };
    let mut groups: Vec<Vec<Value>> = Vec::new();
    for row in list.drain(..) {
        match groups.last_mut() {
            Some(group) if row["depth"].as_u64().unwrap_or_default() > 0 => group.push(row),
            _ => groups.push(vec![row]),
        }
    }
    groups.sort_by_key(|g| {
        let id = g[0]["id"].as_str().unwrap_or_default();
        order.iter().position(|o| o == id).map_or(-1, |i| i as i64)
    });
    list.extend(groups.into_iter().flatten());
}

impl Workspace {
    fn move_row(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let mut ids: Vec<String> = self
            .adhoc
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["depth"].as_u64().unwrap_or_default() == 0)
            .map(|r| string(r, "id").to_owned())
            .collect();
        let (Some(a), Some(b)) = (
            ids.iter().position(|i| i == from),
            ids.iter().position(|i| i == to),
        ) else {
            return;
        };
        if a == b {
            return;
        }
        let id = ids.remove(a);
        ids.insert(b, id);
        self.row_order = ids;
        order_rows(&mut self.adhoc, &self.row_order);
        self.remember();
        cx.notify();
    }

    pub(super) fn terminals(&self, cx: &Context<Self>) -> Div {
        let count = self.adhoc.as_array().map_or(0, Vec::len);
        v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .text_color(rgb(SOFT()))
            .child(
                h_flex()
                    .flex_none()
                    .px(space_px(11.))
                    .pt(space_px(9.))
                    .pb(space_px(6.))
                    .text_size(text_px(12.5))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("TERMINALS"))
                    .when(count > 0, |s| {
                        s.child(div().ml(space_px(6.)).child(count.to_string()))
                    })
                    .child(div().flex_1())
                    .child(
                        spawn_button("bot", "New agent in /tmp").on_click(cx.listener(
                            |this, _, w, c| {
                                this.create("/tmp".into(), false, false, w, c);
                            },
                        )),
                    )
                    .child(
                        spawn_button("terminal", "New terminal in /tmp")
                            .ml(space_px(4.))
                            .on_click(cx.listener(|this, _, w, c| {
                                this.create("/tmp".into(), true, false, w, c);
                            })),
                    ),
            )
            .when(count == 0, |s| {
                s.child(
                    div()
                        .px(space_px(16.))
                        .py(space_px(6.))
                        .text_size(text_px(14.))
                        .child(if !self.connected {
                            "Waiting for the daemon"
                        } else if !self.board_allowed {
                            "Projects access required"
                        } else {
                            "No agents or terminals"
                        }),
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
            (true, true) => ACCENT(),
            (true, false) => FG(),
            _ => SOFT(),
        };
        let status = Status::of(entry);
        let mark = h_flex()
            .relative()
            .size(px(16.))
            .justify_center()
            .flex_none()
            .child(icon(glyph, if terminal { 14. } else { 16. }).text_color(rgb(color)))
            .when(self.show_status && status != Status::Idle, |s| {
                s.child(status.corner(if active { SELECTED() } else { SIDE() }))
            });
        let depth = entry["depth"].as_u64().unwrap_or_default();
        let key = id.to_owned();
        let row = h_flex()
            .id(("adhoc", ix))
            .w_full()
            .min_w_0()
            .h(px(32.))
            .overflow_hidden()
            .pl(space_px(11. + 14. * depth.saturating_sub(1) as f32))
            .pr(space_px(10.))
            .gap(space_px(9.))
            .rounded(radius_px(6.))
            .cursor_pointer()
            .text_size(text_px(15.))
            .text_color(rgb(FG()))
            .when(active, |s| {
                s.bg(rgb(SELECTED())).font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |s| s.hover(|s| s.bg(rgb(HOVER()))))
            .when(depth > 0, |s| {
                s.child(
                    div()
                        .w(px(10.))
                        .mr(space_px(-4.))
                        .flex_none()
                        .text_size(text_px(12.))
                        .text_color(rgb(DIM()))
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
            )
            .children(
                self.entry_hint(
                    self.project_strip["projects"]
                        .as_array()
                        .map_or(0, Vec::len)
                        + ix,
                ),
            );
        // Helpers stay under their agent, so only top-level rows move.
        let row = if depth == 0 {
            let target = key.clone();
            let drag = DragRow {
                id: key.clone(),
                title: string(entry, "title").to_owned(),
                glyph,
            };
            row.on_drag(drag, |d, _, _, cx| {
                let (title, glyph) = (d.title.clone(), d.glyph);
                cx.new(|_| DragPreview { title, glyph })
            })
            .drag_over::<DragRow>(|s, _, _, _| {
                s.bg(rgb(HOVER())).border_1().border_color(rgb(ACCENT()))
            })
            .on_drop(
                cx.listener(move |this, from: &DragRow, _, c| this.move_row(&from.id, &target, c)),
            )
        } else {
            row
        };
        let row = if terminal {
            let cwd = string(entry, "cwd").to_owned();
            row.on_click(cx.listener(move |this, _, w, c| this.open_pty(&key, &cwd, w, c)))
        } else {
            row.on_click(cx.listener(move |this, _, w, c| this.open(&key, false, w, c)))
        };
        div()
            .w_full()
            .px(space_px(7.))
            .pb(space_px(2.))
            .child(row)
            .into_any_element()
    }
}
