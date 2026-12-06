//! Read-only source view of one model object: view, routine and trigger bodies come from the
//! object model, tables are described on the server and shown as `CREATE` statements.

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::label::Label;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, IntoElement, ParentElement as _,
    Render, Styled as _, Task, Window, div,
};
use saveslot_model::relation_kind_of;

use crate::profile_connections::ProfileConnections;
use crate::sidebar::ObjectRef;

pub enum SourceTabEvent {
    /// "Open in new query tab".
    OpenQuery { database: String, sql: String },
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
    if relation_kind_of(o.kind).is_none() {
        let msg = format!("{} has no source text.", o.name);
        return Task::ready(Err(msg));
    }
    let weak = conns.downgrade();
    let o = o.clone();
    cx.spawn(async move |cx| {
        let (_, ddl) = ProfileConnections::describe(&weak, cx, &o.database, &o.schema, &o.name)
            .await
            .map_err(|e| crate::grid::error_text(&e))?;
        ddl.map_err(|e| crate::grid::error_text(&e))
    })
}

enum Phase {
    Loading,
    Ready(String),
    Failed(String),
}

pub struct SourceTab {
    object: ObjectRef,
    phase: Phase,
    editor: Option<Entity<EditorState>>,
    _task: Option<Task<()>>,
}

impl SourceTab {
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
        Self {
            object,
            phase: Phase::Loading,
            editor: None,
            _task: Some(task),
        }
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
                return div().p_4().child(Spinner::new().small()).into_any_element();
            }
            Phase::Failed(e) => {
                return div()
                    .p_4()
                    .child(
                        Label::new(format!("Could not load the source: {e}"))
                            .text_color(cx.theme().danger),
                    )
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
        let (copy, open) = (text.clone(), text);
        let db = self.object.database.clone();
        v_flex()
            .size_full()
            .gap_2()
            .p_2()
            .child(
                h_flex()
                    .gap_2()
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
