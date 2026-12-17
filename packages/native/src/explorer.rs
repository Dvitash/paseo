use crate::{
    bridge::Sender,
    style::{
        BG, DIM, FG, HOVER, LINE, SELECTED, SIDE, SOFT, icon, mono, px, radius_px, space_px,
        text_px,
    },
};
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{prelude::*, *};
use gpui_component::{h_flex, tooltip::Tooltip, v_flex};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

const ROOT: &str = ".";

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

#[derive(Clone)]
enum Kind {
    Folder,
    File,
    Notice,
}

#[derive(Clone)]
struct Entry {
    name: SharedString,
    path: SharedString,
    kind: Kind,
}

impl Entry {
    fn notice(message: &str) -> Self {
        Self {
            name: SharedString::new(message),
            path: "".into(),
            kind: Kind::Notice,
        }
    }

    fn folder(&self) -> bool {
        matches!(self.kind, Kind::Folder)
    }
}

// Each directory is populated by a daemon listing. Virtualize the visible rows
// without re-walking the tree on every frame.
struct Tree {
    folders: HashMap<SharedString, Vec<Entry>>,
    toggled: HashSet<SharedString>,
    rows: Vec<(usize, Entry)>,
    scroll: UniformListScrollHandle,
    pending_offset: Option<Point<Pixels>>,
}

impl Tree {
    fn new() -> Self {
        Self {
            folders: HashMap::new(),
            toggled: HashSet::new(),
            rows: vec![(0, Entry::notice("Loading…"))],
            scroll: UniformListScrollHandle::new(),
            pending_offset: None,
        }
    }

    fn expanded(&self, path: &SharedString) -> bool {
        self.toggled.contains(path)
    }

    fn rebuild(&mut self) {
        fn visit(tree: &Tree, path: &str, depth: usize, rows: &mut Vec<(usize, Entry)>) {
            if let Some(entries) = tree.folders.get(path) {
                for entry in entries {
                    rows.push((depth, entry.clone()));
                    if entry.folder() && tree.expanded(&entry.path) {
                        visit(tree, &entry.path, depth + 1, rows);
                    }
                }
            }
        }
        let mut rows = std::mem::take(&mut self.rows);
        rows.clear();
        visit(self, ROOT, 0, &mut rows);
        self.rows = rows;
    }

    fn directory(&mut self, event: &Value) {
        let mut entries: Vec<Entry> = array(event, "entries")
            .iter()
            .map(|item| Entry {
                path: SharedString::new(text(item, "path")),
                name: SharedString::new(text(item, "name")),
                kind: if item["kind"] == "directory" {
                    Kind::Folder
                } else {
                    Kind::File
                },
            })
            .collect();
        if entries.is_empty() {
            entries.push(Entry::notice(
                event["notice"].as_str().unwrap_or("Empty directory"),
            ));
        }
        self.folders
            .insert(SharedString::new(text(event, "path")), entries);
        self.rebuild();
        if self.pending_offset.is_some()
            && self.folders.contains_key(ROOT)
            && self.toggled.iter().all(|p| self.folders.contains_key(p))
            && let Some(offset) = self.pending_offset.take()
        {
            self.scroll.0.borrow().base_handle.set_offset(offset);
        }
    }
}

struct Preview {
    path: SharedString,
    pending_top: Option<ListOffset>,
    notice: Option<SharedString>,
    image: Option<Arc<Image>>,
    text: String,
    lines: Vec<Range<usize>>,
    list: ListState,
}

impl Preview {
    fn new(path: SharedString) -> Self {
        Self {
            path,
            pending_top: None,
            notice: Some("Loading…".into()),
            image: None,
            text: String::new(),
            lines: vec![],
            list: ListState::new(0, ListAlignment::Top, px(180.)),
        }
    }

