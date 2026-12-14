use super::*;
use crate::composer::{Choice, Menu, ModelPicker, ModelSelection, PickerHost};
use gpui_component::{h_flex, input};

pub(crate) struct NewSlice {
    owner: WeakEntity<Plugins>,
    editor: Entity<InputState>,
    menus: ModelPicker,
    selection: ModelSelection,
    files: Entity<FileInput>,
    sending: bool,
    error: Option<String>,
}

impl Plugins {
    pub(super) fn open_slice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| {
            InputState::new(window, cx)
                .auto_grow(5, 12)
                .placeholder("Describe the change. Paste screenshots or files here.")
        });
        editor.update(cx, |state, cx| state.focus(window, cx));
        let owner = cx.weak_entity();
        self.slice_prompt = Some(cx.new(|cx| NewSlice {
            owner,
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
            error: None,
        }));
        cx.notify();
    }

    pub(super) fn finish_spawn(&mut self, event: &Value, cx: &mut Context<Self>) {
        let Some(prompt) = &self.slice_prompt else {
            return;
        };
        if prompt.entity_id().as_u64() != count(&event["token"]["spawn"]) {
            return;
        }
        if let Some(message) = event["error"].as_str() {
            prompt.update(cx, |s, cx| {
                s.sending = false;
                s.error = Some(message.into());
                cx.notify();
            });
        } else {
            self.slice_prompt = None;
            if let Some(id) = event["output"]["agent"].as_str() {
                cx.emit(PluginAction::OpenAgent(id.into()));
            }
        }
    }
}

impl PickerHost for NewSlice {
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

impl NewSlice {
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
        if self.sending || self.files.read(cx).staging() {
            return;
        }
        let message = self.editor.read(cx).value();
        if message.trim().is_empty() {
            self.error = Some("Describe the work or attach a file first.".into());
        } else if let Some(owner) = self.owner.upgrade() {
            let board = owner.read(cx);
            let mut action = json!({"op":"spawn", "model":"", "thinking":"", "files":[]});
            if !self.selection.is_routed() {
                self.selection.encode(&mut action);
            }
            self.files
                .read(cx)
                .encode(message.trim(), &mut action, "text");
            self.sending = true;
            self.error = None;
            board
                .sender
                .send(json!({"type":"plugin.rpc", "method":"board.act",
                "token":{"spawn":cx.entity_id().as_u64()}, "input":{"repo":board.repo,"action":action}}));
        }
        cx.notify();
    }
}

impl Render for NewSlice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let field = self.files.update(cx, |f, c| f.field(self.sending, c));
        let board = &owner.read(cx).board;
        let header = h_flex()
            .flex_1()
            .min_w_0()
            .gap_2()
            .child(style::icon("git-branch", 16.).text_color(rgb(GREEN())))
            .child(title("New slice").text_size(text_px(17.)))
            .child(hint(text(&board["name"]).to_owned()).truncate().flex_1());
        let mut panel = col()
            .flex_none()
            .gap_3()
            .p_4()
            .bg(rgb(style::PANEL()))
            .child(
                div()
                    .bg(rgb(style::BG()))
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(style::BUBBLE()))
                    .p_3()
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
        let width = (window.viewport_size().width / px(1.) - 64.).min(618.);
        panel = panel.child(self.model_buttons(h_flex().gap_1(), width, window, cx));
        if let Some(error) = &self.error {
            panel = panel.child(hint(error.clone()).text_color(rgb(RED())));
        }
        let busy = self.sending || self.files.read(cx).staging();
        panel = panel.child(
            h_flex()
                .border_t_1()
                .border_color(rgb(style::BORDER()))
                .pt_3()
                .child(hint("Enter to start   ·   Shift+Enter for a new line").flex_1())
                .child(
                    div()
                        .id("start-slice")
                        .rounded_md()
                        .bg(rgb(style::GREEN()))
                        .px_3()
                        .py_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(if self.sending {
                            "Starting…"
                        } else if busy {
                            "Pasting…"
                        } else {
                            "Start slice"
                        })
                        .when(!busy, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(rgb(0x298b60)))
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
