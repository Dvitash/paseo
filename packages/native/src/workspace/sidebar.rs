use super::*;
use gpui_component::Sizable;

pub(super) enum Row {
    Folder(usize),
    Agent(String),
}

pub(super) fn dot(status: &str) -> Div {
    let color = match status {
        "running" | "working" | "initializing" => GREEN,
        "error" | "failed" => 0xf8878a,
        "needs_input" | "waiting" | "blocked" | "permission_requested" => 0xffc876,
        "idle" | "completed" => ACCENT,
        _ => 0x687385,
    };
    div().flex_none().size(px(7.)).rounded_full().bg(rgb(color))
}

impl Workspace {
    pub(super) fn directory(
        &mut self,
        mut event: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut seen = HashSet::new();
        self.folders.clear();
        if let Some(workspaces) = event["workspaces"].as_array() {
            for entry in workspaces {
                let cwd = string(entry, "cwd");
                if !cwd.is_empty() && seen.insert(cwd.to_owned()) {
                    // A daemon workspace's title often repeats its first conversation.
                    self.folders.push((cwd.into(), folder(cwd).into()));
                }
            }
        }
        self.order.clear();
        let mut agents = HashMap::new();
        if let Value::Array(entries) = event["agents"].take() {
            for mut agent in entries {
                let id = string(&agent, "id").to_owned();
                let cwd = string(&agent, "cwd");
                if seen.insert(cwd.to_owned()) {
                    self.folders.push((cwd.into(), folder(cwd).into()));
                }
                if let Some(tab) = self.tabs.get_mut(&id) {
                    tab.cwd = cwd.into();
                    if self.nav.active() == Some(&id) {
                        self.cwd.clone_from(&tab.cwd);
                    }
                }
                agent["type"] = "agent".into();
                if self.agents.get(&id) != Some(&agent)
                    && let Some(Tab {
                        page: Page::Conversation(view),
                        ..
                    }) = self.tabs.get(&id)
                {
                    view.composer
                        .update(cx, |v, cx| v.event(&agent, window, cx));
                }
                self.order.push(id.clone());
                agents.insert(id, agent);
            }
        }
        self.agents = agents;
        if self.cwd.is_empty() {
            self.cwd = self
                .folders
                .first()
                .map(|entry| entry.0.clone())
                .unwrap_or_else(|| string(&event, "cwd").to_owned());
        }
        self.filter(cx);
    }

    pub(super) fn filter(&mut self, cx: &App) {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut groups: HashMap<&str, Vec<&String>> = HashMap::new();
        let mut children: HashMap<&str, Vec<&String>> = HashMap::new();
        for id in &self.order {
            let agent = &self.agents[id];
            let cwd = string(agent, "cwd");
            let parent = string(agent, "parentId");
            if query.is_empty()
                && !parent.is_empty()
                && self
                    .agents
                    .get(parent)
                    .is_some_and(|a| string(a, "cwd") == cwd && string(a, "parentId").is_empty())
            {
                children.entry(parent).or_default().push(id);
            } else if query.is_empty()
                || string(agent, "title").to_lowercase().contains(&query)
                || cwd.to_lowercase().contains(&query)
            {
                groups.entry(cwd).or_default().push(id);
            }
        }
        self.rows.clear();
        for (ix, (cwd, name)) in self.folders.iter().enumerate() {
            let entries = groups.get(cwd.as_str());
            if entries.is_none()
                && !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !cwd.to_lowercase().contains(&query)
            {
                continue;
            }
            self.rows.push(Row::Folder(ix));
            if self.collapsed.contains(cwd) && query.is_empty() {
                continue;
            }
            for &id in entries.into_iter().flatten() {
                self.rows.push(Row::Agent(id.clone()));
                if let Some(nested) = children.get(id.as_str()) {
                    self.rows
                        .extend(nested.iter().map(|&key| Row::Agent(key.clone())));
                }
            }
        }
    }

