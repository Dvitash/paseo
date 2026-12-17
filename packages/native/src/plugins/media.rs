use super::*;

// Declared here so annotation stays with the card media it draws on.
#[path = "annotate.rs"]
mod annotate;

// Verify keys its thumbnails by mtime. Reusing the original path as a cache
// key would keep showing an old capture after an agent retakes it.
pub(super) fn shot_thumbnail(shot: &Value) -> &Value {
    if text(&shot["thumb"]).is_empty() {
        &shot["path"]
    } else {
        &shot["thumb"]
    }
}

fn duration_label(clip: &Value) -> Option<String> {
    let seconds = clip["duration"].as_f64()?.round() as u64;
    Some(format!("{}:{:02}", seconds / 60, seconds % 60))
}

impl Plugins {
    pub(super) fn card_media(&self, mut card: Div, sl: &Value, cx: &Context<Self>) -> Div {
        let shots = list(&sl["shots"]);
        let videos = list(&sl["videos"]);
        let count = shots.len() + videos.len();
        // A resubmitted card shows its current media beside the previous one.
        if count > 0 && sl["review"]["previous"].is_null() {
            let width = self.project_width.saturating_sub(36);
            let capacity = ((width + 10) / 270).clamp(1, 6) as usize;
            let rows = count.div_ceil(capacity);
            let columns = count.div_ceil(rows);
            let height = (((width + 10) as f32 / columns as f32 - 10.) * 9. / 16.)
                .round()
                .clamp(116., 300.);
            // GPUI's scroll layout needs the grid's outer height before it
            // lays out the tiles. Include captions, borders and row gaps.
            let tile_height = px(height + 28.) + gpui::px(2.);
            let mut grid = div()
                .grid()
                .grid_cols(columns as u16)
                .h((tile_height + px(10.)) * rows as f32 - px(10.))
                .gap(space_px(10.))
                .w_full()
                .flex_none();
            for (i, shot) in shots.iter().enumerate() {
                grid = grid.child(self.shot_tile(i, shot, height, Some(sl), cx));
            }
            for (i, video) in videos.iter().enumerate() {
                grid = grid.child(self.video_tile(shots.len() + i, video, height, Some(sl), cx));
            }
            card = card.child(grid);
        }
        let mut links = Vec::new();
        for (i, clip) in list(&sl["audio"]).iter().enumerate() {
            let label = clip["label"]
                .as_str()
                .or_else(|| clip["name"].as_str())
                .unwrap_or("Audio");
            let path = text(&clip["path"]).to_owned();
            let name: SharedString = label.to_owned().into();
            links.push(
                div().id(("audio", i)).max_w_full().child(
                    Self::project_control(
                        cx,
                        style::icon("audio-lines", 15.),
                        name.clone(),
                        move |s, w, cx| {
                            let viewer = Viewer::audio(name.clone(), w, cx);
                            s.request_media(viewer, &path, true);
                        },
                    )
                    .rounded_full()
                    .px_3()
                    .bg(rgb(style::FIELD()))
                    .when_some(duration_label(clip), |d, duration| d.child(hint(duration))),
                ),
            );
        }
        for (i, preview) in list(&sl["previews"]).iter().enumerate() {
            let label = preview["name"].as_str().unwrap_or("Preview");
            let url = text(&preview["url"]);
            if crate::story::is_story(url) {
                let name: SharedString = label.to_owned().into();
                let url = url.to_owned();
                links.push(
                    div().id(("story", i)).max_w_full().child(
                        Self::project_control(
                            cx,
                            style::icon("layers", 14.),
                            format!("Story · {label}"),
                            move |_, w, cx| {
                                Viewer::story(name.clone(), url.clone(), w, cx);
                            },
                        )
                        .rounded_full()
                        .px_3()
                        .bg(rgb(style::FIELD()))
                        .text_color(rgb(ACCENT())),
                    ),
                );
            } else if let Some(link) = link(cx, label, url) {
                links.push(div().id(("preview", i)).child(link));
            }
        }
        if let Some(sheet) = sl["sheet"].as_str() {
            links.push(
                div()
                    .id("contact")
                    .child(Self::image_button(cx, "Contact sheet", sheet)),
            );
        }
        if let Some(pr) = link(cx, "Pull request", text(&sl["pr"])) {
            links.push(div().id("pull-request").child(pr));
        }
        card.when(!links.is_empty(), |card| card.child(row().children(links)))
    }

    /// A screenshot tile that opens the full image. With `slice`, the viewer
    /// can annotate it and send the result to that card's worker.
    pub(super) fn shot_tile(
        &self,
        index: usize,
        shot: &Value,
        height: f32,
        slice: Option<&Value>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let name = shot["name"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("Screenshot {}", index + 1));
        let path = text(&shot["path"]).to_owned();
        let thumb = text(shot_thumbnail(shot));
        let poster = self.projects.thumbnail_asset(thumb);
        let route = slice.and_then(|sl| annotate::route(self.repo.as_deref(), sl));
        self.media_tile(index, &name, thumb, height, None)
            .on_click(cx.listener(move |s, _, w, cx| {
                let viewer = Viewer::board(name.clone().into(), poster.clone(), w, cx);
                if let Some(route) = route.clone() {
                    let subject = annotate::Subject::shot(&name, &path);
                    annotate::offer(&viewer, route, subject, cx.weak_entity(), cx);
                }
                s.request_media(viewer, &path, false);
            }))
    }

