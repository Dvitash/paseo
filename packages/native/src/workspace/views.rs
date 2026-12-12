use super::*;
use gpui_component::tooltip::Tooltip;

fn tool(id: &'static str, glyph: &'static str, label: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .size(px(26.))
        .flex_none()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .text_color(rgb(SOFT))
        .hover(|s| s.bg(rgb(SELECTED)).text_color(rgb(FG)))
        .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
        .child(icon(glyph, 14.))
}

fn pill(id: &'static str, glyph: &'static str, title: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .gap(px(8.))
        .h(px(32.))
        .px(px(12.))
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .border_color(rgb(BORDER))
        .text_color(rgb(SOFT))
        .hover(|s| s.bg(rgb(SELECTED)).text_color(rgb(FG)))
        .child(icon(glyph, 14.))
        .child(title)
}

fn card(glyph: &'static str, title: &'static str, detail: &'static str) -> Stateful<Div> {
    v_flex()
        .id(title)
        .w(px(220.))
        .h(px(if glyph == "plug" { 132. } else { 140. }))
        .gap(px(4.))
        .p(px(16.))
        .rounded(px(12.))
        .cursor_pointer()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(LINE))
        .hover(|s| s.bg(rgb(SELECTED)))
        .line_height(px(18.))
        .child(
            icon(glyph, 20.)
                .mb(px(8.))
                .text_color(rgb(if glyph == "folder-open" { GREEN } else { SOFT })),
        )
        .child(title)
        .child(div().text_color(rgb(SOFT)).child(detail))
}

impl Workspace {
    pub(super) fn title(&self, id: &str) -> String {
        if id == BOARD {
            return "Projects".into();
        }
        if let Some(a) = self.agents.get(id) {
            for key in ["workspaceTitle", "title"] {
                let title = string(a, key).trim();
                if !title.is_empty() {
                    return title.into();
                }
            }
        }
        match self.tabs.get(id).map(|t| &t.page) {
            Some(Page::Terminal(_)) => "Terminal".into(),
            Some(Page::Conversation(v)) if v.chat.is_none() => "New chat".into(),
            _ => "Chat".into(),
        }
    }

