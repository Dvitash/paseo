//! Draw boxes and freehand strokes on a card's screenshot or paused video
//! frame, then send the marked and original pictures with a note to the
//! card's worker through the board's feedback attachment path.
//!
//! Adapted from anomalyco/hex's screenshot editor (MIT,
//! src/rune_ui/screenshot_thumbnail/editor/marks.rs): marks live in the
//! picture's own pixels, the screen and the exported PNG stroke the same
//! shapes, and a drag too small to mean anything leaves no mark.

use std::{
    cell::Cell,
    fmt::Write as _,
    fs,
    io::{BufWriter, Write as _},
    path::Path,
    rc::Rc,
    sync::Arc,
};

use gpui::{prelude::*, *};
use gpui_component::{
    h_flex,
    input::{Input, InputState},
    tooltip::Tooltip,
    v_flex,
};
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
use serde_json::{Value, json};

use crate::plugins::{Plugins, count, list, text, yes};
use crate::preview::{Annotate, Picture, Viewer};
use crate::style::{self, icon, radius_px, space_px, text_px};

const INK: u32 = 0xff3b30;
const INK_RGB: [u8; 3] = [0xff, 0x3b, 0x30];
/// A drag shorter or thinner than this many screen pixels was a click.
const MIN_DRAG: f32 = 4.;
/// Freehand points closer than this many screen pixels add nothing.
const PEN_STEP: f32 = 1.5;
const PREFIX: &str = "paseo-annotate-";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Box,
    Pen,
}

/// One mark, in the picture's pixels.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Mark {
    Box { from: [f32; 2], to: [f32; 2] },
    Pen(Vec<[f32; 2]>),
}

impl Mark {
    fn finished(self, min: f32) -> Option<Self> {
        match &self {
            Mark::Box { from, to }
                if (from[0] - to[0]).abs() < min || (from[1] - to[1]).abs() < min =>
            {
                None
            }
            Mark::Pen(points) if points.is_empty() => None,
            _ => Some(self),
        }
    }

    /// `[left, top, right, bottom]`, whichever way the drag went.
    fn bounds(&self) -> [f32; 4] {
        match self {
            Mark::Box { from, to } => [
                from[0].min(to[0]),
                from[1].min(to[1]),
                from[0].max(to[0]),
                from[1].max(to[1]),
            ],
            Mark::Pen(points) => points.iter().fold(
                [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
                |[l, t, r, b], [x, y]| [l.min(*x), t.min(*y), r.max(*x), b.max(*y)],
            ),
        }
    }
}

/// Where a picture sits in an area when contained and centered: the
/// letterbox the viewer shows, at any window size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fit {
    origin: [f32; 2],
    scale: f32,
    picture: [f32; 2],
}

impl Fit {
    /// `area` is `[x, y, width, height]` in screen pixels.
    pub(super) fn new(area: [f32; 4], picture: [u32; 2]) -> Option<Self> {
        let [x, y, w, h] = area;
        let picture = picture.map(|v| v as f32);
        if w <= 0. || h <= 0. || picture[0] <= 0. || picture[1] <= 0. {
            return None;
        }
        let scale = (w / picture[0]).min(h / picture[1]);
        Some(Self {
            origin: [
                x + (w - picture[0] * scale) / 2.,
                y + (h - picture[1] * scale) / 2.,
            ],
            scale,
            picture,
        })
    }

    pub(super) fn shown(&self) -> [f32; 2] {
        self.picture.map(|v| v * self.scale)
    }

    pub(super) fn to_picture(&self, at: [f32; 2]) -> [f32; 2] {
        [
            (at[0] - self.origin[0]) / self.scale,
            (at[1] - self.origin[1]) / self.scale,
        ]
    }

    pub(super) fn to_screen(&self, at: [f32; 2]) -> [f32; 2] {
        [
            self.origin[0] + at[0] * self.scale,
            self.origin[1] + at[1] * self.scale,
        ]
    }

    pub(super) fn contains(&self, at: [f32; 2]) -> bool {
        let [x, y] = self.to_picture(at);
        (0. ..=self.picture[0]).contains(&x) && (0. ..=self.picture[1]).contains(&y)
    }

    /// A drag that leaves the picture keeps drawing along its edge.
    pub(super) fn clamped(&self, at: [f32; 2]) -> [f32; 2] {
        let [x, y] = self.to_picture(at);
        [x.clamp(0., self.picture[0]), y.clamp(0., self.picture[1])]
    }
}

#[derive(Default)]
pub(super) struct Sketch {
    marks: Vec<Mark>,
    drawing: Option<Mark>,
}

impl Sketch {
    pub(super) fn begin(&mut self, tool: Tool, at: [f32; 2]) {
        self.drawing = Some(match tool {
            Tool::Box => Mark::Box { from: at, to: at },
            Tool::Pen => Mark::Pen(vec![at]),
        });
    }

    pub(super) fn extend(&mut self, at: [f32; 2], step: f32) -> bool {
        match &mut self.drawing {
            Some(Mark::Box { to, .. }) if *to != at => {
                *to = at;
                true
            }
            Some(Mark::Pen(points))
                if points
                    .last()
                    .is_none_or(|p| (p[0] - at[0]).hypot(p[1] - at[1]) >= step) =>
            {
                points.push(at);
                true
            }
            _ => false,
        }
    }

    /// Ends the drag; `min` is the smallest box side in picture pixels.
    pub(super) fn finish(&mut self, min: f32) -> bool {
        match self.drawing.take().and_then(|mark| mark.finished(min)) {
            Some(mark) => {
                self.marks.push(mark);
                true
            }
            None => false,
        }
    }

