mod paint;
mod search;
use crate::bridge::Sender;
use alacritty_terminal::{
    Term,
    event::VoidListener,
    grid::{Dimensions, Scroll},
    index::{Column, Direction, Line, Point as CellPos, Side},
    selection::{Selection, SelectionType},
    term::{
        Config, TermMode,
        search::{Match, RegexIter, RegexSearch},
        test::TermSize,
        viewport_to_point,
    },
    vte::ansi::Processor,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::ExternalPaths;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, FocusHandle, Font, FontFeatures,
    KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollWheelEvent, Window, canvas, div, font, prelude::*, rgb,
};
use gpui_component::menu::{ContextMenuExt, PopupMenuItem};
use search::Search;
use serde_json::{Value, json};

use crate::style::{self, ACCENT, BG, FG, px, radius_px, space_px, text_px};
type Pos = (u16, u16);

// The host already answers PTY queries. Never forward replies from replayed output.
fn new_term(rows: u16, cols: u16) -> Term<VoidListener> {
    Term::new(
        Config {
            scrolling_history: 20000,
            kitty_keyboard: true,
            ..Default::default()
        },
        &TermSize::new(cols as usize, rows as usize),
        VoidListener,
    )
}
pub struct Terminal {
    id: String,
    cwd: String,
    sender: Sender,
    focus: FocusHandle,
    font: Font,
    term: Term<VoidListener>,
    parser: Processor,
    search: Search,
    hovered: Option<Match>,
    links: RegexSearch,
    /// Set by Ctrl+plus/minus; otherwise design.json's terminal size.
    font_size: Option<f32>,
    cell: Pixels,
    line: Pixels,
    bytes: Vec<u8>,
    bounds: Bounds<Pixels>,
    viewport: Option<Pos>,
    pressed: Option<Pos>,
    wheel: f32,
    message: Option<String>,
    retry: bool,
    restoring: bool,
    reload_offset: usize,
}

