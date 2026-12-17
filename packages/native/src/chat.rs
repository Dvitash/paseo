use crate::bridge::Sender;
use crate::style::{
    ACCENT, BORDER, BUBBLE, DIM, FG as INK, FIELD, HOVER, LINE, PANEL, RED, SELECTED,
    SOFT as MUTED, icon,
};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, FontStyle, FontWeight, HighlightStyle,
    InteractiveText, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Stateful, StrikethroughStyle, StyledText,
    Task, Window, combine_highlights, div, list, prelude::*, relative, rgb, rgba,
};
use gpui_component::{
    clipboard::Clipboard,
    input::{Input, InputEvent, InputState},
    tooltip::Tooltip,
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap, HashSet},
    mem,
    ops::Range,
    rc::Rc,
    sync::LazyLock,
    time::{Duration, Instant},
};
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet};

mod media;
use media::Media;
pub(crate) use media::WorkingDots;
mod patch;
mod scrollbar;
mod shell;
mod tools;
mod visual;

use crate::style::{self, AMBER, GREEN, mono, px, radius_px, space_px, text_px};

fn field<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

fn array<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().map_or(&[], Vec::as_slice)
}

#[derive(PartialEq)]
struct Message {
    kind: SharedString,
    text: SharedString,
    title: SharedString,
    detail: SharedString,
    status: SharedString,
    tool: SharedString,
    language: SharedString,
    call_id: SharedString,
    tool_type: SharedString,
    intent: SharedString,
    exit_code: Option<i64>,
    tasks: Vec<(SharedString, bool)>,
    file: SharedString,
    display_name: SharedString,
    end: u64,
    turn: u64,
    turn_id: SharedString,
    message_id: SharedString,
    trigger: bool,
    time: SharedString,
    duration: SharedString,
    metrics: Vec<SharedString>,
    files: Vec<Value>,
    parts: Vec<Value>,
}

impl Message {
    fn decode(raw: &Value) -> Self {
        let get = |key| match field(raw, key) {
            "" => SharedString::new_static(""),
            s => SharedString::new(s),
        };
        Self {
            kind: get("kind"),
            text: get("text"),
            title: get("title"),
            detail: get("detail"),
            status: get("status"),
            tool: get("tool"),
            language: get("language"),
            call_id: get("callId"),
            tool_type: get("toolType"),
            intent: get("intent"),
            exit_code: raw["exitCode"].as_i64(),
            tasks: array(raw, "tasks")
                .iter()
                .map(|task| {
                    (
                        SharedString::new(field(task, "text")),
                        task["completed"] == true,
                    )
                })
                .collect(),
            display_name: get("displayName"),
            file: get("file"),
            end: raw["end"].as_u64().unwrap_or_default(),
            turn: raw["turn"].as_u64().unwrap_or_default(),
            turn_id: get("turnId"),
            message_id: get("messageId"),
            trigger: raw["trigger"] == true || raw["kind"] == "user",
            time: get("time"),
            duration: get("duration"),
            files: array(raw, "files").to_vec(),
            parts: array(raw, "parts").to_vec(),
            metrics: array(raw, "metrics")
                .iter()
                .map(|metric| {
                    format!("{}  {}", field(metric, "label"), field(metric, "value")).into()
                })
                .collect(),
        }
    }

    fn running(&self) -> bool {
        matches!(
            self.status.as_str(),
            "running" | "pending" | "streaming" | "in_progress" | "executing"
        )
    }
}

struct Row {
    index: usize,
    msg: Message,
    expanded: Option<bool>,
    show_work: bool,
    tools: tools::State,
    look: Option<Value>,
    document: Option<Document>,
}

impl Row {
    fn new(index: usize, msg: Message) -> Self {
        Self {
            index,
            msg,
            expanded: None,
            show_work: false,
            tools: tools::State::default(),
            look: None,
            document: None,
        }
    }

    // Return whether the row needs a new height measurement.
    fn replace(&mut self, msg: Message) -> bool {
        if self.msg == msg {
            return false;
        }
        if msg.call_id != self.msg.call_id
            || (msg.kind != self.msg.kind && !(msg.is_tool() && self.msg.is_tool()))
        {
            *self = Self::new(self.index, msg);
        } else {
            if msg.running() != self.msg.running() || msg.detail != self.msg.detail {
                self.look = None;
            }
            self.msg = msg;
            self.document = None;
            // A closed thought only renders its fixed header. Keep the new
            // text for expansion without discarding the measured height.
            return self.msg.kind != "thought" || self.open();
        }
        true
    }

    fn open(&self) -> bool {
        self.expanded
            .unwrap_or(self.msg.kind != "thought" && self.msg.tool != "background")
    }
}

struct Fold {
    first: usize,
    reply: usize,
    label: SharedString,
}

// Slot zero is the history control. Keep raw rows keyed by sequence, even inside
// a closed turn, so opening a disclosure never discards tool state or streamed text.
struct Timeline {
    order: Vec<SharedString>,
    rows: HashMap<SharedString, Row>,
    list: ListState,
    rendered_top: ListOffset,
    following: bool,
    pending_scroll: Value,
    folds: HashMap<u64, Fold>,
    footers: HashMap<u64, usize>,
    marks: Vec<usize>,
    active: Option<SharedString>,
}

impl Timeline {
    fn new() -> Self {
        Self {
            order: Vec::new(),
            rows: HashMap::new(),
            list: ListState::new(1, ListAlignment::Top, px(320.)),
            rendered_top: ListOffset::default(),
            following: true,
            pending_scroll: Value::Null,
            folds: HashMap::new(),
            footers: HashMap::new(),
            marks: Vec::new(),
            active: None,
        }
    }

    fn row(&self, index: usize) -> &Row {
        &self.rows[&self.order[index - 1]]
    }

    // Stream chunks advance the daemon sequence, not the row's position.
    fn mark_offset(&self, first_prompt: usize, index: usize) -> f32 {
        let start = first_prompt - 1;
        (index - start) as f32 / (self.order.len() - start) as f32
    }

    fn outline_top(&self) -> usize {
        let top = self.list.logical_scroll_top().item_ix;
        // A pending scroll to the end isn't a new visible row.
        if top == self.list.item_count() {
            self.rendered_top.item_ix
        } else {
            top
        }
    }

    fn tail_visible(&self) -> bool {
        let viewport = self.list.viewport_bounds();
        viewport.size.height > px(0.)
            && self
                .list
                .bounds_for_item(self.order.len())
                .is_some_and(|last| last.bottom() <= viewport.bottom() + px(1.))
    }

    // GPUI resolves an end request to a concrete top row during layout. Only
    // movement since that layout indicates scrolling; invalidating a row can
    // change the estimated scrollbar range without the reader moving at all.
    fn at_end(&self) -> bool {
        let top = self.list.logical_scroll_top();
        if top.item_ix == self.list.item_count() {
            return true;
        }
        let current = (top.item_ix, top.offset_in_item);
        let previous = (self.rendered_top.item_ix, self.rendered_top.offset_in_item);
        if current == previous {
            self.following
        } else {
            current > previous && self.tail_visible()
        }
    }

    fn finish_layout(&mut self, was_following: bool) {
        self.rendered_top = self.list.logical_scroll_top();
        self.following = was_following || self.tail_visible();
    }

    fn latest(&self) {
        self.list.scroll_to(ListOffset {
            item_ix: self.list.item_count(),
            offset_in_item: px(0.),
        });
    }

    fn reload_scroll(&self) -> Value {
        // Hidden tabs may not subscribe at all between two updates.
        if !self.pending_scroll.is_null() {
            return self.pending_scroll.clone();
        }
        // No anchor means follow the live tail, even if GPUI has resolved
        // the end request to a measured offset inside a long answer.
        let mut state = Value::Null;
        let top = self.list.logical_scroll_top();
        if !self.at_end()
            && let Some(id) = self.order.get(top.item_ix.saturating_sub(1))
        {
            let row = &self.rows[id];
            let summary = self
                .folds
                .get(&row.msg.turn)
                .is_some_and(|fold| fold.first == top.item_ix && !row.show_work);
            state = json!({
                "anchor": id.as_str(),
                "offset": f32::from(top.offset_in_item),
                "history": top.item_ix == 0,
                "summary": summary,
            });
        }
        // Disclosures affect row heights. Keep just the user's choices,
        // never the message text, tool output or rendered documents.
        for (id, row) in &self.rows {
            if row.expanded.is_some() || row.show_work || !row.tools.cells.is_empty() {
                state["disclosures"][id.as_str()] = json!({
                    "expanded": row.expanded,
                    "work": row.show_work,
                    "cells": row.tools.cells,
                });
            }
        }
        state
    }

    fn apply_reload_scroll(&mut self) {
        let state = self.pending_scroll.take();
        if let Some(disclosures) = state["disclosures"].as_object() {
            for (id, saved) in disclosures {
                if let Some(row) = self.rows.get_mut(id.as_str()) {
                    row.expanded = saved["expanded"].as_bool();
                    row.show_work = saved["work"] == true;
                    row.tools.cells =
                        serde::Deserialize::deserialize(&saved["cells"]).unwrap_or_default();
                }
            }
        }
        let Some(row) = self.rows.get(field(&state, "anchor")) else {
            // A rewind or epoch change can retire the saved row.
            self.latest();
            return;
        };
        let index = row.index;
        let history = state["history"] == true;
        if !history
            && state["summary"] != true
            && let Some(fold) = self.folds.get(&row.msg.turn)
            && (fold.first..fold.reply).contains(&index)
        {
            // The turn may have completed and folded while the app was away.
            self.rows
                .get_mut(&self.order[fold.first - 1])
                .unwrap()
                .show_work = true;
        }
        self.following = false;
        self.list.scroll_to(ListOffset {
            item_ix: if history && index == 1 { 0 } else { index },
            offset_in_item: gpui::px(state["offset"].as_f64().unwrap_or_default() as f32),
        });
    }

    fn live(&self, msg: &Message) -> bool {
        self.active.as_ref().is_some_and(|id| {
            (id.is_empty() || msg.turn_id.is_empty() || id == &msg.turn_id)
                && self.row(self.order.len()).msg.turn == msg.turn
        })
    }

    fn turn_start(&self, mut index: usize) -> usize {
        let turn = self.row(index).msg.turn;
        while index > 1 && self.row(index - 1).msg.turn == turn {
            index -= 1;
        }
        index
    }

    // Rebuild only affected turns, not the history on each streaming delta.
    fn layout_from(&mut self, mut first: usize) {
        self.marks
            .truncate(self.marks.partition_point(|&i| i < first));
        while first <= self.order.len() {
            let turn = self.row(first).msg.turn;
            let mut end = first;
            let mut host = None;
            let mut reply = None;
            while end <= self.order.len() && self.row(end).msg.turn == turn {
                let msg = &self.row(end).msg;
                if msg.trigger {
                    host = Some(end);
                    reply = None;
                    if msg.kind == "user" {
                        self.marks.push(end);
                    }
                } else if msg.kind == "assistant" {
                    if reply.is_none() {
                        self.marks.push(end);
                    }
                    reply = Some(end);
                }
                end += 1;
            }
            self.folds.remove(&turn);
            self.footers.remove(&turn);
            if self.live(&self.row(first).msg) {
                first = end;
                continue;
            }
            if let Some(anchor) = reply.or_else(|| {
                matches!(self.row(end - 1).msg.kind.as_str(), "tool" | "diff").then_some(end - 1)
            }) {
                self.footers.insert(turn, anchor);
            }
            if let (Some(host), Some(reply)) = (host, reply)
                && host + 1 < reply
                && let Some(label) = summarize_work((host + 1..reply).map(|i| &self.row(i).msg))
            {
                self.folds.insert(
                    turn,
                    Fold {
                        first: host + 1,
                        reply,
                        label,
                    },
                );
            }
            first = end;
        }
    }