    pub(super) fn undo(&mut self) -> bool {
        self.drawing.take().is_some() || self.marks.pop().is_some()
    }

    pub(super) fn reset(&mut self) {
        self.marks.clear();
        self.drawing = None;
    }

    pub(super) fn marks(&self) -> &[Mark] {
        &self.marks
    }

    fn drawing(&self) -> bool {
        self.drawing.is_some()
    }

    fn visible(&self) -> impl Iterator<Item = &Mark> {
        self.marks.iter().chain(&self.drawing)
    }
}

/// Line width in picture pixels; the screen scales it with the picture.
pub(super) fn stroke_width(picture: [u32; 2]) -> f32 {
    (picture[0].max(picture[1]) as f32 / 320.).clamp(2., 12.)
}

/// How much of each pixel the marks cover, 0 to 1.
struct Mask {
    width: usize,
    height: usize,
    cover: Vec<f32>,
}

impl Mask {
    fn put(&mut self, x: usize, y: usize, cover: f32) {
        let cell = &mut self.cover[y * self.width + x];
        *cell = cell.max(cover);
    }

    // Exact box-filter coverage of an axis-aligned rectangle, as a GPUI
    // border paints the box on screen.
    fn rect(&mut self, [l, t, r, b]: [f32; 4]) {
        let xs = l.floor().max(0.) as usize..(r.ceil().max(0.) as usize).min(self.width);
        let ys = t.floor().max(0.) as usize..(b.ceil().max(0.) as usize).min(self.height);
        for y in ys {
            let cy = (b.min(y as f32 + 1.) - t.max(y as f32)).clamp(0., 1.);
            for x in xs.clone() {
                let cx = (r.min(x as f32 + 1.) - l.max(x as f32)).clamp(0., 1.);
                self.put(x, y, cx * cy);
            }
        }
    }

    // A segment with round ends, antialiased over one pixel.
    fn capsule(&mut self, a: [f32; 2], b: [f32; 2], radius: f32) {
        let reach = radius + 1.;
        let span = |lo: f32, hi: f32, max: usize| {
            (lo - reach).floor().max(0.) as usize..((hi + reach).ceil().max(0.) as usize).min(max)
        };
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = dx * dx + dy * dy;
        for y in span(a[1].min(b[1]), a[1].max(b[1]), self.height) {
            for x in span(a[0].min(b[0]), a[0].max(b[0]), self.width) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let t = if length > 0. {
                    (((px - a[0]) * dx + (py - a[1]) * dy) / length).clamp(0., 1.)
                } else {
                    0.
                };
                let d = (px - a[0] - t * dx).hypot(py - a[1] - t * dy);
                let cover = (radius + 0.5 - d).clamp(0., 1.);
                if cover > 0. {
                    self.put(x, y, cover);
                }
            }
        }
    }
}

/// Paints `marks` into an RGBA picture of `picture` pixels.
pub(super) fn ink(rgba: &mut [u8], picture: [u32; 2], marks: &[Mark]) {
    let [width, height] = picture.map(|v| v as usize);
    let mut mask = Mask {
        width,
        height,
        cover: vec![0.; width * height],
    };
    let half = stroke_width(picture) / 2.;
    for mark in marks {
        match mark {
            Mark::Box { .. } => {
                let [l, t, r, b] = mark.bounds();
                for band in [
                    [l - half, t - half, r + half, t + half],
                    [l - half, b - half, r + half, b + half],
                    [l - half, t - half, l + half, b + half],
                    [r - half, t - half, r + half, b + half],
                ] {
                    mask.rect(band);
                }
            }
            Mark::Pen(points) if points.len() == 1 => mask.capsule(points[0], points[0], half),
            Mark::Pen(points) => {
                for pair in points.windows(2) {
                    mask.capsule(pair[0], pair[1], half);
                }
            }
        }
    }
    for (pixel, cover) in rgba.chunks_exact_mut(4).zip(&mask.cover) {
        if *cover > 0. {
            for (channel, ink) in pixel.iter_mut().zip(INK_RGB) {
                *channel = (*channel as f32 * (1. - cover) + ink as f32 * cover).round() as u8;
            }
            pixel[3] = (pixel[3] as f32 + (255. - pixel[3] as f32) * cover).round() as u8;
        }
    }
}

/// GPUI keeps decoded pictures and video frames as BGRA.
fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = bgra.to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    rgba
}

fn picture_size(image: &RenderImage, frame: usize) -> [u32; 2] {
    let size = image.size(frame);
    [size.width.0.max(0) as u32, size.height.0.max(0) as u32]
}

fn write_png(kind: &str, rgba: &[u8], [width, height]: [u32; 2]) -> Result<String, String> {
    let file = tempfile::Builder::new()
        .prefix(PREFIX)
        .suffix(&format!("-{kind}.png"))
        .tempfile()
        .map_err(|e| format!("Cannot save the {kind} image: {e}"))?;
    let mut out = BufWriter::new(file.as_file());
    PngEncoder::new(&mut out)
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(|e| format!("Cannot encode the {kind} image: {e}"))?;
    out.flush()
        .map_err(|e| format!("Cannot save the {kind} image: {e}"))?;
    drop(out);
    let path = file
        .into_temp_path()
        .keep()
        .map_err(|e| format!("Cannot keep the {kind} image: {e}"))?;
    path.into_os_string().into_string().map_err(|path| {
        let _ = fs::remove_file(&path);
        "Temporary directory is not UTF-8".to_owned()
    })
}

