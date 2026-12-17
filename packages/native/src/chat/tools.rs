use super::*;
use std::time::Instant;

const EXPANDED_LINES: usize = 500;
const EXPANDED_BYTES: usize = 128 * 1024;

#[derive(Default)]
pub(super) struct State {
    started: Option<Instant>,
    tick: Option<Task<()>>,
    pub(super) cells: Vec<Disclosure>,
    write: Option<Box<WritePreview>>,
}

impl State {
    pub(super) fn clear_preview(&mut self) {
        self.write = None;
    }
}

// A write's visible tail moves as lines arrive. Keep the text and its byte
// ranges together until the next colored tail is ready, even across row updates.
#[derive(Default)]
struct WritePreview {
    shown: RichText,
    language: SharedString,
    pending: Option<Task<()>>,
}

impl WritePreview {
    fn update(
        &mut self,
        key: &SharedString,
        text: &SharedString,
        language: &SharedString,
        cx: &mut Context<Chat>,
    ) {
        if self.pending.is_some() || (self.shown.text == *text && self.language == *language) {
            return;
        }
        let key = key.clone();
        let text = text.clone();
        let language = language.clone();
        let light = crate::style::is_light();
        let job = cx.background_spawn(async move {
            let spans = syntax_spans(&text, &language, light);
            (
                RichText {
                    text,
                    spans,
                    ..Default::default()
                },
                language,
            )
        });
        self.pending = Some(cx.spawn(async move |this, cx| {
            let (shown, language) = job.await;
            let _ = this.update(cx, |chat, cx| {
                let Some(row) = chat.timeline.rows.get_mut(&key) else {
                    return;
                };
                let Some(write) = &mut row.tools.write else {
                    return;
                };
                write.shown = shown;
                write.language = language;
                write.pending = None;
                let index = row.index;
                let pinned = chat.timeline.at_end();
                chat.timeline.invalidate(index);
                if pinned {
                    chat.timeline.latest();
                }
                cx.notify();
            });
        }));
    }
}

#[derive(Default, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(super) struct Disclosure {
    collapsed: bool,
    more: bool,
}

impl Message {
    pub(super) fn is_tool(&self) -> bool {
        matches!(self.kind.as_str(), "tool" | "diff" | "todo")
    }

    fn category(&self) -> &str {
        match (
            self.kind.as_str(),
            self.tool.as_str(),
            self.tool_type.as_str(),
        ) {
            ("todo", _, _) => "todo",
            (_, "background", _) => "background",
            (_, "eval", _) => "eval",
            (_, "find", _) => "find",
            ("diff", _, _) => "edit",
            (_, _, t @ ("shell" | "read" | "write" | "edit" | "search" | "sub_agent")) => t,
            (_, "bash", _) => "shell",
            (_, tool, _) => tool,
        }
    }
}

pub(super) fn extension(file: &str) -> &str {
    let name = file
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default();
    match name.rsplit_once('.').map_or(name, |(_, ext)| ext) {
        "mjs" | "cjs" | "mts" | "cts" => "js",
        "rbxmx" | "rbxlx" => "xml",
        ext => ext,
    }
}

fn language_name(language: &str) -> &'static str {
    match language {
        "js" | "javascript" | "JavaScript" => "JavaScript",
        "py" | "python" | "python3" | "Python" => "Python",
        _ => "Eval",
    }
}

fn first_line(s: &str) -> &str {
    let line = s.lines().next().unwrap_or_default().trim();
    &line[..line.floor_char_boundary(480)]
}

