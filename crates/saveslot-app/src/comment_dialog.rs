//! Edit the comment of an object or column: the text, the exact `COMMENT ON …` statement that will
//! run, and a Run button. Nothing is sent before Run; production-tagged profiles also need the
//! confirmation box. After it ran, the model of the database is refreshed.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Task,
    Window, div, px,
};
use saveslot_core::{EnvTag, dialect_for};
use saveslot_model::{Object, comment_on_sql};

use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::ProfileConnections;
use crate::sidebar::ObjectRef;

pub struct CommentDialog {
    conns: Entity<ProfileConnections>,
    target: ObjectRef,
    /// Set when the comment is on one column of `target`.
    column: Option<String>,
    /// Only the name and kind matter to the statement.
    object: Object,
    text: Entity<EditorState>,
    needs_confirm: bool,
    confirmed: bool,
    running: bool,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl CommentDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        target: ObjectRef,
        column: Option<String>,
        current: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let needs_confirm = conns.read(cx).profile.color == EnvTag::Prod;
        let object = Object::named(
            target.id.clone(),
            &target.name,
            target.kind,
            saveslot_model::Level::Names,
        );
        let text = cx.new(|cx| {
            let mut e = EditorState::new(window, cx);
            e.set_value(current, window, cx);
            e
        });
        Self {
            conns,
            target,
            column,
            object,
            text,
            needs_confirm,
            confirmed: false,
            running: false,
            error: None,
            _task: None,
        }
    }

    /// The statement for the text as it stands, or why there is none.
    pub fn statement(&self, cx: &gpui_kit::App) -> Result<String, String> {
        let dialect = dialect_for(self.conns.read(cx).session.info().engine);
        let text = self.text.read(cx).value().to_string();
        comment_on_sql(
            dialect,
            &self.target.schema,
            &self.object,
            self.column.as_deref(),
            &text,
        )
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("A {} cannot have a comment here.", self.target.kind.label()))
    }

    #[cfg(test)]
    pub fn set_text_for_test(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let t = text.to_owned();
        self.text.update(cx, |e, cx| e.set_value(t, window, cx));
    }

    #[cfg(test)]
    pub fn run_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx)
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(sql) = self.statement(cx) else { return };
        self.running = true;
        self.error = None;
        let weak = self.conns.downgrade();
        let db = self.target.database.clone();
        let name = match &self.column {
            Some(c) => format!("{}.{c}", self.target.name),
            None => self.target.name.clone(),
        };
        let schema = self.target.schema.clone();
        let handle = window.window_handle();
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = ProfileConnections::run_statement(&weak, cx, &db, &sql).await;
            let ok = res.is_ok();
            let conns = this
                .update(cx, |t, cx| {
                    t.running = false;
                    if let Err(e) = res {
                        t.error = Some(e);
                    }
                    cx.notify();
                    t.conns.clone()
                })
                .ok();
            if ok && let Some(conns) = conns {
                conns.update(cx, |c, cx| c.ddl_executed(&db, Some(&[schema]), cx));
                handle
                    .update(cx, |_, window, cx| {
                        window.close_dialog(cx);
                        notify(
                            window,
                            cx,
                            Notice::new(Severity::Success, "Comment saved", name),
                        );
                    })
                    .ok();
            }
        }));
        cx.notify();
    }
}

impl Render for CommentDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let statement = self.statement(cx);
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let can_run = statement.is_ok() && !self.running && (!self.needs_confirm || self.confirmed);
        let preview = match &statement {
            Ok(s) => Label::new(s.clone()),
            Err(e) => Label::new(e.clone()).text_color(danger),
        };
        let mut footer = h_flex().gap_2().items_center();
        if self.needs_confirm {
            footer = footer.child(
                Checkbox::new("confirm-prod-comment")
                    .label("I'm changing PROD")
                    .checked(self.confirmed)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.confirmed = *v;
                        cx.notify();
                    })),
            );
        }
        footer = footer
            .child(div().flex_1())
            .child(
                Button::new("comment-cancel")
                    .small()
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("comment-run")
                    .small()
                    .primary()
                    .label("Run")
                    .disabled(!can_run)
                    .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
            );
        let mut col = v_flex()
            .gap_2()
            .p_2()
            .child(Label::new(match &self.column {
                Some(c) => format!(
                    "Comment on column {c} of {}.{}",
                    self.target.schema, self.target.name
                ),
                None => format!(
                    "Comment on {} {}.{}",
                    self.target.kind.label(),
                    self.target.schema,
                    self.target.name
                ),
            }))
            .child(
                div()
                    .h(px(120.))
                    .child(Editor::new(&self.text).h(gpui_kit::relative(1.))),
            )
            .child(Label::new("This statement will run:").text_color(muted))
            .child(preview);
        if let Some(e) = &self.error {
            col = col.child(Label::new(e.clone()).text_color(danger));
        }
        col.child(footer)
    }
}

/// Open the dialog for `target`, prefilled with its current comment.
pub fn open_comment_dialog(
    conns: Entity<ProfileConnections>,
    target: ObjectRef,
    column: Option<String>,
    current: String,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    let dialog = cx.new(|cx| CommentDialog::new(conns, target, column, current, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title("Edit comment")
            .width(px(620.))
            .child(dialog.clone())
    });
}
