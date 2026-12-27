//! The Background Tasks window (opened from the status bar): queued, running and recently
//! finished tasks with progress, rate, ETA, Cancel, and the log of tasks that keep one (dump and
//! restore show their tool's output live). It only reads the [`TaskManager`].

use std::collections::HashSet;
use std::time::Instant;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div,
    px,
};
use saveslot_core::tasks::TaskState;

use crate::anim::Art;
use crate::export::human_duration;
use crate::i18n::t;
use crate::task_manager::TaskManager;

pub struct TaskList {
    manager: Entity<TaskManager>,
    /// Tasks whose log is shown.
    open_logs: HashSet<u64>,
    _sub: Subscription,
}

/// The newest log lines shown (the task keeps more).
const SHOWN_LOG_LINES: usize = 300;

impl TaskList {
    pub fn new(manager: Entity<TaskManager>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&manager, |_, _, cx| cx.notify());
        Self {
            manager,
            open_logs: HashSet::new(),
            _sub: sub,
        }
    }
}

impl Render for TaskList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, ok) = (
            cx.theme().muted_foreground,
            cx.theme().danger,
            cx.theme().success,
        );
        let now = Instant::now();
        let manager = self.manager.read(cx);
        let mut list = v_flex()
            .id("task-list")
            .gap_2()
            .w_full()
            // Room for the outline of a button that has the focus, which the list would cut off.
            .p(px(4.))
            .max_h(px(420.))
            .overflow_y_scroll();
        if manager.tasks().is_empty() {
            list = list.child(Label::new(t!("tasks-empty")).text_color(muted));
        }
        let active = manager.active();
        if active > 0 {
            list = list.child(
                h_flex()
                    .gap_2()
                    .child(crate::anim::art("task-list-syncing", Art::Syncing, 1))
                    .child(Label::new(t!("tasks-status-bar", count = active)).text_color(muted)),
            );
        }
        for t in manager.tasks().iter().rev() {
            let id = t.id;
            let (status, colour) = match &t.state {
                TaskState::Queued => (t!("tasks-waiting"), muted),
                TaskState::Running => match t.progress.fraction() {
                    Some(f) => (
                        t!(
                            "tasks-running-percent",
                            percent = format!("{:.0}", f * 100.0)
                        ),
                        muted,
                    ),
                    None => (t!("tasks-running"), muted),
                },
                TaskState::Done => (t!("tasks-done"), ok),
                TaskState::Cancelled => (t!("tasks-cancelled"), muted),
                TaskState::Failed(m) => (t!("tasks-failed", message = m.clone()), danger),
            };
            let mut numbers = format!(
                "{} {} · {}",
                saveslot_core::group_digits(t.progress.done as i64),
                t.progress.unit,
                human_duration(t.elapsed(now))
            );
            if t.state == TaskState::Running {
                numbers.push_str(&format!(" · {:.0} {}/s", t.rate(now), t.progress.unit));
                if let Some(eta) = t.eta(now) {
                    numbers.push_str(&format!(
                        " · {}",
                        t!("tasks-about-left", time = human_duration(eta))
                    ));
                }
            }
            let mut row = h_flex().id(("task", id)).gap_2().child(
                div().flex_1().child(
                    v_flex()
                        .gap_px()
                        .child(Label::new(format!("{}: {}", t.kind.label(), t.title)))
                        .child(
                            Label::new(t.detail.clone())
                                .text_color(muted)
                                .text_size(px(12.)),
                        )
                        .child(Label::new(status).text_color(colour).text_size(px(12.)))
                        .child(Label::new(numbers).text_color(muted).text_size(px(12.))),
                ),
            );
            let log_open = self.open_logs.contains(&id);
            if !t.log.is_empty() {
                row = row.child(
                    Button::new(("task-log", id))
                        .small()
                        .ghost()
                        .label(if log_open {
                            t!("tasks-hide-log")
                        } else {
                            t!("tasks-show-log")
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.open_logs.remove(&id) {
                                this.open_logs.insert(id);
                            }
                            cx.notify();
                        })),
                );
            }
            if t.state.is_active() {
                row = row.child(
                    Button::new(("cancel-task", id))
                        .small()
                        .label(t!("tasks-cancel"))
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.manager.update(cx, |m, cx| m.cancel(id, cx));
                        })),
                );
            } else if t.state == TaskState::Done
                && let Some(path) = manager.result_path(id).cloned()
            {
                row = row.child(
                    Button::new(("show-task", id))
                        .small()
                        .label(t!("tasks-show-in-folder"))
                        .on_click(move |_, _, cx| cx.reveal_path(&path)),
                );
            }
            list = list.child(row);
            if log_open && !t.log.is_empty() {
                let from = t.log.len().saturating_sub(SHOWN_LOG_LINES);
                list = list.child(
                    div()
                        .id(("task-log-text", id))
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .p_2()
                        .border_1()
                        .border_color(cx.theme().border)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(11.))
                        .child(crate::ui::named_label(t.log[from..].join("\n"))),
                );
            }
        }
        v_flex().gap_2().w_full().child(list).child(
            h_flex()
                .gap_2()
                .child(div().flex_1())
                .child(
                    Button::new("clear-tasks")
                        .small()
                        .label(t!("tasks-clear-finished"))
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.manager.update(cx, |m, cx| m.clear_finished(cx))
                        })),
                )
                .child(
                    Button::new("close-tasks")
                        .small()
                        .primary()
                        .label(t!("tasks-close"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
        )
    }
}

pub fn open_task_list(window: &mut Window, cx: &mut gpui_kit::App) {
    let manager = TaskManager::global(cx);
    let list = cx.new(|cx| TaskList::new(manager, cx));
    open(list, window, cx);
}

/// The list with the log of the task `id` shown. What is returned is gone once it is closed.
pub fn open_task_log(id: u64, window: &mut Window, cx: &mut gpui_kit::App) -> WeakEntity<TaskList> {
    let manager = TaskManager::global(cx);
    let list = cx.new(|cx| {
        let mut list = TaskList::new(manager, cx);
        list.open_logs.insert(id);
        list
    });
    let shown = list.downgrade();
    open(list, window, cx);
    shown
}

fn open(list: Entity<TaskList>, window: &mut Window, cx: &mut gpui_kit::App) {
    window.open_dialog(cx, move |d, _, _| {
        d.title(t!("tasks-title"))
            .width(px(720.))
            .child(list.clone())
    });
}