// Highlight the CLI layout without adding escape sequences to copied text.
fn find_spans(text: &str) -> Spans {
    use crate::style::CYAN;
    let mut spans = Spans::new();
    let mut offset = 0;
    for line in text.lines() {
        let mut paint = |start: usize, len: usize, color| {
            if len > 0 {
                spans.push((offset + start..offset + start + len, foreground(color)));
            }
        };
        if let Some((meter, rest)) = line.split_once(' ')
            && meter.starts_with(['━', '─'])
            && let Some((score, rest)) = rest.split_once("  ")
            && let Ok(value) = score.parse::<f32>()
        {
            let color = if value >= 0.7 {
                GREEN()
            } else if value >= 0.4 {
                AMBER()
            } else {
                MUTED()
            };
            paint(0, meter.trim_end_matches('─').len(), color);
            paint(meter.len() + 1, score.len(), color);
            let path = rest.rsplit_once("  ").map_or(rest, |(path, _)| path);
            paint(line.len() - rest.len(), path.len(), CYAN());
        } else if let Some(rest) = line
            .strip_prefix("  └─ ")
            .or_else(|| line.strip_prefix("  "))
            && let Some((location, tail)) = rest.split_once("  ")
        {
            paint(line.len() - rest.len(), location.len(), CYAN());
            let snippet = tail
                .split_once("  ")
                .filter(|(score, _)| score.parse::<f32>().is_ok())
                .map_or(tail, |(_, snippet)| snippet);
            paint(line.len() - snippet.len(), snippet.len(), INK());
        } else if line.starts_with("partial") || line.starts_with("no hits") {
            paint(0, line.len(), AMBER());
        } else if line.starts_with("find unavailable") {
            paint(0, line.len(), RED());
        } else if let Some((count, _)) = line.split_once(" · ")
            && count.ends_with("hit(s)")
        {
            paint(0, count.len(), INK());
        }
        offset += line.len() + 1;
    }
    spans
}

#[derive(Default)]
struct Chip {
    icon: &'static str,
    label: SharedString,
    color: u32,
}

impl Chip {
    fn new(icon: &'static str, color: u32, label: impl Into<SharedString>) -> Self {
        Self {
            icon,
            color,
            label: label.into(),
        }
    }

    // A neutral chip; only the glyph and label carry the status color.
    fn render(&self) -> Div {
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(space_px(4.))
            .rounded_full()
            .h(px(20.))
            .when_else(
                self.label.is_empty(),
                |el| el.px(space_px(3.)),
                |el| el.px(space_px(8.)).bg(rgb(FIELD())),
            )
            .text_color(rgb(self.color))
            .text_size(text_px(12.))
            .line_height(text_px(18.))
            .font_weight(FontWeight::MEDIUM)
            .map(|el| match self.icon {
                "" => el,
                "loader-circle" => el.child(crate::style::spinner("running", 13., self.color)),
                name => el.child(icon(name, 13.).text_color(rgb(self.color))),
            })
            .when(!self.label.is_empty(), |el| el.child(self.label.clone()))
    }
}

// Each eval cell owns a header and a range of the same Document's blocks. This
// keeps just one cancellable background syntax job per visible timeline row.
#[derive(Default)]
pub(super) struct Card {
    icon: &'static str,
    name: SharedString,
    subject: SharedString,
    folder: SharedString,
    mono: bool,
    chip: Chip,
    elapsed: Option<SharedString>,
    open: bool,
    more: bool,
    clipped: bool,
    input: Option<usize>,
    panel: Range<usize>,
    output: SharedString,
    patch: Option<patch::Patch>,
    progress: Option<usize>,
}

