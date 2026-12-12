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