    fn titlebar(&self, cx: &Context<Self>) -> Div {
        let active = self.nav.active();
        let page = match self.sidebar_panel {
            Some("history") => Some("History"),
            Some("schedules") => Some("Schedules"),
            _ => None,
        };
        let plain = page.is_none() && (active.is_none() || active == self.new_workspace.as_deref());
        let bar = h_flex()
            .flex_none()
            .w_full()
            .h(px(36.))
            .px(px(4.))
            .gap(px(8.))
            .child(
                tool("sidebar", "panel-left", "Toggle sidebar   Ctrl Shift B")
                    .on_click(cx.listener(|s, _, _, c| s.toggle_sidebar(c))),
            );
        if plain {
            return bar;
        }
        let mut bar = bar.border_b_1().border_color(rgb(LINE));
        if let Some(title) = page {
            return bar.child(title);
        }
        let id = active.unwrap();
        let tab = &self.tabs[id];
        bar = bar.child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::LIGHT)
                .child(self.title(id)),
        );
        if !tab.cwd.is_empty() {
            bar = bar.child(
                div()
                    .max_w(px(180.))
                    .truncate()
                    .text_color(rgb(SOFT))
                    .child(folder(&tab.cwd).to_owned()),
            );
        }
        bar.child(
            tool("workspace-menu", "ellipsis", "Workspace actions").on_click(cx.listener(
                |s, _, w, c| {
                    s.menu_target = s.nav.active().unwrap_or_default().to_owned();
                    s.sidebar_action("workspace", w, c);
                    s.menu_pos = point(s.menu_pos.x - px(12.), px(35.));
                },
            )),
        )
        .child(div().flex_1())
        .when(id != BOARD, |bar| {
            bar.child(
                tool("explorer", "panel-right", "Toggle Explorer   Ctrl Shift E")
                    .on_click(cx.listener(|s, _, _, c| s.toggle_explorer(c))),
            )
        })
    }

    fn tab_bar(&self, cx: &Context<Self>) -> Div {
        let workspace = self
            .nav
            .active()
            .and_then(|id| self.agents.get(id))
            .and_then(|a| a["workspaceId"].as_str());
        let tabs = self.nav.tabs.iter().enumerate().map(|(ix, id)| {
            let label = self
                .agents
                .get(id)
                .filter(|a| workspace.is_some() && a["workspaceId"].as_str() == workspace)
                .and_then(|a| a["title"].as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| self.title(id));
            let glyph = match self.tabs[id].page {
                Page::Terminal(_) => "square-terminal",
                Page::Projects => "layout-dashboard",
                _ => "message-circle",
            };
            let select = id.clone();
            let close = id.clone();
            h_flex()
                .id(("tab", ix))
                .h(px(28.))
                .flex_none()
                .max_w(px(160.))
                .gap(px(4.))
                .pl(px(8.))
                .rounded(px(6.))
                .text_color(rgb(SOFT))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(HOVER)))
                .when(self.nav.active() == Some(id), |s| {
                    s.bg(rgb(SELECTED)).text_color(rgb(FG))
                })
                .child(icon(glyph, 14.))
                .child(div().min_w_0().truncate().child(label))
                .child(
                    tool("close", "x", "Close tab   Alt W").on_click(cx.listener(
                        move |s, _, w, c| {
                            c.stop_propagation();
                            s.close(&close, w, c);
                        },
                    )),
                )
                .on_click(cx.listener(move |s, e: &ClickEvent, w, c| {
                    s.open(&select, e.modifiers().shift, w, c)
                }))
        });
        h_flex()
            .px(px(4.))
            .w_full()
            .h(px(36.))
            .flex_none()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                h_flex()
                    .id("tabs")
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .gap(px(4.))
                    .track_scroll(&self.tab_scroll)
                    .children(tabs)
                    .child(tool("add-tab", "plus", "New chat   Ctrl Shift A").on_click(
                        cx.listener(|s, _, w, c| s.create(s.cwd.clone(), false, false, w, c)),
                    )),
            )
            .child(
                tool(
                    "new-terminal",
                    "square-terminal",
                    "New terminal   Ctrl Shift T",
                )
                .on_click(cx.listener(|s, _, w, c| s.create(s.cwd.clone(), true, false, w, c))),
            )
            .child(
                tool("split", "columns-2", "Toggle split   Ctrl \\")
                    .on_click(cx.listener(|s, _, w, c| s.toggle_split(w, c))),
            )
    }

    fn welcome(&self, cx: &Context<Self>) -> Div {
        let links = [
            ("github", "Star", "https://github.com/getpaseo/paseo"),
            ("heart", "Sponsor", "https://github.com/sponsors/boudra"),
            ("discord", "Community", "https://discord.gg/jz8T2uahpH"),
        ];
        let cards = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .w_full()
            .max_w(px(452.))
            .min_h(px(284.))
            .gap(px(12.))
            .child(
                card(
                    "folder-open",
                    "Add a project",
                    "Open a folder on your machine",
                )
                .on_click(cx.listener(|s, _, w, c| s.ask_path(false, w, c))),
            )
            .child(
                card(
                    "inbox",
                    "Import session",
                    "Open a Claude Code, Codex or other session you started in a terminal",
                )
                .on_click(cx.listener(|s, _, w, c| s.sidebar_action("import", w, c))),
            )
            .child(
                card(
                    "plug",
                    "Setup providers",
                    "Configure Claude Code, Codex, and more",
                )
                .on_click(cx.listener(|s, _, w, c| s.sidebar_action("providers", w, c))),
            );
        v_flex()
            .size_full()
            .items_center()
            .child(
                v_flex()
                    .id("home")
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .overflow_y_scroll()
                    .gap(px(80.))
                    .child(icon("butterfly", 52.).text_color(rgb(FG)))
                    .child(cards),
            )
            .child(
                h_flex()
                    .flex_none()
                    .h(px(76.))
                    .pb(px(44.))
                    .gap(px(32.))
                    .children(links.map(|(glyph, title, url)| {
                        h_flex()
                            .id(title)
                            .gap(px(8.))
                            .cursor_pointer()
                            .text_color(rgb(SOFT))
                            .hover(|s| s.text_color(rgb(FG)))
                            .child(icon(glyph, 14.))
                            .child(title)
                            .on_click(move |_, _, c| c.open_url(url))
                    })),
            )
    }

    fn new_workspace_form(&self, view: &Conversation, cx: &Context<Self>) -> Div {
        let name = folder(&self.cwd);
        let project = self
            .project_keys
            .get(&self.cwd)
            .map(String::as_str)
            .unwrap_or(&self.cwd);
        let chooser = |panel: &'static str| {
            h_flex()
                .id(panel)
                .cursor_pointer()
                .gap(px(4.))
                .min_w_0()
                .text_color(rgb(SOFT))
                .hover(|s| s.text_color(rgb(FG)))
                .on_click(cx.listener(move |s, _, w, c| s.sidebar_action(panel, w, c)))
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .pb(px(64.))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(820.))
                    .child(
                        div()
                            .px(px(24.))
                            .text_size(px(20.))
                            .line_height(px(26.))
                            .mb(px(32.))
                            .child("New workspace"),
                    )
                    .child(
                        h_flex()
                            .px(px(24.))
                            .gap(px(24.))
                            .mb(px(24.))
                            .child(
                                chooser("folders")
                                    .child(sidebar::badge(project, name))
                                    .child(div().truncate().child(name.to_owned()))
                                    .child(icon("chevron-down", 12.)),
                            )
                            .child(
                                chooser("hosts")
                                    .child(
                                        div()
                                            .size(px(16.))
                                            .relative()
                                            .child(icon("server", 16.))
                                            .child(
                                                div()
                                                    .absolute()
                                                    .right_0()
                                                    .bottom_0()
                                                    .size(px(6.))
                                                    .rounded_full()
                                                    .bg(rgb(if self.connected {
                                                        0x35c264
                                                    } else {
                                                        SOFT
                                                    })),
                                            ),
                                    )
                                    .child(div().truncate().child(self.hostname.clone()))
                                    .child(icon("chevron-down", 12.)),
                            )
                            .child(div().flex_1())
                            .child(
                                chooser("launch")
                                    .flex_none()
                                    .child(icon("message-circle", 14.))
                                    .child("Chat")
                                    .child(icon("chevron-down", 12.)),
                            ),
                    )
                    .child(view.composer.clone())
                    .child(
                        h_flex().px(px(16.)).child(
                            pill("import-session", "import", "Import session").on_click(
                                cx.listener(|s, _, w, c| s.sidebar_action("import", w, c)),
                            ),
                        ),
                    ),
            )
    }

    fn pane(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let id = &self.nav.visible[index];
        let tab = &self.tabs[id];
        let body = v_flex()
            .id(SharedString::from(id.clone()))
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(BG))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, c| {
                    if s.nav.pane != index {
                        s.nav.pane = index;
                        let tab = &s.tabs[&s.nav.visible[index]];
                        if !tab.cwd.is_empty() {
                            s.cwd.clone_from(&tab.cwd);
                        }
                        s.confirm_archive = None;
                        s.remember();
                        s.sync_explorer(c);
                        c.notify();
                    }
                }),
            );
        match &tab.page {
            Page::Terminal(term) => body.child(term.clone()),
            Page::Projects => body.child(self.plugins.clone()),
            Page::Conversation(view)
                if self.new_workspace.as_ref() == Some(id) && self.nav.visible.len() == 1 =>
            {
                body.child(self.new_workspace_form(view, cx))
            }
            Page::Conversation(view) => {
                let timeline = div().w_full().flex_1().min_h_0();
                let body = if let Some(chat) = &view.chat {
                    body.child(timeline.child(chat.clone()))
                } else {
                    body.child(timeline).child(
                        h_flex()
                            .w_full()
                            .px(px(16.))
                            .pb(px(10.))
                            .justify_center()
                            .child(
                                h_flex().w_full().max_w(px(820.)).child(
                                    pill("import-session", "import", "Import session")
                                        .text_size(px(12.))
                                        .bg(rgb(PANEL))
                                        .on_click(cx.listener(|s, _, w, c| {
                                            s.sidebar_action("import", w, c)
                                        })),
                                ),
                            ),
                    )
                };
                body.child(div().w_full().flex_none().child(view.composer.clone()))
            }
        }
    }

    fn content(&self, cx: &Context<Self>) -> Div {
        let mut area = v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .child(self.titlebar(cx));
        if !self.connected || self.error.is_some() {
            area = area.child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .bg(rgb(PANEL))
                    .text_color(rgb(if self.error.is_some() { 0xe89090 } else { SOFT }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.error.clone().unwrap_or_else(|| self.status.clone())),
                    )
                    .when(self.error.is_some(), |s| {
                        s.child(tool("clear-error", "x", "Dismiss").on_click(cx.listener(
                            |s, _, _, c| {
                                s.error = None;
                                c.notify();
                            },
                        )))
                    }),
            );
        }
        if let Some(terminal) = self.path_for_terminal {
            area = area.child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .bg(rgb(SIDE))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.path)))
                    .child(
                        pill(
                            "go",
                            "arrow-right",
                            if terminal {
                                "Terminal"
                            } else {
                                "New workspace"
                            },
                        )
                        .on_click(cx.listener(|s, _, w, c| s.accept_path(w, c))),
                    )
                    .child(
                        tool("cancel-path", "x", "Cancel")
                            .on_click(cx.listener(|s, _, w, c| s.dismiss(w, c))),
                    ),
            );
        }
        if let Some(id) = self.confirm_archive.clone() {
            area = area.child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .bg(rgb(SIDE))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("Archive {}?", self.title(&id))),
                    )
                    .child(
                        pill("archive-yes", "archive", "Archive").on_click(cx.listener(
                            move |s, _, _, c| {
                                s.sender.send(json!({"type":"archive","id":id}));
                                s.confirm_archive = None;
                                c.notify();
                            },
                        )),
                    )
                    .child(
                        pill("archive-no", "x", "Cancel")
                            .on_click(cx.listener(|s, _, w, c| s.dismiss(w, c))),
                    ),
            );
        }
        if self.sidebar_panel == Some("history") {
            return area.child(self.history(cx));
        }
        if self.sidebar_panel == Some("schedules") {
            return area.child(self.schedules.clone());
        }
        let active = self.nav.active();
        let workspace = active
            .and_then(|id| self.agents.get(id))
            .and_then(|a| a["workspaceId"].as_str());
        let needs_tabs = self.nav.visible.len() > 1
            || self.nav.tabs.iter().any(|id| {
                let Some(agent) = self.agents.get(id) else {
                    return true;
                };
                workspace.is_some()
                    && Some(id.as_str()) != active
                    && agent["workspaceId"].as_str() == workspace
            });
        if self.nav.tabs.len() > 1 && active != self.new_workspace.as_deref() && needs_tabs {
            area = area.child(self.tab_bar(cx));
        }
        let body = match self.nav.visible.len() {
            0 => self.welcome(cx).into_any_element(),
            1 => self.pane(0, cx).into_any_element(),
            _ => h_resizable("panes")
                .child(resizable_panel().child(self.pane(0, cx)))
                .child(resizable_panel().child(self.pane(1, cx)))
                .into_any_element(),
        };
        area.child(v_flex().flex_1().min_h_0().w_full().child(body))
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width;
        let right = self.explorer_open
            && self
                .nav
                .active()
                .is_some_and(|id| id != BOARD && Some(id) != self.new_workspace.as_deref())
            && !matches!(self.sidebar_panel, Some("history" | "schedules"));
        let left = !self.sidebar_hidden && (!right || width >= px(970.));
        let mut area = h_flex().size_full();
        let content = self.content(cx);
        if left || right {
            let projects = self.projects_enabled();
            let mut layout = h_resizable((
                "layout",
                usize::from(projects) * 4 + usize::from(left) * 2 + usize::from(right),
            ));
            if left {
                layout = layout.child(
                    resizable_panel()
                        .size(px(if projects { 392. } else { 320. }))
                        .size_range(px(if projects { 260. } else { 180. })..px(500.))
                        .child(self.sidebar(cx)),
                );
            }
            layout = layout.child(
                resizable_panel()
                    .size_range(px(320.)..px(10000.))
                    .child(content),
            );
            if right {
                layout = layout.child(
                    resizable_panel()
                        .size(px(320.))
                        .size_range(px(220.)..px(650.))
                        .child(self.explorer.clone()),
                );
            }
            area = area.child(layout);
        } else {
            area = area.child(content);
        }
        div()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(FG))
            .text_size(px(14.))
            .line_height(px(20.))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, w, c| {
                if event.keystroke.key == "escape"
                    && (s.sidebar_panel.is_some()
                        || s.path_for_terminal.is_some()
                        || s.confirm_archive.is_some())
                {
                    s.dismiss(w, c);
                    c.stop_propagation();
                }
            }))
            .on_action(
                cx.listener(|s, _: &NewWorkspace, w, c| s.sidebar_action("new-workspace", w, c)),
            )
            .on_action(cx.listener(|s, _: &Settings, w, c| s.sidebar_action("settings", w, c)))
            .on_action(cx.listener(|s, _: &History, w, c| s.sidebar_action("history", w, c)))
            .on_action(cx.listener(|s, _: &ToggleExplorer, _, c| s.toggle_explorer(c)))
            .on_action(cx.listener(|s, _: &FocusComposer, w, c| {
                s.dismiss(w, c);
                if let Some(view) = s.active_conversation() {
                    view.composer.update(c, |v, c| v.focus(w, c));
                }
            }))
            .on_action(
                cx.listener(|s, _: &NewChat, w, c| s.create(s.cwd.clone(), false, false, w, c)),
            )
            .on_action(
                cx.listener(|s, _: &NewTerminal, w, c| s.create(s.cwd.clone(), true, false, w, c)),
            )
            .on_action(cx.listener(|s, _: &CloseTab, w, c| {
                if let Some(id) = s.nav.active().map(str::to_owned) {
                    s.close(&id, w, c)
                }
            }))
            .on_action(cx.listener(|s, _: &Split, w, c| s.toggle_split(w, c)))
            .on_action(cx.listener(|s, _: &ToggleSidebar, _, c| s.toggle_sidebar(c)))
            .on_action(cx.listener(|s, _: &Search, w, c| s.sidebar_action("search", w, c)))
            .on_action(cx.listener(|s, _: &Next, w, c| s.cycle(1, w, c)))
            .on_action(cx.listener(|s, _: &Previous, w, c| s.cycle(-1, w, c)))
            .on_action(
                cx.listener(|s, _: &OpenProjects, w, c| s.show_board("board", None, false, w, c)),
            )
            .on_action(cx.listener(|s, _: &NextEntry, w, c| s.step_entry(1, w, c)))
            .on_action(cx.listener(|s, _: &PreviousEntry, w, c| s.step_entry(-1, w, c)))
            .on_action(|_: &Quit, _, cx| cx.quit())
            .child(area)
            .when_some(
                self.sidebar_panel
                    .filter(|p| !matches!(*p, "history" | "schedules")),
                |s, p| s.child(self.overlay(p, cx)),
            )
    }
}
