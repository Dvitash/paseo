use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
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

use crate::style::{ACCENT, BG, BORDER, BUBBLE, FG, HOVER, PANEL, SELECTED, SOFT, icon};

const TEXT_LIMIT: usize = 128 * 1024;
pub const IMAGE_LIMIT: u64 = 50 * 1024 * 1024;

pub struct Preview {
    name: SharedString,
    subtitle: SharedString,
    source: Option<PathBuf>,
    content: Content,
    inline: bool,
}

enum Content {
    Loading,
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
            cx.on_release(|this, cx| {
                if let Content::Image(image) = &this.content {
                    cx.drop_image(image.clone(), None);
                }
            })
            .detach();
            Self {
                name,
                subtitle: kind.into(),
                source: None,
                content: Content::Loading,
                inline: false,
            }
        })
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
            .rounded(px(9.))
            .overflow_hidden()
            .bg(rgb(SELECTED))
            .border_1()
            .border_color(rgb(BORDER))
            .cursor_pointer()
            .hover(|el| el.bg(rgb(HOVER)).border_color(rgb(ACCENT)))
            .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                Viewer::open(preview.clone(), window, cx);
            });
        if let Content::Image(image) = &self.content {
            card.when(self.inline, |d| d.size_full().bg(rgb(PANEL)))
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
                .px(px(12.))
                .gap(px(9.))
                .child(icon(glyph, 19.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .text_color(rgb(FG))
                                .child(self.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(SOFT))
                                .child(self.subtitle.clone()),
                        ),
                )
        }
    }
}

struct Viewer {
    preview: Entity<Preview>,
    editor: Option<Entity<InputState>>,
    focus: FocusHandle,
    zoom: f32,
    scroll: ScrollHandle,
}

impl Viewer {
    fn open(preview: Entity<Preview>, parent: &Window, cx: &mut App) {
        let bounds = Bounds::centered(
            parent.display(cx).map(|display| display.id()),
            size(px(960.), px(680.)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(preview.read(cx).name.clone()),
                ..Default::default()
            }),
            app_id: Some("paseo-native".into()),
            ..Default::default()
        };
        if let Err(error) = cx.open_window(options, |window, cx| {
            let view = cx.new(|cx| {
                let focus = cx.focus_handle();
                focus.focus(window);
                cx.observe(&preview, |_, _, cx| cx.notify()).detach();
                Self {
                    preview,
                    focus,
                    zoom: 1.,
                    editor: None,
                    scroll: ScrollHandle::default(),
                }
            });
            cx.new(|cx| Root::new(view, window, cx))
        }) {
            eprintln!("Could not open attachment preview: {error}");
        }
    }
}

fn button(glyph: &'static str, hint: &'static str) -> Stateful<Div> {
    h_flex()
        .id(glyph)
        .justify_center()
        .h(px(30.))
        .min_w(px(30.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|el| el.bg(rgb(BUBBLE)))
        .tooltip(move |window, cx| Tooltip::new(hint).build(window, cx))
        .child(icon(glyph, 16.).text_color(rgb(FG)))
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = self.preview.read(cx);
        let mut header = h_flex()
            .w_full()
            .flex_none()
            .gap(px(8.))
            .p(px(10.))
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.))
                            .child(preview.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(SOFT))
                            .child(preview.subtitle.clone()),
                    ),
            );
        if let Some(path) = preview.source.clone() {
            header = header.child(
                button("external-link", "Open in system viewer")
                    .on_click(move |_, _, cx| cx.open_with_system(&path)),
            );
        }
        let body = match &preview.content {
            Content::Image(image) => {
                for (glyph, hint, factor) in [
                    ("minus", "Zoom out", 0.5),
                    ("expand", "Fit image", 0.),
                    ("plus", "Zoom in", 2.),
                ] {
                    header = header.child(button(glyph, hint).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.zoom = (this.zoom * factor).clamp(1., 8.);
                            cx.notify();
                        },
                    )));
                }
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
                                img(image.clone())
                                    .flex_none()
                                    .object_fit(ObjectFit::Contain)
                                    .w(relative(self.zoom))
                                    .h(relative(self.zoom)),
                            ),
                    )
                    .scrollbar(&self.scroll, ScrollbarAxis::Both)
                    .into_any_element()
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
                    .text_size(px(14.))
                    .line_height(px(21.))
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
                    .gap(px(12.))
                    .text_color(rgb(SOFT))
                    .child(icon("file", 42.))
                    .child(message)
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .bg(rgb(BG))
            .text_color(rgb(FG))
            .capture_key_down(|event, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    window.remove_window();
                }
            })
            .child(header.child(
                button("x", "Close preview · Esc").on_click(|_, window, _| window.remove_window()),
            ))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    .child(body),
            )
    }
}
