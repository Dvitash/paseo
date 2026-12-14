use super::*;
use gpui_component::tooltip::Tooltip;
use std::collections::HashSet;

pub(super) fn decode_image(out: &Value) -> Option<Arc<Image>> {
    let format = ImageFormat::from_mime_type(out["mime"].as_str()?)?;
    let bytes = STANDARD.decode(out["base64"].as_str()?).ok()?;
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

pub(super) struct Overview {
    search: Entity<InputState>,
    width: u32,
    prune_at: usize,
    thumbnails: HashMap<String, Option<Arc<Image>>>,
    waiting: VecDeque<String>,
    loading: HashSet<String>,
}

impl Overview {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Plugins>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find a project"));
        cx.subscribe(&search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            search,
            width: 0,
            prune_at: 64,
            thumbnails: HashMap::new(),
            waiting: VecDeque::new(),
            loading: HashSet::new(),
        }
    }

    pub(super) fn clear_images(&mut self, cx: &mut App) {
        self.waiting.clear();
        self.loading.clear();
        self.prune_at = 64;
        for image in self.thumbnails.drain().filter_map(|(_, image)| image) {
            image.remove_asset(cx);
        }
    }

    fn image_paths(board: &Value, merged: bool) -> impl Iterator<Item = &str> {
        list(&board["projects"])
            .iter()
            .flat_map(|p| [&p["banner"], &p["icon"]])
            .chain([&board["icon"]])
            .chain(
                list(&board["groups"])
                    .iter()
                    .filter(move |g| merged || g["id"] != "merged")
                    .flat_map(|g| list(&g["slices"]))
                    .flat_map(|s| {
                        list(&s["shots"])
                            .iter()
                            .map(shot_thumbnail)
                            .chain(list(&s["videos"]).iter().map(|v| &v["poster"]))
                    }),
            )
            .filter_map(Value::as_str)
            .filter(|path| !path.is_empty())
    }

    pub(super) fn load_images(
        &mut self,
        board: &Value,
        merged: bool,
        cache: &BoardCache,
        sender: &Sender,
        cx: &mut App,
    ) {
        let prune = self.thumbnails.len() > self.prune_at;
        let mut current = HashSet::new();
        self.waiting.clear();
        for path in Self::image_paths(board, merged) {
            if self.thumbnails.contains_key(path) {
                if prune {
                    current.insert(path);
                }
            } else if !self.loading.contains(path) && current.insert(path) {
                self.waiting.push_back(path.to_owned());
            }
        }
        // Fetch only what's on screen. Occasionally trim assets not referenced
        // by the library or a warm board, without rewalking every board per push.
        if prune {
            if board["projects"].is_null() {
                current.extend(Self::image_paths(&cache.library, false));
            }
            for (saved, view) in &cache.recent {
                current.extend(Self::image_paths(saved, view.merged));
            }
            self.thumbnails.retain(|path, image| {
                if current.contains(path.as_str()) {
                    return true;
                }
                if let Some(image) = image.take() {
                    image.remove_asset(cx);
                }
                false
            });
            self.prune_at = self.thumbnails.len() + 64;
        }
        self.fetch(sender);
    }

    fn fetch(&mut self, sender: &Sender) {
        while self.loading.len() < 3 {
            let Some(path) = self.waiting.pop_front() else {
                break;
            };
            sender.send(json!({"type":"plugin.rpc", "token":{"thumb":path}, "method":"media.image", "input":{"path":path,"size":"thumb"}}));
            self.loading.insert(path);
        }
    }

    pub(super) fn receive(&mut self, e: &Value, sender: &Sender) {
        let path = text(&e["token"]["thumb"]);
        if self.loading.remove(path) {
            self.thumbnails
                .insert(path.to_owned(), decode_image(&e["output"]));
            self.fetch(sender);
        }
    }

    pub(super) fn failed(&self, path: &str) -> bool {
        matches!(self.thumbnails.get(path), Some(None))
    }

    pub(super) fn thumbnail_asset(&self, path: &str) -> Option<Arc<Image>> {
        self.thumbnails.get(path)?.clone()
    }

    pub(super) fn thumbnail(&self, path: &str) -> Option<Img> {
        self.thumbnail_asset(path)
            .map(|image| img(image).size_full())
    }

    pub(super) fn logo(&self, project: &Value) -> Div {
        self.emblem(project, 38.)
    }

    fn emblem(&self, project: &Value, size: f32) -> Div {
        let initials = text(&project["initials"]);
        let tile = div()
            .size(px(size))
            .flex_none()
            .rounded(radius_px(size * 0.23))
            .overflow_hidden();
        if let Some(image) = self.thumbnail(text(&project["icon"])) {
            return tile.child(image.object_fit(ObjectFit::Cover));
        }
        let color = tint(project);
        tile.flex()
            .items_center()
            .justify_center()
            .bg(rgba((color << 8) | 0x20))
            .text_color(rgb(color))
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(text_px(size * 0.39))
            .child(initials.to_owned())
    }
}

