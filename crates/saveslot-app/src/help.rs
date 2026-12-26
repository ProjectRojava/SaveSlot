//! The shortcut overlay and the About dialog.

use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, Div, FontWeight, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use saveslot_core::keymap::{Area, Table};

use crate::keymap::{area_title, display_keys, table};
use crate::state::AppState;
use crate::ui;

/// The shortcuts in use grouped by area. The overlay is built from the same table that registers the
/// keys, so it cannot drift from what actually works.
pub fn grouped(table: &Table) -> Vec<(&'static str, Vec<(String, &'static str)>)> {
    Area::ALL
        .into_iter()
        .filter_map(|area| {
            let rows: Vec<(String, &'static str)> = table
                .rows()
                .iter()
                .filter(|r| r.area == area && !r.keys.is_empty())
                .filter_map(|r| {
                    let (_, help) = r.command.places.iter().find(|(a, _)| *a == area)?;
                    // Several shortcuts are one row: "Enter / F2".
                    let keys: Vec<String> = r.keys.iter().map(ToString::to_string).collect();
                    Some((keys.join(" / "), *help))
                })
                .collect();
            (!rows.is_empty()).then(|| (area_title(area), rows))
        })
        .collect()
}

/// One titled card of the overlay: keys and what they do.
type Section = (String, Vec<(String, String)>);

/// The key caps of one chord: `Ctrl+Shift+N` → `Ctrl`, `Shift`, `N`. A chord on the `+` or `-`
/// key cannot be told apart once joined, so it stays in one cap.
fn caps(chord: &str) -> Vec<&str> {
    let parts: Vec<&str> = chord.split('+').collect();
    if parts.iter().any(|p| p.is_empty()) {
        vec![chord]
    } else {
        parts
    }
}

/// Split the cards, in order, into two columns of about the same height. Returns how many go in
/// the left one.
fn left_column(rows: &[usize]) -> usize {
    // A card's title and padding are about as tall as two rows.
    let height = |r: &[usize]| r.iter().map(|n| n + 2).sum::<usize>();
    (0..=rows.len())
        .min_by_key(|&i| {
            let (left, right) = rows.split_at(i);
            height(left).max(height(right))
        })
        .unwrap_or(0)
}

fn key_cap(text: &str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .min_w(px(24.))
        .px(ui::space::XS)
        .py(px(1.))
        .flex()
        .justify_center()
        .rounded(px(5.))
        .border_1()
        .border_b_2()
        .border_color(theme.border)
        .bg(theme.secondary)
        .text_size(ui::text::SM)
        .text_color(theme.secondary_foreground)
        .child(text.to_owned())
}

/// The keys of one row: alternatives ("Enter / F2") side by side, each a run of caps.
fn keys_view(keys: &str, cx: &App) -> Div {
    let mut row = h_flex().flex_shrink_0().gap(ui::space::XS).items_center();
    for (i, chord) in keys.split(" / ").enumerate() {
        if i > 0 {
            row = row.child(ui::caption("or", cx).id(("or", i)));
        }
        let mut group = h_flex().gap(px(3.));
        for cap in caps(chord) {
            group = group.child(key_cap(cap, cx));
        }
        row = row.child(group);
    }
    row
}

fn section_card((title, rows): &Section, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    v_flex()
        .id(SharedString::from(title.clone()))
        .border_1()
        .border_color(theme.border)
        .rounded(ui::RADIUS)
        .overflow_hidden()
        .child(
            div()
                .px(ui::space::MD)
                .py(ui::space::SM)
                .bg(theme.secondary.opacity(0.6))
                .text_size(ui::text::SM)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.primary)
                .child(title.clone()),
        )
        .children(rows.iter().enumerate().map(|(i, (keys, help))| {
            h_flex()
                .id(("shortcut", i))
                .gap(ui::space::MD)
                .justify_between()
                .items_center()
                .px(ui::space::MD)
                .py(px(5.))
                .border_t_1()
                .border_color(theme.border.opacity(0.5))
                .child(div().min_w_0().text_size(ui::text::MD).child(help.clone()))
                .child(keys_view(keys, cx))
        }))
}

pub fn open_shortcuts(window: &mut Window, cx: &mut App) {
    let mut sections: Vec<Section> = grouped(table(cx))
        .into_iter()
        .map(|(title, rows)| {
            let rows = rows
                .into_iter()
                .map(|(keys, help)| (keys, help.to_owned()))
                .collect();
            (title.to_owned(), rows)
        })
        .collect();
    let custom: Vec<(String, String)> = cx
        .global::<AppState>()
        .settings
        .user
        .keybindings
        .iter()
        .map(|(k, v)| (display_keys(k), v.clone()))
        .collect();
    if !custom.is_empty() {
        sections.push(("Your overrides (settings.toml)".to_owned(), custom));
    }
    let split = left_column(&sections.iter().map(|s| s.1.len()).collect::<Vec<_>>());
    window.open_dialog(cx, move |d, window, cx| {
        let viewport = window.viewport_size();
        let (left, right) = sections.split_at(split);
        let column = |cards: &[Section]| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(ui::space::MD)
                .children(cards.iter().map(|c| section_card(c, cx)))
        };
        d.title("Keyboard shortcuts")
            .width(px(880.).min(viewport.width - px(48.)))
            .child(
                div()
                    .id("shortcut-list")
                    .max_h((viewport.height - px(200.)).max(px(240.)))
                    .overflow_y_scroll()
                    .child(
                        h_flex()
                            .items_start()
                            .gap(ui::space::MD)
                            .child(column(left))
                            .child(column(right)),
                    ),
            )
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
                        .with_variant(crate::ui::destructive(cx))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
        )
    });
}

#[cfg(test)]
mod tests {
    use saveslot_core::keymap::KeymapFile;

    use super::*;
    use crate::keymap::table_of;

    #[test]
    fn every_shortcut_appears_in_the_overlay() {
        let table = table_of(&KeymapFile::default());
        let shown: usize = grouped(&table)
            .iter()
            .flat_map(|(_, rows)| rows)
            .map(|(k, _)| k.matches(" / ").count() + 1)
            .sum();
        let all: usize = table.rows().iter().map(|r| r.keys.len()).sum();
        assert_eq!(shown, all);
    }

    #[test]
    fn a_chord_is_drawn_as_one_cap_per_key() {
        assert_eq!(caps("Ctrl+Shift+N"), ["Ctrl", "Shift", "N"]);
        assert_eq!(caps("Ctrl+/"), ["Ctrl", "/"]);
        assert_eq!(caps("Ctrl++"), ["Ctrl++"]);
    }

    #[test]
    fn the_cards_are_split_into_columns_of_similar_height() {
        assert_eq!(left_column(&[5, 5, 5, 5]), 2);
        assert_eq!(left_column(&[20, 2, 2, 2]), 1);
        assert_eq!(left_column(&[]), 0);
    }

    #[test]
    fn two_chords_for_one_action_share_a_row() {
        let rows = &grouped(&table_of(&KeymapFile::default()))
            .into_iter()
            .find(|(t, _)| *t == "Data grid")
            .unwrap()
            .1;
        let edit = rows.iter().find(|(_, h)| *h == "Edit the cell").unwrap();
        assert_eq!(edit.0, "Enter / F2");
    }
}
