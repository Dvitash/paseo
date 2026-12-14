use gpui::{
    Animation, AnimationExt, AnyElement, App, AssetSource, IntoElement, Pixels, Result,
    ParentElement, SharedString, Styled, Svg, Window, div, rgb, rgba, svg,
};
use gpui_component::Theme;
use std::{
    borrow::Cow,
    cell::Cell,
    sync::LazyLock,
    time::{Duration, Instant},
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

pub(crate) fn spinner(id: &'static str, size: f32, color: u32) -> AnyElement {
    // Braille frames (cli-spinners "dots"): plain text, so no rotated-SVG edge artifacts.
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    const PERIOD: Duration = Duration::from_millis(800);
    let glyph = move |frame: usize| {
        div()
            .flex_none()
            .text_size(px(size))
            .line_height(px(size))
            .text_color(rgb(color))
            .child(FRAMES[frame % FRAMES.len()])
    };
    if software_rendering() {
        // Sample existing redraws, like the chat's working dots, without driving Mesa at display speed.
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        let phase = (START.elapsed().as_secs_f64() / PERIOD.as_secs_f64()).fract();
        return glyph((phase * FRAMES.len() as f64) as usize).into_any_element();
    }
    glyph(0)
        .with_animation(id, Animation::new(PERIOD).repeat(), move |_, t| {
            glyph((t * FRAMES.len() as f32) as usize)
        })
        .into_any_element()
}

pub(crate) fn zoom() -> i64 {
    ZOOM.get()
}

pub(crate) fn px(value: f32) -> Pixels {
    gpui::px(value * (zoom() as f32 / 100.))
}

pub(crate) fn set_zoom(percent: i64, cx: &mut App) {
    let percent = percent.clamp(70, 160);
    if ZOOM.replace(percent) == percent {
        return;
    }
    // Root uses the theme's font size for rem-based spacing and controls.
    let theme = Theme::global_mut(cx);
    theme.font_size = px(16.);
    theme.mono_font_size = px(13.);
    cx.refresh_windows();
}

// Default dark tint in packages/app/src/styles/theme.ts.
pub const BG: u32 = 0x181b1a;
pub const SIDE: u32 = 0x141716;
pub const LINE: u32 = 0x252b2a;
pub const BORDER: u32 = 0x2f3534;
pub const FG: u32 = 0xfafafa;
pub const SOFT: u32 = 0xa1a5a4;
pub const DIM: u32 = 0x717574;
pub const ACCENT: u32 = 0x7ccba0;
pub const GREEN: u32 = 0x20744a;
pub const HOVER: u32 = 0x202322;
pub const SELECTED: u32 = 0x272a29;
pub const PANEL: u32 = 0x1e2120;
pub const BUBBLE: u32 = 0x434645;
pub const RED: u32 = 0xc64f43;

pub fn mono() -> &'static str {
    static FAMILY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FAMILY.get_or_init(|| {
        std::process::Command::new("fc-match")
            .args(["-f", "%{family[0]}", "monospace"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .filter(|family| !family.is_empty())
            .unwrap_or_else(|| "monospace".into())
    })
}

pub fn apply(theme: &mut Theme) {
    // Linux Chromium uses the desktop's interface font for system-ui. Fontconfig
    // alone can resolve it to the browser's Arial fallback instead.
    if let Ok(output) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "font-name"])
        .output()
        && output.status.success()
        && let Ok(font) = std::str::from_utf8(&output.stdout)
        && let Some((family, _)) = font.trim().trim_matches('\'').rsplit_once(' ')
    {
        theme.font_family = family.to_owned().into();
    } else {
        theme.font_family = ".SystemUIFont".into();
    }
    theme.background = rgb(BG).into();
    theme.foreground = rgb(FG).into();
    theme.caret = rgb(FG).into();
    theme.border = rgb(LINE).into();
    theme.input = rgb(BORDER).into();
    theme.muted = rgb(PANEL).into();
    theme.muted_foreground = rgb(DIM).into();
    theme.popover = rgb(SELECTED).into();
    theme.popover_foreground = rgb(FG).into();
    theme.accent = rgb(HOVER).into();
    theme.accent_foreground = rgb(FG).into();
    theme.primary = rgb(GREEN).into();
    theme.primary_foreground = rgb(FG).into();
    theme.ring = rgb(BUBBLE).into();
    theme.selection = rgba(0xffffff33).into();
    theme.scrollbar_thumb = rgba(0xffffff30).into();
    theme.scrollbar_thumb_hover = rgba(0xffffff50).into();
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
        .text_color(rgb(SOFT))
}
