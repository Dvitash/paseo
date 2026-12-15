use super::*;
use crate::style::{BG, FG, HOVER, LINE, SELECTED, SIDE, SOFT, icon};
use gpui_component::{input, tooltip::Tooltip};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) enum Row {
    Folder(usize, Status),
    Agent(usize),
}

// The desktop app picks a swatch by hashing the project view key, not its display name.
pub(super) fn badge(key: &str, name: &str) -> Div {
    const COLORS: [u32; 10] = [
        0x7a6aa8, 0x3d7ea6, 0x388068, 0xa4673a, 0xb05c80, 0x6a70b8, 0x368080, 0xb06260, 0x8f7838,
        0x5179b0,
    ];
    let hash = key.chars().fold(0_u32, |hash, ch| {
        hash.wrapping_mul(31)
            .wrapping_add(ch.encode_utf16(&mut [0; 2])[0] as u32)
    });
    let initial = folder(name.trim())
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_default();
    h_flex()
        .flex_none()
        .size(px(16.))
        .rounded(radius_px(4.))
        .justify_center()
        .bg(rgb(COLORS[hash as usize % COLORS.len()]))
        .text_size(text_px(9.))
        .line_height(text_px(16.))
        .text_color(rgb(0xffffff))
        .child(initial)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Status {
    Idle,
    Unread,
    Running,
    Failed,
    Waiting,
}

impl Status {
    pub(super) fn of(agent: &Value) -> Self {
        match string(agent, "status") {
            "needs_input" | "waiting" | "blocked" | "permission_requested" => Self::Waiting,
            "error" | "failed" => Self::Failed,
            "running" | "working" | "initializing" => Self::Running,
            _ if agent["attention"] == true || agent["workspaceStatus"] == "done" => Self::Unread,
            _ => Self::Idle,
        }
    }

    pub(super) fn mark(self) -> Div {
        let dot = div().size(px(6.)).rounded_full().flex_none();
        match self {
            Self::Waiting => h_flex()
                .size(px(9.))
                .rounded_full()
                .justify_center()
                .bg(rgb(0xf7796d))
                .text_color(rgb(SIDE()))
                .text_size(text_px(8.))
                .line_height(text_px(9.))
                .child("!"),
            Self::Running => div().flex_none().child(spinner("running", 12., 0xf2c94c)),
            Self::Failed => dot.bg(rgb(0xf7796d)),
            Self::Unread => dot.bg(rgb(0x35c264)),
            Self::Idle => dot.bg(rgba(0x7175744d)),
        }
    }

    pub(super) fn corner(self, bg: u32) -> Div {
        let size = 12.;
        let offset = px(2. - size / 2.);
        let corner = h_flex()
            .absolute()
            .right(offset)
            .bottom(offset)
            .size(px(size))
            .rounded_full()
            .justify_center()
            .items_center();
        // The spinner has no disc: it must not hide the logo behind it.
        if self == Self::Running {
            corner.child(self.mark())
        } else {
            corner.bg(rgb(bg)).child(self.mark())
        }
    }
}

fn control(id: &'static str, glyph: &'static str, hint: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .size(px(24.))
        .flex_none()
        .justify_center()
        .rounded(radius_px(6.))
        .cursor_pointer()
        .text_color(rgb(SOFT()))
        .hover(|s| s.bg(rgb(SELECTED())).text_color(rgb(FG())))
        .tooltip(move |w, c| Tooltip::new(hint).build(w, c))
        .child(icon(glyph, 14.))
}

impl Workspace {
    pub(super) fn directory(
        &mut self,
        mut event: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.folders.clear();
        self.project_keys.clear();
        if let Some(workspaces) = event["workspaces"].as_array() {
            for entry in workspaces {
                let cwd = string(entry, "cwd");
                if !cwd.is_empty() && !self.project_keys.contains_key(cwd) {
                    let key = entry["projectViewKey"].as_str().unwrap_or(cwd);
                    self.project_keys.insert(cwd.into(), key.into());
                    let name = entry["name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| folder(cwd));
                    self.folders.push((cwd.into(), name.into()));
                }
            }
        }
        self.order.clear();
        self.children.clear();
        let mut agents = HashMap::new();
        if let Value::Array(entries) = event["agents"].take() {
            for mut agent in entries {
                let id = string(&agent, "id").to_owned();
                let cwd = string(&agent, "cwd");
                // Board chats need agent metadata without a second entry in the workspace list.
                let on_board = agent["verify"] == true;
                if !on_board && !self.project_keys.contains_key(cwd) {
                    self.project_keys.insert(cwd.into(), cwd.into());
                    self.folders.push((cwd.into(), folder(cwd).into()));
                }
                if let Some(tab) = self.tabs.get_mut(&id) {
                    if tab.cwd != cwd {
                        cwd.clone_into(&mut tab.cwd);
                        if let Page::Conversation(view) = &tab.page {
                            view.composer.update(cx, |v, cx| v.set_cwd(cwd, cx));
                        }
                    }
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
                if !on_board {
                    if let Some(parent) = agent["parentId"].as_str() {
                        self.children
                            .entry(parent.into())
                            .or_default()
                            .push(self.order.len());
                    }
                    self.order.push(id.clone());
                }
                agents.insert(id, agent);
            }
        }
        self.agents = agents;
        self.plugins
            .update(cx, |v, cx| v.update_models(&self.agents, &self.models, cx));
        if self.cwd.is_empty() {
            self.cwd = self
                .folders
                .first()
                .map(|entry| entry.0.clone())
                .unwrap_or_else(|| string(&event, "cwd").to_owned());
        }
        self.rebuild_sidebar();
        self.filter(cx);
    }

    fn rebuild_sidebar(&mut self) {
        let mut groups: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut folded: HashMap<&str, Status> = HashMap::new();
        for (ix, id) in self.order.iter().enumerate() {
            let agent = &self.agents[id];
            let cwd = string(agent, "cwd");
            let parent = string(agent, "parentId");
            if self.collapsed.contains(cwd) {
                let status = folded.entry(cwd).or_insert(Status::Idle);
                *status = (*status).max(Status::of(agent));
            } else if !parent.is_empty()
                && self
                    .agents
                    .get(parent)
                    .is_some_and(|a| string(a, "cwd") == cwd && string(a, "parentId").is_empty())
            {
                children.entry(parent).or_default().push(ix);
            } else {
                groups.entry(cwd).or_default().push(ix);
            }
        }
        let mut rows = Vec::with_capacity(self.order.len() + self.folders.len());
        for (ix, (cwd, _)) in self.folders.iter().enumerate() {
            rows.push(Row::Folder(
                ix,
                folded.get(cwd.as_str()).copied().unwrap_or(Status::Idle),
            ));
            for &index in groups.get(cwd.as_str()).into_iter().flatten() {
                rows.push(Row::Agent(index));
                if let Some(nested) = children.get(self.order[index].as_str()) {
                    rows.extend(nested.iter().copied().map(Row::Agent));
                }
            }
        }
        // Chat reordering or a status push doesn't change any measurements. Only
        // invalidate the variable-height list when project boundaries move.
        if rows.len() != self.rows.len()
            || rows
                .iter()
                .zip(&self.rows)
                .any(|(a, b)| matches!(a, Row::Folder(..)) != matches!(b, Row::Folder(..)))
        {
            let top = self.list_scroll.logical_scroll_top();
            self.list_scroll.reset(rows.len());
            self.list_scroll.scroll_to(top);
        }
        self.rows = rows;
    }

    fn project_badge(&self, cwd: &str, name: &str, status: Status, bg: u32) -> Div {
        badge(
            self.project_keys
                .get(cwd)
                .map(String::as_str)
                .unwrap_or(cwd),
            name,
        )
        .relative()
        .when(self.show_status && status != Status::Idle, |s| {
            s.child(status.corner(bg))
        })
    }

    fn sidebar_row(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let row = h_flex()
            .id(("directory", ix))
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .gap(space_px(8.))
            .pl(space_px(8.))
            .pr(space_px(2.))
            .rounded(radius_px(8.))
            .cursor_pointer();
        let outer = div().w_full().px(space_px(8.));
        match self.rows[ix] {
            Row::Folder(index, status) => {
                let (cwd, name) = &self.folders[index];
                let folded = self.collapsed.contains(cwd);
                let path = SharedString::from(cwd.clone());
                let label = path.clone();
                let target = path.clone();
                let menu = path.clone();
                let right_click = path.clone();
                let leading = h_flex()
                    .size(px(16.))
                    .relative()
                    .justify_center()
                    .flex_none()
                    .when(self.show_badges, |s| {
                        s.child(
                            self.project_badge(cwd, name, status, SIDE())
                                .group_hover("project-row", |style| style.opacity(0.)),
                        )
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(1.))
                            .left(px(1.))
                            .size(px(14.))
                            .when(self.show_badges, |s| {
                                s.opacity(0.)
                                    .group_hover("project-row", |style| style.opacity(1.))
                            })
                            .child(if folded {
                                icon("chevron-right", 14.)
                            } else {
                                icon("chevron-down", 14.)
                            }),
                    );
                outer
                    .pb(space_px(4.))
                    .child(
                        row.h(px(40.))
                            .group("project-row")
                            .text_color(rgb(SOFT()))
                            .hover(|s| s.bg(rgb(HOVER())))
                            .tooltip(move |w, c| Tooltip::new(label.clone()).build(w, c))
                            .child(leading)
                            .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                            .child(
                                h_flex()
                                    .gap(space_px(2.))
                                    .flex_none()
                                    .child(
                                        control("new-in-folder", "plus", "New workspace").on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.create(
                                                    target.to_string(),
                                                    false,
                                                    false,
                                                    window,
                                                    cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        control(
                                            "project-actions",
                                            "ellipsis-vertical",
                                            "Project actions",
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.project_menu(&menu, window, cx);
                                            }),
                                        ),
                                    ),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, w, cx| {
                                    this.project_menu(&right_click, w, cx)
                                }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.cwd = path.to_string();
                                if !this.collapsed.remove(path.as_str()) {
                                    this.collapsed.insert(path.to_string());
                                }
                                this.rebuild_sidebar();
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            }
            Row::Agent(index) => {
                let id = &self.order[index];
                let agent = &self.agents[id];
                let active = self.nav.active() == Some(id)
                    && !matches!(self.sidebar_panel, Some("history" | "schedules"));
                let title = SharedString::from(self.title(id));
                let key = SharedString::from(id.clone());
                let menu = key.clone();
                let right_click = key.clone();
                let end_of_group = matches!(self.rows.get(ix + 1), None | Some(Row::Folder(..)));
                outer
                    .pb(space_px(if end_of_group { 14. } else { 2. }))
                    .child(
                        row.h(px(36.))
                            .when(!string(agent, "parentId").is_empty(), |s| {
                                s.pl(space_px(24.))
                            })
                            .when(active, |s| s.bg(rgb(SELECTED())))
                            .text_color(rgba(if active { 0xfafafaff } else { 0xfafafac2 }))
                            .hover(|s| {
                                s.bg(rgb(if active { SELECTED() } else { HOVER() }))
                                    .text_color(rgb(FG()))
                            })
                            .when(self.show_status, |s| {
                                s.child(
                                    h_flex()
                                        .size(px(16.))
                                        .flex_none()
                                        .justify_center()
                                        .child(Status::of(agent).mark()),
                                )
                            })
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .child(
                                control("chat-actions", "ellipsis-vertical", "Workspace actions")
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        cx.stop_propagation();
                                        this.chat_menu(&menu, w, cx);
                                    })),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, _, w, cx| {
                                    this.chat_menu(&right_click, w, cx)
                                }),
                            )
                            .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                                this.open(&key, click.modifiers().shift, window, cx);
                            })),
                    )
                    .into_any_element()
            }
        }
    }

    pub(super) fn sidebar(&self, cx: &Context<Self>) -> Div {
        let shortcut = |action, glyph, title| {
            control(action, glyph, title)
                .size(px(28.))
                .when(self.sidebar_panel == Some(action), |s| {
                    s.bg(rgb(HOVER())).text_color(rgb(FG()))
                })
                .on_click(cx.listener(move |this, _, w, c| this.sidebar_action(action, w, c)))
        };
        let projects = self.projects_enabled();
        let nav = [
            ("new-workspace", "plus", "New workspace"),
            // History stays reachable from Search (Ctrl+K) and Ctrl+Shift+H, not a sidebar row.
            ("search", "search", "Search"),
            ("schedules", "calendar-clock", "Schedules"),
            ("projects", "clipboard-check", "Projects"),
        ];
        v_flex()
            .w_full()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .bg(rgb(SIDE()))
            .border_r_1()
            .border_color(rgb(LINE()))
            .text_color(rgb(SOFT()))
            .child(
                v_flex()
                    .p(space_px(10.))
                    .pb(space_px(7.))
                    .gap(space_px(2.))
                    .flex_none()
                    .border_b_1()
                    .border_color(rgb(LINE()))
                    .children(nav.into_iter().map(|(action, glyph, title)| {
                        h_flex()
                            .id(action)
                            .group("nav-row")
                            .h(px(32.))
                            .px(space_px(8.))
                            .gap(space_px(9.))
                            .text_size(text_px(15.75))
                            .rounded(radius_px(8.))
                            .cursor_pointer()
                            .when(
                                self.sidebar_panel == Some(action) && action != "search",
                                |s| s.bg(rgb(HOVER())).text_color(rgb(FG())),
                            )
                            .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(FG())))
                            .child(icon(glyph, 16.))
                            .child(title)
                            .child(div().flex_1())
                            .child(
                                shortcut_hint(action)
                                    .opacity(0.)
                                    .group_hover("nav-row", |s| s.opacity(1.)),
                            )
                            .on_click(
                                cx.listener(move |this, _, w, c| this.sidebar_action(action, w, c)),
                            )
                    })),
            )
            .when(projects, |s| {
                struct ResizeSplit;
                let workspace = cx.weak_entity();
                let min = px(120.);
                let handle = div()
                    .id("resize-projects-terminals")
                    .absolute()
                    .left_0()
                    .top(-px(4.))
                    .w_full()
                    .h(px(8.))
                    .occlude()
                    .cursor_row_resize()
                    .on_drag(ResizeSplit, move |_, _, _, cx| {
                        let workspace = workspace.clone();
                        cx.new(move |cx| {
                            // Save once when the drag ends, even if released outside.
                            cx.on_release(move |_, cx| {
                                if let Some(workspace) = workspace.upgrade() {
                                    workspace.read(cx).remember();
                                }
                            })
                            .detach();
                            Empty
                        })
                    });
                s.child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .on_drag_move(cx.listener(
                            move |s, drag: &DragMoveEvent<ResizeSplit>, _, c| {
                                let height = drag.bounds.size.height;
                                if height > min * 2. {
                                    let top = drag.event.position.y - drag.bounds.top();
                                    s.sidebar_split = top.clamp(min, height - min) / height;
                                    c.notify();
                                }
                            },
                        ))
                        .child({
                            let mut top = self.projects(cx);
                            top.style().flex_grow = Some(self.sidebar_split);
                            top
                        })
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .h(px(1.))
                                .bg(rgb(LINE()))
                                .child(handle),
                        )
                        .child({
                            let mut bottom = self.terminals(cx);
                            bottom.style().flex_grow = Some(1. - self.sidebar_split);
                            bottom
                        }),
                )
            })
            .when(!projects, |s| {
                s.child(
                    h_flex()
                        .pl(space_px(16.))
                        .pr(space_px(12.))
                        .pt(space_px(2.))
                        .h(px(38.))
                        .flex_none()
                        .justify_between()
                        .text_size(text_px(12.))
                        .child("Workspaces")
                        .child(shortcut("display", "sliders-horizontal", "Display options")),
                )
                .when(self.rows.is_empty(), |s| {
                    s.child(
                        div()
                            .px(space_px(16.))
                            .py(space_px(8.))
                            .child(if self.connected {
                                "No workspaces yet"
                            } else {
                                "Waiting for the daemon"
                            }),
                    )
                })
                .child(
                    list(
                        self.list_scroll.clone(),
                        cx.processor(|this, ix, _, cx| this.sidebar_row(ix, cx)),
                    )
                    .w_full()
                    .min_w_0()
                    .flex_1()
                    .min_h_0(),
                )
            })
            .child(self.meters(cx))
            .child(
                h_flex()
                    .h(px(41.))
                    .gap(space_px(4.))
                    .px(space_px(8.))
                    .flex_none()
                    .border_t_1()
                    .border_color(rgb(LINE()))
                    .child(shortcut("add-project", "folder-plus", "Add a project"))
                    .child(shortcut("usage", "gauge", "Usage"))
                    .child(
                        shortcut("hosts", "server", "Hosts")
                            .when(!self.connected, |s| s.text_color(rgb(0xf7796d))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text_px(12.))
                            .when(!self.connected, |s| s.child(self.status.clone())),
                    )
                    .child(shortcut("help", "circle-help", "Help"))
                    .child(shortcut("settings", "settings", "Settings")),
            )
    }
}

