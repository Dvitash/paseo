use gpui::{
    Animation, AnimationExt, AnyElement, App, AssetSource, Div, IntoElement, Pixels, Result,
    SharedString, Styled, Svg, Window, div, ease_out_quint, pulsating_between, rgb, rgba, svg,
};
use gpui_component::{Theme, ThemeMode};
use serde::{Deserialize, Deserializer, de::Error as _};
use std::{
    borrow::Cow,
    cell::Cell,
    fs,
    path::PathBuf,
    sync::{
        LazyLock, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant, SystemTime},
};

// GPUI handles monitor DPI. These are design pixels on the UI thread;
// measured bounds and pointer coordinates are already in window pixels.
thread_local! {
    static ZOOM: Cell<i64> = const { Cell::new(100) };
    static SOFTWARE_RENDERING: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn configure_motion(window: &Window) {
    SOFTWARE_RENDERING.set(
        window
            .gpu_specs()
            .is_some_and(|gpu| gpu.is_software_emulated),
    );
}

pub(crate) fn software_rendering() -> bool {
    SOFTWARE_RENDERING.get()
}

pub(crate) fn reveal(id: &'static str, element: Div) -> AnyElement {
    if software_rendering() {
        return element.into_any_element();
    }
    element
        .with_animation(
            id,
            Animation::new(Duration::from_millis(165)).with_easing(ease_out_quint()),
            |el, t| el.opacity(0.4 + 0.6 * t).top(px(6. * (1. - t))),
        )
        .into_any_element()
}

pub(crate) fn spinner(id: &'static str, size: f32, color: u32) -> AnyElement {
    // A plain dot that pulses; `size` is the box, the dot fills half of it.
    const PERIOD: Duration = Duration::from_millis(1200);
    let dot = move |opacity: f32| {
        div()
            .flex_none()
            .size(px(size * 0.5))
            .rounded_full()
            .bg(rgb(color))
            .opacity(opacity)
    };
    if software_rendering() {
        // Sample existing redraws, like the chat's working dots, without driving Mesa at display speed.
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        let phase = (START.elapsed().as_secs_f64() / PERIOD.as_secs_f64()).fract() as f32;
        return dot(0.4 + 0.6 * (phase * std::f32::consts::TAU).sin().abs()).into_any_element();
    }
    dot(1.)
        .with_animation(
            id,
            Animation::new(PERIOD)
                .repeat()
                .with_easing(pulsating_between(0.35, 1.)),
            move |_, t| dot(t),
        )
        .into_any_element()
}

pub(crate) fn zoom() -> i64 {
    ZOOM.get()
}

/// A design pixel: zoom times `scale.ui`. Use for widths, heights and icon boxes.
pub(crate) fn px(value: f32) -> Pixels {
    gpui::px(value * (zoom() as f32 / 100.) * SCALE.ui.get())
}

/// Type sizes and line heights: [`px`] times `scale.text`.
pub(crate) fn text_px(value: f32) -> Pixels {
    px(value * SCALE.text.get())
}

/// Padding, margins and gaps: [`px`] times `scale.spacing`.
pub(crate) fn space_px(value: f32) -> Pixels {
    px(value * SCALE.spacing.get())
}

/// Corner radii: [`px`] times `scale.radius`.
pub(crate) fn radius_px(value: f32) -> Pixels {
    px(value * SCALE.radius.get())
}

pub(crate) fn set_zoom(percent: i64, cx: &mut App) {
    let percent = percent.clamp(70, 160);
    if ZOOM.replace(percent) == percent {
        return;
    }
    EPOCH.fetch_add(1, Relaxed);
    // Root uses the theme's font size for rem-based spacing and controls.
    apply_theme(Theme::global_mut(cx));
    cx.refresh_windows();
}

/// Changes whenever zoom or the design changes. Views that keep measured
/// heights or colored text compare it to drop what they cached.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LayoutKey {
    epoch: u64,
    /// The type scale relative to design pixels, for keeping a scroll offset.
    pub(crate) scale: f32,
}

pub(crate) fn epoch() -> u64 {
    EPOCH.load(Relaxed)
}

pub(crate) fn layout() -> LayoutKey {
    LayoutKey {
        epoch: EPOCH.load(Relaxed),
        scale: zoom() as f32 / 100. * SCALE.ui.get() * SCALE.text.get(),
    }
}

static EPOCH: AtomicU64 = AtomicU64::new(0);

/// An f32 readable from any thread.
struct Live(AtomicU32);

