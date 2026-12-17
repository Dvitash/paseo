use super::*;

#[derive(Default)]
pub(super) struct Notices<'a> {
    pub body: &'a str,
    pub elapsed: Option<f64>,
    pub exit: Option<i64>,
}

// Only consume OMP's contiguous trailer, never a matching line in stdout.
pub(super) fn notices(text: &str) -> Notices<'_> {
    let mut result = Notices {
        body: text.trim_end(),
        ..Default::default()
    };
    while result.body.ends_with(']') {
        let (rest, last) = result.body.rsplit_once('\n').unwrap_or(("", result.body));
        let Some(note) = last
            .trim()
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
        else {
            break;
        };
        if let Some(ms) = note
            .strip_prefix("took ")
            .and_then(|s| s.strip_suffix('s'))
            .and_then(|s| s.parse::<f64>().ok())
        {
            result.elapsed = Some(ms * 1000.);
        } else if let Some(code) = note.strip_prefix("exit code ").and_then(|s| s.parse().ok()) {
            result.exit = Some(code);
        } else if !note.starts_with("raw output: local://") && !note.starts_with("backgrounded as ")
        {
            break;
        }
        result.body = rest.trim_end();
    }
    result
}

fn statement(mut piece: &str) -> &str {
    piece = piece.trim();
    while let Some((word, rest)) = piece.split_once(char::is_whitespace) {
        let assignment = word.split_once('=').is_some_and(|(k, _)| {
            !k.is_empty() && k.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
        });
        if !assignment && !matches!(word, "do" | "then" | "else" | "env" | "export") {
            break;
        }
        if let Some(value) = word.split_once('=').map(|(_, v)| v)
            && let Some(quote @ ('\'' | '"')) = value.chars().next()
            && !value[1..].contains(quote)
            && let Some((_, after)) = rest.split_once(quote)
        {
            piece = after.trim_start();
        } else {
            piece = rest.trim_start();
        }
    }
    if piece.starts_with('#')
        || matches!(
            piece.split_whitespace().next(),
            Some("cd" | "done" | "fi" | "esac" | "set")
        )
    {
        return "";
    }
    if let Some((command, filter)) = piece.rsplit_once('|')
        && matches!(filter.split_whitespace().next(), Some("head" | "tail"))
    {
        piece = command.trim_end();
    }
    for redir in [
        "2>&1",
        "2>/dev/null",
        "2> /dev/null",
        ">/dev/null",
        "> /dev/null",
    ] {
        if let Some(command) = piece.strip_suffix(redir) {
            piece = command.trim_end();
        }
    }
    piece
}

pub(super) fn summary(msg: &Message) -> (SharedString, bool) {
    let intent = msg.intent.trim().trim_end_matches('…').trim_end();
    let command = msg.detail.trim();
    if !intent.is_empty() && !command.starts_with(intent) {
        return (SharedString::new(intent), false);
    }
    let mut result = String::new();
    for (i, part) in command
        .split(['\n', ';'])
        .flat_map(|s| s.split("&&"))
        .flat_map(|s| s.split("||"))
        .map(statement)
        .filter(|s| !s.is_empty())
        .enumerate()
    {
        if i == 4 {
            result.push_str(" · …");
            break;
        }
        if i > 0 {
            result.push_str(" · ");
        }
        result.push_str(&part[..part.floor_char_boundary(240)]);
    }
    if result.is_empty() {
        result.push_str(command.lines().next().unwrap_or(&msg.title));
    }
    if let Some((end, _)) = result.char_indices().nth(72) {
        result.truncate(end);
        result.push('…');
    }
    (result.into(), true)
}

// The VS Code shell palettes, picked per theme so tokens keep their contrast.
fn token(style: &str) -> u32 {
    let light = crate::style::is_light();
    style
        .split_whitespace()
        .find_map(|s| match s {
            "comment" => Some(if light { 0x3f7a2a } else { 0x71a05c }),
            "kw" => Some(if light { 0x0b52c4 } else { 0x569cd6 }),
            "var" | "secret" => Some(if light { 0x00507a } else { 0x98dbff }),
            "str" | "path" => Some(if light { 0xa33a12 } else { 0xe5946f }),
            "num" => Some(if light { 0x0f7a50 } else { 0xa7d48e }),
            "cmd" | "fn" => Some(if light { 0x7a5a00 } else { 0xe1dc8d }),
            "chip" | "badge" => Some(ACCENT()),
            _ => None,
        })
        .unwrap_or(INK())
}

pub(super) fn trace(rows: &[Value], running: bool, limit: usize) -> (RichText, bool) {
    let mut out = Inline::default();
    let start = rows.len().saturating_sub(limit);
    let mut clipped = start > 0;
    let budget = if limit == 20 { 12 * 1024 } else { 128 * 1024 };
    for row in &rows[start..] {
        if out.text.len() >= budget {
            clipped = true;
            break;
        }
        if !out.text.is_empty() {
            out.text.push('\n');
        }
        let segments = array(row, "segments");
        let failed = row["state"] == "fail";
        let depth = row["depth"].as_u64().unwrap_or_default().min(24);
        if failed
            && !segments.iter().any(|s| s["state"] == "fail")
            && !matches!(field(row, "role"), "head" | "mid" | "tail")
        {
            out.push("✘ ", foreground(RED()));
        } else if running && segments.iter().any(|s| s["active"] == true) {
            out.push("▶ ", foreground(ACCENT()));
        } else {
            out.push(if depth == 0 { "› " } else { "  " }, foreground(MUTED()));
        }
        for _ in 0..depth {
            out.text.push_str("  ");
        }
        for effect in array(row, "effects").iter().filter_map(Value::as_str) {
            out.push(effect, foreground(INK()));
        }
        if !array(row, "effects").is_empty() {
            out.text.push(' ');
        }
        let mut failures = HashSet::new();
        for seg in segments {
            if seg["state"] == "fail"
                && let Some(id) = seg["execution"].as_str()
                && failures.insert(id)
            {
                out.push("✘ ", foreground(RED()));
            }
            let inactive = (running && !seg["active"].as_bool().unwrap_or(row["active"] == true))
                || seg["state"].as_str().unwrap_or(field(row, "state")) == "skipped";
            let color = token(field(seg, "style"));
            let mut style = foreground(color);
            if inactive {
                style.color = Some(gpui::rgba((color << 8) | 0x80).into());
            }
            if running && seg["active"] == true {
                style.font_weight = Some(FontWeight::BOLD);
            }
            let text = field(seg, "text");
            let end = text.floor_char_boundary(budget.saturating_sub(out.text.len()));
            let value = &text[..end];
            if value.contains(['\n', '\r']) {
                out.push(&value.replace(['\n', '\r'], " "), style);
            } else {
                out.push(value, style);
            }
            if end < text.len() {
                clipped = true;
                break;
            }
        }
        if let Some(meta) = row["meta"].as_str() {
            out.text.push_str("  ");
            out.push(meta, foreground(if failed { RED() } else { MUTED() }));
        }
        let watches = array(row, "annotations");
        for (i, watch) in watches.iter().enumerate() {
            out.push(if i == 0 { "  ‹ " } else { " · " }, foreground(MUTED()));
            out.push(field(watch, "name"), foreground(token("var")));
            out.push(" = ", foreground(MUTED()));
            out.push(&watch["value"].to_string(), foreground(token("str")));
            if watch["shortened"] == true {
                out.text.push('…');
            }
        }
        if !watches.is_empty() {
            out.push(" ›", foreground(MUTED()));
        }
    }
    (out.take(), clipped)
}
