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
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    px,
};
use std::time::Duration;

use saveslot_core::timing::{ActionTag, LogEntry, OpKind, OpLog, OpRecord, SLOW, duration_label};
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
    open: Open,
    _drain: Task<()>,
}

/// One log entry as tests see it.
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct TestEntry {
    pub action: Option<String>,
    /// Kind, target and step name of each kept step.
    pub steps: Vec<(OpKind, Option<String>, Option<String>)>,
    pub ok: bool,
    pub background: bool,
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
        open: Open::Newest,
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

/// Connect as a step of `tag`, returning a session tagged for the rest of the action (ADR-080).
/// For a session that outlives the action, use `SessionHandle::connect_in` and tag clones.
pub async fn connect_in(
    rt: &DriverRuntime,
    profile: &saveslot_core::ConnectionProfile,
    password: Option<saveslot_core::Secret>,
    tag: &ActionTag,
) -> Result<saveslot_pg::SessionHandle, saveslot_core::CoreError> {
    Ok(
        saveslot_pg::SessionHandle::connect_in(rt, profile, password, Some(tag))
            .await?
            .in_action(tag),
    )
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
        OpKind::EngineCall => t!("op-engine-call"),
    }
}

/// The status bar text for `e`: `Open public.orders · 412 ms`, or `Page fetch · 42 ms` for an
/// operation run outside any action.
fn status_text(e: &LogEntry) -> String {
    let name = e
        .action
        .as_deref()
        .map_or_else(|| kind_label(e.first().kind), str::to_owned);
    format!("{name} · {}", duration_label(e.total))
}

/// A step's name (*Read columns*), or its kind when the code that ran it gave none.
fn step_label(r: &OpRecord) -> String {
    r.step
        .as_deref()
        .map_or_else(|| kind_label(r.kind), str::to_owned)
}

/// The line under an action: `connection · 17:03:46 · 11 steps`.
fn meta_line(e: &LogEntry) -> String {
    format!(
        "{} · {} · {}",
        e.first().connection,
        clock(e),
        t!("op-steps", count = e.steps.len() + e.more)
    )
}

fn clock(e: &LogEntry) -> String {
    chrono::DateTime::<chrono::Local>::from(e.finished())
        .format("%H:%M:%S")
        .to_string()
}

/// Which action the popover shows split into its steps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    /// The newest action, whichever that is when the list is drawn.
    Newest,
    Id(u64),
    Closed,
}

