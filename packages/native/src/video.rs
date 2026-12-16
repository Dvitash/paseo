use std::{
    cell::Cell,
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr,
    rc::Rc,
    sync::{Arc, LazyLock},
    thread,
};

use async_channel::{Receiver, Sender};
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{prelude::*, *};
use gpui_component::{h_flex, tooltip::Tooltip, v_flex};
use image::{Frame, RgbaImage};
use libloading::Library;

use crate::style::{ACCENT, BUBBLE, FG, PANEL, SELECTED, SOFT, icon, px, space_px, text_px};

pub const CONTROLS_HEIGHT: f32 = 54.;

#[derive(Clone, Default, PartialEq)]
struct Playback {
    frame: Option<Arc<RenderImage>>,
    width: i64,
    height: i64,
    position: f64,
    duration: f64,
    paused: bool,
    muted: bool,
    ended: bool,
}

enum Command {
    Wake,
    PlayPause,
    Pause,
    Seek(f64),
    Mute,
}

/// The frame on screen with the time it shows, taken from one playback
/// snapshot so the picture and its timestamp always agree.
pub struct Still {
    pub frame: Arc<RenderImage>,
    /// The decoded video's display size; `frame` may be scaled down from it.
    pub source: [u32; 2],
    pub time: f64,
    pub duration: f64,
}

enum Source {
    Mp4(String),
    Audio { data: String, wav: bool },
}

pub struct Video {
    playback: Playback,
    audio: bool,
    painted: Option<Arc<RenderImage>>,
    error: Option<SharedString>,
    commands: Sender<Command>,
    track: Rc<Cell<Bounds<Pixels>>>,
    scrub: Option<f32>,
}

impl Video {
    pub fn new(url: String, window: &Window, cx: &mut App) -> Entity<Self> {
        Self::start(Source::Mp4(url), window.window_handle(), cx)
    }

    pub fn audio(data: String, wav: bool, handle: AnyWindowHandle, cx: &mut App) -> Entity<Self> {
        Self::start(Source::Audio { data, wav }, handle, cx)
    }