impl Live {
    const fn new(value: f32) -> Self {
        Self(AtomicU32::new(value.to_bits()))
    }

    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }

    fn set(&self, value: f32) {
        self.0.store(value.to_bits(), Relaxed);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgb(u32);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rgba(u32);

fn hex(text: &str, digits: usize) -> Option<u32> {
    let digits_text = text.strip_prefix('#')?;
    (digits_text.len() == digits && digits_text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u32::from_str_radix(digits_text, 16).ok())
        .flatten()
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        hex(&text, 6)
            .map(Self)
            .ok_or_else(|| D::Error::custom(format!("expected \"#rrggbb\", got {text:?}")))
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        hex(&text, 8)
            .map(Self)
            .ok_or_else(|| D::Error::custom(format!("expected \"#rrggbbaa\", got {text:?}")))
    }
}

// Each token is a function so design.json can change it while Paseo runs.
macro_rules! colors {
    ($($name:ident $key:ident = $default:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct Colors {
            $($key: Rgb,)*
            /// Retired with the Changes tab; still accepted so older design.json files load.
            #[serde(rename = "removed")]
            _removed: Rgb,
        }

        impl Default for Colors {
            fn default() -> Self {
                Self { $($key: Rgb($default),)* _removed: Rgb(0xf28c82) }
            }
        }

        struct LiveColors {
            $($key: AtomicU32,)*
        }

        static COLORS: LiveColors = LiveColors { $($key: AtomicU32::new($default),)* };

        impl Colors {
            fn store(&self) {
                $(COLORS.$key.store(self.$key.0, Relaxed);)*
            }
        }

        $(
            #[allow(non_snake_case)]
            pub fn $name() -> u32 {
                COLORS.$key.load(Relaxed)
            }
        )*
    };
}

colors! {
    BG bg = 0x101113,
    SIDE side = 0x16171a,
    LINE line = 0x26282d,
    BORDER border = 0x373a41,
    FG fg = 0xf6f7f9,
    SOFT soft = 0xb1b5bf,
    DIM dim = 0x9096a3,
    ACCENT accent = 0x65afff,
    GREEN green = 0x51d69a,
    HOVER hover = 0x202226,
    SELECTED selected = 0x2c2f35,
    PANEL panel = 0x1b1d21,
    BUBBLE bubble = 0x25282e,
    RED red = 0xff7c83,
    FIELD field = 0x222429,
    AMBER amber = 0xf6b55c,
    GOLD gold = 0xffce67,
    BLUE blue = 0x7ebaff,
    ROSE rose = 0xff91ad,
    CYAN cyan = 0x58d2de,
    VIOLET violet = 0xb9a2ff,
    SUCCESS success = 0x49d491,
    WARNING warning = 0xf5b254,
    DANGER danger = 0xff8282,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Fonts {
    /// Interface family; empty follows the desktop's interface font.
    ui: String,
    /// Code and terminal family; empty follows fontconfig's monospace.
    mono: String,
    /// The theme's rem base, used by gpui-component controls.
    ui_size: f32,
    mono_size: f32,
}

impl Default for Fonts {
    fn default() -> Self {
        Self {
            ui: String::new(),
            mono: String::new(),
            ui_size: 16.,
            mono_size: 13.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Scale {
    ui: f32,
    text: f32,
    spacing: f32,
    radius: f32,
}

impl Default for Scale {
    fn default() -> Self {
        Self {
            ui: 1.,
            text: 1.,
            spacing: 1.,
            radius: 1.,
        }
    }
}

struct LiveScale {
    ui: Live,
    text: Live,
    spacing: Live,
    radius: Live,
}

static SCALE: LiveScale = LiveScale {
    ui: Live::new(1.),
    text: Live::new(1.),
    spacing: Live::new(1.),
    radius: Live::new(1.),
};

/// gpui-component's own surfaces: inputs, popovers, scrollbars and dialogs.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Controls {
    selection: Rgba,
    scrollbar_thumb: Rgba,
    scrollbar_thumb_hover: Rgba,
    radius: f32,
    radius_lg: f32,
    shadow: bool,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            selection: Rgba(0x489aff54),
            scrollbar_thumb: Rgba(0xffffff30),
            scrollbar_thumb_hover: Rgba(0xffffff50),
            radius: 10.,
            radius_lg: 16.,
            shadow: true,
        }
    }
}

const PALETTE: [u32; 16] = [
    0x101113, 0xe07070, 0x5dba80, 0xd4a44a, 0x6a9de0, 0xb07ad0, 0x4aabb8, 0xd4d4d8, 0x747c7a,
    0xe89090, 0x7ecf9a, 0xe0be6e, 0x8ab4e8, 0xc49ae0, 0x6ec2cc, 0xf0f0f2,
];

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct TerminalDesign {
    font_size: f32,
    /// ANSI colors 0-15.
    palette: [Rgb; 16],
}

impl Default for TerminalDesign {
    fn default() -> Self {
        Self {
            font_size: 16.,
            palette: PALETTE.map(Rgb),
        }
    }
}

static ANSI: [AtomicU32; 16] = {
    let mut slots = [const { AtomicU32::new(0) }; 16];
    let mut i = 0;
    while i < 16 {
        slots[i] = AtomicU32::new(PALETTE[i]);
        i += 1;
    }
    slots
};
static TERMINAL_SIZE: Live = Live::new(16.);

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Palette {
    colors: Colors,
    selection: Rgba,
    scrollbar_thumb: Rgba,
    scrollbar_thumb_hover: Rgba,
    palette: [Rgb; 16],
}

// Older custom design files have only a dark palette.
static DEFAULT_LIGHT: LazyLock<Palette> = LazyLock::new(|| {
    Design::parse(include_str!("../design.json"))
        .expect("bundled design")
        .light
        .expect("bundled light palette")
});
static LIGHT: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_light() -> bool {
    LIGHT.load(Relaxed)
}

pub(crate) fn set_light(light: bool, cx: &mut App) {
    if LIGHT.swap(light, Relaxed) == light {
        return;
    }
    let mode = if light {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    Theme::change(mode, None, cx);
    DESIGN.read().unwrap().store_palette();
    EPOCH.fetch_add(1, Relaxed);
    apply_theme(Theme::global_mut(cx));
    cx.refresh_windows();
}

/// The contents of design.json. Missing keys keep their defaults, unknown keys
/// are rejected so a typo never silently does nothing.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Design {
    colors: Colors,
    light: Option<Palette>,
    fonts: Fonts,
    scale: Scale,
    controls: Controls,
    terminal: TerminalDesign,
}

impl Design {
    fn parse(text: &str) -> std::result::Result<Self, String> {
        let design: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let ranges = [
            ("scale.ui", design.scale.ui, 0.5, 3.),
            ("scale.text", design.scale.text, 0.5, 3.),
            ("scale.spacing", design.scale.spacing, 0., 4.),
            ("scale.radius", design.scale.radius, 0., 4.),
            ("fonts.ui_size", design.fonts.ui_size, 6., 48.),
            ("fonts.mono_size", design.fonts.mono_size, 6., 48.),
            ("controls.radius", design.controls.radius, 0., 32.),
            ("controls.radius_lg", design.controls.radius_lg, 0., 32.),
            ("terminal.font_size", design.terminal.font_size, 10., 32.),
        ];
        for (key, value, min, max) in ranges {
            if !(min..=max).contains(&value) {
                return Err(format!(
                    "{key} must be between {min} and {max}, got {value}"
                ));
            }
        }
        Ok(design)
    }

    fn palette(&self) -> Palette {
        if is_light() {
            return self.light.unwrap_or_else(|| *DEFAULT_LIGHT);
        }
        Palette {
            colors: self.colors,
            selection: self.controls.selection,
            scrollbar_thumb: self.controls.scrollbar_thumb,
            scrollbar_thumb_hover: self.controls.scrollbar_thumb_hover,
            palette: self.terminal.palette,
        }
    }

    fn store_palette(&self) {
        let palette = self.palette();
        palette.colors.store();
        for (slot, color) in ANSI.iter().zip(palette.palette) {
            slot.store(color.0, Relaxed);
        }
    }

    fn store(&self) {
        self.store_palette();
        SCALE.ui.set(self.scale.ui);
        SCALE.text.set(self.scale.text);
        SCALE.spacing.set(self.scale.spacing);
        SCALE.radius.set(self.scale.radius);
        TERMINAL_SIZE.set(self.terminal.font_size);
        let family = self.fonts.mono.trim();
        *MONO.write().unwrap() = if family.is_empty() {
            SYSTEM_MONO.as_str().into()
        } else {
            SharedString::new(family)
        };
    }
}

static DESIGN: LazyLock<RwLock<Design>> = LazyLock::new(Default::default);
static MONO: LazyLock<RwLock<SharedString>> =
    LazyLock::new(|| RwLock::new(SYSTEM_MONO.as_str().into()));
/// gpui-component's mono family, restored when design.json clears `fonts.mono`.
static THEME_MONO: OnceLock<SharedString> = OnceLock::new();

pub(crate) fn mono() -> SharedString {
    MONO.read().unwrap().clone()
}

pub(crate) fn terminal_font_size() -> f32 {
    TERMINAL_SIZE.get()
}

pub(crate) fn ansi(index: usize) -> u32 {
    ANSI[index].load(Relaxed)
}

// Windows 11 ships Cascadia Mono; Consolas is on every earlier release.
#[cfg(windows)]
static SYSTEM_MONO: LazyLock<String> = LazyLock::new(|| {
    let fonts = std::env::var_os("WINDIR").map_or_else(
        || PathBuf::from(r"C:\Windows\Fonts"),
        |dir| PathBuf::from(dir).join("Fonts"),
    );
    if fonts.join("CascadiaMono.ttf").is_file() {
        "Cascadia Mono".into()
    } else {
        "Consolas".into()
    }
});

#[cfg(not(windows))]
static SYSTEM_MONO: LazyLock<String> = LazyLock::new(|| {
    std::process::Command::new("fc-match")
        .args(["-f", "%{family[0]}", "monospace"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .filter(|family| !family.is_empty())
        .unwrap_or_else(|| "monospace".into())
});

// GPUI resolves this name to the Windows message font (Segoe UI).
#[cfg(windows)]
static SYSTEM_UI: LazyLock<String> = LazyLock::new(|| ".SystemUIFont".into());

// Linux Chromium uses the desktop's interface font for system-ui. Fontconfig
// alone can resolve it to the browser's Arial fallback instead.
#[cfg(not(windows))]
static SYSTEM_UI: LazyLock<String> = LazyLock::new(|| {
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "font-name"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            let font = String::from_utf8(output.stdout).ok()?;
            let (family, _) = font.trim().trim_matches('\'').rsplit_once(' ')?;
            Some(family.to_owned())
        })
        .unwrap_or_else(|| ".SystemUIFont".into())
});

fn apply_theme(theme: &mut Theme) {
    let design = DESIGN.read().unwrap();
    let theme_mono = THEME_MONO.get_or_init(|| theme.mono_font_family.clone());
    let ui = design.fonts.ui.trim();
    theme.font_family = if ui.is_empty() {
        SYSTEM_UI.as_str().into()
    } else {
        SharedString::new(ui)
    };
    theme.mono_font_family = if design.fonts.mono.trim().is_empty() {
        theme_mono.clone()
    } else {
        mono()
    };
    theme.font_size = text_px(design.fonts.ui_size);
    theme.mono_font_size = text_px(design.fonts.mono_size);
    theme.radius = gpui::px(design.controls.radius * SCALE.radius.get());
    theme.radius_lg = gpui::px(design.controls.radius_lg * SCALE.radius.get());
    theme.shadow = design.controls.shadow;
    theme.background = rgb(BG()).into();
    theme.foreground = rgb(FG()).into();
    theme.caret = rgb(FG()).into();
    theme.border = rgb(LINE()).into();
    theme.input = rgb(BORDER()).into();
    theme.muted = rgb(PANEL()).into();
    theme.muted_foreground = rgb(DIM()).into();
    theme.popover = rgb(PANEL()).into();
    theme.popover_foreground = rgb(FG()).into();
    theme.accent = rgb(HOVER()).into();
    theme.accent_foreground = rgb(FG()).into();
    theme.primary = rgb(FG()).into();
    theme.primary_foreground = rgb(BG()).into();
    theme.ring = rgb(ACCENT()).into();
    let palette = design.palette();
    theme.selection = rgba(palette.selection.0).into();
    theme.scrollbar_thumb = rgba(palette.scrollbar_thumb.0).into();
    theme.scrollbar_thumb_hover = rgba(palette.scrollbar_thumb_hover.0).into();
}

fn install(design: Design) -> bool {
    if *DESIGN.read().unwrap() == design {
        return false;
    }
    design.store();
    *DESIGN.write().unwrap() = design;
    EPOCH.fetch_add(1, Relaxed);
    true
}

/// design.json beside the executable, or `PASEO_DESIGN`.
fn design_path() -> Option<PathBuf> {
    std::env::var_os("PASEO_DESIGN")
        .map(PathBuf::from)
        .or_else(|| Some(std::env::current_exe().ok()?.with_file_name("design.json")))
}

/// Polls one file and hands back each valid new version. An invalid or
/// missing file keeps whatever design was applied last.
struct Watch {
    path: PathBuf,
    seen: Option<(SystemTime, u64)>,
}

impl Watch {
    fn poll(&mut self) -> Option<Design> {
        let stamp = fs::metadata(&self.path)
            .ok()
            .map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        if stamp == self.seen {
            return None;
        }
        let was_present = self.seen.is_some();
        self.seen = stamp;
        if stamp.is_none() {
            if was_present {
                eprintln!(
                    "Paseo design {} was removed; keeping the current design.",
                    self.path.display()
                );
            }
            return None;
        }
        let parsed = fs::read_to_string(&self.path)
            .map_err(|e| e.to_string())
            .and_then(|text| Design::parse(&text));
        match parsed {
            Ok(design) => Some(design),
            Err(error) => {
                eprintln!(
                    "Paseo ignored {}: {error}. Keeping the last good design.",
                    self.path.display()
                );
                None
            }
        }
    }
}

/// Applies the design file and the base theme, then reloads the file whenever it changes.
pub(crate) fn init(cx: &mut App) {
    const POLL: Duration = Duration::from_millis(400);
    let mut watch = design_path().map(|path| Watch { path, seen: None });
    if let Some(design) = watch.as_mut().and_then(Watch::poll) {
        install(design);
    }
    apply_theme(Theme::global_mut(cx));
    let Some(mut watch) = watch else { return };
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(POLL).await;
            let Some(design) = watch.poll() else { continue };
            let applied = cx.update(|cx| {
                if install(design) {
                    apply_theme(Theme::global_mut(cx));
                    cx.refresh_windows();
                }
            });
            if applied.is_err() {
                break;
            }
        }
    })
    .detach();
}

