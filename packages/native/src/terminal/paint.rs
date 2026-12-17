use super::*;
use alacritty_terminal::{
    term::{
        cell::{Cell, Flags},
        color::Colors,
    },
    vte::ansi::{Color, CursorShape, NamedColor},
};
use gpui::{BorderStyle, Hsla, TextRun, UnderlineStyle, fill, outline, point, size};

impl Terminal {
    pub(super) fn metrics(&mut self, window: &mut Window) {
        let family = style::mono();
        if self.font.family != family {
            self.font.family = family;
        }
        let system = window.text_system();
        let font = system.resolve_font(&self.font);
        let size = text_px(self.font_size());
        // The ink bounds don't include the side bearings. Keep the fractional advance
        // all the way through sizing, hit testing and glyph placement.
        self.cell = system.em_advance(font, size).unwrap_or(size * 0.6);
        let height = system.ascent(font, size) + system.descent(font, size).abs();
        self.line = height.max(size * 1.25).ceil();
    }

    pub(super) fn paint(&self, window: &mut Window, cx: &mut App) {
        let mut view = self.term.renderable_content();
        let mut cursor = view.cursor;
        if self.message.is_some() {
            cursor.shape = CursorShape::Hidden;
        } else if cursor.shape != CursorShape::Hidden && !self.focus.is_focused(window) {
            cursor.shape = CursorShape::HollowBlock;
        }
        let cursor_color = ansi(view.colors, Color::Named(NamedColor::Cursor));
        let font_size = text_px(self.font_size());
        let system = cx.text_system();
        let font = system.resolve_font(&self.font);
        // GPUI's Linux font metrics report a negative descent, unlike LineLayout.
        let baseline = (self.line + system.ascent(font, font_size)
            - system.descent(font, font_size).abs())
            / 2.;
        let columns = self.term.columns();
        let scale = window.scale_factor();
        let mut row = Vec::with_capacity(columns);
        let mut glyphs = GlyphBuffer {
            text: String::with_capacity(columns),
            indices: Vec::with_capacity(columns),
            baseline,
            font_size,
        };
        let matches = &self.search.matches;
        let mut hit = matches.partition_point(|m| m.end().line.0 < -(view.display_offset as i32));
        let mut cursor_bounds = None;
        for line in 0..self.term.screen_lines() {
            let y = self.bounds.top() + self.line * line;
            let rect = |start: usize, end: usize| {
                let x = self.bounds.left() + self.cell * start;
                Bounds::new(point(x, y), size(self.cell * (end - start), self.line))
            };
            row.clear();
            for indexed in view.display_iter.by_ref().take(columns) {
                let pos = indexed.point;
                let cell = indexed.cell;
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let col = pos.column.0;
                let end = col
                    + if cell.flags.contains(Flags::WIDE_CHAR) {
                        2
                    } else {
                        1
                    };
                while matches.get(hit).is_some_and(|m| m.end() < &pos) {
                    hit += 1;
                }
                let mut fg = ansi(view.colors, cell.fg);
                let mut bg = ansi(view.colors, cell.bg);
                if cell.flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let mut flags = cell.flags
                    & (Flags::BOLD_ITALIC
                        | Flags::DIM
                        | Flags::HIDDEN
                        | Flags::ALL_UNDERLINES
                        | Flags::STRIKEOUT);
                if self
                    .hovered
                    .as_ref()
                    .is_some_and(|link| link.contains(&pos))
                {
                    flags.insert(Flags::UNDERLINE);
                }
                if view
                    .selection
                    .is_some_and(|range| range.contains_cell(&indexed, cursor.point, cursor.shape))
                {
                    (fg, bg) = (
                        FG(),
                        if style::is_light() {
                            0xcde5ff
                        } else {
                            0x23476b
                        },
                    );
                    flags.remove(Flags::DIM);
                } else if matches.get(hit).is_some_and(|m| m.contains(&pos)) {
                    (fg, bg) = if hit == self.search.active {
                        (BG(), ACCENT())
                    } else {
                        (
                            FG(),
                            if style::is_light() {
                                0xffe4a3
                            } else {
                                0x765621
                            },
                        )
                    };
                    flags.remove(Flags::DIM);
                }
                if pos == cursor.point {
                    if cursor.shape == CursorShape::Block {
                        (fg, bg) = (BG(), cursor_color);
                        flags.remove(Flags::DIM);
                    } else {
                        cursor_bounds = Some(rect(col, end));
                    }
                }
                let underline = cell.underline_color().map(|c| ansi(view.colors, c));
                row.push(PaintCell {
                    col,
                    end,
                    cell,
                    style: Style {
                        fg,
                        bg,
                        flags,
                        underline,
                    },
                });
            }

            // Paint backgrounds before text so italic overhangs aren't erased by
            // the next span. Coalesce across foreground and font changes.
            for span in row.chunk_by(|a, b| a.style.bg == b.style.bg) {
                if span[0].style.bg != BG() {
                    let bounds = rect(span[0].col, span.last().unwrap().end);
                    window.paint_quad(fill(snap(bounds, scale), rgb(span[0].style.bg)));
                }
            }
            for span in row.chunk_by(|a, b| a.style == b.style) {
                let style = &span[0].style;
                if style.flags.contains(Flags::HIDDEN) {
                    continue;
                }
                let bounds = rect(span[0].col, span.last().unwrap().end);
                let mut fg = Hsla::from(rgb(style.fg));
                if style.flags.contains(Flags::DIM) {
                    fg = fg.opacity(0.65);
                }
                glyphs.paint(span, self, bounds, fg, window);
                style.decorate(window, bounds, fg);
            }
        }
        if let Some(mut bounds) = cursor_bounds {
            let color = rgb(cursor_color);
            match cursor.shape {
                CursorShape::Beam => {
                    bounds.size.width = px(2.);
                    window.paint_quad(fill(bounds, color));
                }
                CursorShape::Underline => {
                    bounds.origin.y = bounds.bottom() - px(2.);
                    bounds.size.height = px(2.);
                    window.paint_quad(fill(bounds, color));
                }
                CursorShape::HollowBlock => {
                    window.paint_quad(outline(bounds, color, BorderStyle::Solid))
                }
                CursorShape::Hidden | CursorShape::Block => {}
            }
        }
    }
}

