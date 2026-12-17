use super::*;
use crate::style::{DANGER, SUCCESS, WARNING, is_light, reveal};

/// Spark's `doctor --json` report, fetched only when its panel opens or on "Check again":
/// nothing polls and nothing notifies.
#[derive(Default)]
pub(super) struct Doctor {
    serial: u64,
    loading: bool,
    report: Value,
    error: Option<String>,
}

impl Doctor {
    fn request(&mut self, sender: &Sender, fresh: bool) {
        self.serial += 1;
        self.loading = true;
        sender.send(json!({
            "type": "plugin.rpc",
            "method": "doctor.report",
            "input": {"fresh": fresh},
            "token": {"doctor": self.serial},
        }));
    }

    /// Takes a `plugin.result` for a doctor request; false when a newer request superseded it.
    pub(super) fn receive(&mut self, event: &mut Value) -> bool {
        if event["token"]["doctor"].as_u64() != Some(self.serial) {
            return false;
        }
        self.loading = false;
        self.error = event["error"].as_str().map(str::to_owned);
        if self.error.is_none() {
            self.report = event["output"].take();
        }
        true
    }

    /// Worst state of the last report, for tinting the entry points; None before any report.
    pub(super) fn attention(&self) -> Option<u32> {
        match self.report["status"].as_str()? {
            "error" => Some(DANGER()),
            "warn" => Some(WARNING()),
            _ => None,
        }
    }
}

fn doctor_color(status: &str) -> u32 {
    match status {
        "ok" => SUCCESS(),
        "error" => DANGER(),
        _ => WARNING(),
    }
}

fn checked_ago(age_s: u64) -> String {
    match age_s {
        0..60 => "Checked just now".into(),
        60..3600 => format!("Checked {}m ago", age_s / 60),
        _ => format!("Checked {}h ago", age_s / 3600),
    }
}

fn menu_row(action: &'static str, glyph: &'static str, title: impl IntoElement) -> Stateful<Div> {
    h_flex()
        .id(action)
        .w_full()
        .h(px(32.))
        .px(space_px(10.))
        .gap(space_px(10.))
        .rounded(radius_px(8.))
        .cursor_pointer()
        .text_size(text_px(14.))
        .text_color(rgb(FG()))
        .hover(|s| s.bg(rgb(SELECTED())))
        .child(icon(glyph, 16.).text_color(rgb(SOFT())))
        .child(title)
}

/// A small caption that groups the rows beneath it.
fn section(text: &'static str) -> Div {
    div()
        .px(space_px(10.))
        .pt(space_px(8.))
        .pb(space_px(2.))
        .text_size(text_px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(DIM()))
        .child(text)
}

fn divider() -> Div {
    div().h(px(1.)).bg(rgb(LINE())).my(space_px(4.))
}

fn switch(enabled: bool) -> Div {
    h_flex()
        .flex_none()
        .w(px(32.))
        .h(px(18.))
        .p(px(2.))
        .rounded_full()
        .bg(rgb(if enabled { ACCENT() } else { BUBBLE() }))
        .when(enabled, |d| d.justify_end())
        .child(div().size(px(14.)).rounded_full().bg(rgb(0xffffff)))
}

fn info_line(text: String) -> AnyElement {
    div()
        .px(space_px(10.))
        .py(space_px(4.))
        .text_color(rgb(SOFT()))
        .text_size(text_px(13.))
        .child(text)
        .into_any_element()
}