impl Terminal {
    pub fn new(
        id: String,
        cwd: String,
        sender: Sender,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let mut mono = font(style::mono());
        mono.features = FontFeatures::disable_ligatures();
        Self {
            id,
            cwd,
            sender,
            focus,
            font: mono,
            term: new_term(24, 80),
            parser: Processor::new(),
            search: Search::new(window, cx),
            hovered: None,
            links: RegexSearch::new(r#"https?://[^\s<>"'`]+"#).unwrap(),
            font_size: None,
            cell: px(10.),
            line: px(20.),
            bytes: Vec::new(),
            bounds: Bounds::default(),
            viewport: None,
            pressed: None,
            wheel: 0.,
            message: Some("Opening terminal…".into()),
            retry: false,
            restoring: false,
            reload_offset: 0,
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn reload_scroll(&self) -> Option<usize> {
        (!self.restoring && !self.search.open)
            .then(|| self.term.grid().display_offset().max(self.reload_offset))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn restore_scroll(&mut self, offset: usize) {
        self.reload_offset = offset;
    }

    pub fn focus(&self, window: &mut Window, _: &mut Context<Self>) {
        self.focus.focus(window);
    }

    pub fn event(&mut self, event: &Value, cx: &mut Context<Self>) {
        match event["type"].as_str() {
            Some("terminal.reset") => {
                // Decode replay at the size at which the host took it, even if
                // the pane was resized while disconnected.
                let (rows, cols) = (self.term.screen_lines() as u16, self.term.columns() as u16);
                let dim = |name: &str, default: u16| {
                    event[name]
                        .as_u64()
                        .map_or(default, |n| n.clamp(1, 1024) as u16)
                };
                self.parser = Processor::new();
                self.term = new_term(dim("rows", rows), dim("cols", cols));
                self.hovered = None;
                self.pressed = None;
                self.restoring = true;
                return;
            }
            Some("terminal.data") => {
                self.bytes.clear();
                if let Some(data) = event["data"].as_str() {
                    if STANDARD.decode_vec(data, &mut self.bytes).is_err() {
                        self.message = Some("Invalid terminal output".into());
                    } else {
                        self.parser.advance(&mut self.term, &self.bytes);
                        self.hovered = None;
                        if self.restoring {
                            return;
                        }
                    }
                }
            }
            Some("terminal.state") => {
                let status = event["status"].as_str();
                self.retry = matches!(status, Some("error" | "exited"));
                self.message = event["message"].as_str().map(|text| {
                    if self.retry {
                        format!("{text}  ·  Enter to reopen")
                    } else {
                        text.to_owned()
                    }
                });
                if status == Some("ready") {
                    self.restoring = false;
                    if let Some(viewport) = self.viewport {
                        self.resize(viewport, cx);
                    }
                    if self.reload_offset > 0 {
                        self.term.scroll_display(Scroll::Delta(std::mem::take(
                            &mut self.reload_offset,
                        ) as i32));
                    }
                }
            }
            _ => return,
        }
        self.refresh_search(cx);
        cx.notify();
    }

    fn resize(&mut self, (rows, cols): Pos, cx: &mut Context<Self>) {
        self.term
            .resize(TermSize::new(cols as usize, rows as usize));
        self.hovered = None;
        self.pressed = None;
        self.refresh_search(cx);
    }
    fn layout(&mut self, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.bounds = bounds;
        if bounds.size.width < self.cell || bounds.size.height < self.line {
            return;
        }
        let rows = (bounds.size.height / self.line).clamp(2., 1024.) as u16;
        let cols = (bounds.size.width / self.cell).clamp(2., 1024.) as u16;
        let next = (rows, cols);
        if self.viewport == Some(next) {
            return;
        }
        if !self.restoring {
            self.resize(next, cx);
        }
        let opening = self.viewport.replace(next).is_none();
        let mut command = json!({"id":self.id, "rows":rows, "cols":cols, "type":"terminal.resize"});
        if opening {
            command["type"] = json!("terminal.open");
            command["cwd"] = json!(self.cwd);
        }
        self.sender.send(command);
    }

    fn input(&mut self, data: &str, cx: &mut Context<Self>) {
        if self.retry || data.is_empty() {
            return;
        }
        if self.term.selection.take().is_some() || self.term.grid().display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
            self.hovered = None;
            cx.notify();
        }
        self.sender
            .send(json!({"type":"terminal.input", "id":self.id, "data":data}));
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        self.paste_text(&text, cx);
    }
    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        // An embedded ESC must not be able to end a bracketed paste early.
        let text = text
            .replace('\x1b', "")
            .replace("\r\n", "\r")
            .replace('\n', "\r");
        if self.mode(TermMode::BRACKETED_PASTE) {
            self.input(&format!("\x1b[200~{text}\x1b[201~"), cx);
        } else {
            self.input(&text, cx);
        }
    }

    fn mode(&self, mode: TermMode) -> bool {
        self.term.mode().intersects(mode)
    }
    fn copy(&self, cx: &mut Context<Self>) {
        let text = self
            .term
            .selection_to_string()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                let start = Line(-(self.term.grid().display_offset() as i32));
                self.term.bounds_to_string(
                    CellPos::new(start, Column(0)),
                    CellPos::new(
                        Line(start.0 + self.term.screen_lines() as i32 - 1),
                        self.term.last_column(),
                    ),
                )
            });
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }
    fn font_size(&self) -> f32 {
        self.font_size.unwrap_or_else(style::terminal_font_size)
    }
    fn zoom(&mut self, delta: i32, cx: &mut Context<Self>) {
        self.font_size = (delta != 0).then(|| (self.font_size() + delta as f32).clamp(10., 32.));
        cx.notify();
    }
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let m = key.modifiers;
        let name = key.key.as_str();
        if (m.control && (name == "\\" || (m.shift && matches!(name, "a" | "t"))))
            || (m.alt && name == "w")
        {
            return; // Workspace shortcuts.
        }
        let clipboard = m.platform || (m.control && m.shift);
        match name {
            "f" if clipboard => self.open_search(window, cx),
            "=" | "+" | "add" if m.control => self.zoom(1, cx),
            "-" | "subtract" if m.control => self.zoom(-1, cx),
            "0" if m.control => self.zoom(0, cx),
            "c" if clipboard => self.copy(cx),
            "v" if clipboard => self.paste(cx),
            "insert" if m.shift => self.paste(cx),
            "insert" if m.control => self.copy(cx),
            "enter" if self.retry => self
                .sender
                .send(json!({"type":"terminal.retry", "id":self.id})),
            "pageup" | "pagedown" | "home" | "end"
                if m.shift && !self.mode(TermMode::ALT_SCREEN) =>
            {
                self.scroll(
                    match name {
                        "pageup" => Scroll::PageUp,
                        "pagedown" => Scroll::PageDown,
                        "home" => Scroll::Top,
                        _ => Scroll::Bottom,
                    },
                    cx,
                )
            }
            _ if m.platform => return,
            _ => {
                let Some(data) = encode_key(
                    key,
                    self.mode(TermMode::APP_CURSOR),
                    self.mode(TermMode::KITTY_KEYBOARD_PROTOCOL),
                ) else {
                    return;
                };
                self.input(&data, cx);
            }
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    fn scroll(&mut self, scroll: Scroll, cx: &mut Context<Self>) {
        self.hovered = None;
        self.term.scroll_display(scroll);
        cx.notify();
    }
    fn wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.wheel += event.delta.pixel_delta(self.line).y / self.line;
        let lines = self.wheel.trunc() as i32;
        self.wheel = self.wheel.fract();
        if lines == 0 {
            return;
        }
        if event.control {
            self.zoom(lines.signum(), cx);
            return;
        }
        let count = lines.unsigned_abs().min(64) as usize;
        if !event.shift && self.mode(TermMode::MOUSE_MODE) {
            let pos = self.position(event.position);
            let code = if lines > 0 { 64 } else { 65 };
            self.input(
                &mouse_code(*self.term.mode(), pos, code, false).repeat(count),
                cx,
            );
        } else if self.mode(TermMode::ALT_SCREEN) {
            let prefix = if self.mode(TermMode::APP_CURSOR) {
                "\x1bO"
            } else {
                "\x1b["
            };
            let key = if lines > 0 { 'A' } else { 'B' };
            self.input(&format!("{prefix}{key}").repeat(count), cx);
        } else {
            self.scroll(Scroll::Delta(lines), cx);
        }
    }

