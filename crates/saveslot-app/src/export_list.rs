//! The list of running and finished exports (opened from the status bar).

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use crate::export::{ExportStatus, ExportTasks, human_bytes, human_duration};

pub struct ExportList {
    tasks: Entity<ExportTasks>,
    _sub: Subscription,
}

impl ExportList {
    pub fn new(tasks: Entity<ExportTasks>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&tasks, |_, _, cx| cx.notify());
        Self { tasks, _sub: sub }
    }
}

impl Render for ExportList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, ok) = (
            cx.theme().muted_foreground,
            cx.theme().danger,
            cx.theme().success,
        );
        let tasks = self.tasks.read(cx);
        let mut list = v_flex()
            .id("export-list")
            .gap_2()
            .w_full()
            .max_h(px(420.))
            .overflow_y_scroll();
        if tasks.tasks.is_empty() {
            list = list.child(Label::new("No exports yet.").text_color(muted));
        }
        for t in tasks.tasks.iter().rev() {
            let id = t.id;
            let (status, colour) = match &t.status {
                ExportStatus::Running => ("Running".to_owned(), muted),
                ExportStatus::Done => ("Done".to_owned(), ok),
                ExportStatus::Cancelled => ("Cancelled".to_owned(), muted),
                ExportStatus::Failed(m) => (format!("Failed: {m}"), danger),
            };
            let path = t.job.path.clone();
            let mut row = h_flex().gap_2().child(
                div().flex_1().child(
                    v_flex()
                        .gap_px()
                        .child(Label::new(format!("{} → {}", t.job.title, path.display())))
                        .child(
                            Label::new(t.job.scope.clone())
                                .text_color(muted)
                                .text_size(px(12.)),
                        )
                        .child(Label::new(status).text_color(colour).text_size(px(12.)))
                        .child(
                            Label::new(format!(
                                "{} rows · {} · {:.0} rows/s · {}",
                                saveslot_core::group_digits(t.rows() as i64),
                                human_bytes(t.bytes()),
                                t.rate(),
                                human_duration(t.elapsed())
                            ))
                            .text_color(muted)
                            .text_size(px(12.)),
                        ),
                ),
            );
            match t.status {
                ExportStatus::Running => {
                    row = row.child(
                        Button::new(("cancel-export", id))
                            .small()
                            .label("Cancel")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tasks.update(cx, |t, cx| t.cancel(id, cx));
                            })),
                    );
                }
                ExportStatus::Done => {
                    row = row.child(
                        Button::new(("show-export", id))
                            .small()
                            .label("Show in folder")
                            .on_click(move |_, _, cx| cx.reveal_path(&path)),
                    );
                }
                _ => {}
            }
            list = list.child(row);
        }
        v_flex().gap_2().w_full().child(list).child(
            h_flex()
                .gap_2()
                .child(div().flex_1())
                .child(
                    Button::new("clear-exports")
                        .small()
                        .label("Clear finished")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.tasks.update(cx, |t, cx| t.clear_finished(cx))
                        })),
                )
                .child(
                    Button::new("close-exports")
                        .small()
                        .primary()
                        .label("Close")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
        )
    }
}

pub fn open_export_list(window: &mut Window, cx: &mut gpui_kit::App) {
    let tasks = ExportTasks::global(cx);
    let list = cx.new(|cx| ExportList::new(tasks, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title("Exports").width(px(720.)).child(list.clone())
    });
}
