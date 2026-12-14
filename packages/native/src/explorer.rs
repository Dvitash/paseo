use crate::{
    bridge::Sender,
    style::{
        ACCENT, BG, DIM, FG, HOVER, LINE, REMOVED, SELECTED, SIDE, SOFT, icon, px, radius_px,
        space_px, text_px,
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
    Change {
        added: u64,
        removed: u64,
        commit: Option<SharedString>,
    },
    Commit {
        short: SharedString,
        author: SharedString,
    },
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

    fn change(file: &Value, name: &str, commit: Option<SharedString>) -> Self {
        Self {
            name: SharedString::new(name),
            path: SharedString::new(text(file, "path")),
            kind: Kind::Change {
                added: file["additions"].as_u64().unwrap_or_default(),
                removed: file["deletions"].as_u64().unwrap_or_default(),
                commit,
            },
        }
    }

    fn folder(&self) -> bool {
        matches!(self.kind, Kind::Folder | Kind::Commit { .. })
    }
}

// A directory is populated by a daemon listing in Files, by the diff's paths in
// Changes, and by the commit's own file list in history. Virtualize the visible
// rows in all three, without re-walking the tree on every frame.
struct Tree {
    folders: HashMap<SharedString, Vec<Entry>>,
    expanded_by_default: bool,
    toggled: HashSet<SharedString>,
    rows: Vec<(usize, Entry)>,
    scroll: UniformListScrollHandle,
    pending_offset: Option<Point<Pixels>>,
}

impl Tree {
    fn new(expanded_by_default: bool) -> Self {
        Self {
            folders: HashMap::new(),
            expanded_by_default,
            toggled: HashSet::new(),
            rows: vec![(0, Entry::notice("Loading…"))],
            scroll: UniformListScrollHandle::new(),
            pending_offset: None,
        }
    }

    fn expanded(&self, path: &SharedString) -> bool {
        self.expanded_by_default != self.toggled.contains(path)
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

    fn set(&mut self, path: &str, mut entries: Vec<Entry>, event: &Value, empty: &str) {
        if entries.is_empty() {
            entries.push(Entry::notice(event["notice"].as_str().unwrap_or(empty)));
        }
        self.folders.insert(SharedString::new(path), entries);
        self.rebuild();
        if self.pending_offset.is_some()
            && self.folders.contains_key(ROOT)
            && (self.expanded_by_default
                || self.toggled.iter().all(|p| self.folders.contains_key(p))
                || event["type"] == "explorer.commits")
            && let Some(offset) = self.pending_offset.take()
        {
            self.scroll.0.borrow().base_handle.set_offset(offset);
        }
    }

    fn directory(&mut self, event: &Value) {
        let entries = array(event, "entries")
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
        self.set(text(event, "path"), entries, event, "Empty directory");
    }

    fn changes(&mut self, event: &Value) {
        self.folders.clear();
        for file in array(event, "files") {
            let path = text(file, "path");
            let mut parent = ROOT;
            for (end, _) in path.match_indices('/') {
                let folder = &path[..end];
                if !self.folders.contains_key(folder) {
                    let key = SharedString::new(folder);
                    self.folders
                        .entry(SharedString::new(parent))
                        .or_default()
                        .push(Entry {
                            name: SharedString::new(folder.rsplit('/').next().unwrap()),
                            path: key.clone(),
                            kind: Kind::Folder,
                        });
                    self.folders.insert(key, vec![]);
                }
                parent = folder;
            }
            let name = path.rsplit('/').next().unwrap();
            self.folders
                .entry(SharedString::new(parent))
                .or_default()
                .push(Entry::change(file, name, None));
        }
        for entries in self.folders.values_mut() {
            entries.sort_by(|a, b| {
                b.folder()
                    .cmp(&a.folder())
                    .then_with(|| a.name.as_str().cmp(b.name.as_str()))
            });
        }
        let mut root = self.folders.remove(ROOT).unwrap_or_default();
        if event["truncated"] == true {
            root.push(Entry::notice("Diff too large to show in full"));
        }
        self.set(ROOT, root, event, "No changes");
    }

    fn commits(&mut self, event: &Value) {
        let mut entries = Vec::new();
        for commit in array(event, "commits") {
            let sha = SharedString::new(text(commit, "sha"));
            let mut files: Vec<_> = array(commit, "files")
                .iter()
                .map(|file| Entry::change(file, text(file, "path"), Some(sha.clone())))
                .collect();
            if files.is_empty() {
                files.push(Entry::notice("No files changed"));
            }
            self.folders.insert(sha.clone(), files);
            entries.push(Entry {
                path: sha,
                name: SharedString::new(text(commit, "subject")),
                kind: Kind::Commit {
                    short: SharedString::new(text(commit, "shortSha")),
                    author: format!(
                        "{} · {}",
                        text(commit, "authorName"),
                        text(commit, "authorDate")
                    )
                    .into(),
                },
            });
        }
        self.set(ROOT, entries, event, "No commits");
    }
}

struct Preview {
    path: SharedString,
    sha: Option<String>,
    pending_top: Option<ListOffset>,
    notice: Option<SharedString>,
    image: Option<Arc<Image>>,
    text: String,
    lines: Vec<Range<usize>>,
    diff: bool,
    list: ListState,
}

impl Preview {
    fn new(path: SharedString) -> Self {
        Self {
            path,
            sha: None,
            pending_top: None,
            notice: Some("Loading…".into()),
            image: None,
            text: String::new(),
            lines: vec![],
            diff: false,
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
            self.diff = event["diff"] == true;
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
        let mut row = h_flex()
            .w_full()
            .items_start()
            .min_h(px(18.))
            .px(space_px(8.))
            .gap(space_px(8.));
        if self.diff {
            row = match line.as_bytes().first() {
                Some(b'+') => row.bg(rgb(0x193329)).text_color(rgb(ACCENT())),
                Some(b'-') => row.bg(rgb(0x382322)).text_color(rgb(REMOVED())),
                Some(b'@') => row.bg(rgb(SELECTED())).text_color(rgb(SOFT())),
                _ => row,
            };
        } else {
            row = row.child(
                div()
                    .w(px(36.))
                    .flex_shrink_0()
                    .text_right()
                    .text_color(rgb(DIM()))
                    .child((index + 1).to_string()),
            );
        }
        row.child(div().flex_1().min_w_0().child(SharedString::new(line)))
            .into_any_element()
    }
}

#[cfg(target_os = "linux")]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Reload {
    cwd: String,
    files: bool,
    mode: String,
    tree: TreeState,
    commits: Option<TreeState>,
    preview: Option<(String, Option<String>, usize, Pixels)>,
}

#[cfg(target_os = "linux")]
#[derive(serde::Serialize, serde::Deserialize)]
struct TreeState {
    toggled: Vec<String>,
    offset: Point<Pixels>,
}

#[cfg(target_os = "linux")]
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
    tab: &'static str,
    mode: &'static str,
    branch: SharedString,
    base: SharedString,
    tree: Tree,
    commits: Option<Tree>,
    request: u64,
    preview: Option<Preview>,
}

impl Explorer {
    pub fn new(send: Sender) -> Self {
        Self {
            send,
            cwd: String::new(),
            token: 0,
            tab: "changes",
            mode: "all",
            branch: "".into(),
            base: "".into(),
            tree: Tree::new(true),
            commits: None,
            request: 0,
            preview: None,
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn snapshot(&self) -> Option<Reload> {
        if self.cwd.is_empty() {
            return None;
        }
        Some(Reload {
            cwd: self.cwd.clone(),
            files: self.tab == "files",
            mode: self.mode.to_owned(),
            tree: self.tree.snapshot(),
            commits: self.commits.as_ref().map(Tree::snapshot),
            preview: self.preview.as_ref().map(|view| {
                let top = view
                    .pending_top
                    .unwrap_or_else(|| view.list.logical_scroll_top());
                (
                    view.path.to_string(),
                    view.sha.clone(),
                    top.item_ix,
                    top.offset_in_item,
                )
            }),
        })
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn restore(&mut self, cwd: &str, state: Reload, cx: &mut Context<Self>) {
        if state.cwd != cwd {
            return self.open(cwd, cx);
        }
        self.cwd = state.cwd;
        self.tab = if state.files { "files" } else { "changes" };
        self.mode = match state.mode.as_str() {
            "base" => "base",
            "uncommitted" => "uncommitted",
            _ => "all",
        };
        self.reload(cx);
        self.tree.restore(state.tree);
        if state.files {
            for path in &self.tree.toggled {
                self.send.send(
                    json!({"type":"explorer.directory", "token":self.token, "path":path.as_str()}),
                );
            }
        }
        if let Some(commits) = state.commits {
            let mut tree = Tree::new(false);
            tree.restore(commits);
            self.commits = Some(tree);
            self.send
                .send(json!({"type":"explorer.commits", "token":self.token}));
        }
        if let Some((path, sha, item_ix, offset_in_item)) = state.preview {
            let mut preview = Preview::new(path.into());
            preview.pending_top = Some(ListOffset {
                item_ix,
                offset_in_item,
            });
            preview.sha = sha;
            self.preview = Some(preview);
        }
    }

    pub fn open(&mut self, cwd: &str, cx: &mut Context<Self>) {
        if self.cwd != cwd {
            self.cwd = cwd.to_owned();
            self.mode = "all";
        }
        self.reload(cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.token += 1;
        self.send.send(json!({"type":"explorer.close"}));
        self.cwd.clear();
        self.branch = "".into();
        self.base = "".into();
        self.preview = None;
        self.commits = None;
        self.tree = Tree::new(self.tab == "changes");
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.cwd.is_empty() {
            self.close(cx);
            self.tree.rows = vec![(0, Entry::notice("No workspace selected"))];
            return;
        }
        self.token += 1;
        self.tree = Tree::new(self.tab == "changes");
        self.branch = "".into();
        self.base = "".into();
        self.preview = None;
        self.commits = None;
        self.send.send(
            json!({"type":"explorer.open", "token":self.token, "cwd":self.cwd,
            "tab":self.tab, "mode":self.mode}),
        );
        cx.notify();
    }

    pub fn event(&mut self, event: &Value, cx: &mut Context<Self>) {
        if event["token"].as_u64() != Some(self.token) {
            return;
        }
        // A diff preview needs the bridge's file snapshot before it can open.
        if (event["type"] == "explorer.changes"
            || (event["type"] == "explorer.directory" && event["path"] == ROOT))
            && let Some(view) = self.preview.as_ref()
            && view.pending_top.is_some()
            && self.request == 0
        {
            self.request += 1;
            self.send.send(
                json!({"type":"explorer.preview","token":self.token,"request":self.request,
                "path":view.path.as_str(),"sha":view.sha}),
            );
        }
        match text(event, "type") {
            "explorer.directory" => self.tree.directory(event),
            "explorer.changes" => {
                self.branch = SharedString::new(text(event, "branch"));
                self.base = SharedString::new(text(event, "base"));
                self.mode = match text(event, "mode") {
                    "base" => "base",
                    "uncommitted" => "uncommitted",
                    _ => "all",
                };
                self.tree.changes(event);
            }
            "explorer.commits" => {
                if let Some(tree) = &mut self.commits {
                    tree.commits(event);
                }
            }
            "explorer.preview" if event["request"].as_u64() == Some(self.request) => {
                if let Some(preview) = &mut self.preview {
                    preview.load(event);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    fn select(&mut self, entry: &Entry, history: bool, cx: &mut Context<Self>) {
        if entry.folder() {
            let tree = if history {
                self.commits.as_mut().unwrap()
            } else {
                &mut self.tree
            };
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
            let sha = match &entry.kind {
                Kind::Change {
                    commit: Some(sha), ..
                } => Some(sha.as_str()),
                _ => None,
            };
            self.request += 1;
            let mut preview = Preview::new(entry.path.clone());
            preview.sha = sha.map(str::to_owned);
            self.preview = Some(preview);
            self.send.send(
                json!({"type":"explorer.preview", "token":self.token, "request":self.request,
                "path":entry.path.as_str(), "sha":sha}),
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
    fn tab_button(
        &self,
        tab: &'static str,
        name: &'static str,
        glyph: Svg,
        width: f32,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.tab == tab;
        h_flex()
            .id(tab)
            .h(px(28.))
            .w(px(width))
            .gap(space_px(4.))
            .pl(space_px(8.))
            .rounded(radius_px(6.))
            .cursor_pointer()
            .text_color(rgb(if selected { FG() } else { SOFT() }))
            .when(selected, |el| el.bg(rgb(SELECTED())))
            .when(!selected, |el| {
                el.hover(|s| s.bg(rgb(HOVER())).text_color(rgb(FG())))
            })
            .child(glyph)
            .child(name)
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.tab != tab {
                    this.tab = tab;
                    this.reload(cx);
                } else if this.preview.take().is_some() {
                    cx.notify();
                }
            }))
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        h_flex()
            .w_full()
            .h(px(36.))
            .flex_shrink_0()
            .gap(space_px(4.))
            .px(space_px(4.))
            .border_b_1()
            .border_color(rgb(LINE()))
            .child(self.tab_button("files", "Files", icon("files", 14.), 70., cx))
            .child(self.tab_button("changes", "Changes", icon("file-diff", 14.), 99., cx))
            .child(
                h_flex()
                    .id("refresh-explorer")
                    .size(px(28.))
                    .justify_center()
                    .rounded(radius_px(6.))
                    .text_color(rgb(DIM()))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(FG())))
                    .tooltip(|w, c| Tooltip::new("Refresh").build(w, c))
                    .child(icon("refresh-cw", 13.))
                    .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
    }

    fn branch_bar(&self, cx: &Context<Self>) -> Div {
        let (label, next) = match self.mode {
            "uncommitted" => ("Uncommitted", "base"),
            "base" => ("Committed", "all"),
            _ => ("All changes", "uncommitted"),
        };
        let details = format!("{} · Compare with {}", self.branch, self.base);
        h_flex()
            .w_full()
            .h(px(38.))
            .flex_shrink_0()
            .px(space_px(12.))
            .gap(space_px(6.))
            .text_color(rgb(SOFT()))
            .text_size(text_px(13.))
            .border_b_1()
            .border_color(rgb(LINE()))
            .child(icon("git-branch", 14.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.branch.clone()),
            )
            .child(
                h_flex()
                    .id("change-mode")
                    .gap(space_px(5.))
                    .px(space_px(6.))
                    .h(px(26.))
                    .rounded(radius_px(5.))
                    .child(label)
                    .when(!self.base.is_empty(), |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(FG())))
                            .tooltip(move |w, c| Tooltip::new(details.clone()).build(w, c))
                            .child(icon("repeat", 12.))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mode = next;
                                this.reload(cx);
                            }))
                    }),
            )
    }

    fn tree_row(tree: &Tree, history: bool, ix: usize, cx: &Context<Self>) -> AnyElement {
        let (depth, entry) = &tree.rows[ix];
        let row = h_flex()
            .relative()
            .h(px(32.))
            .w_full()
            .overflow_hidden()
            .pl(space_px(12. + 16. * *depth as f32))
            .pr(space_px(8.))
            .gap(space_px(8.))
            .children((0..*depth).map(|level| {
                div()
                    .absolute()
                    .left(px(19.5 + 16. * level as f32))
                    .top_0()
                    .bottom_0()
                    .w(px(1.))
                    .bg(rgb(LINE()))
            }));
        if matches!(entry.kind, Kind::Notice) {
            return row
                .text_color(rgb(SOFT()))
                .child(div().truncate().child(entry.name.clone()))
                .into_any_element();
        }
        let hint = match &entry.kind {
            Kind::Commit { author, .. } => format!("{}\n{author}\n{}", entry.name, entry.path),
            _ => entry.path.to_string(),
        };
        let glyph = if entry.folder() {
            chevron(tree.expanded(&entry.path), 16.)
        } else {
            icon("file", 16.)
        };
        let entry = entry.clone();
        let mut row = row
            .id((if history { "commit-row" } else { "tree-row" }, ix))
            .cursor_pointer()
            .text_color(rgb(0xc3c4c4))
            .hover(|s| s.bg(rgb(HOVER())).text_color(rgb(FG())))
            .tooltip(move |w, c| Tooltip::new(hint.clone()).build(w, c))
            .child(glyph.text_color(rgb(DIM())))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(entry.name.clone()),
            );
        match &entry.kind {
            Kind::Change { added, removed, .. } => {
                row = row.child(
                    h_flex()
                        .gap(space_px(5.))
                        .text_size(text_px(12.))
                        .child(div().text_color(rgb(ACCENT())).child(format!("+{added}")))
                        .child(
                            div()
                                .text_color(rgb(REMOVED()))
                                .child(format!("-{removed}")),
                        ),
                );
            }
            Kind::Commit { short, .. } => {
                row = row.child(
                    div()
                        .text_size(text_px(12.))
                        .text_color(rgb(SOFT()))
                        .child(short.clone()),
                );
            }
            _ => {}
        }
        row.on_click(cx.listener(move |this, _, _, cx| this.select(&entry, history, cx)))
            .into_any_element()
    }

    fn rows(&self, tree: &Tree, history: bool, cx: &Context<Self>) -> AnyElement {
        if let [(0, entry)] = tree.rows.as_slice() {
            if matches!(entry.kind, Kind::Notice) {
                return centered(entry.name.clone()).into_any_element();
            }
        }
        uniform_list(
            if history { "commits" } else { "explorer-tree" },
            tree.rows.len(),
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let tree = if history {
                    this.commits.as_ref().unwrap()
                } else {
                    &this.tree
                };
                range
                    .map(|ix| Self::tree_row(tree, history, ix, cx))
                    .collect()
            }),
        )
        .track_scroll(tree.scroll.clone())
        .flex_1()
        .min_h_0()
        .w_full()
        .into_any_element()
    }

    fn history(&self, cx: &Context<Self>) -> Div {
        v_flex()
            .w_full()
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(LINE()))
            .when(self.commits.is_some(), |el| el.h(relative(0.4)))
            .child(
                h_flex()
                    .id("toggle-commits")
                    .w_full()
                    .h(px(32.))
                    .flex_shrink_0()
                    .pl(space_px(13.))
                    .gap(space_px(10.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER())))
                    .child(chevron(self.commits.is_some(), 12.).text_color(rgb(SOFT())))
                    .child(div().font_weight(FontWeight::MEDIUM).child("Commits"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.commits.take().is_none() {
                            this.commits = Some(Tree::new(false));
                            this.send
                                .send(json!({"type":"explorer.commits", "token":this.token}));
                        }
                        cx.notify();
                    })),
            )
            .when_some(self.commits.as_ref(), |el, tree| {
                el.child(self.rows(tree, true, cx))
            })
    }

    fn preview(&self, preview: &Preview, cx: &Context<Self>) -> Div {
        let path = preview.path.clone();
        let header = h_flex()
            .id("back-to-tree")
            .h(px(34.))
            .w_full()
            .flex_shrink_0()
            .gap(space_px(8.))
            .px(space_px(12.))
            .border_b_1()
            .border_color(rgb(LINE()))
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
                .font_family("monospace")
                .text_size(text_px(12.))
                .line_height(text_px(18.)),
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
        panel
            .when(self.tab == "changes" && !self.branch.is_empty(), |el| {
                el.child(self.branch_bar(cx))
            })
            .child(self.rows(&self.tree, false, cx))
            .when(self.tab == "changes", |el| el.child(self.history(cx)))
    }
}