    fn load(&mut self, event: &Value) {
        self.notice = event["notice"].as_str().map(SharedString::new);
        if let Some(image) = event["image"].as_str() {
            if let (Some(format), Ok(bytes)) = (
                ImageFormat::from_mime_type(text(event, "mime")),
                STANDARD.decode(image),
            ) {
                self.image = Some(Arc::new(Image::from_bytes(format, bytes)));
            } else {
                self.notice = Some("Unsupported image format".into());
            }
        } else if let Some(content) = event["text"].as_str() {
            self.text = content.replace('\t', "    ");
            let mut offset = 0;
            for line in self.text.split_inclusive('\n') {
                self.lines
                    .push(offset..offset + line.trim_end_matches(['\r', '\n']).len());
                offset += line.len();
            }
            if self.lines.is_empty() {
                self.notice = Some("Empty file".into());
            }
            self.list.reset(self.lines.len());
            if let Some(top) = self.pending_top.take() {
                self.list.scroll_to(top);
            }
        }
    }

    fn line(&self, index: usize) -> AnyElement {
        let line = &self.text[self.lines[index].clone()];
        h_flex()
            .w_full()
            .items_start()
            .min_h(px(19.))
            .px(space_px(8.))
            .gap(space_px(8.))
            .child(
                div()
                    .w(px(36.))
                    .flex_shrink_0()
                    .text_right()
                    .text_color(rgb(DIM()))
                    .child((index + 1).to_string()),
            )
            .child(div().flex_1().min_w_0().child(SharedString::new(line)))
            .into_any_element()
    }
}

#[cfg(self_update)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Reload {
    cwd: String,
    // Snapshots written before the Changes tab was removed set this to false.
    files: bool,
    tree: TreeState,
    // The second slot held a commit sha; it is kept so old snapshots still parse.
    preview: Option<(String, Option<String>, usize, Pixels)>,
}

#[cfg(self_update)]
#[derive(serde::Serialize, serde::Deserialize)]
struct TreeState {
    toggled: Vec<String>,
    offset: Point<Pixels>,
}

#[cfg(self_update)]
impl Tree {
    fn snapshot(&self) -> TreeState {
        TreeState {
            toggled: self.toggled.iter().map(ToString::to_string).collect(),
            offset: self
                .pending_offset
                .unwrap_or_else(|| self.scroll.0.borrow().base_handle.offset()),
        }
    }

    fn restore(&mut self, state: TreeState) {
        self.toggled = state.toggled.into_iter().map(SharedString::from).collect();
        self.pending_offset = Some(state.offset);
    }
}

pub struct Explorer {
    send: Sender,
    cwd: String,
    token: u64,
    tree: Tree,
    request: u64,
    preview: Option<Preview>,
}

impl Explorer {
    pub fn new(send: Sender) -> Self {
        Self {
            send,
            cwd: String::new(),
            token: 0,
            tree: Tree::new(),
            request: 0,
            preview: None,
        }
    }

    #[cfg(self_update)]
    pub(crate) fn snapshot(&self) -> Option<Reload> {
        if self.cwd.is_empty() {
            return None;
        }
        Some(Reload {
            cwd: self.cwd.clone(),
            files: true,
            tree: self.tree.snapshot(),
            preview: self.preview.as_ref().map(|view| {
                let top = view
                    .pending_top
                    .unwrap_or_else(|| view.list.logical_scroll_top());
                (view.path.to_string(), None, top.item_ix, top.offset_in_item)
            }),
        })
    }

    #[cfg(self_update)]
    pub(crate) fn restore(&mut self, cwd: &str, state: Reload, cx: &mut Context<Self>) {
        // A snapshot from the removed Changes tab holds a diff tree and preview; open Files fresh.
        if state.cwd != cwd || !state.files {
            return self.open(cwd, cx);
        }
        self.cwd = state.cwd;
        self.reload(cx);
        self.tree.restore(state.tree);
        for path in &self.tree.toggled {
            self.send.send(
                json!({"type":"explorer.directory", "token":self.token, "path":path.as_str()}),
            );
        }
        if let Some((path, _, item_ix, offset_in_item)) = state.preview {
            let mut preview = Preview::new(path.into());
            preview.pending_top = Some(ListOffset {
                item_ix,
                offset_in_item,
            });
            self.preview = Some(preview);
        }
    }

