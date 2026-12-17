mod files;
mod pills;
pub(crate) use files::FileInput;
#[cfg(windows)]
pub(crate) use files::adopt_pastes;
#[cfg(self_update)]
pub(crate) use files::paste_owner;
pub(crate) use pills::sent_pills;
use std::collections::HashMap;
use std::io::{self, Read};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Animation, AnimationExt, App, ClipboardEntry, ContentMask, Context, Corner, Div, Entity,
    EntityInputHandler, ExternalPaths, Focusable, ImageFormat, KeyDownEvent, KeyUpEvent,
    MouseButton, PathPromptOptions, ScrollHandle, ScrollStrategy, SharedString, Stateful, TextRun,
    UniformListScrollHandle, WeakEntity, Window, anchored, canvas, deferred, div, ease_out_quint,
    point, prelude::*, rgb, uniform_list,
};
use gpui_component::{
    RopeExt, h_flex,
    input::{self, Input, InputEvent, InputState},
    scroll::ScrollableElement,
    tooltip::Tooltip,
    v_flex,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tempfile::TempPath;
use url::Url;

use crate::bridge::Sender;
use crate::chat::Chat;
use crate::preview::{IMAGE_LIMIT, Preview};
use crate::style::{
    ACCENT, AMBER, BG, BLUE, BORDER, BUBBLE, COMPOSER, DANGER, DIM, FG, GREEN, HOVER, LINE,
    SELECTED, SIDE, SOFT, icon, provider_icon, px, radius_px, space_px, spinner, text_px,
};

gpui::actions!(paseo, [OpenModelPicker]);

const PLACEHOLDER: &str = "Type / for commands";
const MAX_WIDTH: f32 = 768.;
const TEXT_SIZE: f32 = 15.;
const ROW_HEIGHT: f32 = 36.;
// omp's TUI window: a second Escape within it opens rewind, and Escapes
// within it after opening don't close the picker straight away.
const DOUBLE_ESCAPE: Duration = Duration::from_millis(500);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Provider {
    id: String,
    default_model: Option<String>,
    models: Vec<Model>,
    #[serde(default)]
    modes: Vec<Mode>,
    default_mode: Option<String>,
}

#[derive(Deserialize)]
struct Mode {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Model {
    id: String,
    name: String,
    thinking: Vec<String>,
    default_thinking: Option<String>,
}

// This is a draft choice, not a daemon provider. Keep it available before the
// first provider snapshot, and out of existing chats and session imports.
static ROUTER: std::sync::LazyLock<Provider> = std::sync::LazyLock::new(|| Provider {
    id: "router".into(),
    default_model: None,
    models: vec![Model {
        id: "auto".into(),
        name: "Auto-routed".into(),
        thinking: Vec::new(),
        default_thinking: None,
    }],
    modes: Vec::new(),
    default_mode: None,
});

#[derive(Default, Deserialize)]
pub(crate) struct ModelCatalog {
    providers: Vec<Provider>,
    #[serde(default)]
    switching: bool,
}

#[derive(Default, Deserialize, serde::Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelSelection {
    provider: String,
    model: Option<String>,
    mode: Option<String>,
    thinking: Option<String>,
    auto_thinking: Option<String>,
}

impl ModelSelection {
    pub(crate) fn routed() -> Self {
        Self {
            provider: ROUTER.id.clone(),
            model: Some(ROUTER.models[0].id.clone()),
            ..Default::default()
        }
    }

    pub(crate) fn is_routed(&self) -> bool {
        self.provider == "router"
    }

    fn session_provider(&self) -> &str {
        if self.is_routed() {
            "omp"
        } else {
            &self.provider
        }
    }

    pub(crate) fn encode(&self, request: &mut Value) {
        request["provider"] = json!(self.provider);
        if let Some(mode) = &self.mode {
            request["mode"] = json!(mode);
        }
        if let Some(model) = &self.model {
            request["model"] = json!(model);
        }
        if let Some(thinking) = &self.thinking {
            request["thinking"] = json!(thinking);
        }
    }

    pub(crate) fn pick(&mut self, menu: Menu, choice: Choice) {
        match menu {
            Menu::Model => {
                if self.provider != choice.detail.as_str() {
                    self.mode = None;
                    self.provider = choice.detail.to_string();
                }
                self.model = Some(choice.id);
                self.thinking = None;
                self.auto_thinking = None;
            }
            Menu::Effort => self.thinking = Some(choice.id),
            Menu::Mode => self.mode = Some(choice.id),
            Menu::Resume | Menu::Rewind => unreachable!(),
        }
    }
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Agent {
    #[serde(flatten)]
    selection: ModelSelection,
    #[serde(default)]
    predictions: Vec<String>,
    #[serde(default)]
    features: Vec<Value>,
    #[serde(default)]
    rewind: bool,
    // The host can hold a steer for this agent and force it on request.
    #[serde(default)]
    steer: bool,
    context_used: Option<u64>,
    context_max: Option<u64>,
    status: String,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Menu {
    Model,
    Effort,
    Mode,
    Resume,
    Rewind,
}

pub(crate) struct Choice {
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

pub(crate) struct Picker {
    menu: Menu,
    provider: Option<SharedString>,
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
                let matched = if query.is_empty() {
                    self.provider.as_ref().is_none_or(|p| *p == choice.detail)
                } else {
                    query.split_whitespace().all(|q| choice.search.contains(q))
                };
                matched.then_some(ix)
            }));
        self.cursor = 0;
        if !self.matches.is_empty() {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }
}

pub(crate) struct ModelPicker {
    input: Entity<InputState>,
    search: Entity<InputState>,
    sender: Sender,
    catalog: Rc<ModelCatalog>,
    refreshing: bool,
    picker: Option<Picker>,
}

impl ModelPicker {
    pub(crate) fn new<T: PickerHost>(
        input: &Entity<InputState>,
        sender: Sender,
        catalog: Rc<ModelCatalog>,
        window: &mut Window,
        cx: &mut Context<T>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&search, |this, search, event, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(picker) = &mut this.menus_mut().picker
            {
                picker.filter(&search.read(cx).value());
                cx.notify();
            }
        })
        .detach();
        Self {
            input: input.clone(),
            search,
            sender,
            catalog,
            refreshing: false,
            picker: None,
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.picker.is_some()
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
    fn image(format: ImageFormat, bytes: impl Read) -> io::Result<Self> {
        let extension = match format {
            ImageFormat::Png => ".png",
            ImageFormat::Jpeg => ".jpg",
            ImageFormat::Webp => ".webp",
            ImageFormat::Gif => ".gif",
            ImageFormat::Svg => ".svg",
            ImageFormat::Bmp => ".bmp",
            ImageFormat::Tiff => ".tiff",
        };
        let mut file = tempfile::Builder::new()
            .prefix(&files::paste_prefix())
            .suffix(extension)
            .tempfile()?;
        let size = io::copy(&mut bytes.take(IMAGE_LIMIT + 1), &mut file)?;
        if size == 0 || size > IMAGE_LIMIT {
            return Err(io::Error::other(
                "Clipboard image is empty or exceeds 50 MB",
            ));
        }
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

enum Paste {
    Files(Vec<PathBuf>),
    Image(Attachment),
    Text(String),
}

async fn read_paste(cx: &mut gpui::AsyncWindowContext) -> io::Result<Option<Paste>> {
    #[cfg(target_os = "linux")]
    if let Some(data) = cx
        .background_executor()
        .spawn(async { linux_clipboard() })
        .await?
    {
        return Ok(Some(data));
    }
    #[cfg(windows)]
    if let Some(paths) = cx
        .background_executor()
        .spawn(async { windows_clipboard_files() })
        .await?
    {
        return Ok(Some(Paste::Files(paths)));
    }
    let entries = cx.update(|_, cx| cx.read_from_clipboard()).ok().flatten();
    let mut text = None;
    for entry in entries.into_iter().flat_map(|item| item.into_entries()) {
        match entry {
            ClipboardEntry::Image(image) => {
                return cx
                    .background_executor()
                    .spawn(async move {
                        Attachment::image(image.format, image.bytes.as_slice())
                            .map(Paste::Image)
                            .map(Some)
                    })
                    .await;
            }
            ClipboardEntry::String(s) => text = Some(s.into_text()),
        }
    }
    Ok(text.map(Paste::text))
}

impl Paste {
    fn text(text: String) -> Self {
        match file_uris(&text) {
            Some(paths) => Self::Files(paths),
            None => Self::Text(text),
        }
    }
}

// GPUI flattens CF_HDROP into one string of concatenated paths, so a file copied
// in Explorer or ShareX would paste as its path. Read the file list itself.
#[cfg(windows)]
fn windows_clipboard_files() -> io::Result<Option<Vec<PathBuf>>> {
    use std::ffi::{OsString, c_void};
    use std::os::windows::ffi::OsStringExt;
    use std::ptr::null_mut;

    const CF_HDROP: u32 = 15;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn IsClipboardFormatAvailable(format: u32) -> i32;
        fn OpenClipboard(owner: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn GetClipboardData(format: u32) -> *mut c_void;
    }
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn DragQueryFileW(drop: *mut c_void, index: u32, file: *mut u16, len: u32) -> u32;
    }

    if unsafe { IsClipboardFormatAvailable(CF_HDROP) } == 0 {
        return Ok(None);
    }
    // The app that just wrote the clipboard may still hold it open.
    let mut tries = 0;
    while unsafe { OpenClipboard(null_mut()) } == 0 {
        tries += 1;
        if tries == 10 {
            return Err(io::Error::last_os_error());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let hdrop = unsafe { GetClipboardData(CF_HDROP) };
    let mut paths = Vec::new();
    if !hdrop.is_null() {
        let count = unsafe { DragQueryFileW(hdrop, u32::MAX, null_mut(), 0) };
        for index in 0..count {
            let len = unsafe { DragQueryFileW(hdrop, index, null_mut(), 0) };
            let mut name = vec![0u16; len as usize + 1];
            let copied =
                unsafe { DragQueryFileW(hdrop, index, name.as_mut_ptr(), name.len() as u32) };
            if copied > 0 {
                name.truncate(copied as usize);
                paths.push(PathBuf::from(OsString::from_wide(&name)));
            }
        }
    }
    unsafe { CloseClipboard() };
    Ok((!paths.is_empty()).then_some(paths))
}

// GPUI's Wayland reader prefers the text representation over the image, and
// neither Linux backend reads URI lists. Ask for the most specific offer first.
// Keep the compositor responsive even when Paseo itself owns the clipboard.
#[cfg(target_os = "linux")]
fn linux_clipboard() -> io::Result<Option<Paste>> {
    use std::process::{Command, Stdio};

    let command = |wayland: bool, mime: Option<&str>| {
        let mut cmd = Command::new("timeout");
        cmd.arg("8s").stderr(Stdio::null());
        if wayland {
            cmd.arg("wl-paste");
            if let Some(mime) = mime {
                cmd.args(["--no-newline", "--type", mime]);
            } else {
                cmd.arg("--list-types");
            }
        } else {
            cmd.args([
                "xclip",
                "-selection",
                "clipboard",
                "-out",
                "-target",
                mime.unwrap_or("TARGETS"),
            ]);
        }
        cmd
    };
    let Some((wayland, types)) = [(true, "WAYLAND_DISPLAY"), (false, "DISPLAY")]
        .into_iter()
        .find_map(|(wayland, display)| {
            std::env::var_os(display)?;
            let output = command(wayland, None).output().ok()?;
            output.status.success().then_some((wayland, output.stdout))
        })
    else {
        return Ok(None);
    };
    let types = String::from_utf8_lossy(&types);
    for mime in [
        "text/uri-list",
        "x-special/gnome-copied-files",
        "x-special/mate-copied-files",
        "image/png",
        "image/jpeg",
        "image/jpg",
        "image/webp",
        "image/gif",
        "image/bmp",
        "image/tiff",
        "image/tif",
        "image/svg+xml",
        "text/plain;charset=utf-8",
        "UTF8_STRING",
        "text/plain",
        "text/plain;charset=UTF-8",
    ] {
        if !types.lines().any(|line| line.trim() == mime) {
            continue;
        }
        let mut command = command(wayland, Some(mime));
        if let Some(format) = ImageFormat::from_mime_type(mime) {
            let mut child = command.stdout(Stdio::piped()).spawn()?;
            let image = Attachment::image(format, child.stdout.take().unwrap());
            let status = child.wait()?;
            let image = image?;
            if !status.success() {
                return Err(io::Error::other("Could not read clipboard image"));
            }
            return Ok(Some(Paste::Image(image)));
        }
        let output = command.output()?;
        if !output.status.success() {
            continue;
        }
        let Ok(mut text) = String::from_utf8(output.stdout) else {
            continue;
        };
        if text.contains("\r\n") {
            text = text.replace("\r\n", "\n");
        }
        if mime.starts_with("x-special/") {
            let list = text
                .strip_prefix("copy\n")
                .or_else(|| text.strip_prefix("cut\n"))
                .unwrap_or(&text);
            if let Some(paths) = file_uris(list) {
                return Ok(Some(Paste::Files(paths)));
            }
        } else if mime == "text/uri-list" {
            // Browsers also offer the URL of a copied image. Skip remote URIs
            // and continue to its actual image bytes or plain text.
            if let Some(paths) = file_uris(&text) {
                return Ok(Some(Paste::Files(paths)));
            }
        } else {
            return Ok(Some(Paste::text(text)));
        }
    }
    Ok(None)
}

fn provider_name(id: &str) -> &str {
    match id {
        "router" => "Router",
        "claude" => "Claude",
        "codex" => "Codex",
        "opencode" => "OpenCode",
        "pi" => "Pi",
        "omp" => "OMP",
        "copilot" => "Copilot",
        _ => id,
    }
}

pub(crate) fn display_effort(effort: &str) -> String {
    if matches!(effort, "xhigh" | "extra_high" | "extra-high") {
        return "Extra high".into();
    }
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
    agent: Agent,
    menus: ModelPicker,
    files: Entity<FileInput>,
    context: Option<Value>,
    width: f32,
    pending: Option<&'static str>,
    notice: Option<SharedString>,
    audio: String,
    staged: Option<ModelSelection>,
    browsing: bool,
    composing: bool,
    chat: Option<WeakEntity<Chat>>,
    last_escape: Option<Instant>,
    rewind_opened: Option<Instant>,
    rewind_texts: HashMap<String, SharedString>,
    // OMP's n-gram word completion, served by the daemon.
    word: Option<Word>,
    word_task: Option<gpui::Task<()>>,
    // omp's two-step Enter: steers sent, held and being forced.
    steering: Steering,
    // When the last Enter went down, until its key-up: a held key's repeats
    // must never turn into the second press that forces a steer.
    enter_down: Option<Instant>,
}

struct Word {
    draft: String,
    suffix: String,
}

// A steer the daemon acknowledged; `forcing` once an interrupt was acknowledged for it.
#[derive(Clone, Debug, PartialEq)]
struct Steer {
    id: SharedString,
    text: SharedString,
    forcing: bool,
}

fn parse_steers(items: &Value) -> Vec<Steer> {
    items
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Steer {
                id: item["id"].as_str()?.to_owned().into(),
                text: item["text"].as_str().unwrap_or_default().to_owned().into(),
                forcing: item["state"] == "forcing",
            })
        })
        .collect()
}

// What a plain Enter does, as in omp's TUI: while a turn streams a draft
// steers it, and a second Enter while that steer still waits interrupts the
// turn and sends it at once. Everything else keeps the ordinary submit.
#[derive(Debug, PartialEq, Eq)]
enum Press {
    Submit,
    Steer,
    Force(SharedString),
    Nothing,
}

// A steer whose daemon ack is outstanding; `forced` once a second press latched a force for it.
#[derive(Debug, PartialEq)]
struct Outgoing {
    id: SharedString,
    forced: bool,
}

#[derive(Default)]
struct Steering {
    outgoing: Option<Outgoing>,
    // The bridge's snapshot of steers the agent holds for its next boundary.
    steers: Vec<Steer>,
    // The steer of the one unanswered force request.
    forcing: Option<SharedString>,
}

impl Steering {
    // `busy`: some request awaits its answer. `blank`: nothing to send.
    fn press(&mut self, busy: bool, blank: bool, steerable: bool) -> Press {
        if let Some(out) = &mut self.outgoing {
            // A rapid second Enter before the ack: force exactly this steer. The
            // bridge holds the force until the steer's send has been answered.
            if out.forced || self.forcing.is_some() {
                return Press::Nothing;
            }
            out.forced = true;
            self.forcing = Some(out.id.clone());
            return Press::Force(out.id.clone());
        }
        if busy || self.forcing.is_some() {
            return Press::Nothing;
        }
        if blank {
            // The newest waiting steer; the daemon delivers the others with it.
            let Some(steer) = self.steers.iter().rev().find(|s| !s.forcing) else {
                return Press::Nothing;
            };
            self.forcing = Some(steer.id.clone());
            return Press::Force(steer.id.clone());
        }
        if steerable {
            Press::Steer
        } else {
            Press::Submit
        }
    }

    fn sending(&mut self, id: SharedString) {
        self.outgoing = Some(Outgoing { id, forced: false });
    }

    // The steer's send was refused: drop it and any force latched for it.
    fn failed(&mut self) {
        if let Some(out) = self.outgoing.take()
            && self.forcing.as_ref() == Some(&out.id)
        {
            self.forcing = None;
        }
    }

    // The answer to a force; a stale answer for another steer changes nothing.
    fn answered(&mut self, id: &str) {
        if self.forcing.as_ref().map(SharedString::as_ref) == Some(id) {
            self.forcing = None;
        }
    }

    fn waiting(&self) -> bool {
        self.steers.iter().any(|s| !s.forcing)
    }
}

// The steer's messageId, known before the send so a second Enter can name it.
fn steer_id() -> SharedString {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("native-{}-{nanos:x}-{n}", std::process::id()).into()
}

// A key-repeat arrives while the key is still down, faster than this.
const ENTER_REPEAT: Duration = Duration::from_millis(600);

fn repeated(down: Option<Instant>, now: Instant) -> bool {
    down.is_some_and(|t| now.duration_since(t) < ENTER_REPEAT)
}

// Mirrors the web composer's wordQuery: a partial prose word at the end of the draft,
// outside code spans and slash commands.
fn word_query(text: &str) -> Option<(String, String)> {
    let start = text
        .char_indices()
        .rev()
        .take_while(|&(_, c)| {
            c.is_alphabetic() || c == '\'' || ('\u{300}'..='\u{36f}').contains(&c)
        })
        .last()?
        .0;
    let (before, prefix) = text.split_at(start);
    if prefix.chars().count() > 128
        || before
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '"' | '“'))
        || before.matches('`').count() % 2 == 1
        || text.trim_start().starts_with('/')
    {
        return None;
    }
    let skip = before.chars().count().saturating_sub(2000);
    let before = before.chars().skip(skip).collect();
    Some((before, prefix.to_owned()))
}

