use super::*;
use std::time::Instant;

pub(super) struct Media<'a> {
    pub id: &'a str,
    pub sender: &'a Sender,
    pub files: &'a mut HashMap<String, FileView>,
}

impl Media<'_> {
    pub fn gallery(
        &mut self,
        index: usize,
        images: &[SharedString],
        cx: &mut Context<Chat>,
    ) -> Stateful<Div> {
        let height = if images.len() == 1 { 320. } else { 210. };
        div().id(("gallery",index)).flex().flex_col().w_full().gap_2().children(images.chunks(2).enumerate().map(|(row,pair)|{
            div().flex().w_full().gap_2().h(px(height)).flex_none().children(pair.iter().enumerate().map(|(col,url)|{
                let tile=div().id(("tile",row*2+col)).flex_1().min_w_0().h_full().flex().items_center().justify_center().rounded_lg().overflow_hidden().bg(rgb(PANEL())).text_color(rgb(MUTED())).text_size(text_px(13.));
                let key=format!("image:{url}");
                match self.files.get(&key) {
                    Some(FileView::Ready(view))=>tile.child(view.clone()),
                    Some(FileView::Failed(error))=>tile.child(format!("Retry · {error}")).cursor_pointer().hover(|s|s.bg(rgb(HOVER()))).on_click(cx.listener(move|chat,_,_,cx|{
                        chat.files.remove(&key);
                        cx.notify();
                    })),
                    state=>{
                        if state.is_none(){
                            self.sender.send(json!({"type":"attachment.fetch","id":self.id,"key":key,"file":{"source":url.as_str()}}));
                            self.files.insert(key,FileView::Loading);
                        }
                        tile.child("Loading image…")
                    }
                }
            }))
        }))
    }
}

#[derive(Default)]
pub(crate) struct WorkingDots {
    tick: Option<Task<()>>,
    timer: Option<(Instant, f64)>,
}

impl WorkingDots {
    pub(crate) fn timed(elapsed: f64) -> Self {
        Self {
            timer: Some((Instant::now(), elapsed)),
            ..Self::default()
        }
    }
}

impl Render for WorkingDots {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        const CYCLE: u64 = 950;
        let ms = (START.elapsed().as_millis() % CYCLE as u128) as u64;
        let step = ms * 6 / CYCLE;
        let delay = ((step + 1) * CYCLE).div_ceil(6) - ms;
        // Schedule only the next visible step; off-screen turns stop ticking.
        self.tick = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
        let dots = div().relative().size(px(14.)).flex_none().children(
            [0, 1, 3, 5, 4, 2]
                .into_iter()
                .enumerate()
                .map(|(position, dot)| {
                    let age = (6 + step as usize - position) % 6;
                    div()
                        .absolute()
                        .left(px(3. + (dot % 2) as f32 * 5.))
                        .top(px((dot / 2) as f32 * 5.))
                        .size(px(3.))
                        .rounded_full()
                        .bg(rgb(INK()))
                        .opacity([1., 0.78, 0.56, 0.34, 0., 0.][age])
                }),
        );
        if let Some((since, elapsed)) = self.timer {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(dots)
                .child(duration((elapsed + since.elapsed().as_secs_f64()) * 1000.))
        } else {
            dots
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn consecutive_tool_images_preserve_order_and_surrounding_prose() {
        let images: Vec<_> = (1..=8)
            .map(|n| format!("file:///tmp/paseo-attachments/{n:064x}.png"))
            .collect();
        let gallery = images
            .iter()
            .map(|url| format!("![Image]({url})"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let doc = markdown(&format!(
            "Before\n\n{gallery}\n\nAfter\n\n```md\n{gallery}\n```"
        ));
        let [
            Block::Prose { .. },
            Block::Images(urls),
            Block::Prose { .. },
            Block::Code { .. },
        ] = doc.blocks.as_slice()
        else {
            panic!("expected one gallery between text blocks followed by literal code")
        };
        assert!(
            urls.iter()
                .map(|s| s.as_str())
                .eq(images.iter().map(String::as_str))
        );
    }
}