// Scratch space shared by all visible rows. Each byte maps to its source cell,
// rather than assuming a 1:1 correspondence between cells and shaped glyphs.
struct GlyphBuffer {
    text: String,
    indices: Vec<usize>,
    baseline: Pixels,
    font_size: Pixels,
}

impl GlyphBuffer {
    fn paint(
        &mut self,
        span: &[PaintCell<'_>],
        terminal: &Terminal,
        bounds: Bounds<Pixels>,
        fg: Hsla,
        window: &mut Window,
    ) {
        self.text.clear();
        self.indices.clear();
        let x = |col: usize| terminal.bounds.left() + terminal.cell * col;
        for (i, slot) in span.iter().enumerate() {
            let c = slot.cell.c;
            let marks = slot.cell.zerowidth().unwrap_or_default();
            if ('\u{2580}'..='\u{2595}').contains(&c) {
                let rect = Bounds::new(
                    point(x(slot.col), bounds.top()),
                    size(terminal.cell, terminal.line),
                );
                let bounds = snap(rect, window.scale_factor());
                block(window, bounds, c, fg);
            } else if c != '\t' && (c != ' ' || !marks.is_empty()) {
                // Keep word boundaries for the shaper, but don't submit padding.
                if self.indices.last().is_some_and(|&last| last + 1 < i) {
                    self.text.push(' ');
                    self.indices.push(i - 1);
                }
                self.text.push(c);
                self.text.extend(marks);
                self.indices.resize(self.text.len(), i);
            }
        }
        if self.text.is_empty() {
            return;
        }
        let run = span[0]
            .style
            .run(terminal.font.clone(), self.text.len(), fg);
        let layout = window
            .text_system()
            .layout_line(&self.text, self.font_size, &[run], None);
        // GPUI's force_width counts glyphs, not terminal cells. Anchor each
        // cluster instead, preserving offsets inside a cell for combining marks.
        window.paint_layer(bounds, |window| {
            let mut previous = None;
            let mut cluster_x = Pixels::default();
            let mut glyphs = layout
                .runs
                .iter()
                .flat_map(|run| run.glyphs.iter().map(move |glyph| (run.font_id, glyph)))
                .peekable();
            while let Some((font, glyph)) = glyphs.next() {
                let index = self.indices[glyph.index];
                let slot = &span[index];
                if previous != Some(index) {
                    cluster_x = glyph.position.x;
                    previous = Some(index);
                }
                let mut at = point(
                    x(slot.col) + (glyph.position.x - cluster_x),
                    bounds.top() + self.baseline,
                );
                if glyph.is_emoji {
                    let width = glyphs.peek().map_or(layout.width, |(_, g)| g.position.x)
                        - glyph.position.x;
                    let available = terminal.cell * (slot.end - slot.col);
                    let scale = if width > available {
                        available / width
                    } else {
                        1.
                    };
                    at.x += (available - width * scale) / 2.;
                    at.y -= (self.baseline - terminal.line / 2.) * (1. - scale);
                    let _ = window.paint_emoji(at, font, glyph.id, self.font_size * scale);
                } else {
                    let _ = window.paint_glyph(at, font, glyph.id, self.font_size, fg);
                }
            }
        });
    }
}

struct PaintCell<'a> {
    col: usize,
    end: usize,
    cell: &'a Cell,
    style: Style,
}