#[derive(Deserialize)]
struct ReloadState {
    text: String,
    cursor: input::Position,
    files: Vec<files::ReloadFile>,
    selection: ModelSelection,
    staged: Option<ModelSelection>,
    context: Option<Value>,
}

impl Composer {
    pub fn new(
        id: String,
        cwd: String,
        draft: bool,
        sender: Sender,
        catalog: Rc<ModelCatalog>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).auto_grow(1, 8));
        // Preedit changes notify the editor without emitting InputEvent::Change.
        cx.observe_in(&input, window, |this, input, window, cx| {
            this.composing = input.update(cx, |i, c| i.marked_text_range(window, c).is_some());
        })
        .detach();
        cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.notice = None;
                this.request_word(cx);
            }
            cx.notify();
        })
        .detach();
        Self {
            word: None,
            word_task: None,
            steering: Steering::default(),
            enter_down: None,
            id,
            cwd,
            draft,
            menus: ModelPicker::new(&input, sender.clone(), catalog, window, cx),
            sender,
            files: FileInput::new(&input, cx),
            input,
            agent: Agent {
                selection: if draft {
                    ModelSelection::routed()
                } else {
                    ModelSelection {
                        provider: "omp".into(),
                        ..Default::default()
                    }
                },
                ..Default::default()
            },
            context: None,
            width: MAX_WIDTH,
            pending: None,
            notice: None,
            audio: "idle".into(),
            staged: None,
            browsing: false,
            composing: false,
            chat: None,
            last_escape: None,
            rewind_opened: None,
            rewind_texts: HashMap::new(),
        }
    }

    pub(crate) fn set_chat(&mut self, chat: WeakEntity<Chat>) {
        self.chat = Some(chat);
    }

    // Like omp's TUI: Escape twice on an empty composer opens the rewind picker.
    pub(crate) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let armed = self
            .last_escape
            .take()
            .is_some_and(|first| now.duration_since(first) < DOUBLE_ESCAPE);
        let eligible = !self.draft
            && self.agent.rewind
            && self.chat.is_some()
            && self.pending.is_none()
            && !self.menus.is_open()
            && self.audio == "idle"
            && self.context.is_none()
            && !self.composing
            && self.input.read(cx).text().len() == 0;
        if !eligible {
            return;
        }
        if !armed {
            self.last_escape = Some(now);
            return;
        }
        cx.stop_propagation();
        self.open_rewind(now, window, cx);
    }

    fn open_rewind(&mut self, now: Instant, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.chat.as_ref().and_then(WeakEntity::upgrade) else {
            return;
        };
        let targets = chat.read(cx).rewind_targets();
        self.open_picker(Menu::Rewind, window, cx);
        let Some(picker) = self
            .menus
            .picker
            .as_mut()
            .filter(|p| p.menu == Menu::Rewind)
        else {
            return;
        };
        self.rewind_opened = Some(now);
        self.rewind_texts.clear();
        for (id, text, time) in targets {
            let title = text.split_whitespace().collect::<Vec<_>>().join(" ");
            picker.choices.push(Choice::new(&id, &title, &time));
            self.rewind_texts.insert(id.into(), text);
        }
        picker.filter("");
    }

    pub(crate) fn input_focused(&self, window: &Window, cx: &App) -> bool {
        self.input.focus_handle(cx).is_focused(window)
    }

    pub(crate) fn reload_state(&self, cx: &App) -> Option<Value> {
        let files = self.files.read(cx);
        if self.pending.is_some()
            || self.audio != "idle"
            || self.browsing
            || self.composing
            || self.menus.is_open()
            || files.staging()
        {
            return None;
        }
        let input = self.input.read(cx);
        Some(json!({
            "text": input.text().to_string(),
            "cursor": input.cursor_position(),
            "files": files.reload_files()?,
            "selection": self.agent.selection,
            "staged": self.staged,
            "context": self.context,
        }))
    }

    pub(crate) fn restore_reload(
        &mut self,
        state: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(mut draft) = ReloadState::deserialize(state) else {
            return;
        };
        // An existing chat may already have a newer snapshot from the daemon.
        if self.draft || self.agent.status.is_empty() {
            self.agent.selection = draft.selection;
            self.staged = draft.staged;
        } else if self.agent.selection.provider == draft.selection.provider {
            self.staged = draft.staged;
        }
        self.context = draft.context;
        self.files.update(cx, |files, c| {
            files.restore_reload(draft.files, &mut draft.text, c);
        });
        if !draft.text.is_empty() {
            self.input.update(cx, |input, cx| {
                input.set_value(draft.text, window, cx);
                // set_cursor_position focuses the editor, including on hidden tabs.
                let focus = window.focused(cx);
                input.set_cursor_position(draft.cursor, window, cx);
                match focus {
                    Some(handle) => window.focus(&handle),
                    None => window.blur(),
                }
            });
        }
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let target = if self.menus.is_open() {
            &self.menus.search
        } else {
            &self.input
        };
        target.update(cx, |state, cx| state.focus(window, cx));
    }

    pub(crate) fn picker_open(&self) -> bool {
        self.menus.is_open()
    }

    pub fn set_cwd(&mut self, cwd: &str, cx: &mut Context<Self>) {
        if self.cwd == cwd {
            return;
        }
        cwd.clone_into(&mut self.cwd);
        if self
            .menus
            .picker
            .as_ref()
            .is_some_and(|p| p.menu == Menu::Resume)
        {
            self.menus.picker = None;
        }
        cx.notify();
    }

    pub fn import_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_none() {
            self.sender.send(json!({"type":"sessions", "id":self.id, "cwd":self.cwd, "provider":self.agent.selection.session_provider()}));
            self.open_picker(Menu::Resume, window, cx);
        }
    }

    pub fn attach_context(&mut self, file: Value, cx: &mut Context<Self>) {
        self.context = Some(file);
        cx.notify();
    }

    pub fn event(&mut self, event: &Value, window: &mut Window, cx: &mut Context<Self>) {
        match event["type"].as_str() {
            Some("voice.state") => {
                self.audio = event["state"].as_str().unwrap_or("idle").to_owned();
                if let Some(text) = event["text"].as_str().filter(|s| !s.is_empty()) {
                    self.input
                        .update(cx, |input, cx| input.replace(text.to_owned(), window, cx));
                }
                self.notice = event["error"].as_str().map(|s| s.to_owned().into());
            }
            Some("agent") => {
                let Ok(agent) = Agent::deserialize(event) else {
                    return;
                };
                // Directory snapshots seed a new tab; the bridge's "steer" events are newer
                // or equal, so a snapshot never rolls the band back.
                if !self.draft {
                    self.steering.steers = parse_steers(&event["steers"]);
                }
                if self.agent == agent {
                    return;
                }
                if self.agent.selection.provider != agent.selection.provider {
                    self.staged = None;
                    // Another provider never holds this one's steers.
                    self.steering.forcing = None;
                    self.steering.steers.clear();
                    if let Some(out) = &mut self.steering.outgoing {
                        out.forced = true;
                    }
                }
                self.agent = agent;
            }
            Some("word") => {
                self.word = event["suffix"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(|suffix| Word {
                        draft: event["draft"].as_str().unwrap_or_default().to_owned(),
                        suffix: suffix.to_owned(),
                    });
                cx.notify();
            }
            Some("rewound") => {
                if self.pending == Some("rewind") {
                    self.pending = None;
                }
                let text = event["text"].as_str().unwrap_or_default();
                // Never overwrite a draft typed while the rewind was in flight.
                // set_value: the field stays disabled until the next render.
                if !text.is_empty() && self.input.read(cx).text().len() == 0 {
                    self.input.update(cx, |input, cx| {
                        input.set_value(text.to_owned(), window, cx);
                        let end = input.text().offset_to_position(input.text().len());
                        // Cursor after the text, as in omp; this also focuses the editor.
                        input.set_cursor_position(end, window, cx);
                    });
                }
            }
            Some("steer") => self.steering.steers = parse_steers(&event["items"]),
            Some("forced") => self
                .steering
                .answered(event["messageId"].as_str().unwrap_or_default()),
            Some("sent" | "created") if self.pending.is_some() => {
                self.steering.outgoing = None;
                self.staged = None;
                self.pending = None;
                self.notice = None;
                self.files = FileInput::new(&self.input, cx);
                self.context = None;
                self.input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            Some("sessions") => {
                let Some(picker) = self
                    .menus
                    .picker
                    .as_mut()
                    .filter(|p| p.menu == Menu::Resume)
                else {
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
                            item["detail"].as_str().unwrap_or_default(),
                        ))
                    })
                    .collect();
                picker.filter(&self.menus.search.read(cx).value());
            }
            Some("error") => {
                let command = event["command"].as_str();
                if command.is_none() || command == self.pending {
                    self.pending = None;
                    self.steering.failed();
                }
                if command.is_none() || command == Some("steer.force") {
                    self.steering.forcing = None;
                }
                if command == Some("sessions")
                    && self
                        .menus
                        .picker
                        .as_ref()
                        .is_some_and(|p| p.menu == Menu::Resume)
                {
                    self.close_picker(window, cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn mode(&self) -> Option<&Mode> {
        let provider = self.provider()?;
        let id = self
            .selection()
            .mode
            .as_ref()
            .or(provider.default_mode.as_ref());
        provider
            .modes
            .iter()
            .find(|mode| Some(&mode.id) == id)
            .or_else(|| {
                if self.selection().mode.is_none() && !self.draft && self.staged.is_none() {
                    provider.modes.first()
                } else {
                    None
                }
            })
    }

    fn set_mode(&mut self, id: String) {
        if self.draft || self.staged.is_some() {
            self.staged
                .as_mut()
                .unwrap_or(&mut self.agent.selection)
                .mode = Some(id);
        } else {
            self.sender
                .send(json!({"type":"configure", "id":self.id, "mode":id}));
        }
    }

    fn cycle_mode(&mut self, _: &input::OutdentInline, _: &mut Window, cx: &mut Context<Self>) {
        let Some(provider) = self.provider() else {
            return;
        };
        if self.pending.is_some() || provider.modes.len() < 2 {
            return;
        }
        let next = self
            .mode()
            .and_then(|mode| provider.modes.iter().position(|m| m.id == mode.id))
            .map_or(0, |index| (index + 1) % provider.modes.len());
        self.set_mode(provider.modes[next].id.clone());
        cx.stop_propagation();
        cx.notify();
    }
}

impl PickerHost for Composer {
    const COMPACT: bool = true;
    fn menus(&self) -> &ModelPicker {
        &self.menus
    }
    fn menus_mut(&mut self) -> &mut ModelPicker {
        &mut self.menus
    }
    fn busy(&self) -> bool {
        self.pending.is_some()
    }
    fn draft(&self) -> bool {
        self.draft
    }
    fn selection(&self) -> &ModelSelection {
        self.staged.as_ref().unwrap_or(&self.agent.selection)
    }
    fn current_mode(&self) -> Option<&str> {
        self.mode().map(|m| m.id.as_str())
    }
    fn escape_guarded(&self) -> bool {
        self.menus
            .picker
            .as_ref()
            .is_some_and(|p| p.menu == Menu::Rewind)
            && self
                .rewind_opened
                .is_some_and(|opened| opened.elapsed() < DOUBLE_ESCAPE)
    }
    fn pick(&mut self, menu: Menu, choice: Choice) {
        match menu {
            Menu::Model | Menu::Effort if self.draft => self.agent.selection.pick(menu, choice),
            Menu::Model if choice.detail.as_str() != self.agent.selection.provider => {
                // Picking another provider changes only this draft until the next send.
                let mut staged = ModelSelection::default();
                staged.pick(menu, choice);
                self.staged = Some(staged);
            }
            Menu::Model => {
                self.staged = None;
                self.sender
                    .send(json!({"type":"configure", "id":self.id, "model":choice.id}));
            }
            Menu::Effort => {
                if let Some(staged) = &mut self.staged {
                    staged.pick(menu, choice);
                } else {
                    self.sender
                        .send(json!({"type":"configure", "id":self.id, "thinking":choice.id}));
                }
            }
            Menu::Mode => self.set_mode(choice.id),
            Menu::Rewind => {
                let text = self.rewind_texts.remove(&choice.id).unwrap_or_default();
                self.pending = Some("rewind");
                self.sender.send(
                    json!({"type":"rewind", "id":self.id, "messageId":choice.id, "text":text}),
                );
            }
            Menu::Resume => {
                self.pending = Some("resume");
                self.sender.send(json!({"type":"resume", "id":self.id, "cwd":self.cwd, "provider":self.agent.selection.session_provider(), "sessionId":choice.id}));
            }
        }
    }
}

// The host owns its form state and decides how to apply a pick. Model discovery,
// focus, keyboard handling and rendering are identical for chat and New slice.
pub(crate) trait PickerHost: Sized + 'static {
    const COMPACT: bool = false;
    fn menus(&self) -> &ModelPicker;
    fn menus_mut(&mut self) -> &mut ModelPicker;
    fn selection(&self) -> &ModelSelection;
    fn busy(&self) -> bool;
    fn draft(&self) -> bool;
    fn pick(&mut self, menu: Menu, choice: Choice);
    fn current_mode(&self) -> Option<&str> {
        None
    }
    // Swallow an Escape that would close the picker right after it opened.
    fn escape_guarded(&self) -> bool {
        false
    }
    fn set_catalog(&mut self, catalog: Rc<ModelCatalog>, cx: &mut Context<Self>) {
        self.menus_mut().catalog = catalog;
        if let Some(picker) = &self.menus().picker
            && !matches!(picker.menu, Menu::Resume | Menu::Rewind)
        {
            let mut refreshed = self.new_picker(picker.menu);
            if let Some(provider) = &picker.provider
                && self.providers().any(|p| p.id == provider.as_str())
            {
                refreshed.provider = Some(provider.clone());
            }
            refreshed.filter(&self.menus().search.read(cx).value());
            self.menus_mut().picker = Some(refreshed);
        }
        cx.notify();
    }

    fn refreshed(&mut self, cx: &mut Context<Self>) {
        if self.menus().refreshing {
            self.menus_mut().refreshing = false;
            cx.notify();
        }
    }

    fn providers(&self) -> impl Iterator<Item = &Provider> {
        let catalog = &self.menus().catalog;
        let draft = self.draft();
        draft.then(|| &*ROUTER).into_iter().chain(
            catalog
                .providers
                .iter()
                .filter(move |p| draft || catalog.switching || p.id == self.selection().provider),
        )
    }

    fn provider(&self) -> Option<&Provider> {
        self.providers().find(|p| p.id == self.selection().provider)
    }

    fn model(&self) -> Option<&Model> {
        let provider = self.provider()?;
        let id = self.selection().model.as_ref().or_else(|| {
            if self.draft() {
                None
            } else {
                provider.default_model.as_ref()
            }
        })?;
        provider.models.iter().find(|m| &m.id == id)
    }

    fn effort(&self) -> Option<&str> {
        self.selection()
            .thinking
            .as_deref()
            .or_else(|| self.model()?.default_thinking.as_deref())
    }

    fn new_picker(&self, menu: Menu) -> Picker {
        let mut choices = Vec::new();
        match menu {
            Menu::Model => {
                for provider in self.providers() {
                    for model in &provider.models {
                        choices.push(Choice::new(&model.id, &model.name, &provider.id));
                    }
                }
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
            }
            Menu::Mode => {
                if let Some(provider) = self.provider() {
                    for mode in &provider.modes {
                        choices.push(Choice::new(&mode.id, &mode.name, ""));
                    }
                }
            }
            Menu::Resume | Menu::Rewind => {}
        }
        Picker {
            menu,
            provider: (menu == Menu::Model).then(|| {
                self.provider()
                    .or_else(|| self.providers().next())
                    .map_or(&self.selection().provider, |p| &p.id)
                    .clone()
                    .into()
            }),
            loading: menu == Menu::Resume,
            matches: Vec::new(),
            choices,
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn open_picker(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let placeholder = match menu {
            Menu::Model => "Search models...",
            Menu::Effort => "Search thinking levels...",
            Menu::Mode => "Search modes...",
            Menu::Resume => "Resume session · search by title or ID",
            Menu::Rewind => "Rewind to before a message · search",
        };
        let mut picker = self.new_picker(menu);
        picker.filter("");
        self.menus_mut().picker = Some(picker);
        self.menus().search.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn toggle_model_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .menus()
            .picker
            .as_ref()
            .is_some_and(|p| p.menu == Menu::Model)
        {
            self.close_picker(window, cx);
        } else {
            self.open_picker(Menu::Model, window, cx);
        }
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menus_mut().picker = None;
        self.menus()
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn step(&mut self, direction: isize, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.menus_mut().picker else {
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
        let Some(picker) = &mut self.menus_mut().picker else {
            return;
        };
        let Some(&ix) = picker.matches.get(index) else {
            return;
        };
        let menu = picker.menu;
        let choice = picker.choices.swap_remove(ix);
        self.pick(menu, choice);
        self.close_picker(window, cx);
    }

    fn choice_row(&self, picker: &Picker, row: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let choice = &picker.choices[picker.matches[row]];
        let current = match picker.menu {
            Menu::Model => {
                choice.detail.as_str() == self.selection().provider
                    && self.model().is_some_and(|m| m.id == choice.id)
            }
            Menu::Effort => self.effort() == Some(&choice.id),
            Menu::Mode => self.current_mode() == Some(&choice.id),
            Menu::Resume | Menu::Rewind => false,
        };
        div()
            .id(("composer-choice", row))
            .w_full()
            .flex()
            .items_center()
            .gap(space_px(8.))
            .h(px(ROW_HEIGHT))
            .px(space_px(12.))
            .when(row == picker.cursor, |el| el.bg(rgb(SELECTED())))
            .hover(|el| el.bg(rgb(SELECTED())))
            .cursor_pointer()
            .when(picker.menu == Menu::Model, |el| {
                el.child(icon(provider_icon(&choice.detail), 14.).text_color(rgb(SOFT())))
            })
            .when(picker.menu == Menu::Mode, |el| {
                el.child(icon("shield-check", 14.).text_color(rgb(SOFT())))
            })
            .when(picker.menu == Menu::Rewind, |el| {
                el.child(icon("rotate-ccw", 14.).text_color(rgb(SOFT())))
            })
            .child(div().min_w_0().truncate().child(choice.title.clone()))
            .when(picker.menu == Menu::Resume, |el| el.child(div().flex_1()))
            .when(
                picker.menu == Menu::Model || !choice.detail.is_empty(),
                |el| {
                    let detail = if picker.menu == Menu::Model {
                        if self.menus().search.read(cx).text().len() == 0 {
                            choice.id.clone().into()
                        } else {
                            // OMP is the harness; show the model's real provider (`zai/glm-5.3` -> zai).
                            match choice.id.split_once('/') {
                                Some((upstream, _)) if choice.detail.as_str() == "omp" => {
                                    upstream.to_owned().into()
                                }
                                _ => provider_name(&choice.detail).to_owned().into(),
                            }
                        }
                    } else {
                        choice.detail.clone()
                    };
                    el.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(text_px(12.))
                            .text_color(rgb(SOFT()))
                            .child(detail),
                    )
                },
            )
            .when(current, |el| {
                el.child(div().flex_1())
                    .child(icon("check", 14.).text_color(rgb(SOFT())))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.choose(row, window, cx)))
    }

    fn render_picker(
        &self,
        picker: &Picker,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<Self> {
        let n = picker.matches.len();
        let models = picker.menu == Menu::Model;
        let width = match picker.menu {
            Menu::Model | Menu::Resume | Menu::Rewind => 560_f32,
            Menu::Effort | Menu::Mode => 260.,
        }
        .min(window.viewport_size().width / px(1.) - 16.);
        let height = if models {
            342.
        } else {
            ROW_HEIGHT * n.clamp(1, 8) as f32
        }
        .min((window.viewport_size().height / px(1.) - 140.).max(ROW_HEIGHT));
        let message = if picker.loading {
            "Loading sessions…"
        } else if picker.menu == Menu::Resume && picker.choices.is_empty() {
            "No sessions in this workspace"
        } else if picker.menu == Menu::Rewind && picker.choices.is_empty() {
            "No messages to rewind to"
        } else {
            "No matches"
        };
        let searching = self.menus().search.read(cx).text().len() > 0;
        let mut content = div().flex().h(px(height)).w_full().min_h_0();
        if models {
            let mut providers = div()
                .id("model-providers")
                .flex_none()
                .w(px((width * 0.345).min(192.)))
                .border_r_1()
                .border_color(rgb(LINE()))
                .overflow_y_scroll();
            for (ix, provider) in self.providers().enumerate() {
                let id = provider.id.clone();
                let selected = !searching && picker.provider.as_ref().is_some_and(|p| p == &id);
                providers = providers.child(
                    div()
                        .id(("provider", ix))
                        .flex()
                        .items_center()
                        .gap(space_px(8.))
                        .h(px(ROW_HEIGHT))
                        .px(space_px(12.))
                        .when(selected, |el| el.bg(rgb(SELECTED())))
                        .hover(|el| el.bg(rgb(SELECTED())))
                        .cursor_pointer()
                        .child(icon(provider_icon(&id), 14.).text_color(rgb(SOFT())))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(provider_name(&id).to_owned()),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let Some(picker) = &mut this.menus_mut().picker else {
                                return;
                            };
                            picker.provider = Some(id.clone().into());
                            picker.filter("");
                            this.menus().search.update(cx, |input, cx| {
                                input.set_value("", window, cx);
                                input.focus(window, cx);
                            });
                            cx.notify();
                        })),
                );
            }
            content = content.child(providers);
        }
        let mut results = div().min_w_0().flex_1().flex().flex_col();
        if let Some(provider) = &picker.provider {
            let heading = if searching {
                "Search results"
            } else {
                provider_name(provider)
            };
            results = results.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(ROW_HEIGHT))
                    .px(space_px(12.))
                    .text_size(text_px(12.))
                    .child(heading.to_owned()),
            );
        }
        if n == 0 {
            results = results.child(
                div()
                    .px(space_px(12.))
                    .py(space_px(8.))
                    .text_color(rgb(SOFT()))
                    .child(message),
            );
        } else {
            results = results.child(
                uniform_list(
                    "composer-choices",
                    n,
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        let Some(picker) = &this.menus().picker else {
                            return vec![];
                        };
                        range.map(|row| this.choice_row(picker, row, cx)).collect()
                    }),
                )
                .track_scroll(picker.scroll.clone())
                .w_full()
                .min_h_0()
                .flex_1(),
            );
        }
        let panel = div()
            .id("composer-picker")
            .w(px(width))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(radius_px(8.))
            .bg(rgb(BG()))
            .text_size(text_px(14.))
            .text_color(rgb(FG()))
            .border_1()
            .border_color(rgb(LINE()))
            .shadow_md()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menus_mut().picker = None;
                cx.notify();
            }))
            .capture_action(cx.listener(|this, _: &input::MoveUp, _, cx| this.step(-1, cx)))
            .capture_action(cx.listener(|this, _: &input::MoveDown, _, cx| this.step(1, cx)))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                if !this.escape_guarded() {
                    this.close_picker(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &input::Enter, window, cx| {
                cx.stop_propagation();
                if let Some(picker) = &this.menus().picker {
                    this.choose(picker.cursor, window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .h(px(48.))
                    .items_center()
                    .gap(space_px(8.))
                    .px(space_px(12.))
                    .border_b_1()
                    .border_color(rgb(LINE()))
                    .child(icon("search", 14.).text_color(rgb(DIM())))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.menus().search)
                                .appearance(false)
                                .p_0()
                                .text_size(text_px(14.))
                                .text_color(rgb(FG())),
                        ),
                    )
                    .when(models, |bar| {
                        let refreshing = self.menus().refreshing;
                        bar.child(
                            div()
                                .id("refresh-providers")
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(28.))
                                .rounded(radius_px(6.))
                                .when(!refreshing, |el| {
                                    el.cursor_pointer().hover(|el| el.bg(rgb(SELECTED())))
                                })
                                .child(if refreshing {
                                    spinner("refresh-providers-spin", 14., SOFT())
                                } else {
                                    icon("rotate-ccw", 14.)
                                        .text_color(rgb(SOFT()))
                                        .into_any_element()
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if !this.menus().refreshing {
                                        this.menus_mut().refreshing = true;
                                        this.menus()
                                            .sender
                                            .send(json!({"type":"providers.refresh"}));
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
            )
            .child(content.child(results))
            .with_animation(
                "picker-enter",
                Animation::new(Duration::from_millis(110)).with_easing(ease_out_quint()),
                |el, t| el.opacity(t),
            );
        deferred(
            anchored()
                .anchor(Corner::BottomLeft)
                .offset(point(px(0.), px(-5.)))
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        )
        .with_priority(1)
    }

    fn model_buttons(&self, bar: Div, width: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let model = self.model();
        let model_label = model
            .map(|m| m.name.as_str())
            .or(self.selection().model.as_deref())
            .unwrap_or("Select model");
        let bar = bar.child(self.menu_button(Menu::Model, model_label, width, window, cx));
        if !model.is_some_and(|m| !m.thinking.is_empty()) {
            return bar;
        }
        let effort = self.effort().unwrap_or("default");
        let mut effort_label = display_effort(effort);
        if effort == "auto"
            && let Some(actual) = &self.selection().auto_thinking
        {
            effort_label.push_str(" · ");
            effort_label.push_str(&display_effort(actual));
        }
        bar.child(self.menu_button(Menu::Effort, &effort_label, width, window, cx))
    }

    fn menu_button(
        &self,
        menu: Menu,
        label: &str,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (id, hint, glyph) = match menu {
            Menu::Model => (
                "model",
                "Select model",
                provider_icon(&self.selection().provider),
            ),
            Menu::Effort => ("effort", "Thinking effort", "brain"),
            Menu::Mode => (
                "mode",
                "Permission mode · Shift+Tab to cycle",
                "shield-check",
            ),
            Menu::Resume | Menu::Rewind => unreachable!(),
        };
        let open = self.menus().picker.as_ref().filter(|p| p.menu == menu);
        let show_label = match menu {
            Menu::Model => width >= 250.,
            Menu::Mode => width >= 390.,
            _ => width >= 480.,
        };
        let show_icon = !show_label
            || menu == Menu::Mode
            || (!Self::COMPACT
                && (menu != Menu::Model
                    || self.model().is_some()
                    || self.selection().model.is_some()));
        let show_chevron = if Self::COMPACT {
            show_label && menu == Menu::Model
        } else {
            width >= 480.
        };
        let button = control(id, hint)
            .when(Self::COMPACT, |el| {
                el.text_size(text_px(13.))
                    .px(space_px(4.))
                    .when(menu == Menu::Model, |el| el.text_color(rgb(FG())))
            })
            .min_w(px(28.))
            .max_w(px(if menu == Menu::Model { 265. } else { 180. }))
            .when(!show_label, |el| el.w(px(28.)).px_0())
            .when(open.is_some(), |el| el.bg(rgb(SELECTED())))
            .when(show_icon, |el| el.child(icon(glyph, 16.)))
            .when(show_label, |el| {
                el.child(div().min_w_0().truncate().child(label.to_owned()))
            })
            .when(show_chevron, |el| {
                el.child(icon("chevron-down", if Self::COMPACT { 12. } else { 14. }))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let was_open = open.is_some();
                    move |this, _, window, cx| {
                        window.prevent_default();
                        if was_open {
                            this.close_picker(window, cx);
                        } else {
                            this.open_picker(menu, window, cx);
                        }
                    }
                }),
            );
        div()
            .relative()
            .flex()
            .min_w(px(28.))
            .child(button)
            .when_some(open, |el, picker| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .child(self.render_picker(picker, window, cx)),
                )
            })
    }
}

impl Composer {
    fn attach(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending.is_none() {
            self.files.update(cx, |f, cx| f.attach(paths, window, cx));
        }
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_some() || self.browsing {
            return;
        }
        self.browsing = true;
        let dialog = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = dialog.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.browsing = false;
                match result {
                    Ok(Ok(Some(paths))) => this.attach(paths, window, cx),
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

    fn ready(&self, cx: &App) -> bool {
        self.pending.is_none()
            && self.audio == "idle"
            && !self.files.read(cx).staging()
            && (self.context.is_some()
                || self
                    .input
                    .read(cx)
                    .text()
                    .chars()
                    .any(|c| !c.is_whitespace()))
    }

    // A draft sent now joins the running OMP turn as a steer instead of interrupting it.
    fn steerable(&self) -> bool {
        !self.draft && self.staged.is_none() && self.agent.steer && self.agent.status == "running"
    }

    fn blank(&self, cx: &App) -> bool {
        self.context.is_none()
            && !self
                .input
                .read(cx)
                .text()
                .chars()
                .any(|c| !c.is_whitespace())
    }

    // The empty Enter is a control press, not a message: it needs no
    // unfinished dictation or attachment staging.
    fn blank_press(&self, cx: &App) -> bool {
        self.audio == "idle" && !self.files.read(cx).staging() && self.blank(cx)
    }

    // Whether an empty Enter would force a waiting steer now (for the send button).
    fn can_force(&self, cx: &App) -> bool {
        !self.draft
            && self.pending.is_none()
            && self.steering.forcing.is_none()
            && self.steering.waiting()
            && self.blank_press(cx)
    }

    fn force(&mut self, steer: SharedString, cx: &mut Context<Self>) {
        self.notice = None;
        self.sender
            .send(json!({"type":"steer.force", "id":self.id, "messageId":steer.as_str()}));
        cx.notify();
    }

    // A plain Enter or a click on send; `false` once it is fully handled here.
    fn press(&mut self, cx: &mut Context<Self>) -> Option<bool> {
        if self.draft {
            return Some(false);
        }
        let blank = self.blank_press(cx);
        match self
            .steering
            .press(self.pending.is_some(), blank, self.steerable())
        {
            Press::Force(steer) => {
                self.force(steer, cx);
                None
            }
            Press::Nothing => None,
            Press::Steer => Some(true),
            Press::Submit => Some(false),
        }
    }

    fn submit(&mut self, queue: bool, window: &mut Window, cx: &mut Context<Self>) {
        let steer = if queue {
            false
        } else {
            match self.press(cx) {
                Some(steer) => steer,
                None => return,
            }
        };
        if !self.ready(cx) {
            return;
        }
        let text = self.input.read(cx).value();
        let command = text.trim();
        let clear = command == "/clear" && self.selection().provider == "omp";
        let restart = command == "/restart" && self.selection().provider == "omp";
        let session_command = clear || restart || matches!(command, "/resume" | "/fork");
        let steer = steer && !session_command;
        if queue && self.draft {
            self.notice = Some("Start a chat with Enter before queueing a message".into());
        } else if queue && session_command {
            self.notice = Some("Use Enter to run a session command".into());
        } else if clear && (self.draft || self.staged.is_some()) {
            self.notice = Some("Start an OMP session before clearing context".into());
        } else if clear && matches!(self.agent.status.as_str(), "running" | "waiting") {
            self.notice =
                Some("Wait for the current turn to finish before clearing context".into());
        } else if restart && (self.draft || self.staged.is_some()) {
            self.notice = Some("Start an OMP session before restarting".into());
        } else if restart && self.context.is_some() {
            self.notice = Some("Remove attachments before running a session command".into());
        } else if session_command && !clear && !restart {
            if self.context.is_some() {
                self.notice = Some("Remove attachments before running a session command".into());
            } else if command == "/resume" {
                self.import_session(window, cx);
            } else if self.draft || self.agent.selection.provider != "omp" {
                self.notice = Some("Fork is available in an existing OMP chat".into());
            } else {
                self.pending = Some("fork");
                self.sender.send(json!({"type":"fork", "id":self.id, "cwd":self.cwd, "provider":self.agent.selection.provider}));
            }
        } else {
            // /clear and /restart go to the daemon as plain text; the omp provider runs them.
            let kind = if self.draft { "create" } else { "send" };
            let mut request = json!({"type":kind, "id":self.id});
            self.files.read(cx).encode(&text, &mut request, "text");
            if queue {
                request["queue"] = Value::Bool(true);
            } else if steer {
                let id = steer_id();
                request["steer"] = Value::Bool(true);
                request["messageId"] = json!(id.as_str());
                self.steering.sending(id);
            }
            if self.draft || self.staged.is_some() {
                request["cwd"] = json!(self.cwd);
                self.selection().encode(&mut request);
                if let Some(context) = &self.context {
                    request["context"] = context.clone();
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

    // Debounce 35 ms like the web composer, then ask the daemon for the word's rest.
    fn request_word(&mut self, cx: &mut Context<Self>) {
        self.word_task = None;
        let input = self.input.read(cx);
        let text = input.value().to_string();
        let query = (input.cursor() == input.text().len())
            .then(|| word_query(&text))
            .flatten();
        let Some((before, prefix)) = query else {
            self.word = None;
            return;
        };
        self.word_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(35))
                .await;
            let _ = this.update(cx, |this, _| {
                this.sender.send(json!({
                    "type": "word", "id": this.id,
                    "before": before, "prefix": prefix, "draft": text,
                }));
            });
        }));
    }

    // The daemon's suffix, while the draft is still exactly what it was asked about.
    fn word_suffix(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        let word = self.word.as_ref()?;
        let input = self.input.read(cx);
        if self.pending.is_some()
            || self.composing
            || input.cursor() != input.text().len()
            || input.value().as_str() != word.draft
            || word_query(&word.draft).is_none()
            || !self.input.update(cx, |state, cx| {
                state.marked_text_range(window, cx).is_none()
                    && state
                        .selected_text_range(true, window, cx)
                        .is_some_and(|s| s.range.is_empty())
            })
        {
            return None;
        }
        Some(word.suffix.clone())
    }

    fn complete(&mut self, tab: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((ix, cycle)) = self.prediction(window, cx) {
            if tab || !cycle {
                let choice = &self.agent.predictions[ix];
                self.input.update(cx, |input, cx| {
                    let end = input.text().chars().map(char::len_utf16).sum();
                    input.replace_text_in_range(Some(0..end), choice, window, cx);
                });
                cx.stop_propagation();
            }
            return;
        }
        let Some(suffix) = self.word_suffix(window, cx) else {
            return;
        };
        let Some(word) = self.word.take() else { return };
        if let Some((before, prefix)) = word_query(&word.draft) {
            self.sender.send(json!({
                "type": "word", "id": self.id,
                "before": before, "prefix": prefix, "accepted": suffix,
            }));
        }
        let inserted = if tab { format!("{suffix} ") } else { suffix };
        self.input.update(cx, |input, cx| {
            let end: usize = input.text().chars().map(char::len_utf16).sum();
            input.replace_text_in_range(Some(end..end), &inserted, window, cx);
        });
        cx.stop_propagation();
    }
}

impl Composer {
    // omp's queue band: "Steering · N" over one dim line per waiting steer. A steer
    // the daemon is interrupting for turns amber; the header tracks the force's ack.
    fn steer_band(&self) -> Option<impl IntoElement> {
        let steers = &self.steering.steers;
        // A force latched before the ack shows before the steer's first snapshot.
        let requested = self.steering.forcing.is_some();
        if steers.is_empty() && !requested {
            return None;
        }
        let forcing = !steers.is_empty() && steers.iter().all(|s| s.forcing);
        let status = if requested {
            h_flex()
                .gap(space_px(4.))
                .text_color(rgb(AMBER()))
                .child(spinner("steer-force", 12., AMBER()))
                .child("Interrupting…")
        } else if forcing {
            h_flex()
                .text_color(rgb(AMBER()))
                .child("Interrupted · sending now")
        } else {
            h_flex().text_color(rgb(DIM())).child("Enter sends now")
        };
        let header = h_flex()
            .gap(space_px(6.))
            .text_color(rgb(if forcing { AMBER() } else { SOFT() }))
            .child(icon("send", 13.).text_color(rgb(if forcing { AMBER() } else { BLUE() })))
            .child(format!("Steering · {}", steers.len().max(1)))
            .child(div().flex_1())
            .child(status);
        let rows = steers.iter().map(|steer| {
            h_flex()
                .gap(space_px(6.))
                .pl(space_px(19.))
                .min_w_0()
                .text_color(rgb(if steer.forcing { FG() } else { DIM() }))
                .child(div().min_w_0().truncate().child(steer.text.clone()))
        });
        Some(
            v_flex()
                .id("steering")
                .w_full()
                .gap(space_px(2.))
                .px(space_px(6.))
                .py(space_px(4.))
                .rounded(radius_px(8.))
                .border_1()
                .border_color(rgb(if forcing { AMBER() } else { BORDER() }))
                .text_size(text_px(12.))
                .child(header)
                .children(rows),
        )
    }

    fn features(&self, mut bar: Div, cx: &Context<Self>) -> Div {
        if self.draft || self.staged.is_some() || self.width < 500. {
            return bar;
        }
        for (ix, feature) in self.agent.features.iter().enumerate() {
            let Some(key) = feature["id"].as_str() else {
                continue;
            };
            let label = feature["label"].as_str().unwrap_or(key);
            let (current, next, enabled) = if let Some(on) = feature["value"].as_bool() {
                (if on { "On" } else { "Off" }, json!(!on), on)
            } else if let Some(options) = feature["options"].as_array().filter(|a| !a.is_empty()) {
                let selected = options.iter().position(|v| v["id"] == feature["value"]);
                let index = selected.map_or(0, |n| (n + 1) % options.len());
                (
                    selected
                        .and_then(|ix| options[ix]["label"].as_str())
                        .unwrap_or("Default"),
                    options[index]["id"].clone(),
                    false,
                )
            } else {
                continue;
            };
            let hint = format!("{label}: {current}");
            let key = key.to_owned();
            bar = bar.child(
                div()
                    .id(("provider-option", ix))
                    .flex_none()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(SELECTED())))
                    .tooltip(move |w, c| Tooltip::new(hint.clone()).build(w, c))
                    .child(icon("settings-2", 14.).text_color(rgb(if enabled {
                        ACCENT()
                    } else {
                        SOFT()
                    })))
                    .on_click(cx.listener(move |s, _, _, _| {
                        s.sender.send(
                            json!({"type":"configure","id":s.id,"options":{(key.clone()):next}}),
                        )
                    })),
            );
        }
        bar
    }

    fn audio_button(
        &self,
        command: &'static str,
        glyph: &'static str,
        hint: &'static str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let active = self.audio != "idle";
        control(command, hint)
            .w(px(28.))
            .flex_none()
            .px_0()
            .when(active, |el| el.bg(rgb(GREEN())))
            .child(icon(glyph, 18.).text_color(rgb(FG())))
            .on_click(cx.listener(move |s, _, _, c| {
                if matches!(command, "voice.start" | "voice.enable") {
                    s.notice = None;
                    s.audio = "processing".into();
                }
                s.sender.send(json!({"type":command,"id":s.id}));
                c.notify();
            }))
    }

    fn context_meter(&self) -> Stateful<Div> {
        let used = self.agent.context_used;
        let total = self.agent.context_max;
        let (hint, percent) = match (used, total) {
            (Some(n), Some(max)) if max > 0 => {
                let percent = (100. * n as f64 / max as f64).round() as usize;
                (
                    format!("Context window: {percent}% used · {n} of {max} tokens"),
                    percent.min(100),
                )
            }
            _ => ("Context window: No context data".to_owned(), 0),
        };
        // Render both strokes in one coordinate system, including at fractional display scales.
        use std::{cell::RefCell, sync::Arc};
        thread_local! {
            // Rebuilt when design.json changes the ring colors.
            static RINGS: RefCell<(u64, Vec<Option<Arc<gpui::Image>>>)> =
                const { RefCell::new((u64::MAX, Vec::new())) };
        }
        let epoch = crate::style::epoch();
        let ring = RINGS.with_borrow_mut(|(seen, rings)| {
            if *seen != epoch {
                *seen = epoch;
                *rings = vec![None; 101];
            }
            rings[percent].get_or_insert_with(|| {
            // GPUI uploads SVG pixmaps directly to its BGRA atlas, unlike raster images.
            let bgra = |rgb: u32| rgb.swap_bytes() >> 8;
            let track = bgra(BUBBLE());
            let color = bgra(match percent {
                91.. => DANGER(),
                70.. => AMBER(),
                _ => SOFT(),
            });
            let length = std::f32::consts::TAU * 7. * percent as f32 / 100.;
            let mut svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 16 16" fill="none" stroke-width="2"><circle cx="8" cy="8" r="7" stroke="#{track:06x}"/>"##);
            if percent>0 {
                svg.push_str(&format!(r##"<circle cx="8" cy="8" r="7" stroke="#{color:06x}" stroke-dasharray="{length} 45" stroke-linecap="round" transform="rotate(-90 8 8)"/>"##));
            }
            svg.push_str("</svg>");
            Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Svg,svg.into_bytes()))
            }).clone()
        });
        div()
            .id("context-window")
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .tooltip(move |w, c| Tooltip::new(hint.clone()).build(w, c))
            .child(gpui::img(ring).size(px(16.)))
    }
}

#[cfg(test)]
mod picker_tests {
    use super::*;

    fn waiting(id: &str, forcing: bool) -> Steer {
        Steer {
            id: id.to_owned().into(),
            text: "look at the tests too".into(),
            forcing,
        }
    }

    fn force(id: &str) -> Press {
        Press::Force(id.to_owned().into())
    }

    // The composer's sequence for one steer: press, send, ack ("sent").
    fn steer(state: &mut Steering, id: &str) {
        assert_eq!(state.press(false, false, true), Press::Steer);
        state.sending(id.to_owned().into());
    }

    #[test]
    fn idle_and_non_steering_agents_keep_the_ordinary_submit() {
        let mut state = Steering::default();
        assert_eq!(state.press(false, false, false), Press::Submit);
        assert_eq!(state.press(false, true, false), Press::Nothing);
        // Another request in flight blocks as before.
        assert_eq!(state.press(true, false, true), Press::Nothing);
        assert_eq!(state.forcing, None);
    }

    #[test]
    fn a_rapid_second_enter_before_the_ack_forces_that_steer_once() {
        let mut state = Steering::default();
        steer(&mut state, "a");
        // The draft is still in the field and the send unanswered (busy).
        assert_eq!(state.press(true, false, true), force("a"));
        assert_eq!(state.press(true, false, true), Press::Nothing);
        // The ack and the steer's snapshot arrive: still no second force.
        state.outgoing = None;
        state.steers = vec![waiting("a", false)];
        assert_eq!(state.press(false, true, true), Press::Nothing);
        // The force's answer, then the band showing it forcing: nothing left.
        state.answered("a");
        state.steers = vec![waiting("a", true)];
        assert_eq!(state.press(false, true, true), Press::Nothing);
    }

    #[test]
    fn an_empty_enter_after_the_ack_forces_the_newest_waiting_steer() {
        let mut state = Steering::default();
        steer(&mut state, "a");
        state.outgoing = None;
        state.steers = vec![waiting("a", false)];
        // More words while one waits steer again; only the empty Enter forces.
        assert_eq!(state.press(false, false, true), Press::Steer);
        state.steers.push(waiting("b", false));
        assert_eq!(state.press(false, true, true), force("b"));
        // Unanswered: further presses, empty or not, do nothing.
        assert_eq!(state.press(false, true, true), Press::Nothing);
        assert_eq!(state.press(false, false, true), Press::Nothing);
        // A stale answer for another steer does not release it.
        state.answered("a");
        assert_eq!(state.forcing.as_ref().map(SharedString::as_ref), Some("b"));
        // The force works even after the turn stopped looking "running".
        state.answered("b");
        state.steers = vec![waiting("a", true), waiting("c", false)];
        assert_eq!(state.press(false, true, false), force("c"));
    }

    #[test]
    fn a_steer_delivered_before_the_press_leaves_nothing_to_force() {
        let mut state = Steering::default();
        steer(&mut state, "a");
        state.outgoing = None;
        state.steers.clear();
        assert_eq!(state.press(false, true, true), Press::Nothing);
    }

    #[test]
    fn a_refused_steer_drops_its_latched_force_and_the_next_steer_starts_clean() {
        let mut state = Steering::default();
        steer(&mut state, "a");
        assert_eq!(state.press(true, false, true), force("a"));
        state.failed();
        assert_eq!(state.outgoing, None);
        assert_eq!(state.forcing, None);
        // The bridge's late answer for the refused steer changes nothing.
        state.answered("a");
        steer(&mut state, "b");
        assert_eq!(state.press(true, false, true), force("b"));
    }

    #[test]
    fn only_a_fresh_press_counts_as_the_second_enter() {
        let start = Instant::now();
        // First press: nothing was down.
        assert!(!repeated(None, start));
        // Key-repeat while held.
        assert!(repeated(Some(start), start + Duration::from_millis(40)));
        // Key-up cleared it: a quick double-tap is two presses.
        assert!(!repeated(None, start + Duration::from_millis(80)));
        // A lost key-up only suppresses briefly.
        assert!(!repeated(Some(start), start + ENTER_REPEAT));
    }

    #[test]
    fn steer_ids_are_unique_before_any_ack() {
        assert_ne!(steer_id(), steer_id());
    }

    #[test]
    fn steer_snapshots_keep_order_and_states_and_skip_items_without_ids() {
        let steers = parse_steers(&json!([
            {"id": "a", "text": "first", "state": "steering"},
            {"text": "no id"},
            {"id": "b", "text": "second", "state": "forcing"},
        ]));
        assert_eq!(
            steers,
            vec![
                Steer {
                    id: "a".into(),
                    text: "first".into(),
                    forcing: false
                },
                Steer {
                    id: "b".into(),
                    text: "second".into(),
                    forcing: true
                },
            ]
        );
        assert!(parse_steers(&Value::Null).is_empty());
    }

    #[test]
    fn switching_back_to_routing_clears_manual_settings_and_keeps_imports_real() {
        let mut draft = ModelSelection::routed();
        draft.pick(Menu::Model, Choice::new("test-model", "Test", "codex"));
        draft.pick(Menu::Effort, Choice::new("high", "High", ""));
        draft.pick(Menu::Mode, Choice::new("plan", "Plan", ""));
        assert_eq!(draft.session_provider(), "codex");
        let mut request = json!({});
        draft.encode(&mut request);
        assert_eq!(
            request,
            json!({"provider":"codex", "model":"test-model", "thinking":"high", "mode":"plan"})
        );

        draft.pick(Menu::Model, Choice::new("auto", "Auto-routed", "router"));
        let mut request = json!({});
        draft.encode(&mut request);
        assert_eq!(request, json!({"provider":"router", "model":"auto"}));
        assert_eq!(draft.session_provider(), "omp");
    }

    #[test]
    fn word_query_matches_the_web_composer() {
        let q = |t: &str| word_query(t).map(|(b, p)| (b, p));
        assert_eq!(q("run the té"), Some(("run the ".into(), "té".into())));
        assert_eq!(q("te"), Some((String::new(), "te".into())));
        assert_eq!(q("(te"), Some(("(".into(), "te".into())));
        assert_eq!(q("run the "), None);
        assert_eq!(q("/mod"), None);
        assert_eq!(q("`foo te"), None);
        assert_eq!(q("a.b"), None);
    }
}

fn remove_button(ix: usize) -> Stateful<Div> {
    div()
        .id(("remove-attachment", ix))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(22.))
        .rounded_full()
        .bg(rgb(SELECTED()))
        .border_1()
        .border_color(rgb(BUBBLE()))
        .cursor_pointer()
        .hover(|el| el.bg(rgb(BUBBLE())))
        .child(icon("x", 12.).text_color(rgb(FG())))
        .tooltip(|window, cx| Tooltip::new("Remove attachment").build(window, cx))
}

