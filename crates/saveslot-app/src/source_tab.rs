//! Read-only source view of one model object: view, routine, trigger and type bodies come from
//! the object model, or from the server when the schema was read without sources; tables are
//! described on the server and shown as `CREATE` statements.

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Editor, EditorState, RopeExt as _};
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Task, Window, div,
};
use saveslot_model::relation_kind_of;

use crate::i18n::t;
use crate::profile_connections::ProfileConnections;
use crate::sidebar::ObjectRef;
use crate::ui;
use saveslot_core::timing::ActionTag;

pub enum SourceTabEvent {
    /// "Open in new query tab".
    OpenQuery { database: String, sql: String },
    /// "Edit…": open the object in its editor.
    Edit(ObjectRef),
}

impl EventEmitter<SourceTabEvent> for SourceTab {}

/// The DDL or source text of `o`, or the user-facing reason there is none.
pub fn fetch_source(
    conns: &Entity<ProfileConnections>,
    o: &ObjectRef,
    cx: &mut gpui_kit::App,
) -> Task<Result<String, String>> {
    if let Some(text) = conns.read(cx).object_source(&o.database, &o.id) {
        return Task::ready(Ok(text));
    }
    let c = conns.read(cx);
    // Without a server there is nothing to describe: the model is all there is.
    if relation_kind_of(o.kind).is_some() && !c.runs_statements() {
        let engine = c.session.info().engine;
        let Some(model) = c.models.get(&o.database).and_then(|m| m.model.clone()) else {
            return Task::ready(Err(t!(
                "source-none",
                name = o.name.clone(),
                kind = o.kind.label()
            )));
        };
        let (schema, name) = (o.schema.clone(), o.name.clone());
        return cx.background_spawn(async move {
            saveslot_schema::ddl_text(&model, engine, &schema, &name).map_err(|e| e.to_string())
        });
    }
    let weak = conns.downgrade();
    let o = o.clone();
    cx.spawn(async move |cx| {
        if relation_kind_of(o.kind).is_some() {
            let tag = ActionTag::new(t!(
                "action-describe",
                target = format!("{}.{}", o.schema, o.name)
            ));
            let (_, ddl) = ProfileConnections::describe(
                &weak,
                cx,
                &o.database,
                &o.schema,
                &o.name,
                Some(&tag),
            )
            .await
            .map_err(|e| crate::grid::error_text(&e))?;
            return ddl.map_err(|e| crate::grid::error_text(&e));
        }
        // Large schemas are read without sources (ADR-019 levels): read this object's now.
        let tag = ActionTag::new(t!("action-read-source", target = o.name.clone()));
        ProfileConnections::read_object_source(&weak, cx, &o.database, &o.schema, &o.id, &tag)
            .await
            .map_err(|e| crate::grid::error_text(&e))?
            .ok_or_else(|| t!("source-none", name = o.name.clone(), kind = o.kind.label()))
    })
}

/// Byte offset where the 1-based `line` starts (the end of the text if there are fewer lines).
pub(crate) fn line_start(text: &str, line: usize) -> usize {
    text.match_indices('\n')
        .nth(line.saturating_sub(2))
        .filter(|_| line > 1)
        .map_or(if line > 1 { text.len() } else { 0 }, |(i, _)| i + 1)
}

enum Phase {
    Loading,
    Ready(String),
    Failed(String),
}

pub struct SourceTab {
    object: ObjectRef,
    /// The object has an editor of its own to go to.
    editable: bool,
    phase: Phase,
    editor: Option<Entity<EditorState>>,
    /// A line (1-based) to put the cursor on once the text is shown (a source search result).
    pending_line: Option<usize>,
    _task: Option<Task<()>>,
}

impl SourceTab {
    pub fn object(&self) -> &ObjectRef {
        &self.object
    }

    pub fn new(
        object: ObjectRef,
        conns: Entity<ProfileConnections>,
        cx: &mut Context<Self>,
    ) -> Self {
        let fetch = fetch_source(&conns, &object, cx);
        let task = cx.spawn(async move |this, cx| {
            let res = fetch.await;
            this.update(cx, |t, cx| {
                t.phase = match res {
                    Ok(s) => Phase::Ready(s),
                    Err(e) => Phase::Failed(e),
                };
                cx.notify();
            })
            .ok();
        });
        let caps = conns.read(cx).session.info().capabilities;
        Self {
            editable: crate::sidebar::has_editor(object.kind, caps),
            object,
            phase: Phase::Loading,
            editor: None,
            pending_line: None,
            _task: Some(task),
        }
    }

    /// Put the cursor on `line` (1-based) as soon as the text is on screen.
    pub fn go_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.pending_line = Some(line);
        cx.notify();
    }

    pub fn is_for(&self, o: &ObjectRef) -> bool {
        self.object == *o
    }

    #[cfg(test)]
    pub fn text_for_test(&self) -> Option<&str> {
        match &self.phase {
            Phase::Ready(s) => Some(s),
            _ => None,
        }
    }
}

impl Render for SourceTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = match &self.phase {
            Phase::Loading => {
                return ui::loading(t!("loading-source"), cx).into_any_element();
            }
            Phase::Failed(e) => {
                return ui::error_state(t!("source-load-failed"), e.to_string(), Vec::new(), cx)
                    .into_any_element();
            }
            Phase::Ready(t) => t.clone(),
        };
        let editor = self
            .editor
            .get_or_insert_with(|| {
                let t = text.clone();
                cx.new(|cx| {
                    let mut e = EditorState::new(window, cx)
                        .language("sql")
                        .line_number(true);
                    e.set_value(t, window, cx);
                    e
                })
            })
            .clone();
        if let Some(line) = self.pending_line.take() {
            let offset = line_start(&text, line);
            editor.update(cx, |e, cx| {
                let pos = e.text().offset_to_position(offset);
                e.set_cursor_position(pos, window, cx);
            });
        }
        let (copy, open) = (text.clone(), text);
        let edit = self.editable.then(|| {
            Button::new("source-edit")
                .debug_selector(|| "source-edit".into())
                .small()
                .label("Edit…")
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.emit(SourceTabEvent::Edit(this.object.clone()));
                }))
        });
        let db = self.object.database.clone();
        v_flex()
            .size_full()
            .gap_2()
            .p_2()
            .child(
                h_flex()
                    .gap_2()
                    .children(edit)
                    .child(
                        Button::new("copy-source")
                            .small()
                            .label("Copy DDL")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            })),
                    )
                    .child(
                        Button::new("source-query")
                            .small()
                            .label("Open in new query tab")
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(SourceTabEvent::OpenQuery {
                                    database: db.clone(),
                                    sql: open.clone(),
                                });
                            })),
                    ),
            )
            .child(
                div().flex_1().child(
                    Editor::new(&editor)
                        .readonly(true)
                        .h(gpui_kit::relative(1.)),
                ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::line_start;

    #[test]
    fn a_line_number_maps_to_the_offset_where_that_line_starts() {
        let t = "ab\ncde\nf";
        assert_eq!(line_start(t, 1), 0);
        assert_eq!(line_start(t, 2), 3);
        assert_eq!(line_start(t, 3), 7);
        assert_eq!(line_start(t, 9), t.len());
        assert_eq!(line_start(t, 0), 0);
    }
}
