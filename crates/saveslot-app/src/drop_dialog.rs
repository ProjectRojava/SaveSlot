//! Drop an object (Phase 14b, SC-3): what depends on it, the exact statement, and a Run button.
//! The dependencies are read from the server when the dialog opens and nothing is sent before Run.
//! Production-tagged profiles also need the confirmation box; read-only ones cannot run.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use saveslot_core::{
    Capabilities, EnvTag, GuardAction, GuardClass, GuardRules, SchemaError, SchemaStatement,
    dialect_for,
};
use saveslot_model::{Dependent, Effect, ModelIndex, drop_preview, drop_statement};
use saveslot_pg::SessionHandle;
use saveslot_store::HistoryEntry;

use crate::notify::{Notice, Severity, notify};
use crate::profile_connections::{Gone, ProfileConnections, ProfileEvent};
use crate::sidebar::ObjectRef;
use crate::state::AppState;

/// What was read from the server for the object.
struct Preview {
    session: SessionHandle,
    dependents: Vec<Dependent>,
    restrict: SchemaStatement,
    cascade: SchemaStatement,
}

enum State {
    Loading,
    Ready(Box<Preview>),
    Failed(String),
}

/// What no longer exists once `target` was dropped: itself, what goes with it, and with CASCADE
/// what was dropped along.
fn removed(target: &ObjectRef, dependents: &[Dependent], cascade: bool) -> Vec<Gone> {
    let itself = Gone {
        schema: target.schema.clone(),
        name: target.name.clone(),
        kind: target.kind,
        id: Some(target.id.clone()),
    };
    let others = dependents
        .iter()
        .filter(|d| d.effect == Effect::GoesWithIt || (cascade && d.effect == Effect::Dropped));
    std::iter::once(itself)
        .chain(others.map(|d| Gone {
            schema: d.schema.clone(),
            name: d.name.clone(),
            kind: d.kind,
            id: None,
        }))
        .collect()
}

pub struct DropDialog {
    conns: Entity<ProfileConnections>,
    target: ObjectRef,
    state: State,
    cascade: bool,
    needs_confirm: bool,
    confirm_label: String,
    confirmed: bool,
    /// The guard rules forbid drops on connections with this tag.
    blocked: Option<String>,
    read_only: bool,
    running: bool,
    error: Option<String>,
}

fn effect_text(effect: Effect, cascade: bool, has_cascade: bool) -> &'static str {
    match effect {
        Effect::LosesColumns if cascade => "loses its columns of this type, and their data",
        Effect::LosesColumns => "has columns of this type",
        Effect::Dropped if cascade => "dropped too",
        Effect::Dropped => "depends on it",
        Effect::TableChanged if cascade => "stays, but loses what uses it",
        Effect::TableChanged if has_cascade => "uses it",
        Effect::TableChanged => "references it",
        Effect::MayBreak => "may stop working",
        Effect::GoesWithIt => "goes with it",
    }
}

