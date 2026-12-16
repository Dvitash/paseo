use super::*;

// assets/slots.ttf maps U+10E000..U+10E7FF to blank 4.8em advances. Each pill
// occupies one scalar, so the editor handles wrap, cut, undo and Backspace.
const FIRST: u32 = 0x10e000;
const CAPACITY: usize = 2048;

struct Slot {
    file: Attachment,
    preview: Entity<Preview>,
    image: bool,
}

impl Slot {
    fn new(file: Attachment, slice: bool, cx: &mut App) -> Self {
        let path = file.path();
        let preview = Preview::draft(path, cx);
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let image = matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp")
            || (!slice
                && matches!(
                    ext.as_str(),
                    "bmp" | "heic" | "heif" | "avif" | "tif" | "tiff"
                ));
        Self {
            file,
            preview,
            image,
        }
    }
}

// exec keeps the PID and skips Drop. Only the private reload handoff can
// transfer ownership, and only for this process's own temporary basenames.
// A Windows update starts a new process, which adopts its predecessor's ID.
static PASTE_OWNER: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

pub(crate) fn paste_owner() -> u32 {
    *PASTE_OWNER.get_or_init(std::process::id)
}

#[cfg(windows)]
pub(crate) fn adopt_pastes(owner: u32) {
    let _ = PASTE_OWNER.set(owner);
}

pub(super) fn paste_prefix() -> String {
    format!("paste-{}-", paste_owner())
}

#[derive(serde::Serialize, Deserialize)]
pub(super) enum ReloadFile {
    File(PathBuf),
    Pasted(String),
}

impl ReloadFile {
    fn capture(file: &Attachment) -> Option<Self> {
        match file {
            Attachment::File(path) => Some(Self::File(path.clone())),
            Attachment::Pasted(path) => {
                let name = path.file_name()?.to_str()?;
                (path.parent()? == std::env::temp_dir() && name.starts_with(&paste_prefix()))
                    .then(|| Self::Pasted(name.to_owned()))
            }
        }
    }

    fn restore(self) -> Option<Attachment> {
        match self {
            Self::File(path) => Some(Attachment::File(path)),
            Self::Pasted(name) => {
                if !name.starts_with(&paste_prefix()) || name.contains(std::path::is_separator) {
                    return None;
                }
                TempPath::try_from_path(std::env::temp_dir().join(name))
                    .ok()
                    .map(Attachment::Pasted)
            }
        }
    }
}

// The undo stack doesn't survive exec. Drop its unused paste files now,
// renumbering markers without disturbing repeated references or the caret.
fn live_files(files: Vec<ReloadFile>, text: &mut String) -> Vec<Attachment> {
    if files.is_empty() {
        return Vec::new();
    }
    let mut markers = vec![None; files.len()];
    for ch in text.chars() {
        if let Some(marker) = markers.get_mut((ch as u32).wrapping_sub(FIRST) as usize) {
            *marker = Some(ch);
        }
    }
    let mut live = Vec::new();
    for (marker, file) in markers.iter_mut().zip(files) {
        let file = file.restore();
        if marker.is_some() {
            *marker = file.map(|file| {
                let index = live.len();
                live.push(file);
                char::from_u32(FIRST + index as u32).unwrap()
            });
        }
    }
    if live.len() < markers.len() {
        *text = text
            .chars()
            .filter_map(|ch| {
                let ix = (ch as u32).wrapping_sub(FIRST) as usize;
                markers.get(ix).copied().unwrap_or(Some(ch))
            })
            .collect();
    }
    live
}

#[derive(Default)]
struct Positions {
    order: Vec<usize>,
    occurrences: Vec<(usize, usize)>,
}

impl Positions {
    fn scan(text: &str, slots: usize) -> Self {
        let mut result = Self::default();
        let mut offset = 0;
        for ch in text.chars() {
            let ix = (ch as u32).wrapping_sub(FIRST) as usize;
            if ix < slots {
                let index = result
                    .order
                    .iter()
                    .position(|&n| n == ix)
                    .unwrap_or_else(|| {
                        result.order.push(ix);
                        result.order.len() - 1
                    });
                result.occurrences.push((offset, index));
            }
            offset += ch.len_utf16();
        }
        result
    }
}