#[derive(PartialEq)]
struct Style {
    fg: u32,
    bg: u32,
    flags: Flags,
    underline: Option<u32>,
}

impl Style {
    fn run(&self, mut font: Font, len: usize, color: Hsla) -> TextRun {
        if self.flags.contains(Flags::BOLD) {
            font = font.bold();
        }
        if self.flags.contains(Flags::ITALIC) {
            font = font.italic();
        }
        TextRun {
            len,
            font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    fn decorate(&self, window: &mut Window, bounds: Bounds<Pixels>, fg: Hsla) {
        if self.flags.contains(Flags::STRIKEOUT) {
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.left(), bounds.center().y),
                    size(bounds.size.width, px(1.)),
                ),
                fg,
            ));
        }
        if !self.flags.intersects(Flags::ALL_UNDERLINES) {
            return;
        }
        let color = self.underline.map_or(fg, |c| rgb(c).into());
        let wavy = self.flags.contains(Flags::UNDERCURL);
        let y = bounds.bottom() - px(if wavy { 3. } else { 2. });
        let line = UnderlineStyle {
            color: Some(color),
            thickness: px(1.),
            wavy,
        };
        if self
            .flags
            .intersects(Flags::DASHED_UNDERLINE | Flags::DOTTED_UNDERLINE)
        {
            let width = px(if self.flags.contains(Flags::DASHED_UNDERLINE) {
                4.
            } else {
                1.
            });
            let mut x = bounds.left();
            while x < bounds.right() {
                window.paint_underline(point(x, y), width.min(bounds.right() - x), &line);
                x += width + px(2.);
            }
        } else {
            window.paint_underline(point(bounds.left(), y), bounds.size.width, &line);
            if self.flags.contains(Flags::DOUBLE_UNDERLINE) {
                window.paint_underline(point(bounds.left(), y - px(2.)), bounds.size.width, &line);
            }
        }
    }
}

// Round shared edges, never cell widths: adjacent quads must meet at exactly
// the same device pixel even when their origins are fractional.
fn snap(bounds: Bounds<Pixels>, scale: f32) -> Bounds<Pixels> {
    let edge = |p: Pixels| (p * scale).round() / scale;
    Bounds::from_corners(bounds.origin.map(edge), bounds.bottom_right().map(edge))
}

// Block glyphs from a font don't extend through the line leading. Draw the
// exact cell fractions instead, so stacked bars meet even at fractional zoom.
fn block(window: &mut Window, mut bounds: Bounds<Pixels>, c: char, mut color: Hsla) {
    match c {
        '\u{2580}' => bounds.size.height *= 0.5,
        '\u{2581}'..='\u{2588}' => {
            let bottom = bounds.bottom();
            bounds.size.height *= (c as u32 - 0x2580) as f32 / 8.;
            bounds.origin.y = bottom - bounds.size.height;
        }
        '\u{2589}'..='\u{258f}' => bounds.size.width *= (0x2590 - c as u32) as f32 / 8.,
        '\u{2590}' | '\u{2595}' => {
            let right = bounds.right();
            bounds.size.width *= if c == '\u{2590}' { 0.5 } else { 0.125 };
            bounds.origin.x = right - bounds.size.width;
        }
        '\u{2591}'..='\u{2593}' => color = color.opacity((c as u32 - 0x2590) as f32 / 4.),
        '\u{2594}' => bounds.size.height *= 0.125,
        _ => unreachable!(),
    }
    window.paint_quad(fill(bounds, color));
}

fn ansi(colors: &Colors, color: Color) -> u32 {
    let index = match color {
        Color::Spec(c) => return u32::from_be_bytes([0, c.r, c.g, c.b]),
        Color::Indexed(i) => i as usize,
        Color::Named(name) => name as usize,
    };
    if let Some(c) = colors[index] {
        return u32::from_be_bytes([0, c.r, c.g, c.b]);
    }
    match index {
        0..=15 => style::ansi(index),
        16..=231 => {
            let n = index as u8 - 16;
            let channel = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            u32::from_be_bytes([0, channel(n / 36), channel(n / 6 % 6), channel(n % 6)])
        }
        232..=255 => (8 + (index as u32 - 232) * 10) * 0x010101,
        i if i == NamedColor::Background as usize => BG(),
        i if i == NamedColor::Cursor as usize => ACCENT(),
        i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
            style::ansi(i - NamedColor::DimBlack as usize)
        }
        _ => FG(),
    }
}