/// The marked picture, then the original: the order the note's refs name.
pub(super) fn export(
    image: &RenderImage,
    frame: usize,
    marks: &[Mark],
) -> Result<Vec<String>, String> {
    let picture = picture_size(image, frame);
    let bgra = image
        .as_bytes(frame)
        .filter(|bytes| bytes.len() == picture[0] as usize * picture[1] as usize * 4)
        .ok_or("This picture has no pixels to annotate")?;
    let original = bgra_to_rgba(bgra);
    let mut marked = original.clone();
    ink(&mut marked, picture, marks);
    let marked = write_png("marked", &marked, picture)?;
    match write_png("original", &original, picture) {
        Ok(original) => Ok(vec![marked, original]),
        Err(error) => {
            let _ = fs::remove_file(&marked);
            Err(error)
        }
    }
}

fn own_file(path: &Path) -> bool {
    path.parent() == Some(std::env::temp_dir().as_path())
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(PREFIX) && name.ends_with(".png"))
}

/// Deletes the exported pictures once the board has uploaded them. Only this
/// module's own temporary files, whatever a result token names.
pub(super) fn forget(files: &Value) {
    for path in list(files).iter().filter_map(Value::as_str).map(Path::new) {
        if own_file(path) {
            let _ = fs::remove_file(path);
        }
    }
}

/// The card's worker: a ready card goes back through `feedback`, a working
/// one gets the message in its chat, as the card's own buttons do.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Route {
    repo: String,
    slice: String,
    target: Target,
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    Feedback,
    Chat(String),
}

pub(super) fn route(repo: Option<&str>, sl: &Value) -> Option<Route> {
    let repo = repo?.to_owned();
    let slice = sl["id"].as_str().filter(|id| !id.is_empty())?.to_owned();
    if yes(&sl["merged"]) {
        return None;
    }
    let target = if yes(&sl["ready"]) && !yes(&sl["checking"]) {
        Target::Feedback
    } else {
        let pane = [
            &sl["pane"],
            &sl["live"]["pane"],
            &sl["ask"]["pane"],
            &sl["owner_pane"],
        ]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|pane| !pane.is_empty())?;
        Target::Chat(pane.to_owned())
    };
    Some(Route {
        repo,
        slice,
        target,
    })
}

impl Route {
    /// A board.act action in the native composer's shape: the bridge uploads
    /// `files` and writes `<image N>` into the text at each ref.
    pub(super) fn action(&self, text: String, refs: &[(usize, usize)], files: &[String]) -> Value {
        let (mut action, field) = match &self.target {
            Target::Feedback => (json!({"op":"feedback", "id":self.slice}), "note"),
            Target::Chat(pane) => (json!({"op":"chat", "pane":pane, "readyId":null}), "text"),
        };
        action[field] = Value::String(text);
        action["files"] = json!(files);
        action["refs"] = json!(refs);
        action
    }

    fn verb(&self) -> &'static str {
        match self.target {
            Target::Feedback => "Send back",
            Target::Chat(_) => "Send to worker",
        }
    }
}

/// What the annotated picture shows, for the note.
#[derive(Clone)]
pub(super) struct Subject {
    name: String,
    path: Option<String>,
    url: Option<String>,
}

impl Subject {
    pub(super) fn shot(name: &str, path: &str) -> Self {
        Self {
            name: name.to_owned(),
            path: Some(path.to_owned()).filter(|p| !p.is_empty()),
            url: None,
        }
    }

    pub(super) fn video(name: &str, url: &str) -> Self {
        Self {
            name: name.to_owned(),
            path: None,
            url: Some(url.to_owned()),
        }
    }
}

pub(super) enum Moment {
    Still,
    Frame {
        index: usize,
        count: usize,
        time: f64,
    },
    Video {
        url: Option<String>,
        source: [u32; 2],
        time: f64,
        duration: f64,
    },
}

pub(super) struct Shot<'a> {
    pub name: &'a str,
    pub path: Option<&'a str>,
    /// The attached pictures' size in pixels.
    pub size: [u32; 2],
    /// The picture's letterboxed size on screen, and the window's.
    pub shown: [f32; 2],
    pub window: [f32; 2],
    pub moment: Moment,
}