    pub fn open(&mut self, cwd: &str, cx: &mut Context<Self>) {
        self.cwd = cwd.to_owned();
        self.reload(cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.token += 1;
        self.send.send(json!({"type":"explorer.close"}));
        self.cwd.clear();
        self.preview = None;
        self.tree = Tree::new();
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.cwd.is_empty() {
            self.close(cx);
            self.tree.rows = vec![(0, Entry::notice("No workspace selected"))];
            return;
        }
        self.token += 1;
        self.tree = Tree::new();
        self.preview = None;
        self.send.send(
            json!({"type":"explorer.open", "token":self.token, "cwd":self.cwd, "tab":"files"}),
        );
        cx.notify();
    }

    pub fn event(&mut self, event: &Value, cx: &mut Context<Self>) {
        if event["token"].as_u64() != Some(self.token) {
            return;
        }
        // A restored preview opens once the bridge has opened the folder.
        if event["type"] == "explorer.directory"
            && event["path"] == ROOT
            && let Some(view) = self.preview.as_ref()
            && view.pending_top.is_some()
            && self.request == 0
        {
            self.request += 1;
            self.send.send(
                json!({"type":"explorer.preview","token":self.token,"request":self.request,
                "path":view.path.as_str()}),
            );
        }
        match text(event, "type") {
            "explorer.directory" => self.tree.directory(event),
            "explorer.preview" if event["request"].as_u64() == Some(self.request) => {
                if let Some(preview) = &mut self.preview {
                    preview.load(event);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn select(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        if entry.folder() {
            let tree = &mut self.tree;
            if !tree.toggled.remove(&entry.path) {
                tree.toggled.insert(entry.path.clone());
            }
            if !tree.folders.contains_key(&entry.path) {
                tree.folders
                    .insert(entry.path.clone(), vec![Entry::notice("Loading…")]);
                self.send.send(json!({"type":"explorer.directory", "token":self.token, "path":entry.path.as_str()}));
            }
            tree.rebuild();
        } else {
            self.request += 1;
            self.preview = Some(Preview::new(entry.path.clone()));
            self.send.send(
                json!({"type":"explorer.preview", "token":self.token, "request":self.request,
                "path":entry.path.as_str()}),
            );
        }
        cx.notify();
    }
}

fn chevron(open: bool, size: f32) -> Svg {
    if open {
        icon("chevron-down", size)
    } else {
        icon("chevron-right", size)
    }
}

fn centered(message: SharedString) -> Div {
    h_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .justify_center()
        .p(space_px(12.))
        .text_color(rgb(SOFT()))
        .child(message)
}

impl Explorer {
    fn header(&self, cx: &Context<Self>) -> Div {
        h_flex()
            .w_full()
            .h(px(52.))
            .flex_shrink_0()
            .gap(space_px(4.))
            .px(space_px(8.))
            .border_b_1()
            .border_color(rgb(LINE()))
            .text_size(text_px(13.))
            .child(
                h_flex()
                    .id("files")
                    .h(px(28.))
                    .gap(space_px(6.))
                    .px(space_px(10.))
                    .rounded_full()
                    .cursor_pointer()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(FG()))
                    .bg(rgb(SELECTED()))
                    .child(icon("files", 14.))
                    .child("Files")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.preview.take().is_some() {
                            cx.notify();
                        }
                    })),
            )
            .child(
                h_flex()
                    .id("refresh-explorer")
                    .size(px(28.))
                    .justify_center()
                    .rounded_full()
                    .text_color(rgb(DIM()))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(FG())))
                    .tooltip(|w, c| Tooltip::new("Refresh").build(w, c))
                    .child(icon("refresh-cw", 13.))
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
    }