impl Card {
    fn new(row: &Row, cell: &Value, index: usize, total: usize, open: bool) -> Self {
        let msg = &row.msg;
        let category = msg.category();
        let mut language = field(cell, "language");
        if language.is_empty() {
            language = &msg.language;
        }
        let (icon, name) = match category {
            "shell" => ("square-terminal", "Shell"),
            "background" => ("terminal", "Background job"),
            "eval" => ("file-code", language_name(language)),
            "read" => ("book-open", "Read"),
            "write" => ("file-plus", "Write"),
            "edit" => ("file-pen", "Edit"),
            "todo" => ("clipboard-check", "Tasks"),
            "sub_agent" | "task" => ("bot", "Task"),
            _ => {
                let icon = match category {
                    "search" | "grep" | "find" | "glob" | "web_search" => "search",
                    "fetch" => "external-link",
                    "wait" => "clock",
                    "look" => "file-search",
                    _ => "wrench",
                };
                let name = [msg.display_name.as_str(), msg.tool.as_str(), "Tool"]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap();
                (icon, name)
            }
        };
        let options = row.tools.cells.get(index).copied().unwrap_or_default();
        let mut card = Self {
            icon,
            name: SharedString::new(name),
            open: if index == 0 { open } else { !options.collapsed },
            more: options.more,
            ..Default::default()
        };
        let title = first_line(&msg.title);
        let title = if title.eq_ignore_ascii_case(name) {
            ""
        } else {
            title
        };
        match category {
            "shell" => (card.subject, card.mono) = shell::summary(msg),
            "read" | "write" | "edit" => {
                card.mono = true;
                let path = if !title.is_empty() {
                    title
                } else if !msg.file.is_empty() {
                    &msg.file
                } else {
                    patch::file(&msg.detail)
                };
                if !path.contains("://")
                    && let Some((parent, file)) = path.rsplit_once(['/', '\\'])
                {
                    card.subject = SharedString::new(file);
                    card.folder = SharedString::new(parent);
                } else {
                    card.subject = SharedString::new(path);
                }
            }
            "eval" => {
                let subject = [
                    field(cell, "title"),
                    msg.intent.as_str(),
                    field(cell, "code"),
                    title,
                    &msg.detail,
                ]
                .into_iter()
                .map(first_line)
                .find(|s| !s.is_empty())
                .unwrap_or_default();
                card.subject = if total > 1 {
                    format!("[{}/{}] {subject}", index + 1, total).into()
                } else {
                    SharedString::new(subject)
                };
            }
            _ => {
                card.subject = if msg.intent.is_empty() {
                    SharedString::new(title)
                } else {
                    msg.intent.clone()
                }
            }
        }
        card
    }

    fn status(
        &mut self,
        msg: &Message,
        lookup: &Value,
        cell: &Value,
        notices: &shell::Notices<'_>,
    ) {
        let details = &lookup["toolCall"]["details"];
        let status = cell["status"].as_str().unwrap_or(&msg.status);
        let exit = if cell.is_null() {
            msg.exit_code
                .or_else(|| details["exitCode"].as_i64())
                .or(notices.exit)
        } else {
            cell["exitCode"].as_i64()
        };
        let failed = matches!(status, "error" | "failed")
            || exit.is_some_and(|v| v != 0)
            || (cell.is_null() && lookup["toolCall"]["isError"] == true);
        self.elapsed = cell["durationMs"]
            .as_f64()
            .or_else(|| details["wallTimeMs"].as_f64())
            .or(notices.elapsed)
            .map(|ms| duration(ms).into());
        self.chip = if msg.kind == "todo" {
            let done = msg.tasks.iter().filter(|(_, completed)| *completed).count();
            self.progress = Some(done);
            Chip::new("", GREEN(), format!("{done}/{}", msg.tasks.len()))
        } else if msg.running() {
            Chip::new("loader-circle", ACCENT(), "Running")
        } else if details["timedOut"] == true {
            Chip::new("clock", AMBER(), "Timed out")
        } else if matches!(status, "canceled" | "cancelled" | "aborted") {
            Chip::new("", AMBER(), "Canceled")
        } else if failed {
            let text = exit.map_or_else(|| "Failed".into(), |code| format!("Exit {code}"));
            Chip::new("x", RED(), text)
        } else if status == "warning" {
            Chip::new("circle-alert", AMBER(), "Warning")
        } else if msg.category() == "edit" && !patch_source(msg).is_empty() {
            let (add, del) = patch::counts(patch_source(msg));
            if add + del == 0 {
                Chip::new("check", GREEN(), "")
            } else {
                Chip::new("", GREEN(), format!("+{add} −{del}"))
            }
        } else if msg.category() == "write" {
            let lines = msg.detail.lines().count();
            Chip::new(
                "",
                GREEN(),
                format!("{lines} {}", if lines == 1 { "line" } else { "lines" }),
            )
        } else if msg.category() == "background" {
            Chip::new("check", GREEN(), "Completed")
        } else {
            Chip::new("check", GREEN(), "")
        };
    }

