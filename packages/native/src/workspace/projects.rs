use super::*;

use crate::style::{DANGER, WARNING};

impl Workspace {
    pub(super) fn projects_enabled(&self) -> bool {
        self.board_allowed && self.prefer_projects
    }

    pub(super) fn show_board(
        &mut self,
        page: &'static str,
        repo: Option<String>,
        needs: bool,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        self.plugins
            .update(c, |plugins, c| plugins.show(page, repo, needs, c));
        // Switch the dock before open() computes subscriptions.
        self.bind_project(w, c);
        self.open(BOARD, false, w, c);
    }

    pub(super) fn bind_project(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let repo = self
            .plugins
            .read(cx)
            .focused_repo()
            .filter(|_| self.board_allowed);
        if self.hub.as_ref().map(|hub| hub.repo.as_str()) == repo {
            return false;
        }
        let hub = repo.map(|repo| {
            // Start the chat subscription alongside the project watch.
            let agent = self.project_strip["projects"]
                .as_array()
                .and_then(|projects| projects.iter().find(|p| p["repo"] == repo))
                .and_then(|project| project["hub"].as_str())
                .filter(|id| self.agents.contains_key(*id));
            Hub {
                repo: repo.into(),
                agent: agent.map(str::to_owned),
                error: None,
            }
        });
        if let Some(id) = hub.as_ref().and_then(|hub| hub.agent.as_deref()) {
            self.ensure_tab(id, window, cx);
        }
        // The plugin catalog can arrive after a restored project chat.
        if self.hub.is_some() {
            self.clear_board_chat();
        }
        self.hub = hub;
        self.track_panel = None;
        true
    }

    fn active_project(&self) -> Option<&str> {
        if self.nav.active() == Some(BOARD) {
            self.hub.as_ref().map(|hub| hub.repo.as_str())
        } else {
            None
        }
    }

    pub(super) fn step_entry(&mut self, step: isize, w: &mut Window, c: &mut Context<Self>) {
        if !self.projects_enabled() {
            c.propagate();
            return;
        }
        let projects = self.project_strip["projects"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let rows = self.adhoc.as_array().map(Vec::as_slice).unwrap_or_default();
        let total = projects.len() + rows.len();
        if total == 0 {
            return;
        }
        let current = if let Some(repo) = self.active_project() {
            projects.iter().position(|p| p["repo"] == repo)
        } else {
            rows.iter()
                .position(|row| {
                    let id = string(row, "id");
                    let key = if row["kind"] == "terminal" {
                        self.pty_tabs.get(id).map(String::as_str)
                    } else {
                        Some(id)
                    };
                    key.is_some() && key == self.nav.active()
                })
                .map(|ix| ix + projects.len())
        };
        let next = current.map_or(if step > 0 { 0 } else { total - 1 }, |ix| {
            (ix as isize + step).rem_euclid(total as isize) as usize
        });
        self.go_entry(next, w, c);
    }

    pub(super) fn jump_entry(&mut self, index: usize, w: &mut Window, c: &mut Context<Self>) {
        let total = self.project_strip["projects"]
            .as_array()
            .map_or(0, Vec::len)
            + self.adhoc.as_array().map_or(0, Vec::len);
        if !self.projects_enabled() || index >= total {
            c.propagate();
            return;
        }
        self.go_entry(index, w, c);
    }

    /// Small keycap shown on sidebar rows while Alt is held.
    pub(super) fn entry_hint(&self, ix: usize) -> Option<Div> {
        (self.alt_held && self.projects_enabled() && ix < 9).then(|| {
            div()
                .flex_none()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius_px(4.))
                .border_1()
                .border_color(rgb(BORDER()))
                .bg(rgb(PANEL()))
                .text_size(text_px(11.))
                .text_color(rgb(FG()))
                .child((ix + 1).to_string())
        })
    }