    fn start(source: Source, handle: AnyWindowHandle, cx: &mut App) -> Entity<Self> {
        let audio = matches!(source, Source::Audio { .. });
        cx.new(move |cx| {
            let (commands, input) = async_channel::bounded(16);
            // Keep only the newest complete snapshot if painting falls behind playback.
            let (output, updates) = async_channel::bounded(1);
            let wake = commands.clone();
            let worker = thread::Builder::new().name("video".into()).spawn(move || {
                if let Err(error) = play(source, wake, input, &output) {
                    let _ = output.force_send(Err(error));
                }
            });
            cx.spawn(async move |this, cx| {
                while let Ok(update) = updates.recv().await {
                    if this
                        .update(cx, |this: &mut Self, cx| {
                            match update {
                                Ok(next) => this.playback = next,
                                Err(message) => {
                                    this.playback.frame = None;
                                    this.error = Some(message.into());
                                }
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
            cx.on_release(move |this: &mut Self, cx| {
                // Closing wakes the worker even when paused or waiting for headers.
                // Never join here: tearing down the network stream can block.
                this.commands.close();
                if let Some(last) = this.painted.take() {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, _| {
                            window.on_next_frame(move |window, _| Self::retire(window, last));
                        });
                    });
                }
            })
            .detach();
            Self {
                playback: Playback::default(),
                audio,
                painted: None,
                error: worker
                    .err()
                    .map(|e| format!("Cannot start video player: {e}").into()),
                commands,
                track: Rc::default(),
                scrub: None,
            }
        })
    }

    // Blade may still have a queued texture upload until the replacement scene
    // has been presented. Only retire painted frames, never on a decoder tick.
    fn retire(window: &Window, frame: Arc<RenderImage>) {
        window.on_next_frame(move |window, _| {
            let _ = window.drop_image(frame);
        });
    }

    pub fn aspect_ratio(&self) -> f32 {
        let p = &self.playback;
        if p.width > 0 && p.height > 0 {
            p.width as f32 / p.height as f32
        } else {
            16. / 9.
        }
    }

    pub fn still(&self) -> Option<Still> {
        let p = &self.playback;
        if self.audio || p.width <= 0 || p.height <= 0 {
            return None;
        }
        Some(Still {
            frame: p.frame.clone()?,
            source: [p.width as u32, p.height as u32],
            time: if p.ended { p.duration } else { p.position },
            duration: p.duration,
        })
    }

    pub fn pause(&self) {
        if !self.playback.paused {
            let _ = self.commands.try_send(Command::Pause);
        }
    }

    fn fraction(&self, x: Pixels) -> f32 {
        let track = self.track.get();
        ((x - track.origin.x) / track.size.width).clamp(0., 1.)
    }

    fn finish_seek(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.scrub.take().is_some() {
            let seconds = self.fraction(event.position.x) as f64 * self.playback.duration;
            let _ = self.commands.try_send(Command::Seek(seconds));
            cx.notify();
        }
    }

    fn controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.playback;
        let (glyph, action) = if p.ended {
            ("rotate-cw", "Replay")
        } else if p.paused {
            ("play", "Play")
        } else {
            ("pause", "Pause")
        };
        let position = if p.ended { p.duration } else { p.position };
        let progress = self.scrub.unwrap_or_else(|| {
            if p.duration > 0. {
                (position / p.duration).clamp(0., 1.) as f32
            } else {
                0.
            }
        });
        let elapsed = self.scrub.map_or(position, |v| v as f64 * p.duration);
        let bounds = self.track.clone();
        let track = div()
            .id("video-seek")
            .relative()
            .w_full()
            .h(px(20.))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                div()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(rgb(BUBBLE()))
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(rgb(ACCENT()))
                            .w(relative(progress)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(relative(progress))
                    .ml(space_px(-5.))
                    .size(px(10.))
                    .rounded_full()
                    .bg(rgb(FG())),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if this.playback.duration > 0. {
                        this.scrub = Some(this.fraction(event.position.x));
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.scrub.is_some() {
                    this.scrub = Some(this.fraction(event.position.x));
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_seek))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_seek));
        let button = |id: &'static str| {
            h_flex()
                .id(id)
                .h(px(28.))
                .px(space_px(7.))
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .hover(|el| el.bg(rgb(SELECTED())))
        };
        v_flex()
            .w_full()
            .h(px(CONTROLS_HEIGHT))
            .flex_none()
            .px(space_px(12.))
            .bg(rgb(PANEL()))
            .child(track)
            .child(
                h_flex()
                    .w_full()
                    .gap(space_px(8.))
                    .text_size(text_px(12.))
                    .text_color(rgb(SOFT()))
                    .child(
                        button("video-play")
                            .child(icon(glyph, 16.).text_color(rgb(FG())))
                            .tooltip(move |window, cx| Tooltip::new(action).build(window, cx))
                            .on_click(cx.listener(|this, _, _, _| {
                                let _ = this.commands.try_send(Command::PlayPause);
                            })),
                    )
                    .child(format!("{} / {}", clock(elapsed), clock(p.duration)))
                    .child(div().flex_1())
                    .child(
                        button("video-mute")
                            .text_color(rgb(if p.muted { ACCENT() } else { FG() }))
                            .child(if p.muted { "Unmute" } else { "Mute" })
                            .on_click(cx.listener(|this, _, _, _| {
                                let _ = this.commands.try_send(Command::Mute);
                            })),
                    ),
            )
    }
}

fn clock(seconds: f64) -> String {
    let s = seconds as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

impl Render for Video {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.painted != self.playback.frame {
            if let Some(old) = self.painted.take() {
                Self::retire(window, old);
            }
            self.painted = self.playback.frame.clone();
        }
        let screen = div()
            .id("video-screen")
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .text_size(text_px(14.))
            .text_color(rgb(SOFT()));
        let panel = v_flex().size_full().bg(rgb(0x000000));
        if let Some(error) = &self.error {
            return panel.child(screen.p(space_px(16.)).child(error.clone()));
        }
        let screen = if self.audio {
            screen
                .bg(rgb(PANEL()))
                .child(icon("audio-lines", 28.).text_color(rgb(ACCENT())))
        } else if let Some(frame) = &self.playback.frame {
            screen
                .cursor_pointer()
                .child(
                    img(frame.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .on_click(cx.listener(|this, _, _, _| {
                    let _ = this.commands.try_send(Command::PlayPause);
                }))
        } else {
            screen.child("Loading video…")
        };
        panel.child(screen).child(self.controls(cx))
    }
}

// Minimal libmpv.so.2 ABI (libmpv/client.h and render.h). All handles, event
// data and rendering stay on one worker. Only owned snapshots reach GPUI.
type Handle = *mut c_void;
type Callback = unsafe extern "C" fn(Handle);
type VideoResult<T> = std::result::Result<T, String>;

#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    user: u64,
    data: Handle,
}

#[repr(C)]
struct Property {
    name: *const c_char,
    format: c_int,
    data: Handle,
}

// Windows releases ship libmpv beside the executable, which the loader searches first.
#[cfg(windows)]
const LIBMPV: &str = "libmpv-2.dll";
#[cfg(not(windows))]
const LIBMPV: &str = "libmpv.so.2";

#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
}

