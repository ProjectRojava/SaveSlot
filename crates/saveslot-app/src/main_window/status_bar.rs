//! The main window status bar: where you are connected and how that connection is doing on the
//! left, then what needs your attention (open transactions, unapplied changes, read-only),
//! SaveSlot's own memory and CPU, and the background work on the right.
//!
//! Only the environment and the things that need attention are coloured; everything else is
//! muted text on a faint tint of the database's brand colour (ADR-088), so the bar is calm until
//! something matters. Every item has a tooltip saying what
//! it means, and the attention items take you to the tab they are about.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, hsla, px, rems,
};
use saveslot_core::timing::duration_label;
use saveslot_core::{Capabilities, EnvTag, TlsState};
use saveslot_store::Head;

use super::MainWindow;
use crate::actions::Reconnect;
use crate::anim::Art;
use crate::engine_icon::{EngineIcon, brand_bar, brand_color};
use crate::i18n::t;
use crate::resources::ResourceMonitor;
use crate::task_manager::TaskManager;
use crate::theme::{env_color, is_dark};
use crate::ui;

/// How a round trip to the server feels: drives the colour of the connection dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Speed {
    Fast,
    Fair,
    Slow,
}

fn speed(latency: Duration) -> Speed {
    match latency.as_millis() {
        0..150 => Speed::Fast,
        150..500 => Speed::Fair,
        _ => Speed::Slow,
    }
}

/// The environment's name as the bar shows it; a custom colour has none and shows the
/// connection's name instead.
fn env_title(tag: EnvTag) -> Option<&'static str> {
    match tag {
        EnvTag::None | EnvTag::Custom(_) => None,
        EnvTag::Dev => Some("DEVELOPMENT"),
        EnvTag::Staging => Some("STAGING"),
        EnvTag::Prod => Some("PRODUCTION"),
    }
}

/// Text on an environment colour. Those are pastel (light) in both modes, so it is dark, except on
/// high contrast.
fn ink_on(color: Hsla, cx: &App) -> Hsla {
    if crate::theme::is_high_contrast(cx) {
        return crate::theme::black_or_white_on(color);
    }
    hsla(color.h, 0.35, 0.12, 1.)
}

/// A muted status item: icon and text.
fn item(id: impl Into<ElementId>, icon: IconName, text: impl Into<SharedString>) -> Stateful<Div> {
    item_with(id, Icon::new(icon).size_3(), text)
}

/// [`item`] with an icon that brings its own size and colours.
fn item_with(
    id: impl Into<ElementId>,
    icon: impl IntoElement,
    text: impl Into<SharedString>,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_shrink_0()
        .h_full()
        .px(px(6.))
        .gap(px(5.))
        .child(icon)
        .child(text.into())
}

/// Hover style and pointer for an item that does something when clicked.
fn clickable(el: Stateful<Div>, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().list_hover;
    el.cursor_pointer().hover(move |s| s.bg(hover))
}

