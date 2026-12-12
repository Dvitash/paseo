use crate::bridge::Sender;
use crate::style::{
    ACCENT, BORDER, BUBBLE, FG as INK, HOVER, LINE, PANEL, RED, SELECTED, SOFT as MUTED, icon,
};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, FontStyle, FontWeight, HighlightStyle,
    InteractiveText, ListAlignment, ListOffset, ListState, SharedString, Stateful,
    StrikethroughStyle, StyledText, Task, Window, div, list, prelude::*, px, relative, rgb,
};
use gpui_component::{clipboard::Clipboard, scroll::Scrollbar, tooltip::Tooltip};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    mem,
    ops::Range,
    sync::LazyLock,
    time::Duration,
};
use syntect::{easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet};

const BLUE: u32 = ACCENT;
const GREEN: u32 = ACCENT;
const AMBER: u32 = 0xeabe7f;
const MONO: &str = "monospace";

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
    file: SharedString,
    display_name: SharedString,
    seq: u64,
    end: u64,
    turn: u64,
    turn_id: SharedString,
    trigger: bool,
    time: SharedString,
    duration: SharedString,
    metrics: Vec<SharedString>,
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
            display_name: get("displayName"),
            file: get("file"),
            seq: raw["seq"].as_u64().unwrap_or_default(),
            end: raw["end"].as_u64().unwrap_or_default(),
            turn: raw["turn"].as_u64().unwrap_or_default(),
            turn_id: get("turnId"),
            trigger: raw["trigger"] == true || raw["kind"] == "user",
            time: get("time"),
            duration: get("duration"),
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
    show_all: bool,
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
            show_all: false,
            look: None,
            document: None,
        }
    }

    fn replace(&mut self, msg: Message) -> bool {
        if self.msg == msg {
            return false;
        }
        if msg.call_id != self.msg.call_id || msg.kind != self.msg.kind {
            *self = Self::new(self.index, msg);
        } else {
            self.msg = msg;
            self.document = None;
        }
        true
    }

    fn open(&self) -> bool {
        self.expanded
            .unwrap_or_else(|| match self.msg.kind.as_str() {
                "tool" => self.msg.running(),
                "thought" => false,
                _ => true,
            })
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
            folds: HashMap::new(),
            footers: HashMap::new(),
            marks: Vec::new(),
            active: None,
        }
    }

    fn row(&self, index: usize) -> &Row {
        &self.rows[&self.order[index - 1]]
    }

    // Bottom alignment pushes a short transcript against the composer. Instead
    // pin only overflowing content, and remember a reader's offset inside a row.
    fn at_end(&self) -> bool {
        self.list.logical_scroll_top().item_ix == self.list.item_count()
            || (self.list.viewport_bounds().size.height > px(0.)
                && self.list.max_offset_for_scrollbar().height
                    + self.list.scroll_px_offset_for_scrollbar().y
                    <= px(1.))
    }

    fn latest(&self) {
        self.list.scroll_to(ListOffset {
            item_ix: self.list.item_count(),
            offset_in_item: px(0.),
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
            if let Some(row) = anchor.and_then(|id| self.rows.get(&id)) {
                self.list.scroll_to(ListOffset {
                    item_ix: row.index,
                    offset_in_item: top.offset_in_item,
                });
            } else {
                self.latest();
            }
        } else {
            if first_new <= self.order.len() {
                let start = self.turn_start(first_new.saturating_sub(1).max(1));
                self.layout_from(start);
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

pub struct Chat {
    id: String,
    sender: Sender,
    timeline: Timeline,
    loaded: bool,
    has_more: bool,
    fetching: bool,
    requests: Vec<Value>,
    answering: Option<SharedString>,
    epoch: SharedString,
    elapsed: SharedString,
    copied: Option<SharedString>,
    copy_timer: Option<Task<()>>,
}

impl Chat {
    pub fn new(id: String, sender: Sender, _: &mut Context<Self>) -> Self {
        Self {
            id,
            sender,
            timeline: Timeline::new(),
            loaded: false,
            has_more: false,
            fetching: false,
            requests: Vec::new(),
            answering: None,
            epoch: SharedString::default(),
            elapsed: SharedString::default(),
            copied: None,
            copy_timer: None,
        }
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
                self.timeline.update(array(event, "rows"), history);
                if changed && !history && !self.timeline.order.is_empty() {
                    let end = self.timeline.order.len();
                    let start = self.timeline.turn_start(end);
                    self.timeline.layout_from(start);
                    self.timeline.invalidate(start);
                    self.timeline.invalidate(end);
                }
            }
            "plugin.look" => {
                let call_id = field(event, "callId");
                let Some(row) = self
                    .timeline
                    .rows
                    .values_mut()
                    .find(|r| r.msg.call_id == call_id)
                else {
                    return;
                };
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
                self.requests = array(event, "requests").to_vec();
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
                .rounded_md()
                .px_3()
                .py_1()
                .text_size(px(12.))
                .text_color(rgb(BLUE))
                .child(if self.fetching {
                    "Loading earlier messages…"
                } else {
                    "Load earlier messages"
                })
                .when(!self.fetching, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(rgb(PANEL)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fetching = true;
                            this.sender.send(json!({"type":"older", "id":this.id}));
                            cx.notify();
                        }))
                }),
        )
        .into_any_element()
    }

    fn permission(&self, request: &Value, cx: &mut Context<Self>) -> Div {
        let request_id = SharedString::new(field(request, "id"));
        let busy = self.answering.is_some();
        let title = field(request, "title");
        let detail = field(request, "detail");
        let description = field(request, "description");
        let buttons = array(request, "actions").iter().map(|action| {
            let key = request_id.clone();
            let action_id = SharedString::new(field(action, "id"));
            let allow = action["behavior"] == "allow";
            div()
                .id(action_id.clone())
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(6.))
                .border_1()
                .border_color(rgb(BORDER))
                .px(px(12.))
                .min_h(px(34.))
                .text_color(rgb(if action["variant"] == "primary" {
                    INK
                } else {
                    MUTED
                }))
                .child(if allow {
                    icon("check", 14.)
                } else {
                    icon("x", 14.)
                })
                .child(SharedString::new(field(action, "label")))
                .when(busy, |el| el.opacity(0.55))
                .when(!busy, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(rgb(SELECTED)).text_color(rgb(INK)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if this.answering.is_some()
                                || !this.requests.iter().any(|r| field(r, "id") == key.as_str())
                            {
                                return;
                            }
                            this.answering = Some(key.clone());
                            this.sender.send(json!({
                                "type":"permission", "id":this.id, "requestId":key,
                                "allow":allow, "selectedActionId":action_id,
                            }));
                            cx.notify();
                        }))
                })
        });
        div()
            .mt(px(12.))
            .p(px(12.))
            .w_full()
            .min_w_0()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL))
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(14.))
            .line_height(px(21.))
            .text_color(rgb(MUTED))
            .child(
                div()
                    .text_color(rgb(INK))
                    .child(SharedString::new(if title.is_empty() {
                        "Permission required"
                    } else {
                        title
                    })),
            )
            .when(!description.is_empty(), |el| {
                el.child(SharedString::new(description))
            })
            .when(!detail.is_empty(), |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(32.))
                        .pl(px(12.))
                        .border_b_1()
                        .border_color(rgb(LINE))
                        .child("Input"),
                )
                .child(
                    div()
                        .id("permission-detail")
                        .mt(px(8.))
                        .max_h(px(200.))
                        .overflow_y_scroll()
                        .bg(rgb(SELECTED))
                        .rounded(px(4.))
                        .p(px(12.))
                        .font_family(MONO)
                        .text_color(rgb(INK))
                        .text_size(px(12.))
                        .line_height(px(18.5))
                        .child(SharedString::new(detail)),
                )
            })
            .child("How would you like to proceed?")
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .children(buttons)
                    .when(self.requests.len() > 1, |el| {
                        el.child(format!("{} requests", self.requests.len()))
                    })
                    .when(busy, |el| el.child("Sending…")),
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
                .child(self.copy(key.clone(), cx).ml(px(-4.)))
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
                                .p(px(8.))
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .text_size(px(13.))
                                .text_color(rgb(INK))
                                .child("Turn stats");
                            if let Some(chat) = chat.upgrade()
                                && let Some(row) = chat.read(cx).timeline.rows.get(&id)
                            {
                                for metric in &row.msg.metrics {
                                    panel = panel
                                        .child(div().text_color(rgb(MUTED)).child(metric.clone()));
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
        let mut column = div().w_full().max_w(px(804.)).min_w_0().flex().flex_col();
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
                        div()
                            .id("summary")
                            .h(px(36.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(14.))
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(INK)))
                            .child(icon("list-tree", 14.))
                            .child(fold.label.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(row) = this.timeline.rows.get_mut(&id) else {
                                    return;
                                };
                                row.show_work = !row.show_work;
                                let Some(fold) = this.timeline.folds.get(&row.msg.turn) else {
                                    return;
                                };
                                for i in fold.first..fold.reply {
                                    this.timeline.invalidate(i);
                                }
                                cx.notify();
                            })),
                    );
                }
                if !nested {
                    return wrap_column(column).id(key).into_any_element();
                }
            }
            if row.msg.kind == "user" {
                column = column.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .items_end()
                        .pb(px(14.))
                        .child(
                            div()
                                .min_w_0()
                                .max_w_full()
                                .bg(rgb(BUBBLE))
                                .rounded(px(16.))
                                .rounded_tr(px(2.))
                                .p(px(16.))
                                .text_size(px(15.))
                                .line_height(px(21.))
                                .child(row.msg.text.clone()),
                        )
                        .child(
                            div()
                                .mt(px(8.))
                                .h(px(24.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(13.))
                                .line_height(px(20.))
                                .text_color(rgb(MUTED))
                                .child(row.msg.time.clone())
                                .child(self.copy(key.clone(), cx).mr(px(-4.))),
                        ),
                );
            } else {
                let body = self.message(&key, cx);
                column = column.child(body.when(nested, |el| {
                    el.border_l_1().border_color(rgb(BORDER)).pl(px(16.))
                }));
            }
            if finished {
                column = column.child(self.footer(&key, cx));
            }
        }
        if last {
            if self.timeline.active.is_some() {
                column = column.child(
                    footer_bar()
                        .child(icon("grip", 14.))
                        .child(self.fork(None, cx))
                        .child(self.elapsed.clone()),
                );
            }
            if let Some(request) = self.requests.first() {
                column = column.child(self.permission(request, cx)).pb(px(90.));
            } else {
                // The final footer already reserves 32px of the composer's breathing room.
                column = column.pb(px(58.));
            }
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
        let open = row.open()
            && (row.expanded.is_some() || !row.msg.running() || self.requests.is_empty());
        let msg = &row.msg;
        let card = matches!(msg.kind.as_str(), "tool" | "thought" | "diff");
        if open && row.document.is_none() {
            if msg.kind == "tool"
                && !msg.running()
                && !msg.call_id.is_empty()
                && row.look.is_none()
                && matches!(msg.tool.as_str(), "bash" | "eval")
            {
                let mut command = json!({"type":"plugin.look", "id":self.id, "callId":msg.call_id});
                if msg.tool == "bash" {
                    command["command"] = json!(msg.detail);
                }
                self.sender.send(command);
                row.look = Some(Value::Null);
            }
            let mut doc = match msg.kind.as_str() {
                "tool" | "diff" => tool_document(row),
                "system" => Document::plain(msg.text.clone()),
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
            .when(card && open, |el| {
                el.bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .rounded(px(8.))
                    .overflow_hidden()
            })
            .when(!card, |el| el.pt(px(12.)))
            .when(system, |el| {
                el.text_color(rgb(if msg.status == "error" { RED } else { MUTED }))
                    .text_size(px(14.))
            });
        if card {
            body = body.child(card_header(key.clone(), row, open, cx));
        }
        if open && let Some(document) = &row.document {
            let body_key = key.clone();
            body = body.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .when(card, |el| {
                        el.border_t_1()
                            .border_color(rgb(LINE))
                            .p(px(12.))
                            .gap(px(8.))
                            .text_size(px(14.))
                            .line_height(px(21.))
                    })
                    .when(msg.kind == "thought", |el| el.text_color(rgb(MUTED)))
                    .children(document.blocks.iter().enumerate().map(|(i, b)| b.render(i)))
                    .when(document.trimmed || row.show_all, |el| {
                        el.child(
                            div()
                                .id("more")
                                .px_2()
                                .cursor_pointer()
                                .text_size(px(12.))
                                .text_color(rgb(BLUE))
                                .hover(|s| s.text_color(rgb(INK)))
                                .child(if row.show_all {
                                    "Show preview"
                                } else {
                                    "Show entire call"
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(row) = this.timeline.rows.get_mut(&body_key) {
                                        row.show_all = !row.show_all;
                                        row.document = None;
                                        let index = row.index;
                                        this.timeline.invalidate(index);
                                        cx.notify();
                                    }
                                })),
                        )
                    }),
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
        .px(px(24.))
        .child(column)
}

fn footer_bar() -> Div {
    div()
        .w_full()
        .mt(px(20.))
        .h(px(56.))
        .pb(px(32.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(13.))
        .line_height(px(20.))
        .text_color(rgb(MUTED))
}

fn action(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(22.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .text_color(rgb(MUTED))
        .hover(|s| s.bg(rgb(SELECTED)).text_color(rgb(INK)))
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
            .right_0()
            .w(px(28.));
        let Some(first) = marks
            .iter()
            .position(|&i| timeline.row(i).msg.kind == "user")
        else {
            return rail;
        };
        let marks = &marks[first..];
        let start = timeline.row(marks[0]).msg.seq.saturating_sub(1);
        let end = timeline.row(timeline.order.len()).msg.end;
        let top = timeline.list.logical_scroll_top().item_ix;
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
                8.
            } else if current {
                20.
            } else {
                14.
            };
            let offset =
                msg.end.saturating_sub(start) as f32 / end.saturating_sub(start).max(1) as f32;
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
                .mt(px(-4.))
                .h(px(8.))
                .w_full()
                .flex()
                .items_center()
                .justify_end()
                .pr(px(4.))
                .cursor_pointer()
                .child(
                    div()
                        .rounded_full()
                        .h(px(2.))
                        .w(px(width))
                        .bg(rgb(if !prompt {
                            BORDER
                        } else if current {
                            0x60a5fa
                        } else {
                            0x7295bc
                        }))
                        .group_hover("mark", |s| {
                            s.w(px(width + 6.))
                                .bg(rgb(if prompt { 0x3b82f6 } else { MUTED }))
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
                    cx.notify();
                }))
        }))
    }
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.timeline.list;
        let scrolled = !self.timeline.at_end();
        div()
            .relative()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .text_size(px(15.))
            .line_height(px(23.))
            .text_color(rgb(INK))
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
                            .text_size(px(14.))
                            .text_color(rgb(MUTED))
                            .child("Loading conversation…"),
                    )
                },
            )
            .child(Scrollbar::vertical(state))
            .child(self.outline(cx))
            .when(scrolled && !self.timeline.order.is_empty(), |el| {
                el.child(
                    div()
                        .id("latest")
                        .absolute()
                        .bottom(px(16.))
                        .left(relative(0.5))
                        .ml(px(-16.))
                        .size(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .rounded_full()
                        .shadow_sm()
                        .cursor_pointer()
                        .text_color(rgb(INK))
                        .hover(|s| s.bg(rgb(SELECTED)))
                        .child(icon("arrow-down", 16.))
                        .tooltip(|w, cx| Tooltip::new("Scroll to bottom").build(w, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.timeline.latest();
                            cx.notify();
                        })),
                )
            })
    }
}