#[repr(C)]
struct Param(c_int, Handle);

macro_rules! mpv_api {
    ($($name:ident: $signature:ty),+ $(,)?) => {
        struct Api {
            $($name: $signature,)+
            _library: Library,
        }

        impl Api {
            unsafe fn load() -> std::result::Result<Self, libloading::Error> {
                let library = unsafe { Library::new(LIBMPV)? };
                Ok(Self {
                    $($name: unsafe {
                        *library.get::<$signature>(concat!("mpv_", stringify!($name), "\0").as_bytes())?
                    },)+
                    _library: library,
                })
            }
        }
    };
}

mpv_api! {
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    terminate_destroy: unsafe extern "C" fn(Handle),
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    observe_property: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    command_async: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, f64) -> *const Event,
    set_wakeup_callback: unsafe extern "C" fn(Handle, Callback, Handle),
    render_context_create: unsafe extern "C" fn(*mut Handle, Handle, *mut Param) -> c_int,
    render_context_set_update_callback: unsafe extern "C" fn(Handle, Callback, Handle),
    render_context_update: unsafe extern "C" fn(Handle) -> u64,
    render_context_render: unsafe extern "C" fn(Handle, *mut Param) -> c_int,
    render_context_free: unsafe extern "C" fn(Handle),
}

struct Player {
    api: &'static Api,
    core: Handle,
    render: Handle,
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            if !self.render.is_null() {
                (self.api.render_context_free)(self.render);
            }
            (self.api.terminate_destroy)(self.core);
        }
    }
}

const FLAG: c_int = 3;
const INT64: c_int = 4;
const DOUBLE: c_int = 5;

impl Player {
    fn check(&self, result: c_int) -> VideoResult<()> {
        if result < 0 {
            let error = unsafe { CStr::from_ptr((self.api.error_string)(result)) };
            return Err(format!(
                "Video playback failed: {}",
                error.to_string_lossy()
            ));
        }
        Ok(())
    }

    fn create() -> VideoResult<Self> {
        static API: LazyLock<VideoResult<Api>> = LazyLock::new(|| {
            unsafe { Api::load() }.map_err(|e| format!("Cannot load video player ({LIBMPV}): {e}"))
        });
        let api = API.as_ref().map_err(Clone::clone)?;
        let core = unsafe { (api.create)() };
        if core.is_null() {
            return Err("Cannot create mpv video player".into());
        }
        Ok(Self {
            api,
            core,
            render: ptr::null_mut(),
        })
    }

    fn options(&self, options: &[(&CStr, &CStr)]) -> VideoResult<()> {
        for (name, value) in options {
            let rc =
                unsafe { (self.api.set_option_string)(self.core, name.as_ptr(), value.as_ptr()) };
            self.check(rc)
                .map_err(|e| format!("{e} ({})", name.to_string_lossy()))?;
        }
        // Built-in scripts vary by mpv version and whether Lua was compiled in.
        for name in [
            c"load-scripts",
            c"ytdl",
            c"osc",
            c"load-auto-profiles",
            c"load-stats-overlay",
            c"load-osd-console",
            c"load-console",
            c"load-select",
            c"load-positioning",
            c"load-commands",
            c"load-context-menu",
        ] {
            let rc =
                unsafe { (self.api.set_option_string)(self.core, name.as_ptr(), c"no".as_ptr()) };
            if rc != -5 {
                // MPV_ERROR_OPTION_NOT_FOUND
                self.check(rc)?;
            }
        }
        self.check(unsafe { (self.api.initialize)(self.core) })
    }

