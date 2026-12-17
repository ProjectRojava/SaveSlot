//! How long database operations took (ADR-079): the status bar item showing the latest one, and
//! its popover listing the recent ones.
//!
//! The driver reports each finished operation to a sink on whichever thread finished it. The sink
//! only files the record and rings a one-shot doorbell; the app-wide [`OpLogView`] wakes on the
//! bell, takes everything filed since, and notifies once. So a burst of page fetches costs one
//! redraw, and an idle app has nothing waiting on a timer. The log lives in memory only.

use std::sync::{Arc, Mutex};

use futures_channel::oneshot;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, div, px,
};
use saveslot_core::timing::{OpKind, OpLog, OpRecord, SLOW, duration_label};
use saveslot_pg::DriverRuntime;

use crate::i18n::t;

/// Records filed by the sink and not yet taken, and the bell that wakes the view.
#[derive(Default)]
struct Inbox {
    pending: Vec<OpRecord>,
    bell: Option<oneshot::Sender<()>>,
}

pub struct OpLogView {
    log: OpLog,
    _drain: Task<()>,
}

struct GlobalOpLog(Entity<OpLogView>);

impl Global for GlobalOpLog {}

/// Report every operation of `runtime`'s sessions to the app-wide log. Call it before the first
/// connect: sessions opened earlier are not timed.
pub fn install(runtime: &DriverRuntime, cx: &mut App) {
    let inbox: Arc<Mutex<Inbox>> = Arc::default();
    let filed = inbox.clone();
    runtime.set_timing_sink(Arc::new(move |r: OpRecord| {
        tracing::debug!(
            target: "saveslot::timing",
            kind = ?r.kind,
            ms = r.elapsed.as_secs_f64() * 1000.0,
            ok = r.ok,
        );
        let mut inbox = filed.lock().unwrap_or_else(|e| e.into_inner());
        inbox.pending.push(r);
        if let Some(bell) = inbox.bell.take() {
            let _ = bell.send(());
        }
    }));
    let view = cx.new(|cx| OpLogView {
        log: OpLog::default(),
        _drain: cx.spawn(async move |this, cx| {
            loop {
                let (taken, wait) = {
                    let mut inbox = inbox.lock().unwrap_or_else(|e| e.into_inner());
                    let taken = std::mem::take(&mut inbox.pending);
                    let wait = taken.is_empty().then(|| {
                        let (tx, rx) = oneshot::channel();
                        inbox.bell = Some(tx);
                        rx
                    });
                    (taken, wait)
                };
                if let Some(rx) = wait {
                    if rx.await.is_err() {
                        break;
                    }
                    continue;
                }
                let alive = this.update(cx, |v: &mut OpLogView, cx| {
                    for r in taken {
                        v.log.push(r);
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }),
    });
    cx.set_global(GlobalOpLog(view));
}

fn kind_label(kind: OpKind) -> String {
    match kind {
        OpKind::Connect => t!("op-connect"),
        OpKind::Ping => t!("op-ping"),
        OpKind::Statement => t!("op-statement"),
        OpKind::Query => t!("op-query"),
        OpKind::PageFetch => t!("op-page-fetch"),
        OpKind::ApplyChanges => t!("op-apply-changes"),
        OpKind::SchemaChange => t!("op-schema-change"),
        OpKind::SchemaLoad => t!("op-schema-load"),
        OpKind::Stream => t!("op-stream"),
        OpKind::Load => t!("op-load"),
        OpKind::SqliteJob => t!("op-sqlite-job"),
    }
}

/// The status bar text for `r`: `Page fetch · 42 ms`.
fn status_text(r: &OpRecord) -> String {
    format!("{} · {}", kind_label(r.kind), duration_label(r.elapsed))
}

fn clock(r: &OpRecord) -> String {
    chrono::DateTime::<chrono::Local>::from(r.finished)
        .format("%H:%M:%S")
        .to_string()
}

impl OpLogView {
    /// The app-wide log, when [`install`] has run.
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalOpLog>().map(|g| g.0.clone())
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.log.clear();
        cx.notify();
    }

    #[cfg(test)]
    pub fn entries_for_test(&self) -> Vec<(OpKind, Option<String>, bool, bool)> {
        self.log
            .newest_first()
            .map(|r| {
                (
                    r.kind,
                    r.target.as_deref().map(str::to_owned),
                    r.ok,
                    r.background,
                )
            })
            .collect()
    }

    #[cfg(test)]
    pub fn status_text_for_test(&self) -> Option<String> {
        self.log.latest_foreground().map(status_text)
    }

    fn render_list(&self, this: Entity<Self>, cx: &App) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        let (muted, yellow, danger) = (theme.muted_foreground, theme.yellow, theme.danger);
        let rows = self.log.newest_first().enumerate().map(|(i, r)| {
            let color = if !r.ok {
                Some(danger)
            } else if r.elapsed >= SLOW {
                Some(yellow)
            } else if r.background {
                Some(muted)
            } else {
                None
            };
            h_flex()
                .id(("op-row", i))
                .gap(px(10.))
                .py(px(2.))
                .when_some(color, |el, c| el.text_color(c))
                .child(div().w(px(56.)).flex_shrink_0().child(clock(r)))
                .child(
                    h_flex()
                        .w(px(120.))
                        .flex_shrink_0()
                        .gap(px(4.))
                        .when(!r.ok, |el| el.child(Icon::new(IconName::CircleX).size_3()))
                        .child(kind_label(r.kind)),
                )
                .child(
                    div()
                        .w(px(110.))
                        .flex_shrink_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(SharedString::from(r.connection.to_string())),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(r.target.as_deref().unwrap_or("").to_owned()),
                )
                .child(
                    div()
                        .w(px(56.))
                        .flex_shrink_0()
                        .text_right()
                        .child(duration_label(r.elapsed)),
                )
        });
        v_flex()
            .w(px(520.))
            .gap(px(6.))
            .text_size(crate::ui::text::XS)
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(t!("op-log-title")),
                    )
                    .child(
                        Button::new("op-log-clear")
                            .ghost()
                            .xsmall()
                            .label(t!("op-log-clear"))
                            .on_click(move |_, _, cx| this.update(cx, |v, cx| v.clear(cx))),
                    ),
            )
            .when(self.log.is_empty(), |el| {
                el.child(div().text_color(muted).child(t!("op-log-empty")))
            })
            .child(
                v_flex()
                    .id("op-log-rows")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }
}

impl Render for OpLogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(latest) = self.log.latest_foreground() else {
            return div().into_any_element();
        };
        let this = cx.entity();
        Popover::new("op-log")
            .anchor(gpui_kit::Anchor::BottomRight)
            .trigger(
                Button::new("op-log-item")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Clock)
                    .label(status_text(latest))
                    .tooltip(t!("op-log-tip")),
            )
            .content(move |_, _, cx| {
                let view = this.clone();
                this.read(cx).render_list(view, cx)
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn the_status_text_names_the_operation_and_its_time() {
        let r = OpRecord {
            kind: OpKind::PageFetch,
            connection: "c".into(),
            target: None,
            finished: SystemTime::UNIX_EPOCH,
            elapsed: Duration::from_millis(42),
            ok: true,
            background: false,
        };
        assert_eq!(status_text(&r), "Page fetch · 42 ms");
    }
}
