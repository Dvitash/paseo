use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{prelude::*, *};
use gpui_component::{
    Root, h_flex,
    input::{Input, InputState},
    scroll::{ScrollableElement, ScrollbarAxis},
    tooltip::Tooltip,
    v_flex,
};

use crate::style::{
    ACCENT, BORDER, BUBBLE, FG, HOVER, PANEL, SELECTED, SOFT, icon, px, radius_px, space_px,
    text_px,
};
use crate::{pip, story::Story, video::Video, workspace::Workspace};

const TEXT_LIMIT: usize = 128 * 1024;
pub const IMAGE_LIMIT: u64 = 50 * 1024 * 1024;
/// Height an annotation adds around the picture: its toolbar and note row.
pub(crate) const ANNOTATION_CHROME: f32 = 112.;

/// What an annotation draws on: a still image, or the paused video frame.
pub(crate) enum Picture {
    Image(Arc<RenderImage>),
    Video(crate::video::Still),
}

/// Builds the annotation view that replaces the viewer's body. The board
/// supplies it for media it can route feedback for; the viewer stays generic.
pub(crate) type Annotate =
    Rc<dyn Fn(Picture, WeakEntity<Viewer>, &mut Window, &mut App) -> AnyView>;

pub struct Preview {
    name: SharedString,
    subtitle: SharedString,
    source: Option<PathBuf>,
    content: Content,
    inline: bool,
}

enum Content {
    Loading,
    Poster(Arc<Image>),
    Video(Entity<Video>),
    Story(Entity<Story>),
    LoadingAudio(AnyWindowHandle),
    Audio(Entity<Video>),
    Image(Arc<RenderImage>),
    Text(SharedString),
    Notice(SharedString),
}

fn size_label(bytes: u64) -> String {
    for (factor, unit) in [(1 << 30, "GB"), (1 << 20, "MB"), (1 << 10, "KB")] {
        if bytes >= factor {
            return format!("{:.1} {unit}", bytes as f64 / factor as f64);
        }
    }
    format!("{bytes} B")
}

// Never pass a supplied name or URL to GPUI's resource loader. In particular,
// a mislabeled SVG is inert source text here, not an instruction to load assets.
fn raster_format(header: &[u8]) -> Option<ImageFormat> {
    match header {
        [137, 80, 78, 71, 13, 10, 26, 10, ..] => Some(ImageFormat::Png),
        [0xff, 0xd8, 0xff, ..] => Some(ImageFormat::Jpeg),
        b if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") => Some(ImageFormat::Webp),
        b if b.starts_with(b"GIF89a") || b.starts_with(b"GIF87a") => Some(ImageFormat::Gif),
        b if b.starts_with(b"BM") && b.get(6..10) == Some(&[0; 4]) => Some(ImageFormat::Bmp),
        b if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") => Some(ImageFormat::Tiff),
        _ => None,
    }
}

fn inspect(
    path: &Path,
    extension: &str,
    decode: impl FnOnce(Image) -> Option<Arc<RenderImage>>,
) -> io::Result<(Content, String, bool)> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(io::Error::other("Not a regular file"));
    }
    let len = metadata.len();
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    file.by_ref().take(4096).read_to_end(&mut bytes)?;
    let mut detail = size_label(len);
    let mut can_open = false;
    let content = if let Some(format) = raster_format(&bytes) {
        let image = if len <= IMAGE_LIMIT {
            file.take(IMAGE_LIMIT + 1 - bytes.len() as u64)
                .read_to_end(&mut bytes)?;
            (bytes.len() as u64 <= IMAGE_LIMIT)
                .then(|| decode(Image::from_bytes(format, bytes)))
                .flatten()
        } else {
            None
        };
        if let Some(image) = image.filter(|image| image.frame_count() != 0) {
            let size = image.size(0);
            detail.push_str(&format!(" · {} × {}", size.width.0, size.height.0));
            can_open = ImageFormat::from_mime_type(&format!("image/{extension}")) == Some(format);
            Content::Image(image)
        } else {
            Content::Notice("Image too large or unreadable".into())
        }
    } else if bytes.is_empty() {
        Content::Notice("Empty file".into())
    } else if bytes.starts_with(b"%PDF-") {
        can_open = extension == "pdf";
        Content::Notice("PDF document".into())
    } else if bytes.contains(&0) {
        Content::Notice("Binary file · No inline preview".into())
    } else {
        file.take((TEXT_LIMIT - bytes.len()) as u64)
            .read_to_end(&mut bytes)?;
        let truncated = len > bytes.len() as u64;
        // A byte limit may split the last UTF-8 character of an otherwise valid file.
        if truncated
            && let Err(error) = std::str::from_utf8(&bytes)
            && error.error_len().is_none()
        {
            bytes.truncate(error.valid_up_to());
        }
        match String::from_utf8(bytes) {
            Ok(text)
                if !text
                    .chars()
                    .any(|ch| ch.is_control() && !ch.is_whitespace()) =>
            {
                if truncated {
                    detail.push_str(" · First 128 KB");
                }
                Content::Text(text.into())
            }
            _ => Content::Notice("Binary file · No inline preview".into()),
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        can_open &= metadata.permissions().mode() & 0o111 == 0;
    }
    Ok((content, detail, can_open))
}