/// "Keys    Action": the action reads first, the keys sit in a chip.
fn shortcut_row(text: &str) -> AnyElement {
    let (keys, label) = text.split_once("    ").unwrap_or(("", text));
    h_flex()
        .px(space_px(10.))
        .h(px(30.))
        .gap(space_px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text_px(14.))
                .text_color(rgb(FG()))
                .child(label.to_owned()),
        )
        .when(!keys.is_empty(), |row| {
            row.child(
                div()
                    .flex_none()
                    .px(space_px(6.))
                    .py(space_px(1.))
                    .rounded(radius_px(6.))
                    .bg(rgb(FIELD()))
                    .font_family(crate::style::mono())
                    .text_size(text_px(12.))
                    .text_color(rgb(SOFT()))
                    .child(keys.to_owned()),
            )
        })
        .into_any_element()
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
            "doctor" => self.doctor.request(&self.sender, false),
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
        let target = std::mem::take(&mut self.menu_target);
        self.dismiss(w, c);
        match action {
            "archive" => self.confirm_archive = Some(target),
            "copy" => c.write_to_clipboard(ClipboardItem::new_string(self.cwd.clone())),
            "terminal" | "draft" => {
                self.create(self.cwd.clone(), action == "terminal", false, w, c)
            }
            "split" => self.toggle_split(w, c),
            "close" => {
                if let Some(id) = self.nav.active().map(str::to_owned) {
                    self.close(&id, w, c)
                }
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
            "doctor-recheck" => {
                self.doctor.request(&self.sender, true);
                self.sidebar_panel = Some("doctor");
            }
            _ => self.sidebar_action(action, w, c),
        }
    }

    fn info_rows(&self, panel: &str, mut body: Div) -> Div {
        if panel == "help" {
            return body.children(
                [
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
                ]
                .map(shortcut_row),
            );
        }
        let mut line = |text: String| body.extend([info_line(text)]);
        match panel {
            "hosts" => line(format!("{} · {}", self.hostname, self.status)),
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

    fn doctor_rows(&self, cx: &Context<Self>) -> Div {
        let doctor = &self.doctor;
        let report = &doctor.report;
        let note = |text: String, color: u32| {
            div()
                .px(space_px(10.))
                .py_1()
                .text_size(text_px(12.5))
                .text_color(rgb(color))
                .child(text)
        };
        let status = if doctor.loading {
            "Checking…".to_owned()
        } else {
            report["age_s"]
                .as_f64()
                .map(|age| checked_ago(age.max(0.) as u64))
                .unwrap_or_default()
        };
        let mut body = v_flex().w_full().child(
            h_flex()
                .px(space_px(10.))
                .py(space_px(6.))
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_size(text_px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(FG()))
                        .child("Developer environment"),
                )
                .child(
                    div()
                        .text_size(text_px(12.))
                        .text_color(rgb(DIM()))
                        .child(status),
                ),
        );
        if let Some(error) = &doctor.error {
            body = body.child(note(error.clone(), DANGER()));
        }
        if report.is_null() && doctor.error.is_none() {
            return body.child(note("Asking Spark…".into(), SOFT()));
        }
        let checks = report["checks"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        // Machines first, then tools, with a gap between as in `doctor`'s own output.
        for group in ["machines", "tools"] {
            if group == "tools" && checks.iter().any(|c| c["group"] == "machines") {
                body = body.child(div().h(px(6.)));
            }
            for (ix, check) in checks
                .iter()
                .enumerate()
                .filter(|(_, c)| c["group"] == group)
            {
                let action = check["action"].as_str().map(str::to_owned);
                body = body.child(
                    h_flex()
                        .id(("doctor-check", ix))
                        .px(space_px(10.))
                        .h(px(28.))
                        .gap_2()
                        .rounded(radius_px(8.))
                        .text_size(text_px(13.))
                        .child(
                            div()
                                .size(px(7.))
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(doctor_color(string(check, "status")))),
                        )
                        .child(
                            div()
                                .w(px(112.))
                                .flex_none()
                                .truncate()
                                .text_color(rgb(FG()))
                                .child(string(check, "name").to_owned()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(if check["status"] == "ok" {
                                    SOFT()
                                } else {
                                    doctor_color(string(check, "status"))
                                }))
                                .child(string(check, "detail").to_owned()),
                        )
                        // A fix is copied, never run from here.
                        .when_some(action, |s, action| {
                            let tip = format!("Copy fix: {action}");
                            s.cursor_pointer()
                                .hover(|s| s.bg(rgb(SELECTED())))
                                .child(icon("copy", 12.))
                                .tooltip(move |w, c| {
                                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(w, c)
                                })
                                .on_click(cx.listener(move |_, _, _, c| {
                                    c.write_to_clipboard(ClipboardItem::new_string(action.clone()))
                                }))
                        }),
                );
            }
        }
        if report["cut"] == true {
            body = body.child(note(
                "More checks than shown; run doctor on Spark".into(),
                SOFT(),
            ));
        }
        for error in report["errors"].as_array().into_iter().flatten() {
            body = body.child(note(error.as_str().unwrap_or_default().into(), DANGER()));
        }
        for step in report["recovery"].as_array().into_iter().flatten() {
            body = body.child(note(
                format!("→ {}", step.as_str().unwrap_or_default()),
                SOFT(),
            ));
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
        let mut body = v_flex().gap_1().child(
            div()
                .px(space_px(10.))
                .py(space_px(6.))
                .text_size(text_px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Desktop alerts"),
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
                    .px(space_px(10.))
                    .text_color(rgb(DANGER()))
                    .child(plugins.preference_error.clone()),
            );
        }
        if prefs.is_null() {
            return body.child(
                div()
                    .px(space_px(10.))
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
                    .child(switch(enabled))
                    .on_click(cx.listener(move |s, _, _, _| {
                        s.sender
                            .send(json!({"type":"plugin.preferences","patch":{(key):!enabled}}));
                    })),
            );
        }
        // Each kind mutes its banner and sound on its own; a kind the plugin lacks stays on.
        body = body.child(divider()).child(section("Alert me when"));
        for (kind, glyph, label) in [
            (
                "completion",
                "circle-check",
                "A chat finishes or a card is ready",
            ),
            (
                "blocked",
                "circle-alert",
                "A card is blocked or an agent fails",
            ),
            (
                "decisions",
                "circle-help",
                "A card needs a creative decision",
            ),
            (
                "permissions",
                "shield-check",
                "An agent asks for permission",
            ),
        ] {
            let enabled = prefs["alerts"][kind] != false;
            body = body.child(
                menu_row(kind, glyph, label)
                    .child(div().flex_1())
                    .child(switch(enabled))
                    .on_click(cx.listener(move |s, _, _, _| {
                        s.sender.send(
                            json!({"type":"plugin.preferences","patch":{"alerts":{(kind):!enabled}}}),
                        );
                    })),
            );
        }
        body = body.child(divider()).child(
            h_flex()
                .px(space_px(10.))
                .pt(space_px(8.))
                .pb(space_px(2.))
                .justify_between()
                .text_size(text_px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(DIM()))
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
                        .h(px(32.))
                        .justify_center()
                        .rounded(radius_px(8.))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(SELECTED())))
                        .child(icon("play", 14.).text_color(rgb(SOFT())))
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
                .px(space_px(10.))
                .pt(space_px(4.))
                .text_size(text_px(12.))
                .text_color(rgb(DIM()))
                .child("WAV, MP3, OGG, Opus or FLAC · up to 512 KB"),
        )
        .child(
            div()
                .px(space_px(10.))
                .pb_1()
                .text_size(text_px(12.))
                .text_color(rgb(DIM()))
                .child("Settings and sound sync across desktops."),
        )
    }

    pub(super) fn overlay(&self, panel: &'static str, cx: &Context<Self>) -> AnyElement {
        if panel == "search" {
            return self.search_overlay(cx).into_any_element();
        }
        let mut items = Vec::new();
        match panel {
            "workspace" => {
                items.extend([
                    ("copy", "copy", "Copy workspace path"),
                    ("draft", "plus", "New chat"),
                    ("terminal", "square-terminal", "New terminal"),
                    ("import", "import", "Import session"),
                    ("split", "columns-2", "Toggle split"),
                    ("close", "x", "Close tab"),
                ]);
                if self.agents.contains_key(&self.menu_target) {
                    items.push(("archive", "archive", "Archive workspace"));
                }
            }
            "launch" => items.extend([
                ("terminal", "square-terminal", "New terminal"),
                ("import", "import", "Import session"),
            ]),
            "display" => {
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
                ("alerts", "bell", "Desktop alerts"),
                ("providers", "plug", "Providers"),
                ("projects", "layout-dashboard", "Projects and plugins"),
                ("doctor", "shield-check", "Developer environment"),
                ("help", "keyboard", "Keyboard shortcuts"),
            ]),
            "hosts" => items.extend([
                ("refresh", "refresh-cw", "Refresh connection"),
                ("doctor", "shield-check", "Developer environment"),
            ]),
            "providers" | "help" => {
                items.push(("provider-docs", "book-open", "Paseo documentation"))
            }
            "usage" => items.push(("usage", "refresh-cw", "Refresh usage")),
            "doctor" if !self.doctor.loading => {
                items.push(("doctor-recheck", "refresh-cw", "Check again"))
            }
            _ => {}
        }
        let info = matches!(
            panel,
            "help" | "providers" | "hosts" | "usage" | "alerts" | "doctor"
        );
        let mut content = v_flex().w_full();
        if panel == "display" {
            let mut controls = h_flex()
                .h(px(36.))
                .px(space_px(10.))
                .gap(space_px(4.))
                .text_size(text_px(14.))
                .child(div().flex_1().child("Zoom"));
            for (id, label, target) in [
                ("smaller", "−".into(), zoom() - 10),
                ("reset-zoom", format!("{}%", zoom()), 100),
                ("larger", "+".into(), zoom() + 10),
            ] {
                controls = controls.child(
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(26.))
                        .min_w(px(30.))
                        .px(space_px(8.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(rgb(FIELD()))
                        .hover(|s| s.bg(rgb(SELECTED())))
                        .child(label)
                        .on_click(cx.listener(move |s, _, _, cx| s.change_zoom(target, cx))),
                );
            }
            // The menu stays open so the new theme can be judged in place.
            let dark = !is_light();
            content = content
                .child(
                    menu_row("theme", if dark { "moon" } else { "sun" }, "Dark theme")
                        .child(div().flex_1())
                        .child(switch(dark))
                        .on_click(cx.listener(|s, _, _, cx| s.toggle_theme(cx))),
                )
                .child(controls);
        } else if panel == "alerts" {
            content = self.alert_settings(cx);
        } else if panel == "doctor" {
            content = self.doctor_rows(cx);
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
                        .when(cwd == &self.cwd, |s| {
                            s.child(icon("check", 14.).text_color(rgb(ACCENT())))
                        })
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
            .w(px(match panel {
                "doctor" => 380.,
                _ if info => 330.,
                _ => 240.,
            }))
            .max_h(px(420.))
            .overflow_y_scroll()
            .bg(rgb(PANEL()))
            .border_1()
            .border_color(rgb(BORDER()))
            .rounded(radius_px(12.))
            .p(space_px(6.))
            .shadow_lg()
            .text_size(text_px(14.))
            .text_color(rgb(FG()))
            .child(content);
        let popup = reveal(panel, div().child(popup));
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

#[cfg(test)]
mod doctor_tests {
    use super::*;
    // `super::*` carries gpui's `test` macro, which would shadow the built-in.
    use core::prelude::v1::test;

    #[test]
    fn stale_doctor_replies_are_dropped_and_errors_keep_the_last_report() {
        let mut doctor = Doctor {
            serial: 2,
            loading: true,
            ..Default::default()
        };
        let mut old = json!({"token": {"doctor": 1}, "output": {"status": "ok"}});
        assert!(!doctor.receive(&mut old));
        assert!(doctor.loading && doctor.report.is_null());
        let mut warn = json!({"token": {"doctor": 2}, "output": {"status": "warn", "checks": []}});
        assert!(doctor.receive(&mut warn));
        assert_eq!(doctor.attention(), Some(WARNING()));
        doctor.serial = 3;
        let mut failed = json!({"token": {"doctor": 3}, "error": "verify-board unavailable"});
        assert!(doctor.receive(&mut failed));
        assert_eq!(doctor.error.as_deref(), Some("verify-board unavailable"));
        assert_eq!(doctor.report["status"], "warn");
        assert!(!doctor.loading);
    }

    #[test]
    fn checked_age_reads_in_whole_units() {
        assert_eq!(checked_ago(59), "Checked just now");
        assert_eq!(checked_ago(61), "Checked 1m ago");
        assert_eq!(checked_ago(3 * 3600 + 5), "Checked 3h ago");
    }
}
