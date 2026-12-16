use std::{
    env,
    io::{self, BufRead, BufReader, BufWriter, Write},
    process::{Command, Stdio},
    sync::Arc,
    thread,
};

use async_channel::{Receiver, Sender};
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{prelude::*, *};
use image::{Frame, ImageFormat};
use serde_json::{Value, json};
use url::Url;

use crate::style::{PANEL, SOFT, px, space_px, text_px};

fn story_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    if !matches!(
        (url.scheme(), url.host_str()?, url.port()?),
        ("https", "dgx-spark.taild1bcdf.ts.net", 20120) | ("http", "127.0.0.1", 18120)
    ) || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
    {
        return None;
    }
    // These two parameters open a preview. Without either, the service is a picker.
    let (mut worktree, mut story) = (false, false);
    for (key, value) in url.query_pairs() {
        let seen = match key.as_ref() {
            "wt" => &mut worktree,
            "story" => &mut story,
            _ => continue,
        };
        if *seen || value.trim().is_empty() {
            return None;
        }
        *seen = true;
    }
    (worktree && story).then_some(url)
}

pub(crate) fn is_story(url: &str) -> bool {
    story_url(url).is_some()
}

type Update = std::result::Result<Arc<RenderImage>, String>;

enum Page {
    Story(String),
    Visual(SharedString),
}

pub(crate) struct Story {
    commands: Sender<Value>,
    bounds: Bounds<Pixels>,
    viewport: (u32, u32),
    buttons: u8,
    next: Option<Arc<RenderImage>>,
    painted: Option<Arc<RenderImage>>,
    window: Option<AnyWindowHandle>,
    error: Option<SharedString>,
    visual_focus: Option<FocusHandle>,
    inline: bool,
}

impl Story {
    pub(crate) fn new(url: String, cx: &mut App) -> Entity<Self> {
        Self::start(Page::Story(url), cx)
    }

    pub(crate) fn visual(html: SharedString, cx: &mut App) -> Entity<Self> {
        Self::start(Page::Visual(html), cx)
    }

    pub(crate) fn set_inline(&mut self, inline: bool, cx: &mut Context<Self>) {
        self.inline = inline;
        cx.notify();
    }

