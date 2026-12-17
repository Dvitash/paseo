use crate::{
    bridge::Sender,
    style::{px, *},
};
use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputEvent, InputState};
use serde_json::{Value, json};

const PRESETS: [(&str, &str); 5] = [
    ("Every minute", "* * * * *"),
    ("Every hour", "0 * * * *"),
    ("Daily 9:00", "0 9 * * *"),
    ("Weekdays 9:00", "0 9 * * 1-5"),
    ("Mondays 9:00", "0 9 * * 1"),
];

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}
fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn named<'a>(values: &'a Value, id: &str) -> &'a Value {
    items(values)
        .iter()
        .find(|v| v["id"] == id)
        .unwrap_or(&Value::Null)
}
fn col() -> Div {
    div().flex().flex_col().min_w_0()
}
fn row() -> Div {
    div().flex().items_center().min_w_0()
}
fn button(id: impl Into<ElementId>) -> Stateful<Div> {
    row()
        .id(id)
        .justify_center()
        .flex_none()
        .cursor_pointer()
        .rounded_full()
        .h(px(32.))
        .gap(space_px(8.))
        .hover(|s| s.bg(rgb(HOVER())))
}
fn field(label: &'static str, control: impl IntoElement) -> Div {
    col()
        .flex_none()
        .gap(space_px(8.))
        .child(
            div()
                .line_height(text_px(16.))
                .text_color(rgb(SOFT()))
                .child(label),
        )
        .child(control)
}
fn input(state: &Entity<InputState>, multi: bool) -> Input {
    let input = Input::new(state)
        .appearance(false)
        .text_color(rgb(FG()))
        .text_size(text_px(14.))
        .bg(rgb(FIELD()))
        .rounded(radius_px(8.))
        .px(space_px(13.))
        .py(space_px(if multi { 12. } else { 6. }));
    Styled::h(input, px(if multi { 106. } else { 32. }))
}
fn editor(
    placeholder: &'static str,
    value: &str,
    multi: bool,
    window: &mut Window,
    cx: &mut Context<Schedules>,
) -> Entity<InputState> {
    let editor = cx.new(|cx| {
        let s = InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value.to_owned());
        if multi { s.multi_line(true).rows(4) } else { s }
    });
    cx.subscribe(&editor, |this, editor, event, cx| {
        if matches!(event, InputEvent::Change) {
            if let Some(f) = &mut this.form
                && f.cron == editor
            {
                f.preview.clear();
                f.valid = false;
                f.preview(&this.sender, cx);
            }
            cx.notify();
        }
    })
    .detach();
    editor
}

struct Form {
    original: Value,
    name: Entity<InputState>,
    prompt: Entity<InputState>,
    cron: Entity<InputState>,
    limit: Entity<InputState>,
    preview: String,
    valid: bool,
    cwd: String,
    provider: String,
    model: String,
    thinking: String,
    mode: String,
    archive: bool,
    worktree: bool,
    options: Value,
}

