mod adhoc;
mod controls;
mod meters;
mod navigation;
mod projects;
mod queue;
#[cfg(target_os = "linux")]
pub(crate) mod reload;
mod sidebar;
mod tracks;
mod views;

use crate::style::px;
use crate::{
    bridge::{self, Sender},
    chat::Chat,
    composer::{Composer, ModelCatalog, PickerHost},
    explorer::Explorer,
    plugins::{PluginAction, Plugins},
    schedules::Schedules,
    style::*,
    terminal::Terminal,
};
use gpui::{prelude::*, *};
use gpui_component::{
    h_flex,
    input::{Input, InputEvent, InputState},
    resizable::{h_resizable, resizable_panel},
    v_flex,
};
use navigation::Navigation;
use serde::Deserialize;
use serde_json::{Value, json};
use sidebar::Row;
use std::{
    collections::{HashMap, HashSet},
    env,
    path::Path,
    time::Instant,
};

const BOARD: &str = "paseo:projects";

actions!(
    paseo,
    [
        NewWorkspace,
        FocusComposer,
        ToggleExplorer,
        Settings,
        History,
        NewChat,
        NewTerminal,
        CloseTab,
        Split,
        ToggleSidebar,
        Search,
        Next,
        Previous,
        OpenProjects,
        NextEntry,
        PreviousEntry,
        Jump1,
        Jump2,
        Jump3,
        Jump4,
        Jump5,
        Jump6,
        Jump7,
        Jump8,
        Jump9,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        Quit
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-n", NewWorkspace, Some("!Terminal")),
        KeyBinding::new("ctrl-l", FocusComposer, Some("!Terminal")),
        KeyBinding::new("alt-p", crate::composer::OpenModelPicker, Some("!Terminal")),
        KeyBinding::new("ctrl-,", Settings, None),
        KeyBinding::new("ctrl-shift-h", History, None),
        KeyBinding::new("ctrl-shift-e", ToggleExplorer, None),
        KeyBinding::new("ctrl-shift-a", NewChat, None),
        KeyBinding::new("ctrl-shift-t", NewTerminal, None),
        KeyBinding::new("alt-w", CloseTab, None),
        KeyBinding::new("ctrl-\\", Split, None),
        KeyBinding::new("ctrl-shift-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-k", Search, Some("!Terminal")),
        KeyBinding::new("ctrl-tab", Next, None),
        KeyBinding::new("ctrl-shift-tab", Previous, None),
        KeyBinding::new("ctrl-shift-p", OpenProjects, None),
        KeyBinding::new("alt-up", PreviousEntry, None),
        KeyBinding::new("alt-down", NextEntry, None),
        KeyBinding::new("alt-1", Jump1, None),
        KeyBinding::new("alt-2", Jump2, None),
        KeyBinding::new("alt-3", Jump3, None),
        KeyBinding::new("alt-4", Jump4, None),
        KeyBinding::new("alt-5", Jump5, None),
        KeyBinding::new("alt-6", Jump6, None),
        KeyBinding::new("alt-7", Jump7, None),
        KeyBinding::new("alt-8", Jump8, None),
        KeyBinding::new("alt-9", Jump9, None),
        KeyBinding::new("ctrl-+", ZoomIn, Some("!Terminal")),
        KeyBinding::new("ctrl-=", ZoomIn, Some("!Terminal")),
        KeyBinding::new("ctrl-add", ZoomIn, Some("!Terminal")),
        KeyBinding::new("ctrl--", ZoomOut, Some("!Terminal")),
        KeyBinding::new("ctrl-subtract", ZoomOut, Some("!Terminal")),
        KeyBinding::new("ctrl-0", ResetZoom, Some("!Terminal")),
        KeyBinding::new("ctrl-q", Quit, Some("!Terminal")),
    ]);
}

fn string<'a>(event: &'a Value, key: &str) -> &'a str {
    event[key].as_str().unwrap_or_default()
}

fn folder(cwd: &str) -> &str {
    Path::new(cwd)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(cwd)
}

struct Conversation {
    composer: Entity<Composer>,
    chat: Option<Entity<Chat>>,
    resume: Value,
    tracks: tracks::Tracks,
}

enum Page {
    Conversation(Conversation),
    Terminal(Entity<Terminal>),
    Projects,
}

struct Tab {
    cwd: String,
    page: Page,
}

struct Hub {
    repo: String,
    agent: Option<String>,
    error: Option<String>,
}