// The command palette and History search the same, already recency-sorted directory.
// Keep their selection and measurements independent from the always-visible project tree.
#[derive(Clone, Copy)]
enum Target {
    Chat(usize),
    Folder(usize),
    Action(usize),
}

fn shortcut_hint(action: &str) -> Div {
    let keys = match action {
        "new-workspace" => "Ctrl+N",
        "projects" => "Ctrl+Shift+P",
        "search" => "Ctrl+K",
        "settings" => "Ctrl+,",
        _ => return div(),
    };
    div()
        .text_color(rgb(SOFT()))
        .text_size(text_px(12.))
        .rounded(radius_px(4.))
        .px(space_px(4.))
        .bg(rgb(SELECTED()))
        .child(keys)
}

const ACTIONS: &[(&str, &str, &str)] = &[
    ("new-workspace", "plus", "New workspace"),
    ("import", "inbox", "Import session"),
    ("history", "history", "History"),
    ("schedules", "calendar-clock", "Schedules"),
    ("settings", "settings", "Settings"),
    ("add-project", "folder-plus", "Add a project"),
    ("doctor", "shield-check", "Developer environment"),
    ("help", "keyboard", "Keyboard shortcuts"),
];

pub(super) struct SearchResults {
    scope: &'static str,
    query: String,
    items: Vec<Target>,
    cursor: Option<usize>,
    scroll: ListState,
}