    // Only the last existing turn can change when rows arrive. Rebuild its
    // measurements if work folded or reopened, even far above the viewport.
    // Otherwise GPUI can scroll into a hidden row at its old pixel offset
    // and apply that offset to the reply below it.
    fn relayout_tail(&mut self) {
        let last = self.list.item_count() - 1;
        if last == 0 {
            self.layout_from(1);
            return;
        }
        let turn = self.row(last).msg.turn;
        let work = |fold: &Fold| fold.first..fold.reply;
        let before = self.folds.get(&turn).map(work);
        self.layout_from(self.turn_start(last));
        let after = self.folds.get(&turn).map(work);
        if before != after {
            for range in before.into_iter().chain(after) {
                self.invalidate_work(range);
            }
        }
    }

    fn invalidate_work(&self, range: Range<usize>) {
        // Appended rows don't have list slots yet.
        let cached = range.start..range.end.min(self.list.item_count());
        if !cached.is_empty() {
            self.list.splice(cached.clone(), cached.len());
        }
    }

    fn invalidate(&self, index: usize) {
        // Splicing the top item resets its pixel offset. It is already measured
        // every frame, so leave it alone when the user is reading a long answer.
        if self.list.logical_scroll_top().item_ix != index {
            self.list.splice(index..index + 1, 1);
        }
    }

    fn update(&mut self, incoming: &[Value], snapshot: bool) {
        let top = self.list.logical_scroll_top();
        let pinned = self.at_end();
        let anchor = if snapshot && !pinned && top.item_ix <= self.order.len() {
            self.order.get(top.item_ix.saturating_sub(1)).cloned()
        } else {
            None
        };
        let mut old = if snapshot {
            self.order.clear();
            self.folds.clear();
            self.footers.clear();
            self.marks.clear();
            mem::take(&mut self.rows)
        } else {
            HashMap::new()
        };
        let first_new = self.order.len() + 1;
        for value in incoming {
            let id = field(value, "id");
            let msg = Message::decode(value);
            if let Some(row) = self.rows.get_mut(id) {
                if row.replace(msg) && row.index < first_new {
                    let index = row.index;
                    self.invalidate(index);
                }
                continue;
            }
            let index = self.order.len() + 1;
            let (key, row) = if let Some((key, mut row)) = old.remove_entry(id) {
                row.index = index;
                row.replace(msg);
                (key, row)
            } else {
                (SharedString::new(id), Row::new(index, msg))
            };
            self.order.push(key.clone());
            self.rows.insert(key, row);
        }
        if snapshot {
            self.list.reset(self.order.len() + 1);
            self.layout_from(1);
            if !self.pending_scroll.is_null() {
                self.apply_reload_scroll();
            } else if let Some(row) = anchor.and_then(|id| self.rows.get(&id)) {
                self.following = false;
                let folded = self.folds.get(&row.msg.turn).filter(|fold| {
                    (fold.first..fold.reply).contains(&row.index) && !self.row(fold.first).show_work
                });
                self.list.scroll_to(ListOffset {
                    item_ix: folded.map_or(row.index, |fold| fold.first),
                    offset_in_item: folded.map_or(top.offset_in_item, |_| px(0.)),
                });
            } else {
                self.latest();
            }
        } else {
            if first_new <= self.order.len() {
                self.relayout_tail();
                self.list
                    .splice(first_new..first_new, self.order.len() + 1 - first_new);
                self.invalidate(first_new - 1);
            }
            if pinned {
                self.latest();
            }
        }
    }
}

enum FileView {
    Loading,
    Ready(gpui::Entity<crate::preview::Preview>),
    Failed(String),
}

pub struct Chat {
    id: String,
    sender: Sender,
    timeline: Timeline,
    scrollbar: gpui::Entity<scrollbar::ChatScrollbar>,
    measured: style::LayoutKey,
    loaded: bool,
    has_more: bool,
    fetching: bool,
    requests: Vec<Value>,
    answering: Option<SharedString>,
    picks: HashSet<(usize, usize)>,
    answer_inputs: Vec<Option<gpui::Entity<InputState>>>,
    answer_for: SharedString,
    epoch: SharedString,
    elapsed: SharedString,
    copied: Option<SharedString>,
    copy_timer: Option<Task<()>>,
    files: HashMap<String, FileView>,
    working: gpui::Entity<WorkingDots>,
    look_allowed: bool,
    selection: Option<Selection>,
    texts: Rc<RefCell<Vec<Entry>>>,
}

type SelId = (usize, usize, usize);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Pos {
    id: SelId,
    at: usize,
}

#[derive(Clone, Copy)]
enum SelectBy {
    Character,
    Word,
    Line,
}

struct Selection {
    anchor: Range<Pos>,
    head: Range<Pos>,
    dragging: Option<SelectBy>,
    last_scroll: Option<Instant>,
    captured: BTreeMap<SelId, SharedString>,
}

impl Selection {
    fn ordered(&self) -> (Pos, Pos) {
        (
            self.anchor.start.min(self.head.start),
            self.anchor.end.max(self.head.end),
        )
    }

    // The list drops offscreen layouts. Keep just the selected text blocks,
    // in document order, so copying also works after reversing a long drag.
    fn remember(&mut self, entries: &[Entry]) {
        for entry in entries {
            if self.range_in(entry.id, entry.text.len()).is_some() {
                self.captured.insert(entry.id, entry.text.clone());
            }
        }
    }

    // The part of text `id` (of `len` bytes) the selection covers.
    fn range_in(&self, id: SelId, len: usize) -> Option<Range<usize>> {
        let (lo, hi) = self.ordered();
        if id < lo.id || id > hi.id {
            return None;
        }
        let start = if id == lo.id { lo.at.min(len) } else { 0 };
        let end = if id == hi.id { hi.at.min(len) } else { len };
        (start < end).then_some(start..end)
    }
}

struct Entry {
    id: SelId,
    layout: gpui::TextLayout,
    text: SharedString,
}

impl Entry {
    // Between blocks, prefer the closest row, then the closest table cell.
    fn nearest(entries: &[Self], p: gpui::Point<Pixels>) -> Option<&Self> {
        entries.iter().min_by_key(|entry| {
            let b = entry.layout.bounds();
            let dy = (p.y - p.y.clamp(b.top(), b.bottom())).abs();
            let dx = (p.x - p.x.clamp(b.left(), b.right())).abs();
            (dy, dx)
        })
    }

    fn hit(&self, mut p: gpui::Point<Pixels>, by: SelectBy) -> Range<Pos> {
        let layout = &self.layout;
        // GPUI treats the exact bottom of a hard line as a wrap past its end.
        // Hit the middle of the visual row, including at integer pixel boundaries.
        let top = layout.bounds().top();
        let height = layout.line_height();
        p.y = top + height * (((p.y - top) / height).floor() + 0.5);
        let hit = layout.index_for_position(p);
        let (Ok(at) | Err(at)) = hit;
        let bytes = match by {
            SelectBy::Character => {
                let mut caret = at;
                // Snap to the nearer edge of the shaped glyph. Hit-test again
                // rather than stepping a byte into a multi-byte glyph cluster.
                if hit.is_ok()
                    && let Some(left) = layout.position_for_index(at)
                    && let Some(right) = layout.position_for_index(at + 1)
                {
                    let x = if left.y == right.y {
                        left.x
                    } else {
                        layout.bounds().left()
                    };
                    if p.x - x >= (right.x - x) / 2. {
                        p.x = right.x;
                        let (Ok(next) | Err(next)) = layout.index_for_position(p);
                        caret = next;
                    }
                }
                caret..caret
            }
            SelectBy::Word => word_at(&self.text, at),
            SelectBy::Line => {
                let start = self.text[..at].rfind('\n').map_or(0, |i| i + 1);
                let end = self.text[at..]
                    .find('\n')
                    .map_or(self.text.len(), |i| at + i + 1);
                start..end
            }
        };
        let pos = |at| Pos { id: self.id, at };
        pos(bytes.start)..pos(bytes.end)
    }
}

// What a message needs to draw and report selectable text.
#[derive(Clone, Copy)]
struct Select<'a> {
    state: Option<&'a Selection>,
    texts: &'a Rc<RefCell<Vec<Entry>>>,
    row: usize,
}

impl Chat {
    fn begin_selection(&mut self, id: Option<SelId>, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let texts = self.texts.borrow();
        let entry = if let Some(id) = id {
            texts.iter().find(|entry| entry.id == id)
        } else {
            // Text handles its own presses before the event reaches the chat.
            let handled = self
                .selection
                .as_ref()
                .is_some_and(|s| s.dragging.is_some());
            if handled || e.click_count != 1 {
                return;
            }
            let p = e.position;
            Entry::nearest(&texts, p).filter(|entry| {
                let b = entry.layout.bounds();
                (b.left()..=b.right()).contains(&p.x)
                    && if p.y < b.top() {
                        texts.iter().any(|t| t.layout.bounds().bottom() <= p.y)
                    } else {
                        p.y >= b.bottom() && texts.iter().any(|t| t.layout.bounds().top() >= p.y)
                    }
            })
        };
        let Some(entry) = entry else { return };
        let by = match e.click_count {
            2 => SelectBy::Word,
            3.. => SelectBy::Line,
            _ => SelectBy::Character,
        };
        let head = entry.hit(e.position, by);
        if e.modifiers.shift
            && let Some(sel) = &mut self.selection
        {
            sel.head = head;
            sel.dragging = Some(by);
            sel.last_scroll = None;
        } else {
            self.selection = Some(Selection {
                anchor: head.clone(),
                head,
                dragging: Some(by),
                last_scroll: None,
                captured: BTreeMap::new(),
            });
        }
        cx.notify();
    }

    fn clear_selection(&mut self, e: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if e.button == MouseButton::Left && !e.modifiers.shift && self.selection.take().is_some() {
            cx.notify();
        }
    }

    // The pointer's distance beyond the viewport controls speed, but the
    // selection itself must stop at the last visible pixel of a tall block.
    fn selection_y(&self, y: Pixels) -> Pixels {
        let bounds = self.timeline.list.viewport_bounds();
        y.min(bounds.bottom() - gpui::px(1.)).max(bounds.top())
    }

    fn drag_selection(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !e.dragging() {
            return;
        }
        let outside = self.selection_y(e.position.y) != e.position.y;
        let Some(sel) = &mut self.selection else {
            return;
        };
        if outside {
            // Start even if the pointer didn't cross a character boundary.
            if sel.last_scroll.is_none() {
                cx.notify();
            }
        } else {
            sel.last_scroll = None;
            self.extend_selection(e.position, cx);
        }
    }

    fn scroll_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let p = window.mouse_position();
        let past = p.y - self.selection_y(p.y);
        if past == px(0.) {
            return;
        }