pub(crate) struct FileInput {
    input: Entity<InputState>,
    // Retain deleted slots until send so undo can restore the original bytes.
    slots: Vec<Slot>,
    scroll: ScrollHandle,
    staging: usize,
    error: Option<String>,
    slice: bool,
}

impl FileInput {
    pub(crate) fn new<T: 'static>(input: &Entity<InputState>, cx: &mut Context<T>) -> Entity<Self> {
        let files = cx.new(|cx| {
            cx.subscribe(input, |this: &mut Self, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.error = None;
                    cx.notify();
                }
            })
            .detach();
            Self {
                input: input.clone(),
                slots: Vec::new(),
                scroll: ScrollHandle::default(),
                staging: 0,
                error: None,
                slice: false,
            }
        });
        cx.observe(&files, |_, _, cx| cx.notify()).detach();
        files
    }

    pub(crate) fn for_slice<T: 'static>(
        input: &Entity<InputState>,
        cx: &mut Context<T>,
    ) -> Entity<Self> {
        let editor = Self::new(input, cx);
        editor.update(cx, |e, _| e.slice = true);
        editor
    }
    pub(crate) fn staging(&self) -> bool {
        self.staging > 0
    }

    pub(super) fn reload_files(&self) -> Option<Vec<ReloadFile>> {
        self.slots
            .iter()
            .map(|s| ReloadFile::capture(&s.file))
            .collect()
    }

    pub(super) fn restore_reload(
        &mut self,
        files: Vec<ReloadFile>,
        text: &mut String,
        cx: &mut Context<Self>,
    ) {
        self.slots = live_files(files, text)
            .into_iter()
            .map(|file| Slot::new(file, self.slice, cx))
            .collect();
    }

    // Offsets point into the outgoing text, not the marked-up draft. JS indexes UTF-16.
    pub(crate) fn encode(&self, raw: &str, request: &mut Value, key: &str) {
        if self.slots.is_empty() {
            request[key] = json!(raw);
            return;
        }
        let positions = Positions::scan(raw, self.slots.len());
        let mut text = raw.to_owned();
        text.retain(|c| (c as u32).wrapping_sub(FIRST) as usize >= self.slots.len());
        request[key] = Value::String(text);
        if !positions.order.is_empty() {
            request["files"] = Value::Array(
                positions
                    .order
                    .iter()
                    .map(|&ix| json!(self.slots[ix].file.path()))
                    .collect(),
            );
            request["refs"] = json!(
                positions
                    .occurrences
                    .into_iter()
                    .enumerate()
                    .map(|(i, (offset, index))| (offset - 2 * i, index))
                    .collect::<Vec<_>>()
            );
        }
    }

    fn insert(
        &mut self,
        files: impl IntoIterator<Item = Attachment>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut markers = String::new();
        for file in files {
            let path = file.path();
            if path.to_str().is_none() {
                self.error = Some("Cannot attach a non-UTF-8 path.".into());
                return;
            }
            let ix = if let Some(ix) = self.slots.iter().position(|s| s.file.path() == path) {
                ix
            } else {
                if self.slots.len() == CAPACITY {
                    self.error = Some("Too many attachments in this draft.".into());
                    return;
                }
                self.slots.push(Slot::new(file, self.slice, cx));
                self.slots.len() - 1
            };
            markers.push(char::from_u32(FIRST + ix as u32).unwrap());
            markers.push(' ');
        }
        if !markers.is_empty() {
            self.input
                .update(cx, |input, cx| input.replace(markers, window, cx));
        }
    }

    pub(crate) fn attach(
        &mut self,
        paths: impl IntoIterator<Item = PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert(paths.into_iter().map(Attachment::File), window, cx);
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn paste(&mut self, _: &input::Paste, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.staging += 1;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = read_paste(cx).await;
            let _ = this.update_in(cx, |s, w, c| {
                s.staging -= 1;
                match result {
                    Ok(Some(Paste::Image(file))) => s.insert([file], w, c),
                    Ok(Some(Paste::Files(paths))) => s.attach(paths, w, c),
                    Ok(Some(Paste::Text(mut text))) => {
                        // Clipboard text from a different draft cannot reference local slots.
                        text.retain(|ch| (ch as u32).wrapping_sub(FIRST) >= CAPACITY as u32);
                        if !text.is_empty() {
                            s.input.update(c, |i, c| i.replace(text, w, c));
                        }
                    }
                    Ok(None) => s.error = Some("No supported clipboard data.".into()),
                    Err(err) => s.error = Some(format!("Could not paste: {err}")),
                }
                c.notify();
            });
        })
        .detach();
    }

    fn backspace(&mut self, _: &input::Backspace, w: &mut Window, cx: &mut Context<Self>) {
        if self.slots.is_empty() {
            return;
        }
        let removed = self.input.update(cx, |input, cx| {
            let Some(selection) = input.selected_text_range(true, w, cx) else {
                return false;
            };
            let end = selection.range.end;
            if !selection.range.is_empty() || end < 3 || input.marked_text_range(w, cx).is_some() {
                return false;
            }
            // A slot is two UTF-16 units, followed by its automatic space.
            let range = end - 3..end;
            let Some(pair) = input.text_for_range(range.clone(), &mut None, w, cx) else {
                return false;
            };
            let mut chars = pair.chars();
            if let (Some(marker), Some(' '), None) = (chars.next(), chars.next(), chars.next())
                && ((marker as u32).wrapping_sub(FIRST) as usize) < self.slots.len()
            {
                input.replace_text_in_range(Some(range), "", w, cx);
                return true;
            }
            false
        });
        if removed {
            cx.stop_propagation();
        }
    }

    fn remove(&self, slot: usize, w: &mut Window, cx: &mut Context<Self>) {
        let marker = char::from_u32(FIRST + slot as u32).unwrap();
        self.input.update(cx, |i, c| {
            let text = i.value();
            let mut offset = 0;
            let mut positions = Vec::new();
            let mut chars = text.chars().peekable();
            while let Some(ch) = chars.next() {
                let start = offset;
                offset += ch.len_utf16();
                if ch == marker {
                    positions.push(start..offset + usize::from(chars.peek() == Some(&' ')));
                }
            }
            for range in positions.into_iter().rev() {
                i.replace_text_in_range(Some(range), "", w, c);
            }
            i.focus(w, c);
        });
    }

    // `overlay` is painted inside the input's own box, so range bounds match
    // the text even when an attachment strip sits above it.
    pub(crate) fn field(
        &self,
        disabled: bool,
        overlay: Option<gpui::AnyElement>,
        cx: &mut Context<Self>,
    ) -> Div {
        let positions = if self.slots.is_empty() {
            Positions::default()
        } else {
            Positions::scan(&self.input.read(cx).value(), self.slots.len())
        };
        let mut body = div().w_full().flex().flex_col().min_w_0().gap_1();
        if let Some(message) = &self.error {
            body = body.child(
                div()
                    .text_size(text_px(13.))
                    .text_color(rgb(0xff9299))
                    .child(message.clone()),
            );
        }
        let mut labels = Vec::new();
        if !positions.order.is_empty() || self.staging() {
            let mut strip = div()
                .id("attachment-row")
                .flex()
                .items_center()
                .gap(space_px(8.))
                .track_scroll(&self.scroll)
                .overflow_x_scroll()
                .w_full();
            let mut images = 0;
            for (index, &ix) in positions.order.iter().enumerate() {
                let slot = &self.slots[ix];
                let label = if slot.image {
                    images += 1;
                    format!("Image {images}")
                } else {
                    format!("File {}", index + 1 - images)
                };
                strip = strip.child(
                    div()
                        .relative()
                        .flex_none()
                        .pt(space_px(6.))
                        .pl(space_px(6.))
                        .child(slot.preview.clone())
                        .child(
                            div()
                                .absolute()
                                .bottom_0()
                                .right_0()
                                .bg(rgb(SIDE()))
                                .rounded_md()
                                .px_1()
                                .text_size(text_px(11.))
                                .child(label.clone()),
                        )
                        .when(!disabled, |d| {
                            d.child(remove_button(ix + 1).absolute().top_0().left_0().on_click(
                                cx.listener(move |s, _, w, c| {
                                    c.stop_propagation();
                                    s.remove(ix, w, c)
                                }),
                            ))
                        }),
                );
                labels.push(label);
            }
            body = body.child(
                div()
                    .id("attachments")
                    .relative()
                    .w_full()
                    .pb(space_px(5.))
                    .child(strip.when(self.staging(), |el| el.child("Preparing files…")))
                    .horizontal_scrollbar(&self.scroll),
            );
        }
        let entries = positions
            .occurrences
            .into_iter()
            .map(|(offset, index)| {
                (
                    offset,
                    self.slots[positions.order[index]].preview.clone(),
                    labels[index].clone(),
                )
            })
            .collect::<Vec<_>>();
        let editor = div()
            .relative()
            .w_full()
            .text_size(text_px(TEXT_SIZE))
            .line_height(text_px(22.))
            .when(cfg!(windows) && !entries.is_empty(), |d| slot_font(d, cx))
            .when(!disabled, |d| {
                d.capture_action(cx.listener(Self::paste))
                    .capture_action(cx.listener(Self::backspace))
                    .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, c| {
                        if e.keystroke.key == "insert" && e.keystroke.modifiers.shift {
                            s.paste(&input::Paste, w, c);
                        }
                    }))
            })
            .child(
                Input::new(&self.input)
                    .disabled(disabled)
                    .appearance(false)
                    .p_0()
                    .text_size(text_px(TEXT_SIZE))
                    .line_height(text_px(22.))
                    .text_color(rgb(FG())),
            )
            .when(!entries.is_empty(), |d| {
                d.child(pills::layer(self.input.clone(), entries))
            })
            .children(overlay);
        body.when(!disabled, |d| {
            d.on_drop(cx.listener(|s, files: &ExternalPaths, w, c| {
                c.stop_propagation();
                s.attach(files.paths().iter().cloned(), w, c)
            }))
        })
        .child(editor)
    }
}