    fn tree_row(tree: &Tree, ix: usize, cx: &Context<Self>) -> AnyElement {
        let (depth, entry) = &tree.rows[ix];
        // The row is a rounded capsule inside the list's full-width slot, so hover reads as a
        // soft pill while the guide lines stay continuous.
        let slot = h_flex()
            .relative()
            .h(px(32.))
            .w_full()
            .px(space_px(6.))
            .py(space_px(1.))
            .children((0..*depth).map(|level| {
                div()
                    .absolute()
                    .left(px(19.5 + 16. * level as f32))
                    .top_0()
                    .bottom_0()
                    .w(px(1.))
                    .bg(rgb(LINE()))
            }));
        let row = h_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .rounded(radius_px(8.))
            .pl(space_px(6. + 16. * *depth as f32))
            .pr(space_px(8.))
            .gap(space_px(8.))
            .text_size(text_px(14.));
        if matches!(entry.kind, Kind::Notice) {
            return slot
                .child(
                    row.text_color(rgb(SOFT()))
                        .child(div().truncate().child(entry.name.clone())),
                )
                .into_any_element();
        }
        let hint = entry.path.to_string();
        let glyph = if entry.folder() {
            chevron(tree.expanded(&entry.path), 16.)
        } else {
            icon("file", 16.)
        };
        let entry = entry.clone();
        slot.child(
            row.id(("tree-row", ix))
                .cursor_pointer()
                .text_color(rgb(SOFT()))
                .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(FG())))
                .tooltip(move |w, c| Tooltip::new(hint.clone()).build(w, c))
                .child(glyph.text_color(rgb(DIM())))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(entry.name.clone()),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.select(&entry, cx))),
        )
        .into_any_element()
    }

    fn rows(&self, cx: &Context<Self>) -> AnyElement {
        let tree = &self.tree;
        if let [(0, entry)] = tree.rows.as_slice() {
            if matches!(entry.kind, Kind::Notice) {
                return centered(entry.name.clone()).into_any_element();
            }
        }
        uniform_list(
            "explorer-tree",
            tree.rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                range.map(|ix| Self::tree_row(&this.tree, ix, cx)).collect()
            }),
        )
        .track_scroll(tree.scroll.clone())
        .flex_1()
        .min_h_0()
        .w_full()
        .into_any_element()
    }

    fn preview(&self, preview: &Preview, cx: &Context<Self>) -> Div {
        let path = preview.path.clone();
        let header = h_flex()
            .id("back-to-tree")
            .h(px(40.))
            .w_full()
            .flex_shrink_0()
            .gap(space_px(8.))
            .px(space_px(12.))
            .border_b_1()
            .border_color(rgb(LINE()))
            .text_size(text_px(13.))
            .text_color(rgb(SOFT()))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(FG())))
            .tooltip(move |w, c| Tooltip::new(path.clone()).build(w, c))
            .child(icon("arrow-left", 15.))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .child(preview.path.clone()),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.preview = None;
                cx.notify();
            }));
        let pane = v_flex()
            .flex_1()
            .w_full()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(BG()))
            .child(header);
        if let Some(message) = &preview.notice {
            pane.child(centered(message.clone()))
        } else if let Some(image) = &preview.image {
            pane.child(img(image.clone()).w_full().flex_1().min_h_0())
        } else {
            pane.child(
                list(
                    preview.list.clone(),
                    cx.processor(|this, ix, _, _| this.preview.as_ref().unwrap().line(ix)),
                )
                .flex_1()
                .min_h_0()
                .w_full()
                .font_family(mono())
                .text_size(text_px(13.))
                .line_height(text_px(19.)),
            )
        }
    }
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(SIDE()))
            .border_l_1()
            .border_color(rgb(LINE()))
            .text_color(rgb(FG()))
            .child(self.header(cx));
        if let Some(preview) = &self.preview {
            return panel.child(self.preview(preview, cx));
        }
        panel.child(self.rows(cx))
    }
}
