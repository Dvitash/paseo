mod projects;
mod spawn;
mod trace;
use crate::bridge::Sender;
use crate::chat::{WorkingDots, duration};
use crate::composer::FileInput;
use crate::preview::Viewer;
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{prelude::*, *};
use gpui_component::{
    Icon, IconName,
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use serde_json::{Value, json};
pub(crate) use spawn::NewSlice;
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

const BOARD: &str = "verify-board";
const STATS: &str = "machine-stats";
use crate::style::{self, ACCENT as GREEN, SOFT as MUTED, px};
const BLUE: u32 = 0x8ab4e8;
const RED: u32 = 0xff9299;
const AMBER: u32 = 0xf2c178;

pub enum PluginAction {
    OpenAgent(String),
    NewChat(String),
}
impl EventEmitter<PluginAction> for Plugins {}

struct Form {
    title: String,
    action: Value,
    editor: Option<Entity<InputState>>,
    files: Option<Entity<FileInput>>,
    marks: HashMap<String, bool>,
}

struct Request {
    method: &'static str,
    input: Value,
}

#[derive(Default)]
struct BoardView {
    timelines: trace::Timelines,
    scroll: ScrollHandle,
    quick_runs: HashMap<String, Entity<WorkingDots>>,
    merged: bool,
    expanded: Option<String>,
    gallery: Option<String>,
}

#[derive(Default)]
struct BoardCache {
    library: Value,
    library_scroll: ScrollHandle,
    recent: VecDeque<(Value, BoardView)>,
    previews: VecDeque<Value>,
}

impl BoardCache {
    fn preview(&mut self, event: &Value) {
        if self
            .recent
            .iter()
            .any(|(b, _)| b["focus"] == event["focus"])
        {
            return;
        }
        self.previews.retain(|b| b["focus"] != event["focus"]);
        self.previews.push_front(event.clone());
        self.previews.truncate(16);
    }

    // Move the rendered state with its snapshot. Cold previews have a separate
    // budget so incoming sidebar data can't evict a recently visited project.
    fn switch(&mut self, repo: Option<&str>, board: &mut Value, view: &mut BoardView) {
        let next = repo.and_then(|repo| {
            if let Some(i) = self.recent.iter().position(|(b, _)| b["focus"] == repo) {
                return self.recent.remove(i);
            }
            let i = self.previews.iter().position(|b| b["focus"] == repo)?;
            Some((self.previews.remove(i)?, BoardView::default()))
        });
        let (next_board, next_view) = next.unwrap_or_default();
        let previous = std::mem::replace(board, next_board);
        let previous_view = std::mem::replace(view, next_view);
        if !previous.is_null() && !yes(&previous["missing"]) {
            self.recent.push_front((previous, previous_view));
            self.recent.truncate(8);
        }
    }
}

pub struct Plugins {
    sender: Sender,
    catalog: Value,
    page: &'static str,
    repo: Option<String>,
    board: Value,
    view: BoardView,
    cache: BoardCache,
    project_view: Entity<trace::Project>,
    model_labels: HashMap<String, SharedString>,
    quick_choice: Option<String>,
    projects: projects::Overview,
    pub(crate) preferences: Value,
    pub(crate) preference_error: String,
    stats: Value,
    usage: Value,
    errors: HashMap<String, String>,
    message: String,
    needs_only: bool,
    show_memory: bool,
    form: Option<Form>,
    pub(crate) slice_prompt: Option<Entity<spawn::NewSlice>>,
    inspect: Option<(&'static str, Value, Value)>,
    image_request: Option<WeakEntity<Viewer>>,
    token: u64,
    pending: Option<Request>,
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn count(v: &Value) -> u64 {
    v.as_u64().unwrap_or_default()
}
fn yes(v: &Value) -> bool {
    v.as_bool().unwrap_or_default()
}
fn tone(status: &str) -> u32 {
    match status {
        "working" | "running" | "landing" => BLUE,
        "approved" | "landed" | "ready" | "success" => GREEN,
        "needs" | "asking" | "blocked" => AMBER,
        "stalled" | "failed" | "error" => RED,
        _ => MUTED,
    }
}
fn col() -> Div {
    div().flex().flex_col().gap_2().min_w_0()
}
fn row() -> Div {
    div().flex().flex_wrap().items_center().gap_2().min_w_0()
}
fn card() -> Div {
    col()
        .flex_none()
        .rounded_lg()
        .border_1()
        .border_color(rgb(style::LINE))
        .bg(rgb(style::PANEL))
        .p_3()
}
fn hint(label: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .child(label.into())
}
fn title(label: impl Into<SharedString>) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(15.))
        .child(label.into())
}
fn badge(label: &str) -> Div {
    hint(label.to_owned())
        .text_color(rgb(tone(label)))
        .px_2()
        .py_0p5()
        .rounded_md()
        .bg(rgb(style::SIDE))
}
fn progress(todo: &Value) -> Option<Div> {
    let total = count(&todo["total"]);
    if total == 0 {
        return None;
    }
    let done = count(&todo["done"]);
    Some(
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(hint(format!("{done} of {total} tasks")).flex_none())
            .child(
                div()
                    .flex_1()
                    .max_w(px(320.))
                    .child(gauge(done as f64 / total as f64, GREEN)),
            ),
    )
}

fn button_face(id: SharedString, label: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1()
        .rounded_md()
        .py_1()
        .px_2()
        .bg(rgb(style::SELECTED))
        .child(label)
}

fn button(
    cx: &Context<Plugins>,
    label: impl Into<SharedString>,
    click: impl Fn(&mut Plugins, &mut Window, &mut Context<Plugins>) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    button_face(label.clone(), label)
        .hover(|s| s.bg(rgb(style::BUBBLE)))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            click(this, window, cx);
            cx.notify();
        }))
}
fn link(cx: &Context<Plugins>, label: &str, url: &str) -> Option<Stateful<Div>> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return None;
    }
    let url = url.to_owned();
    Some(
        button(cx, label.to_owned(), move |_, _, cx| cx.open_url(&url))
            .text_color(rgb(BLUE))
            .child(Icon::new(IconName::ExternalLink)),
    )
}
fn gauge(ratio: f64, color: u32) -> Div {
    div()
        .w_full()
        .h_1()
        .rounded_md()
        .bg(rgb(style::BUBBLE))
        .child(
            div()
                .rounded_md()
                .h_full()
                .w(relative(ratio.clamp(0., 1.) as f32))
                .bg(rgb(color)),
        )
}

fn quick_actions(board: &Value) -> impl Iterator<Item = &Value> {
    list(&board["actions"]).iter().chain(
        list(&board["groups"])
            .iter()
            .flat_map(|group| list(&group["slices"]))
            .flat_map(|slice| list(&slice["actions"])),
    )
}

fn quick_run<'a>(board: &'a Value, id: &str) -> Option<&'a Value> {
    quick_actions(board)
        .find(|a| a["id"] == id)
        .map(|a| &a["run"])
}

