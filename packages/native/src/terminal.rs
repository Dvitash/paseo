use crate::bridge::Sender;
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, FocusHandle, Font, FontFeatures, Hsla,
    KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, ScrollWheelEvent, TextRun, UnderlineStyle, Window, canvas, div, fill, font, point,
    prelude::*, rgb, size,
};
use serde_json::{Value, json};
use vt100::{Color, MouseProtocolEncoding, MouseProtocolMode, Parser, Screen};

use crate::style::{self, ACCENT, BG, FG, px};
const CELL: f32 = 8.5;
const LINE: f32 = 19.;
const HISTORY: usize = 8000;
type Pos = (u16, u16);

// The daemon answers terminal capability queries. Track the application's
// keyboard mode locally so modified Enter reaches editors as a distinct key.
#[derive(Default)]
struct Keyboard {
    flags: u16,
    stack: Vec<u16>,
}

impl vt100::Callbacks for Keyboard {
    fn unhandled_csi(
        &mut self,
        _: &mut Screen,
        prefix: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        if c != 'u' {
            return;
        }
        let n = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        match prefix {
            Some(b'>') => {
                if self.stack.len() < 32 {
                    self.stack.push(self.flags);
                }
                self.flags = n;
            }
            Some(b'<') => {
                for _ in 0..n.max(1) {
                    self.flags = self.stack.pop().unwrap_or(0);
                    if self.stack.is_empty() {
                        break;
                    }
                }
            }
            Some(b'=') => self.flags = n,
            _ => {}
        }
    }
}