    fn position(&self, p: Point<Pixels>) -> Pos {
        let row = ((p.y - self.bounds.top()) / self.line) as usize;
        let col = ((p.x - self.bounds.left()) / self.cell) as usize;
        (
            row.min(self.term.screen_lines() - 1) as u16,
            col.min(self.term.columns() - 1) as u16,
        )
    }
    fn location(&self, p: Point<Pixels>) -> (CellPos, Side) {
        let (row, col) = self.position(p);
        let right = (p.x - self.bounds.left()) / self.cell >= col as f32 + 0.5;
        (
            viewport_to_point(
                self.term.grid().display_offset(),
                CellPos::new(row as usize, Column(col as usize)),
            ),
            if right { Side::Right } else { Side::Left },
        )
    }
    fn link(&mut self, p: Point<Pixels>) -> Option<(Match, String)> {
        let (at, _) = self.location(p);
        let (range, url) = if let Some(link) = self.term.grid()[at].hyperlink() {
            let mut start = at;
            let mut end = at;
            while start.column.0 > 0
                && self.term.grid()[CellPos::new(at.line, Column(start.column.0 - 1))]
                    .hyperlink()
                    .as_ref()
                    == Some(&link)
            {
                start.column.0 -= 1;
            }
            while end.column < self.term.last_column()
                && self.term.grid()[CellPos::new(at.line, Column(end.column.0 + 1))]
                    .hyperlink()
                    .as_ref()
                    == Some(&link)
            {
                end.column.0 += 1;
            }
            (start..=end, link.uri().to_owned())
        } else {
            let start = self.term.line_search_left(at);
            let end = self.term.line_search_right(at);
            let range = RegexIter::new(start, end, Direction::Right, &self.term, &mut self.links)
                .find(|m| m.contains(&at))?;
            let mut url = self.term.bounds_to_string(*range.start(), *range.end());
            url.truncate(url.trim_end_matches(['.', ',', ';', ':', '!', ']']).len());
            if url.ends_with(')') && url.matches(')').count() > url.matches('(').count() {
                url.pop();
            }
            (range, url)
        };
        let parsed = url::Url::parse(&url).ok()?;
        matches!(parsed.scheme(), "https" | "http").then(|| (range, parsed.into()))
    }
    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        if event.modifiers.control
            && let Some((_, url)) = self.link(event.position)
        {
            cx.open_url(&url);
            return;
        }
        if !event.modifiers.shift && self.mode(TermMode::MOUSE_MODE) {
            let pos = self.position(event.position);
            self.pressed = Some(pos);
            self.input(&mouse_code(*self.term.mode(), pos, 0, false), cx);
            return;
        }
        let (at, side) = self.location(event.position);
        let ty = match event.click_count {
            3.. => SelectionType::Lines,
            2 => SelectionType::Semantic,
            _ if event.modifiers.alt => SelectionType::Block,
            _ => SelectionType::Simple,
        };
        self.term.selection = Some(Selection::new(ty, at, side));
        cx.notify();
    }
    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let hovered = if event.modifiers.control && !event.dragging() {
            self.link(event.position).map(|(range, _)| range)
        } else {
            None
        };
        if self.hovered != hovered {
            self.hovered = hovered;
            cx.notify();
        }
        if !event.dragging() {
            return;
        }
        if let Some(previous) = self.pressed {
            let pos = self.position(event.position);
            if pos != previous && self.mode(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
                self.pressed = Some(pos);
                self.input(&mouse_code(*self.term.mode(), pos, 32, false), cx);
            }
        } else {
            let (at, side) = self.location(event.position);
            if let Some(selection) = &mut self.term.selection {
                selection.update(at, side);
                cx.notify();
            }
        }
    }
    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.pressed.take().is_some() && self.mode(TermMode::MOUSE_MODE) {
            self.input(
                &mouse_code(*self.term.mode(), self.position(event.position), 0, true),
                cx,
            );
        }
    }
    fn select_all(&mut self, cx: &mut Context<Self>) {
        let mut sel = Selection::new(
            SelectionType::Simple,
            CellPos::new(self.term.topmost_line(), Column(0)),
            Side::Left,
        );
        sel.update(
            CellPos::new(self.term.bottommost_line(), self.term.last_column()),
            Side::Right,
        );
        self.term.selection = Some(sel);
        cx.notify();
    }
}

