use super::*;
use std::time::Duration;

fn menu_row(action: &'static str, glyph: &'static str, title: impl IntoElement) -> Stateful<Div> {
    h_flex()
        .id(action)
        .w_full()
        .h(px(28.))
        .px(space_px(8.))
        .gap(space_px(8.))
        .rounded(radius_px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(SELECTED())))
        .child(icon(glyph, 14.).text_color(rgb(SOFT())))
        .child(title)
}

impl Workspace {
    pub(super) fn active_conversation(&self) -> Option<&Conversation> {
        match &self.tabs.get(self.active_chat_id()?)?.page {
            Page::Conversation(view) => Some(view),
            _ => None,
        }
    }

    pub(super) fn clear_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.sidebar_panel.take(), Some("search" | "history")) {
            self.search_results.clear();
            self.search
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.filter(cx);
        }
    }

    pub(super) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.track_panel = None;
        let covered = matches!(self.sidebar_panel, Some("history" | "schedules"));
        self.clear_panel(window, cx);
        if covered {
            self.sync_visible();
        }
        self.confirm_archive = None;
        self.path_for_terminal = None;
        self.focus.focus(window);
        cx.notify();
    }

    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_hidden = !self.sidebar_hidden;
        self.remember();
        cx.notify();
    }

    pub(super) fn sync_explorer(&self, cx: &mut Context<Self>) {
        self.explorer.update(cx, |view, cx| {
            if self.explorer_open && self.nav.active().is_some_and(|id| id != BOARD) {
                view.open(&self.cwd, cx);
            } else {
                view.close(cx)
            }
        });
    }

    pub(super) fn toggle_explorer(&mut self, cx: &mut Context<Self>) {
        self.explorer_open = !self.explorer_open;
        self.sync_explorer(cx);
        self.remember();
        cx.notify();
    }

    pub(super) fn chat_menu(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_target = id.to_owned();
        self.sidebar_action("chat", window, cx);
    }

    pub(super) fn project_menu(&mut self, cwd: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_target = cwd.to_owned();
        self.sidebar_action("project", window, cx);
    }

    pub(super) fn sidebar_action(
        &mut self,
        action: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss(window, cx);
        self.menu_pos = window.mouse_position();
        if matches!(action, "schedules" | "history") {
            self.sender.send(json!({"type":"voice.hide"}));
        }
        match action {
            "new-workspace" => {
                self.create(self.cwd.clone(), false, false, window, cx);
                if self.path_for_terminal.is_none() {
                    self.new_workspace = self.nav.active().map(str::to_owned);
                }
                return;
            }
            "projects" => return self.show_board("board", None, false, window, cx),
            "add-project" => return self.ask_path(false, window, cx),
            "import" => {
                if !self.active_conversation().is_some_and(|v| v.chat.is_none()) {
                    self.create(self.cwd.clone(), false, false, window, cx);
                }
                if let Some(view) = self.active_conversation() {
                    view.composer
                        .update(cx, |v, cx| v.import_session(window, cx));
                }
                return;
            }
            "search" | "history" => {
                self.search_results.clear();
                self.search.update(cx, |input, cx| {
                    input.set_placeholder(
                        if action == "search" {
                            "Search workspaces and actions..."
                        } else {
                            "Search history"
                        },
                        window,
                        cx,
                    );
                    input.focus(window, cx);
                });
            }
            "schedules" => self.schedules.update(cx, |view, cx| {
                view.open(&self.cwd, &self.models, &self.folders, window, cx)
            }),
            "usage" => {
                self.usage = Value::Null;
                self.sender.send(json!({"type":"usage"}));
            }
            _ => {}
        }
        self.sidebar_panel = Some(action);
        if matches!(action, "schedules" | "history") {
            self.clear_board_chat();
            self.record_visit(cx);
            self.sync_visible();
        }
        if matches!(action, "search" | "history") {
            self.filter(cx);
        }
        cx.notify();
    }

    fn run_menu_action(&mut self, action: &'static str, w: &mut Window, c: &mut Context<Self>) {
        let panel = self.sidebar_panel;
        let target = std::mem::take(&mut self.menu_target);
        let cwd = match panel {
            Some("project") => target.clone(),
            Some("chat") => self
                .agents
                .get(&target)
                .map(|a| string(a, "cwd").into())
                .unwrap_or_else(|| self.cwd.clone()),
            _ => self.cwd.clone(),
        };
        self.dismiss(w, c);
        match action {
            "open" => self.open(&target, false, w, c),
            "beside" => self.open(&target, true, w, c),
            "archive" => self.confirm_archive = Some(target),
            "copy" => c.write_to_clipboard(ClipboardItem::new_string(cwd)),
            "terminal" | "draft" => self.create(cwd, action == "terminal", false, w, c),
            "split" => self.toggle_split(w, c),
            "close" => {
                if let Some(id) = self.nav.active().map(str::to_owned) {
                    self.close(&id, w, c)
                }
            }
            "project-list" => {
                self.prefer_projects = !self.prefer_projects;
                self.remember();
            }
            "refresh" => self.sender.send(json!({"type":"refresh"})),
            "badges" | "status" => {
                if action == "badges" {
                    self.show_badges = !self.show_badges;
                } else {
                    self.show_status = !self.show_status;
                }
                self.remember();
            }
            "provider-docs" => c.open_url("https://paseo.sh/docs"),
            _ => self.sidebar_action(action, w, c),
        }
    }

    fn info_rows(&self, panel: &str, mut body: Div) -> Div {
        let mut line = |text: String| {
            body.extend([div()
                .px_2()
                .py_1()
                .text_color(rgb(SOFT()))
                .text_size(text_px(13.))
                .child(text)
                .into_any_element()]);
        };
        match panel {
            "hosts" => line(format!("{} · {}", self.hostname, self.status)),
            "help" => {
                for text in [
                    "Ctrl+N    New workspace",
                    "Ctrl+K    Search",
                    "Ctrl+L    Focus composer",
                    "Ctrl+Enter    Queue message",
                    "Ctrl++ / Ctrl+−    Zoom in / out",
                    "Ctrl+0    Reset zoom",
                    "Ctrl+Shift+A    New chat",
                    "Ctrl+Shift+T    Terminal",
                    "Ctrl+\\    Toggle split",
                    "Ctrl+Shift+B    Sidebar",
                    "Ctrl+Shift+E    Explorer",
                    "Ctrl+Shift+P    Projects",
                    "Alt+Up / Down    Previous / next sidebar item",
                    "Alt+W    Close tab",
                ] {
                    line(text.into());
                }
            }
            "providers" => {
                let providers = self.models["providers"].as_array().into_iter().flatten();
                if self.models["providers"]
                    .as_array()
                    .is_none_or(Vec::is_empty)
                {
                    line("No providers available on this host".into());
                }
                for p in providers {
                    line(format!(
                        "{}  ·  {} models",
                        string(p, "id"),
                        p["models"].as_array().map_or(0, Vec::len)
                    ));
                }
            }
            "usage" => {
                if self.usage.is_null() {
                    line("Loading usage…".into());
                }
                if let Some(message) = self.usage["error"].as_str() {
                    line(message.into());
                }
                if self.usage["providers"]
                    .as_array()
                    .is_some_and(Vec::is_empty)
                {
                    line("No usage data available".into());
                }
                for p in self.usage["providers"].as_array().into_iter().flatten() {
                    line(format!(
                        "{}  ·  {}",
                        string(p, "displayName"),
                        p["planLabel"]
                            .as_str()
                            .unwrap_or_else(|| string(p, "status"))
                    ));
                    for limit in p["windows"].as_array().into_iter().flatten() {
                        if let Some(pct) = limit["remainingPct"]
                            .as_f64()
                            .or_else(|| limit["usedPct"].as_f64().map(|x| 100. - x))
                        {
                            line(format!("{}    {pct:.0}% left", string(limit, "label")));
                        }
                    }
                }
            }
            _ => {}
        }
        body
    }

    fn choose_sound(&self, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose completion sound".into()),
        });
        cx.spawn(async move |this, cx| {
            let selection = dialog.await;
            let _ = this.update(cx, |s, c| match selection {
                Ok(Ok(Some(paths))) => {
                    if let Some(file) = paths.first() {
                        s.sender
                            .send(json!({"type":"plugin.preferences","file":file}));
                    }
                }
                Ok(Ok(None)) => (),
                _ => {
                    s.plugins.update(c, |plugins, _| {
                        plugins.preference_error = "Could not open the file picker.".into();
                    });
                    c.notify();
                }
            });
        })
        .detach();
    }

    fn alert_settings(&self, cx: &Context<Self>) -> Div {
        let plugins = self.plugins.read(cx);
        let prefs = &plugins.preferences;
        let mut body = v_flex().gap_1().p_1().child(
            div()
                .px_2()
                .py_1()
                .font_weight(FontWeight::SEMIBOLD)
                .child("When an agent finishes"),
        );
        if !self.board_allowed {
            return body.child(
                menu_row("allow-board", "plug", "Allow Projects to sync settings")
                    .on_click(cx.listener(|s, _, w, c| s.show_board("access", None, false, w, c))),
            );
        }
        if !plugins.preference_error.is_empty() {
            body = body.child(
                div()
                    .px_2()
                    .text_color(rgb(0xff9299))
                    .child(plugins.preference_error.clone()),
            );
        }
        if prefs.is_null() {
            return body.child(
                div()
                    .px_2()
                    .text_color(rgb(SOFT()))
                    .child("Loading settings…"),
            );
        }
        for (key, glyph, label) in [
            ("notifications", "bell", "Desktop notification"),
            ("sound", "volume-2", "Play a sound"),
        ] {
            let enabled = prefs[key] == true;
            body = body.child(
                menu_row(key, glyph, label)
                    .child(div().flex_1())
                    .child(
                        h_flex()
                            .w(px(30.))
                            .h(px(17.))
                            .p(space_px(3.))
                            .rounded_full()
                            .bg(rgb(if enabled { ACCENT() } else { BUBBLE() }))
                            .when(enabled, |d| d.justify_end())
                            .child(div().size(px(11.)).rounded_full().bg(rgb(if enabled {
                                SIDE()
                            } else {
                                FG()
                            }))),
                    )
                    .on_click(cx.listener(move |s, _, _, _| {
                        s.sender
                            .send(json!({"type":"plugin.preferences","patch":{(key):!enabled}}));
                    })),
            );
        }
        body = body.child(div().h(px(1.)).bg(rgb(BORDER())).my_1()).child(
            h_flex()
                .px_2()
                .justify_between()
                .text_size(text_px(12.))
                .text_color(rgb(SOFT()))
                .child("Completion sound")
                .child("Preview"),
        );
        for (ix, (id, label)) in [
            ("system", "System ding"),
            ("marimba", "Marimba"),
            ("harp", "Harp"),
            ("glass", "Glass bell"),
            ("piano", "Felt piano"),
            ("custom", "Choose sound file…"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = prefs["ding"] == id;
            let custom = id == "custom";
            let glyph = if custom { "folder-open" } else { "audio-lines" };
            let title = div().flex_1().min_w_0().truncate();
            let title = if custom && selected {
                title.child(prefs["audio"].as_str().unwrap_or(label).to_owned())
            } else {
                title.child(label)
            };
            let choice = menu_row(id, glyph, title)
                .flex_1()
                .min_w_0()
                .when(selected, |d| {
                    d.bg(rgb(SELECTED()))
                        .text_color(rgb(ACCENT()))
                        .child(icon("check", 14.).text_color(rgb(ACCENT())))
                })
                .on_click(cx.listener(move |s, _, _, c| {
                    if custom {
                        s.choose_sound(c);
                    } else if !selected {
                        s.sender
                            .send(json!({"type":"plugin.preferences","ding":id}));
                    }
                }));
            let mut row = h_flex().gap_1().child(choice);
            if !custom || selected {
                row = row.child(
                    h_flex()
                        .id(("preview-sound", ix))
                        .w(px(54.))
                        .h(px(28.))
                        .justify_center()
                        .rounded(radius_px(6.))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(SELECTED())))
                        .child(icon("play", 14.).text_color(rgb(FG())))
                        .on_click(cx.listener(move |s, _, _, _| {
                            s.sender.send(
                                json!({"type":"plugin.preferences","preview":true,"ding":id}),
                            );
                        })),
                );
            }
            body = body.child(row);
        }
        body.child(
            div()
                .px_2()
                .text_size(text_px(12.))
                .text_color(rgb(SOFT()))
                .child("WAV, MP3, OGG, Opus or FLAC · up to 512 KB"),
        )
        .child(
            div()
                .px_2()
                .pb_1()
                .text_size(text_px(12.))
                .text_color(rgb(SOFT()))
                .child("Settings and sound sync across desktops."),
        )
    }

    pub(super) fn overlay(&self, panel: &'static str, cx: &Context<Self>) -> AnyElement {
        if panel == "search" {
            return self.search_overlay(cx).into_any_element();
        }
        let mut items = Vec::new();
        match panel {
            "chat" | "workspace" | "project" => {
                items.push(("copy", "copy", "Copy workspace path"));
                if panel == "chat" {
                    items.extend([
                        ("open", "message-circle", "Open workspace"),
                        ("beside", "columns-2", "Open in split"),
                    ]);
                }
                if panel != "chat" {
                    items.extend([
                        ("draft", "plus", "New chat"),
                        ("terminal", "square-terminal", "New terminal"),
                    ]);
                }
                if panel == "workspace" {
                    items.extend([
                        ("import", "import", "Import session"),
                        ("split", "columns-2", "Toggle split"),
                        ("close", "x", "Close tab"),
                    ]);
                }
                if panel == "chat"
                    || (panel == "workspace" && self.agents.contains_key(&self.menu_target))
                {
                    items.push(("archive", "archive", "Archive workspace"));
                }
            }
            "launch" => items.extend([
                ("terminal", "square-terminal", "New terminal"),
                ("import", "import", "Import session"),
            ]),
            "display" => {
                if self.board_allowed {
                    items.push((
                        "project-list",
                        if self.prefer_projects {
                            "check"
                        } else {
                            "layout-dashboard"
                        },
                        "Projects & Terminals",
                    ));
                }
                items.extend([
                    (
                        "badges",
                        if self.show_badges { "check" } else { "eye-off" },
                        "Project badges",
                    ),
                    (
                        "status",
                        if self.show_status { "check" } else { "eye-off" },
                        "Status dots",
                    ),
                ]);
            }
            "settings" => items.extend([
                ("display", "settings-2", "Display preferences"),
                ("alerts", "bell", "Completion alerts"),
                ("providers", "plug", "Providers"),
                ("projects", "layout-dashboard", "Projects and plugins"),
                ("help", "keyboard", "Keyboard shortcuts"),
            ]),
            "hosts" => items.push(("refresh", "refresh-cw", "Refresh connection")),
            "providers" | "help" => {
                items.push(("provider-docs", "book-open", "Paseo documentation"))
            }
            "usage" => items.push(("usage", "refresh-cw", "Refresh usage")),
            _ => {}
        }
        let info = matches!(panel, "help" | "providers" | "hosts" | "usage" | "alerts");
        let mut content = v_flex().w_full();
        if panel == "display" {
            let mut controls = h_flex()
                .px_2()
                .py_1()
                .gap_1()
                .child(div().flex_1().child("Zoom"));
            for (id, label, target) in [
                ("smaller", "−".into(), zoom() - 10),
                ("reset-zoom", format!("{}%", zoom()), 100),
                ("larger", "+".into(), zoom() + 10),
            ] {
                controls = controls.child(
                    div()
                        .id(id)
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .bg(rgb(SELECTED()))
                        .hover(|s| s.bg(rgb(BUBBLE())))
                        .child(label)
                        .on_click(cx.listener(move |s, _, _, cx| s.change_zoom(target, cx))),
                );
            }
            content = content.child(controls);
        } else if panel == "alerts" {
            content = self.alert_settings(cx);
        } else if info {
            content = self.info_rows(panel, content);
        }
        if panel == "folders" {
            for (ix, (cwd, name)) in self.folders.iter().enumerate() {
                let path = cwd.clone();
                let key = self.project_keys.get(cwd).unwrap_or(cwd);
                content = content.child(
                    h_flex()
                        .id(("project-choice", ix))
                        .w_full()
                        .h(px(32.))
                        .px_2()
                        .gap_2()
                        .rounded(radius_px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(SELECTED())))
                        .child(sidebar::badge(key, name))
                        .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                        .when(cwd == &self.cwd, |s| s.child(icon("check", 14.)))
                        .on_click(cx.listener(move |s, _, w, c| {
                            s.dismiss(w, c);
                            if let Some(tab) = s.nav.active().and_then(|id| s.tabs.get_mut(id))
                                && let Page::Conversation(view) = &tab.page
                                && view.chat.is_none()
                            {
                                tab.cwd.clone_from(&path);
                                s.cwd.clone_from(&path);
                                view.composer.update(c, |v, c| v.set_cwd(&path, c));
                            }
                        })),
                );
            }
            items.push(("add-project", "folder-plus", "Add a project"));
        }
        for (action, glyph, label) in items {
            content = content.child(
                menu_row(action, glyph, label)
                    .on_click(cx.listener(move |s, _, w, c| s.run_menu_action(action, w, c))),
            );
        }
        let popup = div()
            .id("menu")
            .occlude()
            .w(px(if info { 310. } else { 220. }))
            .max_h(px(392.))
            .overflow_y_scroll()
            .bg(rgb(PANEL()))
            .border_1()
            .border_color(rgb(BORDER()))
            .rounded(radius_px(8.))
            .p(space_px(4.))
            .shadow_md()
            .child(content)
            .with_animation(
                panel,
                Animation::new(Duration::from_millis(100)),
                |el, t| el.opacity(t),
            );
        div()
            .absolute()
            .inset_0()
            .child(div().absolute().inset_0().occlude().on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, c| {
                    c.stop_propagation();
                    s.dismiss(w, c);
                }),
            ))
            .child(
                anchored()
                    .position(self.menu_pos)
                    .snap_to_window_with_margin(px(8.))
                    .child(popup),
            )
            .into_any_element()
    }
}
