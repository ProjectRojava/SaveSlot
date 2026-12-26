//! The question the guard rails ask before a risky script runs (ADR-026): which statements, on
//! which data source (name and colour), and Run / dry run / Cancel. The answer goes back to the
//! query tab, which holds the script meanwhile.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Window,
    div, px,
};

use crate::query_tab::QueryTab;
use crate::theme::{env_color, env_label, is_dark};

/// Statements listed before "and N more".
const SHOWN: usize = 6;
/// Characters of a statement shown on one line.
const PREVIEW_CHARS: usize = 160;

struct GuardDialog {
    tab: Entity<QueryTab>,
}

fn one_line(sql: &str) -> String {
    let joined = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() > PREVIEW_CHARS {
        let cut: String = joined.chars().take(PREVIEW_CHARS).collect();
        format!("{cut}…")
    } else {
        joined
    }
}

impl Render for GuardDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let tab = self.tab.read(cx);
        let (name, tag) = tab.connection_label(cx);
        let Some(pending) = tab.pending_guard() else {
            return v_flex().p_2().child(Label::new("Nothing is waiting."));
        };
        let can_dry_run = pending.can_dry_run;
        let swatch = env_color(tag, is_dark(cx)).unwrap_or(muted);
        let mut list = v_flex().gap_1();
        for (i, f) in pending.findings.iter().take(SHOWN).enumerate() {
            list = list
                .child(
                    Label::new(format!("Statement {} {}", f.number, f.describe()))
                        .id(("finding", i))
                        .text_color(muted),
                )
                .child(Label::new(one_line(&f.sql)).id(("finding-sql", i)));
        }
        if pending.findings.len() > SHOWN {
            list = list.child(
                Label::new(format!("and {} more", pending.findings.len() - SHOWN))
                    .text_color(muted),
            );
        }
        let mut footer = h_flex().gap_2().items_center().child(div().flex_1()).child(
            Button::new("guard-cancel")
                .small()
                .label("Cancel")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.tab.update(cx, |t, cx| t.cancel_guarded_run(cx));
                    window.close_dialog(cx);
                })),
        );
        if can_dry_run {
            footer = footer.child(
                Button::new("guard-dry-run")
                    .small()
                    .label("Run in transaction and roll back")
                    .on_click(cx.listener(|this, _, window, cx| {
                        window.close_dialog(cx);
                        this.tab
                            .update(cx, |t, cx| t.confirm_guarded_run(true, window, cx));
                    })),
            );
        }
        footer = footer.child(
            Button::new("guard-run")
                .small()
                .primary()
                .label("Run")
                .on_click(cx.listener(|this, _, window, cx| {
                    window.close_dialog(cx);
                    this.tab
                        .update(cx, |t, cx| t.confirm_guarded_run(false, window, cx));
                })),
        );
        v_flex()
            .gap_2()
            .p_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().size(px(12.)).rounded_full().bg(swatch))
                    .child(Label::new(format!("{name} ({})", env_label(tag)))),
            )
            .child(Label::new("These statements need your OK before they run:").text_color(muted))
            .child(list)
            .child(footer)
    }
}

/// Ask about the script `tab` is holding back.
pub fn open(tab: Entity<QueryTab>, window: &mut Window, cx: &mut gpui_kit::App) {
    let view = cx.new(|_| GuardDialog { tab });
    window.open_dialog(cx, move |d, _, _| {
        d.title("Run these statements?")
            .width(px(640.))
            .child(view.clone())
    });
}