        // Re-hit the newly painted edge even when the pointer hasn't moved.
        self.extend_selection(p, cx);
        let Some(sel) = self.selection.as_mut().filter(|s| s.dragging.is_some()) else {
            return;
        };
        if !window.is_window_active() {
            sel.dragging = None;
            return;
        }
        let list = &self.timeline.list;
        let offset = -list.scroll_px_offset_for_scrollbar().y;
        let limit = list.max_offset_for_scrollbar().height;
        let now = Instant::now();
        let dt = sel.last_scroll.map_or(1. / 60., |last| {
            now.duration_since(last).as_secs_f32().min(0.05)
        });
        let speed = (px(160.) + past.abs() * 12.).min(px(1500.));
        let step = speed * dt;
        let delta = if past < px(0.) {
            -step.min(offset)
        } else {
            step.min((limit - offset).max(px(0.)))
        };
        if delta == px(0.) {
            sel.last_scroll = None;
            return;
        }
        sel.last_scroll = Some(now);
        sel.remember(&self.texts.borrow());
        list.scroll_by(delta);
        self.scrollbar.update(cx, scrollbar::ChatScrollbar::flash);
        cx.notify();
    }

    fn extend_selection(&mut self, mut p: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        p.y = self.selection_y(p.y);
        let Some(sel) = &mut self.selection else {
            return;
        };
        let Some(by) = sel.dragging else { return };
        let texts = self.texts.borrow();
        if let Some(entry) = Entry::nearest(&texts, p) {
            let head = entry.hit(p, by);
            if sel.head != head {
                sel.head = head;
                cx.notify();
            }
        }
    }

    fn release(&mut self, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.extend_selection(e.position, cx);
        let Some(sel) = self.selection.as_mut().filter(|s| s.dragging.is_some()) else {
            return;
        };
        sel.dragging = None;
        sel.last_scroll = None;
        sel.remember(&self.texts.borrow());
        let mut picked = String::new();
        for (&id, text) in &sel.captured {
            if let Some(r) = sel.range_in(id, text.len())
                && let Some(part) = text.get(r)
            {
                if !picked.is_empty() {
                    picked.push('\n');
                }
                picked.push_str(part);
            }
        }
        if !picked.is_empty() {
            let item = ClipboardItem::new_string(picked);
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            cx.write_to_primary(item.clone());
            cx.write_to_clipboard(item);
        }
        cx.notify();
    }
}

impl Chat {
    pub fn new(id: String, sender: Sender, cx: &mut Context<Self>) -> Self {
        let timeline = Timeline::new();
        let scrollbar = cx.new(|cx| scrollbar::ChatScrollbar::new(timeline.list.clone(), cx));
        Self {
            id,
            sender,
            timeline,
            scrollbar,
            measured: style::layout(),
            loaded: false,
            has_more: false,
            fetching: false,
            requests: Vec::new(),
            answering: None,
            picks: HashSet::new(),
            answer_inputs: Vec::new(),
            answer_for: SharedString::default(),
            epoch: SharedString::default(),
            elapsed: SharedString::default(),
            copied: None,
            copy_timer: None,
            files: HashMap::new(),
            working: cx.new(|_| WorkingDots::default()),
            look_allowed: false,
            selection: None,
            texts: Rc::default(),
        }
    }

    /// Loaded prompts the daemon can rewind to, newest first: (message id, text, time).
    pub fn rewind_targets(&self) -> Vec<(SharedString, SharedString, SharedString)> {
        self.timeline
            .order
            .iter()
            .rev()
            .map(|key| &self.timeline.rows[key].msg)
            .filter(|msg| {
                msg.kind == "user" && !msg.message_id.is_empty() && !msg.text.trim().is_empty()
            })
            .map(|msg| (msg.message_id.clone(), msg.text.clone(), msg.time.clone()))
            .collect()
    }

    pub fn reload_scroll(&self) -> Value {
        self.timeline.reload_scroll()
    }

    pub fn restore_scroll(&mut self, state: &Value) {
        // AgentTimeline backfills the saved resume cursor before publishing
        // its first history snapshot. Row indices aren't stable until then.
        self.timeline.pending_scroll = state.clone();
    }

    pub fn set_look(&mut self, allowed: bool, cx: &mut Context<Self>) {
        self.look_allowed = allowed;
        let top = self.timeline.list.logical_scroll_top().item_ix;
        for row in self.timeline.rows.values_mut() {
            if row.look.take().is_some() {
                row.document = None;
                if row.index != top {
                    self.timeline.list.splice(row.index..row.index + 1, 1);
                }
            }
        }
        cx.notify();
    }

    pub fn event(&mut self, event: &Value, cx: &mut Context<Self>) {
        match field(event, "type") {
            "history" | "rows" => {
                let history = event["type"] == "history";
                if history {
                    self.loaded = true;
                    self.has_more = event["hasMore"] == true;
                    self.fetching = false;
                }
                let active =
                    (event["running"] == true).then(|| SharedString::new(field(event, "turnId")));
                let changed = active != self.timeline.active;
                self.timeline.active = active;
                self.elapsed = SharedString::new(field(event, "elapsed"));
                if history {
                    self.epoch = SharedString::new(field(event, "epoch"));
                }
                let count = self.timeline.order.len();
                self.timeline.update(array(event, "rows"), history);
                if changed && !history && count > 0 && count == self.timeline.order.len() {
                    self.timeline.relayout_tail();
                    self.timeline.invalidate(self.timeline.order.len());
                }
            }
            "attachment.file" => {
                let key = field(event, "key");
                let Some(file) = self.files.get_mut(key) else {
                    return;
                };
                *file = if let Some(error) = event["error"].as_str() {
                    FileView::Failed(error.into())
                } else if key.starts_with("image:") {
                    FileView::Ready(crate::preview::Preview::inline(
                        field(event, "path").into(),
                        cx,
                    ))
                } else {
                    FileView::Ready(crate::preview::Preview::new(
                        field(event, "path").into(),
                        None,
                        cx,
                    ))
                };
            }
            "plugin.look" => {
                if !self.look_allowed {
                    return;
                }
                let call_id = field(event, "callId");
                let Some(row) = self
                    .timeline
                    .rows
                    .values_mut()
                    .find(|r| r.msg.call_id == call_id)
                else {
                    return;
                };
                if row.msg.running() != (event["running"] == true)
                    || (row.msg.running() && field(event, "command") != row.msg.detail.as_str())
                {
                    return;
                }
                row.look = Some(event.clone());
                row.document = None;
                let index = row.index;
                self.timeline.invalidate(index);
            }
            "permissions" => {
                if self.timeline.at_end() {
                    self.timeline.latest();
                }
                self.timeline.invalidate(self.timeline.order.len());
                let first =
                    |requests: &[Value]| requests.first().map(|r| field(r, "id").to_owned());
                let requests = array(event, "requests").to_vec();
                if first(&requests) != first(&self.requests) {
                    self.picks.clear();
                }
                self.requests = requests;
                self.answering = None;
            }
            "error" => {
                self.fetching = false;
                self.answering = None;
                self.loaded = true;
            }
            _ => return,
        }
        cx.notify();
    }

