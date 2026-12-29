//! The template editor tab (Phase 13d): edit a user extractor with a live preview over a sample of
//! the result it was opened from. Errors name the template line, and "Go to line" puts the cursor
//! there. Templates are saved as `*.jinja` files in the config folder's `extractors/`.

use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Editor, EditorState, Input, InputEvent, InputState, RopeExt as _,
};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, div, px,
};
use saveslot_core::{Cell, ColumnMeta, EngineKind};
use saveslot_transfer::template::{Template, TemplateError, TemplateSource};

use crate::extractors::{Extractors, render};
use crate::source_tab::line_start;
use crate::state::AppState;

/// Rows of the sample shown in the preview, and the most the preview shows.
pub const SAMPLE_ROWS: usize = 50;
const PREVIEW_LIMIT: usize = 256 * 1024;

const NEW_TEMPLATE: &str = "{#- A new extractor: header() and footer() are optional. -#}
{%- set extension = \"txt\" -%}
{%- macro header() -%}
{% for c in columns %}{{ c.name }}{% if not loop.last %}, {% endif %}{% endfor %}
{% endmacro -%}
{%- macro row(row) -%}
{% for v in row %}{{ v | quote_literal }}{% if not loop.last %}, {% endif %}{% endfor %}
{% endmacro -%}
";

/// The rows a preview runs on.
#[derive(Clone)]
pub struct Sample {
    /// What it came from ("public.orders", "result 1", "sample data").
    pub label: String,
    pub kind: &'static str,
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<Cell>>,
    pub engine: EngineKind,
}

impl Sample {
    pub fn builtin() -> Self {
        let (columns, rows, engine) = crate::extractors::sample();
        Self {
            label: "sample data".into(),
            kind: "query",
            columns,
            rows,
            engine,
        }
    }
}

pub struct TemplateTab {
    sample: Sample,
    name: Entity<InputState>,
    editor: Entity<EditorState>,
    preview: Entity<EditorState>,
    /// The template the editor was loaded from (to tell "save" from "save as").
    loaded: Option<String>,
    error: Option<TemplateError>,
    /// A save or delete problem, or a confirmation.
    status: Option<(bool, String)>,
    _subs: Vec<Subscription>,
}

impl TemplateTab {
    pub fn new(sample: Sample, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx).line_number(true));
        let preview = cx.new(|cx| EditorState::new(window, cx).line_number(true));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Template name"));
        let subs =
            vec![
                cx.subscribe_in(&editor, window, |this, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) {
                        this.refresh_preview(window, cx);
                    }
                }),
            ];
        let mut tab = Self {
            sample,
            name,
            editor,
            preview,
            loaded: None,
            error: None,
            status: None,
            _subs: subs,
        };
        let first = Extractors::reload(cx).list.first().map(|e| e.name.clone());
        match first {
            Some(n) => tab.load(&n, window, cx),
            None => tab.new_template(window, cx),
        }
        tab
    }

    /// Show template `name` in the editor.
    pub fn load(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = Extractors::reload(cx)
            .list
            .iter()
            .find(|e| e.name == name)
            .cloned()
        else {
            return;
        };
        self.loaded = Some(e.name.clone());
        self.status = None;
        let (n, s) = (e.name.clone(), e.source.clone());
        self.name.update(cx, |i, cx| i.set_value(n, window, cx));
        self.editor.update(cx, |ed, cx| ed.set_value(s, window, cx));
        self.refresh_preview(window, cx);
    }

    pub fn new_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loaded = None;
        self.status = None;
        self.name
            .update(cx, |i, cx| i.set_value("My extractor", window, cx));
        self.editor
            .update(cx, |e, cx| e.set_value(NEW_TEMPLATE, window, cx));
        self.refresh_preview(window, cx);
    }

    fn source(&self, cx: &gpui_kit::App) -> String {
        self.editor.read(cx).value().to_string()
    }

    fn template_name(&self, cx: &gpui_kit::App) -> String {
        self.name.read(cx).value().trim().to_owned()
    }

    /// Compile the editor's text and render the sample with it (on every edit: the sample is
    /// small and the output capped).
    fn refresh_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.template_name(cx);
        let name = if name.is_empty() {
            "template".into()
        } else {
            name
        };
        let out = Template::compile(&name, &self.source(cx)).and_then(|t| {
            let source = TemplateSource {
                kind: self.sample.kind,
                name: self.sample.label.clone(),
                dialect: self.sample.engine,
            };
            render(
                &t,
                source,
                &self.sample.columns,
                &self.sample.rows,
                PREVIEW_LIMIT,
            )
            .map_err(|m| parse_error(&name, &m))
        });
        let text = match out {
            Ok(text) => {
                self.error = None;
                text
            }
            Err(e) => {
                self.error = Some(e);
                String::new()
            }
        };
        self.preview
            .update(cx, |p, cx| p.set_value(text, window, cx));
        cx.notify();
    }

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.template_name(cx);
        // Saved in the config folder, it would be hidden by the workspace's of the same name.
        if Extractors::reload(cx).shared.contains(&name) {
            self.status = Some((
                false,
                format!("The workspace has a template called {name}. Use another name."),
            ));
            cx.notify();
            return;
        }
        let res = cx
            .global::<AppState>()
            .store
            .save_extractor(&name, &self.source(cx));
        self.status = Some(match res {
            Ok(()) => {
                self.loaded = Some(name.clone());
                Extractors::reload(cx);
                (
                    true,
                    format!("Saved {name}.jinja in the extractors folder."),
                )
            }
            Err(e) => (false, format!("Could not save: {e}")),
        });
        self.refresh_preview(window, cx);
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.loaded.clone() else {
            return;
        };
        let res = cx.global::<AppState>().store.delete_extractor(&name);
        match res {
            Ok(()) => {
                // A shipped example of the same name shows again; otherwise start fresh.
                if Extractors::reload(cx).list.iter().any(|e| e.name == name) {
                    self.load(&name, window, cx);
                } else {
                    self.new_template(window, cx);
                }
                self.status = Some((true, format!("Deleted {name}.jinja.")));
            }
            Err(e) => self.status = Some((false, format!("Could not delete: {e}"))),
        }
        cx.notify();
    }

    fn go_to_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let offset = line_start(&self.source(cx), line);
        self.editor.update(cx, |e, cx| {
            let pos = e.text().offset_to_position(offset);
            e.set_cursor_position(pos, window, cx);
            e.focus(window, cx);
        });
    }

    #[cfg(test)]
    pub fn set_source_for_test(&mut self, s: &str, window: &mut Window, cx: &mut Context<Self>) {
        let s = s.to_owned();
        self.editor.update(cx, |e, cx| e.set_value(s, window, cx));
        self.refresh_preview(window, cx);
    }

    #[cfg(test)]
    pub fn set_name_for_test(&mut self, s: &str, window: &mut Window, cx: &mut Context<Self>) {
        let s = s.to_owned();
        self.name.update(cx, |i, cx| i.set_value(s, window, cx));
    }

    #[cfg(test)]
    pub fn preview_for_test(&self, cx: &gpui_kit::App) -> String {
        self.preview.read(cx).value().to_string()
    }

    #[cfg(test)]
    pub fn error_for_test(&self) -> Option<&TemplateError> {
        self.error.as_ref()
    }
}

