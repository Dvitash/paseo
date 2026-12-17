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
                        let previous = &s["review"]["previous"];
                        list(&s["shots"])
                            .iter()
                            .chain(list(&previous["shots"]))
                            .map(shot_thumbnail)
                            .chain(
                                list(&s["videos"])
                                    .iter()
                                    .chain(list(&previous["videos"]))
                                    .map(|v| &v["poster"]),
                            )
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
    let colors = [
        style::SUCCESS(),
        BLUE(),
        AMBER(),
        style::VIOLET(),
        style::ROSE(),
        style::CYAN(),
    ];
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
        .child(
            hint(label)
                .text_color(rgb(color))
                .font_weight(FontWeight::MEDIUM),
        )
}

/// One capture of a card: a screenshot or a video clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Capture<'a> {
    Shot(&'a Value),
    Video(&'a Value),
}

impl<'a> Capture<'a> {
    fn name(self) -> &'a str {
        match self {
            Capture::Shot(shot) => text(&shot["name"]),
            Capture::Video(video) => text(&video["label"]),
        }
    }

    fn is_video(self) -> bool {
        matches!(self, Capture::Video(_))
    }
}

/// The version the user sent back beside today's, row by row: a retake keeps
/// its file name, so captures pair by kind and name first, and what is left
/// pairs in order within its kind. Today's order leads; captures that are
/// gone come last.
pub(super) fn review_pairs<'a>(
    previous: &'a Value,
    current: &'a Value,
) -> Vec<(Option<Capture<'a>>, Option<Capture<'a>>)> {
    let captures = |media: &'a Value| {
        list(&media["shots"])
            .iter()
            .map(Capture::Shot)
            .chain(list(&media["videos"]).iter().map(Capture::Video))
            .collect::<Vec<_>>()
    };
    let before = captures(previous);
    let now = captures(current);
    let mut used = vec![false; before.len()];
    let mut pairs: Vec<(Option<Capture<'a>>, Option<Capture<'a>>)> = now
        .iter()
        .map(|&capture| {
            let found = before.iter().enumerate().position(|(i, old)| {
                !used[i]
                    && old.is_video() == capture.is_video()
                    && !capture.name().is_empty()
                    && old.name() == capture.name()
            });
            if let Some(i) = found {
                used[i] = true;
            }
            (found.map(|i| before[i]), Some(capture))
        })
        .collect();
    let mut left = before
        .iter()
        .enumerate()
        .filter(|(i, _)| !used[*i])
        .map(|(_, capture)| Some(*capture))
        .collect::<Vec<_>>();
    for pair in pairs.iter_mut().filter(|pair| pair.0.is_none()) {
        let video = pair.1.is_some_and(Capture::is_video);
        if let Some(slot) = left
            .iter_mut()
            .find(|old| old.is_some_and(|old| old.is_video() == video))
        {
            pair.0 = slot.take();
        }
    }
    pairs.extend(
        left.into_iter()
            .flatten()
            .map(|capture| (Some(capture), None)),
    );
    pairs
}