impl Form {
    fn preview(&self, sender: &Sender, cx: &App) {
        sender.send(
            json!({"type":"schedules.preview", "expression":self.cron.read(cx).value().trim(),
            "timezone":self.original["timezone"]}),
        );
    }
    fn heartbeat(&self) -> bool {
        self.original["heartbeat"] == true
    }
    fn limit(&self, cx: &App) -> Option<u64> {
        self.limit
            .read(cx)
            .value()
            .trim()
            .parse()
            .ok()
            .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
    }
    fn valid_limit(&self, cx: &App) -> bool {
        self.limit.read(cx).value().trim().is_empty() || self.limit(cx).is_some()
    }
    fn can_save(&self, cx: &App) -> bool {
        if !self.valid {
            return false;
        }
        if self.heartbeat() {
            return self.cron.read(cx).value().trim() != text(&self.original["expression"]);
        }
        self.valid_limit(cx)
            && !self.cwd.is_empty()
            && !self.provider.is_empty()
            && !self.prompt.read(cx).value().trim().is_empty()
    }
    fn command(&self, cx: &App) -> Value {
        json!({"type":"schedules.save", "id":self.original["id"], "heartbeat":self.heartbeat(),
            "name":self.name.read(cx).value().trim(), "prompt":self.prompt.read(cx).value().trim(),
            "maxRuns":self.limit(cx), "expression":self.cron.read(cx).value().trim(),
            "original":self.original["expression"], "timezone":self.original["timezone"],
            "cwd":self.cwd, "model":self.model, "provider":self.provider, "modeId":self.mode,
            "thinking":self.thinking, "archive":self.archive, "lifecycle":self.options["lifecycle"],
            "isolation":if self.worktree { "worktree" } else { "local" }})
    }
    fn load_options(&mut self, sender: &Sender) {
        self.options = Value::Null;
        sender.send(json!({"type":"schedules.options", "cwd":self.cwd}));
    }
    fn catalog<'a>(&'a self, fallback: &'a Value) -> &'a Value {
        if items(&self.options["providers"])
            .iter()
            .any(|p| !items(&p["models"]).is_empty())
        {
            &self.options["providers"]
        } else {
            fallback
        }
    }
    fn selection(provider: &Value, model: &Value) -> (String, String, String) {
        (
            text(&provider["id"]).to_owned(),
            text(&model["id"]).to_owned(),
            text(&model["defaultThinking"]).to_owned(),
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Project,
    Model,
    Thinking,
    Mode,
    Isolation,
    Cadence,
    Actions(usize),
}
struct Popup {
    menu: Menu,
    position: Point<Pixels>,
    search: Option<Entity<InputState>>,
}

pub struct Schedules {
    sender: Sender,
    projects: Vec<(String, String)>,
    providers: Value,
    rows: Value,
    ended: bool,
    pending: bool,
    error: Option<String>,
    form: Option<Form>,
    popup: Option<Popup>,
    deleting: Option<usize>,
    focus: FocusHandle,
}

impl Schedules {
    pub fn new(sender: Sender, _: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            sender,
            projects: Vec::new(),
            providers: Value::Null,
            rows: Value::Null,
            ended: false,
            pending: false,
            error: None,
            form: None,
            popup: None,
            deleting: None,
            focus: cx.focus_handle(),
        }
    }

    pub fn open(
        &mut self,
        cwd: &str,
        models: &Value,
        projects: &[(String, String)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.projects.clear();
        self.projects.extend_from_slice(projects);
        if self.projects.is_empty() && !cwd.is_empty() {
            self.projects.push((cwd.to_owned(), cwd.to_owned()));
        }
        self.providers = models["providers"].clone();
        self.focus.focus(window);
        if !self.pending {
            self.popup = None;
            self.dismiss(cx);
            self.ended = false;
            self.refresh(cx);
        }
    }

    fn request(&mut self, command: Value, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.error = None;
        self.popup = None;
        self.sender.send(command);
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.request(json!({"type":"schedules.list"}), cx);
    }
    pub fn event(&mut self, event: &Value, cx: &mut Context<Self>) {
        match text(&event["type"]) {
            "schedules.list" => {
                self.pending = false;
                self.rows = event["rows"].clone();
            }
            "schedules.changed" => {
                self.pending = false;
                if self.form.as_ref().is_some_and(|f| f.original.is_null()) {
                    self.ended = false;
                }
                self.dismiss(cx);
                self.refresh(cx);
            }
            "schedules.preview" => {
                let Some(f) = &mut self.form else { return };
                if event["expression"] != f.cron.read(cx).value().trim() {
                    return;
                }
                f.valid = event["error"].is_null();
                f.preview = text(&event["label"]).to_owned();
            }
            "schedules.options" => {
                let Some(f) = &mut self.form else { return };
                if event["cwd"] != f.cwd {
                    return;
                }
                f.options = event.clone();
                if f.provider.is_empty() {
                    let providers = items(f.catalog(&self.providers));
                    let mut available =
                        providers.iter().filter(|p| !items(&p["models"]).is_empty());
                    let selection = available
                        .clone()
                        .find(|p| p["id"] == "omp")
                        .or_else(|| available.next())
                        .map(|provider| {
                            let models = &provider["models"];
                            let model = items(models)
                                .iter()
                                .find(|m| m["id"] == provider["defaultModel"])
                                .unwrap_or(&models[0]);
                            Form::selection(provider, model)
                        });
                    if let Some(selection) = selection {
                        (f.provider, f.model, f.thinking) = selection;
                    } else {
                        self.error = Some(
                            "No models available. Select the project again to refresh.".into(),
                        );
                    }
                }
            }
            "schedules.error" => {
                if event["command"] == "schedules.options" {
                    if self.form.as_ref().is_none_or(|f| event["cwd"] != f.cwd) {
                        return;
                    }
                } else {
                    self.pending = false;
                }
                self.error = Some(text(&event["message"]).to_owned());
            }
            _ => return,
        }
        cx.notify();
    }

    fn edit(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.error = None;
        self.popup = None;
        let original = index.map(|ix| self.rows[ix].clone()).unwrap_or_default();
        let config = &original["config"];
        let max_runs = original["maxRuns"]
            .as_u64()
            .map(|n| n.to_string())
            .unwrap_or_default();
        let mut f = Form {
            name: editor("Optional", text(&original["name"]), false, window, cx),
            prompt: editor(
                "What should the agent do each run?",
                text(&original["prompt"]),
                true,
                window,
                cx,
            ),
            cron: editor(
                "0 9 * * *",
                original["expression"].as_str().unwrap_or(PRESETS[1].1),
                false,
                window,
                cx,
            ),
            limit: editor("Unlimited", &max_runs, false, window, cx),
            preview: String::new(),
            valid: false,
            cwd: text(&config["cwd"]).to_owned(),
            provider: text(&config["provider"]).to_owned(),
            model: text(&config["model"]).to_owned(),
            thinking: text(&config["thinkingOptionId"]).to_owned(),
            mode: text(&config["modeId"]).to_owned(),
            archive: config["archiveOnFinish"] != false,
            worktree: config["isolation"] == "worktree",
            options: Value::Null,
            original,
        };
        f.preview(&self.sender, cx);
        if !f.cwd.is_empty() {
            f.load_options(&self.sender);
        }
        self.focus.focus(window);
        self.form = Some(f);
        cx.notify();
    }
    pub(crate) fn has_dialog(&self) -> bool {
        self.form.is_some() || self.deleting.is_some() || self.popup.is_some()
    }

    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        if self.popup.take().is_none() {
            self.form = None;
            self.deleting = None;
            self.error = None;
        }
        cx.notify();
    }
    fn popup(
        &mut self,
        menu: Menu,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending {
            return;
        }
        let search = match menu {
            Menu::Project => Some("Search projects..."),
            Menu::Model => Some("Search models..."),
            _ => None,
        }
        .map(|label| {
            let search = editor(label, "", false, window, cx);
            search.update(cx, |s, cx| s.focus(window, cx));
            search
        });
        if search.is_none() {
            self.focus.focus(window);
        }
        self.popup = Some(Popup {
            menu,
            position,
            search,
        });
        cx.notify();
    }
    fn project(&self, cwd: &str) -> String {
        self.projects
            .iter()
            .find(|(path, _)| path == cwd)
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| cwd.to_owned())
    }
    fn new_button(&self, id: &'static str, cx: &Context<Self>) -> Stateful<Div> {
        button(id)
            .px(space_px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(rgb(FG()))
            .text_color(rgb(SIDE()))
            .hover(|s| s.opacity(0.86))
            .child(icon("plus", 14.).text_color(rgb(SIDE())))
            .child("New schedule")
            .on_click(cx.listener(|this, _, window, cx| this.edit(None, window, cx)))
    }
    fn empty(&self, ended: bool, cx: &Context<Self>) -> Div {
        col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap(space_px(16.))
            .child(icon("calendar-clock", 22.).text_color(rgb(SOFT())))
            .child(
                col()
                    .items_center()
                    .gap(space_px(8.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(text_px(15.))
                            .child(if ended {
                                "No ended schedules"
                            } else {
                                "No active schedules"
                            }),
                    )
                    .when(!ended, |s| {
                        s.child(
                            div()
                                .text_color(rgb(SOFT()))
                                .child("Schedules run agents on a cadence."),
                        )
                        .child(
                            row()
                                .id("schedule-docs")
                                .gap(space_px(4.))
                                .text_color(rgb(SOFT()))
                                .hover(|s| s.text_color(rgb(FG())))
                                .cursor_pointer()
                                .text_size(text_px(12.))
                                .line_height(text_px(14.))
                                .child("See docs")
                                .child(icon("arrow-up-right", 12.))
                                .on_click(|_, _, cx| {
                                    cx.open_url("https://paseo.sh/docs/schedules")
                                }),
                        )
                    }),
            )
            .when(!ended, |s| {
                s.child(self.new_button("empty-new-schedule", cx))
            })
    }
    fn list(&self, cx: &Context<Self>) -> Div {
        let mut body = col().size_full();
        if self.form.is_none()
            && self.deleting.is_none()
            && let Some(error) = &self.error
        {
            body = body.child(
                row()
                    .flex_none()
                    .gap(space_px(12.))
                    .justify_center()
                    .p_3()
                    .child(div().text_color(rgb(RED())).child(error.clone()))
                    .child(
                        button("retry")
                            .px_3()
                            .child("Try again")
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    ),
            );
        }
        if self.rows.is_null() {
            return body
                .items_center()
                .justify_center()
                .when(self.pending, |s| {
                    s.text_color(rgb(SOFT())).child("Loading schedules…")
                });
        }
        if items(&self.rows).is_empty() {
            return body.child(self.empty(false, cx));
        }
        let mut filters = row().rounded_full().bg(rgb(FIELD())).p(space_px(2.));
        for (ended, label) in [(false, "Active"), (true, "Ended")] {
            filters = filters.child(
                button(label)
                    .h(px(28.))
                    .px(space_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(SOFT()))
                    .when(self.ended == ended, |s| {
                        s.bg(rgb(PANEL()))
                            .border_1()
                            .border_color(rgb(LINE()))
                            .text_color(rgb(FG()))
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ended = ended;
                        cx.notify();
                    })),
            );
        }
        body = body.child(
            row()
                .flex_none()
                .justify_between()
                .px(space_px(24.))
                .py(space_px(16.))
                .child(filters)
                .child(self.new_button("new-schedule", cx)),
        );
        let mut card = col()
            .flex_none()
            .border_1()
            .border_color(rgb(LINE()))
            .bg(rgb(PANEL()))
            .rounded(radius_px(14.))
            .overflow_hidden();
        let mut first = true;
        for (i, r) in items(&self.rows)
            .iter()
            .enumerate()
            .filter(|(_, r)| r["ended"] == self.ended)
        {
            let config = &r["config"];
            let target = if r["heartbeat"] == true {
                text(&r["agent"]).to_owned()
            } else {
                format!(
                    "{} · {}",
                    self.project(text(&config["cwd"])),
                    text(&config["provider"])
                )
            };
            let badge = text(&r["badge"]);
            let color = match badge {
                "Active" => ACCENT(),
                "Target gone" => RED(),
                _ => SOFT(),
            };
            card = card.child(
                row()
                    .id(("schedule", i))
                    .p(space_px(16.))
                    .gap(space_px(12.))
                    .when(!first, |s| s.border_t_1().border_color(rgb(LINE())))
                    .hover(|s| s.bg(rgb(HOVER())))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.edit(Some(i), window, cx)),
                    )
                    .child(icon("calendar-clock", 16.).text_color(rgb(SOFT())))
                    .child(
                        col()
                            .flex_1()
                            .gap(space_px(5.))
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(text_px(15.))
                                    .child(text(&r["title"]).to_owned()),
                            )
                            .child(div().truncate().text_color(rgb(SOFT())).child(target))
                            .child(
                                div()
                                    .truncate()
                                    .text_color(rgb(SOFT()))
                                    .text_size(text_px(12.))
                                    .child(text(&r["meta"]).to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .rounded_full()
                            .px(space_px(10.))
                            .py(space_px(3.))
                            .bg(rgb(FIELD()))
                            .text_color(rgb(color))
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(text_px(12.))
                            .child(badge.to_owned()),
                    )
                    .child(
                        button(("actions", i))
                            .w(px(32.))
                            .child(icon("ellipsis-vertical", 16.))
                            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                cx.stop_propagation();
                                this.popup(Menu::Actions(i), e.position(), window, cx);
                            })),
                    ),
            );
            first = false;
        }
        if first {
            return body.child(self.empty(self.ended, cx));
        }
        body.child(
            col()
                .id("schedule-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(space_px(24.))
                .pb(space_px(24.))
                .child(card),
        )
    }

    fn choose(
        &mut self,
        menu: Menu,
        index: usize,
        sub: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.popup = None;
        self.focus.focus(window);
        let Some(f) = &mut self.form else { return };
        match menu {
            Menu::Project => {
                f.cwd.clone_from(&self.projects[index].0);
                f.worktree = false;
                self.error = None;
                f.load_options(&self.sender);
            }
            Menu::Model => {
                let provider = &f.catalog(&self.providers)[index];
                let model = &provider["models"][sub];
                let selection = Form::selection(provider, model);
                if f.provider != selection.0 {
                    f.mode.clear();
                }
                (f.provider, f.model, f.thinking) = selection;
            }
            Menu::Mode => {
                let provider = named(f.catalog(&self.providers), &f.provider);
                f.mode = text(&provider["modes"][index]["id"]).to_owned();
            }
            Menu::Thinking => {
                let provider = named(f.catalog(&self.providers), &f.provider);
                let model = named(&provider["models"], &f.model);
                f.thinking = text(&model["thinking"][index]).to_owned();
            }
            Menu::Isolation => f.worktree = index == 1,
            Menu::Cadence => {
                f.cron
                    .update(cx, |s, cx| s.set_value(PRESETS[index].1, window, cx));
                f.preview(&self.sender, cx);
            }
            Menu::Actions(_) => unreachable!(),
        }
        cx.notify();
    }
    fn select(
        &self,
        menu: Menu,
        label: &'static str,
        value: String,
        placeholder: &'static str,
        cx: &Context<Self>,
    ) -> Div {
        field(
            label,
            row()
                .id(label)
                .h(px(32.))
                .px(space_px(12.))
                .rounded(radius_px(8.))
                .bg(rgb(FIELD()))
                .border_1()
                .border_color(rgb(if menu == Menu::Cadence {
                    BORDER()
                } else {
                    FIELD()
                }))
                .hover(|s| s.border_color(rgb(BUBBLE())))
                .cursor_pointer()
                .when(value.is_empty(), |s| s.text_color(rgb(SOFT())))
                .child(div().flex_1().truncate().child(if value.is_empty() {
                    placeholder.to_owned()
                } else {
                    value
                }))
                .child(icon("chevron-down", 14.).text_color(rgb(SOFT())))
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    this.popup(menu, e.position(), window, cx)
                })),
        )
    }
    fn fields(&self, f: &Form, cx: &Context<Self>) -> Stateful<Div> {
        let mut body = col()
            .id("schedule-fields")
            .min_h_0()
            .overflow_y_scroll()
            .p(space_px(24.))
            .gap(space_px(16.));
        if f.heartbeat() {
            body = body.child(field(
                "Agent",
                div()
                    .truncate()
                    .child(text(&f.original["agent"]).to_owned()),
            ));
        } else {
            body = body
                .child(field("Name", input(&f.name, false)))
                .child(field("Prompt", input(&f.prompt, true)))
                .child(self.select(
                    Menu::Project,
                    "Project",
                    self.project(&f.cwd),
                    "Select project",
                    cx,
                ));
            if !f.cwd.is_empty() {
                let provider = named(f.catalog(&self.providers), &f.provider);
                let model = named(&provider["models"], &f.model);
                let model_label = if f.provider.is_empty() {
                    String::new()
                } else {
                    format!(
                        "{} · {}",
                        f.provider,
                        model["name"].as_str().unwrap_or(if f.model.is_empty() {
                            "Default model"
                        } else {
                            &f.model
                        })
                    )
                };
                body =
                    body.child(self.select(Menu::Model, "Model", model_label, "Select model", cx));
                if !items(&model["thinking"]).is_empty() {
                    body = body.child(self.select(
                        Menu::Thinking,
                        "Thinking",
                        f.thinking.clone(),
                        "Select thinking",
                        cx,
                    ));
                }
                if !items(&provider["modes"]).is_empty() {
                    let mode = named(&provider["modes"], &f.mode);
                    let label = mode["label"]
                        .as_str()
                        .or_else(|| mode["name"].as_str())
                        .unwrap_or(&f.mode);
                    body = body.child(self.select(
                        Menu::Mode,
                        "Mode",
                        label.to_owned(),
                        "Default mode",
                        cx,
                    ));
                }
                if f.options["worktree"] == true {
                    let label = if f.worktree {
                        "New worktree"
                    } else {
                        "Project directory"
                    };
                    body = body.child(self.select(
                        Menu::Isolation,
                        "Isolation",
                        label.to_owned(),
                        "",
                        cx,
                    ));
                }
                if f.options["lifecycle"] == true {
                    body = body.child(
                        row()
                            .id("archive-finish")
                            .flex_none()
                            .justify_between()
                            .cursor_pointer()
                            .text_color(rgb(SOFT()))
                            .child("Archive on finish")
                            .child(
                                row()
                                    .w(px(36.))
                                    .h(px(20.))
                                    .p(space_px(2.))
                                    .rounded_full()
                                    .bg(rgb(if f.archive { ACCENT() } else { BUBBLE() }))
                                    .when(f.archive, |s| s.justify_end())
                                    .child(div().size(px(16.)).bg(rgb(0xffffff)).rounded_full()),
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(f) = &mut this.form {
                                    f.archive = !f.archive;
                                    cx.notify();
                                }
                            })),
                    );
                }
            }
        }
        let expression = f.cron.read(cx).value();
        let preset = PRESETS
            .iter()
            .find(|(_, expr)| *expr == expression.trim())
            .map(|(name, _)| *name)
            .unwrap_or("Custom cron");
        body = body.child(
            col()
                .flex_none()
                .gap(space_px(12.))
                .child(self.select(Menu::Cadence, "Cadence", preset.to_owned(), "", cx))
                .child(input(&f.cron, false))
                .child(
                    div()
                        .text_size(text_px(12.))
                        .line_height(text_px(14.))
                        .text_color(rgb(if f.valid { SOFT() } else { RED() }))
                        .child(f.preview.clone()),
                ),
        );
        if !f.heartbeat() {
            body = body.child(field("Max runs", input(&f.limit, false))).when(
                !f.valid_limit(cx),
                |s| {
                    s.child(
                        div()
                            .text_color(rgb(RED()))
                            .child("Enter a positive whole number."),
                    )
                },
            );
        }
        body.when_some(self.error.as_ref(), |s, err| {
            s.child(div().text_color(rgb(RED())).child(err.clone()))
        })
    }
    fn dialog(&self, window: &Window, cx: &Context<Self>) -> Div {
        let (title, action, allowed, content) = if let Some(f) = &self.form {
            let new = f.original.is_null();
            let title = if new {
                "New schedule"
            } else if f.heartbeat() {
                "Edit heartbeat"
            } else {
                "Edit schedule"
            };
            let action = if new {
                "Create schedule"
            } else {
                "Save changes"
            };
            (
                title,
                action,
                f.can_save(cx),
                self.fields(f, cx).into_any_element(),
            )
        } else {
            let r = &self.rows[self.deleting.unwrap()];
            let title = if r["heartbeat"] == true {
                "Delete heartbeat"
            } else {
                "Delete schedule"
            };
            let content = col()
                .gap_2()
                .p(space_px(24.))
                .child(format!(
                    "Delete \"{}\"? This cannot be undone.",
                    text(&r["title"])
                ))
                .when_some(self.error.as_ref(), |s, err| {
                    s.child(div().text_color(rgb(RED())).child(err.clone()))
                });
            (title, "Delete", true, content.into_any_element())
        };
        let size = window.viewport_size();
        let enabled = allowed && !self.pending;
        let deleting = self.deleting.is_some();
        let panel = col().w(px(520.)).max_w(size.width - px(24.)).max_h(size.height - px(40.)).rounded(radius_px(16.)).overflow_hidden()
            .border_1().border_color(rgb(LINE())).bg(rgb(PANEL())).shadow_lg()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(row().h(px(60.)).flex_none().px(space_px(24.)).justify_between().border_b_1().border_color(rgb(LINE()))
                .font_weight(FontWeight::SEMIBOLD).text_size(text_px(16.))
                .child(title).child(button("close").size(px(28.)).text_color(rgb(SOFT())).child(icon("x", 14.))
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx)))))
            .child(content)
            .child(row().flex_none().h(px(64.)).px(space_px(24.)).gap(space_px(12.)).border_t_1().border_color(rgb(LINE()))
                .child(button("cancel").flex_1().bg(rgb(FIELD())).font_weight(FontWeight::MEDIUM).child("Cancel")
                    .hover(|s| s.bg(rgb(SELECTED())))
                    .on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))))
                .child(button("submit").flex_1().font_weight(FontWeight::SEMIBOLD)
                    .bg(rgb(if deleting { FIELD() } else { FG() }))
                    .text_color(rgb(if deleting { RED() } else { SIDE() }))
                    .hover(|s| s.opacity(0.86)).when(!enabled, |s| s.opacity(0.48).cursor_default())
                    .child(if self.pending { "Working…" } else { action })
                    .when(enabled, |s| s.on_click(cx.listener(|this, _, _, cx| {
                        if let Some(i) = this.deleting {
                            this.request(json!({"type":"schedules.delete","id":this.rows[i]["id"]}), cx);
                        } else if let Some(f) = &this.form && f.can_save(cx) {
                            this.request(f.command(cx), cx);
                        }
                    })))));
        row()
            .occlude()
            .w(size.width)
            .h(size.height)
            .justify_center()
            .bg(rgba(if is_light() { 0x00000047 } else { 0x0000008c }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.dismiss(cx)),
            )
            .child(panel)
    }
    fn choices(&self, popup: &Popup, cx: &Context<Self>) -> Div {
        let menu = popup.menu;
        let mut panel = col()
            .occlude()
            .rounded(radius_px(12.))
            .bg(rgb(PANEL()))
            .border_1()
            .border_color(rgb(BORDER()))
            .shadow_lg()
            .p(space_px(5.))
            .gap(space_px(4.))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.popup = None;
                this.focus.focus(window);
                cx.notify();
            }));
        if let Menu::Actions(i) = menu {
            let r = &self.rows[i];
            let mut actions = vec![("Edit", "pencil", "edit")];
            if r["heartbeat"] != true && r["ended"] != true {
                if r["badge"] == "Paused" {
                    actions.push(("Resume schedule", "play", "schedules.resume"));
                } else {
                    actions.push(("Pause schedule", "pause", "schedules.pause"));
                }
                actions.push(("Run now", "rotate-cw", "schedules.run"));
            }
            actions.push(("Delete", "trash-2", "delete"));
            for (label, glyph, op) in actions {
                panel = panel.child(
                    row()
                        .id(op)
                        .cursor_pointer()
                        .rounded(radius_px(6.))
                        .px_2()
                        .h(px(32.))
                        .gap_2()
                        .hover(|s| s.bg(rgb(SELECTED())))
                        .when(op == "delete", |s| s.text_color(rgb(RED())))
                        .child(icon(glyph, 14.))
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.popup = None;
                            match op {
                                "edit" => this.edit(Some(i), window, cx),
                                "delete" => {
                                    this.deleting = Some(i);
                                    this.error = None;
                                    cx.notify();
                                }
                                _ => this.request(json!({"type":op,"id":this.rows[i]["id"]}), cx),
                            }
                        })),
                );
            }
            return panel.w(px(190.));
        }
        let Some(f) = &self.form else { return panel };
        let mut search = String::new();
        if let Some(state) = &popup.search {
            panel = panel.child(input(state, false));
            search = state.read(cx).value().to_lowercase();
        }
        let mut list = col()
            .id("schedule-options")
            .max_h(px(248.))
            .overflow_y_scroll();
        let mut count = 0;
        let mut option = |i: usize, sub: usize, label: String, selected: bool| {
            if !search.is_empty() && !label.to_lowercase().contains(&search) {
                return;
            }
            list.extend([row()
                .id(("schedule-option", count))
                .h(px(32.))
                .flex_none()
                .px_2()
                .gap_2()
                .cursor_pointer()
                .rounded(radius_px(6.))
                .hover(|s| s.bg(rgb(SELECTED())))
                .child(div().truncate().flex_1().child(label))
                .when(selected, |s| {
                    s.child(icon("check", 14.).text_color(rgb(ACCENT())))
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.choose(menu, i, sub, window, cx)),
                )
                .into_any_element()]);
            count += 1usize;
        };
        let providers = f.catalog(&self.providers);
        let provider = named(providers, &f.provider);
        match menu {
            Menu::Project => {
                for (i, (path, name)) in self.projects.iter().enumerate() {
                    option(i, 0, name.clone(), *path == f.cwd);
                }
            }
            Menu::Model => {
                for (i, p) in items(providers).iter().enumerate() {
                    for (j, m) in items(&p["models"]).iter().enumerate() {
                        let label = format!(
                            "{} · {}",
                            text(&p["id"]),
                            m["name"].as_str().unwrap_or(text(&m["id"]))
                        );
                        option(i, j, label, p["id"] == f.provider && m["id"] == f.model);
                    }
                }
            }
            Menu::Thinking => {
                let model = named(&provider["models"], &f.model);
                for (i, t) in items(&model["thinking"]).iter().enumerate() {
                    option(i, 0, text(t).to_owned(), text(t) == f.thinking);
                }
            }
            Menu::Mode => {
                for (i, m) in items(&provider["modes"]).iter().enumerate() {
                    let label = m["label"]
                        .as_str()
                        .or_else(|| m["name"].as_str())
                        .unwrap_or(text(&m["id"]));
                    option(i, 0, label.to_owned(), m["id"] == f.mode);
                }
            }
            Menu::Isolation => {
                option(0, 0, "Project directory".into(), !f.worktree);
                option(1, 0, "New worktree".into(), f.worktree);
            }
            Menu::Cadence => {
                let expression = f.cron.read(cx).value();
                for (i, (name, expr)) in PRESETS.iter().enumerate() {
                    option(i, 0, (*name).to_owned(), expression.trim() == *expr);
                }
            }
            Menu::Actions(_) => unreachable!(),
        }
        panel.w(px(470.)).child(list.when(count == 0, |s| {
            s.child(div().p_2().text_color(rgb(SOFT())).child("No matches"))
        }))
    }
}

impl Render for Schedules {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = col()
            .size_full()
            .bg(rgb(BG()))
            .text_size(text_px(14.))
            .line_height(text_px(16.))
            .text_color(rgb(FG()))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && this.has_dialog() {
                    cx.stop_propagation();
                    this.dismiss(cx);
                    this.focus.focus(window);
                }
            }))
            .child(self.list(cx));
        if self.form.is_some() || self.deleting.is_some() {
            body = body.child(
                deferred(
                    anchored()
                        .position(point(px(0.), px(0.)))
                        .child(self.dialog(window, cx)),
                )
                .with_priority(2),
            );
        }
        if let Some(popup) = &self.popup {
            let mut pos = popup.position;
            if !matches!(popup.menu, Menu::Actions(_)) {
                pos.x = (window.viewport_size().width - px(470.)) / 2.;
                pos.y += px(16.);
            }
            body = body.child(
                deferred(
                    anchored()
                        .position(pos)
                        .snap_to_window_with_margin(px(8.))
                        .child(self.choices(popup, cx)),
                )
                .with_priority(3),
            );
        }
        body
    }
}