    fn new(format: &CStr) -> VideoResult<Self> {
        let mut player = Self::create()?;
        let (api, core) = (player.api, player.core);
        // Force the expected demuxer rather than probing playlists, and disallow
        // external references even inside the file. HTTPS needs TLS over TCP.
        player.options(&[
            (c"config", c"no"),
            (c"autoload-files", c"no"),
            (c"access-references", c"no"),
            (c"demuxer", c"lavf"),
            (c"demuxer-lavf-format", format),
            (c"stream-lavf-o", c"protocol_whitelist=[https,tls,tcp]"),
            (c"tls-verify", c"yes"),
            (c"network-timeout", c"10"),
            (c"vo", c"libmpv"),
            (c"vd-lavc-threads", c"4"),
            (c"keep-open", c"yes"),
            (c"osd-level", c"0"),
            (c"sid", c"no"),
        ])?;
        for (name, format) in [
            (c"dwidth", INT64),
            (c"dheight", INT64),
            (c"time-pos", DOUBLE),
            (c"duration", DOUBLE),
            (c"pause", FLAG),
            (c"mute", FLAG),
            (c"eof-reached", FLAG),
        ] {
            player.check(unsafe { (api.observe_property)(core, 0, name.as_ptr(), format) })?;
        }
        let mut params = [
            Param(1, c"sw".as_ptr().cast_mut().cast()),
            Param(0, ptr::null_mut()),
        ];
        let rc =
            unsafe { (api.render_context_create)(&mut player.render, core, params.as_mut_ptr()) };
        player.check(rc)?;
        Ok(player)
    }

    fn command(&self, args: &[&CStr]) -> VideoResult<()> {
        let mut argv = [ptr::null(); 4];
        for (i, arg) in args.iter().enumerate() {
            argv[i] = arg.as_ptr();
        }
        self.check(unsafe { (self.api.command_async)(self.core, 0, argv.as_ptr()) })
    }

