use super::*;
use crate::composer::{Choice, Menu, ModelPicker, ModelSelection, PickerHost};
use gpui_component::{h_flex, input};

// Floating slice prompts: starting a new slice, or sending a ready one back.
#[derive(PartialEq)]
pub(super) enum PromptKind {
    Spawn,
    Feedback(String),
}

pub(crate) struct SlicePrompt {
    owner: WeakEntity<Plugins>,
    kind: PromptKind,
    editor: Entity<InputState>,
    menus: ModelPicker,
    selection: ModelSelection,
    files: Entity<FileInput>,
    sending: bool,
    // Outcome of the last send is unknown: keep the draft, don't send it again.
    held: bool,
    error: Option<String>,
    // The request this prompt sent; it settles on the card even if dismissed.
    pub(super) token: Option<u64>,
}

impl Plugins {
    pub(super) fn open_slice_prompt(
        &mut self,
        kind: PromptKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Reopening the same prompt keeps its unsent draft.
        if let Some(prompt) = &self.slice_prompt
            && prompt.read(cx).kind == kind
        {
            let editor = prompt.read(cx).editor.clone();
            editor.update(cx, |state, cx| state.focus(window, cx));
            return;
        }
        self.clear_dialog();
        let placeholder = match kind {
            PromptKind::Spawn => "Describe the change. Paste screenshots or files here.",
            PromptKind::Feedback(_) => "What should change? Paste screenshots or files here.",
        };
        let editor = cx.new(|cx| {
            InputState::new(window, cx)
                .auto_grow(5, 12)
                .placeholder(placeholder)
        });
        editor.update(cx, |state, cx| state.focus(window, cx));
        let owner = cx.weak_entity();
        self.slice_prompt = Some(cx.new(|cx| SlicePrompt {
            owner,
            kind,
            files: FileInput::for_slice(&editor, cx),
            menus: ModelPicker::new(
                &editor,
                self.sender.clone(),
                self.models.clone(),
                window,
                cx,
            ),
            editor,
            selection: ModelSelection::routed(),
            sending: false,
            held: false,
            error: None,
            token: None,
        }));
        cx.notify();
    }
}

impl PickerHost for SlicePrompt {
    fn menus(&self) -> &ModelPicker {
        &self.menus
    }
    fn menus_mut(&mut self) -> &mut ModelPicker {
        &mut self.menus
    }
    fn busy(&self) -> bool {
        self.sending
    }
    fn draft(&self) -> bool {
        true
    }
    fn selection(&self) -> &ModelSelection {
        &self.selection
    }
    fn pick(&mut self, menu: Menu, choice: Choice) {
        self.selection.pick(menu, choice);
    }
}

impl SlicePrompt {
    // A failed or uncertain send: the draft stays. `held` blocks sending it
    // again until the board shows whether the first one arrived.
    pub(super) fn hold(&mut self, notice: String, held: bool, cx: &mut Context<Self>) {
        self.sending = false;
        self.held = held;
        self.error = Some(notice);
        cx.notify();
    }

    pub(crate) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.menus.is_open() {
            self.close_picker(window, cx);
        } else if !self.sending {
            let _ = self.owner.update(cx, |owner, cx| {
                owner.slice_prompt = None;
                cx.notify();
            });
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.sending || self.held || self.files.read(cx).staging() {
            return;
        }
        let message = self.editor.read(cx).value();
        if message.trim().is_empty() {
            self.error = Some("Describe the work or attach a file first.".into());
        } else if let Some(owner) = self.owner.upgrade() {
            let (mut action, field) = match &self.kind {
                PromptKind::Spawn => {
                    let mut action = json!({"op":"spawn", "model":"", "thinking":"", "files":[]});
                    if !self.selection.is_routed() {
                        self.selection.encode(&mut action);
                    }
                    (action, "text")
                }
                PromptKind::Feedback(id) => (json!({"op":"feedback", "id":id}), "note"),
            };
            self.files
                .read(cx)
                .encode(message.trim(), &mut action, field);
            let token = owner.update(cx, |board, cx| {
                let token = board.act(action);
                cx.notify();
                token
            });
            if token.is_some() {
                self.token = token;
                self.sending = true;
                self.error = None;
            } else {
                self.error = Some("This card is still waiting for its last request.".into());
            }
        }
        cx.notify();
    }
}

