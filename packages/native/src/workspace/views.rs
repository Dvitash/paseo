use super::*;
use gpui_component::tooltip::Tooltip;

pub(super) fn icon_button(id: &'static str, icon: IconName, label: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .size(px(26.))
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .text_color(rgb(SOFT))
        .hover(|s| s.bg(rgb(0x313946)).text_color(rgb(FG)))
        .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
        .child(Icon::new(icon).size(px(16.)))
}

fn action(id: &'static str, icon: IconName, label: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .cursor_pointer()
        .gap_2()
        .rounded_md()
        .px_3()
        .h(px(34.))
        .bg(rgb(0x202630))
        .border_1()
        .border_color(rgb(0x343c49))
        .hover(|s| s.bg(rgb(0x2b3340)))
        .child(Icon::new(icon).size(px(15.)))
        .child(label)
}

impl Workspace {
    pub(super) fn title(&self, id: &str) -> String {
        if id == BOARD {
            return "Projects".into();
        }
        if let Some(agent) = self.agents.get(id) {
            let title = string(agent, "title");
            if !title.trim().is_empty() {
                return title.into();
            }
        }
        match self.tabs.get(id) {
            Some(Tab {
                page: Page::Terminal(_),
                cwd,
            }) => format!("Terminal · {}", folder(cwd)),
            Some(Tab {
                page: Page::Conversation(view),
                ..
            }) if view.chat.is_none() => "New chat".into(),
            _ => "Chat".into(),
        }
    }