impl OpLogView {
    /// The app-wide log, when [`install`] has run.
    pub fn global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<GlobalOpLog>().map(|g| g.0.clone())
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.log.clear();
        self.open = Open::Newest;
        cx.notify();
    }

    /// Each entry, newest first: the action's name (none for a single operation), its steps'
    /// kinds and targets, success, and whether it is a background operation.
    #[cfg(test)]
    pub fn entries_for_test(&self) -> Vec<TestEntry> {
        self.log
            .newest_first()
            .map(|e| TestEntry {
                action: e.action.as_deref().map(str::to_owned),
                steps: e
                    .steps
                    .iter()
                    .map(|r| {
                        (
                            r.kind,
                            r.target.as_deref().map(str::to_owned),
                            r.step.as_deref().map(str::to_owned),
                        )
                    })
                    .collect(),
                ok: e.ok,
                background: e.background,
            })
            .collect()
    }

    #[cfg(test)]
    pub fn status_text_for_test(&self) -> Option<String> {
        self.log.latest_foreground().map(status_text)
    }

    fn toggle(&mut self, id: u64, newest: bool, cx: &mut Context<Self>) {
        let shown = match self.open {
            Open::Newest => newest,
            Open::Id(open) => open == id,
            Open::Closed => false,
        };
        self.open = if shown { Open::Closed } else { Open::Id(id) };
        cx.notify();
    }

    /// The popover: each action as a run with its total, opened into splits whose bars show
    /// where the time went. `width` is what the window leaves for it.
    fn render_list(&self, this: Entity<Self>, width: gpui_kit::Pixels, cx: &App) -> gpui_kit::Div {
        let theme = cx.theme();
        let (muted, yellow, danger) = (theme.muted_foreground, theme.yellow, theme.danger);
        let (track, bar, border) = (theme.muted, theme.muted_foreground, theme.border);
        let mono = theme.mono_font_family.clone();
        let tint = |ok: bool, elapsed: Duration| {
            if !ok {
                Some(danger)
            } else if elapsed >= SLOW {
                Some(yellow)
            } else {
                None
            }
        };
        // A fixed time column keeps every figure in view however narrow the panel gets.
        let time = |d: Duration, ok: bool, strong: bool| {
            div()
                .w(px(64.))
                .flex_shrink_0()
                .text_right()
                .font_family(mono.clone())
                .when(strong, |el| {
                    el.text_size(crate::ui::text::MD)
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                })
                .when_some(tint(ok, d), |el, c| el.text_color(c))
                .child(duration_label(d))
        };
        let newest_action = self
            .log
            .newest_first()
            .find(|e| e.action.is_some())
            .map(|e| e.id);
        let mut rows: Vec<gpui_kit::AnyElement> = Vec::new();
        for (n, e) in self.log.newest_first().enumerate() {
            let id = e.id;
            let entry = v_flex()
                .id(("op-entry", id))
                .py(px(5.))
                .when(n > 0, |el| el.border_t_1().border_color(border));
            let Some(action) = e.action.as_deref() else {
                // A single operation: one line, grey when SaveSlot ran it on its own.
                let first = e.first();
                let what = match first.target.as_deref() {
                    Some(t) => format!("{} · {t}", step_label(first)),
                    None => step_label(first),
                };
                rows.push(
                    entry
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .pl(px(18.))
                                .when(e.background, |el| el.text_color(muted))
                                .when(!e.ok, |el| el.child(Icon::new(IconName::CircleX).size_3()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(what),
                                )
                                .child(div().flex_shrink_0().text_color(muted).child(format!(
                                    "{} · {}",
                                    first.connection,
                                    clock(e)
                                )))
                                .child(time(e.total, e.ok, false)),
                        )
                        .into_any_element(),
                );
                continue;
            };
            let newest = newest_action == Some(id);
            let expanded = match self.open {
                Open::Newest => newest,
                Open::Id(open) => open == id,
                Open::Closed => false,
            };
            let view = this.clone();
            let mut entry = entry
                .child(
                    h_flex()
                        .id(("op-row", id))
                        .gap(px(6.))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| view.update(cx, |v, cx| v.toggle(id, newest, cx)))
                        .child(
                            Icon::new(if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .size_3()
                            .text_color(muted),
                        )
                        .when(!e.ok, |el| {
                            el.child(Icon::new(IconName::CircleX).size_3().text_color(danger))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_size(crate::ui::text::SM)
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .child(action.to_owned()),
                        )
                        .child(time(e.total, e.ok, true)),
                )
                .child(
                    div()
                        .pl(px(18.))
                        .text_color(muted)
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(meta_line(e)),
                );
            if expanded {
                const TRACK: f32 = 120.;
                let splits = saveslot_core::timing::splits(e);
                for (k, (r, sp)) in e.steps.iter().zip(&splits).enumerate() {
                    let fill = if !r.ok {
                        danger
                    } else if sp.slowest {
                        yellow
                    } else {
                        bar
                    };
                    entry = entry.child(
                        h_flex()
                            .id(("op-step", id * 1000 + k as u64))
                            .gap(px(8.))
                            .pl(px(30.))
                            .pt(px(2.))
                            .child(
                                h_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(4.))
                                    .overflow_hidden()
                                    .when(!r.ok, |el| {
                                        el.child(
                                            Icon::new(IconName::CircleX)
                                                .size_3()
                                                .text_color(danger),
                                        )
                                    })
                                    .child(
                                        crate::ui::label_font(div().flex_shrink_0(), cx)
                                            .child(step_label(r)),
                                    )
                                    .when_some(r.target.as_deref(), |el, t| {
                                        el.child(
                                            div()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_color(muted)
                                                .child(t.to_owned()),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(TRACK))
                                    .h(px(6.))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(track)
                                    .child(
                                        div()
                                            .h_full()
                                            .rounded_full()
                                            .bg(fill)
                                            // A sliver stays visible for the quickest steps.
                                            .w(px((sp.share * TRACK).max(2.))),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(56.))
                                    .flex_shrink_0()
                                    .text_color(yellow)
                                    .when(sp.slowest, |el| el.child(t!("op-slowest"))),
                            )
                            .child(time(r.elapsed, r.ok, false)),
                    );
                }
                if e.more > 0 {
                    entry = entry.child(
                        div()
                            .pl(px(30.))
                            .pt(px(2.))
                            .text_color(muted)
                            .child(t!("op-more", count = e.more)),
                    );
                }
            }
            rows.push(entry.into_any_element());
        }
        // Object names and sentences: the UI font, though the bar it opens from has the label
        // font. The title and the Clear button set the label font back.
        crate::ui::data_font(v_flex(), cx)
            .w(width)
            .gap(px(4.))
            .text_size(crate::ui::text::XS)
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        crate::ui::label_font(div(), cx)
                            .text_size(crate::ui::text::SM)
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(t!("op-log-title")),
                    )
                    .child(
                        Button::new("op-log-clear")
                            .xsmall()
                            .map(|b| crate::ui::label_font(b, cx))
                            .label(t!("op-log-clear"))
                            .with_variant(crate::ui::destructive(cx))
                            .on_click(move |_, _, cx| this.update(cx, |v, cx| v.clear(cx))),
                    ),
            )
            .when(self.log.is_empty(), |el| {
                el.child(div().text_color(muted).child(t!("op-log-empty")))
            })
            .child(
                v_flex()
                    .id("op-log-rows")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .children(rows),
            )
    }

    /// The popover's content, for reading its style.
    #[cfg(test)]
    pub fn list_for_test(&self, this: Entity<Self>, cx: &App) -> gpui_kit::Div {
        self.render_list(this, px(560.), cx)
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
                    // It names the object the operation was on.
                    .map(|b| crate::ui::data_font(b, cx))
                    .icon(IconName::Clock)
                    .label(status_text(latest))
                    .tooltip(t!("op-log-tip")),
            )
            .content(move |_, window, cx| {
                let view = this.clone();
                // The popover keeps to the window; its content must fit too, padding included.
                let room = window.viewport_size().width - px(48.);
                let width = px(560.).min(room).max(px(280.));
                this.read(cx).render_list(view, width, cx)
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn rec(kind: OpKind, ms: u64, action: Option<&ActionTag>) -> OpRecord {
        OpRecord {
            kind,
            connection: "c".into(),
            target: None,
            finished: SystemTime::UNIX_EPOCH,
            elapsed: Duration::from_millis(ms),
            ok: true,
            background: false,
            action: action.cloned(),
            step: None,
        }
    }

    #[test]
    fn the_status_text_names_a_single_operation_and_its_time() {
        let mut log = OpLog::default();
        log.push(rec(OpKind::PageFetch, 42, None));
        let e = log.latest_foreground().expect("an entry");
        assert_eq!(status_text(e), "Page fetch · 42 ms");
    }

    #[test]
    fn the_status_text_of_an_action_is_its_name_and_total() {
        let mut log = OpLog::default();
        let tag = ActionTag::new("Open public.orders");
        log.push(rec(OpKind::Connect, 180, Some(&tag)));
        log.push(rec(OpKind::PageFetch, 85, Some(&tag)));
        let e = log.latest_foreground().expect("an entry");
        assert_eq!(status_text(e), "Open public.orders · 265 ms");
    }

    #[test]
    fn a_step_reads_as_its_name_or_its_kind() {
        let named = OpRecord {
            step: Some("Read columns".into()),
            ..rec(OpKind::Query, 5, None)
        };
        assert_eq!(step_label(&named), "Read columns");
        assert_eq!(step_label(&rec(OpKind::SchemaLoad, 5, None)), "Schema load");
    }

    #[test]
    fn the_meta_line_counts_kept_and_dropped_steps() {
        let mut log = OpLog::default();
        let tag = ActionTag::new("Open public.orders");
        log.push(rec(OpKind::Connect, 1, Some(&tag)));
        log.push(rec(OpKind::Query, 1, Some(&tag)));
        let e = log.latest_foreground().expect("an entry");
        assert!(meta_line(e).starts_with("c · "), "{}", meta_line(e));
        assert!(meta_line(e).ends_with(" · 2 steps"), "{}", meta_line(e));
    }
}