pub struct Assets;
static ICONS: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/icons.rs"));

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, data)) = ICONS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(data)));
        }
        gpui_component_assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut names = gpui_component_assets::Assets.list(path)?;
        names.extend(
            ICONS
                .iter()
                .filter_map(|(name, _)| name.starts_with(path).then_some((*name).into())),
        );
        Ok(names)
    }
}

pub fn provider_icon(provider: &str) -> &'static str {
    match provider {
        "router" => "git-branch",
        "omp" => "omp",
        "codex" => "codex",
        "claude" => "claude",
        "opencode" => "opencode",
        "pi" => "pi",
        "copilot" => "copilot",
        "gemini" => "gemini",
        "cursor" => "cursor",
        "grok" => "grok",
        "antigravity" => "antigravity",
        _ => "bot",
    }
}

pub fn icon(name: &'static str, size: f32) -> Svg {
    svg()
        .path(name)
        .size(px(size))
        .flex_none()
        .text_color(rgb(SOFT()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_design_keeps_other_defaults() {
        let design =
            Design::parse(r##"{"colors": {"bg": "#000000"}, "scale": {"spacing": 1.5}}"##).unwrap();
        assert_eq!(design.colors.bg, Rgb(0));
        assert_eq!(design.colors.fg, Colors::default().fg);
        assert_eq!(design.scale.spacing, 1.5);
        assert_eq!(design.fonts, Fonts::default());
    }

    #[test]
    fn invalid_designs_are_rejected() {
        for text in [
            r##"{"colors": {"bg": "#12345"}}"##,
            r##"{"colors": {"bg": "181b1a"}}"##,
            r##"{"colors": {"bg": "#gggggg"}}"##,
            r##"{"controls": {"selection": "#ffffff"}}"##,
            r##"{"colours": {}}"##,
            r##"{"colors": {"backgrond": "#000000"}}"##,
            r##"{"scale": {"ui": 0}}"##,
            r##"{"terminal": {"palette": ["#000000"]}}"##,
            r##"{"colors": {"bg": "#000000"}"##,
        ] {
            assert!(Design::parse(text).is_err(), "accepted {text}");
        }
    }

    #[test]
    fn watch_keeps_last_good_design_across_bad_and_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("design.json");
        let mut watch = Watch {
            path: path.clone(),
            seen: None,
        };
        assert_eq!(watch.poll(), None);
        fs::write(&path, r##"{"colors": {"bg": "#010203"}}"##).unwrap();
        assert_eq!(watch.poll().unwrap().colors.bg, Rgb(0x010203));
        assert_eq!(watch.poll(), None, "unchanged file reloads");
        fs::write(&path, r##"{"colors": {"bg": "#0102"##).unwrap();
        assert_eq!(watch.poll(), None, "half-written file applies");
        fs::remove_file(&path).unwrap();
        assert_eq!(watch.poll(), None);
        fs::write(&path, r#"{"scale": {"text": 1.25}}"#).unwrap();
        assert_eq!(watch.poll().unwrap().scale.text, 1.25);
    }
}
