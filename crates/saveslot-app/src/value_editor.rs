//! The value editor (Phase 12g, ADR-041): one dialog for editing a cell, whose body depends on the
//! column's type (`saveslot_core::value_edit::editor_kind`):
//!
//! * text: wrapping toggle and line count;
//! * JSON: format, validate and the path at the caret; XML: format and a well-formedness check;
//! * binary: hex dump, image preview (PNG, JPEG, GIF, WebP), save to and load from a file;
//! * one-dimensional arrays: a list of elements to edit, add, remove, reorder or set NULL;
//! * date and timestamp: a calendar beside the text; enums: a dropdown of the labels; booleans:
//!   true, false or NULL;
//! * DuckDB lists, structs and maps: their text, which DuckDB is asked to read before it is saved.
//!
//! Every editor produces cell text (or NULL) handed to the owner's save callback, which puts it in
//! the change set; the server validates it through its cast when the change is applied.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, IndexPath, Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Image, ImageFormat, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, Task, Window,
    div, img, px,
};
use saveslot_core::value_edit::{
    EditorKind, ImageKind, XmlError, array_elements, array_literal, bit_decimal, bytes_of,
    bytes_text, image_kind, json_path_at, set_members, set_text, with_date, xml_check, xml_pretty,
};
use saveslot_core::{CellInput, CoreError, format_bytes, hex_dump, json_pretty};
use saveslot_pg::SessionHandle;

use crate::i18n::t;
use crate::ui;

pub type SaveFn = Rc<dyn Fn(CellInput, &mut Window, &mut App)>;

/// A query to run with the typed text before it is saved; its error is the reason to refuse it.
pub struct ValueCheck {
    pub session: SessionHandle,
    pub sql: String,
}

/// Bytes the hex view shows; the rest of a large value is summarised.
const HEX_LIMIT: usize = 64 * 1024;

struct ArrayRow {
    input: Entity<InputState>,
    null: bool,
}

pub struct ValueEditor {
    column: String,
    type_name: String,
    kind: EditorKind,
    original: Option<String>,
    on_save: SaveFn,
    check: Option<ValueCheck>,
    /// The check under way. Closing the dialog drops the editor and, with it, the save.
    checking: Option<Task<()>>,
    /// The text of text-like kinds (text, JSON, XML, dates).
    text: Entity<EditorState>,
    wrap: bool,
    /// Lines and characters of `text`, counted when it changes.
    stats: (usize, usize),
    /// The JSON path at the caret, cached by `(caret, text length)`.
    path: Option<(usize, usize, String)>,
    message: Option<(SharedString, bool)>,
    /// Binary: the value's bytes (`None` = NULL), the hex view and the image preview.
    bytes: Option<Vec<u8>>,
    hex: Option<Entity<EditorState>>,
    image: Option<Arc<Image>>,
    items: Vec<ArrayRow>,
    /// Enum and boolean choice; `None` is NULL.
    choice: Option<String>,
    /// `SET`: the labels currently ticked.
    picked: Vec<String>,
    labels: Option<Entity<SelectState<Vec<SharedString>>>>,
    date: Option<Entity<DatePickerState>>,
    _subs: Vec<Subscription>,
}

