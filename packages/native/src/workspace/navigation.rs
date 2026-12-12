use super::{BOARD, Context, NavigationDirection, Window, Workspace};
use std::collections::VecDeque;

#[derive(Clone, Debug, PartialEq)]
enum Visit {
    Tab(String),
    Projects(&'static str, Option<String>, bool),
    Panel(&'static str),
}

#[derive(Default)]
pub(super) struct Trail {
    entries: VecDeque<Visit>,
    cursor: usize,
}

impl Trail {
    fn visit(&mut self, destination: Visit) {
        if self.entries.get(self.cursor) == Some(&destination) {
            return;
        }
        self.entries.truncate(self.cursor + 1);
        if self.entries.len() == 128 {
            self.entries.pop_front();
        }
        self.cursor = self.entries.len();
        self.entries.push_back(destination);
    }

    pub(super) fn replace_draft(&mut self, draft: &str, agent: &str) {
        for visit in &mut self.entries {
            if let Visit::Tab(id) = visit
                && id == draft
            {
                agent.clone_into(id);
            }
        }
    }

    fn step(
        &mut self,
        direction: NavigationDirection,
        open: impl Fn(&str) -> bool,
    ) -> Option<Visit> {
        let delta = if direction == NavigationDirection::Back {
            -1
        } else {
            1
        };
        let mut index = self.cursor;
        loop {
            index = index.checked_add_signed(delta)?;
            let visit = self.entries.get(index)?;
            if self.entries.get(self.cursor) == Some(visit) {
                continue;
            }
            let available = match visit {
                Visit::Tab(id) => open(id),
                Visit::Projects(..) => open(BOARD),
                Visit::Panel(_) => true,
            };
            if available {
                self.cursor = index;
                return Some(visit.clone());
            }
        }
    }
}

impl Workspace {
    pub(super) fn record_visit(&mut self, cx: &gpui::App) {
        if let Some(panel @ ("history" | "schedules")) = self.sidebar_panel {
            self.trail.visit(Visit::Panel(panel));
        } else if let Some(id) = self.nav.active() {
            if id == BOARD {
                let (page, repo, needs) = self.plugins.read(cx).location();
                if !matches!(self.trail.entries.get(self.trail.cursor),
                    Some(Visit::Projects(p,r,n)) if *p == page && r.as_deref() == repo && *n == needs)
                {
                    self.trail
                        .visit(Visit::Projects(page, repo.map(str::to_owned), needs));
                }
            } else {
                self.trail.visit(Visit::Tab(id.to_owned()));
            }
        }
    }

    pub(super) fn mouse_navigation(
        &mut self,
        &direction: &NavigationDirection,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let back = direction == NavigationDirection::Back;
        if let Some(viewer) = self.viewer.clone() {
            if back {
                // Closing the viewer updates its containing workspace.
                w.defer(cx, move |w, c| viewer.update(c, |v, c| v.close(w, c)));
            }
        } else if self.meters_open {
            if back {
                self.meters_open = false;
                cx.notify();
            }
        } else if self.track_panel.is_some()
            || self.confirm_archive.is_some()
            || self.path_for_terminal.is_some()
            || self
                .sidebar_panel
                .is_some_and(|p| !matches!(p, "history" | "schedules"))
        {
            if back {
                self.dismiss(w, cx);
            }
        } else if self.sidebar_panel == Some("schedules") && self.schedules.read(cx).has_dialog() {
            if back {
                self.schedules.update(cx, |s, c| s.dismiss(c));
            }
        } else if let Some(prompt) = self.slice_prompt.as_ref().filter(|_| self.board_visible) {
            if back {
                prompt.update(cx, |p, c| p.dismiss(c));
            }
        } else if let Some(view) = self
            .active_conversation()
            .filter(|v| v.composer.read(cx).picker_open())
        {
            if back {
                view.composer.update(cx, |v, c| v.close_picker(w, c));
            }
        } else if self.board_chat.is_some() {
            if back {
                self.close_board_chat(w, cx);
            }
        } else if self.nav.active() == Some(BOARD)
            && self.board_visible
            && self.plugins.read(cx).has_dialog()
        {
            if back {
                self.plugins.update(cx, |p, c| {
                    p.clear_dialog();
                    c.notify();
                });
            }
        } else {
            self.record_visit(cx);
            match self.trail.step(direction, |id| self.tabs.contains_key(id)) {
                Some(Visit::Tab(id)) => self.open(&id, false, w, cx),
                Some(Visit::Projects(page, repo, needs)) => {
                    self.show_board(page, repo, needs, w, cx)
                }
                Some(Visit::Panel(panel)) => self.sidebar_action(panel, w, cx),
                None => {}
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Navigation {
    pub tabs: Vec<String>,
    pub visible: Vec<String>,
    pub pane: usize,
}

impl Navigation {
    pub fn active(&self) -> Option<&str> {
        self.visible.get(self.pane).map(String::as_str)
    }

    pub fn select(&mut self, id: &str) {
        if let Some(pane) = self.visible.iter().position(|other| other == id) {
            self.pane = pane;
            return;
        }
        if !self.tabs.iter().any(|tab| tab == id) {
            self.tabs.push(id.to_owned());
        }
        if self.visible.is_empty() {
            self.visible.push(id.to_owned());
        } else {
            self.visible[self.pane] = id.to_owned();
        }
    }

    pub fn close(&mut self, id: &str) {
        let Some(index) = self.tabs.iter().position(|tab| tab == id) else {
            return;
        };
        self.tabs.remove(index);
        if let Some(pane) = self.visible.iter().position(|tab| tab == id) {
            let replacement = self.tabs[index..]
                .iter()
                .chain(self.tabs[..index].iter().rev())
                .find(|tab| !self.visible.contains(tab));
            if let Some(other) = replacement {
                self.visible[pane] = other.clone();
            } else {
                self.visible.remove(pane);
                self.pane = 0;
            }
        }
    }

    pub fn split(&mut self, id: &str) {
        if self.visible.len() == 1 && self.active() != Some(id) {
            self.visible.push(id.to_owned());
        }
        self.select(id);
        if !self.tabs.iter().any(|tab| tab == id) {
            self.tabs.push(id.to_owned());
        }
    }

    pub fn unsplit(&mut self) {
        if self.visible.len() == 2 {
            self.visible.remove(1 - self.pane);
            self.pane = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NavigationDirection::{Back, Forward};

    #[test]
    fn project_visits_follow_click_order_and_branch_after_back() {
        let mut trail = Trail::default();
        let all = Visit::Projects("board", None, false);
        let needs = Visit::Projects("board", None, true);
        let repo = Visit::Projects("board", Some("game".into()), true);
        for page in [&all, &needs, &repo, &repo] {
            trail.visit(page.clone());
        }
        assert_eq!(trail.step(Back, |_| true), Some(needs.clone()));
        trail.visit(needs.clone());
        assert_eq!(trail.step(Forward, |_| true), Some(repo));
        assert_eq!(trail.step(Back, |_| true), Some(needs.clone()));
        trail.visit(Visit::Panel("history"));
        assert_eq!(trail.step(Forward, |_| true), None);
        assert_eq!(trail.step(Back, |_| true), Some(needs));
        assert_eq!(trail.step(Back, |_| true), Some(all));
        assert_eq!(trail.step(Back, |_| true), None);
    }

    #[test]
    fn skips_closed_tabs_and_follows_a_draft_into_its_chat() {
        let mut trail = Trail::default();
        for tab in ["draft", "terminal", "other"] {
            trail.visit(Visit::Tab(tab.into()));
        }
        trail.replace_draft("draft", "chat");
        assert_eq!(
            trail.step(Back, |id| id == "chat"),
            Some(Visit::Tab("chat".into()))
        );
        assert_eq!(
            trail.step(Forward, |id| id == "other"),
            Some(Visit::Tab("other".into()))
        );
    }

    #[test]
    fn closing_a_split_never_duplicates_the_remaining_view() {
        let mut nav = Navigation::default();
        nav.select("one");
        nav.select("two");
        nav.split("three");
        nav.select("two");
        nav.close("two");
        assert_eq!(nav.visible, ["one", "three"]);
        nav.select("three");
        nav.close("one");
        assert_eq!(nav.active(), Some("three"));
        nav.close("three");
        assert_eq!(nav.active(), None);
    }
    #[test]
    fn collapsing_keeps_the_focused_tab_and_preserves_other_tabs() {
        let mut nav = Navigation::default();
        nav.select("first");
        nav.split("second");
        nav.unsplit();
        assert_eq!(nav.active(), Some("second"));
        nav.select("first");
        assert_eq!(nav.tabs, ["first", "second"]);
    }
}