    fn history_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let bar = div()
            .w_full()
            .h(px(46.))
            .flex()
            .items_center()
            .justify_center();
        if !self.has_more {
            return bar.into_any_element();
        }
        bar.child(
            div()
                .id("older")
                .flex()
                .items_center()
                .gap(space_px(6.))
                .h(px(28.))
                .px(space_px(12.))
                .rounded_full()
                .text_size(text_px(13.))
                .text_color(rgb(if self.fetching { DIM() } else { ACCENT() }))
                .when(!self.fetching, |el| el.child(icon("arrow-up", 13.)))
                .child(if self.fetching {
                    "Loading earlier messages…"
                } else {
                    "Load earlier messages"
                })
                .when(!self.fetching, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(rgb(HOVER())))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fetching = true;
                            this.sender.send(json!({"type":"older", "id":this.id}));
                            cx.notify();
                        }))
                }),
        )
        .into_any_element()
    }

    fn question_body(&self, questions: &[Value], busy: bool, cx: &mut Context<Self>) -> Div {
        let reflow = |this: &mut Self| {
            let end = this.timeline.order.len();
            this.timeline.invalidate(end);
        };
        let mut body = div().flex().flex_col().gap(space_px(12.));
        for (qi, question) in questions.iter().enumerate() {
            let multi = question["multiSelect"] == true;
            let options = array(question, "options");
            let mut list = div().flex().flex_col().gap(space_px(6.));
            for (oi, option) in options.iter().enumerate() {
                let picked = self.picks.contains(&(qi, oi));
                let description = field(option, "description");
                list = list.child(
                    div()
                        .id(SharedString::new(format!("question-{qi}-{oi}")))
                        .flex()
                        .items_start()
                        .gap(space_px(10.))
                        .rounded(radius_px(10.))
                        .border_1()
                        .border_color(rgb(if picked { ACCENT() } else { BORDER() }))
                        .when(picked, |el| el.bg(rgb(SELECTED())))
                        .px(space_px(12.))
                        .py(space_px(9.))
                        .child(
                            div()
                                .mt(px(3.))
                                .text_color(rgb(if picked { ACCENT() } else { DIM() }))
                                .child(match (multi, picked) {
                                    (true, true) => icon("check", 14.),
                                    (true, false) => icon("square", 14.),
                                    (false, true) => icon("circle-dot", 14.),
                                    (false, false) => icon("circle", 14.),
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(space_px(2.))
                                .child(
                                    div()
                                        .text_color(rgb(INK()))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(SharedString::new(field(option, "label"))),
                                )
                                .when(!description.is_empty(), |el| {
                                    el.child(
                                        div()
                                            .text_size(text_px(13.))
                                            .line_height(text_px(19.))
                                            .child(SharedString::new(description)),
                                    )
                                }),
                        )
                        .when(busy, |el| el.opacity(0.55))
                        .when(!busy, |el| {
                            el.cursor_pointer()
                                .hover(|s| s.bg(rgb(if picked { SELECTED() } else { HOVER() })))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.picks.remove(&(qi, oi)) {
                                        if !multi {
                                            this.picks.retain(|(q, _)| *q != qi);
                                        }
                                        this.picks.insert((qi, oi));
                                    }
                                    reflow(this);
                                    cx.notify();
                                }))
                        }),
                );
            }
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space_px(8.))
                    .child(
                        div()
                            .text_size(text_px(15.))
                            .text_color(rgb(INK()))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::new(field(question, "question"))),
                    )
                    .when(!options.is_empty(), |el| el.child(list))
                    .children(self.answer_inputs.get(qi).cloned().flatten().map(|state| {
                        Styled::h(
                            Input::new(&state)
                                .appearance(false)
                                .text_color(rgb(INK()))
                                .text_size(text_px(14.))
                                .bg(rgb(FIELD()))
                                .rounded(radius_px(10.))
                                .border_1()
                                .border_color(rgb(BORDER()))
                                .px(space_px(12.))
                                .py(space_px(6.)),
                            px(68.),
                        )
                    })),
            );
        }
        body
    }

    /// Text fields for questions that take typed answers, rebuilt when a new request shows.
    pub(crate) fn sync_answer_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.requests.first() else {
            return;
        };
        let id = SharedString::new(field(request, "id"));
        if self.answer_for == id {
            return;
        }
        self.answer_for = id;
        let questions = array(request, "questions").to_vec();
        self.answer_inputs = questions
            .iter()
            .map(|question| {
                let typed = array(question, "options").is_empty() || question["allowOther"] == true;
                typed.then(|| {
                    let placeholder = match field(question, "placeholder") {
                        "" if question["allowOther"] == true => "Other…",
                        "" => "Type an answer",
                        text => text,
                    };
                    let state = cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(SharedString::new(placeholder))
                            .multi_line(true)
                            .rows(2)
                    });
                    cx.subscribe(&state, |this, _, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change) {
                            let end = this.timeline.order.len();
                            this.timeline.invalidate(end);
                            cx.notify();
                        }
                    })
                    .detach();
                    state
                })
            })
            .collect();
    }

    /// Mirrors the web card's `buildQuestionFormAnswers`; `None` while a required question is open.
    fn question_answers(&self, questions: &[Value], cx: &gpui::App) -> Option<Value> {
        let mut answers = serde_json::Map::new();
        for (qi, question) in questions.iter().enumerate() {
            let options = array(question, "options");
            let mut labels: Vec<String> = options
                .iter()
                .enumerate()
                .filter(|(oi, _)| self.picks.contains(&(qi, *oi)))
                .map(|(_, option)| field(option, "label").to_owned())
                .collect();
            let allow_empty = question["allowEmpty"] == true;
            let header = field(question, "header");
            let typed = self
                .answer_inputs
                .get(qi)
                .cloned()
                .flatten()
                .map(|state| state.read(cx).value().trim().to_owned())
                .filter(|text| !text.is_empty());
            if let Some(text) = typed {
                if question["multiSelect"] == true {
                    labels.push(text);
                    answers.insert(header.into(), Value::String(labels.join(", ")));
                } else {
                    answers.insert(header.into(), Value::String(text));
                }
            } else if allow_empty && options.is_empty() {
                answers.insert(header.into(), Value::String(String::new()));
            } else if !labels.is_empty() {
                answers.insert(header.into(), Value::String(labels.join(", ")));
            } else if !allow_empty {
                return None;
            }
        }
        Some(Value::Object(answers))
    }

    fn asking(&self) -> Option<&Value> {
        self.requests
            .first()
            .filter(|request| !array(request, "questions").is_empty())
    }

    fn permission(&self, request: &Value, cx: &mut Context<Self>) -> Div {
        let request_id = SharedString::new(field(request, "id"));
        let busy = self.answering.is_some();
        let questions = array(request, "questions");
        let answers = if questions.is_empty() {
            None
        } else {
            self.question_answers(questions, cx)
        };
        let actions: Vec<Value> = if questions.is_empty() {
            array(request, "actions").to_vec()
        } else {
            let dismiss_submits = questions
                .iter()
                .all(|q| q["allowEmpty"] == true && array(q, "options").is_empty());
            let dismiss = questions
                .iter()
                .map(|q| field(q, "dismissLabel"))
                .find(|label| !label.is_empty())
                .unwrap_or("Dismiss");
            vec![
                json!({"id":"", "label":"Submit", "behavior":"allow", "variant":"primary"}),
                json!({"id":"", "label":dismiss, "behavior":if dismiss_submits {"allow"} else {"deny"}, "dismiss":true}),
            ]
        };
        let title = if questions.is_empty() {
            field(request, "title")
        } else {
            ""
        };
        let detail = if questions.is_empty() {
            field(request, "detail")
        } else {
            ""
        };
        let description = if questions.is_empty() {
            field(request, "description")
        } else {
            ""
        };
        let body = (!questions.is_empty()).then(|| self.question_body(questions, busy, cx));
        let buttons = actions.iter().enumerate().map(|(index, action)| {
            let key = request_id.clone();
            let action_id = SharedString::new(field(action, "id"));
            let allow = action["behavior"] == "allow";
            let submit = if allow && !questions.is_empty() {
                answers.clone()
            } else {
                None
            };
            let unanswered = allow && !questions.is_empty() && submit.is_none();
            let busy = busy || unanswered;
            let primary = action["variant"] == "primary";
            div()
                .id(SharedString::new(format!("permission-action-{index}")))
                .flex()
                .items_center()
                .gap(space_px(6.))
                .rounded(radius_px(8.))
                .px(space_px(14.))
                .min_h(px(32.))
                .font_weight(FontWeight::MEDIUM)
                .map(|el| {
                    // The primary choice is the inverse of the page; the rest stay quiet.
                    if primary {
                        el.bg(rgb(INK())).text_color(rgb(style::SIDE()))
                    } else {
                        el.border_1()
                            .border_color(rgb(BORDER()))
                            .text_color(rgb(INK()))
                    }
                })
                .child(if allow && action["dismiss"] != true {
                    icon("check", 14.)
                } else {
                    icon("x", 14.)
                })
                .child(SharedString::new(field(action, "label")))
                .when(busy, |el| el.opacity(0.5))
                .when(!busy, |el| {
                    el.cursor_pointer()
                        .hover(move |s| {
                            if primary {
                                s.opacity(0.88)
                            } else {
                                s.bg(rgb(HOVER()))
                            }
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.answering.is_some()
                                || !this.requests.iter().any(|r| field(r, "id") == key.as_str())
                            {
                                return;
                            }
                            this.answering = Some(key.clone());
                            let mut command = json!({
                                "type":"permission", "id":this.id, "requestId":key,
                                "allow":allow, "selectedActionId":action_id,
                            });
                            if let Some(answers) = &submit {
                                command["answers"] = answers.clone();
                            }
                            this.sender.send(command);
                            cx.notify();
                        }))
                })
        });
        div()
            .mt(space_px(16.))
            .p(space_px(16.))
            .w_full()
            .min_w_0()
            .rounded(radius_px(14.))
            .border_1()
            .border_color(rgb(BORDER()))
            .bg(rgb(PANEL()))
            .shadow_sm()
            .flex()
            .flex_col()
            .gap(space_px(10.))
            .text_size(text_px(14.))
            .line_height(text_px(21.))
            .text_color(rgb(MUTED()))
            .children(body)
            .when(questions.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space_px(8.))
                        .text_size(text_px(15.))
                        .text_color(rgb(INK()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(icon("shield-check", 16.).text_color(rgb(ACCENT())))
                        .child(SharedString::new(if title.is_empty() {
                            "Permission required"
                        } else {
                            title
                        })),
                )
            })
            .when(!description.is_empty(), |el| {
                el.child(SharedString::new(description))
            })
            .when(!detail.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(text_px(12.))
                        .line_height(text_px(16.))
                        .text_color(rgb(DIM()))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Input"),
                )
                .child(
                    div()
                        .id("permission-detail")
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .bg(rgb(FIELD()))
                        .rounded(radius_px(8.))
                        .px(space_px(12.))
                        .py(space_px(10.))
                        .font_family(mono())
                        .text_color(rgb(INK()))
                        .text_size(text_px(12.))
                        .line_height(text_px(18.5))
                        .child(SharedString::new(detail)),
                )
            })
            .when(questions.is_empty(), |el| {
                el.child("How would you like to proceed?")
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space_px(8.))
                    .pt(space_px(2.))
                    .children(buttons)
                    .when(self.requests.len() > 1, |el| {
                        el.child(
                            div()
                                .text_size(text_px(13.))
                                .text_color(rgb(DIM()))
                                .child(format!("{} requests", self.requests.len())),
                        )
                    })
                    .when(busy, |el| {
                        el.child(
                            div()
                                .text_size(text_px(13.))
                                .text_color(rgb(DIM()))
                                .child("Sending…"),
                        )
                    }),
            )
    }

    fn copy(&self, key: SharedString, cx: &mut Context<Self>) -> Stateful<Div> {
        let copied = self.copied.as_ref() == Some(&key);
        action("copy-message")
            .child(if copied {
                icon("check", 14.)
            } else {
                icon("copy", 14.)
            })
            .tooltip(|w, cx| Tooltip::new("Copy message").build(w, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                let Some(row) = this.timeline.rows.get(&key) else {
                    return;
                };
                cx.write_to_clipboard(ClipboardItem::new_string(row.msg.text.to_string()));
                this.copied = Some(key.clone());
                this.copy_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.copied = None;
                        cx.notify();
                    });
                }));
                cx.notify();
            }))
    }

    fn fork(&self, boundary: Option<u64>, cx: &mut Context<Self>) -> Stateful<Div> {
        action("fork-turn")
            .child(icon("split", 14.))
            .tooltip(|w, cx| Tooltip::new("Fork into a new chat").build(w, cx))
            .on_click(cx.listener(move |this, _, _, _| {
                let mut command = json!({"type":"forkTurn", "id":this.id});
                if let Some(seq) = boundary {
                    command["boundaryCursor"] = json!({"epoch":this.epoch, "seq":seq});
                }
                this.sender.send(command);
            }))
    }

    fn footer(&self, key: &SharedString, cx: &mut Context<Self>) -> Div {
        let msg = &self.timeline.rows[key].msg;
        let mut bar = footer_bar();
        if msg.kind == "assistant" {
            bar = bar
                .child(self.copy(key.clone(), cx).ml(space_px(-6.)))
                .child(self.fork(Some(msg.end), cx));
        }
        if !msg.metrics.is_empty() {
            let id = key.clone();
            let chat = cx.entity().downgrade();
            bar = bar.child(
                action("turn-stats")
                    .child(icon("chart-no-axes-column", 14.))
                    .tooltip(move |w, cx| {
                        let chat = chat.clone();
                        let id = id.clone();
                        Tooltip::element(move |_, cx| {
                            let mut panel = div()
                                .min_w(px(220.))
                                .p(space_px(8.))
                                .flex()
                                .flex_col()
                                .gap(space_px(8.))
                                .text_size(text_px(13.))
                                .text_color(rgb(INK()))
                                .child(div().font_weight(FontWeight::SEMIBOLD).child("Turn stats"));
                            if let Some(chat) = chat.upgrade()
                                && let Some(row) = chat.read(cx).timeline.rows.get(&id)
                            {
                                for metric in &row.msg.metrics {
                                    panel = panel.child(
                                        div().text_color(rgb(MUTED())).child(metric.clone()),
                                    );
                                }
                            }
                            panel
                        })
                        .build(w, cx)
                    }),
            );
        }
        if msg.duration.is_empty() {
            return bar.child(msg.time.clone());
        }
        bar.child(
            div()
                .relative()
                .group("duration")
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .group_hover("duration", |s| s.opacity(0.))
                        .child(format!("Worked for {}", msg.duration)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(0.)
                        .group_hover("duration", |s| s.opacity(1.))
                        .child(msg.time.clone()),
                ),
        )
    }

    fn item(&mut self, index: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let last = index == self.timeline.order.len();
        // Let flex shrink the column in narrow panes. With a percentage width
        // and max-width, GPUI can measure long rows at one character per line.
        let mut column = div().w(px(804.)).min_w_0().flex().flex_col();
        if index == 0 {
            column = column.child(self.history_button(cx));
        } else {
            let row = self.timeline.row(index);
            let key = self.timeline.order[index - 1].clone();
            let turn = row.msg.turn;
            let finished = self.timeline.footers.get(&turn) == Some(&index);
            let mut nested = false;
            if let Some(fold) = self.timeline.folds.get(&turn)
                && (fold.first..fold.reply).contains(&index)
                && !row.msg.trigger
            {
                let host = self.timeline.row(fold.first);
                nested = host.show_work;
                if fold.first == index {
                    let id = key.clone();
                    column = column.child(
                        div().flex().py(space_px(4.)).child(
                            div()
                                .id("summary")
                                .h(px(30.))
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(space_px(8.))
                                .ml(space_px(-10.))
                                .px(space_px(10.))
                                .rounded(radius_px(8.))
                                .text_size(text_px(14.))
                                .text_color(rgb(MUTED()))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(INK())))
                                .child(icon("list-tree", 14.))
                                .child(div().min_w_0().truncate().child(fold.label.clone()))
                                .child(
                                    icon(
                                        if nested {
                                            "chevron-down"
                                        } else {
                                            "chevron-right"
                                        },
                                        14.,
                                    )
                                    .text_color(rgb(DIM())),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let Some(row) = this.timeline.rows.get_mut(&id) else {
                                        return;
                                    };
                                    row.show_work = !row.show_work;
                                    let Some(fold) = this.timeline.folds.get(&row.msg.turn) else {
                                        return;
                                    };
                                    this.timeline.invalidate_work(fold.first..fold.reply);
                                    cx.notify();
                                })),
                        ),
                    );
                }
                if !nested {
                    return wrap_column(column).id(key).into_any_element();
                }
            }
            if row.msg.kind == "user" {
                if !row.msg.files.is_empty() {
                    let mut strip = div()
                        .flex()
                        .w_full()
                        .flex_wrap()
                        .justify_end()
                        .gap(space_px(8.))
                        .py(space_px(8.));
                    for (ix, file) in row.msg.files.iter().enumerate() {
                        let id = field(file, "id");
                        let name = field(file, "fileName").to_owned();
                        if !self.files.contains_key(id)
                            && file["size"]
                                .as_u64()
                                .is_some_and(|n| n > 0 && n <= 8 * 1024 * 1024)
                        {
                            self.files.insert(id.into(), FileView::Loading);
                            self.sender.send(json!({"type":"attachment.fetch","id":self.id,"key":id,"file":file}));
                        }
                        if let Some(FileView::Ready(view)) = self.files.get(id) {
                            strip = strip.child(view.clone());
                            continue;
                        }
                        let label = match self.files.get(id) {
                            Some(FileView::Failed(err)) => format!("Retry · {err}"),
                            Some(FileView::Loading) => "Loading…".into(),
                            _ => "Preview file".into(),
                        };
                        let reference = file.clone();
                        strip = strip.child(
                            div()
                                .id(("attachment", ix))
                                .h(px(60.))
                                .w(px(206.))
                                .flex_shrink()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(space_px(10.))
                                .px(space_px(12.))
                                .bg(rgb(PANEL()))
                                .border_1()
                                .border_color(rgb(LINE()))
                                .rounded(radius_px(12.))
                                .child(icon("file", 18.).flex_none().text_color(rgb(DIM())))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(space_px(2.))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(text_px(13.))
                                                .line_height(text_px(18.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(name),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(text_px(12.))
                                                .line_height(text_px(16.))
                                                .text_color(rgb(DIM()))
                                                .child(label),
                                        ),
                                )
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(HOVER())))
                            .on_click(cx.listener(move|s,_,_,c|{
                                let id=field(&reference,"id");
                                if matches!(s.files.get(id),Some(FileView::Loading)){return;}
                                s.files.insert(id.into(),FileView::Loading);
                                s.sender.send(json!({"type":"attachment.fetch","id":s.id,"key":id,"file":reference}));
                                c.notify();
                            })),
                        );
                    }
                    column = column.child(strip.pl(space_px(48.)));
                }
                // Prompts sit right of a reading gutter so a turn's start is
                // visible at a glance, even in narrow panes.
                column = column.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_end()
                        .pl(space_px(48.))
                        .pt(space_px(8.))
                        .pb(space_px(8.))
                        .when(!row.msg.text.is_empty(), |s| {
                            s.child(
                                div()
                                    .min_w_0()
                                    .max_w_full()
                                    .bg(rgb(BUBBLE()))
                                    .border_1()
                                    .border_color(rgb(LINE()))
                                    .rounded(radius_px(18.))
                                    .rounded_tr(radius_px(6.))
                                    .px(space_px(16.))
                                    .py(space_px(10.))
                                    .text_size(text_px(15.))
                                    .line_height(text_px(21.))
                                    .text_color(rgb(INK()))
                                    .when_else(
                                        row.msg.parts.is_empty(),
                                        |d| d.child(row.msg.text.clone()),
                                        |d| {
                                            d.child(crate::composer::sent_pills(
                                                &row.msg.parts,
                                                |id| match self.files.get(id) {
                                                    Some(FileView::Ready(view)) => {
                                                        Some(view.clone())
                                                    }
                                                    _ => None,
                                                },
                                            ))
                                        },
                                    ),
                            )
                        })
                        .child(
                            div()
                                .mt(space_px(4.))
                                .h(px(26.))
                                .flex()
                                .items_center()
                                .gap(space_px(4.))
                                .text_size(text_px(12.))
                                .line_height(text_px(18.))
                                .text_color(rgb(DIM()))
                                .child(row.msg.time.clone())
                                .child(self.copy(key.clone(), cx).mr(space_px(-6.))),
                        ),
                );
            } else {
                let body = self.message(&key, cx);
                column = column.child(body.when(nested, |el| {
                    el.border_l_2().border_color(rgb(LINE())).pl(space_px(16.))
                }));
            }
            if finished {
                column = column.child(
                    self.footer(&key, cx)
                        .when(!last, |bar| bar.mb(space_px(32.))),
                );
            }
        }
        if last {
            if self.timeline.active.is_some() {
                column = column.child(
                    footer_bar()
                        .child(self.working.clone())
                        .child(self.fork(None, cx))
                        .child(self.elapsed.clone()),
                );
            }
            if let Some(request) = self.requests.first() {
                column = column.child(self.permission(request, cx));
            }
            column = column.pb(space_px(32.));
        }
        let wrapper = wrap_column(column);
        if index == 0 {
            wrapper.id("history").into_any_element()
        } else {
            wrapper
                .id(self.timeline.order[index - 1].clone())
                .into_any_element()
        }
    }

    fn message(&mut self, key: &SharedString, cx: &mut Context<Self>) -> Div {
        let row = self.timeline.rows.get_mut(key).unwrap();
        let mut media = Media {
            id: &self.id,
            sender: &self.sender,
            files: &mut self.files,
        };
        if row.msg.is_tool() {
            let selection = Select {
                state: self.selection.as_ref(),
                texts: &self.texts,
                row: row.index,
            };
            return tools::render(
                row,
                key,
                &mut media,
                self.look_allowed,
                !self.requests.is_empty(),
                selection,
                cx,
            );
        }
        let open = row.open();
        let selection = Select {
            state: self.selection.as_ref(),
            texts: &self.texts,
            row: row.index,
        };
        let msg = &row.msg;
        let card = msg.kind == "thought";
        if open && row.document.is_none() {
            let mut doc = match msg.kind.as_str() {
                "system" => Document::plain(msg.text.clone()),
                "assistant" => parse_markdown(&msg.text, true),
                _ => markdown(&msg.text),
            };
            doc.highlight(key.clone(), cx);
            row.document = Some(doc);
        }
        let system = msg.kind == "system";
        let mut body = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .pt(space_px(if card { 6. } else { 12. }))
            .when(system, |el| {
                el.text_color(rgb(if msg.status == "error" {
                    RED()
                } else {
                    MUTED()
                }))
                .text_size(text_px(14.))
            });
        if card {
            body = body.child(thought_header(key.clone(), open, cx));
        }
        if open && let Some(document) = &row.document {
            body = body.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(space_px(14.))
                    .cursor_text()
                    .when(card, |el| {
                        // A quiet rail instead of a card: reasoning reads as an aside.
                        el.mt(space_px(4.))
                            .border_l_2()
                            .border_color(rgb(LINE()))
                            .pl(space_px(14.))
                            .py(space_px(2.))
                            .gap(space_px(8.))
                            .text_size(text_px(14.))
                            .line_height(text_px(21.))
                            .text_color(rgb(MUTED()))
                    })
                    .children(
                        document
                            .blocks
                            .iter()
                            .enumerate()
                            .map(|(i, b)| b.render(i, selection, &mut media, cx)),
                    ),
            );
        }
        body
    }
}