pub struct Terminal {
    id: String,
    cwd: String,
    sender: Sender,
    focus: FocusHandle,
    font: Font,
    parser: Parser<Keyboard>,
    bytes: Vec<u8>,
    bounds: Bounds<Pixels>,
    viewport: Option<Pos>,
    selection: Option<(Pos, Pos)>,
    pressed: Option<Pos>,
    wheel: f32,
    message: Option<String>,
    retry: bool,
    restoring: bool,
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
        let mut mono = font("DejaVu Sans Mono");
        mono.features = FontFeatures::disable_ligatures();
        Self {
            id,
            cwd,
            sender,
            focus,
            font: mono,
            parser: Parser::new_with_callbacks(24, 80, HISTORY, Keyboard::default()),
            bytes: Vec::new(),
            bounds: Bounds::default(),
            viewport: None,
            selection: None,
            pressed: None,
            wheel: 0.,
            message: Some("Opening terminal…".into()),
            retry: false,
            restoring: false,
        }
    }

    pub fn focus(&self, window: &mut Window, _: &mut Context<Self>) {
        self.focus.focus(window);
    }

    pub fn event(&mut self, event: &Value, cx: &mut Context<Self>) {
        match event["type"].as_str() {
            Some("terminal.reset") => {
                // Decode replay at the size at which the host took it, even if
                // the pane was resized while disconnected.
                let (rows, cols) = self.parser.screen().size();
                let dim = |name: &str, default: u16| {
                    event[name]
                        .as_u64()
                        .map_or(default, |n| n.clamp(1, 1024) as u16)
                };
                self.parser = Parser::new_with_callbacks(
                    dim("rows", rows),
                    dim("cols", cols),
                    HISTORY,
                    Keyboard::default(),
                );
                self.selection = None;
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
                        self.parser.process(&self.bytes);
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
                        self.resize(viewport);
                    }
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn resize(&mut self, (rows, cols): Pos) {
        let screen = self.parser.screen();
        if screen.size() == (rows, cols) {
            return;
        }
        // vt100 drops bottom rows when shrinking. Scroll a low prompt into
        // view first so opening a split cannot erase the active command line.
        let hidden = (screen.cursor_position().0 + 1).saturating_sub(rows);
        if hidden > 0 && !screen.alternate_screen() {
            self.parser
                .process(format!("\x1b[{hidden}S\x1b[{hidden}A").as_bytes());
        }
        self.parser.screen_mut().set_size(rows, cols);
        self.selection = None;
        self.pressed = None;
    }

    fn layout(&mut self, bounds: Bounds<Pixels>) {
        self.bounds = bounds;
        if bounds.size.width < px(CELL) || bounds.size.height < px(LINE) {
            return;
        }
        let rows = (bounds.size.height / px(LINE)).clamp(2., 1024.) as u16;
        let cols = (bounds.size.width / px(CELL)).clamp(2., 1024.) as u16;
        let next = (rows, cols);
        if self.viewport == Some(next) {
            return;
        }
        if !self.restoring {
            self.resize(next);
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
        if self.selection.take().is_some() || self.parser.screen().scrollback() != 0 {
            self.parser.screen_mut().set_scrollback(0);
            cx.notify();
        }
        self.sender
            .send(json!({"type":"terminal.input", "id":self.id, "data":data}));
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        // An embedded ESC must not be able to end a bracketed paste early.
        let text = text
            .replace('\x1b', "")
            .replace("\r\n", "\r")
            .replace('\n', "\r");
        if self.parser.screen().bracketed_paste() {
            self.input(&format!("\x1b[200~{text}\x1b[201~"), cx);
        } else {
            self.input(&text, cx);
        }
    }

    fn selected(&self) -> Option<(Pos, Pos)> {
        let (a, b) = self.selection?;
        (a != b).then_some((a.min(b), a.max(b)))
    }

    fn copy(&self, cx: &mut Context<Self>) {
        let screen = self.parser.screen();
        let text = match self.selected() {
            Some(((r1, c1), (r2, c2))) => screen.contents_between(r1, c1, r2, c2),
            None => screen.contents(),
        };
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let m = key.modifiers;
        let name = key.key.as_str();
        if (m.control && (matches!(name, "k" | "\\") || (m.shift && matches!(name, "a" | "t"))))
            || (m.alt && name == "w")
        {
            return; // Workspace shortcuts.
        }
        let clipboard = m.platform || (m.control && m.shift);
        match name {
            "c" if clipboard => self.copy(cx),
            "v" if clipboard => self.paste(cx),
            "insert" if m.shift => self.paste(cx),
            "insert" if m.control => self.copy(cx),
            "enter" if self.retry => self
                .sender
                .send(json!({"type":"terminal.retry", "id":self.id})),
            "pageup" | "pagedown" | "home" | "end"
                if m.shift && !self.parser.screen().alternate_screen() =>
            {
                let page = self.parser.screen().size().0 as i32 - 1;
                self.scroll(
                    match name {
                        "pageup" => page,
                        "pagedown" => -page,
                        "home" => HISTORY as i32,
                        _ => -(HISTORY as i32),
                    },
                    cx,
                );
            }
            _ if m.platform => return,
            _ => {
                let Some(data) = encode_key(
                    key,
                    self.parser.screen().application_cursor(),
                    self.parser.callbacks().flags != 0,
                ) else {
                    return;
                };
                self.input(&data, cx);
            }
        }
        cx.stop_propagation();
        window.prevent_default();
    }

    fn scroll(&mut self, lines: i32, cx: &mut Context<Self>) {
        let screen = self.parser.screen_mut();
        let old = screen.scrollback();
        screen.set_scrollback(old.saturating_add_signed(lines as isize));
        if screen.scrollback() != old {
            self.selection = None;
            cx.notify();
        }
    }

    fn wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.wheel += event.delta.pixel_delta(px(LINE)).y / px(LINE);
        let lines = self.wheel.trunc() as i32;
        self.wheel = self.wheel.fract();
        if lines == 0 {
            return;
        }
        let screen = self.parser.screen();
        let count = lines.unsigned_abs().min(64) as usize;
        if !event.shift && screen.mouse_protocol_mode() != MouseProtocolMode::None {
            let pos = self.position(event.position, false);
            let code = if lines > 0 { 64 } else { 65 };
            self.input(&mouse_code(screen, pos, code, false).repeat(count), cx);
        } else if screen.alternate_screen() {
            let prefix = if screen.application_cursor() {
                "\x1bO"
            } else {
                "\x1b["
            };
            let key = if lines > 0 { 'A' } else { 'B' };
            self.input(&format!("{prefix}{key}").repeat(count), cx);
        } else {
            self.scroll(lines, cx);
        }
    }

    fn position(&self, p: Point<Pixels>, between: bool) -> Pos {
        let (rows, cols) = self.parser.screen().size();
        let y = (p.y - self.bounds.top()) / px(LINE);
        let x = (p.x - self.bounds.left()) / px(CELL);
        let col = if between {
            (x.round() as u16).min(cols)
        } else {
            (x as u16).min(cols - 1)
        };
        ((y as u16).min(rows - 1), col)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        let screen = self.parser.screen();
        let pos = self.position(event.position, false);
        if !event.modifiers.shift && screen.mouse_protocol_mode() != MouseProtocolMode::None {
            self.pressed = Some(pos);
            self.input(&mouse_code(screen, pos, 0, false), cx);
        } else if event.click_count >= 3 {
            self.selection = Some(((pos.0, 0), (pos.0, screen.size().1)));
        } else if event.click_count == 2 {
            let (row, mut left) = pos;
            let mut right = left + 1;
            let word = |col| {
                screen.cell(row, col).is_some_and(|cell| {
                    cell.is_wide_continuation()
                        || cell
                            .contents()
                            .chars()
                            .any(|ch| ch.is_alphanumeric() || "_./-~".contains(ch))
                })
            };
            if word(left) {
                while left > 0 && word(left - 1) {
                    left -= 1;
                }
                while right < screen.size().1 && word(right) {
                    right += 1;
                }
            }
            self.selection = Some(((row, left), (row, right)));
        } else {
            let anchor = self.position(event.position, true);
            self.selection = Some((anchor, anchor));
        }
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !event.dragging() {
            return;
        }
        if let Some(previous) = self.pressed {
            let pos = self.position(event.position, false);
            let screen = self.parser.screen();
            if pos != previous
                && matches!(
                    screen.mouse_protocol_mode(),
                    MouseProtocolMode::ButtonMotion | MouseProtocolMode::AnyMotion
                )
            {
                self.pressed = Some(pos);
                self.input(&mouse_code(screen, pos, 32, false), cx);
            }
        } else if let Some((start, old)) = self.selection {
            let end = self.position(event.position, true);
            if old != end {
                self.selection = Some((start, end));
                cx.notify();
            }
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.pressed.take().is_some()
            && !matches!(
                self.parser.screen().mouse_protocol_mode(),
                MouseProtocolMode::Press | MouseProtocolMode::None
            )
        {
            let pos = self.position(event.position, false);
            self.input(&mouse_code(self.parser.screen(), pos, 0, true), cx);
        }
    }

    fn paint(&self, window: &mut Window, cx: &mut App) {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let selection = self.selected();
        let origin = |row: u16, col: u16| {
            self.bounds.origin + point(px(col as f32 * CELL), px(row as f32 * LINE))
        };
        for row in 0..rows {
            let mut col = 0;
            while col < cols {
                let start = col;
                let Some(cell) = screen.cell(row, col) else {
                    break;
                };
                let selected =
                    |col| selection.is_some_and(|(a, b)| a <= (row, col) && (row, col) < b);
                let style = Style::new(cell, selected(col));
                let mut text = String::new();
                let mut spaces = 0;
                // Group ordinary glyphs into one shaping call per style run.
                // Restart after a wide/combining cell to preserve grid alignment.
                while col < cols {
                    let Some(cell) = screen.cell(row, col) else {
                        break;
                    };
                    if col > start && Style::new(cell, selected(col)) != style {
                        break;
                    }
                    col += 1;
                    if !cell.has_contents() || cell.contents() == " " {
                        spaces += 1;
                    } else {
                        text.extend(std::iter::repeat_n(' ', spaces));
                        spaces = 0;
                        text.push_str(cell.contents());
                        if cell.is_wide() {
                            col = (col + 1).min(cols);
                            break;
                        }
                        if cell.contents().chars().nth(1).is_some() {
                            break;
                        }
                    }
                }
                let at = origin(row, start);
                if style.bg != BG {
                    window.paint_quad(fill(
                        Bounds::new(at, size(px((col - start) as f32 * CELL), px(LINE))),
                        rgb(style.bg),
                    ));
                }
                if style.underline {
                    text.extend(std::iter::repeat_n(' ', spaces));
                }
                if text.is_empty() {
                    continue;
                }
                let run = style.run(self.font.clone(), text.len());
                let line =
                    window
                        .text_system()
                        .shape_line(text.into(), px(14.), &[run], Some(px(CELL)));
                let _ = line.paint(at, px(LINE), window, cx);
            }
        }
        if !screen.hide_cursor() && screen.scrollback() == 0 && self.message.is_none() {
            let (r, c) = screen.cursor_position();
            let at = origin(r, c.min(cols - 1));
            let (at, extent, color) = if self.focus.is_focused(window) {
                (at, size(px(2.), px(LINE)), ACCENT)
            } else {
                (
                    at + point(px(0.), px(LINE - 2.)),
                    size(px(CELL), px(1.)),
                    style::SOFT,
                )
            };
            window.paint_quad(fill(Bounds::new(at, extent), rgb(color)));
        }
    }
}

impl Render for Terminal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let terminal = cx.entity();
        let scrolled = self.parser.screen().scrollback();
        let label = self.message.clone().or_else(|| {
            (scrolled > 0).then(|| format!("{scrolled} lines up  ·  Shift+End to return"))
        });
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BG))
            .p(px(10.))
            .key_context("Terminal")
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::key_down))
            .on_scroll_wheel(cx.listener(Self::wheel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window);
                    if this.selected().is_some() {
                        this.copy(cx);
                        this.selection = None;
                        cx.notify();
                    } else {
                        this.paste(cx);
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, _, cx| {
                        terminal.update(cx, |terminal, _| terminal.layout(bounds));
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
                        .bg(rgb(style::PANEL))
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(style::LINE))
                        .px(px(10.))
                        .py(px(5.))
                        .text_size(px(13.))
                        .text_color(rgb(if self.retry { 0xffb27c } else { FG }))
                        .child(label),
                )
            })
    }
}