    /// A video tile that plays an HTTPS clip; with `slice`, a paused frame can
    /// be annotated with its timestamp. Without a playable URL, its poster.
    pub(super) fn video_tile(
        &self,
        index: usize,
        video: &Value,
        height: f32,
        slice: Option<&Value>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let label = video["label"].as_str().unwrap_or("Video");
        let poster = text(&video["poster"]);
        let Some(url) = video["url"]
            .as_str()
            .filter(|url| url.starts_with("https://"))
        else {
            return div().id(("poster", index)).when(!poster.is_empty(), |d| {
                d.child(Self::image_button(cx, label, poster))
            });
        };
        let url = url.to_owned();
        let name: SharedString = label.to_owned().into();
        let route = slice.and_then(|sl| annotate::route(self.repo.as_deref(), sl));
        self.media_tile(index, label, poster, height, Some(video))
            .on_click(cx.listener(move |_, _, w, cx| {
                let viewer = Viewer::video(name.clone(), url.clone(), w, cx);
                if let Some(route) = route.clone() {
                    let subject = annotate::Subject::video(&name, &url);
                    annotate::offer(&viewer, route, subject, cx.weak_entity(), cx);
                }
            }))
    }

    fn media_tile(
        &self,
        index: usize,
        label: &str,
        path: &str,
        height: f32,
        video: Option<&Value>,
    ) -> Stateful<Div> {
        let mut frame = div()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(rgb(style::FIELD()));
        if let Some(image) = self.projects.thumbnail(path) {
            frame = frame.child(image.object_fit(ObjectFit::Contain));
        } else if video.is_none() {
            frame = frame.child(hint(if self.projects.failed(path) {
                "Open full image"
            } else {
                "Loading…"
            }));
        }
        if let Some(clip) = video {
            frame = frame
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .rounded_full()
                                .p_3()
                                .bg(rgba(0x000000bb))
                                .child(style::icon("play", 20.).text_color(rgb(0xffffff))),
                        ),
                )
                .when_some(duration_label(clip), |d, duration| {
                    d.child(
                        div()
                            .absolute()
                            .bottom_2()
                            .right_2()
                            .rounded_sm()
                            .px_1()
                            .bg(rgba(0x000000cc))
                            .text_color(rgb(0xffffff))
                            .text_size(text_px(12.))
                            .child(duration),
                    )
                });
        }
        col()
            .id(("card-media", index))
            .gap_0()
            .overflow_hidden()
            .rounded(radius_px(12.))
            .cursor_pointer()
            .border_1()
            .border_color(rgb(style::LINE()))
            .bg(rgb(style::PANEL()))
            .hover(|d| d.border_color(rgb(ACCENT())).bg(rgb(style::HOVER())))
            .child(frame)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .h(px(28.))
                    .child(hint(label.to_owned()).truncate().min_w_0().flex_1())
                    .child(style::icon("maximize-2", 13.).text_color(rgb(MUTED()))),
            )
    }

    pub(super) fn image_button(cx: &Context<Self>, label: &str, path: &str) -> Stateful<Div> {
        let path = path.to_owned();
        let name: SharedString = label.to_owned().into();
        button(cx, name.clone(), move |s, w, cx| {
            let viewer = Viewer::board(name.clone(), s.projects.thumbnail_asset(&path), w, cx);
            s.request_media(viewer, &path, false);
        })
        .child(Icon::new(IconName::Eye))
    }

    fn request_media(&mut self, viewer: WeakEntity<Viewer>, path: &str, audio: bool) {
        let (method, input) = if audio {
            ("media.audio", json!({"path":path}))
        } else {
            ("media.image", json!({"path":path,"size":"full"}))
        };
        self.sender.send(json!({"type":"plugin.rpc", "token":{"preview":viewer.entity_id().as_u64(),"audio":audio}, "method":method,"input":input}));
        self.media_request = Some(viewer);
    }

    pub(super) fn receive_media(&mut self, e: &Value, cx: &mut App) {
        if yes(&e["token"]["annotate"]) {
            self.receive_annotation(e, cx);
            return;
        }
        let Some(request) = &self.media_request else {
            return;
        };
        if request.entity_id().as_u64() != count(&e["token"]["preview"]) {
            return;
        }
        if let Some(viewer) = request.upgrade() {
            let out = &e["output"];
            let error = e["error"].as_str();
            viewer.update(cx, |v, cx| {
                if yes(&e["token"]["audio"]) {
                    v.receive_audio(text(&out["mime"]), text(&out["base64"]), error, cx);
                } else {
                    v.receive_image(projects::decode_image(out), error, cx);
                }
            });
        }
        self.media_request = None;
    }
}