    // Bound bytes as well as rows: tool output may be a single huge data URI.
    // Even an explicit expansion has a ceiling; the clipboard keeps the original.
    fn clip<'a>(&mut self, text: &'a str, lines: usize, last: bool) -> &'a str {
        let text = text.trim_end_matches(['\n', '\r']);
        let shown = if last && !self.more {
            tail(text, lines)
        } else {
            let n = if self.more { EXPANDED_LINES } else { lines };
            let bytes = if self.more { EXPANDED_BYTES } else { 12 * 1024 };
            if last {
                let text = &text[text.ceil_char_boundary(text.len().saturating_sub(bytes))..];
                text.rmatch_indices('\n')
                    .nth(n - 1)
                    .map_or(text, |(i, _)| &text[i + 1..])
            } else {
                let text = &text[..text.floor_char_boundary(bytes)];
                text.match_indices('\n')
                    .nth(n - 1)
                    .map_or(text, |(i, _)| &text[..i])
            }
        };
        self.clipped |= shown.len() != text.len();
        shown
    }

    fn code(
        &mut self,
        doc: &mut Document,
        input: bool,
        source: &SharedString,
        text: &str,
        language: &str,
    ) {
        if text.is_empty() {
            return;
        }
        if input {
            self.input = Some(doc.blocks.len());
        }
        let text = if text.len() == source.len() && text.as_ptr() == source.as_ptr() {
            source.clone()
        } else {
            SharedString::new(text)
        };
        let text = clean_output(&text);
        doc.blocks.push(Block::Code {
            label: SharedString::default(),
            language: SharedString::new(language),
            body: RichText {
                text,
                ..Default::default()
            },
            source: source.clone(),
        });
    }

    fn build(&mut self, doc: &mut Document, msg: &Message, look: &Value, cell: &Value) {
        let category = msg.category();
        let notices = if matches!(category, "shell" | "background") {
            shell::notices(&msg.text)
        } else {
            shell::Notices::default()
        };
        self.status(msg, look, cell, &notices);
        if !self.open || category == "todo" {
            return;
        }
        let path = if !msg.file.is_empty() {
            msg.file.as_str()
        } else if !patch::file(&msg.detail).is_empty() {
            patch::file(&msg.detail)
        } else {
            &msg.title
        };
        let ext = extension(path);
        let mut language = msg.language.as_str();
        let mut output = msg.text.as_str();
        let presentation = &look["shell"]["presentation"];
        let shell_rows = array(presentation, "rows");
        if matches!(category, "shell" | "background") {
            language = "bash";
            output = notices.body;
        }
        if !cell.is_null() {
            language = cell["language"].as_str().unwrap_or(language);
            output = field(cell, "output");
            let code = field(cell, "code");
            let shown = self.clip(code, 20, true);
            self.code(doc, true, &SharedString::new(code), shown, language);
        } else if category == "shell" && !shell_rows.is_empty() {
            let (body, clipped) = shell::trace(
                shell_rows,
                presentation["running"] == true,
                if self.more { EXPANDED_LINES } else { 20 },
            );
            self.clipped |= clipped;
            self.input = Some(doc.blocks.len());
            doc.blocks.push(Block::Code {
                label: SharedString::default(),
                body,
                source: msg.detail.clone(),
                language: SharedString::default(),
            });
        } else if !matches!(category, "read" | "write" | "edit") && !msg.detail.is_empty() {
            let shown = self.clip(&msg.detail, 20, true);
            self.code(doc, true, &msg.detail, shown, language);
        }
        if category == "edit" {
            let source = patch_source(msg);
            if !source.is_empty() {
                let shown = self.clip(source, if msg.running() { 24 } else { 40 }, msg.running());
                self.patch = Some(patch::Patch::new(doc, shown, path, false));
                self.output = source.clone();
            }
            if msg.kind == "diff" {
                output = "";
            }
        }
        if category == "read" && patch::numbered_read(&msg.text) {
            let shown = self.clip(&msg.text, 20, msg.running());
            self.patch = Some(patch::Patch::new(doc, shown, path, true));
            self.output = msg.text.clone();
            output = "";
        }
        let start = doc.blocks.len();
        if category == "write" {
            let shown = self.clip(&msg.detail, 20, msg.running());
            self.code(doc, false, &msg.detail, shown, ext);
            self.output = msg.detail.clone();
        }
        if !output.is_empty() && (!cell.is_null() || output != msg.detail.as_str()) {
            let read = category == "read";
            let source = if cell.is_null() {
                msg.text.clone()
            } else {
                SharedString::new(output)
            };
            if self.output.is_empty() {
                self.output = source.clone();
            }
            if !array(cell, "views").is_empty() {
                self.eval_views(doc, cell, &source);
            } else {
                let find = category == "find";
                let shown = self.clip(
                    output,
                    if read || find { 20 } else { 10 },
                    !find && (!read || msg.running()),
                );
                self.code(doc, false, &source, shown, if read { ext } else { "" });
                if find && let Some(Block::Code { body, .. }) = doc.blocks.get_mut(start) {
                    body.spans = find_spans(&body.text);
                }
            }
        }
        self.panel = start..doc.blocks.len();
    }

    fn eval_views(&mut self, doc: &mut Document, cell: &Value, source: &SharedString) {
        let cleaned = clean_output(source);
        let mut rest = cleaned.trim_end_matches('\n');
        let mut segments = Vec::new();
        // Find views from the end so a table straddling the preview boundary
        // remains a grid rather than the last few lines of its text encoding.
        let mut budget = if self.more { EXPANDED_LINES } else { 10 };
        for entry in array(cell, "views").iter().rev() {
            let needle = field(entry, "text");
            let view = &entry["view"];
            if needle.is_empty() || !matches!(field(view, "kind"), "table" | "json" | "markdown") {
                continue;
            }
            let Some((before, after)) = rest.rsplit_once(needle) else {
                continue;
            };
            let after = after.trim_matches('\n');
            if !after.is_empty() {
                let text = self.clip(after, budget, true);
                segments.push((text, &Value::Null));
                budget = budget.saturating_sub(text.lines().count());
            }
            if budget == 0 {
                self.clipped = true;
                rest = "";
                break;
            }
            segments.push((needle, view));
            let weight = if view["kind"] == "table" {
                array(view, "rows").len() + 1
            } else {
                needle.lines().count().max(1)
            };
            budget = budget.saturating_sub(weight);
            rest = before.trim_end_matches('\n');
            if budget == 0 {
                self.clipped |= !rest.is_empty();
                rest = "";
                break;
            }
        }
        if !rest.is_empty() {
            segments.push((self.clip(rest, budget, true), &Value::Null));
        }
        for (text, view) in segments.into_iter().rev() {
            match field(view, "kind") {
                "table" => {
                    let columns = array(view, "columns");
                    let rows = array(view, "rows");
                    let limit = if self.more { 100 } else { 10 };
                    let count = columns.len().min(if self.more { 32 } else { 12 });
                    self.clipped |= columns.len() > count || rows.len() > limit;
                    let mut cell_text = |s: &str| {
                        let end = s.floor_char_boundary(if self.more { 1024 } else { 160 });
                        self.clipped |= end < s.len();
                        RichText {
                            text: SharedString::new(&s[..end]),
                            ..Default::default()
                        }
                    };
                    let mut table = vec![
                        columns
                            .iter()
                            .take(count)
                            .map(|v| cell_text(field(v, "head")))
                            .collect(),
                    ];
                    for row in rows.iter().take(limit) {
                        table.push(
                            (0..count)
                                .map(|i| cell_text(row[i].as_str().unwrap_or_default()))
                                .collect(),
                        );
                    }
                    doc.blocks.push(Block::Table(table));
                }
                "json" => {
                    let pretty: SharedString = serde_json::to_string_pretty(&view["value"])
                        .unwrap_or_else(|_| text.to_owned())
                        .into();
                    let shown = self.clip(&pretty, 24, false);
                    self.code(doc, false, &pretty, shown, "json");
                }
                "markdown" => {
                    let shown = self.clip(field(view, "text"), 24, false);
                    doc.blocks.extend(markdown(shown).blocks);
                }
                _ => self.code(doc, false, source, text, ""),
            }
        }
    }
}