    fn events(&self, state: &mut Playback) -> VideoResult<()> {
        loop {
            // Event and property data are borrowed only until the next wait_event.
            let event = unsafe { &*(self.api.wait_event)(self.core, 0.) };
            match event.id {
                0 => return Ok(()),
                1 => return Err("Video player stopped".into()),
                5 => self.check(event.error)?, // COMMAND_REPLY
                7 => {
                    // END_FILE: normal EOF stays loaded via keep-open.
                    let end = unsafe { &*event.data.cast::<EndFile>() };
                    self.check(end.error)?;
                    return Err("Cannot play this clip".into());
                }
                22 => {
                    // PROPERTY_CHANGE
                    let prop = unsafe { &*event.data.cast::<Property>() };
                    let name = unsafe { CStr::from_ptr(prop.name) }.to_bytes();
                    unsafe {
                        match (name, prop.format) {
                            (b"dwidth", INT64) => state.width = *prop.data.cast::<i64>(),
                            (b"dheight", INT64) => state.height = *prop.data.cast::<i64>(),
                            (b"time-pos", DOUBLE) => state.position = *prop.data.cast::<f64>(),
                            (b"duration", DOUBLE) => state.duration = *prop.data.cast::<f64>(),
                            (b"pause", FLAG) => state.paused = *prop.data.cast::<c_int>() != 0,
                            (b"mute", FLAG) => state.muted = *prop.data.cast::<c_int>() != 0,
                            (b"eof-reached", FLAG) => state.ended = *prop.data.cast::<c_int>() != 0,
                            _ => {} // Unavailable properties have MPV_FORMAT_NONE.
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn frame(&self, width: i64, height: i64) -> VideoResult<Arc<RenderImage>> {
        // Bound CPU scaling and atlas size equally for portrait and landscape.
        let scale = (1280. / width.max(height) as f64).min(1.);
        let mut size = [width, height].map(|v| (v as f64 * scale).round().max(1.) as c_int);
        let mut stride = size[0] as usize * 4;
        let mut pixels = RgbaImage::new(size[0] as u32, size[1] as u32);
        let bytes: &mut [u8] = pixels.as_mut();
        // The software renderer requires four-byte alignment for bgr0.
        if !bytes.as_ptr().cast::<u32>().is_aligned() {
            return Err("Cannot allocate aligned video frame".into());
        }
        let mut params = [
            Param(17, size.as_mut_ptr().cast()),
            Param(18, c"bgr0".as_ptr().cast_mut().cast()),
            Param(19, ptr::from_mut(&mut stride).cast()),
            Param(20, bytes.as_mut_ptr().cast()),
            Param(0, ptr::null_mut()),
        ];
        self.check(unsafe { (self.api.render_context_render)(self.render, params.as_mut_ptr()) })?;
        // GPUI consumes BGRA directly. The fourth byte of bgr0 is unspecified.
        for pixel in bytes.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Ok(Arc::new(RenderImage::new([Frame::new(pixels)])))
    }
}

/// `paseo-native --play-sound FILE`: one alert sound (alerts.mjs), at most ten seconds.
/// Like the Linux ffplay call, probe the bytes (cached sounds have no extension) but
/// only as audio, never following a playlist or a reference inside the file.
#[cfg(windows)]
pub fn play_sound(file: &std::ffi::OsStr) -> VideoResult<()> {
    use std::time::{Duration, Instant};
    let path = file
        .to_str()
        .and_then(|path| CString::new(path).ok())
        .ok_or("Invalid sound path")?;
    let player = Player::create()?;
    player.options(&[
        (c"config", c"no"),
        (c"terminal", c"no"),
        (c"autoload-files", c"no"),
        (c"access-references", c"no"),
        (c"demuxer", c"lavf"),
        (c"demuxer-lavf-o", c"format_whitelist=[wav,mp3,flac,ogg]"),
        (c"video", c"no"),
        (c"audio-display", c"no"),
        (c"vo", c"null"),
        (c"length", c"10"),
    ])?;
    player.command(&[c"loadfile", &path])?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("Alert sound timed out".into());
        }
        let event = unsafe { &*(player.api.wait_event)(player.core, left.as_secs_f64()) };
        match event.id {
            1 => return Err("Sound player stopped".into()),
            5 => player.check(event.error)?, // COMMAND_REPLY
            7 => {
                // END_FILE
                let end = unsafe { &*event.data.cast::<EndFile>() };
                return player.check(end.error);
            }
            _ => {}
        }
    }
}

// Both libmpv callbacks can run on arbitrary threads. Never re-enter mpv here.
unsafe extern "C" fn wake_worker(data: Handle) {
    let commands = unsafe { &*data.cast::<Sender<Command>>() };
    if commands.is_empty() {
        let _ = commands.try_send(Command::Wake);
    }
}

fn play(
    source: Source,
    wake: Sender<Command>,
    input: Receiver<Command>,
    output: &Sender<VideoResult<Playback>>,
) -> VideoResult<()> {
    let (url, format, audio) = match source {
        Source::Mp4(url) => {
            let url = url::Url::parse(&url)
                .ok()
                .filter(|u| {
                    u.scheme() == "https" && u.username().is_empty() && u.password().is_none()
                })
                .ok_or("Video playback requires an HTTPS media URL")?;
            (
                CString::new(url.as_str()).map_err(|_| "Invalid video URL")?,
                c"mov",
                None,
            )
        }
        Source::Audio { data, wav } => {
            use std::io::Write;
            // Keep the file alive through playback and seeking. Never open a path
            // provided by the remote board on this machine.
            let bytes = STANDARD.decode(data).map_err(|_| "Invalid audio data")?;
            let mut clip = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
            clip.write_all(&bytes).map_err(|e| e.to_string())?;
            let path = CString::new(clip.path().as_os_str().as_encoded_bytes())
                .map_err(|_| "Invalid clip path")?;
            (path, if wav { c"wav" } else { c"mp3" }, Some(clip))
        }
    };
    let player = Player::new(format)?;
    if input.is_closed() {
        return Ok(());
    }
    // `wake` lives in this stack frame until after Player::drop has joined mpv.
    let context = ptr::from_ref(&wake).cast_mut().cast();
    unsafe {
        (player.api.set_wakeup_callback)(player.core, wake_worker, context);
        (player.api.render_context_set_update_callback)(player.render, wake_worker, context);
    }
    player.command(&[c"loadfile", &url])?;
    let mut state = Playback::default();
    while let Ok(command) = input.recv_blocking() {
        if input.is_closed() {
            break;
        }
        let previous = state.clone();
        player.events(&mut state)?;
        match command {
            Command::Wake => {}
            Command::PlayPause if state.ended => {
                player.command(&[c"seek", c"0", c"absolute+exact"])?;
                player.command(&[c"set", c"pause", c"no"])?;
            }
            Command::PlayPause => player.command(&[c"cycle", c"pause"])?,
            Command::Pause => player.command(&[c"set", c"pause", c"yes"])?,
            Command::Mute => player.command(&[c"cycle", c"mute"])?,
            Command::Seek(seconds) => {
                let value = CString::new(seconds.to_string()).unwrap();
                player.command(&[c"seek", &value, c"absolute+exact"])?;
            }
        }
        if state.width > 0
            && state.height > 0
            && unsafe { (player.api.render_context_update)(player.render) } & 1 != 0
        {
            state.frame = Some(player.frame(state.width, state.height)?);
        }
        if state.ended && audio.is_none() && state.frame.is_none() {
            return Err("No playable video track in this MP4".into());
        }
        if state != previous && output.force_send(Ok(state.clone())).is_err() {
            break;
        }
    }
    Ok(())
}