fn wrap_column(column: Div) -> Div {
    div()
        .w_full()
        .flex()
        .justify_center()
        .pl(space_px(24.))
        .pr(space_px(32.))
        .child(column)
}

fn footer_bar() -> Div {
    div()
        .w_full()
        .mt(space_px(16.))
        .h(px(26.))
        .flex()
        .items_center()
        .gap(space_px(6.))
        .text_size(text_px(12.))
        .line_height(text_px(18.))
        .text_color(rgb(DIM()))
}

fn action(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(26.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius_px(7.))
        .cursor_pointer()
        .text_color(rgb(DIM()))
        .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(INK())))
}

fn summarize_work<'a>(messages: impl Iterator<Item = &'a Message>) -> Option<SharedString> {
    let mut reads = HashSet::new();
    let mut edits = HashSet::new();
    let (mut commands, mut searches, mut others) = (0, 0, 0);
    let mut replies = false;
    for msg in messages {
        match msg.kind.as_str() {
            "assistant" => replies = true,
            "tool" | "diff" => match msg.tool_type.as_str() {
                "read" => {
                    reads.insert(msg.file.as_str());
                }
                "edit" | "write" => {
                    edits.insert(msg.file.as_str());
                }
                "shell" => commands += 1,
                "search" => searches += 1,
                _ if matches!(msg.tool.as_str(), "web_search" | "llm_context") => searches += 1,
                _ => others += 1,
            },
            _ => {}
        }
    }
    let mut parts = Vec::new();
    for (n, verb, noun, plural) in [
        (edits.len(), "edited", "file", "files"),
        (commands, "ran", "command", "commands"),
        (reads.len(), "read", "file", "files"),
        (searches, "ran", "search", "searches"),
        (others, "used", "other tool", "other tools"),
    ] {
        if n > 0 {
            parts.push(format!("{verb} {n} {}", if n == 1 { noun } else { plural }));
        }
    }
    if parts.is_empty() {
        return replies.then(|| "Turn details".into());
    }
    parts[0][..1].make_ascii_uppercase();
    let last = parts.pop().unwrap();
    Some(
        match parts.len() {
            0 => last,
            1 => format!("{} and {last}", parts[0]),
            _ => format!("{}, and {last}", parts.join(", ")),
        }
        .into(),
    )
}

impl Chat {
    fn outline(&self, cx: &mut Context<Self>) -> Div {
        let timeline = &self.timeline;
        let marks = &timeline.marks;
        let rail = div()
            .absolute()
            .top(px(4.))
            .bottom(px(4.))
            .right(px(scrollbar::TRACK_WIDTH))
            .w(px(20.));
        let Some(first) = marks
            .iter()
            .position(|&i| timeline.row(i).msg.kind == "user")
        else {
            return rail;
        };
        let marks = &marks[first..];
        let top = timeline.outline_top();
        let active = marks.iter().rev().find(|&&i| {
            i <= top
                && timeline.row(i).msg.kind == "user"
                && timeline.list.max_offset_for_scrollbar().height > px(0.)
        });
        rail.children(marks.iter().map(|&index| {
            let msg = &timeline.row(index).msg;
            let prompt = msg.kind == "user";
            let current = active == Some(&index);
            let width = if !prompt {
                6.
            } else if current {
                14.
            } else {
                10.
            };
            let offset = timeline.mark_offset(marks[0], index);
            let target = timeline
                .folds
                .get(&msg.turn)
                .filter(|fold| !prompt && !timeline.row(fold.first).show_work)
                .map_or(index, |fold| fold.reply);
            let preview = msg.text.clone();
            div()
                .id(("mark", index))
                .group("mark")
                .absolute()
                .top(relative(offset))
                .mt(space_px(-4.))
                .h(px(8.))
                .w_full()
                .flex()
                .items_center()
                .justify_end()
                .pr(space_px(2.))
                .cursor_pointer()
                .child(
                    div()
                        .rounded_full()
                        .h(px(2.))
                        .w(px(width))
                        .bg(if !prompt {
                            rgb(BORDER()).into()
                        } else if current {
                            rgb(ACCENT()).into()
                        } else {
                            gpui::Hsla::from(rgb(ACCENT())).opacity(0.5)
                        })
                        .group_hover("mark", |s| {
                            s.w(px(width + 4.))
                                .bg(rgb(if prompt { ACCENT() } else { MUTED() }))
                        }),
                )
                .when(prompt, |el| {
                    el.tooltip(move |w, cx| {
                        Tooltip::new(preview.chars().take(96).collect::<String>())
                            .max_w(px(260.))
                            .build(w, cx)
                    })
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.timeline.list.scroll_to(ListOffset {
                        item_ix: target,
                        offset_in_item: px(0.),
                    });
                    this.scrollbar.update(cx, scrollbar::ChatScrollbar::flash);
                    cx.notify();
                }))
        }))
    }
}