fn retire_image(image: Arc<RenderImage>, cx: &mut App) {
    // Defer until GPUI puts the window handling the click back in the app.
    cx.defer(move |cx| {
        for handle in cx.windows() {
            let _ = handle.update(cx, |_, window, _| {
                let image = image.clone();
                // Blade waits for the last submission when it presents the next one.
                // Draw without the preview before freeing its texture.
                window.on_next_frame(move |window, _| {
                    window.refresh();
                    window.on_next_frame(move |window, _| {
                        let _ = window.drop_image(image);
                    });
                });
            });
        }
    });
}

impl Preview {
    /// The optional name is presentation only. Downloaded files are never launched.
    pub fn new(path: PathBuf, name: Option<&str>, cx: &mut App) -> Entity<Self> {
        Self::load(path, name, false, cx)
    }

    pub fn inline(path: PathBuf, cx: &mut App) -> Entity<Self> {
        let preview = Self::new(path, Some("Tool image"), cx);
        preview.update(cx, |this, _| this.inline = true);
        preview
    }

    pub fn draft(path: &Path, cx: &mut App) -> Entity<Self> {
        Self::load(path.to_owned(), None, true, cx)
    }

    pub(crate) fn thumbnail(&self) -> Option<Arc<RenderImage>> {
        match &self.content {
            Content::Image(image) => Some(image.clone()),
            _ => None,
        }
    }

