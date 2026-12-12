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
    #[cfg(target_os = "linux")]
    renderer::prepare();
    Application::new().with_assets(style::Assets).run(|cx| {
        gpui_component::init(cx);
        cx.text_system()
            .add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
                "../assets/slots.ttf"
            ))])
            .expect("load attachment spacing");
        Theme::change(ThemeMode::Dark, None, cx);
        style::apply(Theme::global_mut(cx));
        workspace::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1320.), px(860.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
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