pub(super) fn clock_ms(seconds: f64) -> String {
    let ms = (seconds.max(0.) * 1000.).round() as u64;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

pub(super) fn frame_time(delays: &[f64], index: usize) -> f64 {
    delays[..index.min(delays.len())].iter().sum()
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The note sent with the pictures and the UTF-16 offsets (JS string
/// indexes) where the bridge writes `<image 1>` and `<image 2>`.
pub(super) fn compose(note: &str, shot: &Shot, marks: &[Mark]) -> (String, Vec<(usize, usize)>) {
    let mut text = String::new();
    if !note.is_empty() {
        text.push_str(note);
        text.push_str("\n\n");
    }
    text.push_str("Marked image: ");
    let mut refs = vec![(utf16_len(&text), 0)];
    text.push_str("\nOriginal image: ");
    refs.push((utf16_len(&text), 1));
    let [width, height] = shot.size;
    let [shown_w, shown_h] = shot.shown.map(f32::round);
    let [window_w, window_h] = shot.window.map(f32::round);
    write!(
        text,
        "\nAnnotated \"{}\": {width}×{height} px picture, shown at {shown_w}×{shown_h} px in a {window_w}×{window_h} px window.",
        shot.name
    )
    .unwrap();
    if let Some(path) = shot.path {
        write!(
            text,
            "\nOriginal file: {path} (the percentages below apply to it at any size)."
        )
        .unwrap();
    }
    let mut source = None;
    match &shot.moment {
        Moment::Still => {}
        Moment::Frame { index, count, time } => write!(
            text,
            "\nAnimation frame {} of {count} at {} ({time:.3} s).",
            index + 1,
            clock_ms(*time)
        )
        .unwrap(),
        Moment::Video {
            url,
            source: video,
            time,
            duration,
        } => {
            text.push_str("\nVideo");
            if let Some(url) = url {
                write!(text, " {url}").unwrap();
            }
            write!(
                text,
                " paused at {} ({time:.3} s) of {}; frame {width}×{height} px from a {}×{} px video.",
                clock_ms(*time),
                clock_ms(*duration),
                video[0],
                video[1]
            )
            .unwrap();
            source = Some(*video);
        }
    }
    if marks.is_empty() {
        text.push_str("\nNo marks drawn: the note is about the whole picture.");
        return (text, refs);
    }
    text.push_str(if source.is_some() {
        "\nMarks in picture pixels (percent of width and height; video pixels):"
    } else {
        "\nMarks in picture pixels (percent of width and height):"
    });
    let [w, h] = [width.max(1) as f32, height.max(1) as f32];
    for (i, mark) in marks.iter().enumerate() {
        let [l, t, r, b] = mark.bounds();
        let kind = match mark {
            Mark::Box { .. } => "Box".to_owned(),
            Mark::Pen(points) => format!("Freehand stroke of {} points within", points.len()),
        };
        write!(
            text,
            "\n{}. {kind} x {}–{}, y {}–{} ({:.1}–{:.1}% across, {:.1}–{:.1}% down)",
            i + 1,
            l.round(),
            r.round(),
            t.round(),
            b.round(),
            l / w * 100.,
            r / w * 100.,
            t / h * 100.,
            b / h * 100.
        )
        .unwrap();
        if let Some([sw, sh]) = source {
            let (sx, sy) = (sw as f32 / w, sh as f32 / h);
            write!(
                text,
                "; video x {}–{}, y {}–{}",
                (l * sx).round(),
                (r * sx).round(),
                (t * sy).round(),
                (b * sy).round()
            )
            .unwrap();
        }
    }
    (text, refs)
}

struct VideoAt {
    url: Option<String>,
    source: [u32; 2],
    time: f64,
    duration: f64,
}

pub(super) struct Annotator {
    viewer: WeakEntity<Viewer>,
    owner: WeakEntity<Plugins>,
    route: Route,
    subject: Subject,
    picture: Arc<RenderImage>,
    frame: usize,
    video: Option<VideoAt>,
    tool: Tool,
    sketch: Sketch,
    canvas: Rc<Cell<Bounds<Pixels>>>,
    note: Entity<InputState>,
    sending: bool,
    error: Option<SharedString>,
}

/// Lets the viewer offer Annotate for a card's media.
pub(super) fn offer(
    viewer: &WeakEntity<Viewer>,
    route: Route,
    subject: Subject,
    owner: WeakEntity<Plugins>,
    cx: &mut App,
) {
    let annotate: Annotate = Rc::new(
        move |picture: Picture,
              viewer: WeakEntity<Viewer>,
              window: &mut Window,
              cx: &mut App|
              -> AnyView {
            let (route, subject, owner) = (route.clone(), subject.clone(), owner.clone());
            cx.new(|cx| Annotator::new(picture, subject, route, owner, viewer, window, cx))
                .into()
        },
    );
    let _ = viewer.update(cx, |v, cx| v.allow_annotation(annotate, cx));
}

impl Annotator {
    fn new(
        picture: Picture,
        subject: Subject,
        route: Route,
        owner: WeakEntity<Plugins>,
        viewer: WeakEntity<Viewer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (picture, video) = match picture {
            Picture::Image(image) => (image, None),
            Picture::Video(still) => (
                still.frame,
                Some(VideoAt {
                    url: subject.url.clone(),
                    source: still.source,
                    time: still.time,
                    duration: still.duration,
                }),
            ),
        };
        let note = cx.new(|cx| {
            InputState::new(window, cx).placeholder("What should change? e.g. Move this up 10%")
        });
        Self {
            viewer,
            owner,
            route,
            subject,
            picture,
            frame: 0,
            video,
            tool: Tool::Box,
            sketch: Sketch::default(),
            canvas: Rc::default(),
            note,
            sending: false,
            error: None,
        }
    }

    fn dims(&self) -> [u32; 2] {
        picture_size(&self.picture, self.frame)
    }

    fn fit(&self) -> Option<Fit> {
        Fit::new(area(self.canvas.get()), self.dims())
    }

    fn moment(&self) -> Moment {
        if let Some(video) = &self.video {
            return Moment::Video {
                url: video.url.clone(),
                source: video.source,
                time: video.time,
                duration: video.duration,
            };
        }
        let count = self.picture.frame_count();
        if count < 2 {
            return Moment::Still;
        }
        let delays: Vec<f64> = (0..count)
            .map(|i| {
                let (numer, denom) = self.picture.delay(i).numer_denom_ms();
                numer as f64 / denom.max(1) as f64 / 1000.
            })
            .collect();
        Moment::Frame {
            index: self.frame,
            count,
            time: frame_time(&delays, self.frame),
        }
    }

    fn press(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(fit) = self.fit() else {
            return;
        };
        let at = point_of(event.position);
        if self.sending || !fit.contains(at) {
            return;
        }
        cx.stop_propagation();
        self.sketch.begin(self.tool, fit.to_picture(at));
        self.error = None;
        cx.notify();
    }

    fn drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(fit) = self.fit()
            && self
                .sketch
                .extend(fit.clamped(point_of(position)), PEN_STEP / fit.scale)
        {
            cx.notify();
        }
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        if !self.sketch.drawing() {
            return;
        }
        let scale = self.fit().map_or(1., |fit| fit.scale);
        self.sketch.finish(MIN_DRAG / scale);
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.picture.frame_count() as isize;
        self.frame = (self.frame as isize + by).rem_euclid(count.max(1)) as usize;
        cx.notify();
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        if !self.sending {
            let _ = self.viewer.update(cx, |v, cx| v.end_annotation(None, cx));
        }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let note = self.note.read(cx).value().trim().to_owned();
        if note.is_empty() && self.sketch.marks().is_empty() {
            self.error = Some("Draw a box or a stroke, or write a note.".into());
            cx.notify();
            return;
        }
        let viewport = window.viewport_size();
        let shot = Shot {
            name: &self.subject.name,
            path: self.subject.path.as_deref(),
            size: self.dims(),
            shown: self.fit().map_or([0., 0.], |fit| fit.shown()),
            window: [viewport.width.into(), viewport.height.into()],
            moment: self.moment(),
        };
        let (text, refs) = compose(&note, &shot, self.sketch.marks());
        let (picture, frame, marks) = (
            self.picture.clone(),
            self.frame,
            self.sketch.marks().to_vec(),
        );
        self.sending = true;
        self.error = None;
        cx.notify();
        let files = cx
            .background_executor()
            .spawn(async move { export(&picture, frame, &marks) });
        cx.spawn(async move |this, cx| {
            let files = files.await;
            let _ = this.update(cx, |this, cx| {
                let sent = files.and_then(|files| {
                    let viewer = this.viewer.clone();
                    let route = &this.route;
                    this.owner
                        .update(cx, |board, _| {
                            board.send_annotation(viewer, route, text, &refs, &files)
                        })
                        .map_err(|_| {
                            forget(&json!(files));
                            "Projects closed before sending".to_owned()
                        })
                });
                if let Err(error) = sent {
                    this.finish(Some(&error), cx);
                }
            });
        })
        .detach();
    }

    /// The board's answer: stay with the error, or leave noting where it went.
    pub(super) fn finish(&mut self, error: Option<&str>, cx: &mut Context<Self>) {
        self.sending = false;
        if let Some(error) = error {
            self.error = Some(error.to_owned().into());
            cx.notify();
            return;
        }
        let notice = format!("Annotation sent to {}", self.route.slice);
        let _ = self
            .viewer
            .update(cx, |v, cx| v.end_annotation(Some(notice.into()), cx));
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tool = |id: &'static str, glyph: &'static str, hint: &'static str, tool: Tool| {
            control(id, glyph, hint, self.tool == tool, !self.sending).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.tool = tool;
                    cx.notify();
                },
            ))
        };
        let editable = !self.sending && (self.sketch.drawing() || !self.sketch.marks().is_empty());
        let frames = self.picture.frame_count();
        let mut bar = h_flex()
            .flex_none()
            .w_full()
            .h(style::px(44.))
            .px(space_px(8.))
            .gap(space_px(4.))
            .bg(rgb(style::PANEL()))
            .border_b_1()
            .border_color(rgb(style::BORDER()))
            .text_size(text_px(12.))
            .text_color(rgb(style::SOFT()))
            .child(tool("annotate-box", "square", "Box", Tool::Box))
            .child(tool("annotate-pen", "pencil", "Freehand", Tool::Pen))
            .child(
                div()
                    .w(style::px(1.))
                    .h(style::px(20.))
                    .mx(space_px(4.))
                    .bg(rgb(style::BORDER())),
            )
            .child(
                control(
                    "annotate-undo",
                    "rotate-ccw",
                    "Undo last mark",
                    false,
                    editable,
                )
                .when(editable, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        if this.sketch.undo() {
                            cx.notify();
                        }
                    }))
                }),
            )
            .child(
                control(
                    "annotate-reset",
                    "trash-2",
                    "Remove all marks",
                    false,
                    editable,
                )
                .when(editable, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        this.sketch.reset();
                        cx.notify();
                    }))
                }),
            );
        if let Some(video) = &self.video {
            bar = bar.child(
                div()
                    .ml(space_px(8.))
                    .child(format!("Paused at {}", clock_ms(video.time))),
            );
        } else if frames > 1 {
            let time = match self.moment() {
                Moment::Frame { time, .. } => time,
                _ => 0.,
            };
            bar = bar
                .child(
                    control(
                        "annotate-prev",
                        "chevron-left",
                        "Previous frame",
                        false,
                        !self.sending,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))),
                )
                .child(format!(
                    "Frame {}/{frames} · {}",
                    self.frame + 1,
                    clock_ms(time)
                ))
                .child(
                    control(
                        "annotate-next",
                        "chevron-right",
                        "Next frame",
                        false,
                        !self.sending,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step(1, cx))),
                );
        }
        bar.child(div().flex_1()).child(
            h_flex()
                .id("annotate-cancel")
                .h(style::px(30.))
                .px(space_px(10.))
                .rounded_full()
                .text_color(rgb(style::FG()))
                .when(!self.sending, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(rgb(style::BUBBLE())))
                        .on_click(cx.listener(|this, _, _, cx| this.leave(cx)))
                })
                .child("Cancel"),
        )
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let label = if self.sending {
            "Sending…"
        } else {
            self.route.verb()
        };
        let target = format!("To {}", self.route.slice);
        h_flex()
            .flex_none()
            .w_full()
            .h(style::px(68.))
            .px(space_px(10.))
            .gap(space_px(10.))
            .bg(rgb(style::PANEL()))
            .border_t_1()
            .border_color(rgb(style::BORDER()))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(space_px(2.))
                    .child(Input::new(&self.note).disabled(self.sending))
                    .child(
                        div()
                            .truncate()
                            .text_size(text_px(12.))
                            .text_color(rgb(if self.error.is_some() {
                                style::RED()
                            } else {
                                style::SOFT()
                            }))
                            .child(self.error.clone().unwrap_or_else(|| target.into())),
                    ),
            )
            .child(
                div()
                    .id("annotate-send")
                    .flex_none()
                    .rounded_full()
                    .bg(rgb(style::FG()))
                    .text_color(rgb(style::SIDE()))
                    .px(space_px(16.))
                    .py(space_px(7.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label)
                    .when(!self.sending, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.opacity(0.86))
                            .on_click(cx.listener(|this, _, w, cx| this.send(w, cx)))
                    }),
            )
    }
}