impl ValueEditor {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        column: String,
        type_name: String,
        kind: EditorKind,
        value: Option<String>,
        on_save: SaveFn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown = match &kind {
            EditorKind::Binary | EditorKind::Array(_) => String::new(),
            _ => value.clone().unwrap_or_default(),
        };
        let lang = match kind {
            EditorKind::Json => Some("json"),
            _ => None,
        };
        let wrap = !matches!(kind, EditorKind::Json | EditorKind::Xml);
        let text = cx.new(|cx| {
            let mut s = EditorState::new(window, cx).soft_wrap(wrap);
            if let Some(l) = lang {
                s = s.language(l);
            }
            s.set_value(shown, window, cx);
            s
        });
        let mut this = Self {
            column,
            type_name,
            kind: kind.clone(),
            original: value.clone(),
            on_save,
            check: None,
            checking: None,
            text,
            wrap,
            stats: (0, 0),
            path: None,
            message: None,
            bytes: None,
            hex: None,
            image: None,
            items: Vec::new(),
            choice: value.clone(),
            picked: Vec::new(),
            labels: None,
            date: None,
            _subs: Vec::new(),
        };
        this.count(cx);
        let sub = cx.subscribe(&this.text, |this, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                this.count(cx);
            }
        });
        this._subs.push(sub);
        match kind {
            EditorKind::Binary => {
                let bytes = value.as_deref().and_then(bytes_of);
                this.set_bytes(bytes, window, cx);
            }
            EditorKind::Array(element) => {
                let items = value
                    .as_deref()
                    .and_then(|v| array_elements(element, v))
                    .unwrap_or_default();
                for item in items {
                    this.push_item(item, window, cx);
                }
            }
            EditorKind::Set(_) => {
                this.picked = value.as_deref().map(set_members).unwrap_or_default();
            }
            EditorKind::Enum(labels) => {
                let items: Vec<SharedString> = labels.iter().cloned().map(Into::into).collect();
                let ix = value
                    .as_deref()
                    .and_then(|v| labels.iter().position(|l| l == v))
                    .map(IndexPath::new);
                this.labels = Some(cx.new(|cx| SelectState::new(items, ix, window, cx)));
            }
            EditorKind::Date { with_time } => {
                let picker = cx.new(|cx| DatePickerState::new(window, cx));
                let text = this.text.clone();
                this._subs.push(cx.subscribe_in(
                    &picker,
                    window,
                    move |_, _, ev: &DatePickerEvent, window, cx| {
                        let DatePickerEvent::Change(dt) = ev;
                        if let Some(d) = dt.start() {
                            let date = d.date().to_string();
                            text.update(cx, |t, cx| {
                                let now = t.value().to_string();
                                t.set_value(with_date(&now, &date, with_time), window, cx);
                            });
                        }
                    },
                ));
                this.date = Some(picker);
            }
            _ => {}
        }
        this
    }

    /// Refuse to save a value that `check` rejects.
    pub fn checked_by(mut self, check: Option<ValueCheck>) -> Self {
        self.check = check;
        self
    }

    fn count(&mut self, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value();
        self.stats = (text.matches('\n').count() + 1, text.chars().count());
        cx.notify();
    }

    fn set_bytes(&mut self, bytes: Option<Vec<u8>>, window: &mut Window, cx: &mut Context<Self>) {
        self.image = bytes
            .as_deref()
            .and_then(image_kind)
            .zip(bytes.clone())
            .map(|(kind, b)| {
                let format = match kind {
                    ImageKind::Png => ImageFormat::Png,
                    ImageKind::Jpeg => ImageFormat::Jpeg,
                    ImageKind::Gif => ImageFormat::Gif,
                    ImageKind::Webp => ImageFormat::Webp,
                };
                Arc::new(Image::from_bytes(format, b))
            });
        let dump = bytes.as_deref().map(|b| {
            let shown = &b[..b.len().min(HEX_LIMIT)];
            let mut d = hex_dump(&bytes_text(shown));
            if b.len() > HEX_LIMIT {
                d.push_str(&format!("\n… {} more", format_bytes(b.len() - HEX_LIMIT)));
            }
            d
        });
        self.hex = dump.map(|d| {
            cx.new(|cx| {
                let mut s = EditorState::new(window, cx);
                s.set_value(d, window, cx);
                s
            })
        });
        self.bytes = bytes;
        cx.notify();
    }

    fn push_item(&mut self, value: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let null = value.is_none();
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx).placeholder("NULL");
            s.set_value(value.unwrap_or_default(), window, cx);
            s
        });
        self.items.push(ArrayRow { input, null });
        cx.notify();
    }

    fn move_item(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from < self.items.len() && to < self.items.len() {
            self.items.swap(from, to);
            cx.notify();
        }
    }

    /// What Save would write.
    fn result(&self, cx: &App) -> CellInput {
        match &self.kind {
            EditorKind::Binary => self
                .bytes
                .as_deref()
                .map_or(CellInput::Null, |b| CellInput::Value(bytes_text(b))),
            EditorKind::Array(_) => {
                let items: Vec<Option<String>> = self
                    .items
                    .iter()
                    .map(|r| (!r.null).then(|| r.input.read(cx).value().to_string()))
                    .collect();
                CellInput::Value(array_literal(&items))
            }
            EditorKind::Enum(labels) => self
                .labels
                .as_ref()
                .and_then(|l| l.read(cx).selected_value().cloned())
                .map(|v| v.to_string())
                .filter(|v| labels.contains(v))
                .map_or(CellInput::Null, CellInput::Value),
            EditorKind::Set(labels) => CellInput::Value(set_text(labels, &self.picked)),
            EditorKind::Bool => self
                .choice
                .clone()
                .map_or(CellInput::Null, CellInput::Value),
            EditorKind::Bit { width } => {
                let text = self.text.read(cx).value().to_string();
                CellInput::Value(bit_decimal(&text, *width).unwrap_or(text))
            }
            _ => CellInput::Value(self.text.read(cx).value().to_string()),
        }
    }

    fn save(&mut self, input: CellInput, window: &mut Window, cx: &mut Context<Self>) {
        (self.on_save)(input, window, cx);
        window.close_dialog(cx);
    }

    /// The Save button: what the editor holds, once it is known to be a value of the column.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let EditorKind::Bit { width } = self.kind {
            let text = self.text.read(cx).value().to_string();
            if bit_decimal(&text, width).is_none() {
                self.say(t!("value-bit-invalid", bits = width.to_string()), true, cx);
                return;
            }
        }
        let input = self.result(cx);
        let (Some(check), CellInput::Value(value)) = (&self.check, &input) else {
            return self.save(input, window, cx);
        };
        let (session, sql, value) = (check.session.clone(), check.sql.clone(), value.clone());
        self.message = None;
        self.checking = Some(cx.spawn_in(window, async move |this, cx| {
            let checked = session.query_params(&sql, vec![value]).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.checking = None;
                match checked {
                    Err(CoreError::Db(e)) => this.say(e.message, true, cx),
                    Err(e) => this.say(e.to_string(), true, cx),
                    // Typed on since Save was pressed: that text has not been checked.
                    Ok(_) if this.result(cx) != input => cx.notify(),
                    Ok(_) => this.save(input, window, cx),
                }
            });
        }));
        cx.notify();
    }

    fn say(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        self.message = Some((text.into(), error));
        cx.notify();
    }

    fn format(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value().to_string();
        let formatted = match self.kind {
            EditorKind::Json => json_pretty(&text).ok_or_else(|| t!("value-json-invalid")),
            EditorKind::Xml => xml_pretty(&text).map_err(|e| xml_message(&e)),
            _ => return,
        };
        match formatted {
            Ok(f) => {
                self.text.update(cx, |t, cx| t.set_value(f, window, cx));
                self.message = None;
                cx.notify();
            }
            Err(m) => self.say(m, true, cx),
        }
    }

    fn validate(&mut self, cx: &mut Context<Self>) {
        let text = self.text.read(cx).value().to_string();
        let result = match self.kind {
            EditorKind::Json => json_pretty(&text)
                .map(|_| ())
                .ok_or_else(|| t!("value-json-invalid")),
            EditorKind::Xml => xml_check(&text).map_err(|e| xml_message(&e)),
            _ => return,
        };
        match result {
            Ok(()) => self.say(t!("value-valid"), false, cx),
            Err(m) => self.say(m, true, cx),
        }
    }

    fn load_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = cx
                .background_spawn(async move { std::fs::read(&path) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match read {
                Ok(bytes) => {
                    let n = bytes.len();
                    this.set_bytes(Some(bytes), window, cx);
                    this.say(t!("value-loaded", size = format_bytes(n)), false, cx);
                }
                Err(e) => this.say(t!("value-file-error", message = e.to_string()), true, cx),
            });
        })
        .detach();
    }

    fn save_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bytes) = self.bytes.clone() else {
            return;
        };
        let ext = image_kind(&bytes).map_or("bin", ImageKind::extension);
        let name = format!("{}.{ext}", self.column);
        let dir = dirs_home();
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let write = cx
                .background_spawn(async move { std::fs::write(&path, &bytes) })
                .await;
            let _ = this.update(cx, |this, cx| match write {
                Ok(()) => this.say(t!("value-saved-file"), false, cx),
                Err(e) => this.say(t!("value-file-error", message = e.to_string()), true, cx),
            });
        })
        .detach();
    }

    // ---- test accessors ---------------------------------------------------------------------------

    #[cfg(test)]
    pub fn kind_for_test(&self) -> EditorKind {
        self.kind.clone()
    }

    #[cfg(test)]
    pub fn toggle_member_for_test(&mut self, label: &str, cx: &mut Context<Self>) {
        self.toggle_member(label, cx);
    }

    #[cfg(test)]
    pub fn result_for_test(&self, cx: &App) -> CellInput {
        self.result(cx)
    }

    #[cfg(test)]
    pub fn save_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit(window, cx);
    }

    #[cfg(test)]
    pub fn set_text_for_test(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.text
            .update(cx, |t, cx| t.set_value(text.to_owned(), window, cx));
    }

    #[cfg(test)]
    pub fn format_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.format(window, cx);
    }

    #[cfg(test)]
    pub fn message_for_test(&self) -> Option<String> {
        self.message.as_ref().map(|(m, _)| m.to_string())
    }

    #[cfg(test)]
    pub fn is_checking_for_test(&self) -> bool {
        self.checking.is_some()
    }

    #[cfg(test)]
    pub fn has_image_for_test(&self) -> bool {
        self.image.is_some()
    }

    #[cfg(test)]
    pub fn load_bytes_for_test(
        &mut self,
        bytes: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_bytes(Some(bytes), window, cx);
    }

    /// Array editing as the buttons do it: add a value, toggle NULL, move, remove.
    #[cfg(test)]
    pub fn push_item_for_test(
        &mut self,
        value: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push_item(value.map(str::to_owned), window, cx);
    }

    #[cfg(test)]
    pub fn move_item_for_test(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        self.move_item(from, to, cx);
    }

    #[cfg(test)]
    pub fn remove_item_for_test(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.items.remove(ix);
        cx.notify();
    }

    #[cfg(test)]
    pub fn choose_for_test(
        &mut self,
        choice: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (&self.kind, &self.labels) {
            (EditorKind::Enum(labels), Some(select)) => {
                let ix = choice.and_then(|c| labels.iter().position(|l| l == c));
                select.update(cx, |s, cx| {
                    s.set_selected_index(ix.map(IndexPath::new), window, cx)
                });
            }
            _ => self.choice = choice.map(str::to_owned),
        }
    }

    // ---- rendering ---------------------------------------------------------------------------------

    /// The JSON path at the caret, recomputed only when the caret or the text length moved.
    fn json_path(&mut self, cx: &App) -> String {
        let state = self.text.read(cx);
        let (caret, len) = (state.cursor(), state.text().len());
        match &self.path {
            Some((c, l, p)) if *c == caret && *l == len => p.clone(),
            _ => {
                let p = json_path_at(&state.value(), caret);
                self.path = Some((caret, len, p.clone()));
                p
            }
        }
    }

    fn text_tools(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let mut row = h_flex().gap(ui::space::SM).text_size(ui::text::SM);
        match self.kind {
            EditorKind::Json | EditorKind::Xml => {
                row = row
                    .child(
                        Button::new("value-format")
                            .small()
                            .label(t!("value-format"))
                            .on_click(cx.listener(|this, _, w, cx| this.format(w, cx))),
                    )
                    .child(
                        Button::new("value-validate")
                            .small()
                            .label(t!("value-validate"))
                            .on_click(cx.listener(|this, _, _, cx| this.validate(cx))),
                    );
            }
            _ => {}
        }
        let wrap = self.wrap;
        row = row.child(
            Button::new("value-wrap")
                .small()
                .ghost()
                .label(t!("value-wrap"))
                .selected(wrap)
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.wrap = !wrap;
                    let on = this.wrap;
                    this.text.update(cx, |t, cx| t.set_soft_wrap(on, w, cx));
                    cx.notify();
                })),
        );
        let (lines, chars) = self.stats;
        row = row
            .child(div().flex_1())
            .child(div().text_color(muted).child(t!(
                "value-lines",
                lines = lines.to_string(),
                chars = chars.to_string()
            )));
        if self.kind == EditorKind::Json {
            let path = self.json_path(cx);
            row = row.child(div().text_color(muted).child(path));
        }
        row.into_any_element()
    }

    fn binary_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let size = self
            .bytes
            .as_ref()
            .map_or("NULL".to_owned(), |b| format_bytes(b.len()));
        let mut col = v_flex().gap(ui::space::SM).child(
            h_flex()
                .gap(ui::space::SM)
                .child(div().text_color(muted).child(size))
                .child(div().flex_1())
                .child(
                    Button::new("value-load")
                        .small()
                        .icon(IconName::FolderOpen)
                        .label(t!("value-load-file"))
                        .on_click(cx.listener(|this, _, w, cx| this.load_file(w, cx))),
                )
                .child(
                    Button::new("value-save-file")
                        .small()
                        .icon(IconName::Download)
                        .label(t!("value-save-file"))
                        .disabled(self.bytes.is_none())
                        .on_click(cx.listener(|this, _, w, cx| this.save_file(w, cx))),
                ),
        );
        if let Some(image) = &self.image {
            col = col.child(
                div().h(px(200.)).child(
                    img(image.clone())
                        .max_h(px(200.))
                        .max_w_full()
                        .object_fit(ObjectFit::Contain),
                ),
            );
        }
        if let Some(hex) = &self.hex {
            col = col.child(Editor::new(hex).readonly(true).h(px(220.)));
        }
        col.into_any_element()
    }

    fn array_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let n = self.items.len();
        let mut list = v_flex()
            .id("value-array")
            .gap(ui::space::XS)
            .max_h(px(320.))
            .overflow_y_scroll();
        for (i, row) in self.items.iter().enumerate() {
            let null = row.null;
            list = list.child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(
                        div()
                            .w(px(32.))
                            .text_size(ui::text::SM)
                            .child(format!("{}", i + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&row.input).small().disabled(null)),
                    )
                    .child(
                        Button::new(("value-item-null", i))
                            .xsmall()
                            .ghost()
                            .label("NULL")
                            .selected(null)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(r) = this.items.get_mut(i) {
                                    r.null = !r.null;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(("value-item-up", i))
                            .xsmall()
                            .ghost()
                            .icon(IconName::ChevronUp)
                            .disabled(i == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.move_item(i, i.saturating_sub(1), cx)
                            })),
                    )
                    .child(
                        Button::new(("value-item-down", i))
                            .xsmall()
                            .ghost()
                            .icon(IconName::ChevronDown)
                            .disabled(i + 1 >= n)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.move_item(i, i + 1, cx)),
                            ),
                    )
                    .child(
                        Button::new(("value-item-remove", i))
                            .xsmall()
                            .icon(IconName::Close)
                            .with_variant(crate::ui::destructive(cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.items.len() {
                                    this.items.remove(i);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        v_flex()
            .gap(ui::space::SM)
            .child(list)
            .child(
                Button::new("value-item-add")
                    .small()
                    .icon(IconName::Plus)
                    .label(t!("value-add-element"))
                    .on_click(
                        cx.listener(|this, _, w, cx| this.push_item(Some(String::new()), w, cx)),
                    ),
            )
            .into_any_element()
    }

    fn toggle_member(&mut self, label: &str, cx: &mut Context<Self>) {
        match self.picked.iter().position(|p| p == label) {
            Some(at) => {
                self.picked.remove(at);
            }
            None => self.picked.push(label.to_owned()),
        }
        cx.notify();
    }

    fn set_body(&self, labels: Vec<String>, cx: &mut Context<Self>) -> AnyElement {
        let mut list = h_flex().gap(ui::space::SM).flex_wrap();
        for (i, label) in labels.into_iter().enumerate() {
            let on = self.picked.contains(&label);
            let shown = if label.is_empty() {
                t!("value-empty-label")
            } else {
                label.clone()
            };
            list = list.child(
                Button::new(("value-set-member", i))
                    .small()
                    .outline()
                    .label(shown)
                    .selected(on)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_member(&label, cx))),
            );
        }
        list.into_any_element()
    }

    fn bool_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut row = h_flex().gap(ui::space::SM);
        for (label, value) in [("true", Some("t")), ("false", Some("f")), ("NULL", None)] {
            let selected = match (&self.choice, value) {
                (Some(c), Some(v)) => {
                    matches!(
                        (c.as_str(), v),
                        ("t" | "true" | "1", "t") | ("f" | "false" | "0", "f")
                    )
                }
                (None, None) => true,
                _ => false,
            };
            row = row.child(
                Button::new(label)
                    .small()
                    .outline()
                    .label(label)
                    .selected(selected)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choice = value.map(str::to_owned);
                        cx.notify();
                    })),
            );
        }
        row.into_any_element()
    }
}