fn mouse_code(screen: &Screen, (row, col): Pos, button: u8, up: bool) -> String {
    match screen.mouse_protocol_encoding() {
        MouseProtocolEncoding::Sgr => format!(
            "\x1b[<{button};{};{}{}",
            col + 1,
            row + 1,
            if up { 'm' } else { 'M' }
        ),
        encoding => {
            let max = if encoding == MouseProtocolEncoding::Utf8 {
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

#[derive(PartialEq)]
struct Style {
    fg: u32,
    bg: u32,
    bold: bool,
    dim: bool,
    italic: bool,
    underline: bool,
}

impl Style {
    fn new(cell: &vt100::Cell, selected: bool) -> Self {
        let mut fg = ansi(cell.fgcolor(), FG);
        let mut bg = ansi(cell.bgcolor(), BG);
        if cell.inverse() {
            std::mem::swap(&mut fg, &mut bg);
        }
        if selected {
            bg = 0x464948;
            fg = FG;
        }
        Self {
            fg,
            bg,
            bold: cell.bold(),
            dim: cell.dim(),
            italic: cell.italic(),
            underline: cell.underline(),
        }
    }

    fn run(&self, mut font: Font, len: usize) -> TextRun {
        if self.bold {
            font = font.bold();
        }
        if self.italic {
            font = font.italic();
        }
        let mut color = Hsla::from(rgb(self.fg));
        if self.dim {
            color = color.opacity(0.65);
        }
        TextRun {
            len,
            font,
            color,
            background_color: None,
            strikethrough: None,
            underline: self.underline.then_some(UnderlineStyle {
                color: Some(color),
                thickness: px(1.),
                wavy: false,
            }),
        }
    }
}

fn ansi(color: Color, default: u32) -> u32 {
    const PALETTE: [u32; 16] = [
        style::SIDE,
        0xe07070,
        0x5dba80,
        0xd4a44a,
        0x6a9de0,
        0xb07ad0,
        0x4aabb8,
        0xd4d4d8,
        style::BUBBLE,
        0xe89090,
        0x7ecf9a,
        0xe0be6e,
        0x8ab4e8,
        0xc49ae0,
        0x6ec2cc,
        0xf0f0f2,
    ];
    match color {
        Color::Default => default,
        Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
        Color::Idx(n @ 0..=15) => PALETTE[n as usize],
        Color::Idx(n @ 16..=231) => {
            let n = n - 16;
            let channel = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            u32::from_be_bytes([0, channel(n / 36), channel(n / 6 % 6), channel(n % 6)])
        }
        Color::Idx(n) => (8 + (n as u32 - 232) * 10) * 0x010101,
    }
}
