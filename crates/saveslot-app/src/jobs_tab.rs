//! The server's background jobs (CockroachDB): status, progress, and pause / resume / cancel with
//! a confirmation. The list is read when the tab opens and on Refresh; jobs change by the second,
//! so nothing here is cached.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use saveslot_model::{JobAction, JobInfo};

use crate::i18n::t;
use crate::profile_connections::ProfileConnections;
use crate::ui;

enum Phase {
    Loading,
    Ready(Vec<JobInfo>),
    Failed(String),
}

pub struct JobsTab {
    conns: Entity<ProfileConnections>,
    database: String,
    phase: Phase,
    /// An action waiting for the user's confirmation: job id and what to do to it.
    pending: Option<(String, JobAction)>,
    message: Option<String>,
    _task: Option<Task<()>>,
}

impl JobsTab {
    pub fn new(
        conns: Entity<ProfileConnections>,
        database: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            conns,
            database,
            phase: Phase::Loading,
            pending: None,
            message: None,
            _task: None,
        };
        this.refresh(cx);
        this
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Loading;
        let weak = self.conns.downgrade();
        let db = self.database.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = ProfileConnections::list_jobs(&weak, cx, &db).await;
            this.update(cx, |t, cx| {
                t.phase = match res {
                    Ok(v) => Phase::Ready(v),
                    Err(e) => Phase::Failed(crate::grid::error_text(&e)),
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn run(&mut self, id: String, action: JobAction, cx: &mut Context<Self>) {
        self.pending = None;
        let weak = self.conns.downgrade();
        let db = self.database.clone();
        self._task = Some(cx.spawn(async move |this, cx| {
            let res = ProfileConnections::control_job(&weak, cx, &db, &id, action).await;
            this.update(cx, |t, cx| {
                t.message = Some(match res {
                    Ok(()) => format!("{} requested for job {id}.", action.verb()),
                    Err(e) => format!(
                        "{} failed for job {id}: {}",
                        action.verb(),
                        crate::grid::error_text(&e)
                    ),
                });
                t.refresh(cx);
            })
            .ok();
        }));
    }

    #[cfg(test)]
    pub fn jobs_for_test(&self) -> Option<&[JobInfo]> {
        match &self.phase {
            Phase::Ready(v) => Some(v),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn request_for_test(&mut self, id: &str, action: JobAction) {
        self.pending = Some((id.to_owned(), action));
    }

    #[cfg(test)]
    pub fn confirm_for_test(&mut self, cx: &mut Context<Self>) {
        if let Some((id, a)) = self.pending.take() {
            self.run(id, a, cx);
        }
    }

    #[cfg(test)]
    pub fn message_for_test(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

impl Render for JobsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, border) = {
            let t = cx.theme();
            (t.muted_foreground, t.danger, t.border)
        };
        let mut col = v_flex().size_full().gap_1().p_2().child(
            h_flex()
                .gap_2()
                .child(Label::new(format!("Jobs on {}", self.database)))
                .child(div().flex_1())
                .child(
                    Button::new("jobs-refresh")
                        .small()
                        .label("Refresh")
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
        );
        if let Some(m) = &self.message {
            col = col.child(Label::new(m.clone()).text_color(muted));
        }
        if let Some((id, a)) = self.pending.clone() {
            let (id2, a2) = (id.clone(), a);
            col = col.child(
                h_flex()
                    .gap_2()
                    .p_2()
                    .border_1()
                    .border_color(danger)
                    .child(Label::new(format!("{} job {id}?", a.verb())))
                    .child(
                        Button::new("job-confirm")
                            .small()
                            .map(|b| match a {
                                JobAction::Cancel => b.danger(),
                                _ => b.primary(),
                            })
                            .label(format!("{} job", a.verb()))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.run(id2.clone(), a2, cx)),
                            ),
                    )
                    .child(
                        Button::new("job-back")
                            .small()
                            .label("Keep it")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.pending = None;
                                cx.notify();
                            })),
                    ),
            );
        }
        match &self.phase {
            Phase::Loading => col.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(ui::loading(t!("loading-jobs"), cx)),
            ),
            Phase::Failed(e) => col.child(div().flex_1().min_h_0().child(ui::error_state(
                t!("jobs-load-failed"),
                e.clone(),
                Vec::new(),
                cx,
            ))),
            Phase::Ready(jobs) => {
                let mut list = v_flex().id("jobs-list").flex_1().overflow_y_scroll();
                for j in jobs {
                    let progress = j
                        .progress
                        .map_or(String::new(), |p| format!("{:.0}%", p * 100.0));
                    let mut row = h_flex()
                        .id(SharedString::from(format!("job-{}", j.id)))
                        .gap_2()
                        .h(px(28.))
                        .border_b_1()
                        .border_color(border)
                        .child(div().w(px(150.)).child(Label::new(j.id.clone())))
                        .child(div().w(px(110.)).child(Label::new(j.kind.clone())))
                        .child(div().w(px(80.)).child(Label::new(j.status.clone())))
                        .child(div().w(px(50.)).child(Label::new(progress)))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .child(Label::new(j.description.clone()).text_color(muted)),
                        );
                    for a in JobAction::available(&j.status) {
                        let (id, a) = (j.id.clone(), *a);
                        row = row.child(
                            Button::new(SharedString::from(format!("job-{}-{}", j.id, a.verb())))
                                .small()
                                .map(|b| match a {
                                    JobAction::Cancel => b.with_variant(crate::ui::destructive(cx)),
                                    _ => b.ghost(),
                                })
                                .label(a.verb())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pending = Some((id.clone(), a));
                                    cx.notify();
                                })),
                        );
                    }
                    list = list.child(row);
                }
                col.child(list)
            }
        }
    }
}