    fn load(path: PathBuf, name: Option<&str>, local: bool, cx: &mut App) -> Entity<Self> {
        let name = name
            .filter(|name| !name.is_empty())
            .or_else(|| path.file_name()?.to_str())
            .unwrap_or("Attachment");
        let name: SharedString = name
            .replace(
                |ch: char| {
                    ch.is_control()
                        || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                },
                " ",
            )
            .into();
        let extension = Path::new(name.as_str())
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let kind = if extension.is_empty() {
            "File".to_owned()
        } else {
            extension.to_ascii_uppercase()
        };
        cx.new(move |cx| {
            let renderer = cx.svg_renderer();
            let work = cx.background_executor().spawn(async move {
                let result = inspect(&path, &extension, |image| {
                    image.to_image_data(renderer).ok()
                });
                (path, result)
            });
            cx.spawn(async move |this, cx| {
                let (path, result) = work.await;
                let _ = this.update(cx, |this: &mut Self, cx| {
                    match result {
                        Ok((content, detail, can_open)) => {
                            this.subtitle = format!("{} · {detail}", this.subtitle).into();
                            this.content = content;
                            if local && can_open && path.is_absolute() {
                                this.source = Some(path);
                            }
                        }
                        Err(error) => {
                            this.subtitle = "Preview unavailable".into();
                            this.content = Content::Notice(error.to_string().into());
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            Self::new_content(name, kind.into(), Content::Loading, cx)
        })
    }

    fn new_content(
        name: SharedString,
        subtitle: SharedString,
        content: Content,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|this, cx| {
            if let Content::Image(image) = &this.content {
                retire_image(image.clone(), cx);
            }
        })
        .detach();
        Self {
            name,
            subtitle,
            content,
            source: None,
            inline: false,
        }
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = cx.entity();
        let hint = format!("{}\n{}", self.name, self.subtitle);
        let card = h_flex()
            .id("attachment-preview")
            .flex_none()
            .h(px(64.))
            .rounded(radius_px(9.))
            .overflow_hidden()
            .bg(rgb(SELECTED()))
            .border_1()
            .border_color(rgb(BORDER()))
            .cursor_pointer()
            .hover(|el| el.bg(rgb(HOVER())).border_color(rgb(ACCENT())))
            .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                Viewer::open(preview.clone(), window, cx);
            });
        if let Content::Image(image) = &self.content {
            card.when(self.inline, |d| d.size_full().bg(rgb(PANEL())))
                .when(!self.inline, |d| d.w(px(80.)))
                .child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
        } else {
            let glyph = if matches!(self.content, Content::Text(_)) {
                "file-text"
            } else {
                "file"
            };
            card.w(px(206.))
                .px(space_px(12.))
                .gap(space_px(9.))
                .child(icon(glyph, 19.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(space_px(2.))
                        .child(
                            div()
                                .truncate()
                                .text_size(text_px(14.))
                                .text_color(rgb(FG()))
                                .child(self.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(text_px(12.))
                                .text_color(rgb(SOFT()))
                                .child(self.subtitle.clone()),
                        ),
                )
        }
    }
}

pub(crate) struct Viewer {
    preview: Entity<Preview>,
    previous: Option<FocusHandle>,
    editor: Option<Entity<InputState>>,
    focus: FocusHandle,
    zoom: f32,
    scroll: ScrollHandle,
    annotate: Option<Annotate>,
    annotation: Option<AnyView>,
    notice: Option<SharedString>,
}

impl Viewer {
    fn mount(viewer: Option<Entity<Self>>, window: &Window, cx: &mut App) {
        let workspace = Root::read(window, cx)
            .view()
            .clone()
            .downcast::<Workspace>()
            .expect("Paseo workspace");
        workspace.update(cx, |s, cx| {
            s.viewer = viewer;
            cx.notify();
        });
    }

    fn open(preview: Entity<Preview>, window: &mut Window, cx: &mut App) -> WeakEntity<Self> {
        let viewer = cx.new(|cx| {
            let previous = window.focused(cx);
            let focus = cx.focus_handle();
            focus.focus(window);
            cx.observe(&preview, |_, _, cx| cx.notify()).detach();
            if let Content::Video(video) = &preview.read(cx).content {
                let video = video.clone();
                let mut ratio = video.read(cx).aspect_ratio();
                cx.observe(&video, move |_, player, cx| {
                    let next = player.read(cx).aspect_ratio();
                    if next != ratio {
                        ratio = next;
                        cx.notify();
                    }
                })
                .detach();
            }
            Self {
                preview,
                previous,
                focus,
                zoom: 1.,
                editor: None,
                scroll: ScrollHandle::default(),
                annotate: None,
                annotation: None,
                notice: None,
            }
        });
        let weak = viewer.downgrade();
        Self::mount(Some(viewer), window, cx);
        weak
    }

    pub fn board(
        name: SharedString,
        thumb: Option<Arc<Image>>,
        window: &mut Window,
        cx: &mut App,
    ) -> WeakEntity<Self> {
        let preview = cx.new(|cx| {
            Preview::new_content(
                name,
                "Loading image…".into(),
                thumb.map_or(Content::Loading, Content::Poster),
                cx,
            )
        });
        Self::open(preview, window, cx)
    }

    pub fn receive_image(
        &self,
        image: Option<Arc<Image>>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let Some(image) = image else {
            self.preview.update(cx, |p, cx| {
                p.subtitle = "Preview unavailable".into();
                p.content =
                    Content::Notice(error.unwrap_or("Invalid image data").to_owned().into());
                cx.notify();
            });
            return;
        };
        let renderer = cx.svg_renderer();
        let decode = cx
            .background_executor()
            .spawn(async move { image.to_image_data(renderer).ok() });
        cx.spawn(async move |viewer, cx| {
            let image = decode.await;
            let _ = viewer.update(cx, |v, cx| {
                v.preview.update(cx, |p, cx| {
                    if let Some(image) = image.filter(|image| image.frame_count() > 0) {
                        let size = image.size(0);
                        p.subtitle = format!("{} × {}", size.width.0, size.height.0).into();
                        p.content = Content::Image(image);
                    } else {
                        p.subtitle = "Preview unavailable".into();
                        p.content = Content::Notice("Could not decode this image".into());
                    }
                    cx.notify();
                })
            });
        })
        .detach();
    }

    pub fn story(name: SharedString, url: String, window: &mut Window, cx: &mut App) {
        let story = Story::new(url, cx);
        let preview =
            cx.new(|cx| Preview::new_content(name, "Story".into(), Content::Story(story), cx));
        Self::open(preview, window, cx);
    }

    pub(crate) fn visual(
        name: SharedString,
        page: Entity<Story>,
        window: &mut Window,
        cx: &mut App,
    ) -> WeakEntity<Self> {
        let preview =
            cx.new(|cx| Preview::new_content(name, "Visual".into(), Content::Story(page), cx));
        Self::open(preview, window, cx)
    }

    pub fn audio(name: SharedString, window: &mut Window, cx: &mut App) -> WeakEntity<Self> {
        let preview = cx.new(|cx| {
            Preview::new_content(
                name,
                "Loading audio…".into(),
                Content::LoadingAudio(window.window_handle()),
                cx,
            )
        });
        Self::open(preview, window, cx)
    }

    pub fn receive_audio(
        &self,
        mime: &str,
        data: &str,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.preview.update(cx, |p, cx| {
            let Content::LoadingAudio(handle) = p.content else {
                return;
            };
            if error.is_none() && matches!(mime, "audio/wav" | "audio/mpeg") {
                p.subtitle = "Audio".into();
                p.content = Content::Audio(Video::audio(
                    data.to_owned(),
                    mime == "audio/wav",
                    handle,
                    cx,
                ));
            } else {
                p.subtitle = "Preview unavailable".into();
                p.content =
                    Content::Notice(error.unwrap_or("Invalid audio data").to_owned().into());
            }
            cx.notify();
        });
    }

    pub fn video(
        name: SharedString,
        url: String,
        window: &mut Window,
        cx: &mut App,
    ) -> WeakEntity<Self> {
        let player = Video::new(url, window, cx);
        let preview =
            cx.new(|cx| Preview::new_content(name, "Video".into(), Content::Video(player), cx));
        Self::open(preview, window, cx)
    }

    /// Offers the Annotate button for this viewer's image or video.
    pub(crate) fn allow_annotation(&mut self, annotate: Annotate, cx: &mut Context<Self>) {
        self.annotate = Some(annotate);
        cx.notify();
    }

    pub(crate) fn annotation(&self) -> Option<&AnyView> {
        self.annotation.as_ref()
    }

    /// Leaves annotation; `notice` replaces the subtitle, e.g. where it went.
    pub(crate) fn end_annotation(&mut self, notice: Option<SharedString>, cx: &mut Context<Self>) {
        self.annotation = None;
        self.notice = notice;
        cx.notify();
    }

    fn picture(&self, cx: &App) -> Option<Picture> {
        match &self.preview.read(cx).content {
            Content::Image(image) => Some(Picture::Image(image.clone())),
            Content::Video(video) => video.read(cx).still().map(Picture::Video),
            _ => None,
        }
    }

    fn start_annotation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(annotate) = self.annotate.clone() else {
            return;
        };
        let Some(picture) = self.picture(cx) else {
            return;
        };
        // Freeze the video on the annotated frame; its timestamp goes with the note.
        if let Content::Video(video) = &self.preview.read(cx).content {
            video.read(cx).pause();
        }
        self.zoom = 1.;
        self.scroll = ScrollHandle::default();
        self.notice = None;
        self.annotation = Some(annotate(picture, cx.weak_entity(), window, cx));
        cx.notify();
    }

    pub(crate) fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = &self.previous {
            previous.focus(window);
        }
        Self::mount(None, window, cx);
    }
}

fn button(glyph: &'static str, hint: &'static str) -> Stateful<Div> {
    h_flex()
        .id(glyph)
        .justify_center()
        .h(px(30.))
        .min_w(px(30.))
        .rounded(radius_px(6.))
        .cursor_pointer()
        .hover(|el| el.bg(rgb(BUBBLE())))
        .tooltip(move |window, cx| Tooltip::new(hint).build(window, cx))
        .child(icon(glyph, 16.).text_color(rgb(FG())))
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = self.preview.read(cx);
        let is_story = matches!(preview.content, Content::Story(_));
        let annotating = self.annotation.is_some();
        let mut header = h_flex().flex_1().min_w_0().gap(space_px(8.)).child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(text_px(14.))
                        .child(preview.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(text_px(12.))
                        .text_color(rgb(if self.notice.is_some() {
                            ACCENT()
                        } else {
                            SOFT()
                        }))
                        .child(
                            self.notice
                                .clone()
                                .unwrap_or_else(|| preview.subtitle.clone()),
                        ),
                ),
        );
        if self.annotate.is_some() && !annotating && self.picture(cx).is_some() {
            header = header.child(
                button("pencil", "Annotate and send to the worker")
                    .on_click(cx.listener(|this, _, w, cx| this.start_annotation(w, cx))),
            );
        }
        if let Some(path) = preview.source.clone() {
            header = header.child(
                button("external-link", "Open in system viewer")
                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
            );
        }
        let viewport = window.viewport_size();
        let (ratio, min_width, extra) = match &preview.content {
            Content::Video(video) if annotating => {
                (video.read(cx).aspect_ratio(), 560., ANNOTATION_CHROME)
            }
            Content::Video(video) => (
                video.read(cx).aspect_ratio(),
                350.,
                crate::video::CONTROLS_HEIGHT,
            ),
            Content::Image(image) => {
                let size = image.size(0);
                let ratio = size.width.0 as f32 / size.height.0 as f32;
                if annotating {
                    (ratio, 560., ANNOTATION_CHROME)
                } else {
                    (ratio, 330., 0.)
                }
            }
            _ => (16. / 9., 330., 0.),
        };
        let frame_height = (viewport.height * 0.78 - px(extra)).min(viewport.width * 0.84 / ratio);
        let (width, height) = match &preview.content {
            Content::Story(_) => (
                viewport.width * 0.94,
                pip::body_height(viewport.height * 0.92),
            ),
            Content::Audio(_) | Content::LoadingAudio(_) => (px(520.), px(112.)),
            _ => (
                (frame_height * ratio).max(px(min_width)),
                frame_height + px(extra),
            ),
        };
        let body = match &preview.content {
            _ if let Some(view) = &self.annotation => view.clone().into_any_element(),
            Content::Story(story) => story.clone().into_any_element(),
            Content::Video(video) | Content::Audio(video) => video.clone().into_any_element(),
            Content::Poster(image) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Content::Image(image) => {
                for (glyph, hint, factor) in [
                    ("minus", "Zoom out", 0.5),
                    ("expand", "Fit image", 0.),
                    ("plus", "Zoom in", 2.),
                ] {
                    header = header.child(button(glyph, hint).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let zoom = (this.zoom * factor).clamp(1., 8.);
                            if zoom != this.zoom {
                                this.zoom = zoom;
                                if zoom == 1. {
                                    this.scroll = ScrollHandle::default();
                                }
                                cx.notify();
                            }
                        },
                    )));
                }
                let picture = img(image.clone()).object_fit(ObjectFit::Contain);
                if self.zoom == 1. {
                    picture.size_full().into_any_element()
                } else {
                    div()
                        .relative()
                        .size_full()
                        .child(
                            div()
                                .id("image-pan")
                                .size_full()
                                .overflow_scroll()
                                .track_scroll(&self.scroll)
                                .child(
                                    picture
                                        .flex_none()
                                        .w(relative(self.zoom))
                                        .h(relative(self.zoom)),
                                ),
                        )
                        .scrollbar(&self.scroll, ScrollbarAxis::Both)
                        .into_any_element()
                }
            }
            Content::Text(text) => {
                let text = text.clone();
                let editor = self.editor.get_or_insert_with(|| {
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .code_editor("text")
                            .default_value(text)
                    })
                });
                Input::new(editor)
                    .disabled(true)
                    .appearance(false)
                    .size_full()
                    .font_family(crate::style::mono())
                    .text_size(text_px(14.))
                    .line_height(text_px(21.))
                    .into_any_element()
            }
            other => {
                let message = if let Content::Notice(message) = other {
                    message.clone()
                } else {
                    "Preparing preview…".into()
                };
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(space_px(12.))
                    .text_color(rgb(SOFT()))
                    .child(icon("file", 42.))
                    .child(message)
                    .into_any_element()
            }
        };
        pip::frame(
            "viewer",
            window,
            width,
            Some(height),
            header,
            body,
            cx,
            Some(|s, w, c| s.close(w, c)),
        )
        .track_focus(&self.focus)
        .when(is_story, |d| {
            d.on_key_down(cx.listener(|s, event: &KeyDownEvent, _, cx| {
                if let Content::Story(story) = &s.preview.read(cx).content {
                    story.read(cx).key_down(event);
                    cx.stop_propagation();
                }
            }))
            .on_key_up(cx.listener(|s, event: &KeyUpEvent, _, cx| {
                if let Content::Story(story) = &s.preview.read(cx).content {
                    story.read(cx).key_up(event);
                    cx.stop_propagation();
                }
            }))
        })
    }
}