fn patch_source(msg: &Message) -> &SharedString {
    if msg.kind == "diff" && !msg.text.is_empty() {
        &msg.text
    } else {
        &msg.detail
    }
}

fn toggle(
    chat: &mut Chat,
    key: &SharedString,
    index: usize,
    more: bool,
    open: bool,
    cx: &mut Context<Chat>,
) {
    let Some(row) = chat.timeline.rows.get_mut(key) else {
        return;
    };
    if index >= row.tools.cells.len() {
        row.tools.cells.resize(index + 1, Disclosure::default());
    }
    let cell = &mut row.tools.cells[index];
    if more {
        cell.more = !cell.more;
    } else if index == 0 {
        row.expanded = Some(!open);
        if open && row.look.as_ref().is_some_and(|v| v["error"].is_string()) {
            row.look = None;
        }
    } else {
        cell.collapsed = open;
    }
    row.document = None;
    let index = row.index;
    chat.timeline.invalidate(index);
    cx.notify();
}

fn inset() -> Div {
    div()
        .w_full()
        .min_w_0()
        .rounded(radius_px(8.))
        .overflow_hidden()
        .bg(rgb(FIELD()))
        .px(space_px(12.))
        .py(space_px(9.))
}

fn with_copy(content: Div, source: &SharedString) -> Div {
    if source.is_empty() {
        return content;
    }
    div()
        .w_full()
        .min_w_0()
        .relative()
        .pr(space_px(28.))
        .child(content.w_full().min_w_0())
        .child(
            div()
                .absolute()
                .top_0()
                .right_0()
                .child(Clipboard::new("copy").value(source.clone())),
        )
}