impl Plugins {
    /// A Ready card's review, results first: whether its checks passed on the
    /// submitted revision (expand for each one), then after a send-back the
    /// feedback given and the version it was given on beside today's.
    pub(super) fn card_review(&self, mut card: Div, sl: &Value, cx: &Context<Self>) -> Div {
        let review = &sl["review"];
        if !review.is_object() {
            return card;
        }
        let id = text(&sl["id"]).to_owned();
        let result = text(&review["result"]);
        if !result.is_empty() {
            let open = self.view.checks_open.contains(&id);
            let color = if yes(&review["ok"]) { GREEN() } else { RED() };
            let toggle = id.clone();
            card = card.child(
                div()
                    .id("review-checks")
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded(radius_px(10.))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(style::SELECTED())))
                    .child(
                        style::icon(
                            if yes(&review["ok"]) {
                                "circle-check"
                            } else {
                                "circle-alert"
                            },
                            15.,
                        )
                        .text_color(rgb(color)),
                    )
                    .child(
                        div()
                            .text_color(rgb(color))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(result.to_owned()),
                    )
                    .child(
                        style::icon(
                            if open {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            14.,
                        )
                        .text_color(rgb(MUTED())),
                    )
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.view.checks_open.remove(&toggle) {
                            s.view.checks_open.insert(toggle.clone());
                        }
                        cx.notify();
                    })),
            );
            if open {
                let mut rows = col().gap_1().pl_6();
                for (i, check) in list(&review["checks"]).iter().enumerate() {
                    let ok = yes(&check["ok"]);
                    let label: SharedString = text(&check["label"]).to_owned().into();
                    rows = rows.child(
                        div()
                            .id(("review-check", i))
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                style::icon(if ok { "check" } else { "x" }, 13.)
                                    .text_color(rgb(if ok { GREEN() } else { RED() })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(style::mono())
                                    .text_size(text_px(12.))
                                    .child(label.clone()),
                            )
                            .when(yes(&check["again"]), |d| {
                                d.child(hint("passed again").text_color(rgb(GREEN())))
                            })
                            .tooltip(move |w, cx| Tooltip::new(label.clone()).build(w, cx)),
                    );
                }
                card = card.child(rows);
            }
        }
        let previous = &review["previous"];
        if !previous.is_object() {
            return card;
        }
        let feedback = text(&review["feedback"]);
        if !feedback.is_empty() {
            let full: SharedString = feedback.to_owned().into();
            let when = text(&review["feedbackAgo"]);
            card = card.child(
                col()
                    .gap_1()
                    .pl_3()
                    .border_l_2()
                    .border_color(rgba((AMBER() << 8) | 0x99))
                    .child(
                        row()
                            .gap_1()
                            .child(style::icon("message-square", 13.).text_color(rgb(AMBER())))
                            .child(hint(if when.is_empty() {
                                "Your feedback".to_owned()
                            } else {
                                format!("Your feedback · {when}")
                            })),
                    )
                    .child(
                        div()
                            .id("review-feedback")
                            .line_height(text_px(19.))
                            .line_clamp(3)
                            .child(full.clone())
                            .tooltip(move |w, cx| Tooltip::new(full.clone()).build(w, cx)),
                    ),
            );
        }
        if yes(&review["unchanged"]) {
            card = card.child(
                hint("Resubmitted without new commits since your feedback")
                    .text_color(rgb(AMBER())),
            );
        }
        let pairs = review_pairs(previous, sl);
        if pairs.is_empty() {
            return card;
        }
        let width = self.project_width.saturating_sub(36);
        let height = (((width + 10) as f32 / 2. - 10.) * 9. / 16.)
            .round()
            .clamp(100., 240.);
        let column = |label: &str, caption: &str| {
            col()
                .flex_1()
                .min_w_0()
                .gap_0()
                .child(hint(label.to_owned()).font_weight(FontWeight::MEDIUM))
                .when(!caption.is_empty(), |d| {
                    d.child(hint(caption.to_owned()).truncate())
                })
        };
        let mut compare = col().gap(space_px(10.)).child(
            div()
                .flex()
                .gap(space_px(10.))
                .child(column("Before your feedback", text(&previous["changes"])))
                .child(column("Now", text(&sl["changes"]))),
        );
        for (i, (before, now)) in pairs.into_iter().enumerate() {
            // Only today's captures carry the card, so only they can be annotated.
            let tile = |capture: Option<Capture>, slot: &'static str, slice: Option<&Value>| {
                let frame = div().id((slot, i)).flex_1().min_w_0();
                match capture {
                    Some(Capture::Shot(shot)) => {
                        frame.child(self.shot_tile(i, shot, height, slice, cx))
                    }
                    Some(Capture::Video(video)) => {
                        frame.child(self.video_tile(i, video, height, slice, cx))
                    }
                    None => frame
                        .h(px(height + 28.) + gpui::px(2.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(radius_px(10.))
                        .border_1()
                        .border_color(rgb(style::LINE()))
                        .child(hint(if slot == "review-before" {
                            "Not in that version"
                        } else {
                            "No longer shown"
                        })),
                }
            };
            compare = compare.child(
                div()
                    .flex()
                    .gap(space_px(10.))
                    .child(tile(before, "review-before", None))
                    .child(tile(now, "review-now", Some(sl))),
            );
        }
        card.child(compare)
    }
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
                .when(!self.needs_only, |d| {
                    d.bg(rgb(style::SELECTED())).text_color(rgb(style::FG()))
                })
                .when(self.needs_only, |d| d.text_color(rgb(MUTED()))),
            )
            .child(
                button(cx, format!("Needs you  {needs}"), |s, _, _| {
                    s.needs_only = true
                })
                .when(self.needs_only, |d| {
                    d.bg(rgba((AMBER() << 8) | 0x2b)).text_color(rgb(AMBER()))
                })
                .when(!self.needs_only, |d| d.text_color(rgb(MUTED()))),
            )
            .child(div().flex_1())
            .when(!self.needs_only, |d| {
                let mut views = div()
                    .flex()
                    .items_center()
                    .rounded_full()
                    .p(space_px(2.))
                    .bg(rgb(style::FIELD()));
                for (mode, glyph, label) in
                    [(false, "grid-2x2", "Grid"), (true, "list", "Compact list")]
                {
                    views = views.child(
                        div()
                            .id(glyph)
                            .size(px(28.))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .when(mode == compact, |el| {
                                el.bg(rgb(style::PANEL()))
                                    .border_1()
                                    .border_color(rgb(style::LINE()))
                            })
                            .hover(|s| s.bg(rgb(style::BUBBLE())))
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
                        .text_color(rgb(ACCENT()))
                        .child(style::icon("bot", 15.).text_color(rgb(ACCENT())))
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
            .rounded(radius_px(14.))
            .border_1()
            .border_color(rgb(style::LINE()))
            .bg(rgb(style::PANEL()))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(style::HOVER())).border_color(rgb(style::BORDER())))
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
                    .border_color(if attention > 0 {
                        rgba((AMBER() << 8) | 0x66)
                    } else {
                        rgb(style::LINE())
                    })
                    .hover(|s| s.bg(rgb(style::HOVER())).border_color(rgb(style::BORDER())))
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
    use super::{BoardCache, BoardView, Capture, Overview, review_pairs};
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
    fn review_pairs_match_retakes_by_name_and_keep_unmatched_captures() {
        let previous = json!({
            "shots":[{"name":"menu.png"},{"name":"old-only.png"},{"name":"hud.png"}],
            "videos":[{"label":"Walk"}]
        });
        let current = json!({
            "shots":[{"name":"hud.png"},{"name":"new.png"},{"name":"menu.png"}],
            "videos":[{"label":"Run"},{"label":"Walk"}]
        });
        let name = |c: Option<Capture>| match c {
            Some(Capture::Shot(v)) => format!("shot:{}", v["name"].as_str().unwrap()),
            Some(Capture::Video(v)) => format!("video:{}", v["label"].as_str().unwrap()),
            None => "-".into(),
        };
        let pairs = review_pairs(&previous, &current)
            .into_iter()
            .map(|(a, b)| (name(a), name(b)))
            .collect::<Vec<_>>();
        let expected = [
            ("shot:hud.png", "shot:hud.png"),
            // An unmatched capture of today's fills with what the old version had left.
            ("shot:old-only.png", "shot:new.png"),
            ("shot:menu.png", "shot:menu.png"),
            ("-", "video:Run"),
            ("video:Walk", "video:Walk"),
        ]
        .map(|(a, b)| (a.to_owned(), b.to_owned()));
        assert_eq!(pairs, expected);
    }

    #[test]
    fn review_pairs_never_pair_a_shot_with_a_video_and_list_removed_captures() {
        let previous = json!({"shots":[{"name":"clip"}],"videos":[]});
        let current = json!({"shots":[],"videos":[{"label":"clip"}]});
        let pairs = review_pairs(&previous, &current);
        assert_eq!(
            pairs,
            [
                (None, Some(Capture::Video(&current["videos"][0]))),
                (Some(Capture::Shot(&previous["shots"][0])), None),
            ]
        );

        let before = json!({"shots":[{"name":"a"},{"name":"b"}]});
        let now = json!({"shots":[{"name":"b"}]});
        let removed = review_pairs(&before, &now);
        assert_eq!(
            removed,
            [
                (
                    Some(Capture::Shot(&before["shots"][1])),
                    Some(Capture::Shot(&now["shots"][0]))
                ),
                (Some(Capture::Shot(&before["shots"][0])), None),
            ]
        );
        assert!(review_pairs(&json!({}), &json!({})).is_empty());
    }

    #[test]
    fn review_previous_media_loads_thumbnails_and_posters() {
        let board = json!({"groups":[{"id":"ready","slices":[{
            "shots":[{"path":"now.png"}],
            "review":{"previous":{"shots":[{"path":"before.png","thumb":"before-t.jpg"}],
                                  "videos":[{"poster":"before-clip.jpg"}]}}
        }]}]});
        let paths = Overview::image_paths(&board, false).collect::<Vec<_>>();
        assert_eq!(paths, ["now.png", "before-t.jpg", "before-clip.jpg"]);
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