impl Plugins {
    pub fn new(sender: Sender, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            sender,
            page: "board",
            catalog: Value::Null,
            repo: None,
            board: Value::Null,
            view: BoardView::default(),
            cache: BoardCache::default(),
            project_view: trace::Project::new(cx),
            model_labels: HashMap::new(),
            quick_choice: None,
            projects: projects::Overview::new(window, cx),
            preferences: Value::Null,
            preference_error: String::new(),
            stats: Value::Null,
            usage: Value::Null,
            errors: HashMap::new(),
            message: String::new(),
            needs_only: false,
            show_memory: false,
            form: None,
            slice_prompt: None,
            inspect: None,
            image_request: None,
            token: 0,
            pending: None,
        }
    }

    fn enabled(&self, plugin: &str) -> bool {
        list(&self.catalog)
            .iter()
            .any(|p| p["id"] == plugin && yes(&p["allowed"]) && p["status"] == "running")
    }

    pub(crate) fn update_models(
        &mut self,
        agents: &HashMap<String, Value>,
        models: &Value,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for (id, agent) in agents {
            let Some(model) = agent["model"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let spec = list(&models["providers"])
                .iter()
                .find(|p| p["id"] == agent["provider"])
                .and_then(|p| list(&p["models"]).iter().find(|m| m["id"] == model));
            let name = spec
                .and_then(|m| m["name"].as_str())
                .unwrap_or_else(|| model.rsplit('/').next().unwrap_or(model));
            let effort = agent["thinking"]
                .as_str()
                .or_else(|| spec.and_then(|m| m["defaultThinking"].as_str()))
                .unwrap_or("default");
            let mut label = format!("{name} · {}", crate::composer::display_effort(effort));
            if effort == "auto"
                && let Some(actual) = agent["autoThinking"].as_str()
            {
                label.push_str(&format!(" ({})", crate::composer::display_effort(actual)));
            }
            if self.model_labels.get(id).map(|s| s.as_str()) != Some(label.as_str()) {
                self.model_labels.insert(id.clone(), label.into());
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub fn event(&mut self, e: &Value, cx: &mut Context<Self>) {
        match text(&e["type"]) {
            "plugin.preferences" => {
                self.preferences = e["settings"].clone();
                self.preference_error.clear();
            }
            "plugin.preference-error" => {
                self.preference_error = text(&e["message"]).to_owned();
            }
            "plugin.catalog" => {
                self.errors.remove("catalog");
                self.catalog = e["plugins"].clone();
                if !self.enabled(BOARD) {
                    self.board = Value::Null;
                    self.view = BoardView::default();
                    self.cache = BoardCache::default();
                    self.image_request = None;
                    self.projects.clear_images(cx);
                    self.errors.remove(BOARD);
                    if self.page == "board" {
                        self.clear_dialog();
                    }
                }
                if !self.enabled(STATS) {
                    self.stats = Value::Null;
                    self.usage = Value::Null;
                    self.errors.remove(STATS);
                    self.errors.remove("usage");
                    if self.page == "machine" {
                        self.pending = None;
                    }
                }
            }
            "plugin.boardPreview" => {
                if self.enabled(BOARD) && e["focus"].as_str() != self.repo.as_deref() {
                    self.cache.preview(e);
                }
                return;
            }
            "plugin.board"
                if self.enabled(BOARD) && e["focus"].as_str() == self.repo.as_deref() =>
            {
                self.errors.remove(BOARD);
                if self.repo.is_some() {
                    self.sync_quick_runs(e, cx);
                    self.board =
                        self.view
                            .timelines
                            .project_data(e, self.project_view.entity_id(), cx);
                } else {
                    self.cache.library = e.clone();
                }
                self.load_images(cx);
            }
            "plugin.stats" => {
                if self.page != "machine" {
                    return;
                }
                self.errors.remove(STATS);
                self.stats = e.clone();
            }
            "plugin.usage" => {
                self.errors.remove("usage");
                self.usage = e["providers"].clone();
            }
            "plugin.error" => {
                self.errors
                    .insert(text(&e["source"]).into(), text(&e["message"]).into());
            }
            "plugin.result" if e["token"]["spawn"].is_number() => {
                self.finish_spawn(e, cx);
            }
            "plugin.result" if e["token"]["quick"].is_string() => {
                // The RPC acknowledges launch, not completion. The board owns the outcome.
                let id = text(&e["token"]["quick"]);
                let Some(error) = e["error"].as_str() else {
                    return;
                };
                let matches = |view: &BoardView| {
                    view.quick_runs.get(id).is_some_and(|timer| {
                        timer.entity_id().as_u64() == count(&e["token"]["timer"])
                    })
                };
                if !matches(&self.view) {
                    if let Some((_, view)) = self.cache.recent.iter_mut().find(|(_, v)| matches(v))
                    {
                        view.quick_runs.remove(id);
                    }
                    return;
                }
                self.view.quick_runs.remove(id);
                self.errors
                    .insert("request".into(), format!("{id}: {error}"));
            }
            "plugin.result" if e["token"]["thumb"].is_string() => {
                self.projects.receive(e, &self.sender);
            }
            "plugin.result" if e["token"]["preview"].is_number() => {
                if let Some(request) = &self.image_request
                    && request.entity_id().as_u64() == count(&e["token"]["preview"])
                    && let Some(viewer) = request.upgrade()
                {
                    viewer.update(cx, |v, cx| {
                        v.receive_image(
                            projects::decode_image(&e["output"]),
                            e["error"].as_str(),
                            cx,
                        )
                    });
                }
                return;
            }
            "plugin.result" if count(&e["token"]) == self.token => {
                let Some(req) = self.pending.take() else {
                    return;
                };
                if let Some(error) = e["error"].as_str() {
                    self.errors.insert("request".into(), error.into());
                } else {
                    let out = &e["output"];
                    match req.method {
                        "board.act" | "notes.write" | "stats.refresh" => {
                            self.clear_dialog();
                            self.message = match req.method {
                                "notes.write" => "Saved notes".into(),
                                "stats.refresh" => "Sample refreshed".into(),
                                _ => format!(
                                    "{} complete  {}",
                                    text(&req.input["action"]["op"]),
                                    text(&out["message"])
                                ),
                            };
                            if let Some(id) = out["agent"].as_str() {
                                cx.emit(PluginAction::OpenAgent(id.into()));
                            }
                        }
                        _ => self.inspect = Some((req.method, req.input, out.clone())),
                    }
                }
            }
            _ => return,
        }
        cx.notify();
    }

    pub(crate) fn has_dialog(&self) -> bool {
        self.inspect.is_some() || self.form.is_some() || self.quick_choice.is_some()
    }

    pub(crate) fn clear_dialog(&mut self) {
        self.pending = None;
        self.form = None;
        self.slice_prompt = None;
        self.quick_choice = None;
        self.inspect = None;
        self.message.clear();
        self.errors.remove("request");
    }

    pub(crate) fn location(&self) -> (&'static str, Option<&str>, bool) {
        (self.page, self.repo.as_deref(), self.needs_only)
    }

    pub(crate) fn focused_repo(&self) -> Option<&str> {
        (self.page == "board")
            .then_some(self.repo.as_deref())
            .flatten()
    }

    pub fn show(
        &mut self,
        page: &'static str,
        repo: Option<String>,
        needs: bool,
        cx: &mut Context<Self>,
    ) {
        self.needs_only = needs;
        self.navigate(page, repo, cx);
        cx.notify();
    }

    fn navigate(&mut self, page: &'static str, repo: Option<String>, cx: &mut Context<Self>) {
        self.clear_dialog();
        let switching = self.repo != repo;
        if switching {
            self.cache
                .switch(repo.as_deref(), &mut self.board, &mut self.view);
        }
        self.repo = repo;
        self.page = page;
        self.sender
            .send(json!({"type":"plugin.page", "page":page, "repo":self.repo}));
        if switching && page == "board" {
            self.load_images(cx);
        }
    }

    fn load_images(&mut self, cx: &mut App) {
        let board = if self.repo.is_some() {
            &self.board
        } else {
            &self.cache.library
        };
        self.projects.load_images(
            board,
            self.view.gallery.as_deref(),
            &self.cache,
            &self.sender,
            cx,
        );
    }

    fn rpc(&mut self, method: &'static str, input: Value) {
        if self.pending.is_some() {
            return;
        }
        self.token += 1;
        self.message.clear();
        self.errors.remove("request");
        self.sender
            .send(json!({"type":"plugin.rpc", "token":self.token, "method":method, "input":input}));
        self.pending = Some(Request { method, input });
    }

    fn act(&mut self, action: Value) {
        self.rpc("board.act", json!({"repo":self.repo, "action":action}));
    }

    fn prompt(
        &mut self,
        title: String,
        action: Value,
        initial: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_dialog();
        let editor = initial.map(|initial| {
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .auto_grow(4, 18)
                    .default_value(initial)
            });
            state.update(cx, |state, cx| state.focus(window, cx));
            state
        });
        let files = editor
            .as_ref()
            .filter(|_| action["op"] != "notes.write")
            .map(|i| FileInput::new(i, cx));
        self.form = Some(Form {
            title,
            files,
            action,
            editor,
            marks: HashMap::new(),
        });
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let mut action = form.action.clone();
        let input = form
            .editor
            .as_ref()
            .map(|field| field.read(cx).value())
            .unwrap_or_default();
        let message = input.trim();
        let op = text(&form.action["op"]);
        if op == "notes.write" {
            self.rpc(
                "notes.write",
                json!({"repo":self.repo, "text":input.as_str()}),
            );
            return;
        }
        if matches!(op, "feedback" | "chat") && message.is_empty() {
            self.errors
                .insert("request".into(), "Enter a message first.".into());
            return;
        }
        if op == "pick-answer" {
            let (picks, rejects): (Vec<_>, Vec<_>) =
                form.marks.keys().partition(|id| form.marks[*id]);
            if picks.is_empty() && message.is_empty() {
                self.errors.insert(
                    "request".into(),
                    "Choose an option or describe what you want instead.".into(),
                );
                return;
            }
            action =
                json!({"op":"pick-answer", "id":action["id"], "picks":picks, "rejects":rejects});
        }
        if let Some(files) = &form.files {
            let files = files.read(cx);
            if files.staging() {
                return;
            }
            let field = if op == "chat" { "text" } else { "note" };
            files.encode(message, &mut action, field);
        }
        self.act(action);
    }

    fn access(&self, cx: &Context<Self>) -> Div {
        let mut view = col().gap_3().child(title("Plugin access"))
            .child(hint("Allow individual plugins for this host on this device. This does not enable them on the daemon. Only native views run here."));
        if list(&self.catalog).is_empty() {
            return view.child(hint("Waiting for plugin list…"));
        }
        for item in list(&self.catalog) {
            let (name, summary) = match text(&item["id"]) {
                BOARD => (
                    "Projects",
                    "Inspect slices, contact agents, run project actions and approve changes.",
                ),
                STATS => (
                    "Machine stats",
                    "Read resource usage, process groups and OMP account limits.",
                ),
                _ => (
                    "OMP tool details",
                    "Read tool results and command traces for expanded tool calls.",
                ),
            };
            let allowed = yes(&item["allowed"]);
            let mut head = row().child(title(name)).child(badge(text(&item["status"])));
            if (allowed || item["status"] == "running")
                && let Some(key) = item["key"].as_str()
            {
                let key = key.to_owned();
                head = head.child(
                    button(
                        cx,
                        if allowed {
                            "Revoke"
                        } else {
                            "Allow on this device"
                        },
                        move |this, _, _| {
                            this.sender
                                .send(json!({"type":"plugin.allow", "key":key, "allow":!allowed}));
                        },
                    )
                    .text_color(rgb(if allowed { MUTED } else { BLUE })),
                );
            }
            view = view.child(
                card()
                    .id(name)
                    .child(head)
                    .child(summary)
                    .child(hint(format!(
                        "{}   {}",
                        text(&item["id"]),
                        text(&item["path"])
                    )))
                    .when_some(item["error"].as_str(), |d, err| {
                        d.child(hint(err.to_owned()).text_color(rgb(RED)))
                    }),
            );
        }
        view
    }

    fn worker(&self, worker: &Value, cx: &Context<Self>) -> Div {
        let name = text(&worker["title"]).to_owned();
        let mut head = row()
            .child(Icon::new(IconName::Bot))
            .child(title(name.clone()));
        if yes(&worker["busy"]) {
            head = head
                .child(badge("working"))
                .child(hint(text(&worker["elapsed"]).to_owned()));
        }
        head = head.child(div().flex_1());
        if let Some(agent) = worker["agent"].as_str() {
            let agent = agent.to_owned();
            head = head.child(
                button(cx, "Chat", move |_, _, cx| {
                    cx.emit(PluginAction::OpenAgent(agent.clone()))
                })
                .text_color(rgb(BLUE)),
            );
        } else if let Some(pane) = worker["pane"].as_str() {
            let pane = pane.to_owned();
            head = head.child(button(cx, "Message", move |s, w, cx| {
                s.prompt(
                    format!("Message · {name}"),
                    json!({"op":"chat", "pane":pane, "readyId":null}),
                    Some(String::new()),
                    w,
                    cx,
                )
            }));
        }
        if let Some(id) = worker["id"].as_str() {
            let id = id.to_owned();
            head = head.child(button(cx, "Done", move |s, w, cx| {
                s.prompt(
                    format!("Mark {id} as done?"),
                    json!({"op":"spawn-done", "id":id}),
                    None,
                    w,
                    cx,
                )
            }));
        }
        col()
            .child(head)
            .when(!text(&worker["activity"]).is_empty(), |d| {
                d.child(
                    hint(text(&worker["activity"]).to_owned())
                        .text_size(px(13.))
                        .line_height(px(19.)),
                )
            })
            .when_some(progress(&worker["todo"]), |d, bar| d.child(bar))
            .children(self.view.timelines.slot(worker, cx))
            .when_some(self.model_labels.get(text(&worker["agent"])), |d, label| {
                d.child(hint(label.clone()).ml_auto())
            })
    }

    fn project_control(
        cx: &Context<Self>,
        icon: Svg,
        label: impl Into<SharedString>,
        click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Stateful<Div> {
        let label = label.into();
        div()
            .id(label.clone())
            .flex()
            .items_center()
            .gap(px(5.))
            .max_w_full()
            .h(px(28.))
            .px(px(6.))
            .rounded_md()
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(style::SELECTED)).text_color(rgb(style::FG)))
            .child(icon)
            .child(div().min_w_0().truncate().child(label))
            .on_click(cx.listener(move |this, _, w, cx| {
                click(this, w, cx);
                cx.notify();
            }))
    }

    fn sync_quick_runs(&mut self, board: &Value, cx: &mut Context<Self>) {
        // Preserve a local launch through unrelated pushes (including a previous
        // result). A very short command may go straight to a new terminal result.
        self.view.quick_runs.retain(|id, _| {
            let Some(run) = quick_run(board, id) else {
                return false;
            };
            let Some(old) = quick_run(&self.board, id) else {
                return false;
            };
            run["started"] == old["started"] && run["status"] == old["status"]
        });
        for action in quick_actions(board) {
            let run = &action["run"];
            let id = text(&action["id"]);
            if run["status"] == "running" && !self.view.quick_runs.contains_key(id) {
                let elapsed = run["elapsed"].as_f64().unwrap_or_default();
                self.view
                    .quick_runs
                    .insert(id.into(), cx.new(|_| WorkingDots::timed(elapsed)));
            }
        }
    }

    fn run_quick(&mut self, id: &str, choice: Option<&str>, cx: &mut Context<Self>) {
        self.quick_choice = None;
        self.message.clear();
        self.errors.remove("request");
        if self.view.quick_runs.contains_key(id) || quick_run(&self.board, id).is_none() {
            return;
        }
        let timer = cx.new(|_| WorkingDots::timed(0.));
        self.sender.send(json!({
            "type":"plugin.rpc", "method":"board.act",
            "token":{"quick":id, "timer":timer.entity_id().as_u64()},
            "input":{"repo":self.repo, "action":{"op":"action-run","id":id,"choice":choice}}
        }));
        self.view.quick_runs.insert(id.into(), timer);
    }

    fn quick_button(&self, action: &Value, cx: &Context<Self>) -> Stateful<Div> {
        let id = text(&action["id"]);
        let face = button_face(
            format!("quick:{id}").into(),
            SharedString::new(text(&action["label"])),
        );
        if let Some(timer) = self.view.quick_runs.get(id) {
            return face.child(timer.clone()).text_color(rgb(BLUE));
        }

        let choices = list(&action["choices"]);
        let expanded = self.quick_choice.as_deref() == Some(id);
        let mut item = face;
        if !choices.is_empty() {
            item = item.child(style::icon(
                if expanded {
                    "chevron-up"
                } else {
                    "chevron-down"
                },
                14.,
            ));
            if expanded {
                for choice in choices {
                    let value = text(choice).to_owned();
                    let key = id.to_owned();
                    item = item.child(
                        button(cx, value.clone(), move |s, _, cx| {
                            cx.stop_propagation();
                            s.run_quick(&key, Some(&value), cx);
                        })
                        .bg(rgb(style::SIDE)),
                    );
                }
            }
        }
        let id = id.to_owned();
        let needs_choice = !choices.is_empty();
        item = item
            .cursor_pointer()
            .hover(|s| s.bg(rgb(style::BUBBLE)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if needs_choice {
                    this.quick_choice = (!expanded).then(|| id.clone());
                } else {
                    this.run_quick(&id, None, cx);
                }
                cx.notify();
            }));
        let run = &action["run"];
        let (glyph, color) = match text(&run["status"]) {
            "ok" => ("check", GREEN),
            "failed" => ("x", RED),
            _ => return item,
        };
        item = item
            .text_color(rgb(color))
            .child(style::icon(glyph, 15.).text_color(rgb(color)));
        if color == GREEN {
            item = item.bg(rgb(0x20382d));
        }
        if let Some(seconds) = run["runtime"]
            .as_f64()
            .or_else(|| Some(run["ended"].as_f64()? - run["started"].as_f64()?))
        {
            item = item.child(hint(duration(seconds.max(0.) * 1000.)).text_color(rgb(color)));
        }
        if color == RED {
            let mut detail = run["exit"].as_i64().map_or_else(
                || "Run interrupted".to_owned(),
                |code| format!("Failed (exit {code})"),
            );
            if let Some(tail) = run["tail"].as_str().filter(|s| !s.is_empty()) {
                detail.push('\n');
                detail.push_str(tail);
            }
            item = item.tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx));
        }
        item
    }

    fn project(&self, cx: &Context<Self>) -> Div {
        let repo = self.repo.as_deref().unwrap_or_default();
        let loading = self.board.is_null();
        let b = if loading {
            list(&self.cache.library["projects"])
                .iter()
                .find(|p| p["repo"] == repo)
                .unwrap_or(&self.board)
        } else {
            &self.board
        };
        let nav = row()
            .flex_none()
            .justify_between()
            .gap_1()
            .child(Self::project_control(
                cx,
                style::icon("arrow-left", 14.),
                "All projects",
                |s, _, cx| s.navigate("board", None, cx),
            ));
        if yes(&b["missing"]) {
            return col()
                .child(nav)
                .child(hint("Project no longer on this board."));
        }

        let mut links = row().gap_1().child(Self::project_control(
            cx,
            style::icon("file-text", 14.),
            "Notes",
            |s, _, _| s.rpc("notes.read", json!({"repo":s.repo})),
        ));
        if let Some(cwd) = b["cwd"].as_str() {
            let cwd = cwd.to_owned();
            links = links.child(Self::project_control(
                cx,
                style::icon("message-square", 14.),
                "New chat",
                move |_, _, cx| cx.emit(PluginAction::NewChat(cwd.clone())),
            ));
        }

        let metadata = row()
            .gap_y_0()
            .child(projects::status(b))
            .child(hint(format!("{} open", count(&b["open"]))))
            .when(count(&b["attention"]) > 0, |d| {
                d.child(hint(format!("{} waiting", count(&b["attention"]))).text_color(rgb(AMBER)))
            });
        let identity = div()
            .flex()
            .flex_1()
            .min_w(px(160.))
            .items_center()
            .gap_3()
            .when(!b.is_null(), |d| d.child(self.projects.logo(b)))
            .child(
                col()
                    .flex_1()
                    .gap_0()
                    .child(
                        title(b["name"].as_str().unwrap_or(repo).to_owned())
                            .text_size(px(20.))
                            .truncate(),
                    )
                    .when(!b.is_null(), |d| d.child(metadata)),
            );
        if loading {
            return col().gap_3().child(nav).child(identity).child(
                card().child(hint(
                    b["activity"]
                        .as_str()
                        .filter(|activity| !activity.is_empty())
                        .unwrap_or("Loading slices…")
                        .to_owned(),
                )),
            );
        }
        let new_slice = Self::project_control(
            cx,
            style::icon("plus", 16.).text_color(rgb(style::SIDE)),
            "New slice",
            |s, w, cx| s.open_slice(w, cx),
        )
        .flex_none()
        .h(px(32.))
        .px_3()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .bg(rgb(GREEN))
        .text_color(rgb(style::SIDE))
        .hover(|s| s.bg(rgb(0x94d6b1)).text_color(rgb(style::SIDE)));
        let mut view = col()
            .gap_3()
            .child(nav.child(links))
            .child(row().flex_none().child(identity).child(new_slice));
        let mut shortcuts = row();
        for action in list(&b["actions"]) {
            shortcuts = shortcuts.child(self.quick_button(action, cx));
        }
        let has_actions = !list(&b["actions"]).is_empty();
        let mut tools = card().p_2();
        if has_actions {
            tools = tools
                .child(
                    hint("Quick actions")
                        .px_1()
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(shortcuts);
        }

        let mut utilities = row().gap_1();
        for (i, copy) in list(&b["copies"]).iter().enumerate() {
            let copy_id = text(&copy["id"]).to_owned();
            utilities = utilities.child(div().id(("copy", i)).max_w_full().child(
                Self::project_control(
                    cx,
                    style::icon("copy", 14.),
                    format!("Copy {}", text(&copy["label"])),
                    move |s, _, cx| {
                        let Some(copy) =
                            list(&s.board["copies"]).iter().find(|a| a["id"] == copy_id)
                        else {
                            return;
                        };
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            text(&copy["text"]).to_owned(),
                        ));
                        s.message = "Copied".into();
                    },
                ),
            ));
        }
        let unreleased = &b["unreleased"];
        if !unreleased.is_null() {
            utilities = utilities.child(Self::project_control(
                cx,
                style::icon("git-commit-horizontal", 14.),
                format!("Unreleased · {}", count(&unreleased["count"])),
                |s, _, _| {
                    s.inspect = Some(("unreleased", Value::Null, s.board["unreleased"].clone()));
                },
            ));
        }
        let has_hub = !text(&b["hub"]["pane"]).is_empty();
        if has_hub {
            utilities = utilities.child(Self::project_control(
                cx,
                style::icon("rotate-ccw", 14.),
                "Restart orchestrator",
                |s, w, cx| {
                    s.prompt(
                        "Restart this orchestrator?".into(),
                        json!({"op":"hub-restart"}),
                        None,
                        w,
                        cx,
                    )
                },
            ));
        }
        let has_utilities = !list(&b["copies"]).is_empty() || !unreleased.is_null() || has_hub;
        if has_utilities {
            tools = tools
                .when(has_actions, |d| {
                    d.child(div().h(px(1.)).bg(rgb(style::BORDER)))
                })
                .child(utilities);
        }
        if has_actions || has_utilities {
            view = view.child(tools);
        }
        for (i, worker) in list(&b["sides"])
            .iter()
            .chain(list(&b["spawns"]))
            .enumerate()
        {
            view = view.child(card().child(self.worker(worker, cx).id(("worker", i))));
        }

        let groups = list(&b["groups"]);
        let mut active = groups.iter().filter(|g| g["id"] != "merged").peekable();
        if b["status"] == "idle" && active.peek().is_none() {
            view = view.child(
                col()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .py_3()
                    .child(
                        row()
                            .child(style::icon("layers", 16.))
                            .child(title("No active slices").text_size(px(14.))),
                    )
                    .child(hint("Choose New slice to describe your next task.").text_center()),
            );
        }
        let history = groups.iter().find(|g| g["id"] == "merged");
        for group in active.chain(history) {
            if group["id"] == "merged" {
                let recent = list(&group["slices"]).len() as u64;
                let total = count(&b["merged"]).max(recent);
                let arrow = if self.view.merged {
                    "chevron-down"
                } else {
                    "chevron-right"
                };
                view = view.child(
                    Self::project_control(
                        cx,
                        style::icon(arrow, 15.),
                        "Merged history",
                        |s, _, _| s.view.merged = !s.view.merged,
                    )
                    .flex_none()
                    .h(px(36.))
                    .px_2()
                    .gap_2()
                    .bg(rgb(style::PANEL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(13.))
                    .text_color(rgb(style::FG))
                    .child(div().flex_1())
                    .child(hint(if recent < total {
                        format!("Latest {recent} of {total}")
                    } else {
                        total.to_string()
                    })),
                );
                if !self.view.merged {
                    continue;
                }
            } else {
                view = view.child(
                    row()
                        .mt_2()
                        .child(title(text(&group["title"]).to_owned()))
                        .child(
                            hint(list(&group["slices"]).len().to_string())
                                .px_2()
                                .rounded_full()
                                .bg(rgb(style::SELECTED)),
                        )
                        .child(div().h(px(1.)).flex_1().bg(rgb(style::BORDER))),
                );
            }
            for slice in list(&group["slices"]) {
                view = view.child(
                    self.slice(slice, cx)
                        .id(SharedString::from(text(&slice["id"]).to_owned())),
                );
            }
        }
        view
    }

    fn slice(&self, sl: &Value, cx: &Context<Self>) -> Div {
        let id = text(&sl["id"]);
        let expanded = self.view.expanded.as_deref() == Some(id);
        let state = text(&sl["status"]);
        let mut top = row()
            .child(badge(state))
            .child(title(text(&sl["title"]).to_owned()).text_size(px(16.)))
            .child(div().flex_1())
            .child(hint(text(&sl["updated"]).to_owned()));
        if !text(&sl["where"]).is_empty() {
            top = top.child(badge(text(&sl["where"])));
        }
        let branch = text(&sl["branch"]);
        let mut info = row()
            .child(style::icon("git-branch", 14.))
            .child(hint(id.to_owned()));
        if !branch.is_empty() && branch != id {
            info = info.child(hint(branch.to_owned()));
        }
        let diff = &sl["diff"];
        if !diff.is_null() {
            let files = count(&diff["files"]);
            info = info
                .child(hint(if files == 1 {
                    "1 file".into()
                } else {
                    format!("{files} files")
                }))
                .child(hint(format!("+{}", count(&diff["add"]))).text_color(rgb(GREEN)))
                .child(hint(format!("−{}", count(&diff["del"]))).text_color(rgb(RED)));
        }
        let mut item = card()
            .p_4()
            .gap_3()
            .border_l_2()
            .border_color(rgba((tone(state) << 8) | 0x58))
            .child(col().gap_1().child(top).child(info));
        for key in ["ask", "activity", "reason"] {
            let line = text(&sl[key]);
            if !line.is_empty() && (key != "activity" || line != text(&sl["ask"])) {
                item = item.child(
                    div()
                        .line_height(px(20.))
                        .text_color(rgb(match key {
                            "ask" => AMBER,
                            "reason" => RED,
                            _ => style::FG,
                        }))
                        .child(line.to_owned()),
                );
            }
        }
        if let Some(bar) = progress(&sl["todo"]) {
            item = item.child(bar);
        }
        let show_summary = yes(&sl["ready"]) && !yes(&sl["merged"]);
        let mut has_details = false;
        for (field, label) in [
            ("changes", "Changes"),
            ("tests", "How to test"),
            ("checks", "Checks"),
            ("note", "Note"),
            ("feedback", "Feedback"),
            ("stacked", "Depends on"),
        ] {
            let value = &sl[field];
            let mut lines = list(value)
                .iter()
                .filter_map(Value::as_str)
                .chain(value.as_str())
                .filter(|s| !s.trim().is_empty())
                .peekable();
            if lines.peek().is_none() {
                continue;
            }
            let limit = match (show_summary, field) {
                (false, _) | (_, "note") => 0,
                (_, "changes") => 2,
                _ => 1,
            };
            let mut section = col()
                .gap_1()
                .child(hint(label).font_weight(FontWeight::SEMIBOLD));
            let mut shown = false;
            for (i, line) in lines.enumerate() {
                if i >= limit {
                    has_details = true;
                    if !expanded {
                        break;
                    }
                }
                shown = true;
                section = section.child(div().line_height(px(19.)).child(line.to_owned()));
            }
            if shown {
                item = item.child(section);
            }
        }
        if let Some(todo) = sl["todo"]["phases"].as_array() {
            for task in todo.iter().flat_map(|phase| list(&phase["tasks"])) {
                has_details = true;
                if !expanded {
                    break;
                }
                let done = task["status"] == "completed";
                item = item.child(
                    row()
                        .child(
                            style::icon(if done { "circle-check" } else { "square" }, 14.)
                                .text_color(rgb(if done { GREEN } else { MUTED })),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(text(&task["content"]).to_owned()),
                        ),
                );
            }
        }
        let mut buttons = row().pt_3().border_t_1().border_color(rgb(style::BORDER));
        for action in list(&sl["actions"]) {
            buttons = buttons.child(self.quick_button(action, cx));
        }
        if let Some(agent) = sl["agent"].as_str() {
            let agent = agent.to_owned();
            buttons = buttons.child(
                button(cx, "Chat", move |_, _, cx| {
                    cx.emit(PluginAction::OpenAgent(agent.clone()))
                })
                .text_color(rgb(BLUE)),
            );
        }
        if !sl["pick"].is_null() {
            let id = id.to_owned();
            buttons = buttons.child(button(cx, "Answer", move |s, w, cx| {
                let pick = list(&s.board["groups"])
                    .iter()
                    .flat_map(|g| list(&g["slices"]))
                    .find(|sl| sl["id"] == id);
                if let Some(sl) = pick {
                    let action = json!({"op":"pick-answer", "id":id, "pick":sl["pick"]});
                    s.prompt(
                        format!("{id} · {}", text(&sl["pick"]["ask"])),
                        action,
                        Some(String::new()),
                        w,
                        cx,
                    );
                }
            }));
        }
        if !sl["agent"].is_string()
            && !yes(&sl["ready"])
            && !yes(&sl["merged"])
            && let Some(pane) = sl["pane"].as_str()
        {
            let pane = pane.to_owned();
            let id = id.to_owned();
            buttons = buttons.child(button(cx, "Message", move |s, w, cx| {
                s.prompt(
                    format!("Message · {id}"),
                    json!({"op":"chat", "pane":pane, "readyId":null}),
                    Some(String::new()),
                    w,
                    cx,
                );
            }));
        }
        if has_details {
            let expand_id = id.to_owned();
            buttons = buttons.child(button(
                cx,
                if expanded { "Show less" } else { "Details" },
                move |s, _, _| s.view.expanded = (!expanded).then(|| expand_id.clone()),
            ));
        }
        for (label, method) in [("History", "slice.history"), ("Diff", "diff.meta")] {
            let id = id.to_owned();
            buttons = buttons.child(button(cx, label, move |s, _, _| {
                s.rpc(method, json!({"repo":s.repo, "id":id}))
            }));
        }
        if yes(&sl["working"]) && sl["worktree"].is_string() {
            let id = id.to_owned();
            buttons = buttons.child(button(cx, "Peek", move |s, _, _| {
                s.act(json!({"op":"peek", "id":id}))
            }));
        }
        if show_summary {
            let stack = list(&sl["stacked"]).len();
            let label = if stack > 0 {
                format!("Approve + land {}", stack + 1)
            } else {
                "Approve".into()
            };
            let approve_id = id.to_owned();
            let feedback_id = id.to_owned();
            buttons = buttons
                .child(div().flex_1())
                .child(button(cx, "Needs changes", move |s, w, cx| {
                    s.prompt(
                        format!("Send {feedback_id} back · what should change?"),
                        json!({"op":"feedback","id":feedback_id}),
                        Some(String::new()),
                        w,
                        cx,
                    );
                }))
                .child(
                    button(cx, label, move |s, _, _| {
                        s.act(json!({"op":"approve","id":approve_id}))
                    })
                    .px_3()
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(style::GREEN))
                    .hover(|d| d.bg(rgb(0x258656)))
                    .child(style::icon("check", 15.).text_color(rgb(style::FG))),
                );
        }
        let mut media = row();
        let shots = list(&sl["shots"]);
        let gallery_open = self.view.gallery.as_deref() == Some(id);
        let visible = if gallery_open {
            shots.len()
        } else {
            shots.len().min(3)
        };
        for (i, shot) in shots[..visible].iter().enumerate() {
            let name = shot["name"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| format!("Shot {}", i + 1));
            let path = text(&shot["path"]);
            let control = if !yes(&sl["merged"]) {
                let preview = div()
                    .w_full()
                    .h(px(88.))
                    .rounded_md()
                    .overflow_hidden()
                    .bg(rgb(style::SIDE))
                    .when_some(self.projects.thumbnail(path), |d, image| {
                        d.child(image.object_fit(ObjectFit::Contain))
                    });
                let path = path.to_owned();
                col()
                    .id(("preview-shot", i))
                    .w(px(164.))
                    .max_w_full()
                    .gap_1()
                    .p_1()
                    .cursor_pointer()
                    .rounded_md()
                    .bg(rgb(style::SELECTED))
                    .hover(|d| d.bg(rgb(style::BUBBLE)))
                    .child(preview)
                    .child(hint(name.clone()).truncate().px_1())
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.open_image(&name, &path, window, cx);
                    }))
            } else {
                Self::image_button(cx, &name, path)
            };
            media = media.child(div().id(("shot", i)).child(control));
        }
        if shots.len() > 3 {
            let label = if gallery_open {
                "Show fewer".to_owned()
            } else {
                format!("+{} more", shots.len() - 3)
            };
            let slice_id = id.to_owned();
            media = media.child(button(cx, label, move |s, _, cx| {
                s.view.gallery = (!gallery_open).then(|| slice_id.clone());
                s.load_images(cx);
            }));
        }
        if let Some(sheet) = sl["sheet"].as_str() {
            media = media.child(Self::image_button(cx, "Contact sheet", sheet));
        }
        for (i, video) in list(&sl["videos"]).iter().enumerate() {
            let label = video["label"].as_str().unwrap_or("Video");
            let poster = text(&video["poster"]);
            if let Some(url) = video["url"]
                .as_str()
                .filter(|url| url.starts_with("https://"))
            {
                let label: SharedString = label.to_owned().into();
                let url = url.to_owned();
                let tile = col()
                    .id(("video", i))
                    .w(px(164.))
                    .max_w_full()
                    .gap_1()
                    .p_1()
                    .cursor_pointer()
                    .rounded_md()
                    .bg(rgb(style::SELECTED))
                    .hover(|d| d.bg(rgb(style::BUBBLE)))
                    .child(
                        div()
                            .w_full()
                            .h(px(88.))
                            .relative()
                            .rounded_md()
                            .overflow_hidden()
                            .bg(rgb(style::SIDE))
                            .when_some(self.projects.thumbnail(poster), |d, image| {
                                d.child(image.object_fit(ObjectFit::Contain))
                            })
                            .child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .rounded_full()
                                            .size(px(34.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .bg(rgba(0x000000bb))
                                            .child(style::icon("play", 18.)),
                                    ),
                            )
                            .when_some(video["duration"].as_f64(), |d, duration| {
                                let secs = duration.round() as u64;
                                d.child(
                                    div()
                                        .absolute()
                                        .bottom_1()
                                        .right_1()
                                        .rounded_sm()
                                        .px_1()
                                        .bg(rgba(0x000000cc))
                                        .text_size(px(11.))
                                        .child(format!("{}:{:02}", secs / 60, secs % 60)),
                                )
                            }),
                    )
                    .child(hint(label.clone()).truncate().px_1())
                    .on_click(move |_, window, cx| {
                        Viewer::video(label.clone(), url.clone(), window, cx)
                    });
                media = media.child(tile);
            } else if !poster.is_empty() {
                media = media.child(
                    div()
                        .id(("poster", i))
                        .child(Self::image_button(cx, label, poster)),
                );
            }
        }
        for (i, preview) in list(&sl["previews"]).iter().enumerate() {
            let label = preview["name"].as_str().unwrap_or("Preview");
            let url = text(&preview["url"]);
            if let Some(button) = link(cx, label, url) {
                media = media.child(div().id(("preview", i)).child(button));
            }
        }
        if let Some(pr) = link(cx, "Pull request", text(&sl["pr"])) {
            media = media.child(pr);
        }
        if sl["sheet"].is_string()
            || sl["pr"].is_string()
            || ["shots", "previews", "videos"]
                .iter()
                .any(|k| !list(&sl[*k]).is_empty())
        {
            item = item.child(media);
        }
        if let Some(label) = self.model_labels.get(text(&sl["agent"])) {
            buttons = buttons.child(hint(label.clone()).ml_auto().flex_none());
        }
        item.children(self.view.timelines.slot(sl, cx))
            .child(buttons)
    }

    fn image_button(cx: &Context<Self>, label: &str, path: &str) -> Stateful<Div> {
        let path = path.to_owned();
        let label = label.to_owned();
        button(cx, label.clone(), move |s, window, cx| {
            s.open_image(&label, &path, window, cx)
        })
        .child(Icon::new(IconName::Eye))
    }

    fn open_image(&mut self, label: &str, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let request = Viewer::board(
            label.to_owned().into(),
            self.projects.thumbnail_asset(path),
            window,
            cx,
        );
        self.sender.send(json!({"type":"plugin.rpc", "token":{"preview":request.entity_id().as_u64()}, "method":"media.image", "input":{"path":path,"size":"full"}}));
        self.image_request = Some(request);
    }

    fn machine(&self, cx: &Context<Self>) -> Div {
        let stats = &self.stats;
        let mut view = col().gap_3().child(
            row()
                .child(title(text(&stats["host"]).to_owned()))
                .child(button(cx, "Refresh sample", |s, _, _| {
                    s.rpc("stats.refresh", json!({}))
                })),
        );
        if let Some(error) = stats["error"].as_str() {
            view = view.child(hint(error.to_owned()).text_color(rgb(RED)));
        }
        if stats["metrics"].is_null() {
            view = view.child(hint("Waiting for a sample…"));
        }
        let mut metrics = row();
        for metric in list(&stats["metrics"]) {
            let ratio = metric[3].as_f64().unwrap_or_default();
            metrics = metrics.child(
                card()
                    .w(px(181.))
                    .child(hint(text(&metric[0]).to_owned()))
                    .child(title(text(&metric[1]).to_owned()).text_size(px(20.)))
                    .child(gauge(ratio, if ratio > 0.9 { AMBER } else { BLUE }))
                    .child(hint(text(&metric[2]).to_owned())),
            );
        }
        view = view.child(metrics);
        let mut cores = row();
        for core in list(&stats["cores"]) {
            cores = cores.child(
                div()
                    .w(px(24.))
                    .child(gauge(core.as_f64().unwrap_or_default(), GREEN)),
            );
        }
        view = view.child(cores).child(title("OMP usage · remaining"));
        if self.usage.is_null() {
            view = view.child(hint("Reading provider limits…"));
        } else if list(&self.usage).is_empty() {
            view = view.child(hint("No usage data."));
        }
        let mut providers = row();
        for provider in list(&self.usage) {
            let mut body = card().w(px(258.)).child(title(format!(
                "{}   {} accounts",
                text(&provider["name"]),
                count(&provider["accounts"])
            )));
            for limit in list(&provider["limits"]) {
                let left = limit["left"].as_f64().unwrap_or_default();
                let reset = limit["resetsIn"]
                    .as_f64()
                    .map(|ms| format!(" · resets in {:.0}m", (ms / 60000.).ceil()))
                    .unwrap_or_default();
                body = body
                    .child(hint(format!(
                        "{}   {:.0}%{reset}",
                        text(&limit["label"]),
                        left * 100.
                    )))
                    .child(gauge(
                        left,
                        if left < 0.1 {
                            RED
                        } else if left < 0.3 {
                            AMBER
                        } else {
                            GREEN
                        },
                    ));
            }
            providers = providers.child(body);
        }
        view = view.child(providers);
        if stats["count"].is_number() {
            let mut processes = card().child(
                row()
                    .child(title(format!("{} processes", count(&stats["count"]))))
                    .child(
                        button(cx, "CPU", |s, _, _| s.show_memory = false)
                            .when(!self.show_memory, |d| d.text_color(rgb(BLUE))),
                    )
                    .child(
                        button(cx, "Memory", |s, _, _| s.show_memory = true)
                            .when(self.show_memory, |d| d.text_color(rgb(BLUE))),
                    ),
            );
            for group in list(&stats[if self.show_memory { "memory" } else { "cpu" }]) {
                processes = processes.child(
                    row()
                        .child(div().flex_1().truncate().child(format!(
                            "{}  ×{}",
                            text(&group["name"]),
                            count(&group["count"])
                        )))
                        .child(hint(format!(
                            "{:.1}% CPU    {:.0} MiB",
                            group["cpu"].as_f64().unwrap_or_default(),
                            group["rssKb"].as_f64().unwrap_or_default() / 1024.
                        ))),
                );
            }
            view = view.child(processes);
        }
        view
    }

    fn form(&self, form: &Form, cx: &mut Context<Self>) -> Div {
        let mut view = card().gap_3().child(title(form.title.clone()));
        let a = &form.action;
        if a["op"] == "pick-answer" {
            let multi = yes(&a["pick"]["multi"]);
            for (i, option) in list(&a["pick"]["options"]).iter().enumerate() {
                let mut options = row().id(("option", i)).child(
                    option["label"]
                        .as_str()
                        .unwrap_or(text(&option["id"]))
                        .to_owned(),
                );
                if let Some(path) = option["image"]
                    .as_str()
                    .or_else(|| option["thumb"].as_str())
                {
                    options = options.child(Self::image_button(cx, "View", path));
                }
                for (label, pick) in [("Pick", true), ("Reject", false)] {
                    let id = text(&option["id"]).to_owned();
                    let selected = form.marks.get(&id) == Some(&pick);
                    options = options.child(
                        button(cx, label, move |s, _, _| {
                            if let Some(form) = &mut s.form {
                                if selected {
                                    form.marks.remove(&id);
                                } else {
                                    if pick && !multi {
                                        form.marks.retain(|_, p| !*p);
                                    }
                                    form.marks.insert(id.clone(), pick);
                                }
                            }
                        })
                        .when(selected, |d| {
                            d.text_color(rgb(if pick { GREEN } else { RED }))
                        }),
                    );
                }
                view = view
                    .child(options)
                    .child(hint(text(&option["caption"]).to_owned()));
            }
            view = view.child(hint("Optional note"));
        }
        if let Some(files) = &form.files {
            view = view.child(
                div()
                    .bg(rgb(style::BG))
                    .rounded_md()
                    .p_3()
                    .child(files.update(cx, |f, c| f.field(self.pending.is_some(), c))),
            );
        } else if let Some(editor) = &form.editor {
            view = view.child(Input::new(editor));
        }
        let submit = match text(&a["op"]) {
            "notes.write" => "Save notes",
            "feedback" | "chat" | "pick-answer" => "Send",
            _ => "Confirm",
        };
        if self.pending.is_none() {
            view = view.child(
                row()
                    .child(button(cx, submit, |s, _, cx| s.submit(cx)).text_color(rgb(GREEN)))
                    .child(button(cx, "Cancel", |s, _, _| s.clear_dialog())),
            );
        }
        view
    }

    fn inspect(&self, method: &str, input: &Value, out: &Value, cx: &Context<Self>) -> Div {
        let mut view = card().child(
            row()
                .child(button(cx, "Back", |s, _, _| s.clear_dialog()))
                .child(title(text(&input["id"]).to_owned())),
        );
        match method {
            "notes.read" => {
                view = view
                    .child(hint(text(&out["path"]).to_owned()))
                    .child(button(cx, "Edit notes", |s, w, cx| {
                        if let Some((_, _, out)) = s.inspect.take() {
                            s.prompt(
                                "Project notes".into(),
                                json!({"op":"notes.write"}),
                                Some(text(&out["text"]).to_owned()),
                                w,
                                cx,
                            );
                        }
                    }))
                    .child(text(&out["text"]).to_owned());
            }
            "slice.history" => {
                view = view.child(title("History"));
                if list(&out["entries"]).is_empty() {
                    view = view.child(hint("No history yet."));
                }
                for entry in list(&out["entries"]) {
                    view = view.child(
                        row()
                            .child(hint(text(&entry["at"]).to_owned()))
                            .child(badge(text(&entry["status"])))
                            .child(text(&entry["note"]).to_owned()),
                    );
                }
            }
            "diff.meta" => {
                view = view.child(hint(text(&out["range"]).to_owned()));
                if list(&out["files"]).is_empty() {
                    view = view.child(hint("No files changed."));
                }
                for file in list(&out["files"]) {
                    let path = text(&file["path"]).to_owned();
                    let id = text(&input["id"]).to_owned();
                    view = view.child(button(
                        cx,
                        format!("{path}  +{} −{}", count(&file["add"]), count(&file["del"])),
                        move |s, _, _| {
                            s.rpc("diff.patch", json!({"repo":s.repo, "id":id, "path":path}));
                        },
                    ));
                }
            }
            "diff.patch" => {
                let id = text(&input["id"]).to_owned();
                view = view
                    .child(button(cx, "All files", move |s, _, _| {
                        s.rpc("diff.meta", json!({"repo":s.repo, "id":id}))
                    }))
                    .child(title(text(&input["path"]).to_owned()))
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(px(12.))
                            .child(text(&out["patch"]).to_owned()),
                    );
                if yes(&out["cut"]) {
                    view = view.child(hint("Patch truncated by verify-board."));
                }
            }
            _ => {
                view = view
                    .child(title("Unreleased changes"))
                    .child(button(cx, "Refresh commits", |s, _, _| {
                        s.act(json!({"op":"unreleased"}))
                    }))
                    .child(text(&out["note"]).to_owned())
                    .child(hint(text(&out["error"]).to_owned()).text_color(rgb(RED)));
                for commit in list(&out["commits"]) {
                    view = view.child(format!(
                        "{}   {}   {}",
                        text(&commit["sha"]),
                        text(&commit["title"]),
                        text(&commit["author"])
                    ));
                }
            }
        }
        view
    }
}