impl DropDialog {
    pub fn new(
        conns: Entity<ProfileConnections>,
        target: ObjectRef,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tag, read_only) = {
            let c = conns.read(cx);
            (c.profile.color, c.session.info().read_only)
        };
        let rules = GuardRules::from_settings(&cx.global::<AppState>().settings.user.guard);
        let action = rules.action(tag, GuardClass::Drop);
        // Production always asks, whatever the rules say (CLAUDE.md §5).
        let needs_confirm = tag == EnvTag::Prod || action == GuardAction::Confirm;
        let blocked = (action == GuardAction::Block).then(|| {
            format!(
                "The guard rules block drops on this connection. Change `{}-{}` under [guard] in settings.toml to allow them.",
                crate::theme::env_label(tag),
                GuardClass::Drop.key(),
            )
        });
        let weak = conns.downgrade();
        let wanted = target.clone();
        cx.spawn(async move |this, cx| {
            let tag = ActionTag::new(t!("action-prepare-drop"));
            let state =
                match ProfileConnections::read_for_drop(&weak, cx, &wanted.database, &tag).await {
                    Ok((session, model)) => {
                        let dialect = dialect_for(session.info().engine);
                        let index = ModelIndex::build(&model, dialect);
                        let found = index.locate(&model, &wanted.id);
                        let statements = found.map(|(schema, object)| {
                            let sql = |cascade| drop_statement(dialect, schema, object, cascade);
                            (sql(false), sql(true))
                        });
                        match statements {
                            None => State::Failed("The object no longer exists.".into()),
                            Some((Ok(Some(restrict)), Ok(Some(cascade)))) => {
                                let dependents = drop_preview(&model, &index, dialect, &wanted.id);
                                State::Ready(Box::new(Preview {
                                    session,
                                    dependents,
                                    restrict,
                                    cascade,
                                }))
                            }
                            Some((Err(e), _)) | Some((_, Err(e))) => State::Failed(e.to_string()),
                            Some(_) => State::Failed(format!(
                                "SaveSlot cannot drop a {} yet.",
                                wanted.kind.label()
                            )),
                        }
                    }
                    Err(e) => State::Failed(crate::grid::error_text(&e)),
                };
            this.update(cx, |t, cx| {
                t.state = state;
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            conns,
            target,
            state: State::Loading,
            cascade: false,
            needs_confirm,
            confirm_label: if tag == EnvTag::Prod {
                "I'm changing PROD".into()
            } else {
                "Yes, drop it".into()
            },
            confirmed: false,
            blocked,
            read_only,
            running: false,
            error: None,
        }
    }

    fn statement(&self) -> Option<&SchemaStatement> {
        let State::Ready(p) = &self.state else {
            return None;
        };
        Some(if self.cascade {
            &p.cascade
        } else {
            &p.restrict
        })
    }

    fn can_run(&self) -> bool {
        self.statement().is_some()
            && !self.running
            && !self.read_only
            && self.blocked.is_none()
            && (!self.needs_confirm || self.confirmed)
    }

    #[cfg(test)]
    pub fn preview_for_test(&self) -> Option<(String, Vec<Dependent>)> {
        let State::Ready(p) = &self.state else {
            return None;
        };
        Some((self.statement()?.sql.clone(), p.dependents.clone()))
    }

    #[cfg(test)]
    pub fn confirm_for_test(&mut self) {
        self.confirmed = true;
    }

    #[cfg(test)]
    pub fn can_run_for_test(&self) -> bool {
        self.can_run()
    }

    #[cfg(test)]
    pub fn run_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run(window, cx)
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_run() {
            return;
        }
        let Some(statement) = self.statement().cloned() else {
            return;
        };
        let State::Ready(preview) = &self.state else {
            return;
        };
        let session = preview
            .session
            .in_action(&ActionTag::new(t!("action-run-change")));
        // Every schema that can have changed, to be read again.
        let mut schemas: Vec<String> = preview
            .dependents
            .iter()
            .map(|d| d.schema.clone())
            .chain([self.target.schema.clone()])
            .collect();
        schemas.sort();
        schemas.dedup();
        let gone = removed(&self.target, &preview.dependents, self.cascade);
        self.running = true;
        self.error = None;
        let conns = self.conns.clone();
        let db = self.target.database.clone();
        let name = format!("{}.{}", self.target.schema, self.target.name);
        let handle = window.window_handle();
        // Detached: the refresh and the history line must happen even if the dialog is closed.
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            let sql = statement.sql.clone();
            let res = session.run_schema(vec![statement]).await;
            // Anything that may have committed something means the schema must be read again.
            let changed = match &res {
                Ok(_) | Err(SchemaError::Ambiguous { .. }) => true,
                Err(SchemaError::Db { applied, .. }) => *applied > 0,
                Err(_) => false,
            };
            let outcome = match &res {
                Ok(_) => "ok",
                Err(SchemaError::Ambiguous { .. }) => "unknown",
                Err(_) => "error",
            };
            conns.update(cx, |c, cx| {
                let st = cx.global::<AppState>();
                let entry = HistoryEntry {
                    ts: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs()),
                    profile_id: c.profile.id.to_string(),
                    database: db.clone(),
                    sql,
                    duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    outcome: outcome.into(),
                    rows: None,
                    truncated: false,
                };
                if let Err(e) = st.history.append(entry) {
                    tracing::warn!(error = %e, "could not write query history");
                }
                if changed {
                    c.ddl_executed(&db, Some(&schemas), cx);
                }
                // Only a confirmed drop: after an unknown outcome the object may still be there.
                if outcome == "ok" {
                    cx.emit(ProfileEvent::Dropped {
                        database: db.clone(),
                        objects: gone,
                    });
                }
            });
            match res {
                Ok(_) => {
                    handle
                        .update(cx, |_, window, cx| {
                            window.close_dialog(cx);
                            notify(window, cx, Notice::new(Severity::Success, "Dropped", name));
                        })
                        .ok();
                }
                Err(e) => {
                    let text = match &e {
                        SchemaError::Ambiguous { .. } => format!(
                            "{e}. The explorer is being read again: check it before retrying."
                        ),
                        _ => e.to_string(),
                    };
                    this.update(cx, |t, cx| {
                        t.running = false;
                        t.error = Some(text);
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let State::Ready(p) = &self.state else {
            return;
        };
        let (session, rt) = (p.session.clone(), cx.global::<AppState>().runtime.clone());
        cx.spawn(async move |_, _| {
            let _ = session
                .cancel_until_idle(&rt, Duration::from_secs(15))
                .await;
        })
        .detach();
    }

    fn body(&self, p: &Preview, cx: &mut Context<Self>) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let warning = cx.theme().warning;
        let has_cascade = p
            .session
            .info()
            .capabilities
            .contains(Capabilities::DROP_CASCADE);
        let blocking = p.dependents.iter().any(|d| {
            matches!(
                d.effect,
                Effect::Dropped | Effect::TableChanged | Effect::LosesColumns
            )
        });
        let mut col = v_flex().gap_2();
        if p.dependents.is_empty() {
            col = col.child(
                Label::new(
                    "No dependent objects were found. Text inside functions is not checked.",
                )
                .text_color(muted),
            );
        } else {
            let rows = p.dependents.iter().enumerate().map(|(i, d)| {
                h_flex()
                    .id(("drop-dependent", i))
                    .gap_2()
                    .child(Label::new(format!("{}.{}", d.schema, d.name)))
                    .child(Label::new(d.kind.label()).text_color(muted))
                    .child(div().flex_1())
                    .child(
                        Label::new(effect_text(d.effect, self.cascade, has_cascade)).text_color(
                            if self.cascade && d.effect == Effect::LosesColumns {
                                warning
                            } else {
                                muted
                            },
                        ),
                    )
            });
            col = col
                .child(Label::new(format!(
                    "Affected objects ({})",
                    p.dependents.len()
                )))
                .child(
                    v_flex()
                        .id("drop-dependents")
                        .gap_1()
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .children(rows),
                );
        }
        if has_cascade && blocking {
            col = col.child(
                Checkbox::new("drop-cascade")
                    .label("Also drop what depends on it (CASCADE)")
                    .checked(self.cascade)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.cascade = *v;
                        cx.notify();
                    })),
            );
            if !self.cascade {
                col = col.child(
                    Label::new("Without CASCADE the server will refuse to drop it.")
                        .text_color(warning),
                );
            }
        }
        if let Some(st) = self.statement() {
            col = col
                .child(Label::new("This statement will run:").text_color(muted))
                .child(Label::new(st.sql.clone()));
            if let Some(why) = &st.destructive {
                col = col.child(
                    Label::new(format!("This cannot be undone: {why}.")).text_color(warning),
                );
            }
        }
        col
    }
}