impl Render for Terminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.metrics(window);
        let menu_entity = cx.weak_entity();
        let terminal = cx.entity();
        let scrolled = self.term.grid().display_offset();
        let label = self.message.clone().or_else(|| {
            (scrolled > 0).then(|| format!("{scrolled} lines up  ·  Shift+End to return"))
        });
        let grid = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BG()))
            .p(space_px(10.))
            .key_context("Terminal")
            .track_focus(&self.focus)
            .cursor(if self.hovered.is_some() {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .on_key_down(cx.listener(Self::key_down))
            .on_scroll_wheel(cx.listener(Self::wheel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, window, cx| {
                    let p = window.mouse_position();
                    let hovered = if event.modifiers.control && this.bounds.contains(&p) {
                        this.link(p).map(|(range, _)| range)
                    } else {
                        None
                    };
                    if this.hovered != hovered {
                        this.hovered = hovered;
                        cx.notify();
                    }
                },
            ))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_drop(cx.listener(|this, files: &ExternalPaths, w, cx| {
                let paths = files
                    .paths()
                    .iter()
                    .map(|path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''")))
                    .collect::<Vec<_>>()
                    .join(" ");
                this.focus.focus(w);
                this.paste_text(&paths, cx);
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        terminal.update(cx, |terminal, cx| terminal.layout(bounds, cx));
                        terminal
                    },
                    |_, terminal, window, cx| {
                        terminal.update(cx, |terminal, cx| terminal.paint(window, cx));
                    },
                )
                .size_full(),
            )
            .when_some(label, |panel, label| {
                panel.child(
                    div()
                        .absolute()
                        .bottom(px(10.))
                        .right(px(12.))
                        .bg(rgb(style::PANEL()))
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(style::LINE()))
                        .px(space_px(10.))
                        .py(space_px(5.))
                        .text_size(text_px(13.))
                        .text_color(rgb(if self.retry { 0xffb27c } else { FG() }))
                        .child(label),
                )
            })
            .context_menu(move |menu, _, cx| {
                let Some(entity) = menu_entity.upgrade() else {
                    return menu;
                };
                let selected = entity
                    .read(cx)
                    .term
                    .selection
                    .as_ref()
                    .is_some_and(|s| !s.is_empty());
                let command =
                    |label: &'static str,
                     action: fn(&mut Self, &mut Window, &mut Context<Self>)| {
                        let entity = entity.clone();
                        PopupMenuItem::new(label).on_click(move |_, w, cx| {
                            entity.update(cx, |this, cx| {
                                this.focus.focus(w);
                                action(this, w, cx)
                            })
                        })
                    };
                menu.item(command(
                    if selected { "Copy" } else { "Copy screen" },
                    |this, _, cx| this.copy(cx),
                ))
                .item(command("Paste", |this, _, cx| this.paste(cx)))
                .item(command("Select all", |this, _, cx| this.select_all(cx)))
                .separator()
                .item(command("Find    Ctrl+Shift+F", Self::open_search))
                .item(command("Clear scrollback", |this, _, cx| {
                    this.scroll(Scroll::Bottom, cx);
                    this.term.selection = None;
                    this.term.grid_mut().clear_history();
                    this.refresh_search(cx);
                }))
                .separator()
                .item(command("Larger text", |this, _, cx| this.zoom(1, cx)))
                .item(command("Smaller text", |this, _, cx| this.zoom(-1, cx)))
                .item(command("Reset text size", |this, _, cx| this.zoom(0, cx)))
            });
        div()
            .relative()
            .size_full()
            .child(grid)
            .when(self.search.open, |el| el.child(self.search_bar(cx)))
    }
}
fn mouse_code(mode: TermMode, (row, col): Pos, button: u8, up: bool) -> String {
    match mode {
        m if m.contains(TermMode::SGR_MOUSE) => format!(
            "\x1b[<{button};{};{}{}",
            col + 1,
            row + 1,
            if up { 'm' } else { 'M' }
        ),
        encoding => {
            let max = if encoding.contains(TermMode::UTF8_MOUSE) {
                2014
            } else {
                94
            };
            let coord = |n: u16| char::from_u32(33 + n.min(max) as u32).unwrap();
            format!(
                "\x1b[M{}{}{}",
                char::from(32 + if up { 3 } else { button }),
                coord(col),
                coord(row)
            )
        }
    }
}