fn tint(project: &Value) -> u32 {
    let colors = [GREEN(), BLUE(), AMBER(), 0xc4abed, 0xe79a8b, 0x75cece];
    colors[text(&project["name"])
        .bytes()
        .map(usize::from)
        .sum::<usize>()
        % colors.len()]
}

pub(super) fn status(project: &Value) -> Div {
    let state = text(&project["status"]);
    let label = match state {
        "needs" => "Needs you",
        "working" => "Working",
        "stalled" => "Stalled",
        _ => "Idle",
    };
    let color = tone(state);
    div()
        .flex()
        .flex_none()
        .gap_1()
        .items_center()
        .child(div().size(px(6.)).bg(rgb(color)).rounded_full())
        .child(hint(label).text_color(rgb(color)))
}

impl Plugins {
    fn update_preference(&self, patch: Value) {
        self.sender
            .send(json!({"type":"plugin.preferences","patch":patch}));
    }

    pub(super) fn project_filters(&self, cx: &Context<Self>) -> Div {
        let projects = list(&self.cache.library["projects"]);
        let needs = projects
            .iter()
            .filter(|p| count(&p["attention"]) > 0)
            .count();
        let alphabetical = yes(&self.preferences["alphabetical"]);
        let compact = yes(&self.preferences["compact"]);
        row()
            .flex_none()
            .child(
                button(
                    cx,
                    format!("All projects  {}", projects.len()),
                    |s, _, _| s.needs_only = false,
                )
                .when(!self.needs_only, |d| d.bg(rgb(style::BUBBLE()))),
            )
            .child(
                button(cx, format!("Needs you  {needs}"), |s, _, _| {
                    s.needs_only = true
                })
                .when(self.needs_only, |d| {
                    d.bg(rgb(0x473923)).text_color(rgb(AMBER()))
                }),
            )
            .child(div().flex_1())
            .when(!self.needs_only, |d| {
                let mut views = div()
                    .flex()
                    .items_center()
                    .rounded_md()
                    .p(space_px(2.))
                    .bg(rgb(style::SIDE()));
                for (mode, glyph, label) in
                    [(false, "grid-2x2", "Grid"), (true, "list", "Compact list")]
                {
                    views = views.child(
                        div()
                            .id(glyph)
                            .size(px(28.))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(mode == compact, |el| el.bg(rgb(style::BUBBLE())))
                            .hover(|s| s.bg(rgb(style::SELECTED())))
                            .child(style::icon(glyph, 16.).text_color(rgb(if mode == compact {
                                style::FG()
                            } else {
                                MUTED()
                            })))
                            .tooltip(move |w, c| Tooltip::new(label).build(w, c))
                            .on_click(cx.listener(move |s, _, _, _| {
                                s.update_preference(json!({"compact":mode}))
                            })),
                    );
                }
                d.child(
                    button(
                        cx,
                        if alphabetical { "Name" } else { "Recent" },
                        move |s, _, _| {
                            s.update_preference(json!({"alphabetical":!alphabetical}));
                        },
                    )
                    .child(style::icon("arrow-down-up", 14.))
                    .tooltip(move |w, c| {
                        Tooltip::new(if alphabetical {
                            "Sort by recent activity"
                        } else {
                            "Sort by name"
                        })
                        .build(w, c)
                    }),
                )
                .child(views)
            })
            .child(
                div().w(px(208.)).max_w_full().child(
                    Input::new(&self.projects.search)
                        .prefix(style::icon("search", 14.))
                        .cleanable(true)
                        .text_size(text_px(13.)),
                ),
            )
            .when(!self.preference_error.is_empty(), |d| {
                d.child(hint(self.preference_error.clone()).text_color(rgb(RED())))
            })
    }

