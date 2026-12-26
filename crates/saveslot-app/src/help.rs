//! The shortcut overlay and the About dialog.

use gpui_kit::component::button::Button;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Div, FontWeight, InteractiveElement as _, ParentElement as _, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use saveslot_core::keymap::{Area, Keys, Os, Source, Table};

use crate::i18n::t;
use crate::keymap::{area_title, table};
use crate::state::AppState;
use crate::ui;

/// The key caps of one shortcut, step by step: `Ctrl+K Ctrl+S` is two steps of two caps.
type Caps = Vec<Vec<String>>;

/// One row of the overlay: a command with its shortcuts.
#[derive(Clone)]
pub struct Shortcuts {
    pub keys: Vec<Caps>,
    pub help: String,
    /// The user's own, not the ones SaveSlot comes with.
    pub changed: bool,
}

/// The shortcuts in use grouped by area. The overlay is built from the same table that registers the
/// keys, so it cannot drift from what actually works.
pub fn grouped(table: &Table) -> Vec<(&'static str, Vec<Shortcuts>)> {
    Area::ALL
        .into_iter()
        .filter_map(|area| {
            let rows: Vec<Shortcuts> = table
                .rows()
                .iter()
                .filter(|r| r.area == area && !r.keys.is_empty())
                .filter_map(|r| {
                    let (_, help) = r.command.places.iter().find(|(a, _)| *a == area)?;
                    Some(Shortcuts {
                        keys: r.keys.iter().map(Keys::caps).collect(),
                        help: (*help).to_owned(),
                        changed: r.source == Source::User,
                    })
                })
                .collect();
            (!rows.is_empty()).then(|| (area_title(area), rows))
        })
        .collect()
}

/// One titled card of the overlay: keys and what they do.
type Section = (String, Vec<Shortcuts>);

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

/// The keys of one row: alternatives ("Enter or F2") side by side, each a run of caps.
fn keys_view(keys: &[Caps], cx: &App) -> Div {
    let mut row = h_flex().flex_shrink_0().gap(ui::space::XS).items_center();
    for (i, steps) in keys.iter().enumerate() {
        if i > 0 {
            row = row.child(ui::caption("or", cx).id(("or", i)));
        }
        for caps in steps {
            row = row.child(
                h_flex()
                    .gap(px(3.))
                    .children(caps.iter().map(|cap| key_cap(cap, cx))),
            );
        }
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
        .children(rows.iter().enumerate().map(|(i, row)| {
            h_flex()
                .id(("shortcut", i))
                .gap(ui::space::MD)
                .justify_between()
                .items_center()
                .px(ui::space::MD)
                .py(px(5.))
                .border_t_1()
                .border_color(theme.border.opacity(0.5))
                .child(
                    h_flex()
                        .min_w_0()
                        .gap(ui::space::SM)
                        .child(
                            div()
                                .min_w_0()
                                .text_size(ui::text::MD)
                                .child(row.help.clone()),
                        )
                        .when(row.changed, |el| {
                            el.child(ui::caption(t!("shortcuts-changed"), cx).id(("changed", i)))
                        }),
                )
                .child(keys_view(&row.keys, cx))
        }))
}

pub fn open_shortcuts(window: &mut Window, cx: &mut App) {
    let mut sections: Vec<Section> = grouped(table(cx))
        .into_iter()
        .map(|(title, rows)| (title.to_owned(), rows))
        .collect();
    let custom: Vec<Shortcuts> = cx
        .global::<AppState>()
        .settings
        .user
        .keybindings
        .iter()
        .map(|(k, v)| Shortcuts {
            keys: vec![
                Keys::parse(k, Os::current()).map_or_else(|_| vec![vec![k.clone()]], |k| k.caps()),
            ],
            help: v.clone(),
            changed: false,
        })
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
    use saveslot_core::keymap::{Entry, KeymapFile};

    use super::*;
    use crate::keymap::table_of;

    #[test]
    fn every_shortcut_appears_in_the_overlay() {
        let table = table_of(&KeymapFile::default());
        let shown: usize = grouped(&table)
            .iter()
            .flat_map(|(_, rows)| rows)
            .map(|r| r.keys.len())
            .sum();
        let all: usize = table.rows().iter().map(|r| r.keys.len()).sum();
        assert_eq!(shown, all);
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
        let edit = rows.iter().find(|r| r.help == "Edit the cell").unwrap();
        assert_eq!(edit.keys, [[["Enter"]], [["F2"]]]);
    }

    #[test]
    fn what_the_user_changed_is_marked_and_what_has_no_key_is_left_out() {
        let entry = |command, keys: &[&str]| Entry {
            command,
            area: Area::DataGrid,
            keys: keys
                .iter()
                .map(|k| Keys::parse(k, Os::current()).unwrap())
                .collect(),
        };
        let rows = grouped(&table_of(&KeymapFile {
            entries: vec![entry("EditCell", &["f4"]), entry("InsertRow", &[])],
            ..KeymapFile::default()
        }));
        let rows: Vec<&Shortcuts> = rows.iter().flat_map(|(_, rows)| rows).collect();
        let changed: Vec<&str> = rows
            .iter()
            .filter(|r| r.changed)
            .map(|r| r.help.as_str())
            .collect();
        assert_eq!(changed, ["Edit the cell"]);
        assert!(rows.iter().all(|r| r.help != "Insert a row"));
    }
}