impl Render for Plugins {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let source = if self.page == "machine" { STATS } else { BOARD };
        let mut root = col()
            .size_full()
            .min_h_0()
            .gap_0()
            .bg(rgb(style::BG))
            .text_color(rgb(style::FG))
            .text_size(px(13.));
        if self.page != "board" || !self.enabled(BOARD) {
            let mut tools = row()
                .px_3()
                .py_2()
                .flex_none()
                .child(button(cx, "Back to projects", |s, _, cx| {
                    s.navigate("board", None, cx)
                }))
                .child(title(if self.page == "machine" && self.enabled(STATS) {
                    "Machine"
                } else {
                    "Plugin access"
                }));
            if self.page == "access" || !self.enabled(source) {
                tools = tools.child(button(cx, "Refresh", |s, _, _| {
                    s.sender.send(json!({"type":"plugin.refresh"}))
                }));
            }
            root = root.child(tools);
        }
        for (key, message) in &self.errors {
            if key == source
                || key == "request"
                || key == "catalog"
                || (key == "usage" && self.page == "machine")
            {
                root = root.child(hint(message.clone()).text_color(rgb(RED)).px_3().py_1());
            }
        }
        if let Some(req) = &self.pending {
            root = root.child(
                hint(format!("{}…", req.method))
                    .px_3()
                    .py_1()
                    .text_color(rgb(BLUE)),
            );
        } else if !self.message.is_empty() {
            root = root.child(
                hint(self.message.clone())
                    .px_3()
                    .py_1()
                    .text_color(rgb(GREEN)),
            );
        }
        let (key, body) = if self.page == "access" || !self.enabled(source) {
            ("access", self.access(cx))
        } else if let Some(form) = &self.form {
            ("form", self.form(form, cx))
        } else if let Some((method, input, out)) = &self.inspect {
            (*method, self.inspect(method, input, out, cx))
        } else if self.page == "machine" {
            ("machine", self.machine(cx))
        } else if self.repo.is_some() {
            return root.child(self.view.timelines.project(&self.project_view));
        } else if self.cache.library.is_null() {
            (
                "loading",
                col().child(hint("Waiting for the project board…")),
            )
        } else {
            root = root.child(self.project_filters(cx).px_3().pt_3());
            ("projects", self.projects(cx))
        };
        root.child(
            div()
                .id(key)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .when(key == "projects", |d| {
                    d.track_scroll(&self.cache.library_scroll)
                })
                .p_3()
                .child(body),
        )
    }
}