    fn library_cell(
        &self,
        project: &Value,
        pinned: bool,
        compact: bool,
        height: f32,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let repo = text(&project["repo"]).to_owned();
        let key = repo.clone();
        let pin = div()
            .id(SharedString::from(format!("pin-{repo}")))
            .size(px(28.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .hover(|s| s.bg(rgb(style::BUBBLE())))
            .tooltip(move |w, c| {
                Tooltip::new(if pinned {
                    "Unpin project"
                } else {
                    "Pin project"
                })
                .build(w, c)
            })
            .child(style::icon("pin", 16.).text_color(rgb(if pinned { AMBER() } else { MUTED() })))
            .on_click(cx.listener(move |s, _, _, c| {
                c.stop_propagation();
                s.update_preference(json!({"pin":{"repo":key,"pinned":!pinned}}));
            }));
        let title = title(text(&project["title"]).to_owned())
            .text_size(text_px(if compact { 15. } else { 17. }))
            .truncate();
        let active = count(&project["agents"]);
        let age = text(&project["lastActive"]);
        let metadata = div()
            .flex()
            .items_center()
            .gap_3()
            .min_w_0()
            .when(active > 0, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_color(rgb(GREEN()))
                        .child(style::icon("bot", 15.).text_color(rgb(GREEN())))
                        .child(format!(
                            "{active} active agent{}",
                            if active == 1 { "" } else { "s" }
                        )),
                )
            })
            .when(!age.is_empty(), |d| {
                d.child(hint(age.to_owned()).truncate())
            });
        let tile = div()
            .id(SharedString::from(repo.clone()))
            .flex()
            .min_w_0()
            .overflow_hidden()
            .rounded(radius_px(10.))
            .border_1()
            .border_color(rgb(style::BORDER()))
            .bg(rgb(style::PANEL()))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(style::SELECTED())).border_color(rgb(style::DIM())))
            .on_click(cx.listener(move |s, _, _, c| {
                s.navigate("board", Some(repo.clone()), c);
                c.notify();
            }));
        if compact {
            return tile
                .h(px(54.))
                .items_center()
                .px_3()
                .gap_3()
                .child(self.projects.logo(project))
                .child(div().flex_1().min_w_0().child(title))
                .child(metadata)
                .child(pin);
        }
        let cover = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(height))
            .overflow_hidden();
        let cover = if let Some(image) = self.projects.thumbnail(text(&project["banner"])) {
            cover.child(image.object_fit(ObjectFit::Cover))
        } else {
            let color = tint(project);
            cover
                .bg(linear_gradient(
                    125.,
                    linear_color_stop(rgba((color << 8) | 0x42), 0.),
                    linear_color_stop(rgb(style::SIDE()), 1.),
                ))
                .child(self.projects.emblem(project, (height * 0.54).min(100.)))
        };
        tile.flex_col().h(px(height + 68.)).child(cover).child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .pl_3()
                .pr_2()
                .py_2()
                .child(col().flex_1().gap_1().child(title).child(metadata))
                .child(pin),
        )
    }

    pub(super) fn projects(&self, cx: &Context<Self>) -> Div {
        let projects = list(&self.cache.library["projects"]);
        let needs = projects
            .iter()
            .filter(|p| count(&p["attention"]) > 0)
            .count();
        let query = self.projects.search.read(cx).value().trim().to_lowercase();
        let compact = !self.needs_only && yes(&self.preferences["compact"]);
        let width = self.projects.width;
        let columns = if self.needs_only {
            ((width + 12) / 292).max(1) as u16
        } else if compact {
            1
        } else {
            // Fit five on a desktop and keep wide screens from stretching the covers.
            ((width + 12) / 224).clamp(1, 5).max((width + 12) / 278) as u16
        };
        let height = (((width as f32 + 12.) / columns as f32 - 14.) * 9. / 16.)
            .round()
            .max(80.);
        let board = cx.weak_entity();
        let mut view = col()
            .gap_3()
            .on_children_prepainted(move |children, window, _| {
                let Some(grid) = children.first() else { return };
                let next = (grid.size.width / px(1.)).round() as u32;
                if next != width {
                    let board = board.clone();
                    window.on_next_frame(move |_, cx| {
                        let _ = board.update(cx, |this, cx| {
                            this.projects.width = next;
                            cx.notify();
                        });
                    });
                }
            });
        let mut grid = div()
            .grid()
            .grid_cols(columns)
            .gap(space_px(if compact { 4. } else { 12. }))
            .w_full()
            .flex_none();
        let pins = list(&self.preferences["pinned"]);
        let pinned = |p: &Value| pins.contains(&p["repo"]);
        let mut entries: Vec<_> = projects.iter().collect();
        if !self.needs_only {
            let alphabetical = yes(&self.preferences["alphabetical"]);
            let idle = |p: &Value| p["idle"].as_u64().unwrap_or(u64::MAX);
            entries.sort_by(|a, b| {
                pinned(b)
                    .cmp(&pinned(a))
                    .then_with(|| {
                        if alphabetical {
                            std::cmp::Ordering::Equal
                        } else {
                            idle(a).cmp(&idle(b))
                        }
                    })
                    .then_with(|| text(&a["title"]).cmp(text(&b["title"])))
            });
        }
        let mut any = false;
        for project in entries {
            let attention = count(&project["attention"]);
            if self.needs_only && attention == 0 {
                continue;
            }
            let repo = text(&project["repo"]);
            let name = text(&project["name"]);
            if !query.is_empty()
                && !name.to_lowercase().contains(&query)
                && !repo.to_lowercase().contains(&query)
                && !text(&project["title"]).to_lowercase().contains(&query)
            {
                continue;
            }
            any = true;
            if !self.needs_only {
                grid = grid.child(self.library_cell(project, pinned(project), compact, height, cx));
                continue;
            }
            let activity = text(&project["activity"]);
            let mut meta = div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(hint(format!("{} open", count(&project["open"]))))
                .child(hint(format!("{} merged", count(&project["merged"]))));
            if attention > 0 {
                meta = meta.child(hint(format!("{attention} waiting")).text_color(rgb(AMBER())));
            }
            let repo = repo.to_owned();
            grid = grid.child(
                card()
                    .id(SharedString::from(repo.clone()))
                    .h(px(122.))
                    .min_w_0()
                    .cursor_pointer()
                    .justify_between()
                    .border_color(rgb(if attention > 0 {
                        0x5b4932
                    } else {
                        style::BORDER()
                    }))
                    .hover(|s| s.bg(rgb(style::SELECTED())).border_color(rgb(style::DIM())))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .min_w_0()
                            .child(self.projects.logo(project))
                            .child(
                                col()
                                    .flex_1()
                                    .gap_0()
                                    .child(title(name.to_owned()).truncate())
                                    .child(status(project)),
                            )
                            .child(style::icon("chevron-right", 15.)),
                    )
                    .child(
                        hint(if !activity.is_empty() {
                            activity.to_owned()
                        } else if !text(&project["lastActive"]).is_empty() {
                            format!("Last active {}", text(&project["lastActive"]))
                        } else {
                            repo.clone()
                        })
                        .truncate(),
                    )
                    .child(meta)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.navigate("board", Some(repo.clone()), cx);
                        cx.notify();
                    })),
            );
        }
        if any {
            view = view.child(grid);
        } else {
            view = view.child(hint(if projects.is_empty() {
                "No projects on this board."
            } else if self.needs_only && needs == 0 {
                "Nothing needs your attention."
            } else {
                "No matching projects."
            }));
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::{BoardCache, BoardView, Overview};
    use serde_json::json;

    #[test]
    fn cold_preview_and_late_sidebar_updates_do_not_replace_a_visited_board() {
        let mut cache = BoardCache::default();
        let mut board = json!({"focus":"a", "name":"Current A"});
        let mut view = BoardView {
            merged: true,
            ..BoardView::default()
        };
        cache.preview(&json!({"focus":"b", "name":"Preview B"}));
        cache.switch(Some("b"), &mut board, &mut view);
        assert_eq!(board["name"], "Preview B");
        assert!(!view.merged);

        cache.preview(&json!({"focus":"a", "name":"Stale A"}));
        cache.switch(Some("unseen"), &mut board, &mut view);
        assert!(board.is_null());
        cache.switch(Some("a"), &mut board, &mut view);
        assert_eq!(board["name"], "Current A");
        assert!(view.merged);
    }

    #[test]
    fn cards_load_every_visible_shot_and_use_versioned_thumbnails() {
        let board = json!({"groups":[
            {"id":"ready","slices":[{"shots":[
                {"path":"one","thumb":"one-v2.jpg"},{"path":"two","thumb":null},
                {"path":"three","thumb":""},{"path":"four"}
            ],"videos":[{"poster":"clip.jpg"}]}]},
            {"id":"merged","slices":[{"shots":[{"path":"hidden"}]}]}
        ]});
        let paths = Overview::image_paths(&board, false).collect::<Vec<_>>();
        assert_eq!(paths, ["one-v2.jpg", "two", "three", "four", "clip.jpg"]);
        assert!(Overview::image_paths(&board, true).any(|path| path == "hidden"));
    }
}