    fn sidebar_row(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let row = h_flex()
            .id(("directory", ix))
            .w_full()
            .overflow_hidden()
            .h(px(33.))
            .gap_2()
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(HOVER)));
        match &self.rows[ix] {
            Row::Folder(index) => {
                let (cwd, name) = &self.folders[*index];
                let folded =
                    self.collapsed.contains(cwd) && self.search.read(cx).value().is_empty();
                let path = cwd.clone();
                let target = cwd.clone();
                let label = cwd.clone();
                row.text_color(rgb(0xc1c9d6))
                    .tooltip(move |w, c| {
                        gpui_component::tooltip::Tooltip::new(label.clone()).build(w, c)
                    })
                    .child(
                        Icon::new(if folded {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size(px(13.))
                        .text_color(rgb(SOFT)),
                    )
                    .child(
                        Icon::new(IconName::Folder)
                            .size(px(15.))
                            .text_color(rgb(if self.cwd == *cwd { ACCENT } else { SOFT })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name.clone()),
                    )
                    .child(
                        super::views::icon_button(
                            "new-in-folder",
                            IconName::Plus,
                            "Start a chat here",
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.create(target.clone(), false, false, window, cx);
                            },
                        )),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cwd.clone_from(&path);
                        if !this.collapsed.remove(&path) {
                            this.collapsed.insert(path.clone());
                        }
                        this.filter(cx);
                        cx.notify();
                    }))
                    .into_any_element()
            }
            Row::Agent(id) => {
                let agent = &self.agents[id];
                let active = self.nav.active() == Some(id);
                let id = id.clone();
                let title = self.title(&id);
                row.tooltip(move |w, c| {
                    gpui_component::tooltip::Tooltip::new(title.clone()).build(w, c)
                })
                .pl(px(if string(agent, "parentId").is_empty() {
                    30.
                } else {
                    46.
                }))
                .bg(if active {
                    rgb(0x26384e).into()
                } else {
                    gpui::transparent_black()
                })
                .text_color(rgb(if active { 0xcfe4ff } else { 0xb4bdcc }))
                .child(dot(string(agent, "status")))
                .child(div().flex_1().min_w_0().truncate().child(self.title(&id)))
                .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                    this.open(&id, click.modifiers().shift, window, cx);
                }))
                .into_any_element()
            }
        }
    }

    pub(super) fn sidebar(&self, cx: &Context<Self>) -> Div {
        let project = self.nav.active() == Some(BOARD);
        let list = uniform_list(
            "directory",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|ix| this.sidebar_row(ix, cx)).collect()
            }),
        )
        .track_scroll(self.list_scroll.clone())
        .w_full()
        .min_w_0()
        .px_2()
        .flex_1()
        .min_h_0();
        v_flex()
            .size_full()
            .bg(rgb(SIDE))
            .border_r_1()
            .border_color(rgb(LINE))
            .child(
                h_flex()
                    .h(px(48.))
                    .px_4()
                    .gap_2()
                    .flex_none()
                    .child(brand())
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child("Paseo"),
                    )
                    .child(div().flex_1())
                    .child(
                        super::views::icon_button(
                            "add-folder",
                            IconName::FolderOpen,
                            "Open a folder on the daemon",
                        )
                        .on_click(cx.listener(|s, _, w, c| s.ask_path(false, w, c))),
                    )
                    .child(
                        super::views::icon_button(
                            "hide",
                            IconName::PanelLeftClose,
                            "Hide sidebar   Ctrl Shift B",
                        )
                        .on_click(cx.listener(|s, _, _, c| {
                            s.sidebar_hidden = true;
                            c.notify();
                        })),
                    ),
            )
            .child(
                div().px_3().py_1().child(
                    Input::new(&self.search)
                        .small()
                        .prefix(Icon::new(IconName::Search).size(px(14.)))
                        .cleanable(true),
                ),
            )
            .child(
                h_flex()
                    .id("projects")
                    .cursor_pointer()
                    .h(px(34.))
                    .gap_2()
                    .mx_2()
                    .mt_2()
                    .px_2()
                    .rounded_md()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .when(project, |s| s.bg(rgb(0x26384e)))
                    .child(
                        Icon::new(IconName::LayoutDashboard)
                            .size(px(16.))
                            .text_color(rgb(ACCENT)),
                    )
                    .child("Projects")
                    .child(div().flex_1())
                    .child(div().text_color(rgb(SOFT)).text_xs().child("Ctrl Shift P"))
                    .on_click(cx.listener(|s, _, w, c| s.open(BOARD, false, w, c))),
            )
            .child(
                h_flex()
                    .px_4()
                    .h(px(36.))
                    .mt_1()
                    .text_color(rgb(SOFT))
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .justify_between()
                    .child("Workspaces")
                    .child(
                        super::views::icon_button("refresh", IconName::Redo2, "Refresh workspaces")
                            .on_click(
                                cx.listener(|s, _, _, _| s.sender.send(json!({"type":"refresh"}))),
                            ),
                    ),
            )
            .when(self.rows.is_empty(), |s| {
                s.child(
                    div()
                        .px_4()
                        .pt_2()
                        .text_color(rgb(SOFT))
                        .child(if !self.connected {
                            "Waiting for the daemon"
                        } else if self.agents.is_empty() {
                            "No chats yet"
                        } else {
                            "No matching chats"
                        }),
                )
            })
            .child(list)
            .child(
                v_flex()
                    .flex_none()
                    .p_3()
                    .gap_1()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .text_color(rgb(SOFT))
                    .text_xs()
                    .when(!self.stats.is_empty(), |s| {
                        s.child(div().truncate().child(self.stats.clone()))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .child(dot(if self.connected { "running" } else { "error" }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(if self.connected {
                                        "Connected".into()
                                    } else {
                                        self.status.clone()
                                    }),
                            )
                            .child(match self.agents.len() {
                                1 => "1 chat".into(),
                                count => format!("{count} chats"),
                            }),
                    ),
            )
    }
}

pub(super) fn brand() -> Div {
    h_flex().gap(px(3.)).items_end().h(px(19.)).children(
        [10., 19., 15.]
            .into_iter()
            .enumerate()
            .map(|(index, height)| {
                div()
                    .w(px(4.))
                    .h(px(height))
                    .rounded_full()
                    .bg(rgb([0x6694f9, 0x90bdff, 0x58d5b0][index]))
            }),
    )
}