// DirectWrite's fallback only consults system fonts, so the embedded slot
// glyphs (assets/slots.ttf) render as narrow tofu unless that font leads.
// It has no letters; text falls back to the interface font.
fn slot_font(editor: Div, cx: &mut Context<FileInput>) -> Div {
    use gpui_component::ActiveTheme;
    let family = cx.theme().font_family.to_string();
    let family = if family.starts_with('.') {
        "Segoe UI".to_owned()
    } else {
        family
    };
    let mut editor = editor.font_family("Paseo Slots");
    editor
        .text_style()
        .get_or_insert_with(Default::default)
        .font_fallbacks = Some(gpui::FontFallbacks::from_fonts(vec![family]));
    editor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_keeps_repeated_chips_and_only_owns_the_clipboard_files() {
        let ordinary = tempfile::NamedTempFile::new().unwrap();
        let removed = Attachment::image(ImageFormat::Png, &b"removed"[..]).unwrap();
        let pasted = Attachment::image(ImageFormat::Png, &b"kept"[..]).unwrap();
        let files = [
            removed,
            Attachment::File(ordinary.path().to_owned()),
            pasted,
        ];
        let state = files
            .iter()
            .map(|file| ReloadFile::capture(file).unwrap())
            .collect::<Vec<_>>();
        let removed = files[0].path().to_owned();
        let kept = files[2].path().to_owned();
        // As with a successful exec, leave unlinking to the next owner.
        for file in files {
            if let Attachment::Pasted(temp) = file {
                temp.keep().unwrap();
            }
        }
        let mut text = "𝄞 \u{10e002} then \u{10e001} \u{10e002}".to_owned();
        let restored = live_files(serde_json::from_value(json!(state)).unwrap(), &mut text);
        assert!(!removed.exists());
        assert_eq!(text, "𝄞 \u{10e001} then \u{10e000} \u{10e001}");
        assert_eq!(restored[0].path(), ordinary.path());
        assert_eq!(std::fs::read(restored[1].path()).unwrap(), b"kept");
        drop(restored);
        assert!(ordinary.path().exists());
        assert!(!kept.exists());
    }

    #[test]
    fn reload_cannot_adopt_an_arbitrary_path_for_deletion() {
        let name = format!("{}x/../other", paste_prefix());
        assert!(ReloadFile::Pasted(name).restore().is_none());
        assert!(ReloadFile::Pasted("other.png".into()).restore().is_none());
    }

    #[test]
    fn references_follow_text_order_after_deletion_and_repeated_paste() {
        let text = "𝄞: \u{10e002} and \u{10e000}\u{10e002}";
        let positions = Positions::scan(text, 3);
        assert_eq!(positions.order, [2, 0]);
        assert_eq!(positions.occurrences, [(4, 0), (11, 1), (13, 0)]);
    }
}