impl Default for SearchResults {
    fn default() -> Self {
        Self {
            scope: "All",
            query: String::new(),
            items: Vec::new(),
            cursor: None,
            scroll: ListState::new(0, ListAlignment::Top, px(64.)),
        }
    }
}

impl SearchResults {
    pub(super) fn clear(&mut self) {
        self.scope = "All";
        self.query.clear();
        self.items.clear();
        self.cursor = None;
        self.scroll.reset(0);
    }
}

fn timestamp(agent: &Value) -> u64 {
    agent["updatedMs"].as_u64().unwrap_or(0) / 1000
}

fn age(now: u64, agent: &Value) -> String {
    let seconds = now.saturating_sub(timestamp(agent));
    match seconds {
        0..60 => "Just now".into(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
}

fn history_group(now: u64, agent: &Value) -> &'static str {
    match (now / 86400).saturating_sub(timestamp(agent) / 86400) {
        0 => "Today",
        1 => "Yesterday",
        2..=7 => "Previous 7 days",
        8..=30 => "Previous 30 days",
        _ => "Older",
    }
}

impl Workspace {
    pub(super) fn filter(&mut self, cx: &App) {
        let history = self.sidebar_panel == Some("history");
        if !history && self.sidebar_panel != Some("search") {
            return;
        }
        let query = self.search.read(cx).value().trim().to_lowercase();
        let results = &mut self.search_results;
        let changed = query != results.query;
        let matches = |value: &str| query.is_empty() || value.to_lowercase().contains(&query);
        results.items.clear();
        if history || results.scope != "Actions" {
            let recent = !history && query.is_empty() && results.scope == "All";
            let mut paths = HashSet::new();
            for (ix, id) in self.order.iter().enumerate() {
                if recent {
                    if results.items.len() == 3 {
                        break;
                    }
                    if self.nav.active() == Some(id) {
                        continue;
                    }
                }
                let agent = &self.agents[id];
                let cwd = string(agent, "cwd");
                if !history && !query.is_empty() {
                    paths.insert(cwd);
                }
                if matches(string(agent, "title"))
                    || matches(string(agent, "workspaceTitle"))
                    || matches(cwd)
                    || matches(string(agent, "provider"))
                {
                    results.items.push(Target::Chat(ix));
                }
            }
            if !history && !query.is_empty() {
                for (ix, (cwd, name)) in self.folders.iter().enumerate() {
                    if !paths.contains(cwd.as_str()) && (matches(name) || matches(cwd)) {
                        results.items.push(Target::Folder(ix));
                    }
                }
            }
        }
        if !history && results.scope != "Workspaces" {
            for (ix, &(_, _, label)) in ACTIONS.iter().enumerate() {
                if matches(label) {
                    results.items.push(Target::Action(ix));
                }
            }
        }
        results.query = query;
        let top = results.scroll.logical_scroll_top();
        results.scroll.reset(results.items.len());
        if !changed {
            results.scroll.scroll_to(top);
        }
        if changed || results.cursor.is_none_or(|ix| ix >= results.items.len()) {
            results.cursor = (!history && !results.items.is_empty()).then_some(0);
        }
    }

    fn step_result(&mut self, forward: bool, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let results = &mut self.search_results;
        let n = results.items.len();
        if n == 0 {
            return;
        }
        let ix = match results.cursor {
            Some(ix) => (ix + if forward { 1 } else { n - 1 }) % n,
            None if forward => 0,
            None => n - 1,
        };
        results.cursor = Some(ix);
        if results.scroll.bounds_for_item(ix).is_none() {
            results.scroll.scroll_to(ListOffset {
                item_ix: ix,
                offset_in_item: px(0.),
            });
        } else {
            results.scroll.scroll_to_reveal_item(ix);
        }
        cx.notify();
    }

    pub(super) fn search_submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_result(self.search_results.cursor.unwrap_or(0), false, window, cx);
    }

    fn choose_result(
        &mut self,
        ix: usize,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(&target) = self.search_results.items.get(ix) else {
            return;
        };
        match target {
            Target::Chat(index) => self.open(&self.order[index].clone(), split, window, cx),
            Target::Folder(index) => {
                self.create(self.folders[index].0.clone(), false, split, window, cx)
            }
            Target::Action(index) => {
                self.dismiss(window, cx);
                self.sidebar_action(ACTIONS[index].0, window, cx);
            }
        }
    }

    fn result_list(&self, history: bool, cx: &Context<Self>) -> Div {
        let results = &self.search_results;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .when(results.items.is_empty(), |s| {
                s.child(
                    div()
                        .px(space_px(16.))
                        .py(space_px(12.))
                        .text_color(rgb(SOFT()))
                        .child(if history && results.query.is_empty() {
                            "No history yet"
                        } else {
                            "No results"
                        }),
                )
            })
            .child(
                list(
                    results.scroll.clone(),
                    cx.processor(move |this, ix, _, cx| this.result_row(ix, history, now, cx)),
                )
                .w_full()
                .min_h_0()
                .flex_1(),
            )
    }

    fn result_row(&self, ix: usize, history: bool, now: u64, cx: &Context<Self>) -> AnyElement {
        let results = &self.search_results;
        let previous = ix.checked_sub(1).map(|i| results.items[i]);
        let mut block = v_flex().w_full().min_w_0().text_color(rgb(SOFT()));
        let row = h_flex()
            .id(("match", ix))
            .w_full()
            .cursor_pointer()
            .text_color(rgb(FG()))
            .when(results.cursor == Some(ix), |s| s.bg(rgb(0x2b2e2d)))
            .on_mouse_move(cx.listener(move |this, _, _, c| {
                if this.search_results.cursor != Some(ix) {
                    this.search_results.cursor = Some(ix);
                    c.notify();
                }
            }))
            .on_click(cx.listener(move |this, ev: &ClickEvent, w, c| {
                this.choose_result(ix, ev.modifiers().shift, w, c)
            }));
        match results.items[ix] {
            Target::Chat(index) if history => {
                let id = &self.order[index];
                let agent = &self.agents[id];
                let group = history_group(now, agent);
                if !matches!(previous, Some(Target::Chat(i)) if history_group(now, &self.agents[&self.order[i]]) == group) {
                    block = block.child(h_flex().h(px(36.)).px(space_px(12.)).child(group));
                }
                let title = SharedString::from(self.title(id));
                let provider = string(agent, "provider");
                block.child(row.h(px(36.)).px(space_px(12.)).rounded(radius_px(8.)).text_color(rgb(SOFT()))
                    .child(h_flex().w(relative(0.45)).pr(space_px(12.)).min_w_0().gap(space_px(8.)).overflow_hidden()
                        .child(div().min_w_0().max_w(relative(0.56)).truncate().text_color(rgb(FG())).child(title))
                        .child(icon("chevron-right", 10.))
                        .when(provider == "codex", |s| s.child(icon("codex", 14.)))
                        .when(provider == "claude", |s| s.child(icon("claude", 14.)))
                        .child(div().min_w_0().flex_1().truncate().child(string(agent,"title").to_owned())))
                    .child(div().w(relative(0.22)).pr(space_px(12.)).truncate().child(folder(string(agent, "cwd")).to_owned()))
                    .child(div().flex_1().min_w_0().pr(space_px(12.)).truncate().child(self.hostname.clone()))
                    .child(div().flex_none().child(age(now, agent))))
            }
            Target::Action(index) => {
                if !matches!(previous, Some(Target::Action(_))) {
                    block = block.child(h_flex().when(ix > 0, |s| s.mt(space_px(16.)).border_t_1().border_color(rgb(LINE())))
                        .h(px(33.)).px(space_px(16.)).text_size(text_px(12.)).child("Actions"));
                }
                let (action, glyph, title) = ACTIONS[index];
                block.child(row.h(px(32.)).px(space_px(16.)).gap(space_px(12.)).child(icon(glyph, 16.).text_color(rgb(SOFT()))).child(title).child(div().flex_1()).child(shortcut_hint(action)))
            }
            target => {
                if ix == 0 {
                    block = block.child(h_flex().h(px(36.)).px(space_px(16.)).text_size(text_px(12.))
                        .child(if results.scope == "All" && results.query.is_empty() { "Recent workspaces" } else { "Workspaces" }));
                }
                let (cwd, title, detail, status) = match target {
                    Target::Chat(index) => {
                        let id = &self.order[index];
                        let agent = &self.agents[id];
                        let cwd = string(agent, "cwd");
                        (cwd, self.title(id), format!("{} · {}", folder(cwd), age(now, agent)), Status::of(agent))
                    }
                    Target::Folder(index) => {
                        let (cwd, name) = &self.folders[index];
                        (cwd.as_str(), name.clone(), cwd.clone(), Status::Idle)
                    }
                    Target::Action(_) => unreachable!(),
                };
                block.child(row.h(px(46.)).px(space_px(16.)).py(space_px(6.)).gap(space_px(12.)).items_start()
                    .child(div().pt(space_px(1.)).child(self.project_badge(cwd, folder(cwd), status, BG())))
                    .child(v_flex().min_w_0().flex_1().child(div().line_height(text_px(18.)).truncate().child(title))
                        .child(div().text_color(rgb(SOFT())).text_size(text_px(12.)).line_height(text_px(16.)).truncate().child(detail))))
            }
        }.into_any_element()
    }

    fn search_input(&self, history: bool, cx: &Context<Self>) -> Div {
        h_flex()
            .w_full()
            .flex_none()
            .gap(space_px(8.))
            .capture_action(cx.listener(|this, _: &input::MoveUp, _, c| this.step_result(false, c)))
            .capture_action(
                cx.listener(|this, _: &input::MoveDown, _, c| this.step_result(true, c)),
            )
            .capture_action(cx.listener(|this, _: &input::Escape, w, c| {
                c.stop_propagation();
                this.dismiss(w, c);
            }))
            .when(history, |s| {
                s.h(px(32.))
                    .max_w(px(420.))
                    .px(space_px(12.))
                    .bg(rgb(SELECTED()))
                    .rounded(radius_px(8.))
                    .child(icon("search", 14.))
            })
            .when(!history, |s| {
                s.h(px(49.))
                    .px(space_px(16.))
                    .border_b_1()
                    .border_color(rgb(LINE()))
            })
            .child(
                div().min_w_0().flex_1().child(
                    Input::new(&self.search)
                        .appearance(false)
                        .px_0()
                        .text_size(text_px(14.))
                        .text_color(rgb(FG())),
                ),
            )
    }

    pub(super) fn history(&self, cx: &Context<Self>) -> Div {
        v_flex()
            .size_full()
            .min_h_0()
            .px(space_px(24.))
            .pt(space_px(16.))
            .gap(space_px(14.))
            .bg(rgb(BG()))
            .text_color(rgb(SOFT()))
            .child(self.search_input(true, cx))
            .child(self.result_list(true, cx))
    }

    pub(super) fn search_overlay(&self, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("search-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .bg(rgba(0x00000080))
            .flex()
            .justify_center()
            .items_start()
            .pt(space_px(48.))
            .px(space_px(16.))
            .pb(space_px(16.))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(640.))
                    .h_full()
                    .max_h(px(560.))
                    .min_h_0()
                    .overflow_hidden()
                    .bg(rgb(BG()))
                    .text_color(rgb(SOFT()))
                    .border_1()
                    .border_color(rgb(LINE()))
                    .rounded(radius_px(8.))
                    .shadow_xl()
                    .on_mouse_down_out(cx.listener(|this, _, w, c| this.dismiss(w, c)))
                    .child(self.search_input(false, cx))
                    .child(
                        h_flex()
                            .px(space_px(16.))
                            .h(px(44.))
                            .flex_none()
                            .gap(space_px(4.))
                            .text_size(text_px(12.))
                            .children(["All", "Workspaces", "Actions"].into_iter().map(|scope| {
                                h_flex()
                                    .id(scope)
                                    .h(px(24.))
                                    .px(space_px(9.))
                                    .cursor_pointer()
                                    .rounded_full()
                                    .when(self.search_results.scope == scope, |s| {
                                        s.bg(rgb(0x434645)).text_color(rgb(FG()))
                                    })
                                    .hover(|s| s.text_color(rgb(FG())))
                                    .child(scope)
                                    .on_click(cx.listener(move |this, _, w, c| {
                                        this.search_results.clear();
                                        this.search_results.scope = scope;
                                        this.filter(c);
                                        this.search.update(c, |input, c| input.focus(w, c));
                                        c.notify();
                                    }))
                            })),
                    )
                    .child(self.result_list(false, cx)),
            )
    }
}
