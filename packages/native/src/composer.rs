use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    App, ClipboardEntry, ContentMask, Context, Div, Entity, EntityInputHandler, ExternalPaths,
    Focusable, Image, ImageFormat, KeyDownEvent, PathPromptOptions, ScrollStrategy, SharedString,
    Stateful, TextRun, UniformListScrollHandle, Window, canvas, div, point, prelude::*, px, rgb,
    uniform_list,
};
use gpui_component::{
    Icon, IconName,
    input::{self, Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tempfile::TempPath;
use url::Url;

use crate::bridge::Sender;

const PLACEHOLDER: &str = "Message the agent, or type / for commands";
const MUTED: u32 = 0x939dac;
const ACCENT: u32 = 0x83b5ff;
const BORDER: u32 = 0x2a303b;
const FOREGROUND: u32 = 0xe3e7ef;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provider {
    id: String,
    default_model: Option<String>,
    models: Vec<Model>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    id: String,
    name: String,
    thinking: Vec<String>,
    default_thinking: Option<String>,
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Agent {
    provider: String,
    model: Option<String>,
    thinking: Option<String>,
    auto_thinking: Option<String>,
    #[serde(default)]
    predictions: Vec<String>,
    status: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Model,
    Effort,
    Resume,
}

struct Choice {
    id: String,
    title: SharedString,
    detail: SharedString,
    search: String,
}

impl Choice {
    fn new(id: &str, title: &str, detail: &str) -> Self {
        let title = if title.is_empty() { id } else { title };
        Self {
            id: id.into(),
            title: title.to_owned().into(),
            detail: detail.to_owned().into(),
            search: format!("{title} {detail} {id}").to_lowercase(),
        }
    }
}

struct Picker {
    menu: Menu,
    loading: bool,
    choices: Vec<Choice>,
    matches: Vec<usize>,
    cursor: usize,
    scroll: UniformListScrollHandle,
}

impl Picker {
    fn filter(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        self.matches.clear();
        self.matches
            .extend(self.choices.iter().enumerate().filter_map(|(ix, choice)| {
                query
                    .split_whitespace()
                    .all(|q| choice.search.contains(q))
                    .then_some(ix)
            }));
        self.cursor = 0;
        if !self.matches.is_empty() {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }
}

enum Attachment {
    File(PathBuf),
    Pasted(TempPath),
}

impl Attachment {
    fn path(&self) -> &Path {
        match self {
            Self::File(path) => path,
            Self::Pasted(path) => path,
        }
    }

    // Keep the private file alive until the bridge acknowledges the upload.
    fn image(image: Image) -> std::io::Result<Self> {
        let extension = match image.format {
            ImageFormat::Png => ".png",
            ImageFormat::Jpeg => ".jpg",
            ImageFormat::Webp => ".webp",
            ImageFormat::Gif => ".gif",
            ImageFormat::Svg => ".svg",
            ImageFormat::Bmp => ".bmp",
            ImageFormat::Tiff => ".tiff",
        };
        let mut file = tempfile::Builder::new()
            .prefix("paste-")
            .suffix(extension)
            .tempfile()?;
        file.write_all(&image.bytes)?;
        Ok(Self::Pasted(file.into_temp_path()))
    }
}

// A file manager may offer URI-list data as plain text. Never treat an arbitrary
// path in a prompt as an instruction to upload a local file.
fn file_uris(text: &str) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        if !line.starts_with("file://") || line.contains(char::is_whitespace) {
            return None;
        }
        paths.push(Url::parse(line).ok()?.to_file_path().ok()?);
    }
    (!paths.is_empty()).then_some(paths)
}

// GPUI reads text and image clipboard offers, but some Linux file managers
// advertise only text/uri-list. Request just that type, off the UI thread.
#[cfg(target_os = "linux")]
fn clipboard_file_list() -> Option<Vec<PathBuf>> {
    use std::process::Command;

    let output = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("wl-paste")
            .args(["--no-newline", "--type", "text/uri-list"])
            .output()
    } else {
        Command::new("xclip")
            .args([
                "-selection",
                "clipboard",
                "-out",
                "-target",
                "text/uri-list",
            ])
            .output()
    }
    .ok()?;
    if !output.status.success() {
        return None;
    }
    file_uris(std::str::from_utf8(&output.stdout).ok()?)
}

fn display_effort(effort: &str) -> String {
    let mut chars = effort.chars();
    match chars.next() {
        Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

pub struct Composer {
    id: String,
    cwd: String,
    draft: bool,
    sender: Sender,
    input: Entity<InputState>,
    search: Entity<InputState>,
    agent: Agent,
    providers: Vec<Provider>,
    picker: Option<Picker>,
    files: Vec<Attachment>,
    staging: usize,
    pending: Option<&'static str>,
    notice: Option<SharedString>,
}

impl Composer {
    pub fn new(
        id: String,
        cwd: String,
        draft: bool,
        sender: Sender,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder(PLACEHOLDER)
        });
        let search = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.notice = None;
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&search, |this, search, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(picker) = &mut this.picker
            {
                picker.filter(&search.read(cx).value());
                cx.notify();
            }
        })
        .detach();
        Self {
            id,
            cwd,
            draft,
            sender,
            input,
            search,
            agent: Agent {
                provider: "omp".into(),
                ..Default::default()
            },
            providers: Vec::new(),
            picker: None,
            files: Vec::new(),
            staging: 0,
            pending: None,
            notice: None,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let target = if self.picker.is_some() {
            &self.search
        } else {
            &self.input
        };
        target.update(cx, |state, cx| state.focus(window, cx));
    }

    pub fn event(&mut self, event: &Value, window: &mut Window, cx: &mut Context<Self>) {
        match event["type"].as_str() {
            Some("agent") => {
                let Ok(agent) = Agent::deserialize(event) else {
                    return;
                };
                if self.agent == agent {
                    return;
                }
                if self.agent.predictions.first() != agent.predictions.first() {
                    let placeholder = agent
                        .predictions
                        .first()
                        .cloned()
                        .map(SharedString::from)
                        .unwrap_or_else(|| PLACEHOLDER.into());
                    self.input.update(cx, |input, cx| {
                        input.set_placeholder(placeholder, window, cx)
                    });
                }
                self.agent = agent;
            }
            Some("models") => {
                let Ok(providers) = Vec::<Provider>::deserialize(&event["providers"]) else {
                    return;
                };
                self.providers = providers;
                if self.draft
                    && self.provider().is_none()
                    && let Some(provider) = self.providers.first()
                {
                    self.agent.provider.clone_from(&provider.id);
                    self.agent.model = None;
                    self.agent.thinking = None;
                }
            }
            Some("sent" | "created") if self.pending.is_some() => {
                self.pending = None;
                self.notice = None;
                self.files.clear();
                self.input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Some("sessions") => {
                let Some(picker) = self.picker.as_mut().filter(|p| p.menu == Menu::Resume) else {
                    return;
                };
                picker.loading = false;
                picker.choices = event["sessions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| {
                        Some(Choice::new(
                            item["id"].as_str()?,
                            item["title"].as_str().unwrap_or_default(),
                            "",
                        ))
                    })
                    .collect();
                picker.filter(&self.search.read(cx).value());
            }
            Some("error") => {
                let command = event["command"].as_str();
                if command.is_none() || command == self.pending {
                    self.pending = None;
                }
                if command == Some("sessions")
                    && self.picker.as_ref().is_some_and(|p| p.menu == Menu::Resume)
                {
                    self.close_picker(window, cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn provider(&self) -> Option<&Provider> {
        self.providers.iter().find(|p| p.id == self.agent.provider)
    }

    fn model(&self) -> Option<&Model> {
        let provider = self.provider()?;
        let id = self
            .agent
            .model
            .as_ref()
            .or(provider.default_model.as_ref())?;
        provider.models.iter().find(|m| &m.id == id)
    }

    fn effort(&self) -> Option<&str> {
        self.agent
            .thinking
            .as_deref()
            .or_else(|| self.model()?.default_thinking.as_deref())
    }

    fn open_picker(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let mut choices = Vec::new();
        let placeholder = match menu {
            Menu::Model => {
                for provider in &self.providers {
                    if self.draft || provider.id == self.agent.provider {
                        for model in &provider.models {
                            choices.push(Choice::new(&model.id, &model.name, &provider.id));
                        }
                    }
                }
                "Find a model"
            }
            Menu::Effort => {
                if let Some(model) = self.model() {
                    for level in &model.thinking {
                        let detail = if model.default_thinking.as_ref() == Some(level) {
                            "Default"
                        } else {
                            ""
                        };
                        choices.push(Choice::new(level, &display_effort(level), detail));
                    }
                }
                "Choose thinking effort"
            }
            Menu::Resume => {
                self.sender.send(json!({"type":"sessions", "id":self.id, "cwd":self.cwd, "provider":self.agent.provider}));
                "Resume session · search by title or ID"
            }
        };
        self.picker = Some(Picker {
            menu,
            loading: menu == Menu::Resume,
            matches: (0..choices.len()).collect(),
            choices,
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
        });
        self.search.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value("", window, cx);
        });
        self.focus(window, cx);
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = None;
        self.focus(window, cx);
        cx.notify();
    }

    fn step(&mut self, direction: isize, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let count = picker.matches.len();
        if count == 0 {
            return;
        }
        picker.cursor = (picker.cursor as isize + direction).rem_euclid(count as isize) as usize;
        picker
            .scroll
            .scroll_to_item(picker.cursor, ScrollStrategy::Center);
        cx.stop_propagation();
        cx.notify();
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = &self.picker else { return };
        let Some(&ix) = picker.matches.get(index) else {
            return;
        };
        let choice = &picker.choices[ix];
        match picker.menu {
            Menu::Model => {
                if self.draft {
                    self.agent.provider = choice.detail.to_string();
                    self.agent.model = Some(choice.id.clone());
                    self.agent.thinking = None;
                } else {
                    self.sender
                        .send(json!({"type":"configure", "id":self.id, "model":choice.id}));
                }
            }
            Menu::Effort => {
                if self.draft {
                    self.agent.thinking = Some(choice.id.clone());
                } else {
                    self.sender
                        .send(json!({"type":"configure", "id":self.id, "thinking":choice.id}));
                }
            }
            Menu::Resume => {
                self.pending = Some("resume");
                self.sender.send(json!({"type":"resume", "id":self.id, "cwd":self.cwd, "provider":self.agent.provider, "sessionId":choice.id}));
            }
        }
        self.close_picker(window, cx);
    }

    fn attach(&mut self, paths: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        for path in paths {
            if path.to_str().is_none() {
                self.notice = Some("Cannot attach a file with a non-UTF-8 path".into());
            } else if !self.files.iter().any(|file| file.path() == path) {
                self.files.push(Attachment::File(path));
            }
        }
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = dialog.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(Some(paths))) => this.attach(paths, cx),
                    Ok(Ok(None)) => (),
                    _ => {
                        this.notice =
                            Some("Could not open the file picker. Drop files here instead.".into());
                        cx.notify();
                    }
                }
                this.focus(window, cx);
            });
        })
        .detach();
    }

    fn paste(&mut self, _: &input::Paste, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.pending.is_some() {
            return;
        }
        let Some(item) = cx.read_from_clipboard() else {
            #[cfg(target_os = "linux")]
            {
                self.staging += 1;
                cx.notify();
                let work = cx
                    .background_executor()
                    .spawn(async { clipboard_file_list() });
                cx.spawn(async move |this, cx| {
                    let paths = work.await;
                    let _ = this.update(cx, |this, cx| {
                        this.staging -= 1;
                        if let Some(paths) = paths {
                            this.attach(paths, cx);
                        } else {
                            this.notice = Some(
                                "No supported clipboard data. Try dropping files here.".into(),
                            );
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            return;
        };
        for entry in item.into_entries() {
            match entry {
                ClipboardEntry::String(s) => {
                    if let Some(paths) = file_uris(s.text()) {
                        self.attach(paths, cx);
                    } else {
                        self.input
                            .update(cx, |input, cx| input.replace(s.into_text(), window, cx));
                    }
                }
                ClipboardEntry::Image(image) => {
                    self.staging += 1;
                    cx.notify();
                    let work = cx
                        .background_executor()
                        .spawn(async move { Attachment::image(image) });
                    cx.spawn(async move |this, cx| {
                        let result = work.await;
                        let _ = this.update(cx, |this, cx| {
                            this.staging -= 1;
                            match result {
                                Ok(file) => this.files.push(file),
                                Err(error) => {
                                    this.notice =
                                        Some(format!("Could not attach image: {error}").into())
                                }
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
        }
    }

    fn ready(&self, cx: &App) -> bool {
        self.pending.is_none()
            && self.staging == 0
            && (!self.files.is_empty()
                || self
                    .input
                    .read(cx)
                    .text()
                    .chars()
                    .any(|c| !c.is_whitespace()))
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let text = self.input.read(cx).value();
        let command = text.trim();
        if matches!(command, "/resume" | "/fork") {
            if !self.files.is_empty() {
                self.notice = Some("Remove attachments before running a session command".into());
            } else if command == "/resume" {
                self.open_picker(Menu::Resume, window, cx);
            } else if self.draft || self.agent.provider != "omp" {
                self.notice = Some("Fork is available in an existing OMP chat".into());
            } else {
                self.pending = Some("fork");
                self.sender.send(json!({"type":"fork", "id":self.id, "cwd":self.cwd, "provider":self.agent.provider}));
            }
        } else {
            let kind = if self.draft { "create" } else { "send" };
            let files: Vec<_> = self.files.iter().map(Attachment::path).collect();
            let mut request =
                json!({"type":kind, "id":self.id, "text":text.as_str(), "files":files});
            if self.draft {
                request["cwd"] = json!(self.cwd);
                request["provider"] = json!(self.agent.provider);
                if let Some(model) = &self.agent.model {
                    request["model"] = json!(model);
                }
                if let Some(thinking) = &self.agent.thinking {
                    request["thinking"] = json!(thinking);
                }
            }
            self.pending = Some(kind);
            self.sender.send(request);
        }
        cx.notify();
    }

    // Only complete an unselected, single-line draft at its end. Right finishes
    // the visible suggestion; Tab additionally cycles consecutive full choices.
    fn prediction(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<(usize, bool)> {
        let choices = &self.agent.predictions;
        let input = self.input.read(cx);
        let len = input.text().len();
        if self.pending.is_some()
            || choices.is_empty()
            || input.cursor() != len
            || !input.focus_handle(cx).is_focused(window)
            || !choices.iter().any(|s| s.len() >= len)
        {
            return None;
        }
        let text = input.value();
        if text.contains('\n')
            || !self.input.update(cx, |state, cx| {
                state.marked_text_range(window, cx).is_none()
                    && state
                        .selected_text_range(true, window, cx)
                        .is_some_and(|s| s.range.is_empty())
            })
        {
            return None;
        }
        if let Some(ix) = choices
            .iter()
            .position(|s| s.len() > len && s.starts_with(text.as_str()))
        {
            return Some((ix, false));
        }
        if choices.len() > 1
            && let Some(ix) = choices.iter().position(|s| s == text.as_str())
        {
            return Some(((ix + 1) % choices.len(), true));
        }
        None
    }

    fn complete(&mut self, tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((ix, cycle)) = self.prediction(window, cx)
            && (tab || !cycle)
        {
            let choice = &self.agent.predictions[ix];
            self.input.update(cx, |input, cx| {
                let end = input.text().chars().map(char::len_utf16).sum();
                input.replace_text_in_range(Some(0..end), choice, window, cx);
            });
            cx.stop_propagation();
        }
    }

    fn render_picker(&self, picker: &Picker, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let n = picker.matches.len();
        let message = if picker.loading {
            "Loading sessions…"
        } else if picker.menu == Menu::Resume && picker.choices.is_empty() {
            "No sessions in this workspace"
        } else {
            "No matches"
        };
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .pb_2()
            .border_b_1()
            .border_color(rgb(BORDER))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.picker = None;
                cx.notify();
            }))
            .capture_action(cx.listener(|this, _: &input::MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &input::MoveDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                this.close_picker(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::Enter, window, cx| {
                cx.stop_propagation();
                if let Some(picker) = &this.picker {
                    this.choose(picker.cursor, window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(rgb(MUTED))
                    .child(Icon::new(IconName::Search).size_4())
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.search)
                                .appearance(false)
                                .text_color(rgb(FOREGROUND)),
                        ),
                    )
                    .child(
                        control("dismiss-picker", "Close (Esc)")
                            .child(Icon::new(IconName::Close).size_4())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_picker(window, cx)),
                            ),
                    ),
            )
            .when(n == 0, |el| {
                el.child(div().py_2().text_color(rgb(MUTED)).child(message))
            })
            .when(n > 0, |el| {
                el.child(
                    uniform_list(
                        "composer-choices",
                        n,
                        cx.processor(|this, range: Range<usize>, _, cx| {
                            let Some(picker) = &this.picker else {
                                return vec![];
                            };
                            range
                                .map(|row| {
                                    let choice = &picker.choices[picker.matches[row]];
                                    let current = match picker.menu {
                                        Menu::Model => {
                                            choice.detail.as_str() == this.agent.provider
                                                && this.model().is_some_and(|m| m.id == choice.id)
                                        }
                                        Menu::Effort => this.effort() == Some(&choice.id),
                                        Menu::Resume => false,
                                    };
                                    div()
                                        .id(("composer-choice", row))
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .h(px(32.))
                                        .px_2()
                                        .rounded_md()
                                        .when(row == picker.cursor, |el| {
                                            el.bg(rgb(0x29394f)).text_color(rgb(ACCENT))
                                        })
                                        .hover(|el| el.bg(rgb(0x304059)))
                                        .cursor_pointer()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(choice.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(MUTED))
                                                .child(choice.detail.clone()),
                                        )
                                        .when(current, |el| {
                                            el.child(
                                                Icon::new(IconName::Check)
                                                    .size_4()
                                                    .text_color(rgb(ACCENT)),
                                            )
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.choose(row, window, cx)
                                        }))
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(picker.scroll.clone())
                    .w_full()
                    .h(px(32. * n.min(6) as f32)),
                )
            })
    }
}

fn control(id: &'static str, hint: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px_2()
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .rounded_md()
        .cursor_pointer()
        .text_color(rgb(0xbdc6d5))
        .text_size(px(12.))
        .hover(|el| el.bg(rgb(BORDER)).text_color(rgb(FOREGROUND)))
        .tooltip(move |window, cx| Tooltip::new(hint).build(window, cx))
}

// Draw after the editor has shaped its lines. Reusing its caret bounds avoids
// measuring the prefix a second time and respects Unicode and soft wraps.
fn ghost(input: Entity<InputState>, suffix: SharedString) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let caret = input.update(cx, |input, cx| {
                let selection = input.selected_text_range(true, window, cx)?;
                if !selection.range.is_empty() || input.cursor() != input.text().len() {
                    return None;
                }
                input.bounds_for_range(selection.range, bounds, window, cx)
            });
            let Some(caret) = caret else { return };
            let run = TextRun {
                len: suffix.len(),
                font: window.text_style().font(),
                color: rgb(MUTED).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window
                .text_system()
                .shape_line(suffix, px(14.), &[run], None);
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let _ = line.paint(
                    caret.origin + point(px(1.), px(0.)),
                    caret.size.height,
                    window,
                    cx,
                );
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.input.focus_handle(cx).is_focused(window);
        let ready = self.ready(cx);
        let prediction = self.prediction(window, cx);
        let len = self.input.read(cx).text().len();
        let model = self.model();
        let model_title = model
            .map(|m| m.name.as_str())
            .or(self.agent.model.as_deref())
            .unwrap_or("Default model");
        let model_label = if self.draft {
            format!("{} · {model_title}", self.agent.provider)
        } else {
            model_title.to_owned()
        };
        let effort = self.effort().unwrap_or("default");
        let mut effort_label = display_effort(effort);
        if effort == "auto"
            && let Some(actual) = &self.agent.auto_thinking
        {
            effort_label.push_str(" · ");
            effort_label.push_str(&display_effort(actual));
        }
        let has_effort = model.is_some_and(|m| !m.thinking.is_empty());
        let mut editor = div()
            .w_full()
            .relative()
            .capture_action(cx.listener(Self::paste))
            .capture_action(cx.listener(|this, _: &input::Enter, window, cx| {
                if !this.input.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                }) {
                    cx.stop_propagation();
                    this.submit(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &input::IndentInline, window, cx| {
                this.complete(true, window, cx)
            }))
            .capture_action(cx.listener(|this, _: &input::MoveRight, window, cx| {
                this.complete(false, window, cx)
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "enter" && key.modifiers.shift && this.pending.is_none() {
                    cx.stop_propagation();
                    this.input
                        .update(cx, |input, cx| input.replace("\n", window, cx));
                }
            }))
            .child(
                Input::new(&self.input)
                    .disabled(self.pending.is_some())
                    .appearance(false)
                    .p_0()
                    .text_size(px(14.))
                    .text_color(rgb(FOREGROUND)),
            );
        if let Some((ix, false)) = prediction
            && len > 0
        {
            let suffix = self.agent.predictions[ix][len..]
                .lines()
                .next()
                .unwrap_or_default();
            if !suffix.is_empty() {
                editor = editor.child(ghost(self.input.clone(), suffix.to_owned().into()));
            }
        }
        let mut body = div()
            .id("composer")
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_xl()
            .border_1()
            .border_color(rgb(if focused || self.picker.is_some() {
                0x405777
            } else {
                BORDER
            }))
            .bg(rgb(0x1c2028))
            .p_3()
            .text_color(rgb(FOREGROUND))
            .text_size(px(13.))
            .drag_over::<ExternalPaths>(|el, _, _, _| {
                el.bg(rgb(0x233450)).border_color(rgb(ACCENT))
            })
            .on_drop(cx.listener(|this, files: &ExternalPaths, window, cx| {
                this.attach(files.paths().iter().cloned(), cx);
                this.focus(window, cx);
            }));
        if let Some(picker) = &self.picker {
            body = body.child(self.render_picker(picker, cx));
        } else if focused && (1..=7).contains(&len) && self.pending.is_none() {
            let text = self.input.read(cx).value();
            let mut commands = div().flex().gap_2();
            let mut visible = false;
            for (name, label) in [("/resume", "Resume a session"), ("/fork", "Fork this chat")] {
                if name.starts_with(text.as_str())
                    && (name != "/fork" || (!self.draft && self.agent.provider == "omp"))
                {
                    visible = true;
                    commands = commands.child(
                        control(name, label)
                            .bg(rgb(BORDER))
                            .text_color(rgb(ACCENT))
                            .child(name)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.input
                                    .update(cx, |input, cx| input.set_value(name, window, cx));
                                this.submit(window, cx);
                            })),
                    );
                }
            }
            if visible {
                body = body.child(commands);
            }
        }
        if !self.files.is_empty() || self.staging > 0 {
            let mut attachments = div()
                .id("attachments")
                .flex()
                .gap_2()
                .overflow_x_scroll()
                .w_full();
            for (ix, file) in self.files.iter().enumerate() {
                let name = file
                    .path()
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let path = file.path().display().to_string();
                attachments = attachments.child(
                    div()
                        .id(("attachment", ix))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .rounded_md()
                        .bg(rgb(BORDER))
                        .px_2()
                        .py_1()
                        .max_w(px(210.))
                        .text_size(px(12.))
                        .cursor_pointer()
                        .child(Icon::new(IconName::File).size_3().text_color(rgb(ACCENT)))
                        .child(div().min_w_0().truncate().child(name))
                        .child(Icon::new(IconName::Close).size_3())
                        .hover(|el| el.bg(rgb(0x394252)))
                        .tooltip(move |window, cx| {
                            Tooltip::new(format!("Remove {path}")).build(window, cx)
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.pending.is_none() {
                                this.files.remove(ix);
                                this.notice = None;
                                this.focus(window, cx);
                                cx.notify();
                            }
                        })),
                );
            }
            if self.staging > 0 {
                attachments = attachments.child("Preparing files…");
            }
            body = body.child(attachments);
        }
        if let Some(message) = &self.notice {
            body = body.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(0xffad91))
                    .child(message.clone()),
            );
        }
        let mut bar =
            div()
                .flex()
                .w_full()
                .items_center()
                .gap_1()
                .child(
                    control("attach", "Attach files · drop or paste here")
                        .flex_none()
                        .child(Icon::new(IconName::Plus).size_4())
                        .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                )
                .child(
                    control("model", "Select model")
                        .min_w_0()
                        .max_w(px(265.))
                        .child(div().min_w_0().truncate().child(model_label))
                        .child(Icon::new(IconName::ChevronDown).size_3())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_picker(Menu::Model, window, cx)
                        })),
                )
                .when(has_effort, |bar| {
                    bar.child(
                        control("effort", "Thinking effort")
                            .min_w_0()
                            .child(div().min_w_0().truncate().child(effort_label))
                            .child(Icon::new(IconName::ChevronDown).size_3())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_picker(Menu::Effort, window, cx)
                            })),
                    )
                })
                .child(div().flex_1());
        if let Some((_, cycle)) = prediction {
            bar = bar.child(
                control("complete", "Tab completes or cycles · Right completes")
                    .min_w_0()
                    .text_color(rgb(MUTED))
                    .child(
                        div()
                            .truncate()
                            .child(if cycle { "Tab · next" } else { "Tab" }),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus(window, cx);
                        this.complete(true, window, cx);
                    })),
            );
        }
        if self.agent.status == "running" {
            bar = bar.child(
                control("stop", "Stop agent")
                    .flex_none()
                    .bg(rgb(0x4a3037))
                    .w(px(30.))
                    .child(div().size(px(10.)).rounded_sm().bg(rgb(0xff9d9d)))
                    .on_click(cx.listener(|this, _, _, _| {
                        this.sender.send(json!({"type":"stop", "id":this.id}))
                    })),
            );
        }
        body.child(editor).child(
            bar.child(
                div()
                    .id("send")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(30.))
                    .rounded_full()
                    .bg(rgb(if ready { ACCENT } else { BORDER }))
                    .text_color(rgb(if ready { 0x101216 } else { MUTED }))
                    .when(ready, |el| {
                        el.cursor_pointer().hover(|el| el.bg(rgb(0xa4caff)))
                    })
                    .child(
                        Icon::new(if self.pending.is_some() {
                            IconName::LoaderCircle
                        } else {
                            IconName::ArrowUp
                        })
                        .size_4(),
                    )
                    .tooltip(|window, cx| {
                        Tooltip::new("Send (Enter) · Shift+Enter for a new line").build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus(window, cx);
                        this.submit(window, cx);
                    })),
            ),
        )
    }
}
