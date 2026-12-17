use super::*;

use crate::style::{DANGER, WARNING};
use gpui_component::tooltip::Tooltip;

/// Card counts the board publishes per project (`counts`), most urgent first. They count
/// cards, never agents, so hidden slice agents stay out of the sidebar.
const BUCKETS: [(&str, &str); 4] = [
    ("asks", "ask you"),
    ("blocked", "blocked"),
    ("ready", "ready"),
    ("working", "working"),
];

fn bucket_color(key: &str) -> u32 {
    match key {
        "asks" => WARNING(),
        "blocked" => DANGER(),
        "ready" => SUCCESS(),
        _ => GOLD(),
    }
}

fn bucket(p: &Value, key: &str) -> u64 {
    p["counts"][key].as_u64().unwrap_or_default()
}

/// Whether a project row shows under the sidebar's count filter.
fn listed(p: &Value, filter: Option<&str>) -> bool {
    filter.is_none_or(|key| bucket(p, key) > 0)
}

/// Per-bucket sums over the rows the sidebar lists, in `BUCKETS` order.
fn totals(projects: &[Value]) -> [u64; 4] {
    BUCKETS.map(|(key, _)| projects.iter().map(|p| bucket(p, key)).sum())
}

/// "3 working · 1 asks you": the buckets a project has, for its tooltip.
fn breakdown(p: &Value) -> String {
    BUCKETS
        .iter()
        .filter_map(|&(key, label)| {
            let n = bucket(p, key);
            (n > 0).then(|| format!("{n} {}", if key == "asks" { "asks you" } else { label }))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

impl Workspace {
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
        if !self.board_allowed {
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
        // Rows the count filter hides are skipped; terminals and chats always show.
        let filter = self.project_filter;
        let shown = |ix: usize| projects.get(ix).is_none_or(|p| listed(p, filter));
        if !(0..total).any(shown) {
            return;
        }
        let mut next = current.map_or(if step > 0 { 0 } else { total - 1 }, |ix| {
            (ix as isize + step).rem_euclid(total as isize) as usize
        });
        while !shown(next) {
            next = (next as isize + step.signum()).rem_euclid(total as isize) as usize;
        }
        self.go_entry(next, w, c);
    }

    pub(super) fn jump_entry(&mut self, index: usize, w: &mut Window, c: &mut Context<Self>) {
        let total = self.project_strip["projects"]
            .as_array()
            .map_or(0, Vec::len)
            + self.adhoc.as_array().map_or(0, Vec::len);
        if !self.board_allowed || index >= total {
            c.propagate();
            return;
        }
        // Alt+N keeps each project's number; jumping to one the filter hides shows them all.
        if self.project_strip["projects"]
            .get(index)
            .is_some_and(|p| !listed(p, self.project_filter))
        {
            self.project_filter = None;
        }
        self.go_entry(index, w, c);
    }

    /// Small keycap shown on sidebar rows while Alt is held.
    pub(super) fn entry_hint(&self, ix: usize) -> Option<Div> {
        (self.alt_held && self.board_allowed && ix < 9).then(|| {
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
            let filter = self.project_filter;
            self.project_scroll.scroll_to_item(
                projects[..next]
                    .iter()
                    .filter(|p| listed(p, filter))
                    .count(),
            );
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
        let filter = self.project_filter;
        let rows: Vec<(usize, &Value)> = projects
            .iter()
            .enumerate()
            .filter(|(_, p)| listed(p, filter))
            .collect();
        let header = h_flex()
            .flex_none()
            .h(px(40.))
            .pl(space_px(20.))
            .pr(space_px(12.))
            .gap(space_px(7.))
            .text_size(text_px(13.))
            .text_color(rgb(DIM()))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Projects"))
            .when(!projects.is_empty(), |s| {
                s.child(if filter.is_some() {
                    format!("{}/{}", rows.len(), projects.len())
                } else {
                    projects.len().to_string()
                })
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
        // One chip per non-empty bucket; a chip filters the rows below in place.
        let chips = BUCKETS
            .iter()
            .zip(totals(projects))
            .enumerate()
            .filter(|&(_, (&(key, _), n))| n > 0 || filter == Some(key))
            .map(|(i, (&(key, label), n))| {
                let active = filter == Some(key);
                h_flex()
                    .id(("project-filter", i))
                    .flex_none()
                    .h(px(23.))
                    .px(space_px(8.))
                    .gap(space_px(4.))
                    .rounded_full()
                    .bg(rgb(FIELD()))
                    .cursor_pointer()
                    .text_size(text_px(11.5))
                    .hover(|s| s.bg(rgb(SELECTED())))
                    .when(active, |s| {
                        s.bg(rgb(SELECTED()))
                            .text_color(rgb(FG()))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(div().size(px(6.)).rounded_full().bg(rgb(bucket_color(key))))
                    .child(format!("{n} {label}"))
                    .tooltip(move |w, c| {
                        Tooltip::new(if active {
                            "Show all projects".to_owned()
                        } else {
                            format!("Show projects with cards that {label}")
                        })
                        .build(w, c)
                    })
                    .on_click(cx.listener(move |s, _, _, c| {
                        s.project_filter = (s.project_filter != Some(key)).then_some(key);
                        s.project_scroll.set_offset(Point::default());
                        c.notify();
                    }))
            })
            .collect::<Vec<_>>();
        let filters = (!chips.is_empty()).then(|| {
            h_flex()
                .flex_none()
                .flex_wrap()
                .px(space_px(9.))
                .pb(space_px(5.))
                .gap(space_px(4.))
                .children(chips)
        });
        let list = v_flex()
            .id("project-strip")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.project_scroll)
            .px(space_px(10.))
            .gap(space_px(2.))
            .when(projects.is_empty(), |s| {
                let message = div()
                    .px(space_px(11.))
                    .py(space_px(6.))
                    .text_size(text_px(13.));
                if !self.connected {
                    return s.child(message.child("Waiting for the daemon"));
                }
                if !self.board_allowed {
                    let key = self.plugins.read(cx).project_grant_key();
                    let label = if key.is_some() {
                        "Allow Projects on this device"
                    } else {
                        "Check plugin access"
                    };
                    return s.child(
                        message
                            .id("project-access")
                            .cursor_pointer()
                            .text_color(rgb(ACCENT()))
                            .hover(|s| s.bg(rgb(HOVER())))
                            .child(label)
                            .on_click(cx.listener(move |s, _, w, c| {
                                if let Some(key) = &key {
                                    s.sender.send(json!({
                                        "type": "plugin.allow", "key": key, "allow": true
                                    }));
                                } else {
                                    s.show_board("access", None, false, w, c);
                                }
                            })),
                    );
                }
                s.child(message.child(if self.project_strip.is_null() {
                    "Loading…"
                } else {
                    "No active projects"
                }))
            })
            .when_some(
                filter.filter(|_| rows.is_empty() && !projects.is_empty()),
                |s, key| {
                    let label = BUCKETS.iter().find(|(k, _)| *k == key).map_or(key, |b| b.1);
                    s.child(
                        h_flex()
                            .id("project-filter-empty")
                            .px(space_px(11.))
                            .py(space_px(6.))
                            .gap(space_px(6.))
                            .text_size(text_px(13.))
                            .cursor_pointer()
                            .child(format!("No projects {label}"))
                            .child(div().text_color(rgb(FG())).child("Show all"))
                            .on_click(cx.listener(|s, _, _, c| {
                                s.project_filter = None;
                                c.notify();
                            })),
                    )
                },
            );
        v_flex()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(header)
            .children(filters)
            .child(list.children(rows.into_iter().map(|(i, p)| self.project_row(i, p, cx))))
    }

    /// Dot-and-number counts for one row; "asks you" draws as a filled pill, the strongest signal.
    fn row_counts(&self, ix: usize, p: &Value) -> Stateful<Div> {
        let hint = breakdown(p);
        h_flex()
            .id(("project-counts", ix))
            .flex_none()
            .gap(space_px(6.))
            .text_size(text_px(11.5))
            .text_color(rgb(SOFT()))
            .children(BUCKETS.iter().filter_map(|&(key, _)| {
                let n = bucket(p, key);
                (n > 0).then(|| {
                    if key == "asks" {
                        h_flex()
                            .h(px(16.))
                            .min_w(px(16.))
                            .justify_center()
                            .px(space_px(4.))
                            .rounded_full()
                            .bg(rgb(bucket_color(key)))
                            .text_color(rgb(BG()))
                            .font_weight(FontWeight::BOLD)
                            .line_height(text_px(16.))
                            .child(format!("?{n}"))
                    } else {
                        h_flex()
                            .gap(space_px(3.))
                            .child(div().size(px(6.)).rounded_full().bg(rgb(bucket_color(key))))
                            .child(n.to_string())
                    }
                })
            }))
            .when(!hint.is_empty(), |s| {
                s.tooltip(move |w, c| Tooltip::new(hint.clone()).build(w, c))
            })
    }

    fn project_row(&self, ix: usize, p: &Value, cx: &Context<Self>) -> Stateful<Div> {
        let repo = string(p, "repo").to_owned();
        let active = self.active_project() == Some(repo.as_str());
        let status = string(p, "status");
        let attention = p["attention"].as_u64().unwrap_or_default();
        let open = p["open"].as_u64().unwrap_or_default();
        let counted = p["counts"].is_object();
        let unread = self
            .agents
            .get(string(p, "hub"))
            .is_some_and(|a| a["attention"] == true && a["attentionReason"] == "finished");
        let color = match status {
            "stalled" => DANGER(),
            "needs" => DANGER(),
            "working" => GOLD(),
            _ if unread => SUCCESS(),
            _ => SOFT(),
        };
        let mut row = h_flex()
            .id(("sidebar-project", ix))
            .flex_none()
            .h(px(34.))
            .px(space_px(11.))
            .gap(space_px(11.))
            .rounded(radius_px(11.))
            .text_color(rgb(FG()))
            .text_size(text_px(14.))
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
        // Boards that publish counts show them; older ones keep the needs pill and open count.
        .when(self.show_badges && counted, |s| {
            s.child(self.row_counts(ix, p))
        })
        .when(self.show_badges && !counted && attention > 0, |s| {
            s.child(
                h_flex()
                    .h(px(16.))
                    .min_w(px(16.))
                    .justify_center()
                    .px(space_px(4.))
                    .rounded_full()
                    .bg(rgb(color))
                    .text_color(rgb(BG()))
                    .font_weight(FontWeight::BOLD)
                    .text_size(text_px(11.))
                    .line_height(text_px(16.))
                    .child(attention.to_string()),
            )
        })
        .when(
            self.show_badges && !counted && attention == 0 && open > 0,
            |s| {
                s.child(
                    div()
                        .text_size(text_px(12.))
                        .text_color(rgb(SOFT()))
                        .child(open.to_string()),
                )
            },
        )
        .on_click(
            cx.listener(move |s, _, w, c| s.show_board("board", Some(repo.clone()), false, w, c)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `super::*` carries gpui's `test` macro, which would shadow the built-in.
    use core::prelude::v1::test;

    fn project(counts: Value) -> Value {
        json!({"repo": "game", "counts": counts})
    }

    #[test]
    fn filter_lists_only_projects_with_cards_in_that_bucket() {
        let busy = project(json!({"working": 3, "ready": 0, "blocked": 1, "asks": 0}));
        let idle = project(json!({"working": 0, "ready": 0, "blocked": 0, "asks": 0}));
        let legacy = json!({"repo": "old", "attention": 2});
        assert!(listed(&busy, None) && listed(&idle, None) && listed(&legacy, None));
        assert!(listed(&busy, Some("working")) && listed(&busy, Some("blocked")));
        assert!(!listed(&busy, Some("asks")) && !listed(&busy, Some("ready")));
        assert!(!listed(&idle, Some("working")));
        // A board without counts never matches a filter rather than matching all of them.
        assert!(!listed(&legacy, Some("asks")));
    }

    #[test]
    fn totals_and_breakdown_follow_bucket_order() {
        let projects = [
            project(json!({"working": 3, "ready": 1, "blocked": 0, "asks": 1})),
            project(json!({"working": 0, "ready": 1, "blocked": 2, "asks": 0})),
            json!({"repo": "old"}),
        ];
        assert_eq!(totals(&projects), [1, 2, 2, 3]);
        assert_eq!(breakdown(&projects[0]), "1 asks you · 1 ready · 3 working");
        assert_eq!(breakdown(&projects[2]), "");
    }
}