fn duration(ms: f64) -> String {
    if ms < 1000. {
        format!("{ms:.0}ms")
    } else if ms < 60_000. {
        format!("{:.1}s", ms / 1000.)
    } else {
        format!("{}m {}s", ms as u64 / 60_000, ms as u64 / 1000 % 60)
    }
}

fn card_header(
    key: SharedString,
    row: &Row,
    open: bool,
    cx: &mut Context<Chat>,
) -> impl IntoElement {
    let msg = &row.msg;
    let (glyph, name) = match (msg.kind.as_str(), msg.tool.as_str()) {
        ("thought", _) => (icon("brain", 14.), "Thinking"),
        ("diff", _) => (icon("file-pen", 14.), "Edit"),
        (_, "bash" | "shell") => (icon("terminal", 14.), "Shell"),
        (_, "eval") => (icon("code", 14.), "Eval"),
        (_, "read") => (icon("book-open", 14.), "Read"),
        (_, "edit") => (icon("file-pen", 14.), "Edit"),
        (_, "write") => (icon("file", 14.), "Write"),
        (_, "grep" | "find" | "glob") => (icon("search", 14.), msg.tool.as_str()),
        _ => (
            icon("wrench", 14.),
            if !msg.display_name.is_empty() {
                msg.display_name.as_str()
            } else if !msg.tool.is_empty() {
                msg.tool.as_str()
            } else {
                "Tool"
            },
        ),
    };
    let summary = if msg.title.eq_ignore_ascii_case(name) {
        ""
    } else {
        msg.title.as_str()
    };
    let summary = summary.lines().next().unwrap_or_default().trim();
    let file =
        matches!(msg.tool_type.as_str(), "read" | "write" | "edit") && !summary.contains("://");
    let (subject, parent) = if file && let Some((location, file)) = summary.rsplit_once(['/', '\\'])
    {
        (file, location)
    } else {
        (summary, "")
    };
    let details = &row.look.as_ref().unwrap_or(&Value::Null)["toolCall"]["details"];
    let exit = details["exitCode"].as_i64();
    let (status, color) = if msg.running() {
        ("", MUTED)
    } else if details["timedOut"] == true {
        ("Timed out", AMBER)
    } else if matches!(msg.status.as_str(), "failed" | "error") || exit.is_some_and(|x| x != 0) {
        ("Failed", RED)
    } else if matches!(msg.status.as_str(), "cancelled" | "canceled") {
        ("Canceled", AMBER)
    } else {
        ("", MUTED)
    };
    div()
        .id("toggle")
        .flex()
        .items_center()
        .gap(px(8.))
        .w_full()
        .when(open, |el| el.px(px(12.)))
        .min_h(px(36.))
        .cursor_pointer()
        .text_size(px(14.))
        .line_height(px(20.))
        .text_color(rgb(MUTED))
        .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(INK)))
        .child(glyph)
        .child(
            div()
                .max_w_full()
                .truncate()
                .text_color(rgb(if open { INK } else { 0xc3c6c5 }))
                .child(SharedString::new(name)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .overflow_hidden()
                .child(
                    div()
                        .truncate()
                        .text_color(rgb(if file { INK } else { MUTED }))
                        .child(SharedString::new(subject)),
                )
                .when(!parent.is_empty(), |el| {
                    el.child(div().truncate().child(SharedString::new(parent)))
                }),
        )
        .when_some(details["wallTimeMs"].as_f64(), |el, ms| {
            el.child(duration(ms))
        })
        .when(!status.is_empty(), |el| {
            el.child(
                div()
                    .flex_none()
                    .text_color(rgb(color))
                    .child(exit.map_or_else(
                        || SharedString::new_static(status),
                        |code| format!("Exit {code}").into(),
                    )),
            )
        })
        .on_click(cx.listener(move |chat, _, _, cx| {
            if let Some(row) = chat.timeline.rows.get_mut(&key) {
                row.expanded = Some(!open);
                if !row.open() {
                    row.document = None;
                    if row.look.as_ref().is_some_and(|r| r["error"].is_string()) {
                        row.look = None;
                    }
                }
                let index = row.index;
                chat.timeline.invalidate(index);
                cx.notify();
            }
        }))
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
    fn render(&self, index: usize) -> AnyElement {
        let text = StyledText::new(self.text.clone()).with_highlights(self.spans.iter().cloned());
        if self.links.is_empty() {
            return text.into_any_element();
        }
        let (ranges, urls): (Vec<_>, Vec<_>) = self.links.iter().cloned().unzip();
        InteractiveText::new(("link", index), text)
            .on_click(ranges, move |i, _, cx| {
                cx.open_url(&urls[i]);
            })
            .into_any_element()
    }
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
    Rule,
}

