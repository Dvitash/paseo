// The desktop is a window, not a console program.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod bridge;
mod chat;
mod composer;
mod explorer;
mod pip;
mod plugins;
mod preview;
#[cfg(target_os = "linux")]
mod renderer;
mod schedules;
mod story;
mod style;
mod terminal;
mod video;
mod workspace;

use gpui::*;
use gpui_component::{Root, Theme, ThemeMode};
use workspace::Workspace;

fn main() {
    // Windows has no ffplay, so alerts.mjs plays alert sounds through this executable.
    #[cfg(windows)]
    {
        let mut args = std::env::args_os().skip(1);
        if args.next().as_deref() == Some(std::ffi::OsStr::new("--play-sound")) {
            if let Err(error) = video::play_sound(&args.next().unwrap_or_default()) {
                eprintln!("{error}");
                std::process::exit(1);
            }
            return;
        }
    }
    #[cfg(target_os = "linux")]
    renderer::prepare();
    #[cfg(self_update)]
    let handoff = workspace::reload::take();
    Application::new()
        .with_assets(style::Assets)
        .run(move |cx| {
            gpui_component::init(cx);
            cx.text_system()
                .add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
                    "../assets/slots.ttf"
                ))])
                .expect("load attachment spacing");
            Theme::change(ThemeMode::Dark, None, cx);
            style::init(cx);
            workspace::bind_keys(cx);
            let bounds = WindowBounds::centered(size(px(1320.), px(860.)), cx);
            #[cfg(self_update)]
            let bounds = handoff.as_ref().map_or(bounds, |state| state.bounds());
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(bounds),
                    window_min_size: Some(size(px(740.), px(500.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Paseo".into()),
                        ..Default::default()
                    }),
                    app_id: Some("paseo-native".into()),
                    ..Default::default()
                },
                |window, cx| {
                    style::configure_motion(window);
                    let view = cx.new(|cx| Workspace::new(window, cx));
                    #[cfg(self_update)]
                    view.update(cx, |workspace, cx| {
                        workspace.watch_release(handoff, window, cx)
                    });
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .expect("open Paseo window");
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            cx.activate(true);
        });
}