    fn go_entry(&mut self, next: usize, w: &mut Window, c: &mut Context<Self>) {
        let projects = self.project_strip["projects"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let rows = self.adhoc.as_array().map(Vec::as_slice).unwrap_or_default();
        if next < projects.len() {
            self.project_scroll.scroll_to_item(next);
            self.show_board(
                "board",
                Some(string(&projects[next], "repo").into()),
                false,
                w,
                c,
            );
        } else {
            let ix = next - projects.len();
            self.adhoc_scroll.scroll_to_item(ix, ScrollStrategy::Center);
            let entry = &rows[ix];
            let id = string(entry, "id").to_owned();
            if entry["kind"] == "terminal" {
                let cwd = string(entry, "cwd").to_owned();
                self.open_pty(&id, &cwd, w, c);
            } else {
                self.open(&id, false, w, c);
            }
        }
    }

    pub(super) fn projects(&self, cx: &Context<Self>) -> Div {
        let projects = self.project_strip["projects"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let needs = self.project_strip["needs"].as_u64().unwrap_or_default();
        let header = h_flex()
            .flex_none()
            .h(px(36.))
            .px(space_px(11.))
            .gap(space_px(7.))
            .text_size(text_px(12.5))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("PROJECTS"))
            .when(!projects.is_empty(), |s| {
                s.child(projects.len().to_string())
            })
            .child(div().flex_1())
            .child(
                div()
                    .id("project-needs")
                    .cursor_pointer()
                    .rounded(radius_px(5.))
                    .px(space_px(6.))
                    .py(space_px(2.))
                    .hover(|s| s.bg(rgb(HOVER())))
                    .when(needs > 0, |s| {
                        s.font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(WARNING()))
                    })
                    .child(if needs > 0 {
                        format!("Needs · {needs}")
                    } else {
                        "All".into()
                    })
                    .on_click(
                        cx.listener(move |s, _, w, c| s.show_board("board", None, needs > 0, w, c)),
                    ),
            );
        let list = v_flex()
            .id("project-strip")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.project_scroll)
            .px(space_px(7.))
            .gap(space_px(2.))
            .when(projects.is_empty(), |s| {
                s.child(
                    div()
                        .px(space_px(11.))
                        .py(space_px(6.))
                        .text_size(text_px(13.))
                        .child(if self.project_strip.is_null() {
                            "Loading…"
                        } else {
                            "No active projects"
                        }),
                )
            });
        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(header)
            .child(
                list.children(
                    projects
                        .iter()
                        .enumerate()
                        .map(|(i, p)| self.project_row(i, p, cx)),
                ),
            )
    }

    fn project_row(&self, ix: usize, p: &Value, cx: &Context<Self>) -> Stateful<Div> {
        let repo = string(p, "repo").to_owned();
        let active = self.active_project() == Some(repo.as_str());
        let status = string(p, "status");
        let attention = p["attention"].as_u64().unwrap_or_default();
        let open = p["open"].as_u64().unwrap_or_default();
        let unread = self
            .agents
            .get(string(p, "hub"))
            .is_some_and(|a| a["attention"] == true && a["attentionReason"] == "finished");
        let color = match status {
            "stalled" => DANGER(),
            "needs" => DANGER(),
            "working" => 0xf2c94c,
            _ if unread => 0x6cb17b,
            _ => SOFT(),
        };
        let mut row = h_flex()
            .id(("sidebar-project", ix))
            .flex_none()
            .h(px(32.))
            .px(space_px(11.))
            .gap(space_px(9.))
            .rounded(radius_px(6.))
            .text_color(rgb(FG()))
            .text_size(text_px(15.))
            .cursor_pointer()
            .when(!active, |s| s.hover(|s| s.bg(rgb(HOVER()))))
            .when(active, |s| {
                s.bg(rgb(SELECTED())).font_weight(FontWeight::SEMIBOLD)
            });
        if self.show_status {
            let slot = h_flex().flex_none().w(px(14.)).justify_center();
            row = row.child(if status == "working" {
                slot.child(spinner("working", 12., color))
            } else {
                slot.child(
                    div()
                        .size(px(8.))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(color))
                        .when(status != "idle" || unread, |s| s.bg(rgb(color))),
                )
            });
        }
        row.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(string(p, "name").to_owned()),
        )
        .children(self.entry_hint(ix))
        .when(self.show_badges && attention > 0, |s| {
            s.child(
                h_flex()
                    .h(px(16.))
                    .min_w(px(16.))
                    .justify_center()
                    .px(space_px(4.))
                    .rounded_full()
                    .bg(rgb(color))
                    .text_color(rgb(0xffffff))
                    .font_weight(FontWeight::BOLD)
                    .text_size(text_px(11.))
                    .line_height(text_px(16.))
                    .child(attention.to_string()),
            )
        })
        .when(self.show_badges && attention == 0 && open > 0, |s| {
            s.child(
                div()
                    .text_size(text_px(12.))
                    .text_color(rgb(SOFT()))
                    .child(open.to_string()),
            )
        })
        .on_click(
            cx.listener(move |s, _, w, c| s.show_board("board", Some(repo.clone()), false, w, c)),
        )
    }
}