    fn start(page: Page, cx: &mut App) -> Entity<Self> {
        let visual = matches!(page, Page::Visual(_));
        let kind = if visual { "visual" } else { "story" };
        cx.new(move |cx| {
            let (commands, input) = async_channel::unbounded();
            let (output, updates) = async_channel::bounded(1);
            let worker = thread::Builder::new().name(kind.into()).spawn(move || {
                if let Err(error) = run(page, input, &output) {
                    let _ = output.force_send(Err(format!("Cannot open {kind}: {error}")));
                }
            });
            cx.spawn(async move |this, cx| {
                while let Ok(update) = updates.recv().await {
                    if this
                        .update(cx, |this: &mut Self, cx| {
                            match update {
                                Ok(frame) => this.next = Some(frame),
                                Err(error) => this.error = Some(error.into()),
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            cx.on_release(|this: &mut Self, cx| {
                // EOF on the helper's stdin closes the browser, including on app exit.
                this.commands.close();
                if let (Some(handle), Some(last)) = (this.window, this.painted.take()) {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, _| {
                            window.on_next_frame(move |window, _| Self::retire(window, last));
                        });
                    });
                }
            })
            .detach();
            Self {
                commands,
                bounds: Bounds::default(),
                viewport: (0, 0),
                buttons: 0,
                next: None,
                painted: None,
                window: None,
                error: worker
                    .err()
                    .map(|e| format!("Cannot start {kind}: {e}").into()),
                visual_focus: visual.then(|| cx.focus_handle()),
                inline: visual,
            }
        })
    }

    // As for video, wait for the replacement scene before retiring its predecessor.
    fn retire(window: &Window, frame: Arc<RenderImage>) {
        window.on_next_frame(move |window, _| {
            let _ = window.drop_image(frame);
        });
    }

    fn send(&self, command: Value) {
        let _ = self.commands.try_send(command);
    }

    fn layout(&mut self, bounds: Bounds<Pixels>) {
        let w = f32::from(bounds.size.width);
        let h = f32::from(bounds.size.height);
        if w < 1. || h < 1. {
            return;
        }
        self.bounds = bounds;
        // Limit large windows' JPEG and texture costs without changing the aspect ratio.
        let scale = (1600. / w.max(h)).min(1.);
        let width = (w * scale).round().max(1.) as u32;
        let height = (h * scale).round().max(1.) as u32;
        if self.viewport != (width, height) {
            self.viewport = (width, height);
            self.send(json!({"size": {"width": width, "height": height}}));
        }
    }

    pub(crate) fn key_down(&self, event: &KeyDownEvent) {
        self.key(&event.keystroke, true, event.is_held);
    }

    pub(crate) fn key_up(&self, event: &KeyUpEvent) {
        self.key(&event.keystroke, false, false);
    }

    fn key(&self, key: &Keystroke, down: bool, repeat: bool) {
        self.send(json!({"key": {
            "name": key.key, "character": key.key_char, "modifiers": modifiers(key.modifiers),
            "down": down, "repeat": repeat,
        }}));
    }

    fn mouse(&self, position: Point<Pixels>, mods: Modifiers, mut command: Value) {
        let p = position - self.bounds.origin;
        let params = &mut command["mouse"];
        params["x"] = json!(p.x / self.bounds.size.width * self.viewport.0 as f32);
        params["y"] = json!(p.y / self.bounds.size.height * self.viewport.1 as f32);
        params["buttons"] = json!(self.buttons);
        params["modifiers"] = json!(modifiers(mods));
        self.send(command);
    }

    fn mouse_button(
        &mut self,
        button: MouseButton,
        down: bool,
        count: usize,
        position: Point<Pixels>,
        mods: Modifiers,
    ) {
        let (name, bit) = match button {
            MouseButton::Left => ("left", 1),
            MouseButton::Right => ("right", 2),
            MouseButton::Middle => ("middle", 4),
            MouseButton::Navigate(_) => return,
        };
        let kind = if down {
            self.buttons |= bit;
            "mousePressed"
        } else if self.buttons & bit != 0 {
            self.buttons &= !bit;
            "mouseReleased"
        } else {
            return;
        };
        self.mouse(
            position,
            mods,
            json!({"mouse": {"type": kind, "button": name, "clickCount": count}}),
        );
    }

    fn mouse_up(&mut self, e: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.mouse_button(e.button, false, e.click_count, e.position, e.modifiers);
    }
}

fn modifiers(m: Modifiers) -> u8 {
    m.alt as u8 | (m.control as u8) << 1 | (m.platform as u8) << 2 | (m.shift as u8) << 3
}

impl Render for Story {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window = Some(window.window_handle());
        let panel = div()
            .id("story-screen")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(PANEL()))
            .flex()
            .items_center()
            .justify_center()
            .text_size(text_px(14.))
            .text_color(rgb(SOFT()));
        if let Some(error) = &self.error {
            if let Some(old) = self.painted.take() {
                Self::retire(window, old);
            }
            return panel.p(space_px(16.)).child(
                div()
                    .w_full()
                    .max_w(px(640.))
                    .text_center()
                    .child(error.clone()),
            );
        }
        if let Some(next) = self.next.take() {
            if let Some(old) = self.painted.replace(next) {
                Self::retire(window, old);
            }
            self.send(json!({"painted": true}));
        }
        let story = cx.entity();
        let panel = panel.child(
            canvas(
                move |area, _, cx| story.update(cx, |this, _| this.layout(area)),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
        let Some(frame) = &self.painted else {
            return panel.child(if self.visual_focus.is_some() {
                "Opening visual…"
            } else {
                "Opening story…"
            });
        };
        let inline_focus = self.visual_focus.as_ref().filter(|_| self.inline).cloned();
        let wheel_focus = inline_focus.clone();
        panel
            .child(img(frame.clone()).size_full().object_fit(ObjectFit::Fill))
            .when_some(inline_focus.as_ref(), |panel, focus| {
                panel
                    .track_focus(focus)
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                        this.key_down(e);
                        cx.stop_propagation();
                    }))
                    .on_key_up(cx.listener(|this, e: &KeyUpEvent, _, cx| {
                        this.key_up(e);
                        cx.stop_propagation();
                    }))
            })
            .on_any_mouse_down(cx.listener(move |this, e: &MouseDownEvent, window, _| {
                if let Some(focus) = &inline_focus {
                    focus.focus(window);
                }
                this.mouse_button(e.button, true, e.click_count, e.position, e.modifiers);
            }))
            .capture_any_mouse_up(cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, _| {
                let button = match this.buttons {
                    1 => "left",
                    2 => "right",
                    4 => "middle",
                    _ => "none",
                };
                this.mouse(
                    e.position,
                    e.modifiers,
                    json!({"mouse": {"type": "mouseMoved", "button": button}}),
                );
            }))
            .on_hover(cx.listener(|this, inside: &bool, _, _| {
                if !inside && this.buttons == 0 {
                    this.send(json!({"mouse": {"type": "mouseMoved", "x": -1, "y": -1}}));
                }
            }))
            .on_scroll_wheel(cx.listener(move |this, e: &ScrollWheelEvent, window, cx| {
                // A visual should not trap the chat's scroll wheel until clicked.
                if wheel_focus.as_ref().is_some_and(|f| !f.is_focused(window)) {
                    return;
                }
                cx.stop_propagation();
                let d = e.delta.pixel_delta(gpui::px(32.));
                this.mouse(
                    e.position,
                    e.modifiers,
                    json!({"mouse": {
                        "type": "mouseWheel", "deltaX": -f32::from(d.x), "deltaY": -f32::from(d.y),
                    }}),
                );
            }))
    }
}