/// The user's home folder, where "Save to file" starts.
fn dirs_home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

fn xml_message(e: &XmlError) -> String {
    t!(
        "value-xml-invalid",
        line = e.line.to_string(),
        column = e.column.to_string(),
        message = e.message.clone()
    )
}

impl Render for ValueEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let body = match &self.kind {
            EditorKind::Binary => self.binary_body(cx),
            EditorKind::Array(_) => self.array_body(cx),
            EditorKind::Bool => self.bool_body(cx),
            EditorKind::Set(labels) => self.set_body(labels.clone(), cx),
            EditorKind::Enum(_) => match &self.labels {
                Some(l) => Select::new(l).into_any_element(),
                None => div().into_any_element(),
            },
            EditorKind::Date { .. } => v_flex()
                .gap(ui::space::SM)
                .children(self.date.as_ref().map(|d| DatePicker::new(d).small()))
                .child(Editor::new(&self.text).h(px(80.)))
                .into_any_element(),
            _ => {
                let tools = self.text_tools(cx);
                v_flex()
                    .gap(ui::space::SM)
                    .child(tools)
                    .child(Editor::new(&self.text).h(px(360.)))
                    .into_any_element()
            }
        };
        let original_null = self.original.is_none();
        v_flex()
            .gap(ui::space::SM)
            .w_full()
            .child(
                h_flex()
                    .gap(ui::space::SM)
                    .child(Label::new(self.column.clone()))
                    .child(Label::new(self.type_name.clone()).text_color(muted))
                    .children(
                        original_null.then(|| Label::new(t!("value-was-null")).text_color(muted)),
                    ),
            )
            .child(body)
            .child(
                h_flex()
                    .gap(ui::space::SM)
                    .children(self.message.clone().map(|(m, error)| {
                        div()
                            .flex_1()
                            .text_size(ui::text::SM)
                            .text_color(if error { danger } else { muted })
                            .child(m)
                    }))
                    .child(div().flex_1())
                    .child(
                        Button::new("value-set-null")
                            .small()
                            .ghost()
                            .label(t!("value-set-null"))
                            .on_click(
                                cx.listener(|this, _, w, cx| this.save(CellInput::Null, w, cx)),
                            ),
                    )
                    .child(
                        Button::new("value-cancel")
                            .small()
                            .ghost()
                            .label(t!("value-cancel"))
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    )
                    .child(
                        Button::new("value-save")
                            .small()
                            .primary()
                            .label(t!("value-save"))
                            .on_click(cx.listener(|this, _, w, cx| this.submit(w, cx))),
                    ),
            )
    }
}