/// A chat's pending question form drawn outside the chat, e.g. on a Projects card.
pub struct AskView {
    chat: gpui::Entity<Chat>,
    _watch: gpui::Subscription,
}

impl AskView {
    pub fn new(chat: gpui::Entity<Chat>, cx: &mut Context<Self>) -> Self {
        let _watch = cx.observe(&chat, |_, _, cx| cx.notify());
        Self { chat, _watch }
    }

    pub fn pending(&self, cx: &gpui::App) -> bool {
        self.chat.read(cx).asking().is_some()
    }
}

impl Render for AskView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.chat
            .update(cx, |chat, cx| {
                let request = chat.asking()?.clone();
                Some(chat.permission(&request, cx))
            })
            .unwrap_or_else(div)
    }
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_answer_inputs(window, cx);
        let state = &self.timeline.list;
        let following = self.timeline.at_end();
        let viewport = state.viewport_bounds().size;
        // A pixel offset inside a long message can be past its end after
        // rewrapping on a wider monitor. Keep the reader in the same message.
        let reader = if following {
            None
        } else {
            let top = state.logical_scroll_top();
            state
                .bounds_for_item(top.item_ix)
                .filter(|item| item.size.height > top.offset_in_item && top.offset_in_item > px(0.))
                .map(|item| (top.item_ix, top.offset_in_item / item.size.height))
        };
        // A full-width chat can change type size without changing list width.
        // A design reload also changes spacing and the colors parsed into documents.
        // A light/dark switch bumps the layout epoch too: drop every cached color.
        let layout = style::layout();
        if self.measured != layout {
            for row in self.timeline.rows.values_mut() {
                row.document = None;
                row.tools.clear_preview();
            }
            let mut anchor = state.logical_scroll_top();
            anchor.offset_in_item *= layout.scale / self.measured.scale;
            state.reset(state.item_count());
            state.scroll_to(anchor);
            self.measured = layout;
        }
        self.texts.borrow_mut().clear();
        let dragging = self
            .selection
            .as_ref()
            .is_some_and(|s| s.dragging.is_some());
        if dragging {
            cx.on_next_frame(window, Self::scroll_selection);
        }
        let outline = self.outline(cx);
        // Top alignment keeps short chats at the top. While following, lay
        // out backwards from the end on every frame, including viewport-only
        // changes and streaming text that grows taller than the viewport.
        if following {
            self.timeline.latest();
        }
        div()
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(Self::clear_selection))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e, _, cx| this.begin_selection(None, e, cx)),
            )
            .on_mouse_down_out(cx.listener(Self::clear_selection))
            .when(dragging, |el| {
                let drag = cx.listener(Self::drag_selection);
                el.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                                if phase.capture() {
                                    drag(e, w, cx);
                                }
                            });
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .text_size(text_px(15.))
            .line_height(text_px(23.))
            .text_color(rgb(INK()))
            .child(list(state.clone(), cx.processor(Self::item)).size_full())
            .when(
                self.timeline.order.is_empty() && !self.has_more && !self.loaded,
                |el| {
                    el.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(text_px(14.))
                            .text_color(rgb(MUTED()))
                            .child("Loading conversation…"),
                    )
                },
            )
            .on_children_prepainted(cx.processor(move |this, _, window, cx| {
                let timeline = &mut this.timeline;
                let state = &timeline.list;
                let resized = viewport.width != state.viewport_bounds().size.width;
                let mut adjusted = false;
                if resized
                    && let Some((item_ix, fraction)) = reader
                    && state.logical_scroll_top().item_ix == item_ix
                    && let Some(bounds) = state.bounds_for_item(item_ix)
                {
                    let offset_in_item = bounds.size.height * fraction;
                    if offset_in_item != state.logical_scroll_top().offset_in_item {
                        state.scroll_to(ListOffset {
                            item_ix,
                            offset_in_item,
                        });
                        adjusted = true;
                    }
                }
                timeline.finish_layout(following);
                if adjusted || (!following && timeline.following) {
                    // The viewport grew or content shrank under a reader.
                    cx.on_next_frame(window, |_, _, cx| cx.notify());
                }
            }))
            .id("chat-viewport")
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if *inside {
                    this.scrollbar.update(cx, scrollbar::ChatScrollbar::flash);
                }
            }))
            .child(self.scrollbar.clone())
            .child(outline)
            .when(!following && !self.timeline.order.is_empty(), |el| {
                el.child(
                    div()
                        .absolute()
                        .bottom(px(16.))
                        .left(relative(0.5))
                        .ml(px(-17.))
                        .child(style::reveal(
                            "latest-reveal",
                            div().relative().child(
                                div()
                                    .id("latest")
                                    .size(px(34.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(rgb(PANEL()))
                                    .border_1()
                                    .border_color(rgb(BORDER()))
                                    .rounded_full()
                                    .shadow_md()
                                    .cursor_pointer()
                                    .text_color(rgb(MUTED()))
                                    .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(INK())))
                                    .child(icon("arrow-down", 16.))
                                    .tooltip(|w, cx| Tooltip::new("Scroll to bottom").build(w, cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.timeline.latest();
                                        this.scrollbar.update(cx, scrollbar::ChatScrollbar::flash);
                                        cx.notify();
                                    })),
                            ),
                        )),
                )
            })
    }
}

pub(crate) fn duration(ms: f64) -> String {
    if ms < 1000. {
        format!("{ms:.0}ms")
    } else if ms < 60_000. {
        format!("{:.1}s", ms / 1000.)
    } else {
        format!("{}m {}s", ms as u64 / 60_000, ms as u64 / 1000 % 60)
    }
}

fn thought_header(key: SharedString, open: bool, cx: &mut Context<Chat>) -> impl IntoElement {
    let toggle = div()
        .id("toggle")
        .flex()
        .items_center()
        .gap(space_px(8.))
        .h(px(30.))
        .ml(space_px(-10.))
        .px(space_px(10.))
        .rounded(radius_px(8.))
        .cursor_pointer()
        .text_size(text_px(14.))
        .line_height(text_px(20.))
        .text_color(rgb(MUTED()))
        .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(INK())))
        .child(icon("brain", 14.))
        .child("Thinking")
        .child(
            icon(
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                14.,
            )
            .text_color(rgb(DIM())),
        )
        .on_click(cx.listener(move |chat, _, _, cx| {
            if let Some(row) = chat.timeline.rows.get_mut(&key) {
                row.expanded = Some(!open);
                if !row.open() {
                    row.document = None;
                }
                let index = row.index;
                chat.timeline.invalidate(index);
                cx.notify();
            }
        }));
    div().flex().child(toggle)
}

type Spans = Vec<(Range<usize>, HighlightStyle)>;

fn foreground(color: u32) -> HighlightStyle {
    HighlightStyle {
        color: Some(rgb(color).into()),
        ..Default::default()
    }
}

#[derive(Default)]
struct RichText {
    text: SharedString,
    spans: Spans,
    links: Vec<(Range<usize>, SharedString)>,
}