fn encode_key(key: &Keystroke, application_cursor: bool, extended: bool) -> Option<String> {
    let m = key.modifiers;
    let mods = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let name = key.key.as_str();
    let cursor = match name {
        "up" => 'A',
        "down" => 'B',
        "right" => 'C',
        "left" => 'D',
        "home" => 'H',
        "end" => 'F',
        "f1" => 'P',
        "f2" => 'Q',
        "f3" => 'R',
        "f4" => 'S',
        _ => '\0',
    };
    if cursor != '\0' {
        return Some(if mods > 1 {
            format!("\x1b[1;{mods}{cursor}")
        } else if application_cursor || name.starts_with('f') {
            format!("\x1bO{cursor}")
        } else {
            format!("\x1b[{cursor}")
        });
    }
    let number = match name {
        "insert" => 2,
        "delete" => 3,
        "pageup" => 5,
        "pagedown" => 6,
        "f5" => 15,
        "f6" => 17,
        "f7" => 18,
        "f8" => 19,
        "f9" => 20,
        "f10" => 21,
        "f11" => 23,
        "f12" => 24,
        _ => 0,
    };
    if number != 0 {
        return Some(if mods > 1 {
            format!("\x1b[{number};{mods}~")
        } else {
            format!("\x1b[{number}~")
        });
    }
    let mut data = match name {
        "enter" if extended && mods > 1 => return Some(format!("\x1b[13;{mods}u")),
        "enter" => "\r".to_owned(),
        "backspace" => "\x7f".to_owned(),
        "escape" => "\x1b".to_owned(),
        "tab" if m.shift => "\x1b[Z".to_owned(),
        "tab" => "\t".to_owned(),
        _ if m.control => {
            let code = match name {
                "space" | "@" | "2" => 0,
                "[" | "3" => 27,
                "\\" | "4" => 28,
                "]" | "5" => 29,
                "^" | "6" => 30,
                "_" | "-" | "7" => 31,
                "?" | "8" => 127,
                _ if name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic() => {
                    name.as_bytes()[0] & 31
                }
                _ => return None,
            };
            char::from(code).to_string()
        }
        "space" => " ".to_owned(),
        _ => key.key_char.clone()?,
    };
    if m.alt {
        data.insert(0, '\x1b');
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shrink_and_expand_preserve_unicode_prompt_and_history() {
        let mut term = new_term(4, 40);
        let mut parser: Processor = Processor::new();
        parser.advance(
            &mut term,
            "one\r\ntwo\r\nthree\r\n$ \x1b[32m界面\x1b[0m echo ok".as_bytes(),
        );
        term.resize(TermSize::new(8, 2));
        term.resize(TermSize::new(40, 4));
        let contents = term.bounds_to_string(
            CellPos::new(term.topmost_line(), Column(0)),
            CellPos::new(term.bottommost_line(), term.last_column()),
        );
        assert_eq!(contents.trim_end(), "one\ntwo\nthree\n$ 界面 echo ok");
    }
    #[test]
    fn full_screen_mouse_and_keyboard_modes_restore_on_exit() {
        let mut term = new_term(24, 80);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, b"\x1b[?1049h\x1b[>1u\x1b[?1006h\x1b[?1002h");
        assert!(term.mode().contains(
            TermMode::ALT_SCREEN | TermMode::DISAMBIGUATE_ESC_CODES | TermMode::MOUSE_DRAG
        ));
        assert_eq!(
            mouse_code(*term.mode(), (9, 140), 0, true),
            "\x1b[<0;141;10m"
        );
        parser.advance(&mut term, b"\x1b[?1002l\x1b[?1006l\x1b[<u\x1b[?1049l");
        assert!(!term.mode().intersects(
            TermMode::ALT_SCREEN | TermMode::KITTY_KEYBOARD_PROTOCOL | TermMode::MOUSE_MODE
        ));
    }
}
