//! Shared cell rendering.

use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement as _, SharedString, Styled as _, div, px,
};
use saveslot_core::{Cell, ColumnFormat, TypeClass, display_value};

/// How a cell relates to the pending change set (tinting, design §10).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum EditState {
    #[default]
    Normal,
    /// Edited: amber.
    Modified,
    /// In a new row: green.
    Inserted,
    /// Row marked for deletion: red, struck through.
    Deleted,
    /// The last apply failed on this change.
    Error(SharedString),
}

/// A cell ready to draw: the display string is computed once, when the page arrives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridCell {
    pub text: SharedString,
    pub is_null: bool,
    pub right: bool,
}

/// Display cells of a row; `formats` are the columns' display formats (Phase 12i), if any.
pub fn build_cells(
    row: &[Cell],
    classes: &[TypeClass],
    formats: &[Option<ColumnFormat>],
) -> Vec<GridCell> {
    row.iter()
        .enumerate()
        .map(|(i, c)| {
            grid_cell(
                c,
                classes.get(i).copied().unwrap_or(TypeClass::Other),
                formats.get(i).and_then(Option::as_ref),
            )
        })
        .collect()
}

/// One display cell, `format` applied.
pub fn grid_cell(c: &Cell, class: TypeClass, format: Option<&ColumnFormat>) -> GridCell {
    let d = display_value(c, class);
    let text = match (c.as_str(), format) {
        (Some(raw), Some(f)) => f.apply(raw, class, &local_offset).unwrap_or(d.text),
        _ => d.text,
    };
    GridCell {
        text: text.into(),
        is_null: d.is_null,
        right: d.right,
    }
}

/// This computer's UTC offset at `t` (it changes with daylight saving time).
fn local_offset(t: chrono::DateTime<chrono::Utc>) -> chrono::FixedOffset {
    use chrono::{Offset as _, TimeZone as _};
    chrono::Local.offset_from_utc_datetime(&t.naive_utc()).fix()
}

/// Draw one cell. NULL is a dimmed italic badge, distinct from the empty string.
pub fn render_cell(cell: &GridCell, edit: &EditState, in_range: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let mut el = div()
        .size_full()
        .px_2()
        .flex()
        .items_center()
        .overflow_hidden();
    if cell.right {
        el = el.justify_end();
    }
    el = match edit {
        EditState::Normal => el,
        EditState::Modified => el.bg(theme.warning.opacity(0.22)),
        EditState::Inserted => el.bg(theme.success.opacity(0.20)),
        EditState::Deleted => el.bg(theme.danger.opacity(0.16)).line_through(),
        EditState::Error(_) => el
            .bg(theme.danger.opacity(0.18))
            .border_1()
            .border_color(theme.danger),
    };
    if in_range {
        el = el.bg(theme.accent.opacity(0.35));
    }
    if cell.is_null {
        el.child(
            div().px_1().bg(theme.muted).child(
                Label::new(null_text(cx, &cell.text))
                    .italic()
                    .text_color(theme.muted_foreground)
                    .text_size(px(11.)),
            ),
        )
        .into_any_element()
    } else {
        el.child(div().truncate().child(cell.text.clone()))
            .into_any_element()
    }
}

/// What a NULL shows as: the user's setting. `fallback` is used when no app state exists (unit tests).
pub(crate) fn null_text(cx: &App, fallback: &gpui_kit::SharedString) -> gpui_kit::SharedString {
    cx.try_global::<crate::state::AppState>().map_or_else(
        || fallback.clone(),
        |s| s.settings.user.data.null_text.clone().into(),
    )
}

/// A dimmed bar for rows whose page is still loading.
pub fn render_placeholder(row: usize, cx: &App) -> AnyElement {
    let theme = cx.theme();
    // Vary the width a little so the loading state reads as "content".
    let w = 40. + ((row * 37) % 90) as f32;
    div()
        .size_full()
        .px_2()
        .flex()
        .items_center()
        .child(div().h(px(8.)).w(px(w)).bg(theme.muted.opacity(0.7)))
        .into_any_element()
}
