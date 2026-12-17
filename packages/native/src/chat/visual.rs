use super::*;
use crate::{preview::Viewer, story::Story};
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{App, Entity, RenderOnce};

#[derive(Clone)]
pub(super) struct Figure {
    title: SharedString,
    source: SharedString,
    svg: bool,
}

impl Figure {
    pub(super) fn parse(info: &str, raw: &str, code: &str) -> Option<Self> {
        let kind = info.split_whitespace().next()?;
        if !matches!(kind, "visual" | "svg") || code.len() > 256 * 1024 || code.trim().is_empty() {
            return None;
        }
        // CommonMark also ends an unfinished block at EOF during streaming.
        let (open, _) = raw.trim_start().split_once('\n')?;
        let marker = open.chars().next()?;
        let width = open.chars().take_while(|c| *c == marker).count();
        let end = raw.lines().last()?.trim();
        if end.len() < width || !end.chars().all(|c| c == marker) {
            return None;
        }
        let svg = kind == "svg";
        if svg && !code.trim_start().starts_with("<svg") {
            return None;
        }
        let name = info[kind.len()..].trim();
        let title = match (name, svg) {
            ("", true) => "Diagram",
            ("", false) => "Interactive visual",
            _ => name,
        };
        Some(Self {
            title: SharedString::new(title),
            source: SharedString::new(code),
            svg,
        })
    }

    pub(super) fn card(&self, index: usize) -> AnyElement {
        div()
            .id(("figure", index))
            .relative()
            .w_full()
            .h(px(394.))
            .flex_none()
            .child(Card(self.clone()))
            .into_any_element()
    }

    fn html(&self) -> SharedString {
        if !self.svg {
            return self.source.clone();
        }
        // Image mode keeps OMP diagrams inert, including scripts and foreignObject.
        let mut svg = self
            .source
            .replace("currentColor", &format!("#{:06x}", INK()));
        let palette = [
            ("fg", INK()),
            ("muted", MUTED()),
            ("border", BORDER()),
            ("surface", PANEL()),
            ("accent", ACCENT()),
            ("success", style::SUCCESS()),
            ("warning", AMBER()),
            ("error", RED()),
            ("c1", ACCENT()),
            ("c2", style::BLUE()),
            ("c3", AMBER()),
            ("c4", style::VIOLET()),
            ("c5", style::ROSE()),
            ("c6", style::CYAN()),
        ];
        if !svg.split('>').next().unwrap().contains("xmlns=") {
            svg.insert_str(
                svg.find("<svg").unwrap() + 4,
                " xmlns=\"http://www.w3.org/2000/svg\"",
            );
        }
        for (key, color) in palette {
            let token = format!("var(--{key})");
            if svg.contains(&token) {
                svg = svg.replace(&token, &format!("#{color:06x}"));
            }
        }
        format!("<style>body{{margin:0;background:#{:06x}}}img{{display:block;width:100%;height:100vh;object-fit:contain}}</style><img src=\"data:image/svg+xml;base64,{}\">", PANEL(), STANDARD.encode(svg)).into()
    }
}

#[derive(gpui::IntoElement)]
struct Card(Figure);

// A long answer can contain many figures within one virtualized row. Limit
// automatic starts across chats; further figures still open in the viewer.
thread_local! {
    static INLINE_PAGES: Cell<usize> = const { Cell::new(0) };
}

struct View {
    page: Option<Entity<Story>>,
    expanded: bool,
}

impl Drop for View {
    fn drop(&mut self) {
        if self.page.is_some() {
            INLINE_PAGES.set(INLINE_PAGES.get() - 1);
        }
    }
}

