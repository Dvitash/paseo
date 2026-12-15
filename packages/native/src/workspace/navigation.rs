use super::{BOARD, Context, NavigationDirection, PickerHost, Value, Window, Workspace, string};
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
    /// A click on a desktop alert: raise this window and open the alert's chat, or its card on
    /// the project board (with the card's pick form for a decision).
    pub(super) fn open_alert(
        &mut self,
        event: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.activate_window();
        match string(event, "target") {
            "chat" => {
                let id = string(event, "agent");
                if !id.is_empty() {
                    self.open(id, false, window, cx);
                }
            }
            "card" if self.board_allowed => {
                let repo = string(event, "repo").to_owned();
                let slice = string(event, "slice").to_owned();
                if repo.is_empty() || slice.is_empty() {
                    return;
                }
                let pick = event["pick"] == true;
                self.show_board("board", Some(repo), false, window, cx);
                self.plugins.update(cx, |p, cx| p.reveal(slice, pick, cx));
            }
            _ => {}
        }
    }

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
                prompt.update(cx, |p, c| p.dismiss(w, c));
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

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Navigation {
    pub tabs: Vec<String>,
    pub visible: Vec<String>,
    pub pane: usize,
    // A parent can have several forks. Return to the most recently viewed pair.
    pub forks: Vec<[String; 2]>,
}

impl Navigation {
    pub fn active(&self) -> Option<&str> {
        self.visible.get(self.pane).map(String::as_str)
    }

    fn showing_fork(&self) -> bool {
        self.visible.len() == 2 && self.forks.iter().any(|pair| pair == &self.visible[..])
    }

    fn show_fork(&mut self, pair: [String; 2], pane: usize) {
        self.visible.clear();
        self.visible.extend_from_slice(&pair);
        self.pane = pane;
        self.forks.push(pair);
    }

    pub fn fork(&mut self, parent: &str, child: &str) -> bool {
        if !self.tabs.iter().any(|tab| tab == child) {
            self.tabs.push(child.into());
        }
        let pair = [parent.into(), child.into()];
        if self.active() == Some(parent) || self.active() == Some(child) {
            self.show_fork(pair, 1);
            true
        } else {
            // The user switched tabs while the daemon was copying the session.
            self.forks.push(pair);
            false
        }
    }

    pub fn restore_legacy_fork(&mut self, parent: &str, pane: usize) {
        let pair = [parent.into(), self.visible[pane].clone()];
        if self.pane == pane || self.active() == Some(parent) {
            self.show_fork(pair, usize::from(self.pane == pane));
        } else {
            self.forks.push(pair);
            self.visible.remove(pane);
            self.pane = 0;
        }
    }

    pub fn select(&mut self, id: &str) {
        if let Some(pane) = self.visible.iter().position(|other| other == id) {
            self.pane = pane;
            return;
        }
        if let Some(index) = self.forks.iter().rposition(|[a, b]| a == id || b == id) {
            let pair = self.forks.remove(index);
            let pane = usize::from(pair[1] == id);
            self.show_fork(pair, pane);
            return;
        }
        if self.showing_fork() {
            self.visible.truncate(1);
            self.pane = 0;
        }
        self.select_pane(id, self.pane);
    }

    fn select_pane(&mut self, id: &str, pane: usize) {
        self.pane = pane;
        if !self.tabs.iter().any(|tab| tab == id) {
            self.tabs.push(id.to_owned());
        }
        if pane == self.visible.len() {
            self.visible.push(id.to_owned());
        } else {
            id.clone_into(&mut self.visible[self.pane]);
        }
    }