fn control(
    id: &'static str,
    glyph: &'static str,
    hint: &'static str,
    active: bool,
    enabled: bool,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .justify_center()
        .h(style::px(30.))
        .min_w(style::px(30.))
        .rounded(radius_px(8.))
        .tooltip(move |window, cx| Tooltip::new(hint).build(window, cx))
        .when(active, |d| d.bg(rgb(style::SELECTED())))
        .when(enabled, |d| {
            d.cursor_pointer().hover(|d| d.bg(rgb(style::BUBBLE())))
        })
        .when(!enabled, |d| d.opacity(0.4))
        .child(icon(glyph, 16.).text_color(rgb(if active { style::ACCENT() } else { style::FG() })))
}

fn point_of(at: Point<Pixels>) -> [f32; 2] {
    [at.x.into(), at.y.into()]
}

fn area(bounds: Bounds<Pixels>) -> [f32; 4] {
    let [x, y] = point_of(bounds.origin);
    [x, y, bounds.size.width.into(), bounds.size.height.into()]
}

fn paint(
    bounds: Bounds<Pixels>,
    dims: [u32; 2],
    image: Arc<RenderImage>,
    frame: usize,
    marks: &[Mark],
    drag: Option<WeakEntity<Annotator>>,
    window: &mut Window,
) {
    let Some(fit) = Fit::new(area(bounds), dims) else {
        return;
    };
    let at = |p: [f32; 2]| {
        let [x, y] = fit.to_screen(p);
        point(px(x), px(y))
    };
    let [w, h] = fit.shown();
    let _ = window.paint_image(
        Bounds::new(at([0., 0.]), size(px(w), px(h))),
        Corners::default(),
        image,
        frame,
        false,
    );
    let color = Hsla::from(rgb(INK));
    let line = stroke_width(dims);
    let half = line / 2.;
    let dot = |window: &mut Window, center: [f32; 2]| {
        window.paint_quad(quad(
            Bounds::from_corners(
                at([center[0] - half, center[1] - half]),
                at([center[0] + half, center[1] + half]),
            ),
            px(half * fit.scale),
            color,
            px(0.),
            transparent_black(),
            BorderStyle::default(),
        ));
    };
    for mark in marks {
        match mark {
            Mark::Box { .. } => {
                let [l, t, r, b] = mark.bounds();
                window.paint_quad(quad(
                    Bounds::from_corners(at([l - half, t - half]), at([r + half, b + half])),
                    px(0.),
                    transparent_black(),
                    px(line * fit.scale),
                    color,
                    BorderStyle::default(),
                ));
            }
            Mark::Pen(points) => {
                for end in [points.first(), points.last()].into_iter().flatten() {
                    dot(window, *end);
                }
                if let [first, rest @ ..] = points.as_slice()
                    && !rest.is_empty()
                {
                    let mut path = PathBuilder::stroke(px(line * fit.scale));
                    path.move_to(at(*first));
                    for p in rest {
                        path.line_to(at(*p));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color);
                    }
                }
            }
        }
    }
    // Follow a drag outside the canvas, as a scrub bar does.
    if let Some(drag) = drag {
        let release = drag.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble {
                let _ = drag.update(cx, |this, cx| this.drag(event.position, cx));
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                let _ = release.update(cx, |this, cx| this.release(cx));
            }
        });
    }
}