impl RenderOnce for Card {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let figure = self.0;
        // Scope Chromium to the visible card, never the transcript cache. A streaming
        // continuation after the fence keeps its page and selections intact.
        // SVG figures bake the palette into their page; a theme switch rebuilds them.
        let epoch = if figure.svg {
            style::epoch() as usize
        } else {
            0
        };
        let state = window.use_keyed_state((figure.source.clone(), epoch), cx, |_, cx| View {
            page: (INLINE_PAGES.get() < 2).then(|| {
                let page = Story::visual(figure.html(), cx);
                INLINE_PAGES.set(INLINE_PAGES.get() + 1);
                page
            }),
            expanded: false,
        });
        let view = state.read(cx);
        let mut body = div().w_full().flex_1().min_h_0();
        let source = figure.source.clone();
        let title = figure.title.clone();
        let state = state.clone();
        let expand = move |window: &mut Window, cx: &mut App| {
            state.update(cx, |view, cx| {
                let page = view
                    .page
                    .clone()
                    .unwrap_or_else(|| Story::visual(figure.html(), cx));
                page.update(cx, |p, cx| p.set_inline(false, cx));
                let viewer = Viewer::visual(figure.title.clone(), page, window, cx);
                if let Some(viewer) = viewer.upgrade() {
                    view.expanded = true;
                    cx.observe_release(&viewer, |view, _, cx| {
                        view.expanded = false;
                        if let Some(page) = &view.page {
                            page.update(cx, |p, cx| p.set_inline(true, cx));
                        }
                        cx.notify();
                    })
                    .detach();
                    cx.notify();
                }
            });
        };
        if !view.expanded {
            if let Some(page) = &view.page {
                body = body.child(page.clone());
            } else {
                let open = expand.clone();
                body = body.flex().items_center().justify_center().child(
                    div()
                        .id("open-visual")
                        .cursor_pointer()
                        .rounded_md()
                        .px_3()
                        .py_2()
                        .bg(rgb(FIELD()))
                        .hover(|s| s.bg(rgb(SELECTED())))
                        .child("Open visual")
                        .on_click(move |_, w, cx| open(w, cx)),
                );
            }
        }
        // The frame's intrinsic dimensions must not change the list's measurement
        // of the text above and below it when Chromium delivers its first image.
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(radius_px(12.))
            .border_1()
            .border_color(rgb(LINE()))
            .bg(rgb(PANEL()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space_px(8.))
                    .pl_3()
                    .pr_2()
                    .h(px(34.))
                    .flex_none()
                    .border_b_1()
                    .border_color(rgb(LINE()))
                    .text_size(text_px(13.))
                    .text_color(rgb(MUTED()))
                    .child(icon("chart-column", 15.).text_color(rgb(ACCENT())))
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .child(Clipboard::new("copy-source").value(source))
                    .child(
                        action("expand")
                            .child(icon("maximize-2", 15.))
                            .tooltip(|w, cx| Tooltip::new("Expand visual").build(w, cx))
                            .on_click(move |_, w, cx| expand(w, cx)),
                    ),
            )
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_fences_require_an_explicit_close_and_assistant_context() {
        let text = "Before\n\n````visual Region sales\n<button>Sales</button>\n```";
        assert!(matches!(
            parse_markdown(text, true).blocks[1],
            Block::Code { .. }
        ));
        let done = format!("{text}`\n\nAfter");
        assert!(matches!(markdown(&done).blocks[1], Block::Code { .. }));
        let doc = parse_markdown(&done, true);
        let [
            Block::Prose { .. },
            Block::Visual(figure),
            Block::Prose { .. },
        ] = doc.blocks.as_slice()
        else {
            panic!("missing figure")
        };
        assert_eq!(figure.title.as_str(), "Region sales");
        assert_eq!(figure.html().trim(), "<button>Sales</button>");
        for text in [
            "```html\n<button>Sales</button>\n```",
            "> ```visual\n> <b>x</b>\n> ```",
            "```visual\n\n```",
            "```visual\n<script>run()</script>",
        ] {
            assert!(matches!(
                parse_markdown(text, true).blocks[0],
                Block::Code { .. }
            ));
        }
    }

    #[test]
    fn omp_svg_is_an_image_not_live_markup() {
        let doc = parse_markdown(
            "~~~svg\r\n<svg><script>go()</script><g xmlns=\"urn:test\"/><path fill='var(--c1)'/></svg>\r\n~~~",
            true,
        );
        let Block::Visual(figure) = &doc.blocks[0] else {
            panic!("missing diagram")
        };
        let html = figure.html();
        assert!(!html.contains("<script>"));
        let data = html
            .split_once("data:image/svg+xml;base64,")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        let svg = String::from_utf8(STANDARD.decode(data).unwrap()).unwrap();
        assert!(svg.contains("xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(svg.contains("fill='#"));
    }
}