fn control(id: &'static str, hint: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(space_px(8.))
        .flex()
        .items_center()
        .justify_center()
        .gap(space_px(4.))
        .rounded_full()
        .cursor_pointer()
        .text_color(rgb(SOFT()))
        .text_size(text_px(14.))
        .hover(|el| el.bg(rgb(SELECTED())).text_color(rgb(FG())))
        .tooltip(move |window, cx| Tooltip::new(hint).build(window, cx))
}

// Draw after the editor has shaped its lines. Reusing its caret bounds avoids
// measuring the prefix a second time and respects Unicode and soft wraps.
fn ghost(input: Entity<InputState>, suffix: SharedString, cycle: bool) -> impl IntoElement {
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
                color: rgb(DIM()).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(
                suffix,
                px(if cycle { 12. } else { TEXT_SIZE }),
                &[run],
                None,
            );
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
        let focused = self.input_focused(window, cx);
        let ready = self.ready(cx);
        let prediction = self.prediction(window, cx);
        let word = if prediction.is_none() {
            self.word_suffix(window, cx)
        } else {
            None
        };
        let len = self.input.read(cx).text().len();
        let has_mode =
            (!self.draft || self.model().is_some() || self.agent.selection.mode.is_some())
                && self.provider().is_some_and(|p| !p.modes.is_empty());
        let mode_label = self
            .mode()
            .map(|m| m.name.as_str())
            .or(self.selection().mode.as_deref())
            .unwrap_or("Mode");
        let mut editor = div()
            .w_full()
            .relative()
            .text_size(text_px(TEXT_SIZE))
            .line_height(text_px(22.))
            .capture_action(cx.listener(|this, action: &input::Enter, window, cx| {
                if !this.input.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                }) {
                    cx.stop_propagation();
                    // Key bindings run before key-down listeners, so the action
                    // itself tells a held key's repeats from a fresh press.
                    let now = Instant::now();
                    let repeat = repeated(this.enter_down.replace(now), now);
                    if !repeat {
                        // Input binds secondary-enter to Ctrl+Enter on Linux.
                        this.submit(action.secondary, window, cx);
                    }
                }
            }))
            .capture_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                if event.keystroke.key == "enter" {
                    this.enter_down = None;
                }
            }))
            .capture_action(cx.listener(|this, _: &input::IndentInline, window, cx| {
                this.complete(true, window, cx)
            }))
            .capture_action(cx.listener(|this, _: &input::MoveRight, window, cx| {
                this.complete(false, window, cx)
            }))
            .capture_action(cx.listener(Self::cycle_mode))
            .on_action(cx.listener(|this, _: &OpenModelPicker, window, cx| {
                cx.stop_propagation();
                this.toggle_model_picker(window, cx);
            }))
            .capture_action(
                cx.listener(|this, _: &input::Escape, window, cx| this.escape(window, cx)),
            )
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "enter" && key.modifiers.shift && this.pending.is_none() {
                    cx.stop_propagation();
                    this.input
                        .update(cx, |input, cx| input.replace("\n", window, cx));
                }
            }));
        let mut overlay: Option<gpui::AnyElement> = None;
        if len == 0 {
            // The stock placeholder is shaped as one unwrapped line. A separate
            // layer lets long predictions and the prompt wrap in narrow splits.
            let hint =
                !focused && prediction.is_none() && self.width >= 480. && !self.steering.waiting();
            let prompt: SharedString = prediction
                .map(|(ix, _)| self.agent.predictions[ix].clone().into())
                .unwrap_or_else(|| {
                    if self.steering.waiting() && self.steering.forcing.is_none() {
                        "Enter interrupts the turn and sends the steer now".into()
                    } else {
                        PLACEHOLDER.into()
                    }
                });
            editor = editor.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .gap(space_px(12.))
                    .overflow_hidden()
                    .text_color(rgb(DIM()))
                    .child(div().flex_1().min_w_0().child(prompt))
                    .when(hint, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(text_px(12.))
                                .line_height(text_px(22.))
                                .child("Ctrl+L to focus"),
                        )
                    }),
            );
        } else if let Some((ix, cycle)) = prediction {
            let suffix = if cycle {
                format!("  Tab · {} more", self.agent.predictions.len() - 1)
            } else {
                self.agent.predictions[ix][len..]
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            };
            if !suffix.is_empty() {
                overlay = Some(ghost(self.input.clone(), suffix.into(), cycle).into_any_element());
            }
        } else if let Some(suffix) = word {
            overlay = Some(ghost(self.input.clone(), suffix.into(), false).into_any_element());
        }
        let pending = self.pending.is_some();
        editor = editor.child(
            self.files
                .update(cx, |files, c| files.field(pending, overlay, c)),
        );
        let mut body = div()
            .id("composer")
            .w_full()
            .max_w(px(MAX_WIDTH))
            .min_w_0()
            .flex()
            .flex_col()
            .gap(space_px(8.))
            .rounded(radius_px(14.))
            .border_1()
            .border_color(rgb(if focused || self.menus.is_open() {
                BUBBLE()
            } else {
                BORDER()
            }))
            .bg(rgb(COMPOSER()))
            .px(space_px(7.))
            .py(space_px(7.))
            .text_color(rgb(FG()))
            .drag_over::<ExternalPaths>(|el, _, _, _| {
                el.bg(rgb(HOVER())).border_color(rgb(ACCENT()))
            })
            .on_drop(cx.listener(|this, files: &ExternalPaths, window, cx| {
                this.attach(files.paths().iter().cloned(), window, cx);
            }));
        if !self.menus.is_open() && focused && (1..=8).contains(&len) && self.pending.is_none() {
            let text = self.input.read(cx).value();
            let mut commands = div().flex().gap_2();
            let mut visible = false;
            for (name, label) in [
                ("/resume", "Resume a session"),
                ("/fork", "Fork this chat"),
                ("/clear", "Clear context, keep this session"),
                ("/restart", "Restart the OMP process, keep this session"),
            ] {
                if name.starts_with(text.as_str())
                    && (name == "/resume"
                        || (!self.draft && self.agent.selection.provider == "omp"))
                {
                    visible = true;
                    commands = commands.child(
                        control(name, label)
                            .bg(rgb(BORDER()))
                            .text_color(rgb(ACCENT()))
                            .child(name)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.input
                                    .update(cx, |input, cx| input.set_value(name, window, cx));
                                this.submit(false, window, cx);
                            })),
                    );
                }
            }
            if visible {
                body = body.child(commands);
            }
        }
        if let Some(context) = &self.context {
            let title = context["title"]
                .as_str()
                .unwrap_or("Conversation context")
                .to_owned();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded_md()
                    .bg(rgb(SELECTED()))
                    .p_2()
                    .child(icon("message-square", 18.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(text_px(14.))
                            .child(title),
                    )
                    .when(self.pending.is_none(), |d| {
                        d.child(remove_button(0).on_click(cx.listener(|s, _, w, c| {
                            s.context = None;
                            s.focus(w, c);
                            c.notify();
                        })))
                    }),
            );
        }
        if let Some(staged) = &self.staged {
            let hint = format!("Switch to {} on send", provider_name(&staged.provider));
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(space_px(6.))
                    .text_color(rgb(SOFT()))
                    .text_size(text_px(13.))
                    .child(hint)
                    .child(
                        control("cancel-switch", "Keep current provider")
                            .child(icon("x", 14.))
                            .on_click(cx.listener(|s, _, _, c| {
                                s.staged = None;
                                c.notify();
                            })),
                    ),
            );
        }
        if let Some(band) = self.steer_band() {
            body = body.child(band);
        }
        if let Some(message) = &self.notice {
            body = body.child(
                div()
                    .text_size(text_px(12.))
                    .text_color(rgb(0xffad91))
                    .child(message.clone()),
            );
        }
        let editing = div()
            .flex_1()
            .min_w_0()
            .py(space_px(3.))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus(window, cx);
                }),
            )
            .child(editor);
        let row = h_flex()
            .w_full()
            .items_end()
            .gap(space_px(7.))
            .child(
                control("attach", "Attach files · drop or paste here")
                    .w(px(28.))
                    .px_0()
                    .flex_none()
                    .text_color(rgb(FG()))
                    .child(icon("plus", 20.))
                    .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
            )
            .child(editing);
        let folder = Path::new(&self.cwd)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(if self.cwd.is_empty() {
                "No folder"
            } else {
                &self.cwd
            })
            .to_owned();
        let cwd = self.cwd.clone();
        let mut bar = h_flex()
            .relative()
            .w_full()
            .px(space_px(7.))
            .gap(space_px(4.))
            .when(self.width >= 390., |el| {
                el.child(
                    h_flex()
                        .id("composer-folder")
                        .min_w_0()
                        .max_w(px(180.))
                        .gap(space_px(6.))
                        .pl(space_px(7.))
                        .text_size(text_px(13.))
                        .text_color(rgb(FG()))
                        .child(icon("folder", 15.))
                        .child(div().min_w_0().truncate().child(folder))
                        .tooltip(move |w, c| Tooltip::new(cwd.clone()).build(w, c)),
                )
            })
            .when(self.draft, |el| {
                el.child(
                    control("import-session", "Import session")
                        .flex_none()
                        .text_size(text_px(13.))
                        .child(icon("import", 15.))
                        .when(self.width >= 560., |el| el.child("Import session"))
                        .on_click(cx.listener(|s, _, w, c| s.import_session(w, c))),
                )
            })
            .when(has_mode, |bar| {
                bar.child(self.menu_button(Menu::Mode, mode_label, self.width, window, cx))
            })
            .map(|bar| self.features(bar, cx))
            .child(div().flex_1());
        if let Some(picker) = self
            .menus
            .picker
            .as_ref()
            .filter(|p| matches!(p.menu, Menu::Resume | Menu::Rewind))
        {
            bar = bar.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .child(self.render_picker(picker, window, cx)),
            );
        }
        if prediction.is_some() && focused && self.width >= 480. {
            bar = bar.child(
                control("complete", "Tab completes or cycles · Right completes")
                    .text_size(text_px(12.))
                    .text_color(rgb(DIM()))
                    .child("Tab")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            window.prevent_default();
                            this.complete(true, window, cx);
                        }),
                    ),
            );
        }
        let running = matches!(self.agent.status.as_str(), "running" | "waiting");
        if !self.draft && self.width >= 480. {
            bar = bar.child(self.context_meter());
        }
        bar = self.model_buttons(bar, self.width, window, cx);
        let mut row = match self.audio.as_str() {
            "voice" => row.child(self.audio_button(
                "voice.disable",
                "audio-lines",
                "Disable voice mode",
                cx,
            )),
            "recording" => row
                .child(self.audio_button("voice.cancel", "x", "Cancel dictation", cx))
                .child(self.audio_button("voice.finish", "check", "Finish dictation", cx)),
            "processing" => {
                row.child(self.audio_button("voice.cancel", "x", "Cancel transcription", cx))
            }
            _ => row
                .child(self.audio_button("voice.start", "mic", "Start dictation", cx))
                .when(
                    !self.draft && !ready && !running && self.pending.is_none(),
                    |b| {
                        b.child(self.audio_button(
                            "voice.enable",
                            "audio-lines",
                            "Enable voice mode",
                            cx,
                        ))
                    },
                ),
        };
        if running {
            row = row.child(
                div()
                    .id("stop")
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.))
                    .rounded_full()
                    .cursor_pointer()
                    .tooltip(|window, cx| Tooltip::new("Stop agent").build(window, cx))
                    .bg(rgb(0xe32620))
                    .hover(|el| el.bg(rgb(0xc51d18)))
                    .child(div().size(px(13.)).rounded(radius_px(2.)).bg(rgb(FG())))
                    .on_click(cx.listener(|this, _, _, _| {
                        this.sender.send(json!({"type":"stop", "id":this.id}))
                    })),
            );
        }
        if !self.draft && ready {
            bar = bar.child(
                control("queue", "Queue after the current turn · Ctrl+Enter")
                    .flex_none()
                    .child(icon("list-end", 16.))
                    .when(self.width >= 620., |el| {
                        el.child("Queue").text_size(text_px(13.))
                    })
                    .when(self.width < 620., |el| el.w(px(28.)).px_0())
                    .bg(rgb(SELECTED()))
                    .text_color(rgb(ACCENT()))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus(window, cx);
                        this.submit(true, window, cx);
                    })),
            );
        }
        // A steer joins the running turn (blue); an empty Enter over a waiting
        // steer interrupts the turn to send it now (amber).
        let force = self.can_force(cx);
        let steer = ready && self.steerable();
        let live = ready || force;
        if live || self.pending.is_some() || self.steering.forcing.is_some() {
            let hint = if force || self.steering.forcing.is_some() {
                "Interrupt the turn and send the steer now (Enter)"
            } else if steer {
                "Steer the running turn (Enter) · Ctrl+Enter queues after it"
            } else {
                "Send (Enter) · Shift+Enter for a new line"
            };
            row = row.child(
                div()
                    .id("send")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(28.))
                    .rounded_full()
                    .bg(rgb(if force {
                        AMBER()
                    } else if steer {
                        BLUE()
                    } else if ready {
                        GREEN()
                    } else {
                        BUBBLE()
                    }))
                    .when(live, |el| {
                        el.cursor_pointer().hover(move |el| {
                            if force || steer {
                                el.opacity(0.85)
                            } else {
                                el.bg(rgb(0x278655))
                            }
                        })
                    })
                    .map(|el| {
                        if self.steering.forcing.is_some() {
                            el.child(spinner("forcing", 16., AMBER()))
                        } else if self.pending.is_some() {
                            el.child(spinner("sending", 16., SOFT()))
                        } else {
                            el.child(
                                icon(
                                    if force || steer {
                                        "send"
                                    } else if self.draft {
                                        "corner-down-left"
                                    } else {
                                        "arrow-up"
                                    },
                                    16.,
                                )
                                // Dark ink on the pastel steer and force fills.
                                .text_color(rgb(
                                    if force || steer {
                                        BG()
                                    } else if live {
                                        FG()
                                    } else {
                                        SOFT()
                                    },
                                )),
                            )
                        }
                    })
                    .tooltip(move |window, cx| Tooltip::new(hint).build(window, cx))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus(window, cx);
                        this.submit(false, window, cx);
                    })),
            );
        }
        let previous_width = self.width;
        let composer = cx.weak_entity();
        div()
            .flex_none()
            .flex()
            .justify_center()
            .w_full()
            .min_w_0()
            .px(space_px(16.))
            .pb(space_px(16.))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(MAX_WIDTH))
                    .min_w_0()
                    .gap(space_px(6.))
                    .child(body.child(row))
                    .child(bar),
            )
            .on_children_prepainted(move |children, window, _| {
                let width = children[0].size.width / px(1.);
                if width != previous_width {
                    let composer = composer.clone();
                    window.on_next_frame(move |_, cx| {
                        let _ = composer.update(cx, |this, cx| {
                            this.width = width;
                            cx.notify();
                        });
                    });
                }
            })
    }
}