impl Render for Annotator {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dims = self.dims();
        let marks: Vec<Mark> = self.sketch.visible().cloned().collect();
        let image = self.picture.clone();
        let frame = self.frame;
        let cell = self.canvas.clone();
        let drag = self.sketch.drawing().then(|| cx.weak_entity());
        let surface = div()
            .id("annotate-canvas")
            .relative()
            .w_full()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(0x000000))
            .when(!self.sending, |d| d.cursor(CursorStyle::Crosshair))
            .child(
                canvas(
                    move |bounds, _, _| cell.set(bounds),
                    move |bounds, _, window, _| {
                        paint(bounds, dims, image, frame, &marks, drag, window)
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press));
        v_flex()
            .size_full()
            .bg(rgb(style::PANEL()))
            .child(self.toolbar(cx))
            .child(surface)
            .child(self.footer(cx))
    }
}

impl Plugins {
    pub(super) fn send_annotation(
        &mut self,
        viewer: WeakEntity<Viewer>,
        route: &Route,
        text: String,
        refs: &[(usize, usize)],
        files: &[String],
    ) {
        self.sender
            .send(json!({"type":"plugin.rpc", "method":"board.act",
            "token":{"preview":viewer.entity_id().as_u64(), "annotate":true, "files":files},
            "input":{"repo":route.repo, "action":route.action(text, refs, files)}}));
        self.media_request = Some(viewer);
    }