fn run(page: Page, input: Receiver<Value>, output: &Sender<Update>) -> io::Result<()> {
    let arg = match &page {
        Page::Story(raw) => story_url(raw)
            .ok_or_else(|| io::Error::other("Invalid story link"))?
            .to_string(),
        Page::Visual(_) => "--visual".to_owned(),
    };
    let node = env::current_exe()?.with_file_name("node");
    let mut child = Command::new(if node.is_file() { node } else { "node".into() })
        .args([
            "--input-type=module",
            "--eval",
            include_str!("../story.mjs"),
            "--",
            &arg,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut writer = BufWriter::new(child.stdin.take().unwrap());
    let reader = BufReader::new(child.stdout.take().unwrap());
    let commands = input.clone();
    thread::spawn(move || {
        // Keep the document out of argv and send it before the first layout.
        if let Page::Visual(html) = page {
            #[derive(serde::Serialize)]
            struct Init<'a> {
                visual: &'a str,
            }
            if serde_json::to_writer(&mut writer, &Init { visual: &html }).is_err()
                || writer.write_all(b"\n").is_err()
            {
                return;
            }
        }
        while let Ok(command) = commands.recv_blocking() {
            if serde_json::to_writer(&mut writer, &command).is_err()
                || writer
                    .write_all(b"\n")
                    .and_then(|_| writer.flush())
                    .is_err()
            {
                break;
            }
        }
    });
    let result = frames(reader, output);
    input.close();
    child.wait()?;
    result
}

fn frames(mut reader: impl BufRead, output: &Sender<Update>) -> io::Result<()> {
    // CDP's base64 JPEG lines pass through Node unchanged. All decoding is off the UI thread.
    let mut line = String::new();
    let mut bytes = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Err(io::Error::other("Preview helper exited"));
        }
        if let Some(error) = line.strip_prefix('!') {
            return Err(io::Error::other(error.trim().to_owned()));
        }
        bytes.clear();
        STANDARD
            .decode_vec(line.trim_end(), &mut bytes)
            .map_err(io::Error::other)?;
        let mut pixels = image::load_from_memory_with_format(&bytes, ImageFormat::Jpeg)
            .map_err(io::Error::other)?
            .into_rgba8();
        // GPUI's texture atlas consumes BGRA.
        for p in pixels.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        let frame = Arc::new(RenderImage::new([Frame::new(pixels)]));
        if output.send_blocking(Ok(frame)).is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_story;

    #[test]
    fn only_story_previews_on_the_two_services_are_embedded() {
        assert!(is_story(concat!(
            "https://dgx-spark.taild1bcdf.ts.net:20120/?wt=%2Fhome%2Fgame",
            "&story=src%2FShop.story.luau&slice=shop&repo=game"
        )));
        assert!(is_story("http://127.0.0.1:18120/?story=Shop&wt=game"));
        for url in [
            "https://dgx-spark.taild1bcdf.ts.net:20120/?wt=game",
            "https://dgx-spark.taild1bcdf.ts.net.evil.com:20120/?wt=x&story=y",
            "https://dgx-spark.taild1bcdf.ts.net:20120@evil.com/?wt=x&story=y",
            "https://dgx-spark.taild1bcdf.ts.net:6443/?wt=x&story=y",
            "http://127.0.0.1:18120/asset?wt=x&story=y",
            "http://127.0.0.1:18120/?wt=x&story=&story=y",
            "http://user@127.0.0.1:18120/?wt=x&story=y",
        ] {
            assert!(!is_story(url), "{url}");
        }
    }
}