impl Card {
    fn render(
        &self,
        row: &Row,
        key: &SharedString,
        index: usize,
        doc: &Document,
        selection: super::Select,
        media: &mut Media,
        cx: &mut Context<Chat>,
    ) -> Div {
        let open = self.open;
        let toggle_key = key.clone();
        let msg = &row.msg;
        let color = if msg.running() {
            ACCENT()
        } else if self.chip.color == RED() {
            RED()
        } else {
            DIM()
        };
        let elapsed = if msg.running() {
            row.tools
                .started
                .map(|t| t.elapsed())
                .filter(|t| t.as_secs() >= 1)
                .map(|t| SharedString::new(duration(t.as_secs_f64() * 1000.)))
        } else {
            self.elapsed.clone()
        };
        let has_body = msg.tool != "background" || !msg.detail.is_empty() || !msg.text.is_empty();
        let header = div()
            .id("toggle")
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .gap(space_px(8.))
            .px(space_px(12.))
            .min_h(px(36.))
            .py(space_px(7.))
            .text_size(text_px(13.))
            .line_height(text_px(20.))
            .text_color(rgb(MUTED()))
            .child(icon(self.icon, 15.).flex_none().text_color(rgb(color)))
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(INK()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(space_px(8.))
                    .overflow_hidden()
                    .when(self.mono, |el| {
                        el.font_family(mono()).text_size(text_px(12.))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .max_w_full()
                            .when(msg.tool == "find", |el| el.flex_1().text_color(rgb(INK())))
                            .when(msg.tool != "find", |el| el.truncate())
                            .when(!self.folder.is_empty(), |el| {
                                el.flex_none().text_color(rgb(INK()))
                            })
                            .child(self.subject.clone()),
                    )
                    .when(!self.folder.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(DIM()))
                                .child(self.folder.clone()),
                        )
                    }),
            )
            .when_some(elapsed, |el, time| {
                el.child(
                    div()
                        .flex_none()
                        .min_w(px(40.))
                        .flex()
                        .justify_end()
                        .font_family(mono())
                        .text_size(text_px(12.))
                        .text_color(rgb(DIM()))
                        .child(time),
                )
            })
            .child(self.chip.render())
            .when(has_body, |el| {
                el.cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER())))
                    .child(
                        icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            14.,
                        )
                        .flex_none()
                        .text_color(rgb(DIM())),
                    )
                    .on_click(cx.listener(move |chat, _, _, cx| {
                        toggle(chat, &toggle_key, index, false, open, cx)
                    }))
            });
        // A raised card with a hairline edge; its body sits below a divider.
        let frame = div()
            .w_full()
            .min_w_0()
            .my(space_px(4.))
            .rounded(radius_px(10.))
            .overflow_hidden()
            .border_1()
            .border_color(rgb(LINE()))
            .bg(rgb(PANEL()))
            .flex()
            .flex_col()
            .child(div().id(("cell", index)).child(header));
        if !open || !has_body {
            return frame;
        }
        let mut body = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(space_px(8.))
            .px(space_px(12.))
            .pt(space_px(10.))
            .pb(space_px(12.))
            .border_t_1()
            .border_color(rgb(LINE()))
            .text_size(text_px(12.))
            .line_height(text_px(18.))
            .text_color(rgb(INK()));
        if let Some(done) = self.progress {
            let total = msg.tasks.len();
            let limit = if self.more { EXPANDED_LINES } else { 20 };
            body = body
                .child(
                    div()
                        .h(px(4.))
                        .w_full()
                        .rounded_full()
                        .bg(rgb(FIELD()))
                        .child(
                            div()
                                .h_full()
                                .w(relative(done as f32 / total.max(1) as f32))
                                .bg(rgb(ACCENT()))
                                .rounded_full(),
                        ),
                )
                .children(msg.tasks.iter().take(limit).map(|(text, completed)| {
                    let glyph = if *completed {
                        icon("circle-check", 15.).text_color(rgb(GREEN()))
                    } else {
                        icon("circle", 15.).text_color(rgb(DIM()))
                    };
                    let mut label = StyledText::new(text.clone());
                    if *completed {
                        label = label.with_highlights([(
                            0..text.len(),
                            HighlightStyle {
                                strikethrough: Some(StrikethroughStyle {
                                    thickness: px(1.),
                                    color: None,
                                }),
                                ..foreground(MUTED())
                            },
                        )]);
                    }
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .gap(space_px(8.))
                        .child(glyph.mt(space_px(2.)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(text_px(13.))
                                .line_height(text_px(19.))
                                .child(label),
                        )
                }));
        } else {
            body = body.font_family(mono());
            if let Some(i) = self.input
                && let Block::Code {
                    body: code, source, ..
                } = &doc.blocks[i]
            {
                body = body.child(div().id(("command", index)).child(with_copy(
                    div().child(code.render((i, 0), selection, cx)),
                    source,
                )));
            }
            if let Some(patch) = &self.patch {
                body = body.child(
                    div()
                        .id(("patch", index))
                        .child(inset().child(with_copy(patch.render(doc), &self.output))),
                );
            }
            if !self.panel.is_empty() {
                let muted = !matches!(msg.category(), "read" | "write");
                let output =
                    div()
                        .flex()
                        .flex_col()
                        .gap(space_px(4.))
                        .children(self.panel.clone().map(|i| {
                            match &doc.blocks[i] {
                                Block::Code { body, language, .. } => div()
                                    .min_w_0()
                                    .w_full()
                                    .when(language.is_empty() && muted, |el| {
                                        el.text_color(rgb(if self.chip.color == RED() {
                                            RED()
                                        } else {
                                            MUTED()
                                        }))
                                    })
                                    .child(
                                        if i == 0
                                            && let Some(write) = &row.tools.write
                                        {
                                            write.shown.render((i, 0), selection, cx)
                                        } else {
                                            body.render((i, 0), selection, cx)
                                        },
                                    )
                                    .into_any_element(),
                                block => block.render(i, selection, media, cx),
                            }
                        }));
                let output = if self.patch.is_some() {
                    output
                } else {
                    with_copy(output, &self.output)
                };
                body = body.child(div().id(("output", index)).child(inset().child(output)));
            }
            if self.input.is_none() && self.panel.is_empty() && self.patch.is_none() {
                body = body.child(div().text_color(rgb(MUTED())).child(if msg.running() {
                    "Waiting for output…"
                } else {
                    "No output"
                }));
            }
        }
        if self.clipped || self.more {
            let key = key.clone();
            let label = match (self.more, self.clipped) {
                (true, true) => "Preview limit reached · Copy for full text · Show less",
                (true, false) => "Show less",
                _ => "… Show more",
            };
            body =
                body.child(
                    div()
                        .id(("more", index))
                        .cursor_pointer()
                        .text_color(rgb(ACCENT()))
                        .hover(|s| s.text_color(rgb(INK())))
                        .child(label)
                        .on_click(cx.listener(move |chat, _, _, cx| {
                            toggle(chat, &key, index, true, open, cx)
                        })),
                );
        }
        frame.child(body)
    }
}