/// A tinted pill for something that needs attention.
fn pill(
    id: impl Into<ElementId>,
    icon: IconName,
    text: impl Into<SharedString>,
    color: Hsla,
    cx: &App,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_shrink_0()
        .h(px(18.))
        .px(px(7.))
        .gap(px(5.))
        .rounded_full()
        .bg(crate::theme::tint(color, 0.16, cx))
        .border_1()
        .border_color(crate::theme::edge(color, 0.35, cx))
        .text_color(color)
        .font_weight(FontWeight::MEDIUM)
        .child(Icon::new(icon).size_3())
        .child(text.into())
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

fn dot(color: Hsla) -> Div {
    div().flex_shrink_0().size(px(7.)).rounded_full().bg(color)
}

fn rule(cx: &App) -> Div {
    div()
        .flex_shrink_0()
        .w(px(1.))
        .h(px(12.))
        .mx(px(2.))
        .bg(cx.theme().border)
}

/// The bar's box and type: SaveSlot's own words (*Connected*, counts, durations) take the label
/// font in the pixel themes. Data (the server version, user, database, file and profile names, the
/// Recent actions item) is set back to the UI font where it is built, with `ui::data_font`.
pub(super) fn status_bar_frame(cx: &App) -> Stateful<Div> {
    ui::label_font(
        h_flex()
            .id("status-bar")
            .w_full()
            .flex_shrink_0()
            .h(ui::FOOTER_HEIGHT)
            .pr(px(4.))
            .gap(px(2.))
            .text_size(ui::text::XS),
        cx,
    )
}

impl MainWindow {
    /// The engine and the server's version, or that it is a folder and the dialect of its files.
    pub(crate) fn server_label(&self, cx: &App) -> String {
        let c = self.conns.read(cx);
        let info = c.session.info();
        if !c.runs_statements() {
            return t!("status-ddl-folder", dialect = info.engine.display_name());
        }
        format!("{} {}", info.engine.display_name(), info.server_version)
    }

    /// [`server_label`](Self::server_label) as the bar shows it.
    pub(super) fn server_item(&self, cx: &App) -> Stateful<Div> {
        let c = self.conns.read(cx);
        let info = c.session.info().clone();
        // A folder has no version to tell; where it is says more.
        let about = if c.runs_statements() {
            info.version_string.clone()
        } else {
            c.profile.summary()
        };
        let item = item_with(
            "status-server",
            EngineIcon::new(info.engine, rems(0.75)),
            self.server_label(cx),
        )
        .debug_selector(|| "status-server".into())
        .tooltip(tip(about));
        ui::data_font(item, cx)
    }

    /// What the environment block says when pointed at.
    pub(crate) fn env_tip(&self, cx: &App) -> String {
        let c = self.conns.read(cx);
        // Nothing is applied to a data source without a server, so nothing is confirmed.
        if c.profile.color == EnvTag::Prod && c.runs_statements() {
            t!("status-env-prod-tip")
        } else {
            t!("status-env-tip", name = c.profile.name.clone())
        }
    }

    /// "2 not read", for a DDL folder with something missing.
    pub(crate) fn problems_label(&self, cx: &App) -> Option<String> {
        let count = self.conns.read(cx).unread_count();
        (count > 0).then(|| t!("ddl-folder-unread", count = count))
    }

    pub(super) fn render_status_bar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, border) = (theme.foreground, theme.border);
        let (bar, muted) = (theme.status_bar, theme.muted_foreground);
        let (green, yellow, danger) = (theme.green, theme.yellow, theme.danger);
        let dark = is_dark(cx);
        let c = self.conns.read(cx);
        let info = c.session.info().clone();
        let profile = c.profile.clone();
        let (lost, reconnecting, latency, sessions) =
            (c.lost, c.reconnecting, c.latency, c.session_count());
        // A DDL folder has no server whose health, sessions or operations could be shown.
        let runs = c.runs_statements();
        let network = info.capabilities.contains(Capabilities::NETWORK);
        let env = env_color(profile.color, cx);
        // The environment has the block and the top edge; the database has the background.
        let (tinted, quiet) = brand_color(info.engine, dark)
            .filter(|_| !crate::theme::is_high_contrast(cx))
            .map_or((bar, muted), |brand| brand_bar(brand, bar, muted, fg, dark));

        let mut left: Vec<AnyElement> = Vec::new();

        // Environment: a solid block at the very start, the one thing meant to be seen at a
        // glance (above all on production).
        if let Some(color) = env {
            let named = env_title(profile.color);
            let title = named
                .map(str::to_owned)
                .unwrap_or_else(|| profile.name.clone());
            let icon = match profile.color {
                EnvTag::Prod => IconName::ShieldAlert,
                EnvTag::Staging => IconName::FlaskConical,
                _ => IconName::Tag,
            };
            let tooltip = self.env_tip(cx);
            left.push(
                h_flex()
                    .id("status-env")
                    .flex_shrink_0()
                    .h_full()
                    .px(px(10.))
                    .gap(px(6.))
                    .bg(color)
                    .text_color(ink_on(color, cx))
                    .font_weight(FontWeight::SEMIBOLD)
                    // A custom colour shows the profile's name: data, not a label.
                    .when(named.is_none(), |el| ui::data_font(el, cx))
                    .child(Icon::new(icon).size_3())
                    .child(title)
                    .tooltip(tip(tooltip))
                    .into_any_element(),
            );
        }

        // Connection health: a coloured dot with the round trip, or what went wrong.
        let health = if reconnecting {
            item(
                "status-health",
                IconName::RefreshCw,
                t!("services-reconnecting"),
            )
            .text_color(yellow)
            .child(Spinner::new().xsmall())
            .tooltip(tip(t!("status-reconnecting-tip")))
        } else if lost {
            clickable(
                h_flex()
                    .id("status-health")
                    .flex_shrink_0()
                    .h_full()
                    .px(px(6.))
                    .gap(px(6.))
                    .text_color(danger)
                    .font_weight(FontWeight::MEDIUM)
                    .child(dot(danger))
                    .child(t!("status-disconnected")),
                cx,
            )
            .tooltip(tip(t!("status-disconnected-tip")))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(Reconnect), cx))
        } else if network {
            let (color, text) = match latency {
                Some(l) => (
                    match speed(l) {
                        Speed::Fast => green,
                        Speed::Fair => yellow,
                        Speed::Slow => danger,
                    },
                    duration_label(l),
                ),
                None => (green, t!("status-connected")),
            };
            let tooltip = match latency {
                Some(l) => t!("status-latency-tip", latency = duration_label(l)),
                None => t!("status-connected-tip"),
            };
            let conns = self.conns.clone();
            clickable(
                h_flex()
                    .id("status-health")
                    .flex_shrink_0()
                    .h_full()
                    .px(px(6.))
                    .gap(px(6.))
                    .child(dot(color))
                    .child(text),
                cx,
            )
            .tooltip(tip(tooltip))
            .on_click(move |_, _, cx| conns.update(cx, |c, cx| c.check_latency(cx)))
        } else {
            h_flex()
                .id("status-health")
                .flex_shrink_0()
                .h_full()
                .px(px(6.))
                .gap(px(6.))
                .child(dot(green))
                .child(t!("status-local-file"))
        };
        // A database in memory has neither a connection nor a file to report on.
        if runs && (network || lost || reconnecting || profile.file_path().is_some()) {
            left.push(
                health
                    .debug_selector(|| "status-health".into())
                    .into_any_element(),
            );
            left.push(rule(cx).into_any_element());
        }

        if let Some(label) = self.git_label(cx) {
            let tooltip = crate::workspace_state::current(cx)
                .and_then(|w| w.read(cx).git_problem().map(str::to_owned))
                .map_or_else(
                    || t!("status-git-tip"),
                    |why| t!("status-git-problem-tip", why = why),
                );
            left.push(
                item("status-git", IconName::GitCompare, label)
                    .tooltip(tip(tooltip))
                    .into_any_element(),
            );
        }

        // Server, then who and where, then how the connection is protected.
        left.push(self.server_item(cx).into_any_element());
        if let Some(text) = self.problems_label(cx) {
            left.push(
                clickable(item("status-problems", IconName::TriangleAlert, text), cx)
                    .debug_selector(|| "status-problems".into())
                    .text_color(yellow)
                    .tooltip(tip(t!("status-problems-tip")))
                    .on_click(cx.listener(|this, _, window, cx| this.open_problems(window, cx)))
                    .into_any_element(),
            );
        }
        if network {
            left.push(
                item(
                    "status-user",
                    IconName::User,
                    format!("{}@{}", info.current_user, info.current_database),
                )
                .map(|el| ui::data_font(el, cx))
                .tooltip(tip(t!(
                    "status-user-tip",
                    user = info.current_user.clone(),
                    database = info.current_database.clone()
                )))
                .into_any_element(),
            );
            let (icon, color, text, tooltip) = match info.tls {
                TlsState::Verified => (
                    IconName::ShieldCheck,
                    green,
                    t!("status-tls-verified"),
                    t!("status-tls-verified-tip"),
                ),
                TlsState::Unverified => (
                    IconName::ShieldAlert,
                    yellow,
                    t!("status-tls-unverified"),
                    t!("status-tls-unverified-tip"),
                ),
                TlsState::Off => (
                    IconName::ShieldOff,
                    danger,
                    t!("status-tls-off"),
                    t!("status-tls-off-tip"),
                ),
            };
            left.push(
                h_flex()
                    .id("status-tls")
                    .flex_shrink_0()
                    .h_full()
                    .px(px(6.))
                    .gap(px(5.))
                    .child(Icon::new(icon).size_3().text_color(color))
                    .child(text)
                    .tooltip(tip(tooltip))
                    .into_any_element(),
            );
        } else if runs {
            left.push(
                ui::data_font(
                    item("status-file", IconName::Database, profile.summary())
                        .debug_selector(|| "status-file".into()),
                    cx,
                )
                .into_any_element(),
            );
        }

        let mut right: Vec<AnyElement> = Vec::new();

        // Attention: open transactions and unapplied edits anywhere in the window. Clicking
        // goes to the first tab concerned.
        let open_tx: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| t.query_view().is_some_and(|q| q.read(cx).tx_open()))
            .map(|(ix, _)| ix)
            .collect();
        if let Some(&first) = open_tx.first() {
            right.push(
                pill(
                    "status-tx",
                    IconName::ArrowRightLeft,
                    t!("status-transactions", count = open_tx.len()),
                    yellow,
                    cx,
                )
                .cursor_pointer()
                .tooltip(tip(t!("status-transactions-tip")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_active(first);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        let pending: Vec<(usize, usize)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, t)| {
                let n = t
                    .table_view()
                    .map_or(0, |v| v.read(cx).data.read(cx).pending_count(cx))
                    + t.query_view()
                        .map_or(0, |q| q.read(cx).pending_result_changes(cx));
                (ix, n)
            })
            .filter(|(_, n)| *n > 0)
            .collect();
        if let Some(&(first, _)) = pending.first() {
            let total: usize = pending.iter().map(|(_, n)| n).sum();
            right.push(
                pill(
                    "status-pending",
                    IconName::PencilLine,
                    t!("status-pending", count = total),
                    yellow,
                    cx,
                )
                .cursor_pointer()
                .tooltip(tip(t!("status-pending-tip")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_active(first);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }
        if info.read_only && runs {
            right.push(
                pill(
                    "status-read-only",
                    IconName::Lock,
                    t!("main-window-read-only"),
                    quiet,
                    cx,
                )
                .debug_selector(|| "status-read-only".into())
                .tooltip(tip(t!("status-read-only-tip")))
                .into_any_element(),
            );
        }
        if !right.is_empty() {
            right.push(rule(cx).into_any_element());
        }

        // How long the last database operation took (ADR-079), and the recent ones on click.
        if runs && let Some(log) = crate::op_log::OpLogView::global(cx) {
            right.push(log.into_any_element());
        }
        // SaveSlot's own memory and CPU (its own view, notified when a sample changes).
        right.push(
            h_flex()
                .h_full()
                .text_color(quiet)
                .child(ResourceMonitor::global(cx))
                .into_any_element(),
        );

        // Background work and sessions.
        let (active, total_tasks, fraction) = {
            let t = TaskManager::global(cx).read(cx);
            (t.active(), t.tasks().len(), t.aggregate_fraction())
        };
        if active > 0 {
            // Data on the move: the syncing animation beside the count (ADR-057).
            right.push(crate::anim::art("tasks-syncing", Art::Syncing, 1).into_any_element());
        }
        if total_tasks > 0 {
            right.push(
                Button::new("tasks")
                    .ghost()
                    .xsmall()
                    .when(active == 0, |b| b.icon(IconName::ListTodo))
                    .label(if active > 0 {
                        let pct = fraction
                            .map(|f| format!(", {:.0}%", f * 100.0))
                            .unwrap_or_default();
                        format!("{}{pct}", t!("tasks-status-bar", count = active))
                    } else {
                        t!("tasks-status-bar-idle")
                    })
                    .tooltip(t!("status-tasks-tip"))
                    .on_click(|_, window, cx| crate::task_list::open_task_list(window, cx))
                    .into_any_element(),
            );
        }
        if runs {
            right.push({
                let (conns, ws) = (self.conns.clone(), cx.entity().downgrade());
                Button::new("services")
                    .debug_selector(|| "services".into())
                    .ghost()
                    .xsmall()
                    .icon(IconName::Cable)
                    .label(t!("services-sessions", count = sessions))
                    .tooltip(t!("services-title"))
                    .on_click(move |_, window, cx| {
                        crate::services::open_services(conns.clone(), ws.clone(), window, cx)
                    })
                    .into_any_element()
            });
        }

        status_bar_frame(cx)
            .bg(tinted)
            .text_color(quiet)
            // The environment colour frames the bottom of the window, like the tab marker.
            .map(|el| match env {
                Some(tint) => el.border_t_2().border_color(tint),
                None => el.border_t_1().border_color(border),
            })
            .when(env.is_none(), |el| el.pl(px(4.)))
            .children(left)
            .child(ui::spacer())
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h_full()
                    .gap(px(6.))
                    .text_color(fg)
                    .children(right),
            )
    }
}

impl MainWindow {
    /// The workspace's branch (or the short id of a detached `HEAD`), or that Git cannot be read.
    pub(crate) fn git_label(&self, cx: &App) -> Option<String> {
        let workspace = crate::workspace_state::current(cx)?;
        let w = workspace.read(cx);
        if w.git_problem().is_some() {
            return Some(t!("status-git-problem"));
        }
        Some(match &w.git_status()?.head {
            Head::Branch(name) => name.clone(),
            Head::Detached(id) => id.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latency_speed_has_fast_fair_and_slow_bands() {
        assert_eq!(speed(Duration::from_millis(0)), Speed::Fast);
        assert_eq!(speed(Duration::from_millis(149)), Speed::Fast);
        assert_eq!(speed(Duration::from_millis(150)), Speed::Fair);
        assert_eq!(speed(Duration::from_millis(499)), Speed::Fair);
        assert_eq!(speed(Duration::from_millis(500)), Speed::Slow);
    }

    #[test]
    fn only_the_named_environments_have_a_title() {
        assert_eq!(env_title(EnvTag::Prod), Some("PRODUCTION"));
        assert_eq!(env_title(EnvTag::Staging), Some("STAGING"));
        assert_eq!(env_title(EnvTag::Dev), Some("DEVELOPMENT"));
        assert_eq!(env_title(EnvTag::None), None);
        assert_eq!(env_title(EnvTag::Custom([1, 2, 3])), None);
    }
}