    pub fn close(&mut self, id: &str) {
        let Some(index) = self.tabs.iter().position(|tab| tab == id) else {
            return;
        };
        self.tabs.remove(index);
        let fork = self.showing_fork();
        self.forks.retain(|[a, b]| a != id && b != id);
        if let Some(pane) = self.visible.iter().position(|tab| tab == id) {
            if fork {
                self.visible.remove(pane);
                self.pane = 0;
                return;
            }
            let replacement = self.tabs[index..]
                .iter()
                .chain(self.tabs[..index].iter().rev())
                .find(|tab| !self.visible.contains(tab));
            if let Some(other) = replacement {
                if self.visible.len() == 1 {
                    self.select(&other.clone());
                } else {
                    self.visible[pane].clone_from(other);
                }
            } else {
                self.visible.remove(pane);
                self.pane = 0;
            }
        }
    }

    pub fn split(&mut self, id: &str) {
        if let Some(pane) = self.visible.iter().position(|tab| tab == id) {
            self.pane = pane;
            return;
        }
        if self.showing_fork() {
            self.visible.remove(1 - self.pane);
            self.pane = 0;
        }
        let pane = if self.visible.len() == 1 {
            1
        } else {
            self.pane
        };
        self.select_pane(id, pane);
    }

    pub fn unsplit(&mut self) {
        if self.visible.len() == 2 {
            self.forks.retain(|pair| pair != &self.visible[..]);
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
    fn fork_follows_only_its_parent_and_child() {
        let mut nav = Navigation::default();
        nav.select("other");
        nav.select("parent");
        nav.fork("parent", "child");
        assert_eq!(nav.visible, ["parent", "child"]);
        assert_eq!(nav.active(), Some("child"));
        nav.select("other");
        assert_eq!(nav.visible, ["other"]);
        nav.select("parent");
        assert_eq!(nav.visible, ["parent", "child"]);
        assert_eq!(nav.active(), Some("parent"));
        nav.select("local:draft");
        assert_eq!(nav.visible, ["local:draft"]);
        nav.select("child");
        assert_eq!(nav.visible, ["parent", "child"]);
        assert_eq!(nav.active(), Some("child"));
        nav.select(BOARD);
        assert_eq!(nav.visible, [BOARD]);
    }

    #[test]
    fn forks_do_not_replace_each_other_or_steal_focus() {
        let mut nav = Navigation::default();
        nav.select("one");
        nav.select("two");
        assert!(!nav.fork("one", "a"));
        assert_eq!(nav.visible, ["two"]);
        nav.fork("two", "b");
        nav.select("one");
        assert_eq!(nav.visible, ["one", "a"]);
        nav.fork("one", "c");
        assert_eq!(nav.visible, ["one", "c"]);
        nav.select("a");
        nav.select("b");
        assert_eq!(nav.visible, ["two", "b"]);
        nav.select("one");
        assert_eq!(nav.visible, ["one", "a"]);
    }

    #[test]
    fn closing_or_collapsing_a_fork_leaves_a_single_chat() {
        for close in ["parent", "child"] {
            let mut nav = Navigation::default();
            nav.select("other");
            nav.select("parent");
            nav.fork("parent", "child");
            nav.close(close);
            let remaining = if close == "parent" { "child" } else { "parent" };
            assert_eq!(nav.visible, [remaining]);
            nav.select("other");
            nav.select(remaining);
            assert_eq!(nav.visible, [remaining]);
            nav.fork(remaining, "next");
            nav.unsplit();
            nav.select(remaining);
            assert_eq!(nav.visible, [remaining]);
            nav.select("next");
            assert_eq!(nav.visible, ["next"]);
        }
    }

    #[test]
    fn restores_a_leaked_split_without_pairing_the_unrelated_chat() {
        let mut nav = Navigation::default();
        nav.select("parent");
        nav.select("other");
        nav.split("child");
        nav.select("other");
        nav.restore_legacy_fork("parent", 1);
        assert_eq!(nav.visible, ["other"]);
        nav.select("child");
        assert_eq!(nav.visible, ["parent", "child"]);
        let mut nav = Navigation::default();
        nav.select("parent");
        nav.split("child");
        nav.select("parent");
        nav.restore_legacy_fork("parent", 1);
        assert_eq!(nav.active(), Some("parent"));
        nav.select("other");
        assert_eq!(nav.visible, ["other"]);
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