pub(super) fn render(
    row: &mut Row,
    key: &SharedString,
    media: &mut Media,
    look_allowed: bool,
    awaiting_permission: bool,
    selection: super::Select,
    cx: &mut Context<Chat>,
) -> Div {
    let msg = &row.msg;
    let running = msg.running();
    let open = row.open() && (row.expanded.is_some() || !running || !awaiting_permission);
    if running {
        row.tools.started.get_or_insert_with(Instant::now);
        // Redraw every 0.1s so the running timer shows tenths of a second.
        row.tools.tick = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    } else {
        row.tools.tick = None;
    }
    let lookup = match msg.tool.as_str() {
        "bash" => !running || (open && !msg.detail.is_empty()),
        "eval" => !running,
        _ => false,
    };
    if look_allowed && lookup && !msg.call_id.is_empty() && row.look.is_none() {
        let mut command =
            json!({"type":"plugin.look", "id":media.id, "callId":msg.call_id, "running":running});
        if msg.tool == "bash" {
            command["command"] = json!(msg.detail);
        }
        media.sender.send(command);
        row.look = Some(Value::Null);
    }
    if row
        .document
        .as_ref()
        .and_then(|doc| doc.cards.first())
        .is_none_or(|card| card.open != open)
    {
        let look = row.look.as_ref().unwrap_or(&Value::Null);
        let cells = array(&look["toolCall"]["details"], "cells");
        let mut doc = Document::default();
        for i in 0..cells.len().max(1) {
            let cell = cells.get(i).unwrap_or(&Value::Null);
            let mut card = Card::new(row, cell, i, cells.len(), open);
            card.build(&mut doc, msg, look, cell);
            if msg.kind == "todo" {
                card.clipped = msg.tasks.len() > if card.more { EXPANDED_LINES } else { 20 };
            }
            doc.cards.push(card);
        }
        if msg.category() != "write" {
            doc.highlight(key.clone(), cx);
        }
        row.document = Some(doc);
    }
    let doc = row.document.as_ref().unwrap();
    // At most one job per write. A repaint after completion picks up the
    // newest chunk, skipping intermediate updates if the stream is faster.
    if msg.category() == "write"
        && let Some(Block::Code { body, language, .. }) = doc.blocks.first()
        && !language.is_empty()
    {
        row.tools
            .write
            .get_or_insert_with(Default::default)
            .update(key, &body.text, language, cx);
    } else {
        row.tools.write = None;
    }
    div().w_full().min_w_0().flex().flex_col().children(
        doc.cards
            .iter()
            .enumerate()
            .map(|(i, card)| card.render(row, key, i, doc, selection, media, cx)),
    )
}