impl Render for SlicePrompt {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let field = self.files.update(cx, |f, c| f.field(self.sending, None, c));
        let board = &owner.read(cx).board;
        let (icon, heading, subject, action, sending_label) = match &self.kind {
            PromptKind::Spawn => (
                "git-branch",
                "New slice",
                text(&board["name"]).to_owned(),
                "Start slice",
                "Starting…",
            ),
            PromptKind::Feedback(id) => (
                "message-square",
                "Needs changes",
                id.clone(),
                "Send back",
                "Sending…",
            ),
        };
        let header = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(style::icon(icon, 16.).text_color(rgb(ACCENT())))
            .child(title(heading).text_size(text_px(17.)))
            .child(hint(subject).truncate().flex_1());
        let mut panel = col()
            .flex_none()
            .gap_3()
            .p_4()
            .bg(rgb(style::PANEL()))
            .child(
                div()
                    .bg(rgb(style::FIELD()))
                    .rounded(radius_px(12.))
                    .border_1()
                    .border_color(rgb(style::LINE()))
                    .p_3()
                    .on_action(
                        cx.listener(|s, _: &crate::composer::OpenModelPicker, w, c| {
                            c.stop_propagation();
                            s.toggle_model_picker(w, c);
                        }),
                    )
                    .capture_action(cx.listener(|s, _: &input::Enter, w, c| {
                        if s.editor
                            .update(c, |i, c| i.marked_text_range(w, c).is_none())
                        {
                            c.stop_propagation();
                            s.submit(c);
                        }
                    }))
                    .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, c| {
                        if e.keystroke.key == "enter" && e.keystroke.modifiers.shift && !s.sending {
                            c.stop_propagation();
                            s.editor.update(c, |i, c| i.replace("\n", w, c));
                        }
                    }))
                    .child(field),
            );
        if matches!(self.kind, PromptKind::Spawn) {
            let width = (window.viewport_size().width / px(1.) - 64.).min(618.);
            panel = panel.child(self.model_buttons(h_flex().gap_1(), width, window, cx));
        }
        if let Some(error) = &self.error {
            panel = panel.child(hint(error.clone()).text_color(rgb(RED())));
        }
        let busy = self.sending || self.held || self.files.read(cx).staging();
        panel = panel.child(
            h_flex()
                .border_t_1()
                .border_color(rgb(style::LINE()))
                .pt_3()
                .gap_3()
                .child(
                    hint(match self.kind {
                        PromptKind::Spawn => "Enter to start   ·   Shift+Enter for a new line",
                        PromptKind::Feedback(_) => "Enter to send   ·   Shift+Enter for a new line",
                    })
                    .flex_1(),
                )
                .child(
                    div()
                        .id("start-slice")
                        .rounded_full()
                        .bg(rgb(style::FG()))
                        .text_color(rgb(style::SIDE()))
                        .px(space_px(16.))
                        .py(space_px(6.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if self.sending {
                            sending_label
                        } else if self.held {
                            "Waiting for verify…"
                        } else if busy {
                            "Pasting…"
                        } else {
                            action
                        })
                        .when(!busy, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.opacity(0.86))
                                .on_click(cx.listener(|s, _, _, c| s.submit(c)))
                        }),
                ),
        );
        crate::pip::frame(
            "slice-prompt",
            window,
            px(650.),
            None,
            header,
            panel,
            cx,
            (!self.sending).then_some(Self::dismiss),
        )
    }
}