impl RichText {
    fn render(&self, block: (usize, usize), select: Select, cx: &mut Context<Chat>) -> AnyElement {
        let id = (select.row, block.0, block.1);
        let range = select
            .state
            .and_then(|s| s.range_in(id, self.text.len()))
            .filter(|r| self.text.is_char_boundary(r.start) && self.text.is_char_boundary(r.end));
        let styled = StyledText::new(self.text.clone());
        let layout = styled.layout().clone();
        let text = match range {
            Some(range) => {
                let marked = HighlightStyle {
                    background_color: Some(rgba((ACCENT() << 8) | 0x48).into()),
                    ..Default::default()
                };
                let spans: Vec<_> =
                    combine_highlights(self.spans.iter().cloned(), [(range, marked)]).collect();
                styled.with_highlights(spans)
            }
            None => styled.with_highlights(self.spans.iter().cloned()),
        };
        let body = if self.links.is_empty() {
            text.into_any_element()
        } else {
            let (ranges, urls): (Vec<_>, Vec<_>) = self.links.iter().cloned().unzip();
            InteractiveText::new(("link", id.1 * 4096 + id.2), text)
                .on_click(ranges, move |i, _, cx| {
                    cx.open_url(&urls[i]);
                })
                .into_any_element()
        };
        let texts = select.texts.clone();
        let entry = Entry {
            id,
            layout,
            text: self.text.clone(),
        };
        div()
            .relative()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e, _, cx| this.begin_selection(Some(id), e, cx)),
            )
            .child(body)
            .child(
                // The virtual list also builds rows for measurement. Only
                // register painted layouts, in the order they appear on screen.
                gpui::canvas(
                    |_, _, _| (),
                    move |_, _, _, _| texts.borrow_mut().push(entry),
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}

fn word_at(text: &str, at: usize) -> Range<usize> {
    let Some(first) = text[at..].chars().next() else {
        return at..at;
    };
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let same = |c: char| {
        if word(first) {
            word(c)
        } else {
            c == first && c != '\n'
        }
    };
    let start = text[..at].trim_end_matches(same).len();
    let end = text.len() - text[at + first.len_utf8()..].trim_start_matches(same).len();
    start..end
}

#[derive(Default)]
struct Inline {
    text: String,
    spans: Spans,
    links: Vec<(Range<usize>, SharedString)>,
}

impl Inline {
    fn push(&mut self, text: &str, style: HighlightStyle) {
        let start = self.text.len();
        self.text.push_str(text);
        if start != self.text.len() && style != HighlightStyle::default() {
            self.spans.push((start..self.text.len(), style));
        }
    }

    fn take(&mut self) -> RichText {
        RichText {
            text: mem::take(&mut self.text).into(),
            spans: mem::take(&mut self.spans),
            links: mem::take(&mut self.links),
        }
    }
}

enum Block {
    Prose {
        body: RichText,
        heading: u8,
        indent: usize,
        quote: bool,
    },
    Code {
        label: SharedString,
        language: SharedString,
        body: RichText,
        source: SharedString,
    },
    Table(Vec<Vec<RichText>>),
    Images(Vec<SharedString>),
    Visual(visual::Figure),
    Rule,
}

impl Block {
    fn render(
        &self,
        index: usize,
        selection: Select,
        media: &mut Media,
        cx: &mut Context<Chat>,
    ) -> AnyElement {
        match self {
            Self::Images(images) => media.gallery(index, images, cx).into_any_element(),
            Self::Visual(figure) => figure.card(index),
            Self::Prose {
                body,
                heading,
                indent,
                quote,
            } => div()
                .min_w_0()
                .w_full()
                .when(*indent > 0, |el| {
                    el.pl(space_px(16. * (*indent).min(8) as f32))
                })
                .when(*quote, |el| {
                    el.border_l_2()
                        .border_color(rgb(BORDER()))
                        .pl(space_px(14.))
                        .text_color(rgb(MUTED()))
                })
                .when(*heading > 0, |el| {
                    let size = match heading {
                        1 => 21.,
                        2 => 18.,
                        _ => 16.,
                    };
                    el.text_size(text_px(size))
                        .line_height(text_px(size + 7.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(INK()))
                        .when(*heading <= 2, |el| el.pt(space_px(6.)))
                })
                .child(body.render((index, 0), selection, cx))
                .into_any_element(),
            Self::Code {
                label,
                body,
                source,
                ..
            } => div()
                .id(("code", index))
                .w_full()
                .min_w_0()
                .rounded(radius_px(10.))
                .overflow_hidden()
                .border_1()
                .border_color(rgb(LINE()))
                .bg(rgb(PANEL()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(30.))
                        .pl(space_px(12.))
                        .pr(space_px(6.))
                        .border_b_1()
                        .border_color(rgb(LINE()))
                        .text_size(text_px(12.))
                        .line_height(text_px(16.))
                        .text_color(rgb(DIM()))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .child(Clipboard::new("copy-code").value(source.clone())),
                )
                .child(
                    div()
                        .px(space_px(12.))
                        .py(space_px(10.))
                        .w_full()
                        .font_family(mono())
                        .text_size(text_px(13.))
                        .line_height(text_px(20.))
                        .text_color(rgb(INK()))
                        .child(body.render((index, 0), selection, cx)),
                )
                .into_any_element(),
            Self::Rule => div()
                .my(space_px(4.))
                .h_px()
                .w_full()
                .bg(rgb(LINE()))
                .into_any_element(),
            Self::Table(rows) => div()
                .id(("table", index))
                .overflow_x_scroll()
                .w_full()
                .border_1()
                .border_color(rgb(LINE()))
                .rounded(radius_px(10.))
                .children(rows.iter().enumerate().map(|(i, row)| {
                    div()
                        .id(i)
                        .flex()
                        .min_w(px(108. * row.len() as f32))
                        .text_size(text_px(13.))
                        .line_height(text_px(19.))
                        .when(i == 0, |el| {
                            el.bg(rgb(FIELD()))
                                .text_color(rgb(INK()))
                                .font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(i > 0, |el| el.border_t_1().border_color(rgb(LINE())))
                        .children(row.iter().enumerate().map(|(j, cell)| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(space_px(10.))
                                .py(space_px(6.))
                                .child(cell.render((index, i * 64 + j + 1), selection, cx))
                        }))
                }))
                .into_any_element(),
        }
    }
}

#[derive(Default)]
struct Document {
    blocks: Vec<Block>,
    cards: Vec<tools::Card>,
    highlight_task: Option<Task<()>>,
}

impl Document {
    fn plain(text: SharedString) -> Self {
        let mut doc = Self::default();
        doc.blocks.push(Block::Prose {
            body: RichText {
                text,
                ..Default::default()
            },
            heading: 0,
            indent: 0,
            quote: false,
        });
        doc
    }

    // Only visible rows reach here. Dropping a document also drops the task, so
    // a slow highlighter cannot paint old byte ranges over a newer stream update.
    fn highlight(&mut self, key: SharedString, cx: &mut Context<Chat>) {
        let jobs: Vec<_> = self
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, block)| {
                if let Block::Code { body, language, .. } = block
                    && !language.is_empty()
                {
                    Some((i, body.text.clone(), language.clone()))
                } else {
                    None
                }
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        let light = style::is_light();
        let task = cx.background_spawn(async move {
            jobs.into_iter()
                .map(|(i, text, lang)| (i, syntax_spans(&text, &lang, light)))
                .collect::<Vec<_>>()
        });
        self.highlight_task = Some(cx.spawn(async move |this, cx| {
            let results = task.await;
            let _ = this.update(cx, |chat, cx| {
                if let Some(doc) = chat
                    .timeline
                    .rows
                    .get_mut(&key)
                    .and_then(|row| row.document.as_mut())
                {
                    for (index, spans) in results {
                        if let Some(Block::Code { body, .. }) = doc.blocks.get_mut(index) {
                            body.spans = spans;
                        }
                    }
                    cx.notify();
                }
            });
        }));
    }

    fn code(&mut self, label: SharedString, language: &str, source: SharedString) {
        if source.is_empty() {
            return;
        }
        let shown = source.trim_end_matches(['\n', '\r']);
        let text = if shown.len() == source.len() {
            source.clone()
        } else {
            SharedString::new(shown)
        };
        let mut body = RichText {
            text,
            ..Default::default()
        };
        let language = match language {
            "diff" | "patch" => {
                body.spans = diff_spans(&body.text);
                "".into()
            }
            _ => SharedString::new(language),
        };
        self.blocks.push(Block::Code {
            label,
            language,
            body,
            source,
        });
    }
}

/// Syntax colors for the page's theme. Callers read `style::is_light` on the UI
/// thread so a highlight finishing after a theme switch is dropped with its document.
fn syntax_spans(text: &str, language: &str, light: bool) -> Spans {
    static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);
    static THEMES: LazyLock<ThemeSet> = LazyLock::new(ThemeSet::load_defaults);
    let token = match language {
        "ts" | "tsx" | "typescript" | "jsx" => "js",
        "python" | "python3" => "py",
        "luau" => "lua",
        "bash" | "shell" | "zsh" => "sh",
        _ => language,
    };
    let Some(syntax) = SYNTAXES.find_syntax_by_token(token) else {
        return vec![];
    };
    let theme = if light {
        "InspiredGitHub"
    } else {
        "base16-ocean.dark"
    };
    let mut highlighter = HighlightLines::new(syntax, &THEMES.themes[theme]);
    let mut spans = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        // Don't run a regex grammar across huge minified lines or data URIs.
        if line.len() <= 8192
            && let Ok(tokens) = highlighter.highlight_line(line, &SYNTAXES)
        {
            let mut start = offset;
            for (style, token) in tokens {
                let color = style.foreground;
                let end = start + token.len();
                let rgb = u32::from_be_bytes([0, color.r, color.g, color.b]);
                if start < end {
                    spans.push((start..end, foreground(rgb)));
                }
                start = end;
            }
        }
        offset += line.len();
    }
    spans
}

fn diff_spans(text: &str) -> Spans {
    let mut start = 0;
    let mut spans = Vec::new();
    for line in text.split_inclusive('\n') {
        let end = start + line.trim_end_matches(['\r', '\n']).len();
        let style = if line.starts_with("@@")
            || line.starts_with("diff ")
            || line.starts_with("--- ")
            || line.starts_with("+++ ")
        {
            Some(foreground(ACCENT()))
        } else if line.starts_with('+') {
            Some(HighlightStyle {
                background_color: Some(rgba((GREEN() << 8) | 0x1c).into()),
                ..foreground(GREEN())
            })
        } else if line.starts_with('-') {
            Some(HighlightStyle {
                background_color: Some(rgba((RED() << 8) | 0x1c).into()),
                ..foreground(RED())
            })
        } else {
            None
        };
        if let Some(style) = style {
            spans.push((start..end, style));
        }
        start += line.len();
    }
    spans
}

fn markdown(text: &str) -> Document {
    parse_markdown(text, false)
}

fn parse_markdown(text: &str, allow_visuals: bool) -> Document {
    let mut doc = Document::default();
    let mut line = Inline::default();
    let mut style = HighlightStyle::default();
    let mut styles = Vec::new();
    let mut lists = Vec::new();
    let mut heading = 0;
    let mut quote = 0usize;
    let mut link = None;
    let mut table = Vec::<Vec<RichText>>::new();
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut events = Parser::new_ext(text, opts).into_offset_iter();
    while let Some((event, span)) = events.next() {
        let flush = |doc: &mut Document, line: &mut Inline| {
            if !line.text.is_empty() {
                doc.blocks.push(Block::Prose {
                    body: line.take(),
                    heading,
                    indent: lists.len().saturating_sub(1),
                    quote: quote > 0,
                });
            }
        };
        match event {
            Event::Start(Tag::Heading { level, .. }) => heading = level as u8,
            Event::End(
                TagEnd::Heading(_) | TagEnd::Paragraph | TagEnd::Item | TagEnd::HtmlBlock,
            ) => {
                flush(&mut doc, &mut line);
                heading = 0;
            }
            Event::Start(Tag::BlockQuote(_)) => quote += 1,
            Event::End(TagEnd::BlockQuote(_)) => quote -= 1,
            Event::Start(Tag::List(number)) => {
                flush(&mut doc, &mut line);
                lists.push(number);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                if let Some(Some(number)) = lists.last_mut() {
                    line.push(&format!("{number}.  "), foreground(MUTED()));
                    *number += 1;
                } else {
                    line.push("•  ", foreground(DIM()));
                }
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => table.push(Vec::new()),
            Event::End(TagEnd::TableCell) => table.last_mut().unwrap().push(line.take()),
            Event::End(TagEnd::Table) => doc.blocks.push(Block::Table(mem::take(&mut table))),
            Event::Start(Tag::Image { dest_url, .. })
                if table.is_empty()
                    && link.is_none()
                    && dest_url.contains("/paseo-attachments") =>
            {
                flush(&mut doc, &mut line);
                // Provider image paragraphs often merge into one assistant message.
                let mut depth = 1;
                for (token, _) in events.by_ref() {
                    match token {
                        Event::Start(Tag::Image { .. }) => depth += 1,
                        Event::End(TagEnd::Image) => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let url = SharedString::new(dest_url.as_ref());
                if let Some(Block::Images(images)) = doc.blocks.last_mut() {
                    images.push(url);
                } else {
                    doc.blocks.push(Block::Images(vec![url]));
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush(&mut doc, &mut line);
                let language = match &kind {
                    CodeBlockKind::Fenced(lang) => lang.split_whitespace().next().unwrap_or(""),
                    _ => "",
                };
                let mut code = String::new();
                for (token, _) in events.by_ref() {
                    match token {
                        Event::Text(t) => code.push_str(&t),
                        Event::End(TagEnd::CodeBlock) => break,
                        _ => {}
                    }
                }
                if allow_visuals
                    && lists.is_empty()
                    && quote == 0
                    && let CodeBlockKind::Fenced(info) = &kind
                    && let Some(figure) = visual::Figure::parse(info, &text[span], &code)
                {
                    doc.blocks.push(Block::Visual(figure));
                    continue;
                }
                let label = if language.is_empty() {
                    "Code"
                } else {
                    language
                };
                doc.code(SharedString::new(label), language, code.into());
            }
            Event::Start(
                tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough | Tag::Link { .. }),
            ) => {
                styles.push(style);
                match tag {
                    Tag::Strong => style.font_weight = Some(FontWeight::BOLD),
                    Tag::Emphasis => style.font_style = Some(FontStyle::Italic),
                    Tag::Strikethrough => {
                        style.strikethrough = Some(StrikethroughStyle {
                            thickness: px(1.),
                            color: None,
                        })
                    }
                    Tag::Link { dest_url, .. }
                        if dest_url.starts_with("https://") || dest_url.starts_with("http://") =>
                    {
                        link = Some((line.text.len(), SharedString::new(dest_url.as_ref())));
                        style.color = Some(rgb(ACCENT()).into());
                    }
                    _ => {}
                }
            }
            Event::End(
                tag @ (TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link),
            ) => {
                if tag == TagEnd::Link
                    && let Some((start, url)) = link.take()
                {
                    line.links.push((start..line.text.len(), url));
                }
                style = styles.pop().unwrap();
            }
            Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => line.push(&s, style),
            Event::Code(s) => line.push(
                &s,
                HighlightStyle {
                    background_color: Some(rgb(SELECTED()).into()),
                    color: Some(rgb(INK()).into()),
                    ..style
                },
            ),
            Event::SoftBreak | Event::HardBreak => line.text.push('\n'),
            Event::Rule => doc.blocks.push(Block::Rule),
            Event::TaskListMarker(done) => {
                line.push(if done { "[x] " } else { "[ ] " }, foreground(DIM()))
            }
            _ => {}
        }
    }
    if !line.text.is_empty() {
        doc.blocks.push(Block::Prose {
            body: line.take(),
            heading,
            indent: 0,
            quote: false,
        });
    }
    doc
}

// A tool can return a megabyte of JSON on a single line. Bound both dimensions
// of its preview without scanning all earlier output or splitting UTF-8.
fn tail(text: &str, lines: usize) -> &str {
    let mut start = text.len().saturating_sub(12 * 1024);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let text = &text[start..];
    text.rmatch_indices('\n')
        .nth(lines - 1)
        .map_or(text, |(i, _)| &text[i + 1..])
}

fn clean_output(text: &SharedString) -> SharedString {
    if !text.contains(['\x1b', '\r']) {
        return text.clone();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    chars.find(|c| ('@'..='~').contains(c));
                }
                Some(']') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next() == Some('\\')) {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {}
            _ => out.push(c),
        }
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_replaces_rows_in_place_and_keeps_last_message_pinned() {
        let mut t = Timeline::new();
        t.update(&[json!({"id":"u", "kind":"user", "text":"hello"})], true);
        t.update(
            &[
                json!({"id":"a", "kind":"assistant", "text":"hel"}),
                json!({"id":"b", "kind":"tool", "status":"running"}),
                json!({"id":"a", "kind":"assistant", "text":"hello"}),
            ],
            false,
        );
        assert_eq!(
            t.order.iter().map(SharedString::as_str).collect::<Vec<_>>(),
            ["u", "a", "b"]
        );
        assert_eq!(t.rows["a"].msg.text, "hello");
        assert!(t.rows["b"].open());
        t.rows.get_mut("b").unwrap().expanded = Some(true);
        t.update(
            &[json!({"id":"b","kind":"tool","status":"completed","text":"result"})],
            false,
        );
        assert!(t.rows["b"].open());
        assert_eq!(t.list.logical_scroll_top().item_ix, 4);
    }

    #[test]
    fn collapsed_thinking_keeps_marks_and_reader_still_until_a_new_row_arrives() {
        let mut t = Timeline::new();
        let thought = |end, text: &str| json!({"id":"t","kind":"thought","turn":2,"seq":5,"end":end,"text":text});
        t.update(
            &[
                json!({"id":"intro","kind":"system"}),
                json!({"id":"u","kind":"user","turn":1,"seq":2,"end":2}),
                json!({"id":"a","kind":"assistant","turn":1,"seq":3,"end":3}),
                json!({"id":"v","kind":"user","turn":2,"seq":4,"end":4}),
                thought(5, "first"),
            ],
            true,
        );
        let offsets = |t: &Timeline| {
            t.marks
                .iter()
                .map(|&i| t.mark_offset(t.marks[0], i))
                .collect::<Vec<_>>()
        };
        let before = offsets(&t);
        t.list.scroll_to(ListOffset {
            item_ix: 3,
            offset_in_item: px(80.),
        });
        t.finish_layout(true);
        t.update(&[thought(250, "first half")], false);
        assert_eq!(t.outline_top(), 3);
        t.list.scroll_to(t.rendered_top);
        t.finish_layout(false);
        t.update(&[thought(500, "first\nsecond")], false);
        assert_eq!(offsets(&t), before);
        assert_eq!(t.list.logical_scroll_top().offset_in_item, px(80.));
        assert_eq!(t.rows["t"].msg.text, "first\nsecond");

        let row = t.rows.get_mut("t").unwrap();
        assert!(!row.replace(Message::decode(&thought(501, "more"))));
        row.expanded = Some(true);
        assert!(row.replace(Message::decode(&thought(502, "more\nlines"))));

        t.update(&[json!({"id":"reply","kind":"assistant","turn":2})], false);
        let after = offsets(&t);
        assert!(after[2] < before[2]);
        assert_eq!(after.last(), Some(&1.));
    }

    #[test]
    fn measured_tail_follows_until_the_reader_scrolls_inside_the_same_row() {
        let mut t = Timeline::new();
        t.update(
            &[
                json!({"id":"a","kind":"assistant","text":"answer"}),
                json!({"id":"b","kind":"tool"}),
            ],
            true,
        );
        // A top-aligned list resolves the end request to a pixel offset
        // inside the tall answer. A late tool result invalidates the tail.
        t.list.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: px(900.),
        });
        t.finish_layout(true);
        t.invalidate(2);
        assert!(t.at_end());
        t.update(&[json!({"id":"a","kind":"assistant","text":"more"})], false);
        assert_eq!(t.list.logical_scroll_top().item_ix, t.list.item_count());

        t.list.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: px(950.),
        });
        t.finish_layout(true);
        t.list.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: px(925.),
        });
        t.update(&[json!({"id":"c","kind":"assistant"})], false);
        assert_eq!(t.list.logical_scroll_top().offset_in_item, px(925.));
        assert!(!t.at_end());

        t.latest();
        t.update(&[json!({"id":"d","kind":"tool"})], false);
        assert_eq!(t.list.logical_scroll_top().item_ix, t.list.item_count());
    }

    #[test]
    fn reload_keeps_the_reader_across_inactive_tabs_backfill_and_a_completed_turn() {
        let mut previous = Timeline::new();
        previous.active = Some("".into());
        let rows = [
            json!({"id":"e:1","kind":"system","turn":1}),
            json!({"id":"e:2","kind":"user","turn":2}),
            json!({"id":"e:3","kind":"tool","turn":2,"toolType":"read","file":"a.rs"}),
            json!({"id":"e:4","kind":"thought","turn":2}),
            json!({"id":"e:5","kind":"assistant","turn":2}),
        ];
        previous.update(&rows[1..4], true);
        previous.rows.get_mut("e:4").unwrap().expanded = Some(true);
        previous.list.scroll_to(ListOffset {
            item_ix: 3,
            offset_in_item: gpui::px(183.5),
        });
        previous.finish_layout(false);

        let mut hidden = Timeline::new();
        hidden.pending_scroll = previous.reload_scroll();
        // Another update arrives before the hidden tab has ever been shown.
        let mut current = Timeline::new();
        current.pending_scroll = hidden.reload_scroll();
        current.update(&rows, true);
        current.update(&[json!({"id":"e:6","kind":"user","turn":6})], false);

        let top = current.list.logical_scroll_top();
        assert_eq!(top.item_ix, 4);
        assert_eq!(top.offset_in_item, gpui::px(183.5));
        assert!(current.rows["e:3"].show_work);
        assert!(current.rows["e:4"].open());
        assert!(!current.at_end());

        // Replacing the entire conversation must not reuse a stale index.
        let mut replaced = Timeline::new();
        replaced.pending_scroll = current.reload_scroll();
        replaced.update(&[json!({"id":"other:4","kind":"assistant"})], true);
        assert!(replaced.at_end());
    }

    #[test]
    fn reload_follows_the_new_tail_instead_of_restoring_the_last_measured_top() {
        let mut previous = Timeline::new();
        let rows = [
            json!({"id":"e:1","kind":"assistant"}),
            json!({"id":"e:2","kind":"user"}),
            json!({"id":"e:3","kind":"assistant"}),
        ];
        previous.update(&rows[..1], true);
        previous.list.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: gpui::px(200.),
        });
        previous.finish_layout(true);

        let mut current = Timeline::new();
        current.pending_scroll = previous.reload_scroll();
        current.update(&rows[..2], true);
        current.update(&rows[2..], false);
        assert_eq!(current.list.logical_scroll_top().item_ix, 4);
        assert!(current.at_end());
    }

    #[test]
    fn page_and_stream_do_not_jump_when_reading_inside_a_message() {
        let mut t = Timeline::new();
        let answer = json!({"id":"a","kind":"assistant","text":"first line"});
        t.update(std::slice::from_ref(&answer), true);
        t.list.scroll_to(ListOffset {
            item_ix: 1,
            offset_in_item: px(38.),
        });
        t.update(&[json!({"id":"earlier","kind":"user"}), answer], true);
        t.update(
            &[
                json!({"id":"a","kind":"assistant","text":"first line\nnext line"}),
                json!({"id":"tail","kind":"tool"}),
            ],
            false,
        );
        let anchor = t.list.logical_scroll_top();
        assert_eq!(anchor.item_ix, 2);
        assert_eq!(anchor.offset_in_item, px(38.));
        assert_eq!(t.rows["a"].msg.text, "first line\nnext line");
        t.update(&[json!({"id":"new-epoch","kind":"assistant"})], true);
        assert!(!t.rows.contains_key("a"));
        assert_eq!(t.list.logical_scroll_top().item_ix, t.list.item_count());
    }

    #[test]
    fn folding_work_drops_hidden_offsets_but_keeps_the_reader_in_the_reply() {
        for (index, expected) in [(3, px(0.)), (4, px(735.))] {
            let mut t = Timeline::new();
            t.active = Some("".into());
            let rows = [
                json!({"id":"prompt","kind":"user"}),
                json!({"id":"read","kind":"tool","toolType":"read","file":"main.rs"}),
                json!({"id":"work","kind":"assistant"}),
                json!({"id":"reply","kind":"assistant"}),
            ];
            t.update(&rows, true);
            t.list.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: px(735.),
            });
            t.finish_layout(false);
            t.active = None;
            t.relayout_tail();
            let top = t.list.logical_scroll_top();
            assert_eq!(top.item_ix, if index == 3 { 2 } else { 4 });
            assert_eq!(top.offset_in_item, expected);
            assert!(!t.at_end());

            t.list.scroll_to(ListOffset {
                item_ix: index,
                offset_in_item: px(735.),
            });
            t.update(&rows, true);
            assert_eq!(t.list.logical_scroll_top().item_ix, top.item_ix);
            assert_eq!(t.list.logical_scroll_top().offset_in_item, expected);
        }
    }

    #[test]
    fn fold_only_completed_work_after_the_last_steering_prompt() {
        let mut t = Timeline::new();
        let entries = [
            json!({"id":"intro", "turn":1, "kind":"assistant"}),
            json!({"id":"first", "turn":2, "kind":"user"}),
            json!({"id":"steer", "turn":2, "kind":"user"}),
            json!({"id":"read", "turn":2, "kind":"tool", "toolType":"read", "file":"main.rs"}),
            json!({"id":"again", "turn":2, "kind":"tool", "toolType":"read", "file":"main.rs"}),
            json!({"id":"reply", "turn":2, "kind":"assistant"}),
            json!({"id":"note", "turn":2, "kind":"system"}),
        ];
        t.active = Some("".into());
        t.update(&entries, true);
        assert!(t.folds.is_empty());
        assert_eq!(t.footers.get(&1), Some(&1));
        assert!(!t.footers.contains_key(&2));
        t.active = None;
        t.layout_from(2);
        let work = &t.folds[&2];
        assert_eq!(t.row(work.first).index, 4);
        assert_eq!(work.label, "Read 1 file");
        assert_eq!(t.footers[&2], 6);
        assert_eq!(t.marks, [1, 2, 3, 6]);
    }

    #[test]
    fn streamed_code_and_unicode_keep_correct_byte_offsets() {
        let doc = markdown("**café [α](https://example.com)**\n\n```diff\n-אב\n+α");
        let Block::Prose { body, .. } = &doc.blocks[0] else {
            panic!()
        };
        assert_eq!(&body.text[body.links[0].0.clone()], "α");
        let Block::Code { body, .. } = &doc.blocks[1] else {
            panic!()
        };
        assert_eq!(&body.text[body.spans[1].0.clone()], "+α");
        let long = "製".repeat(5000) + "x";
        let clipped = tail(&long, 10);
        assert!(clipped.len() <= 12 * 1024 && clipped.ends_with("製x"));
        assert_eq!(tail("a\nb\nc", 2), "b\nc");
    }
}
