use super::*;
use gpui_component::tooltip::Tooltip;
use std::fmt::Write;

#[derive(Default)]
pub(super) struct Queue {
    held: bool,
    messages: Vec<Message>,
}

struct Message {
    id: SharedString,
    preview: SharedString,
    progress: Option<&'static str>,
}

impl Queue {
    pub(super) fn new(event: &Value) -> Self {
        let messages = event["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| {
                let mut preview = String::new();
                if let Some(sender) = item["sender"].as_str() {
                    preview.push_str(sender);
                    preview.push_str(": ");
                }
                if let Some(provider) = item["provider"].as_str() {
                    write!(preview, "Switch to {provider} · ").unwrap();
                }
                let text = string(item, "text");
                preview.push_str(text);
                let count = item["attachments"].as_u64().unwrap_or(0);
                if count > 0 {
                    if !text.is_empty() {
                        preview.push_str(" · ");
                    }
                    let suffix = if count == 1 { "" } else { "s" };
                    write!(preview, "{count} attachment{suffix}").unwrap();
                }
                Message {
                    id: string(item, "id").to_owned().into(),
                    preview: preview.into(),
                    progress: match string(item, "state") {
                        "withdrawing" => Some("Withdrawing…"),
                        "dispatching" | "promoting" => Some("Sending…"),
                        _ => None,
                    },
                }
            })
            .collect();
        Self {
            held: event["held"] == true,
            messages,
        }
    }
}

impl Workspace {
    pub(super) fn queue_track(&self, id: &str, queue: &Queue, cx: &Context<Self>) -> Option<Div> {
        if queue.messages.is_empty() {
            return None;
        }
        let agent = SharedString::new(id);
        let header = h_flex()
            .gap(space_px(6.))
            .px(space_px(6.))
            .h(px(24.))
            .flex_none()
            .text_size(text_px(12.))
            .text_color(rgb(ACCENT()))
            .child(icon("list-end", 14.))
            .child(format!("{} queued", queue.messages.len()))
            .when(queue.held, |d| {
                d.child(
                    div()
                        .truncate()
                        .text_color(rgb(SOFT()))
                        .child("Paused · Send now to resume"),
                )
            });
        let mut rows = v_flex()
            .id("queue-list")
            .w_full()
            .max_h(px(104.))
            .overflow_y_scroll();
        for message in &queue.messages {
            let preview = message.preview.clone();
            let row = h_flex()
                .id(message.id.clone())
                .w_full()
                .flex_none()
                .h(px(30.))
                .gap(space_px(4.))
                .pl(space_px(6.))
                .text_color(rgb(SOFT()))
                .child(
                    div()
                        .id("preview")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(FG()))
                        .child(preview.clone())
                        .tooltip(move |w, c| Tooltip::new(preview.clone()).build(w, c)),
                );
            if let Some(progress) = message.progress.or((!self.connected).then_some("Offline")) {
                rows = rows.child(row.child(div().pr(space_px(6.)).child(progress)));
                continue;
            }
            let action = |command: &'static str, hint: &'static str| {
                let id = agent.clone();
                let message_id = message.id.clone();
                h_flex()
                    .id(command)
                    .flex_none()
                    .justify_center()
                    .h(px(24.))
                    .rounded(radius_px(6.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(BORDER())).text_color(rgb(FG())))
                    .tooltip(move |w, c| Tooltip::new(hint).build(w, c))
                    .on_click(cx.listener(move |s, _, _, _| {
                        s.sender.send(json!({
                            "type": command,
                            "id": id.as_str(),
                            "messageId": message_id.as_str(),
                        }));
                    }))
            };
            rows = rows.child(
                row.child(
                    action(
                        "queue.promote",
                        "Send now, including earlier queued messages",
                    )
                    .px(space_px(7.))
                    .bg(rgb(SELECTED()))
                    .child("Send now"),
                )
                .child(
                    action("queue.withdraw", "Withdraw from queue")
                        .w(px(24.))
                        .child(icon("x", 14.)),
                ),
            );
        }
        Some(
            h_flex()
                .w_full()
                .flex_none()
                .justify_center()
                .px(space_px(16.))
                .pb(space_px(8.))
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(820.))
                        .p(space_px(6.))
                        .rounded(radius_px(12.))
                        .border_1()
                        .border_color(rgb(BORDER()))
                        .bg(rgb(PANEL()))
                        .text_size(text_px(13.))
                        .child(header)
                        .child(rows),
                ),
        )
    }
}
