//! The shortcut overlay and the About dialog.

use std::collections::BTreeMap;

use gpui_kit::component::button::Button;
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _,
    Window, div, px,
};

use crate::keymap::{Binding, DEFAULT_BINDINGS, context_title, display_keys};
use crate::state::AppState;

/// Default bindings grouped by context, in table order. The overlay is built from the same table
/// that registers the keys, so it cannot drift from what actually works.
pub fn grouped(bindings: &[Binding]) -> Vec<(&'static str, Vec<(String, &'static str)>)> {
    let mut order: Vec<&'static str> = Vec::new();
    let mut map: BTreeMap<&'static str, Vec<(String, &'static str)>> = BTreeMap::new();
    for b in bindings {
        let title = context_title(b.context);
        if !order.contains(&title) {
            order.push(title);
        }
        let list = map.entry(title).or_default();
        // The same action on two chords is one row: "Enter / F2".
        match list.iter_mut().find(|(_, h)| *h == b.help) {
            Some((keys, _)) => {
                keys.push_str(" / ");
                keys.push_str(&display_keys(b.keys));
            }
            None => list.push((display_keys(b.keys), b.help)),
        }
    }
    order
        .into_iter()
        .filter_map(|t| map.remove(t).map(|v| (t, v)))
        .collect()
}

pub fn open_shortcuts(window: &mut Window, cx: &mut gpui_kit::App) {
    let groups = grouped(DEFAULT_BINDINGS);
    let custom: Vec<(String, String)> = cx
        .global::<AppState>()
        .settings
        .user
        .keybindings
        .iter()
        .map(|(k, v)| (display_keys(k), v.clone()))
        .collect();
    window.open_dialog(cx, move |d, _, cx| {
        let muted = cx.theme().muted_foreground;
        let mut list = v_flex()
            .id("shortcut-list")
            .gap_3()
            .max_h(px(460.))
            .overflow_y_scroll();
        for (title, rows) in &groups {
            list = list.child(
                v_flex()
                    .gap_1()
                    .child(Label::new(*title).text_color(muted))
                    .children(rows.iter().map(|(keys, help)| {
                        h_flex()
                            .gap_3()
                            .child(div().w(px(220.)).child(Label::new(keys.clone())))
                            .child(Label::new(*help))
                    })),
            );
        }
        if !custom.is_empty() {
            list = list.child(
                v_flex()
                    .gap_1()
                    .child(Label::new("Your overrides (settings.toml)").text_color(muted))
                    .children(custom.iter().map(|(keys, action)| {
                        h_flex()
                            .gap_3()
                            .child(div().w(px(220.)).child(Label::new(keys.clone())))
                            .child(Label::new(action.clone()))
                    })),
            );
        }
        d.title("Keyboard shortcuts").width(px(620.)).child(list)
    });
}

/// `0.1.0-beta.1 (abc1234def, 2026-12-04)`.
pub fn version_line() -> String {
    format!(
        "{} ({}, {})",
        env!("CARGO_PKG_VERSION"),
        env!("SAVESLOT_GIT_HASH"),
        env!("SAVESLOT_BUILD_DATE")
    )
}

/// `linux x86_64`.
pub fn platform_line() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Open the issue form with the version and platform filled in (and nothing else).
pub fn report_bug(cx: &mut gpui_kit::App) {
    cx.open_url(&saveslot_core::bug_report_url(
        &version_line(),
        &platform_line(),
    ));
}

pub fn open_about(window: &mut Window, cx: &mut gpui_kit::App) {
    window.open_dialog(cx, move |d, _, cx| {
        let muted = cx.theme().muted_foreground;
        d.title("About SaveSlot").width(px(460.)).child(
            v_flex()
                .gap_2()
                .child(crate::anim::art(
                    "about-splash",
                    crate::anim::Art::Splash,
                    4,
                ))
                .child(Label::new(format!("SaveSlot {}", version_line())))
                .child(
                    Label::new("A native database client for PostgreSQL and CockroachDB.")
                        .text_color(muted),
                )
                .child(Label::new("License: AGPL-3.0-only").text_color(muted))
                .child(
                    Label::new("Icons: Lucide (ISC license). Full notices: THIRD-PARTY-NOTICES.md")
                        .text_color(muted),
                )
                .child(
                    Button::new("about-report")
                        .small()
                        .label("Report a bug")
                        .on_click(|_, _, cx| report_bug(cx)),
                )
                .child(
                    Button::new("about-close")
                        .small()
                        .label("Close")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_binding_appears_in_the_overlay() {
        let groups = grouped(DEFAULT_BINDINGS);
        let shown: usize = groups
            .iter()
            .map(|(_, rows)| {
                rows.iter()
                    .map(|(k, _)| k.matches(" / ").count() + 1)
                    .sum::<usize>()
            })
            .sum();
        assert_eq!(shown, DEFAULT_BINDINGS.len());
        for b in DEFAULT_BINDINGS {
            assert!(!b.help.is_empty(), "{} needs help text", b.action);
        }
    }

    #[test]
    fn two_chords_for_one_action_share_a_row() {
        let rows = &grouped(DEFAULT_BINDINGS)
            .into_iter()
            .find(|(t, _)| *t == "Data grid")
            .unwrap()
            .1;
        let edit = rows.iter().find(|(_, h)| *h == "Edit the cell").unwrap();
        assert_eq!(edit.0, "Enter / F2");
    }
}