    pub(super) fn receive_annotation(&mut self, e: &Value, cx: &mut App) {
        forget(&e["token"]["files"]);
        let error = e["error"].as_str();
        self.message = match error {
            Some(error) => format!("Annotation not sent: {error}"),
            None => text(&e["output"]["message"]).to_owned(),
        };
        let Some(request) = self
            .media_request
            .take_if(|r| r.entity_id().as_u64() == count(&e["token"]["preview"]))
        else {
            return;
        };
        let annotator = request
            .upgrade()
            .and_then(|viewer| viewer.read(cx).annotation().cloned())
            .and_then(|view| view.downcast::<Annotator>().ok());
        if let Some(annotator) = annotator {
            annotator.update(cx, |a, cx| a.finish(error, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `super::*` carries gpui's `test` macro, which would shadow the built-in.
    use core::prelude::v1::test;

    #[test]
    fn letterboxed_points_map_to_picture_pixels_and_back() {
        // A 2:1 picture in a 4:3 area: bars above and below.
        let fit = Fit::new([10., 20., 400., 300.], [200, 100]).unwrap();
        assert_eq!(fit.shown(), [400., 200.]);
        assert_eq!(fit.to_picture([210., 170.]), [100., 50.]);
        assert_eq!(fit.to_screen([100., 50.]), [210., 170.]);
        assert!(!fit.contains([210., 60.]), "the top bar is not the picture");
        assert!(fit.contains([10., 70.]));
        assert_eq!(fit.clamped([0., 500.]), [0., 100.]);
        // A tall picture in a wide area: bars left and right, scaled down.
        let fit = Fit::new([0., 0., 400., 200.], [100, 400]).unwrap();
        assert_eq!(fit.shown(), [50., 200.]);
        assert_eq!(fit.to_picture([175., 0.]), [0., 0.]);
        assert!(!fit.contains([100., 100.]));
        // A small picture is scaled up to fill the area.
        let fit = Fit::new([0., 0., 300., 300.], [30, 10]).unwrap();
        assert_eq!(fit.to_picture([150., 150.]), [15., 5.]);
        assert!(Fit::new([0., 0., 0., 300.], [30, 10]).is_none());
    }

    #[test]
    fn a_click_leaves_no_box_but_a_drag_keeps_it_normalized() {
        let mut sketch = Sketch::default();
        sketch.begin(Tool::Box, [50., 50.]);
        sketch.extend([52., 80.], 1.);
        assert!(!sketch.finish(4.), "too thin to mean a box");
        sketch.begin(Tool::Box, [80., 60.]);
        sketch.extend([20., 10.], 1.);
        assert!(sketch.finish(4.));
        assert_eq!(sketch.marks()[0].bounds(), [20., 10., 80., 60.]);
        // A single pen tap is a dot; tiny moves add no points.
        sketch.begin(Tool::Pen, [5., 5.]);
        assert!(!sketch.extend([5.5, 5.], 1.));
        assert!(sketch.extend([7., 5.], 1.));
        assert!(sketch.finish(4.));
        assert_eq!(sketch.marks()[1], Mark::Pen(vec![[5., 5.], [7., 5.]]));
    }

    #[test]
    fn undo_drops_the_open_drag_first_then_the_last_mark_and_reset_clears() {
        let mut sketch = Sketch::default();
        sketch.begin(Tool::Box, [0., 0.]);
        sketch.extend([40., 40.], 1.);
        sketch.finish(4.);
        sketch.begin(Tool::Pen, [1., 1.]);
        assert!(sketch.undo());
        assert_eq!(sketch.marks().len(), 1);
        assert!(sketch.undo());
        assert!(sketch.marks().is_empty());
        assert!(!sketch.undo());
        sketch.begin(Tool::Box, [0., 0.]);
        sketch.extend([40., 40.], 1.);
        sketch.finish(4.);
        sketch.reset();
        assert!(sketch.marks().is_empty() && !sketch.drawing());
    }

    #[test]
    fn ink_strokes_the_box_outline_and_leaves_the_inside() {
        let mut rgba = vec![255; 100 * 100 * 4];
        let marks = [Mark::Box {
            from: [80., 60.],
            to: [20., 20.],
        }];
        ink(&mut rgba, [100, 100], &marks);
        let at = |x: usize, y: usize| &rgba[(y * 100 + x) * 4..][..4];
        assert_eq!(at(50, 20), [0xff, 0x3b, 0x30, 255]);
        assert_eq!(at(20, 40), [0xff, 0x3b, 0x30, 255]);
        assert_eq!(at(50, 40), [255, 255, 255, 255]);
        assert_eq!(at(5, 5), [255, 255, 255, 255]);
    }

    #[test]
    fn export_writes_marked_then_original_in_rgba_and_forget_removes_only_ours() {
        // Blue pixels in BGRA, GPUI's layout for decoded pictures and frames.
        let mut pixels = image::RgbaImage::new(40, 20);
        for pixel in pixels.pixels_mut() {
            pixel.0 = [255, 0, 0, 255];
        }
        let picture = RenderImage::new([image::Frame::new(pixels)]);
        let marks = [Mark::Pen(vec![[10.5, 10.5]])];
        let files = export(&picture, 0, &marks).unwrap();
        let read = |path: &str| {
            image::load_from_memory_with_format(&fs::read(path).unwrap(), image::ImageFormat::Png)
                .unwrap()
                .to_rgba8()
        };
        let (marked, original) = (read(&files[0]), read(&files[1]));
        assert_eq!(original.dimensions(), (40, 20));
        assert_eq!(
            original.get_pixel(0, 0).0,
            [0, 0, 255, 255],
            "blue stays blue"
        );
        assert_eq!(marked.get_pixel(10, 10).0, [0xff, 0x3b, 0x30, 255]);
        assert_eq!(marked.get_pixel(30, 5).0, [0, 0, 255, 255]);
        let stranger = tempfile::Builder::new().suffix(".png").tempfile().unwrap();
        let mut named = files.clone();
        named.push(stranger.path().to_str().unwrap().to_owned());
        forget(&json!(named));
        assert!(files.iter().all(|f| !Path::new(f).exists()));
        assert!(
            stranger.path().exists(),
            "never deletes a file it did not write"
        );
    }

    #[test]
    fn route_sends_ready_cards_back_and_working_cards_to_their_chat() {
        let ready = json!({"id":"a", "ready":true, "pane":"p"});
        let route = super::route(Some("repo"), &ready).unwrap();
        let action = route.action("note".into(), &[(3, 0)], &["/tmp/x.png".to_owned()]);
        assert_eq!(
            action,
            json!({"op":"feedback", "id":"a", "note":"note", "files":["/tmp/x.png"], "refs":[[3, 0]]})
        );
        let working = json!({"id":"b", "live":{"pane":"agent-1"}});
        let action = super::route(Some("repo"), &working)
            .unwrap()
            .action("hi".into(), &[], &[]);
        assert_eq!(action["op"], "chat");
        assert_eq!(action["pane"], "agent-1");
        assert_eq!(action["text"], "hi");
        assert!(action["readyId"].is_null());
        let checking = json!({"id":"c", "ready":true, "checking":true, "owner_pane":"o"});
        assert_eq!(
            super::route(Some("repo"), &checking)
                .unwrap()
                .action(String::new(), &[], &[])["op"],
            "chat"
        );
        assert!(
            super::route(
                Some("repo"),
                &json!({"id":"d", "ready":true, "merged":true})
            )
            .is_none()
        );
        assert!(super::route(Some("repo"), &json!({"id":"e"})).is_none());
        assert!(super::route(None, &ready).is_none());
    }

    // The bridge splices labels in at UTF-16 indexes, as JS strings do.
    fn splice(text: &str, refs: &[(usize, usize)]) -> String {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut out = Vec::new();
        let mut start = 0;
        for (offset, index) in refs {
            out.extend_from_slice(&units[start..*offset]);
            out.extend(format!("<image {}>", index + 1).encode_utf16());
            start = *offset;
        }
        out.extend_from_slice(&units[start..]);
        String::from_utf16(&out).unwrap()
    }

    #[test]
    fn compose_places_both_images_and_coordinates_for_the_worker() {
        let shot = Shot {
            name: "Shop",
            path: Some("/w/shop.png"),
            size: [200, 100],
            shown: [400.4, 200.],
            window: [1280., 800.],
            moment: Moment::Still,
        };
        let marks = [Mark::Box {
            from: [20., 10.],
            to: [80., 30.],
        }];
        let (text, refs) = compose("Move this up 10% — 👍", &shot, &marks);
        let sent = splice(&text, &refs);
        assert!(sent.starts_with(
            "Move this up 10% — 👍\n\nMarked image: <image 1>\nOriginal image: <image 2>\n"
        ));
        assert!(sent.contains("200×100 px picture, shown at 400×200 px in a 1280×800 px window"));
        assert!(sent.contains("Original file: /w/shop.png"));
        assert!(sent.contains("1. Box x 20–80, y 10–30 (10.0–40.0% across, 10.0–30.0% down)"));
        let video = Shot {
            moment: Moment::Video {
                url: Some("https://v/clip.mp4".into()),
                source: [400, 200],
                time: 12.345,
                duration: 30.,
            },
            path: None,
            ..shot
        };
        let (text, _) = compose("", &video, &marks);
        assert!(text.starts_with("Marked image: "));
        assert!(
            text.contains("Video https://v/clip.mp4 paused at 0:12.345 (12.345 s) of 0:30.000")
        );
        assert!(text.contains("from a 400×200 px video"));
        assert!(text.ends_with("; video x 40–160, y 20–60"));
        let (text, _) = compose(
            "Whole thing",
            &Shot {
                moment: Moment::Still,
                ..video
            },
            &[],
        );
        assert!(text.contains("No marks drawn"));
    }

    #[test]
    fn animation_frames_and_clock_carry_exact_times() {
        assert_eq!(frame_time(&[0.1, 0.1, 0.04], 0), 0.);
        assert!((frame_time(&[0.1, 0.1, 0.04], 2) - 0.2).abs() < 1e-9);
        assert_eq!(clock_ms(0.), "0:00.000");
        assert_eq!(clock_ms(72.5), "1:12.500");
        assert_eq!(clock_ms(59.9996), "1:00.000");
    }
}