impl Render for DropDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let mut col = v_flex().gap_2().p_2().child(Label::new(format!(
            "Drop {} {}.{}",
            self.target.kind.label(),
            self.target.schema,
            self.target.name
        )));
        col = match &self.state {
            State::Loading => {
                col.child(Label::new("Checking what depends on it…").text_color(muted))
            }
            State::Failed(e) => col.child(Label::new(e.clone()).text_color(danger)),
            State::Ready(p) => col.child(self.body(p, cx)),
        };
        if self.read_only {
            col = col.child(
                Label::new("This connection is read-only, so nothing can be dropped.")
                    .text_color(danger),
            );
        }
        if let Some(why) = &self.blocked {
            col = col.child(Label::new(why.clone()).text_color(danger));
        }
        if let Some(e) = &self.error {
            col = col.child(Label::new(e.clone()).text_color(danger));
        }
        let mut footer = h_flex().gap_2().items_center();
        if self.needs_confirm {
            footer = footer.child(
                Checkbox::new("confirm-prod-drop")
                    .label(self.confirm_label.clone())
                    .checked(self.confirmed)
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.confirmed = *v;
                        cx.notify();
                    })),
            );
        }
        footer = footer.child(div().flex_1());
        footer = if self.running {
            footer.child(
                Button::new("drop-stop")
                    .small()
                    .label("Stop")
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            )
        } else {
            footer.child(
                Button::new("drop-cancel")
                    .small()
                    .label("Cancel")
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
        };
        col.child(
            footer.child(
                Button::new("drop-run")
                    .small()
                    .danger()
                    .label("Drop")
                    .disabled(!self.can_run())
                    .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
            ),
        )
    }
}

/// Open the dialog for `target`.
pub fn open_drop_dialog(
    conns: Entity<ProfileConnections>,
    target: ObjectRef,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    let dialog = cx.new(|cx| DropDialog::new(conns, target, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title("Drop object").width(px(620.)).child(dialog.clone())
    });
}

#[cfg(test)]
mod tests {
    use saveslot_model::{ObjectId, ObjectKind};

    use super::*;

    #[test]
    fn what_a_drop_removes_depends_on_cascade() {
        let target = ObjectRef {
            database: "d".into(),
            schema: "s".into(),
            name: "t".into(),
            kind: ObjectKind::Table,
            id: ObjectId::path(["s", "t"]),
        };
        let dependent = |name: &str, effect| Dependent {
            schema: "s".into(),
            name: name.into(),
            kind: ObjectKind::View,
            effect,
        };
        let dependents = [
            dependent("trigger", Effect::GoesWithIt),
            dependent("view", Effect::Dropped),
            dependent("referencing", Effect::TableChanged),
            dependent("maybe", Effect::MayBreak),
        ];
        let names = |cascade| {
            removed(&target, &dependents, cascade)
                .into_iter()
                .map(|g| g.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(false), ["t", "trigger"]);
        assert_eq!(names(true), ["t", "trigger", "view"]);
    }
}