    fn tab_bar(&self, cx: &Context<Self>) -> Div {
        let tabs = self.nav.tabs.iter().enumerate().map(|(ix, id)| {
            let active = self.nav.active() == Some(id);
            let select = id.clone();
            let close = id.clone();
            let icon = match self.tabs[id].page {
                Page::Terminal(_) => IconName::SquareTerminal,
                Page::Projects => IconName::LayoutDashboard,
                _ => IconName::Bot,
            };
            h_flex()
                .id(("tab", ix))
                .flex_none()
                .gap_2()
                .h_full()
                .px_2()
                .max_w(px(205.))
                .cursor_pointer()
                .border_r_1()
                .border_color(rgb(LINE))
                .text_color(rgb(SOFT))
                .hover(|s| s.bg(rgb(HOVER)))
                .when(active, |s| {
                    s.bg(rgb(BG))
                        .text_color(rgb(FG))
                        .border_t_2()
                        .border_color(rgb(ACCENT))
                })
                .child(Icon::new(icon).size(px(15.)))
                .child(div().min_w_0().truncate().child(self.title(id)))
                .child(
                    icon_button("close", IconName::Close, "Close tab   Alt W").on_click(
                        cx.listener(move |s, _, w, c| {
                            c.stop_propagation();
                            s.close(&close, w, c);
                        }),
                    ),
                )
                .on_click(cx.listener(move |s, e: &ClickEvent, w, c| {
                    s.open(&select, e.modifiers().shift, w, c)
                }))
        });
        h_flex()
            .flex_none()
            .h(px(42.))
            .pr_2()
            .bg(rgb(SIDE))
            .border_b_1()
            .border_color(rgb(LINE))
            .when(self.sidebar_hidden, |s| {
                s.child(
                    icon_button(
                        "show",
                        IconName::PanelLeftOpen,
                        "Show sidebar   Ctrl Shift B",
                    )
                    .ml_2()
                    .on_click(cx.listener(|s, _, _, c| {
                        s.sidebar_hidden = false;
                        c.notify();
                    })),
                )
            })
            .child(
                h_flex()
                    .id("tabs")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs),
            )
            .child(
                icon_button("new", IconName::Plus, "New chat   Ctrl Shift A").on_click(
                    cx.listener(|s, _, w, c| s.create(s.cwd.clone(), false, false, w, c)),
                ),
            )
            .child(
                icon_button(
                    "shell",
                    IconName::SquareTerminal,
                    "New terminal   Ctrl Shift T",
                )
                .on_click(cx.listener(|s, _, w, c| s.create(s.cwd.clone(), true, false, w, c))),
            )
            .child(
                icon_button(
                    "split",
                    if self.nav.visible.len() == 2 {
                        IconName::PanelRightClose
                    } else {
                        IconName::PanelRightOpen
                    },
                    "Toggle split   Ctrl \\",
                )
                .on_click(cx.listener(|s, _, w, c| s.toggle_split(w, c))),
            )
    }

    fn welcome(&self, draft: bool, cx: &Context<Self>) -> Div {
        let label = if draft {
            "New chat"
        } else {
            "What are you working on?"
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_center()
            .justify_center()
            .gap_4()
            .p_4()
            .child(
                h_flex()
                    .gap_2()
                    .text_color(rgb(SOFT))
                    .child(sidebar::brand())
                    .child("Paseo"),
            )
            .child(
                div()
                    .text_size(px(23.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
            .when(draft, |s| {
                s.child(
                    div()
                        .text_color(rgb(SOFT))
                        .child("Write a message below, or use /resume to open a session."),
                )
            })
            .when(!draft, |s| {
                s.child(
                    v_flex()
                        .items_center()
                        .gap_4()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    action("start", IconName::Plus, "New chat")
                                        .bg(rgb(0x27588f))
                                        .border_color(rgb(0x467ab0))
                                        .hover(|s| s.bg(rgb(0x306cac)))
                                        .on_click(cx.listener(|s, _, w, c| {
                                            s.create(s.cwd.clone(), false, false, w, c)
                                        })),
                                )
                                .child(
                                    action("terminal", IconName::SquareTerminal, "Terminal")
                                        .on_click(cx.listener(|s, _, w, c| {
                                            s.create(s.cwd.clone(), true, false, w, c)
                                        })),
                                )
                                .child(
                                    action("projects", IconName::LayoutDashboard, "Projects")
                                        .on_click(
                                            cx.listener(|s, _, w, c| s.open(BOARD, false, w, c)),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .id("folder")
                                .cursor_pointer()
                                .gap_2()
                                .text_color(rgb(SOFT))
                                .hover(|s| s.text_color(rgb(ACCENT)))
                                .child(Icon::new(IconName::FolderOpen).size(px(15.)))
                                .child(div().max_w(px(400.)).truncate().child(
                                    if self.cwd.is_empty() {
                                        "Choose a folder".to_string()
                                    } else {
                                        self.cwd.clone()
                                    },
                                ))
                                .on_click(cx.listener(|s, _, w, c| s.ask_path(false, w, c))),
                        )
                        .child(
                            div()
                                .mt_6()
                                .text_color(rgb(0x8692a5))
                                .text_xs()
                                .child("Ctrl K to find a chat   ·   Shift-click to open beside it"),
                        ),
                )
            })
    }

    fn pane(&self, pane: usize, cx: &Context<Self>) -> Stateful<Div> {
        let id = &self.nav.visible[pane];
        let tab = &self.tabs[id];
        let selected = self.nav.pane == pane;
        let is_agent = self.agents.contains_key(id);
        let archive = id.clone();
        let path = tab.cwd.clone();
        let mut body = v_flex()
            .id(SharedString::from(id.clone()))
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(BG))
            .when(self.nav.visible.len() == 2, |s| {
                s.border_t_1()
                    .border_color(rgb(if selected { ACCENT } else { LINE }))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, _, _, c| {
                    if s.nav.pane != pane {
                        s.nav.pane = pane;
                        let tab = &s.tabs[&s.nav.visible[pane]];
                        if !tab.cwd.is_empty() {
                            s.cwd.clone_from(&tab.cwd);
                        }
                        s.confirm_archive = None;
                        s.remember();
                        c.notify();
                    }
                }),
            );
        if !tab.cwd.is_empty() {
            body = body.child(
                h_flex()
                    .h(px(39.))
                    .px_3()
                    .flex_none()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(0x222832))
                    .text_color(rgb(SOFT))
                    .text_xs()
                    .child(Icon::new(IconName::Folder).size(px(14.)))
                    .child(div().flex_1().min_w_0().truncate().child(tab.cwd.clone()))
                    .child(
                        icon_button("copy-path", IconName::Copy, "Copy folder path").on_click(
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                            },
                        ),
                    )
                    .when(is_agent, |s| {
                        let agent = &self.agents[id];
                        s.child(sidebar::dot(string(agent, "status")))
                            .child(string(agent, "status").to_owned())
                            .child(
                                icon_button("archive", IconName::Inbox, "Archive chat").on_click(
                                    cx.listener(move |s, _, _, c| {
                                        s.confirm_archive = Some(archive.clone());
                                        c.notify();
                                    }),
                                ),
                            )
                    }),
            );
        }
        match &tab.page {
            Page::Terminal(terminal) => {
                body.child(div().flex_1().min_h_0().w_full().child(terminal.clone()))
            }
            Page::Projects => body.child(self.plugins.clone()),
            Page::Conversation(view) => {
                body = if let Some(chat) = &view.chat {
                    body.child(div().flex_1().min_h_0().w_full().child(chat.clone()))
                } else {
                    body.child(self.welcome(true, cx))
                };
                body.child(
                    h_flex()
                        .w_full()
                        .justify_center()
                        .flex_none()
                        .px_3()
                        .pb_3()
                        .child(div().w_full().max_w(px(960.)).child(view.composer.clone())),
                )
            }
        }
    }

    fn content(&self, cx: &Context<Self>) -> Div {
        let mut area = v_flex()
            .size_full()
            .min_w_0()
            .overflow_hidden()
            .child(self.tab_bar(cx));
        if !self.connected || self.error.is_some() {
            area = area.child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .bg(rgb(0x36282d))
                    .text_color(rgb(0xffbdad))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(self.error.clone().unwrap_or_else(|| self.status.clone())),
                    )
                    .when(self.error.is_some(), |s| {
                        s.child(
                            icon_button("clear-error", IconName::Close, "Dismiss").on_click(
                                cx.listener(|s, _, _, c| {
                                    s.error = None;
                                    c.notify();
                                }),
                            ),
                        )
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
                        action(
                            "go",
                            IconName::ArrowRight,
                            if terminal { "Terminal" } else { "New chat" },
                        )
                        .on_click(cx.listener(|s, _, w, c| s.accept_path(w, c))),
                    )
                    .child(
                        icon_button("cancel-path", IconName::Close, "Cancel")
                            .on_click(cx.listener(|s, _, w, c| s.focus_active(w, c))),
                    ),
            );
        }
        if let Some(id) = self.confirm_archive.clone() {
            area =
                area.child(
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
                        .child(action("archive-yes", IconName::Inbox, "Archive").on_click(
                            cx.listener(move |s, _, _, c| {
                                s.sender.send(json!({"type":"archive","id":id}));
                                s.confirm_archive = None;
                                c.notify();
                            }),
                        ))
                        .child(action("archive-no", IconName::Close, "Cancel").on_click(
                            cx.listener(|s, _, _, c| {
                                s.confirm_archive = None;
                                c.notify();
                            }),
                        )),
                );
        }
        let body = match self.nav.visible.len() {
            0 => self.welcome(false, cx).into_any_element(),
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.content(cx);
        let layout = if self.sidebar_hidden {
            content.into_any_element()
        } else {
            h_resizable("layout")
                .child(
                    resizable_panel()
                        .size(px(272.))
                        .size_range(px(180.)..px(500.))
                        .child(self.sidebar(cx)),
                )
                .child(
                    resizable_panel()
                        .size_range(px(420.)..px(10000.))
                        .child(content),
                )
                .into_any_element()
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(FG))
            .text_size(px(13.))
            .line_height(px(20.))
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
            .on_action(cx.listener(|s, _: &ToggleSidebar, _, c| {
                s.sidebar_hidden = !s.sidebar_hidden;
                c.notify();
            }))
            .on_action(cx.listener(|s, _: &Search, w, c| {
                s.sidebar_hidden = false;
                s.search.update(c, |v, c| v.focus(w, c));
                c.notify();
            }))
            .on_action(cx.listener(|s, _: &Next, w, c| s.cycle(1, w, c)))
            .on_action(cx.listener(|s, _: &Previous, w, c| s.cycle(-1, w, c)))
            .on_action(cx.listener(|s, _: &OpenProjects, w, c| s.open(BOARD, false, w, c)))
            .on_action(|_: &Quit, _, cx| cx.quit())
            .child(layout)
    }
}
