use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Added,
    Removed,
    Context,
    Header,
    Cut,
    Op,
}

struct Line {
    kind: Kind,
    number: Option<usize>,
    text: SharedString,
    block: usize,
    start: usize,
}

#[derive(Default)]
pub(super) struct Patch {
    rows: Vec<Line>,
    digits: usize,
}

fn file_header(s: &str) -> Option<&str> {
    if let Some(name) = s
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .and_then(|s| s.rsplit_once('#'))
    {
        return Some(name.0);
    }
    s.strip_prefix("@@:open ")
        .or_else(|| s.strip_prefix("+++ b/"))
        .or_else(|| s.strip_prefix("*** Update File: "))
}

pub(super) fn file(input: &str) -> &str {
    input
        .lines()
        .next()
        .and_then(file_header)
        .unwrap_or_default()
}

fn numbered(s: &str) -> Option<(usize, &str)> {
    let (n, text) = s.trim_start().split_once('|')?;
    Some((n.parse().ok()?, text))
}

fn read_number(s: &str) -> Option<(usize, &str)> {
    let s = s.trim_start().trim_start_matches('*');
    let (n, text) = s.split_once(['|', ':'])?;
    Some((n.parse().ok()?, text))
}

pub(super) fn numbered_read(s: &str) -> bool {
    s.lines().take(12).any(|line| read_number(line).is_some())
}

fn hunk(s: &str) -> Option<(usize, usize)> {
    let mut fields = s.strip_prefix("@@ -")?.split_whitespace();
    let start = |s: &str| s.split(',').next()?.parse().ok();
    Some((
        start(fields.next()?)?,
        start(fields.next()?.strip_prefix('+')?)?,
    ))
}

// The same call may arrive as streaming freeform edits, an OMP numbered diff,
// or a unified patch. Keep the gutter outside the source passed to syntect.
#[derive(Default)]
struct ParserState {
    numbers: Option<(usize, usize)>,
    operation: Option<Kind>,
}

impl ParserState {
    fn parse<'a>(&mut self, s: &'a str) -> (Kind, Option<usize>, &'a str) {
        use Kind::*;
        if s.starts_with("@@:") {
            self.operation = match s {
                "@@:find" => Some(Removed),
                "@@:rep" | "@@:repn" | "@@:after" | "@@:before" => Some(Added),
                _ => None,
            };
            return (Header, None, s);
        }
        if let Some(op) = self.operation {
            return (op, None, s);
        }
        if s.starts_with("@@ ") {
            self.numbers = hunk(s);
            return (Header, None, s);
        }
        if s.starts_with("diff ")
            || s.starts_with("--- ")
            || s.starts_with("+++ ")
            || file_header(s).is_some()
        {
            self.numbers = None;
            return (Header, None, s);
        }
        let kind = match s.as_bytes().first() {
            Some(b'+') => Added,
            Some(b'-') => Removed,
            Some(b' ') => Context,
            _ if s.starts_with("CUT ") || s.starts_with("REM ") => return (Cut, None, s),
            _ => return (Op, None, s),
        };
        let text = &s[1..];
        if let Some((old, new)) = &mut self.numbers {
            let n = if kind == Removed { *old } else { *new };
            if kind != Added {
                *old = old.saturating_add(1);
            }
            if kind != Removed {
                *new = new.saturating_add(1);
            }
            return (kind, Some(n), text);
        }
        if let Some((n, code)) = numbered(text) {
            return (kind, Some(n), code);
        }
        (kind, None, text)
    }
}

pub(super) fn counts(source: &str) -> (usize, usize) {
    let mut parser = ParserState::default();
    let (mut add, mut del) = (0, 0);
    for line in source.lines() {
        match parser.parse(line).0 {
            Kind::Added => add += 1,
            Kind::Removed => del += 1,
            _ => {}
        }
    }
    (add, del)
}

impl Patch {
    pub(super) fn new(doc: &mut Document, text: &str, path: &str, read: bool) -> Self {
        let mut patch = Self::default();
        let mut parser = ParserState::default();
        let mut language = tools::extension(path);
        for line in text.lines() {
            let (kind, number, code) = if read {
                read_number(line).map_or((Kind::Op, None, line), |(n, code)| {
                    (Kind::Context, Some(n), code)
                })
            } else {
                parser.parse(line)
            };
            if let Some(n) = number {
                patch.digits = patch.digits.max(n.max(1).ilog10() as usize + 1);
            }
            patch.rows.push(Line {
                kind,
                number,
                text: SharedString::new(code),
                block: 0,
                start: 0,
            });
        }
        // Highlight runs as files, not unrelated lines, and never let a deleted
        // multiline string affect the syntax of its replacement.
        for run in patch.rows.chunk_by_mut(|a, b| a.kind == b.kind) {
            if run[0].kind == Kind::Header {
                if let Some(path) = run.iter().rev().find_map(|line| file_header(&line.text)) {
                    language = tools::extension(path);
                }
                continue;
            }
            if !matches!(run[0].kind, Kind::Added | Kind::Removed | Kind::Context) {
                continue;
            }
            let mut source = String::new();
            for line in run {
                line.block = doc.blocks.len();
                line.start = source.len();
                source.push_str(&line.text);
                source.push('\n');
            }
            doc.code(SharedString::default(), language, source.into());
        }
        patch
    }

    pub(super) fn render(&self, doc: &Document) -> Div {
        div().w_full().min_w_0().flex().flex_col().children(
            self.rows.chunk_by(|a, b| a.kind == b.kind).map(|run| {
                let (sign, tone) = match run[0].kind {
                    Kind::Added => ("+", GREEN()),
                    Kind::Removed => ("−", RED()),
                    Kind::Context => (" ", MUTED()),
                    Kind::Cut => ("", RED()),
                    _ => ("", MUTED()),
                };
                // Paint the whole run once. Rounding adjacent translucent rows
                // separately leaves gaps or overlaps at fractional scale.
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .when(matches!(run[0].kind, Kind::Added | Kind::Removed), |el| {
                        el.bg(gpui::rgba((tone << 8) | 0x20))
                    })
                    .children(
                        run.iter()
                            .map(|line| self.render_line(doc, line, sign, tone)),
                    )
            }),
        )
    }

    fn render_line(&self, doc: &Document, line: &Line, sign: &'static str, tone: u32) -> Div {
        let mut text = StyledText::new(line.text.clone());
        if !sign.is_empty()
            && let Some(Block::Code { body, .. }) = doc.blocks.get(line.block)
        {
            let end = line.start + line.text.len();
            let first = body.spans.partition_point(|(r, _)| r.end <= line.start);
            text = text.with_highlights(
                body.spans[first..]
                    .iter()
                    .take_while(|(r, _)| r.start < end)
                    .map(|(r, style)| {
                        (
                            r.start.saturating_sub(line.start)..r.end.min(end) - line.start,
                            *style,
                        )
                    }),
            );
        }
        div()
            .flex()
            .w_full()
            .min_w_0()
            .min_h(px(18.))
            .when(self.digits > 0, |el| {
                el.child(div().flex_none().text_color(rgb(MUTED())).child(format!(
                    "{:>width$} ",
                    line.number.map(|n| n.to_string()).unwrap_or_default(),
                    width = self.digits
                )))
            })
            .when(!sign.is_empty(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .mr(space_px(7.))
                        .text_color(rgb(tone))
                        .child(sign),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(rgb(if sign.is_empty() { tone } else { INK() }))
                    .when(line.kind == Kind::Header, |el| {
                        el.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(text),
            )
    }
}