/// Runtime errors arrive as text from the writer (`template NAME, line N: …`); get the line back.
fn parse_error(name: &str, m: &str) -> TemplateError {
    let rest = m.strip_prefix(&format!("template {name}")).unwrap_or(m);
    let (line, message) = match rest
        .strip_prefix(", line ")
        .and_then(|r| r.split_once(": "))
    {
        Some((n, msg)) => (n.parse().ok(), msg.to_owned()),
        None => (None, rest.trim_start_matches(": ").to_owned()),
    };
    TemplateError {
        name: name.to_owned(),
        line,
        message,
    }
}

impl Render for TemplateTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger, success, border) = (
            theme.muted_foreground,
            theme.danger,
            theme.success,
            theme.border,
        );
        let loaded = self.loaded.clone();
        let (list, unreadable, shared) = cx
            .try_global::<Extractors>()
            .map(|e| (e.list.clone(), e.unreadable.clone(), e.shared.clone()))
            .unwrap_or_default();
        let templates = h_flex()
            .gap_1()
            .flex_wrap()
            .children(list.iter().enumerate().map(|(i, e)| {
                let label = match (&e.compiled, e.example) {
                    (Err(_), _) => format!("{} (error)", e.name),
                    (_, true) => format!("{} (example)", e.name),
                    _ if shared.contains(&e.name) => format!("{} (workspace)", e.name),
                    _ => e.name.clone(),
                };
                let name = e.name.clone();
                Button::new(("tpl", i))
                    .small()
                    .ghost()
                    .label(label)
                    .selected(loaded.as_deref() == Some(e.name.as_str()))
                    .on_click(cx.listener(move |this, _, window, cx| this.load(&name, window, cx)))
            }))
            .child(
                Button::new("tpl-new")
                    .small()
                    .label("New")
                    .on_click(cx.listener(|this, _, window, cx| this.new_template(window, cx))),
            );
        let is_file = list
            .iter()
            .any(|e| Some(&e.name) == loaded.as_ref() && !e.example && !shared.contains(&e.name));
        let folder = cx.global::<AppState>().store.extractors_dir();
        let mut toolbar = h_flex()
            .gap_2()
            .child(div().w(px(260.)).child(Input::new(&self.name)))
            .child(
                Button::new("tpl-save")
                    .small()
                    .primary()
                    .label("Save")
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        if is_file {
            toolbar = toolbar.child(
                Button::new("tpl-delete")
                    .small()
                    .label("Delete")
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
            );
        }
        toolbar = toolbar.child(
            Button::new("tpl-folder")
                .small()
                .ghost()
                .label("Open folder")
                .on_click(move |_, _, cx| {
                    let _ = std::fs::create_dir_all(&folder);
                    cx.reveal_path(&folder);
                }),
        );
        if let Some((ok, m)) = &self.status {
            toolbar = toolbar.child(
                Label::new(m.clone())
                    .text_color(if *ok { success } else { danger })
                    .text_size(px(12.)),
            );
        }
        let mut editor_col = v_flex().flex_1().min_w_0().gap_1().child(
            div()
                .flex_1()
                .min_h_0()
                .child(Editor::new(&self.editor).h(gpui_kit::relative(1.))),
        );
        if let Some(e) = &self.error {
            let mut row = h_flex().gap_2().child(
                Label::new(match e.line {
                    Some(l) => format!("Line {l}: {}", e.message),
                    None => e.message.clone(),
                })
                .text_color(danger),
            );
            if let Some(line) = e.line {
                row = row.child(
                    Button::new("tpl-goto")
                        .xsmall()
                        .label("Go to line")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.go_to_line(line, window, cx)
                        })),
                );
            }
            editor_col = editor_col.child(row);
        }
        let preview_col = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                Label::new(format!(
                    "Preview: {} ({} rows)",
                    self.sample.label,
                    self.sample.rows.len()
                ))
                .text_color(muted)
                .text_size(px(12.)),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.preview)
                        .readonly(true)
                        .h(gpui_kit::relative(1.)),
                ),
            );
        v_flex()
            .size_full()
            .gap_2()
            .p_2()
            .child(templates)
            .children(unreadable.into_iter().map(|(n, e)| {
                crate::ui::named_label(format!("{n}.jinja could not be read: {e}"))
                    .text_color(danger)
                    .text_size(px(12.))
            }))
            .child(toolbar)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .border_t_1()
                    .border_color(border)
                    .pt_2()
                    .child(editor_col)
                    .child(preview_col),
            )
            .child(
                Label::new(
                    "Define row(row), and optionally header() and footer(). See Extractors in the \
                     user guide for the context and helpers.",
                )
                .text_color(muted)
                .text_size(px(12.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::parse_error;

    #[test]
    fn writer_errors_give_back_their_line() {
        let e = parse_error("mine", "template mine, line 3: undefined value");
        assert_eq!((e.line, e.message.as_str()), (Some(3), "undefined value"));
        let e = parse_error("mine", "the output is larger than 256 KB");
        assert_eq!(
            (e.line, e.message.as_str()),
            (None, "the output is larger than 256 KB")
        );
    }
}
