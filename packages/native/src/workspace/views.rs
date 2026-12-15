use super::*;
use gpui_component::tooltip::Tooltip;

fn tool(id: &'static str, glyph: &'static str, label: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .size(px(26.))
        .flex_none()
        .justify_center()
        .rounded(radius_px(6.))
        .cursor_pointer()
        .text_color(rgb(SOFT()))
        .hover(|s| s.bg(rgb(SELECTED())).text_color(rgb(FG())))
        .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
        .child(icon(glyph, 14.))
}

fn pill(id: &'static str, glyph: &'static str, title: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .gap(space_px(8.))
        .h(px(32.))
        .px(space_px(12.))
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .border_color(rgb(BORDER()))
        .text_color(rgb(SOFT()))
        .hover(|s| s.bg(rgb(SELECTED())).text_color(rgb(FG())))
        .child(icon(glyph, 14.))
        .child(title)
}

fn card(glyph: &'static str, title: &'static str, detail: &'static str) -> Stateful<Div> {
    v_flex()
        .id(title)
        .w(px(220.))
        .h(px(if glyph == "plug" { 132. } else { 140. }))
        .gap(space_px(4.))
        .p(space_px(16.))
        .rounded(radius_px(12.))
        .cursor_pointer()
        .bg(rgb(PANEL()))
        .border_1()
        .border_color(rgb(LINE()))
        .hover(|s| s.bg(rgb(SELECTED())))
        .line_height(text_px(18.))
        .child(
            icon(glyph, 20.)
                .mb(space_px(8.))
                .text_color(rgb(if glyph == "folder-open" {
                    GREEN()
                } else {
                    SOFT()
                })),
        )
        .child(title)
        .child(div().text_color(rgb(SOFT())).child(detail))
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
            .px(space_px(4.))
            .gap(space_px(8.))
            .child(
                tool("sidebar", "panel-left", "Toggle sidebar   Ctrl Shift B")
                    .on_click(cx.listener(|s, _, _, c| s.toggle_sidebar(c))),
            );
        if plain {
            return bar;
        }
        let mut bar = bar.border_b_1().border_color(rgb(LINE()));
        if let Some(title) = page {
            return bar.child(title);
        }
        let id = active.unwrap();
        if id == BOARD {
            return bar
                .child("Projects")
                .child(div().flex_1())
                .child(
                    tool("machine", "gauge", "Machine stats").on_click(
                        cx.listener(|s, _, w, c| s.show_board("machine", None, false, w, c)),
                    ),
                )
                // Tinted only by a report the user asked for; doctor never polls or notifies.
                .child(
                    tool("doctor", "shield-check", "Developer environment")
                        .relative()
                        .when_some(self.doctor.attention(), |s, color| {
                            s.child(
                                div()
                                    .absolute()
                                    .top(px(4.))
                                    .right(px(4.))
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(rgb(color)),
                            )
                        })
                        .on_click(cx.listener(|s, _, w, c| s.sidebar_action("doctor", w, c))),
                )
                .child(tool("access", "settings", "Plugin access").on_click(
                    cx.listener(|s, _, w, c| s.show_board("access", None, false, w, c)),
                ));
        }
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
                    .text_color(rgb(SOFT()))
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
        .child(
            tool("explorer", "panel-right", "Toggle Explorer   Ctrl Shift E")
                .on_click(cx.listener(|s, _, _, c| s.toggle_explorer(c))),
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
            .gap(space_px(12.))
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
                    .gap(space_px(80.))
                    .child(icon("butterfly", 52.).text_color(rgb(FG())))
                    .child(cards),
            )
            .child(
                h_flex()
                    .flex_none()
                    .h(px(76.))
                    .pb(space_px(44.))
                    .gap(space_px(32.))
                    .children(links.map(|(glyph, title, url)| {
                        h_flex()
                            .id(title)
                            .gap(space_px(8.))
                            .cursor_pointer()
                            .text_color(rgb(SOFT()))
                            .hover(|s| s.text_color(rgb(FG())))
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
                .gap(space_px(4.))
                .min_w_0()
                .text_color(rgb(SOFT()))
                .hover(|s| s.text_color(rgb(FG())))
                .on_click(cx.listener(move |s, _, w, c| s.sidebar_action(panel, w, c)))
        };
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .pb(space_px(64.))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(820.))
                    .child(
                        div()
                            .px(space_px(24.))
                            .text_size(text_px(20.))
                            .line_height(text_px(26.))
                            .mb(space_px(32.))
                            .child("New workspace"),
                    )
                    .child(
                        h_flex()
                            .px(space_px(24.))
                            .gap(space_px(24.))
                            .mb(space_px(24.))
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
                                                        SOFT()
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
                        h_flex().px(space_px(16.)).child(
                            pill("import-session", "import", "Import session").on_click(
                                cx.listener(|s, _, w, c| s.sidebar_action("import", w, c)),
                            ),
                        ),
                    ),
            )
    }

    fn chat_body(&self, id: &str, view: &Conversation, cx: &Context<Self>) -> Div {
        let body = v_flex().w_full().flex_1().min_h_0().min_w_0();
        let timeline = div().w_full().flex_1().min_h_0();
        let body = if let Some(chat) = &view.chat {
            body.child(timeline.child(chat.clone()))
                .children(self.queue_track(id, &view.tracks.queue, cx))
                .children(self.composer_tracks(id, &view.tracks, cx))
        } else {
            body.child(timeline).child(
                h_flex()
                    .w_full()
                    .px(space_px(16.))
                    .pb(space_px(10.))
                    .justify_center()
                    .child(
                        h_flex().w_full().max_w(px(820.)).child(
                            pill("import-session", "import", "Import session")
                                .text_size(text_px(12.))
                                .bg(rgb(PANEL()))
                                .on_click(
                                    cx.listener(|s, _, w, c| s.sidebar_action("import", w, c)),
                                ),
                        ),
                    ),
            )
        };
        body.child(div().w_full().flex_none().child(view.composer.clone()))
    }

    fn chat_header(&self, id: Option<&str>, title: String) -> Div {
        h_flex()
            .min_w_0()
            .gap(space_px(8.))
            .when_some(id.and_then(|key| self.agents.get(key)), |s, agent| {
                s.child(sidebar::Status::of(agent).mark())
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            )
    }

    fn board_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(hub) = &self.hub else {
            return self.plugins.clone().into_any_element();
        };
        let header = self
            .chat_header(hub.agent.as_deref(), "Orchestrator".into())
            .w_full()
            .h(px(40.))
            .flex_none()
            .px(space_px(12.))
            .border_b_1()
            .border_color(rgb(LINE()))
            .child(
                div()
                    .max_w(relative(0.5))
                    .truncate()
                    .text_color(rgb(SOFT()))
                    .child(folder(&hub.repo).to_owned()),
            );
        let mut dock = v_flex()
            .id("orchestrator")
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .border_l_1()
            .border_color(rgb(LINE()))
            .child(header);
        if let Some(id) = hub.agent.as_deref() {
            if self.board_chat.as_deref() != Some(id)
                && let Page::Conversation(view) = &self.tabs[id].page
            {
                dock = dock.child(self.chat_body(id, view, cx));
            }
        } else {
            let status = v_flex()
                .w_full()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(space_px(12.))
                .p(space_px(20.))
                .text_color(rgb(SOFT()));
            dock = dock.child(if let Some(error) = &hub.error {
                status.child(error.clone()).child(
                    pill("retry-orchestrator", "refresh-cw", "Retry").on_click(cx.listener(
                        |s, _, _, c| {
                            if let Some(hub) = &mut s.hub {
                                hub.error = None;
                                s.sender
                                    .send(json!({"type":"plugin.retryHub","repo":hub.repo}));
                                c.notify();
                            }
                        },
                    )),
                )
            } else {
                status
                    .child(sidebar::Status::Running.mark())
                    .child("Opening orchestrator…")
            });
        }
        struct ResizeOrchestrator;
        let workspace = cx.weak_entity();
        let handle = div()
            .id("resize-orchestrator")
            .absolute()
            .top_0()
            .left(-px(4.))
            .w(px(8.))
            .h_full()
            .occlude()
            .cursor_col_resize()
            .on_drag(ResizeOrchestrator, move |_, _, _, cx| {
                let workspace = workspace.clone();
                cx.new(move |cx| {
                    // Save once when the drag ends, even if released outside the pane.
                    cx.on_release(move |_, cx| {
                        if let Some(workspace) = workspace.upgrade() {
                            workspace.read(cx).remember();
                        }
                    })
                    .detach();
                    Empty
                })
            });
        let min = px(280.);
        h_flex()
            .size_full()
            .on_drag_move(
                cx.listener(move |s, drag: &DragMoveEvent<ResizeOrchestrator>, _, c| {
                    let width = drag.bounds.size.width;
                    if width > min * 2. {
                        let dock = drag.bounds.right() - drag.event.position.x;
                        s.orchestrator_ratio = dock.clamp(min, width - min) / width;
                        c.notify();
                    }
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(min)
                    .h_full()
                    .child(self.plugins.clone()),
            )
            .child(
                div()
                    .relative()
                    .w(relative(self.orchestrator_ratio))
                    .min_w(min)
                    .h_full()
                    .child(dock)
                    .child(handle),
            )
            .into_any_element()
    }

    fn chat_overlay(&self, id: &str, window: &Window, cx: &Context<Self>) -> Div {
        let tab = &self.tabs[id];
        let Page::Conversation(view) = &tab.page else {
            unreachable!()
        };
        let header =
            self.chat_header(Some(id), self.title(id))
                .flex_1()
                .when(!tab.cwd.is_empty(), |s| {
                    s.child(
                        div()
                            .max_w(relative(0.4))
                            .truncate()
                            .text_color(rgb(SOFT()))
                            .child(folder(&tab.cwd).to_owned()),
                    )
                });
        let viewport = window.viewport_size();
        crate::pip::frame(
            "board-chat",
            window,
            (viewport.width * 0.92).min(px(920.)),
            Some(crate::pip::body_height(viewport.height * 0.9)),
            header,
            self.chat_body(id, view, cx),
            cx,
            Some(Self::close_board_chat),
        )
    }

    // Handle the topmost PiP even when focus is on the workspace itself.
    fn dismiss_pip(&mut self, escape: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(viewer) = self.viewer.clone() {
            // Viewer::close updates Workspace and restores the previous focus.
            window.defer(cx, move |w, c| viewer.update(c, |v, c| v.close(w, c)));
        } else if let Some(prompt) = self.slice_prompt.as_ref().filter(|_| self.board_visible) {
            prompt.update(cx, |p, c| p.dismiss(window, c));
        } else if self.board_chat.is_some() {
            if escape
                && (self.sidebar_panel.is_some()
                    || self.track_panel.is_some()
                    || self
                        .active_conversation()
                        .is_some_and(|v| v.composer.read(cx).picker_open()))
            {
                return false;
            }
            self.close_board_chat(window, cx);
        } else {
            return false;
        }
        true
    }

    fn escape_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.meters_open {
            self.meters_open = false;
            cx.notify();
        } else if !self.dismiss_pip(true, window, cx) {
            return;
        }
        cx.stop_propagation();
    }

    fn pane(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let id = &self.nav.visible[index];
        let tab = &self.tabs[id];
        let body = v_flex()
            .id(SharedString::from(id.clone()))
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(BG()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, c| {
                    if s.nav.pane != index {
                        s.nav.pane = index;
                        s.record_visit(c);
                        s.track_panel = None;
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
            Page::Projects => body.child(self.board_view(cx)),
            Page::Conversation(_) if self.board_chat.as_ref() == Some(id) => body,
            Page::Conversation(view)
                if self.new_workspace.as_ref() == Some(id) && self.nav.visible.len() == 1 =>
            {
                body.child(self.new_workspace_form(view, cx))
            }
            Page::Conversation(view) => body.child(self.chat_body(id, view, cx)),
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
                    .bg(rgb(PANEL()))
                    .text_color(rgb(if self.error.is_some() {
                        0xe89090
                    } else {
                        SOFT()
                    }))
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
                    .bg(rgb(SIDE()))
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
                    .bg(rgb(SIDE()))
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
        let body = match self.nav.visible.len() {
            0 => self.welcome(cx).into_any_element(),
            1 => self.pane(0, cx).into_any_element(),
            // Never mount the same chat and its input twice when a regular
            // split already points at the board's docked agent.
            _ if self
                .docked_agent()
                .is_some_and(|id| self.nav.visible.iter().any(|key| key == id)) =>
            {
                let board = self
                    .nav
                    .visible
                    .iter()
                    .position(|key| key == BOARD)
                    .unwrap();
                self.pane(board, cx).into_any_element()
            }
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
        let docked = self.board_visible && self.hub.is_some();
        let min_width = if docked {
            1140.
        } else if right {
            970.
        } else {
            720.
        };
        let left = !self.sidebar_hidden && width >= px(min_width);
        if self.meters_open
            && (!left
                || self.viewer.is_some()
                || self.board_chat.is_some()
                || (self.board_visible && self.slice_prompt.is_some())
                || !matches!(self.sidebar_panel, None | Some("history" | "schedules"))
                || !self.has_meters())
        {
            self.meters_open = false;
        }
        let mut area = h_flex().size_full();
        let content = self.content(cx);
        if left || right {
            let projects = self.projects_enabled();
            let mut layout = h_resizable((
                "layout",
                zoom() as usize * 8
                    + usize::from(projects) * 4
                    + usize::from(left) * 2
                    + usize::from(right),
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
        let navigate = cx.listener(Self::mouse_navigation);
        #[cfg(target_os = "linux")]
        let last_input = self.reload.last_input.clone();
        div()
            .track_focus(&self.focus)
            .relative()
            // Capture at the window, including over occluding PiP and menu hitboxes.
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        #[cfg(target_os = "linux")]
                        {
                            let scroll = last_input.clone();
                            window.on_mouse_event(move |_: &ScrollWheelEvent, _, _, _| {
                                scroll.set(Some(Instant::now()))
                            });
                            window.on_mouse_event(move |_: &MouseDownEvent, _, _, _| {
                                last_input.set(Some(Instant::now()))
                            });
                        }
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, w, c| {
                            if phase == DispatchPhase::Capture
                                && let MouseButton::Navigate(direction) = event.button
                            {
                                navigate(&direction, w, c);
                            }
                        });
                    },
                )
                .absolute(),
            )
            .size_full()
            .bg(rgb(BG()))
            .text_color(rgb(FG()))
            .text_size(text_px(14.))
            .line_height(text_px(20.))
            .key_context("Workspace")
            .capture_action(cx.listener(|s, _: &gpui_component::input::Escape, w, c| {
                s.escape_overlay(w, c);
            }))
            .capture_key_down(cx.listener(|s, event: &KeyDownEvent, w, c| {
                if event.keystroke.key == "escape" {
                    s.escape_overlay(w, c);
                }
            }))
            .on_key_down(cx.listener(|s, event: &KeyDownEvent, w, c| {
                if event.keystroke.key == "escape"
                    && (s.sidebar_panel.is_some()
                        || s.track_panel.is_some()
                        || s.path_for_terminal.is_some()
                        || s.confirm_archive.is_some())
                {
                    s.dismiss(w, c);
                    c.stop_propagation();
                } else if event.keystroke.key == "escape"
                    && s.focus.is_focused(w)
                    && let Some(view) = s.active_conversation()
                {
                    // The composer counts its own Escapes while it has focus.
                    view.composer.update(c, |v, c| v.escape(w, c));
                }
            }))
            .on_action(
                cx.listener(|s, _: &NewWorkspace, w, c| s.sidebar_action("new-workspace", w, c)),
            )
            .on_action(cx.listener(|s, _: &ZoomIn, _, c| s.change_zoom(zoom() + 10, c)))
            .on_action(cx.listener(|s, _: &ZoomOut, _, c| s.change_zoom(zoom() - 10, c)))
            .on_action(cx.listener(|s, _: &ResetZoom, _, c| s.change_zoom(100, c)))
            .on_action(cx.listener(|s, _: &Settings, w, c| s.sidebar_action("settings", w, c)))
            .on_action(cx.listener(|s, _: &History, w, c| s.sidebar_action("history", w, c)))
            .on_action(cx.listener(|s, _: &ToggleExplorer, _, c| s.toggle_explorer(c)))
            .on_action(cx.listener(|s, _: &FocusComposer, w, c| {
                if s.viewer.is_some() {
                    return;
                }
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
            .capture_action(cx.listener(|s, _: &CloseTab, w, c| {
                c.stop_propagation();
                if s.dismiss_pip(false, w, c) {
                    return;
                }
                if let Some(id) = s.nav.active().map(str::to_owned) {
                    // Standalone chats stay in the sidebar until archived.
                    // The board owns the lifetime of orchestrators and slices.
                    if s.agents
                        .get(&id)
                        .is_some_and(|agent| agent["verify"] != true)
                    {
                        s.sender.send(json!({"type":"archive","id":id}));
                    }
                    s.close(&id, w, c);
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
            .on_modifiers_changed(cx.listener(|s, e: &ModifiersChangedEvent, _, c| {
                if s.alt_held != e.modifiers.alt {
                    s.alt_held = e.modifiers.alt;
                    c.notify();
                }
            }))
            .on_action(cx.listener(|s, _: &Jump1, w, c| s.jump_entry(0, w, c)))
            .on_action(cx.listener(|s, _: &Jump2, w, c| s.jump_entry(1, w, c)))
            .on_action(cx.listener(|s, _: &Jump3, w, c| s.jump_entry(2, w, c)))
            .on_action(cx.listener(|s, _: &Jump4, w, c| s.jump_entry(3, w, c)))
            .on_action(cx.listener(|s, _: &Jump5, w, c| s.jump_entry(4, w, c)))
            .on_action(cx.listener(|s, _: &Jump6, w, c| s.jump_entry(5, w, c)))
            .on_action(cx.listener(|s, _: &Jump7, w, c| s.jump_entry(6, w, c)))
            .on_action(cx.listener(|s, _: &Jump8, w, c| s.jump_entry(7, w, c)))
            .on_action(cx.listener(|s, _: &Jump9, w, c| s.jump_entry(8, w, c)))
            .on_action(cx.listener(|s, _: &NextEntry, w, c| s.step_entry(1, w, c)))
            .on_action(cx.listener(|s, _: &PreviousEntry, w, c| s.step_entry(-1, w, c)))
            .on_action(|_: &Quit, _, cx| cx.quit())
            .child(area)
            .when_some(self.board_chat.as_deref(), |s, id| {
                s.child(self.chat_overlay(id, window, cx))
            })
            .when_some(
                self.sidebar_panel
                    .filter(|p| !matches!(*p, "history" | "schedules")),
                |s, p| s.child(self.overlay(p, cx)),
            )
            .when(self.board_visible, |s| {
                s.children(self.slice_prompt.clone())
            })
            .when_some(self.viewer.clone(), |s, viewer| {
                s.child(deferred(viewer).with_priority(2))
            })
    }
}