pub struct Workspace {
    #[cfg(target_os = "linux")]
    reload: reload::Pending,
    sender: Sender,
    focus: FocusHandle,
    nav: Navigation,
    trail: navigation::Trail,
    tabs: HashMap<String, Tab>,
    serial: u64,
    cwd: String,
    connected: bool,
    status: String,
    error: Option<String>,
    confirm_archive: Option<String>,
    plugins: Entity<Plugins>,
    asks: HashMap<String, Entity<crate::chat::AskView>>,
    slice_prompt: Option<Entity<crate::plugins::SlicePrompt>>,
    pub(crate) viewer: Option<Entity<crate::preview::Viewer>>,
    board_visible: bool,
    orchestrator_ratio: f32,
    sidebar_split: f32,
    hub: Option<Hub>,
    board_chat: Option<String>,
    watching: Vec<String>,
    stats: Value,
    strip_usage: Value,
    strip_updated: Instant,
    strip_error: Option<String>,
    meters_open: bool,
    board_allowed: bool,
    look_allowed: bool,
    prefer_projects: bool,
    project_strip: Value,
    project_filter: Option<&'static str>,
    doctor: controls::Doctor,
    project_scroll: ScrollHandle,
    adhoc: Value,
    adhoc_scroll: UniformListScrollHandle,
    row_order: Vec<String>,
    pty_tabs: HashMap<String, String>,
    agents: HashMap<String, Value>,
    children: HashMap<String, Vec<usize>>,
    track_panel: Option<tracks::Panel>,
    order: Vec<String>,
    folders: Vec<(String, String)>,
    models: Value,
    search: Entity<InputState>,
    path: Entity<InputState>,
    path_for_terminal: Option<bool>,
    sidebar_hidden: bool,
    collapsed: HashSet<String>,
    rows: Vec<Row>,
    list_scroll: ListState,
    explorer: Entity<Explorer>,
    explorer_open: bool,
    schedules: Entity<Schedules>,
    sidebar_panel: Option<&'static str>,
    menu_target: String,
    menu_pos: Point<Pixels>,
    show_badges: bool,
    alt_held: bool,
    show_status: bool,
    hostname: String,
    usage: Value,
    new_workspace: Option<String>,
    search_results: sidebar::SearchResults,
    project_keys: HashMap<String, String>,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (sender, events) = bridge::connect();
        let plugins = cx.new(|cx| Plugins::new(sender.clone(), window, cx));
        let explorer = cx.new(|_| Explorer::new(sender.clone()));
        let schedules = cx.new(|cx| Schedules::new(sender.clone(), window, cx));
        cx.observe_in(&plugins, window, |this, plugins, window, cx| {
            this.sync_asks(window, cx);
            if this.slice_prompt != plugins.read(cx).slice_prompt {
                this.slice_prompt = plugins.read(cx).slice_prompt.clone();
                cx.notify();
            }
            if this.nav.active() == Some(BOARD) {
                this.record_visit(cx);
            }
            if this.bind_project(window, cx) {
                if this.board_visible {
                    if this.nav.active() == Some(BOARD)
                        && this.sidebar_panel.is_none()
                        && this.viewer.is_none()
                    {
                        this.focus.focus(window);
                    }
                    this.sync_visible();
                }
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&plugins, window, |this, _, action, window, cx| {
            if !this.board_visible {
                return;
            }
            match action {
                PluginAction::OpenAgent(id) => this.show_board_chat(id, window, cx),
                PluginAction::NewChat(cwd) => this.new_board_chat(cwd, window, cx),
            }
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&search, window, |this, _, event, window, cx| match event {
            InputEvent::Change => {
                this.filter(cx);
                this.list_scroll.scroll_to(ListOffset::default());
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.search_submit(window, cx),
            _ => {}
        })
        .detach();
        let path =
            cx.new(|cx| InputState::new(window, cx).placeholder("Absolute path on the daemon"));
        cx.subscribe_in(&path, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.accept_path(window, cx);
            }
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window);
        cx.spawn_in(window, async move |view, cx| {
            while let Ok(event) = events.recv().await {
                if view
                    .update_in(cx, |view, window, cx| {
                        view.receive(event, window, cx);
                        for _ in 0..31 {
                            let Ok(next) = events.try_recv() else { break };
                            view.receive(next, window, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            #[cfg(target_os = "linux")]
            reload: Default::default(),
            sender,
            focus,
            plugins,
            viewer: None,
            slice_prompt: None,
            search,
            path,
            nav: Navigation::default(),
            trail: navigation::Trail::default(),
            tabs: HashMap::new(),
            serial: 0,
            cwd: env::var("PASEO_CWD").unwrap_or_default(),
            connected: false,
            status: "Connecting…".into(),
            error: None,
            confirm_archive: None,
            board_visible: false,
            asks: HashMap::new(),
            orchestrator_ratio: 0.36,
            sidebar_split: 0.5,
            hub: None,
            board_chat: None,
            watching: Vec::new(),
            stats: Value::Null,
            strip_usage: Value::Null,
            strip_updated: Instant::now(),
            strip_error: None,
            meters_open: false,
            board_allowed: false,
            look_allowed: false,
            prefer_projects: true,
            project_strip: Value::Null,
            project_filter: None,
            doctor: Default::default(),
            project_scroll: ScrollHandle::new(),
            adhoc: Value::Null,
            adhoc_scroll: UniformListScrollHandle::default(),
            row_order: Vec::new(),
            pty_tabs: HashMap::new(),
            agents: HashMap::new(),
            children: HashMap::new(),
            track_panel: None,
            order: Vec::new(),
            folders: Vec::new(),
            models: Value::Null,
            path_for_terminal: None,
            sidebar_hidden: false,
            collapsed: HashSet::new(),
            rows: Vec::new(),
            list_scroll: ListState::new(0, ListAlignment::Top, px(96.)),
            explorer,
            explorer_open: false,
            schedules,
            sidebar_panel: None,
            menu_target: String::new(),
            menu_pos: Point::default(),
            show_badges: true,
            alt_held: false,
            show_status: true,
            hostname: String::new(),
            usage: Value::Null,
            new_workspace: None,
            search_results: Default::default(),
            project_keys: HashMap::new(),
        }
    }

    fn receive(&mut self, mut event: Value, window: &mut Window, cx: &mut Context<Self>) {
        let kind = string(&event, "type");
        let id = string(&event, "id");
        match kind {
            "status" => {
                self.connected = event["connected"] == true;
                self.status = string(&event, "message").to_owned();
                if self.connected {
                    self.error = None;
                    #[cfg(target_os = "linux")]
                    if std::mem::take(&mut self.reload.reconnecting) {
                        self.sync_visible();
                        if let Some(state) = self.reload.explorer.take()
                            && self.explorer_open
                        {
                            self.explorer
                                .update(cx, |view, cx| view.restore(&self.cwd, state, cx));
                        } else {
                            self.sync_explorer(cx);
                        }
                    }
                }
            }
            "directory" => {
                self.hostname = string(&event, "hostname").to_owned();
                #[cfg(target_os = "linux")]
                let ready = event["ready"] == true;
                self.directory(event, window, cx);
                #[cfg(target_os = "linux")]
                if ready {
                    self.reload.directory_ready = true;
                    if let Some(top) = self.reload.list.take() {
                        self.list_scroll.scroll_to(top);
                    }
                }
            }
            "usage" => self.usage = event,
            "alert.open" => self.open_alert(&event, window, cx),
            "subagents" | "background" | "queue" => {
                let Some(Tab {
                    page: Page::Conversation(view),
                    ..
                }) = self.tabs.get_mut(id)
                else {
                    return;
                };
                if kind == "queue" {
                    view.tracks.queue = queue::Queue::new(&event);
                } else {
                    let target = if kind == "subagents" {
                        &mut view.tracks.subagents
                    } else {
                        &mut view.tracks.background
                    };
                    if let Value::Array(items) = event["items"].take() {
                        *target = items;
                    }
                }
            }
            "subagent.detail" => {
                if self.active_chat_id() == Some(id)
                    && let Some(tracks::Panel::Detail(child, text)) = &mut self.track_panel
                    && child.as_str() == string(&event, "subagentId")
                {
                    *text = Some(string(&event, "text").to_owned());
                }
            }
            // The composer's steer band and the answer to its forced send.
            "steer" | "forced" => {
                if let Some(Tab {
                    page: Page::Conversation(v),
                    ..
                }) = self.tabs.get(id)
                {
                    v.composer.update(cx, |v, cx| v.event(&event, window, cx));
                }
                return;
            }
            "voice.state" => {
                if let Some(Tab {
                    page: Page::Conversation(v),
                    ..
                }) = self.tabs.get(id)
                {
                    v.composer.update(cx, |v, cx| v.event(&event, window, cx));
                }
                return;
            }
            "forkDraft" => {
                let Some(agent) = self.agents.get(id).cloned() else {
                    return;
                };
                if self.board_chat.as_deref() == Some(id) || self.docked_agent() == Some(id) {
                    self.new_board_chat(string(&agent, "cwd"), window, cx);
                } else if self.nav.active() == Some(id) {
                    self.create(string(&agent, "cwd").into(), false, false, window, cx);
                } else {
                    return;
                }
                if let Some(view) = self.active_conversation() {
                    view.composer.update(cx, |v, cx| {
                        v.event(&agent, window, cx);
                        v.attach_context(event["attachment"].clone(), cx)
                    });
                }
            }
            _ if kind.starts_with("explorer.") => {
                self.explorer.update(cx, |v, cx| v.event(&event, cx));
                return;
            }
            _ if kind.starts_with("schedules.") => {
                self.schedules.update(cx, |v, cx| v.event(&event, cx));
                return;
            }
            "layout" if self.tabs.is_empty() => self.restore(&event, window, cx),
            "archived" => {
                if let Some(hub) = &mut self.hub
                    && hub.agent.as_deref() == Some(id)
                {
                    hub.agent = None;
                    hub.error = Some("Orchestrator archived.".into());
                }
                self.close(id, window, cx);
            }
            "models" => {
                let Ok(catalog) = ModelCatalog::deserialize(&event) else {
                    return;
                };
                let catalog = std::rc::Rc::new(catalog);
                for tab in self.tabs.values() {
                    if let Page::Conversation(view) = &tab.page {
                        view.composer
                            .update(cx, |v, cx| v.set_catalog(catalog.clone(), cx));
                    }
                }
                self.models = event;
                self.plugins.update(cx, |v, cx| {
                    if let Some(prompt) = &v.slice_prompt {
                        prompt.update(cx, |s, cx| s.set_catalog(catalog.clone(), cx));
                    }
                    v.models = catalog;
                    v.update_models(&self.agents, &self.models, cx);
                });
                return;
            }
            "models.refreshed" => {
                for tab in self.tabs.values() {
                    if let Page::Conversation(view) = &tab.page {
                        view.composer.update(cx, |v, cx| v.refreshed(cx));
                    }
                }
                if let Some(prompt) = &self.slice_prompt {
                    prompt.update(cx, |s, cx| s.refreshed(cx));
                }
                return;
            }
            "created" => {
                let agent = string(&event, "agentId");
                let Some(tab) = self.tabs.get(id) else { return };
                let Page::Conversation(view) = &tab.page else {
                    return;
                };
                let draft = view.chat.is_none();
                if self.board_chat.as_deref() == Some(id) {
                    if !draft {
                        view.composer
                            .update(cx, |v, cx| v.event(&event, window, cx));
                    }
                    self.show_board_chat(agent, window, cx);
                } else if draft && self.tabs.contains_key(agent) {
                    self.close(id, window, cx);
                    self.open(agent, false, window, cx);
                } else if draft {
                    let cwd = tab.cwd.clone();
                    let view = self.conversation(agent, &cwd, false, window, cx);
                    self.tabs.remove(id);
                    self.tabs.insert(agent.into(), view);
                    self.trail.replace_draft(id, agent);
                    for key in self.nav.tabs.iter_mut().chain(&mut self.nav.visible) {
                        if key == id {
                            *key = agent.into();
                        }
                    }
                    if self.nav.active() == Some(agent) {
                        self.focus_active(window, cx);
                    } else {
                        self.sync_visible();
                    }
                } else {
                    view.composer
                        .update(cx, |v, cx| v.event(&event, window, cx));
                    if self.docked_agent() == Some(id) && self.board_chat.is_none() {
                        self.show_board_chat(agent, window, cx);
                    } else if event["fork"] == true && self.nav.tabs.iter().any(|tab| tab == id) {
                        self.ensure_tab(agent, window, cx);
                        if self.nav.fork(id, agent) {
                            self.focus_active(window, cx);
                        } else {
                            self.remember();
                        }
                    } else if self.nav.active() == Some(id) {
                        self.open(agent, true, window, cx);
                    }
                }
            }
            "error" | "history" | "rows" | "permissions" | "plugin.look" | "attachment.file"
            | "sessions" | "sent" | "rewound" | "word" => {
                if kind == "error"
                    && event["command"] == "open"
                    && !self.watching.iter().any(|key| key == id)
                {
                    return;
                }
                if let Some(Tab {
                    page: Page::Conversation(view),
                    ..
                }) = self.tabs.get_mut(id)
                {
                    if let Some(resume) = event.get("resume") {
                        view.resume = resume.clone();
                    }
                    if matches!(kind, "error" | "sent" | "sessions" | "rewound" | "word") {
                        view.composer
                            .update(cx, |v, cx| v.event(&event, window, cx));
                    }
                    if let Some(chat) = &view.chat
                        && !matches!(kind, "sent" | "sessions" | "rewound" | "word")
                    {
                        chat.update(cx, |v, cx| v.event(&event, cx));
                        if kind == "permissions" {
                            chat.update(cx, |v, cx| v.sync_answer_inputs(window, cx));
                        }
                    }
                }
                if kind != "error" {
                    return;
                }
                if event["command"] == "usage" {
                    self.usage = json!({"error":event["message"]});
                    cx.notify();
                    return;
                }
                if event["command"] == "open" && self.docked_agent() == Some(id) {
                    let hub = self.hub.as_mut().unwrap();
                    hub.agent = None;
                    hub.error = Some(string(&event, "message").to_owned());
                    self.sync_visible();
                } else {
                    self.error = Some(string(&event, "message").to_owned());
                }
            }
            "adhoc" => {
                self.adhoc = event["rows"].take();
                adhoc::order_rows(&mut self.adhoc, &self.row_order);
                #[cfg(target_os = "linux")]
                if let Some(offset) = self.reload.adhoc.take() {
                    self.adhoc_scroll.0.borrow().base_handle.set_offset(offset);
                }
            }
            "terminal.bound" => {
                if self.tabs.contains_key(id) {
                    self.pty_tabs.retain(|_, tab| tab != id);
                    self.pty_tabs
                        .insert(string(&event, "terminalId").into(), id.into());
                }
            }
            "plugin.sidebar" => {
                self.project_strip = event;
                #[cfg(target_os = "linux")]
                if let Some(offset) = self.reload.projects.take() {
                    self.project_scroll.set_offset(offset);
                }
            }
            "plugin.hub" => {
                // Navigation is local and can run ahead of the bridge's reply.
                let repo = event["repo"].as_str();
                if repo != self.plugins.read(cx).focused_repo() || !self.board_allowed {
                    return;
                }
                let agent = event["agent"].as_str();
                if self.hub.as_ref().is_some_and(|hub| {
                    Some(hub.repo.as_str()) == repo
                        && hub.agent.as_deref() == agent
                        && hub.error.as_deref() == event["error"].as_str()
                }) {
                    return;
                }
                if let Some(id) = agent {
                    self.ensure_tab(id, window, cx);
                }
                if self.docked_agent().is_some_and(|old| Some(old) != agent)
                    && self.board_chat.is_none()
                    && self.nav.active() == Some(BOARD)
                    && self.sidebar_panel.is_none()
                    && self.viewer.is_none()
                {
                    self.track_panel = None;
                    self.focus.focus(window);
                }
                self.hub = repo.map(|repo| Hub {
                    repo: repo.into(),
                    agent: agent.map(str::to_owned),
                    error: event["error"].as_str().map(str::to_owned),
                });
                if self.board_visible {
                    self.sync_visible();
                }
            }
            // Doctor replies are this view's own requests; the Projects view never sees them.
            "plugin.result" if event["token"]["doctor"].is_u64() => {
                if !self.doctor.receive(&mut event) {
                    return;
                }
            }
            _ if kind.starts_with("terminal.") => {
                if let Some(Tab {
                    page: Page::Terminal(terminal),
                    ..
                }) = self.tabs.get(id)
                {
                    terminal.update(cx, |v, cx| v.event(&event, cx));
                }
                return;
            }
            _ if kind.starts_with("plugin.") => {
                self.plugins.update(cx, |v, cx| v.event(&event, cx));
                match kind {
                    "plugin.stats" => self.stats = event,
                    "plugin.preferences" | "plugin.preference-error" => {}
                    "plugin.usage" => {
                        self.strip_usage = event["providers"].take();
                        self.strip_updated = Instant::now();
                        self.strip_error = None;
                    }
                    "plugin.error" if event["source"] == "usage" => {
                        self.strip_error = Some(string(&event, "message").to_owned());
                    }
                    "plugin.catalog" => {
                        let allowed = |id: &str| {
                            event["plugins"].as_array().into_iter().flatten().any(|p| {
                                p["id"] == id && p["status"] == "running" && p["allowed"] == true
                            })
                        };
                        self.board_allowed = allowed("verify-board");
                        let look = allowed("omp-look");
                        if self.look_allowed != look {
                            self.look_allowed = look;
                            for tab in self.tabs.values() {
                                if let Page::Conversation(view) = &tab.page
                                    && let Some(chat) = &view.chat
                                {
                                    chat.update(cx, |v, c| v.set_look(look, c));
                                }
                            }
                        }
                        if !self.board_allowed {
                            self.project_strip = Value::Null;
                            self.adhoc = Value::Null;
                        }
                    }
                    _ => return,
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn conversation(
        &self,
        id: &str,
        cwd: &str,
        draft: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tab {
        let composer = cx.new(|cx| {
            Composer::new(
                id.into(),
                cwd.into(),
                draft,
                self.sender.clone(),
                self.plugins.read(cx).models.clone(),
                window,
                cx,
            )
        });
        composer.update(cx, |v, cx| {
            if let Some(agent) = self.agents.get(id) {
                v.event(agent, window, cx);
            }
        });
        let chat = (!draft).then(|| {
            cx.new(|cx| {
                let mut chat = Chat::new(id.into(), self.sender.clone(), cx);
                chat.set_look(self.look_allowed, cx);
                chat
            })
        });
        if let Some(chat) = &chat {
            composer.update(cx, |v, _| v.set_chat(chat.downgrade()));
        }
        Tab {
            cwd: cwd.into(),
            page: Page::Conversation(Conversation {
                composer,
                chat,
                resume: Value::Null,
                tracks: Default::default(),
            }),
        }
    }

    fn ensure_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.tabs.contains_key(id) {
            let tab = if id == BOARD {
                Tab {
                    cwd: String::new(),
                    page: Page::Projects,
                }
            } else {
                let cwd = self
                    .agents
                    .get(id)
                    .map(|a| string(a, "cwd"))
                    .unwrap_or(&self.cwd);
                self.conversation(id, cwd, false, window, cx)
            };
            self.tabs.insert(id.into(), tab);
        }
    }

    fn open(&mut self, id: &str, split: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_tab(id, window, cx);
        if split {
            self.nav.split(id);
        } else {
            self.nav.select(id);
        }
        self.focus_active(window, cx);
    }

    fn restore_display(&mut self, prefs: &Value, cx: &mut Context<Self>) {
        set_zoom(prefs["zoom"].as_i64().unwrap_or(100), cx);
        self.show_badges = prefs["badges"] != false;
        self.prefer_projects = prefs["projects"] != false;
        self.show_status = prefs["status"] != false;
        self.sidebar_hidden = prefs["hidden"] == true;
        self.explorer_open = prefs["explorer"] == true;
        self.row_order = prefs["rowOrder"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
        adhoc::order_rows(&mut self.adhoc, &self.row_order);
        if let Some(ratio) = prefs["orchestratorRatio"].as_f64()
            && ratio > 0.
            && ratio < 1.
        {
            self.orchestrator_ratio = ratio as f32;
        }
        if let Some(split) = prefs["sidebarSplit"].as_f64()
            && split > 0.
            && split < 1.
        {
            self.sidebar_split = split as f32;
        }
    }

    fn restore(&mut self, event: &Value, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_display(&event["display"], cx);
        for entry in event["tabs"].as_array().into_iter().flatten() {
            let id = string(entry, "id");
            if self.tabs.contains_key(id) {
                continue;
            }
            let tab = if id == BOARD {
                Tab {
                    cwd: String::new(),
                    page: Page::Projects,
                }
            } else if let Some(pty) = id.strip_prefix("pty:") {
                self.pty_tabs.insert(pty.into(), id.into());
                self.terminal_tab(id, string(entry, "cwd").into(), window, cx)
            } else if let Some(agent) = self.agents.get(id) {
                self.conversation(id, string(agent, "cwd"), false, window, cx)
            } else {
                continue;
            };
            self.tabs.insert(id.into(), tab);
            self.nav.tabs.push(id.into());
        }
        for id in event["visible"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .take(2)
        {
            if self.tabs.contains_key(id) {
                self.nav.split(id);
            }
        }
        if self.nav.visible.is_empty()
            && let Some(id) = self.nav.tabs.first().cloned()
        {
            self.nav.select(&id);
        }
        if let Some(id) = event["active"].as_str()
            && self.nav.visible.iter().any(|key| key == id)
        {
            self.nav.select(id);
        }
        if let Some(pairs) = event["forks"].as_array() {
            for pair in pairs {
                if let (Some(parent), Some(child)) = (pair[0].as_str(), pair[1].as_str())
                    && self.tabs.contains_key(parent)
                    && self.tabs.contains_key(child)
                {
                    self.nav.forks.push([parent.into(), child.into()]);
                }
            }
        } else if self.nav.visible.len() == 2 {
            // Older layouts could leave a fork beside an unrelated chat.
            for (pane, child) in self.nav.visible.iter().enumerate().rev() {
                if let Some(parent) = self.agents.get(child).and_then(|a| a["parentId"].as_str())
                    && self.tabs.contains_key(parent)
                {
                    self.nav.restore_legacy_fork(parent, pane);
                    break;
                }
            }
        }
        self.focus_active(window, cx);
    }

    fn change_zoom(&self, percent: i64, cx: &mut Context<Self>) {
        let previous = zoom();
        set_zoom(percent, cx);
        if previous != zoom() {
            self.remember();
        }
    }

    fn display_settings(&self) -> Value {
        json!({
            "projects":self.prefer_projects,"badges":self.show_badges,"status":self.show_status,
            "hidden":self.sidebar_hidden,"explorer":self.explorer_open,"zoom":zoom(),
            "orchestratorRatio":self.orchestrator_ratio,"sidebarSplit":self.sidebar_split,"rowOrder":self.row_order
        })
    }

    fn remember(&self) {
        self.sender.send(json!({
            "type":"layout", "tabs":self.nav.tabs, "visible":self.nav.visible, "active":self.nav.active(),
            "forks":self.nav.forks, "watching":self.watching, "boardChat":self.board_chat,
            "display":self.display_settings()
        }));
    }

    fn docked_agent(&self) -> Option<&str> {
        self.hub
            .as_ref()
            .filter(|_| self.board_visible)?
            .agent
            .as_deref()
    }

    fn active_chat_id(&self) -> Option<&str> {
        if let Some(id) = self.board_chat.as_deref() {
            return Some(id);
        }
        match self.nav.active()? {
            BOARD => self.docked_agent(),
            id => Some(id),
        }
    }

    // Cards whose agent asks a question embed that chat's form, so their chats stay
    // subscribed while the board shows.
    fn sync_asks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self.plugins.read(cx).asking_agents();
        let mut changed = false;
        self.asks.retain(|id, _| {
            let keep = wanted.contains(id);
            changed |= !keep;
            keep
        });
        for id in wanted {
            if self.asks.contains_key(&id) {
                continue;
            }
            self.ensure_tab(&id, window, cx);
            let Some(Tab {
                page: Page::Conversation(view),
                ..
            }) = self.tabs.get(&id)
            else {
                continue;
            };
            let Some(chat) = view.chat.clone() else {
                continue;
            };
            self.asks
                .insert(id, cx.new(|cx| crate::chat::AskView::new(chat, cx)));
            changed = true;
        }
        if changed {
            let asks = self.asks.clone();
            self.plugins.update(cx, |p, cx| p.set_asks(asks, cx));
            self.sync_visible();
        }
    }

    fn new_board_chat(&mut self, cwd: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.serial += 1;
        let id = format!("local:{}", self.serial);
        let tab = self.conversation(&id, cwd, true, window, cx);
        self.tabs.insert(id.clone(), tab);
        self.show_board_chat(&id, window, cx);
    }

    fn show_board_chat(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_board_chat();
        self.dismiss(window, cx);
        self.ensure_tab(id, window, cx);
        self.board_chat = Some(id.into());
        self.sync_visible();
        if let Some(view) = self.active_conversation() {
            view.composer.update(cx, |v, cx| v.focus(window, cx));
        }
    }

    fn clear_board_chat(&mut self) {
        if let Some(id) = self.board_chat.take()
            && matches!(&self.tabs[&id].page, Page::Conversation(view) if view.chat.is_none())
        {
            self.tabs.remove(&id);
        }
    }

    fn close_board_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_board_chat();
        self.track_panel = None;
        self.sync_visible();
        self.focus.focus(window);
        cx.notify();
    }

    fn mark_read(&self, id: &str) {
        if self
            .agents
            .get(id)
            .is_some_and(|a| a["attention"] == true && a["status"] != "waiting")
        {
            self.sender.send(json!({"type":"read","id":id}));
        }
    }

    // Keep the rendered history for instant switches, but don't send hidden chats' tokens
    // to the UI thread. Reopening a subscription backfills the missed rows.
    fn sync_visible(&mut self) {
        #[cfg(target_os = "linux")]
        if self.reload.reconnecting {
            return;
        }
        let board = self.nav.visible.iter().any(|id| id == BOARD)
            && !matches!(self.sidebar_panel, Some("history" | "schedules"));
        if board != self.board_visible {
            self.board_visible = board;
            self.sender
                .send(json!({"type":"plugin.visible", "visible":board}));
        }
        // A board chat can also be a regular tab. Subscribe once, independent
        // of whether the daemon has published that agent in the directory yet.
        let mut next = Vec::new();
        for id in self
            .nav
            .visible
            .iter()
            .map(String::as_str)
            .chain(self.docked_agent())
            .chain(self.board_chat.as_deref())
            .chain(self.asks.keys().filter(|_| board).map(String::as_str))
        {
            if matches!(&self.tabs[id].page, Page::Conversation(view) if view.chat.is_some())
                && !next.iter().any(|other| other == id)
            {
                next.push(id.to_owned());
            }
        }
        for id in &self.watching {
            if !next.contains(id) {
                self.sender.send(json!({"type":"close","id":id}));
                if let Some(Tab {
                    page: Page::Conversation(view),
                    ..
                }) = self.tabs.get_mut(id)
                {
                    view.tracks = Default::default();
                }
            }
        }
        for id in &next {
            if !self.watching.contains(id) {
                let Page::Conversation(view) = &self.tabs[id].page else {
                    continue;
                };
                self.sender
                    .send(json!({"type":"open","id":id,"resume":view.resume}));
                if self.docked_agent() == Some(id) || self.board_chat.as_ref() == Some(id) {
                    self.mark_read(id);
                }
            }
        }
        self.watching = next;
        self.remember();
    }

    fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_board_chat();
        self.track_panel = None;
        self.clear_panel(window, cx);
        self.record_visit(cx);
        self.confirm_archive = None;
        self.path_for_terminal = None;
        self.sync_visible();
        self.focus.focus(window);
        if let Some(id) = self.nav.active() {
            let tab = &self.tabs[id];
            if !tab.cwd.is_empty() {
                self.cwd.clone_from(&tab.cwd);
            }
            self.mark_read(id);
            match &tab.page {
                Page::Conversation(view) if view.chat.is_none() => {
                    view.composer.update(cx, |v, cx| v.focus(window, cx))
                }
                Page::Conversation(_) => (),
                Page::Terminal(terminal) => terminal.update(cx, |v, cx| v.focus(window, cx)),
                Page::Projects => (),
            }
        }
        self.sync_explorer(cx);
        cx.notify();
    }

    fn terminal_tab(
        &self,
        id: &str,
        cwd: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Tab {
        let term =
            cx.new(|cx| Terminal::new(id.into(), cwd.clone(), self.sender.clone(), window, cx));
        Tab {
            cwd,
            page: Page::Terminal(term),
        }
    }

    fn open_pty(&mut self, pty: &str, cwd: &str, w: &mut Window, c: &mut Context<Self>) {
        let id = if let Some(tab) = self.pty_tabs.get(pty) {
            tab.clone()
        } else {
            let id = format!("pty:{pty}");
            let tab = self.terminal_tab(&id, cwd.into(), w, c);
            self.tabs.insert(id.clone(), tab);
            self.pty_tabs.insert(pty.into(), id.clone());
            id
        };
        self.open(&id, false, w, c);
    }

    fn create(
        &mut self,
        cwd: String,
        terminal: bool,
        split: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if cwd.is_empty() {
            self.ask_path(terminal, window, cx);
            return;
        }
        self.serial += 1;
        let id = format!("local:{}", self.serial);
        let tab = if terminal {
            self.terminal_tab(&id, cwd, window, cx)
        } else {
            self.conversation(&id, &cwd, true, window, cx)
        };
        self.tabs.insert(id.clone(), tab);
        self.open(&id, split, window, cx);
    }

    fn ask_path(&mut self, terminal: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.path_for_terminal = Some(terminal);
        self.path.update(cx, |input, cx| {
            input.set_value(self.cwd.clone(), window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn accept_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.read(cx).value();
        if !Path::new(path.trim()).is_absolute() {
            self.error = Some("Enter an absolute folder path on the daemon.".into());
            cx.notify();
            return;
        }
        self.error = None;
        self.create(
            path.trim().to_owned(),
            self.path_for_terminal == Some(true),
            false,
            window,
            cx,
        );
    }

    fn close(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.board_chat.as_deref() == Some(id) {
            self.close_board_chat(window, cx);
        }
        if self.hub.as_ref().and_then(|hub| hub.agent.as_deref()) != Some(id)
            && let Some(tab) = self.tabs.remove(id)
            && let Page::Terminal(_) = tab.page
        {
            self.pty_tabs.retain(|_, tab| tab != id);
            self.sender.send(json!({"type":"terminal.close","id":id}));
        }
        if self.nav.tabs.iter().any(|key| key == id) {
            self.nav.close(id);
            self.focus_active(window, cx);
        } else if self.watching.iter().any(|key| key == id) {
            self.sync_visible();
        }
    }

    fn cycle(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self
            .nav
            .tabs
            .iter()
            .position(|id| Some(id.as_str()) == self.nav.active())
        else {
            return;
        };
        let next = (index as isize + step).rem_euclid(self.nav.tabs.len() as isize) as usize;
        self.open(&self.nav.tabs[next].clone(), false, window, cx);
    }

    fn toggle_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.nav.visible.len() == 2 {
            self.nav.unsplit();
            self.focus_active(window, cx);
        } else if let Some(other) = self
            .nav
            .tabs
            .iter()
            .rev()
            .find(|id| Some(id.as_str()) != self.nav.active())
            .cloned()
        {
            self.open(&other, true, window, cx);
        } else {
            self.create(self.cwd.clone(), false, true, window, cx);
        }
    }
}