impl Block {
    fn render(&self, index: usize) -> AnyElement {
        match self {
            Self::Prose {
                body,
                heading,
                indent,
                quote,
            } => div()
                .min_w_0()
                .w_full()
                .when(*indent > 0, |el| el.pl(px(16. * (*indent).min(8) as f32)))
                .when(*quote, |el| {
                    el.border_l_2()
                        .border_color(rgb(BLUE))
                        .pl_3()
                        .text_color(rgb(MUTED))
                })
                .when(*heading > 0, |el| {
                    let size = match heading {
                        1 => 20.,
                        2 => 17.,
                        _ => 15.,
                    };
                    el.text_size(px(size))
                        .line_height(px(size + 6.))
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .child(body.render(index))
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
                .rounded_md()
                .overflow_hidden()
                .bg(rgb(SELECTED))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .pl_3()
                        .pr_1()
                        .py(px(2.))
                        .bg(rgb(PANEL))
                        .text_size(px(11.))
                        .text_color(rgb(MUTED))
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .child(Clipboard::new("copy-code").value(source.clone())),
                )
                .child(
                    div()
                        .p_2()
                        .w_full()
                        .font_family(MONO)
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(rgb(INK))
                        .child(body.render(index)),
                )
                .into_any_element(),
            Self::Rule => div().h_px().w_full().bg(rgb(LINE)).into_any_element(),
            Self::Table(rows) => div()
                .id(("table", index))
                .overflow_x_scroll()
                .w_full()
                .border_1()
                .border_color(rgb(LINE))
                .rounded_md()
                .children(rows.iter().enumerate().map(|(i, row)| {
                    div()
                        .id(i)
                        .flex()
                        .min_w(px(108. * row.len() as f32))
                        .text_size(px(13.))
                        .when(i == 0, |el| {
                            el.bg(rgb(PANEL)).font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(i > 0, |el| el.border_t_1().border_color(rgb(LINE)))
                        .children(row.iter().enumerate().map(|(j, cell)| {
                            div().flex_1().min_w_0().px_2().py_1().child(cell.render(j))
                        }))
                }))
                .into_any_element(),
        }
    }
}

#[derive(Default)]
struct Document {
    blocks: Vec<Block>,
    trimmed: bool,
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
        let task = cx.background_spawn(async move {
            jobs.into_iter()
                .map(|(i, text, lang)| (i, syntax_spans(&text, &lang)))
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

    fn code(
        &mut self,
        label: SharedString,
        language: &str,
        source: SharedString,
        lines: Option<usize>,
    ) {
        if source.is_empty() {
            return;
        }
        let full = source.trim_end_matches(['\n', '\r']);
        let shown = lines.map_or(full, |n| tail(full, n));
        self.trimmed |= shown.len() != full.len();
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

fn syntax_spans(text: &str, language: &str) -> Spans {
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
    let mut highlighter = HighlightLines::new(syntax, &THEMES.themes["base16-ocean.dark"]);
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
            Some(foreground(BLUE))
        } else if line.starts_with('+') {
            Some(HighlightStyle {
                background_color: Some(rgb(0x14352d).into()),
                ..foreground(GREEN)
            })
        } else if line.starts_with('-') {
            Some(HighlightStyle {
                background_color: Some(rgb(0x3b232b).into()),
                ..foreground(RED)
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
    let mut events = Parser::new_ext(text, opts);
    while let Some(event) = events.next() {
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
                    line.push(&format!("{number}.  "), foreground(BLUE));
                    *number += 1;
                } else {
                    line.push("•  ", foreground(BLUE));
                }
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => table.push(Vec::new()),
            Event::End(TagEnd::TableCell) => table.last_mut().unwrap().push(line.take()),
            Event::End(TagEnd::Table) => doc.blocks.push(Block::Table(mem::take(&mut table))),
            Event::Start(Tag::CodeBlock(kind)) => {
                flush(&mut doc, &mut line);
                let language = match &kind {
                    CodeBlockKind::Fenced(lang) => lang.split_whitespace().next().unwrap_or(""),
                    _ => "",
                };
                let mut code = String::new();
                for token in events.by_ref() {
                    match token {
                        Event::Text(t) => code.push_str(&t),
                        Event::End(TagEnd::CodeBlock) => break,
                        _ => {}
                    }
                }
                let label = if language.is_empty() {
                    "Code"
                } else {
                    language
                };
                doc.code(SharedString::new(label), language, code.into(), None);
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
                        style.color = Some(rgb(BLUE).into());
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
                    background_color: Some(rgb(BORDER).into()),
                    color: Some(rgb(INK).into()),
                    ..style
                },
            ),
            Event::SoftBreak | Event::HardBreak => line.text.push('\n'),
            Event::Rule => doc.blocks.push(Block::Rule),
            Event::TaskListMarker(done) => {
                line.push(if done { "[x] " } else { "[ ] " }, foreground(MUTED))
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

fn tool_document(row: &Row) -> Document {
    let mut doc = Document::default();
    let msg = &row.msg;
    let look = row.look.as_ref().unwrap_or(&Value::Null);
    let preview = !row.show_all;
    if msg.kind == "diff" {
        doc.code(
            "Patch".into(),
            "diff",
            msg.text.clone(),
            preview.then_some(24),
        );
        return doc;
    }
    let cells = array(&look["toolCall"]["details"], "cells");
    if msg.tool == "eval" && !cells.is_empty() {
        for (i, cell) in cells.iter().enumerate() {
            let language = field(cell, "language");
            let mut label = match language {
                "js" => "JavaScript",
                "py" | "python" => "Python",
                _ => language,
            }
            .to_owned();
            if cells.len() > 1 {
                label.push_str(&format!("  [{}/{}]", i + 1, cells.len()));
            }
            for tag in [field(cell, "title"), field(cell, "status")] {
                if !tag.is_empty() {
                    label.push_str("  ·  ");
                    label.push_str(tag);
                }
            }
            if let Some(ms) = cell["durationMs"].as_f64() {
                label.push_str("  ·  ");
                label.push_str(&duration(ms));
            }
            doc.code(
                label.into(),
                language,
                SharedString::new(field(cell, "code")),
                preview.then_some(20),
            );
            eval_output(&mut doc, cell, preview);
        }
        return doc;
    }
    let path = msg.title.split(':').next().unwrap_or("");
    let ext = path.rsplit_once('.').map_or("", |(_, suffix)| suffix);
    let shell = array(&look["shell"]["presentation"], "rows");
    if !shell.is_empty() {
        let from = if preview {
            shell.len().saturating_sub(20)
        } else {
            0
        };
        doc.trimmed |= from > 0;
        doc.blocks.push(Block::Code {
            label: if look["shell"]["traced"] == true {
                "Shell trace"
            } else {
                "Shell"
            }
            .into(),
            body: shell_trace(&shell[from..]),
            language: "".into(),
            source: msg.detail.clone(),
        });
    } else if !msg.detail.is_empty() {
        let (label, language) = match msg.tool.as_str() {
            "bash" | "shell" => ("Command", "bash"),
            "write" => ("Content", ext),
            _ => ("Input", msg.language.as_str()),
        };
        doc.code(
            label.into(),
            language,
            msg.detail.clone(),
            preview.then_some(20),
        );
    }
    if !msg.text.is_empty() && msg.text != msg.detail {
        let language = if msg.tool == "read" { ext } else { "" };
        doc.code(
            "Output".into(),
            language,
            clean_output(&msg.text),
            preview.then_some(10),
        );
    }
    if doc.blocks.is_empty() {
        let note = if msg.running() {
            "Waiting for output…"
        } else {
            "No output"
        };
        doc = Document::plain(note.into());
    }
    if let Some(error) = look["error"].as_str() {
        doc.blocks.push(Block::Prose {
            body: RichText {
                text: format!("omp-look: {error}").into(),
                ..Default::default()
            },
            heading: 0,
            indent: 0,
            quote: false,
        });
    }
    doc
}

fn shell_trace(rows: &[Value]) -> RichText {
    let mut out = Inline::default();
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            out.text.push('\n');
        }
        let failed = row["state"] == "fail";
        if failed {
            out.push("× ", foreground(RED));
        } else {
            out.push("› ", foreground(MUTED));
        }
        let depth = row["depth"].as_u64().unwrap_or(0).min(24);
        for _ in 0..depth {
            out.text.push_str("  ");
        }
        for effect in array(row, "effects") {
            if let Some(effect) = effect.as_str() {
                out.push(effect, foreground(AMBER));
            }
        }
        for seg in array(row, "segments") {
            let color = if seg["state"] == "fail" {
                RED
            } else if seg["state"] == "skipped" || row["state"] == "skipped" {
                MUTED
            } else {
                field(seg, "style")
                    .split_whitespace()
                    .find_map(|style| match style {
                        "comment" => Some(MUTED),
                        "kw" => Some(0xc7a7ff),
                        "num" => Some(0xf3b786),
                        "var" | "secret" => Some(0x91cef7),
                        "str" | "path" => Some(GREEN),
                        "cmd" | "fn" => Some(AMBER),
                        "chip" | "badge" => Some(BLUE),
                        _ => None,
                    })
                    .unwrap_or(INK)
            };
            out.push(field(seg, "text"), foreground(color));
        }
        if let Some(meta) = row["meta"].as_str() {
            out.text.push_str("  ");
            out.push(meta, foreground(if failed { RED } else { MUTED }));
        }
        for watch in array(row, "annotations") {
            out.text.push_str("   ");
            out.push(field(watch, "name"), foreground(BLUE));
            out.text.push_str(" = ");
            out.push(field(watch, "value"), foreground(GREEN));
            if watch["shortened"] == true {
                out.text.push('…');
            }
        }
    }
    out.take()
}

fn eval_output(doc: &mut Document, cell: &Value, preview: bool) {
    let raw = clean_output(&SharedString::new(field(cell, "output")));
    let output = raw.trim_end_matches(['\n', '\r']);
    let mut remaining = if preview { tail(output, 10) } else { output };
    doc.trimmed |= remaining.len() != output.len();
    let plain = |doc: &mut Document, text: &str| {
        doc.code(
            "Output".into(),
            "",
            SharedString::new(text.trim_matches('\n')),
            None,
        );
    };
    for entry in array(cell, "views") {
        let needle = field(entry, "text");
        if needle.is_empty() {
            continue;
        }
        let Some((prefix, suffix)) = remaining.split_once(needle) else {
            continue;
        };
        let view = &entry["view"];
        let kind = field(view, "kind");
        if !matches!(kind, "table" | "json" | "markdown") {
            continue;
        }
        plain(doc, prefix);
        match kind {
            "table" => {
                let text = |s: &str| RichText {
                    text: SharedString::new(s),
                    ..Default::default()
                };
                let mut table = vec![
                    array(view, "columns")
                        .iter()
                        .map(|v| text(field(v, "head")))
                        .collect(),
                ];
                for row in array(view, "rows").iter().filter_map(Value::as_array) {
                    table.push(row.iter().map(|v| text(v.as_str().unwrap_or(""))).collect());
                }
                doc.blocks.push(Block::Table(table));
            }
            "json" => {
                let value = serde_json::to_string_pretty(&view["value"])
                    .unwrap_or_else(|_| needle.to_owned());
                doc.code("JSON".into(), "json", value.into(), preview.then_some(24));
            }
            _ => doc.blocks.extend(markdown(field(view, "text")).blocks),
        }
        remaining = suffix;
    }
    plain(doc, remaining);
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
