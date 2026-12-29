//! Shared cell rendering.

use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Div, FontWeight, IntoElement, ParentElement as _, Pixels, SharedString,
    Styled as _, div, px,
};
use saveslot_core::{Cell, ColumnFormat, TypeClass, display_value};

/// What a row's number cell shows.
pub enum RowNumber {
    /// The row's place, counted from 1.
    Nth(usize),
    /// A row that is not in the database yet.
    New,
    /// One of the empty rows that fill the space below the last row.
    Blank,
}

/// How wide the row number column is for `rows` rows: wide enough for the last number.
pub fn row_number_width(rows: usize) -> Pixels {
    let digits = rows.max(1).ilog10() as f32 + 1.0;
    px((14.0 + 7.0 * digits).max(34.0))
}

fn gutter(width: Pixels, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .justify_end()
        .flex_shrink_0()
        .w(width)
        .h_full()
        // No border of its own: the table's narrow row header follows and closes the gutter.
        .pr(px(6.))
        .bg(theme.table_head)
        .text_size(px(11.))
        .text_color(theme.muted_foreground)
        .cursor_pointer()
}

/// The row number at the start of a row; `selected` when the selection covers the row.
pub fn render_row_number(number: RowNumber, selected: bool, width: Pixels, cx: &App) -> Div {
    let theme = cx.theme();
    let cell = gutter(width, cx).when(selected, |d| {
        d.text_color(theme.foreground)
            .font_weight(FontWeight::SEMIBOLD)
            .bg(theme.table_active)
    });
    match number {
        RowNumber::Nth(n) => cell.child(n.to_string()),
        RowNumber::New => cell.text_color(theme.success).child("new"),
        RowNumber::Blank => cell,
    }
}

/// The corner above the row numbers.
pub fn render_row_number_head(width: Pixels, cx: &App) -> Div {
    gutter(width, cx).child("#")
}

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

/// A cell's box: its edit state's tint, and the selection. The pixel and the high-contrast
/// themes mark selected cells with a 2 px primary outline (a cursor) instead of the accent fill; the
/// edit tints stay.
pub(crate) fn cell_frame(edit: &EditState, in_range: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let mut el = div()
        .size_full()
        .px_2()
        .flex()
        .items_center()
        .overflow_hidden();
    el = match edit {
        EditState::Normal => el,
        EditState::Modified => el.bg(crate::theme::tint(theme.warning, 0.22, cx)),
        EditState::Inserted => el.bg(crate::theme::tint(theme.success, 0.20, cx)),
        EditState::Deleted => el
            .bg(crate::theme::tint(theme.danger, 0.16, cx))
            .line_through(),
        EditState::Error(_) => el
            .bg(crate::theme::tint(theme.danger, 0.18, cx))
            .border_1()
            .border_color(theme.danger),
    };
    // A tint that text reads on is too faint to be noticed there.
    let edge = match edit {
        EditState::Modified => Some(theme.warning),
        EditState::Inserted => Some(theme.success),
        EditState::Deleted => Some(theme.danger),
        EditState::Normal | EditState::Error(_) => None,
    };
    if let Some(color) = edge
        && crate::theme::is_high_contrast(cx)
    {
        el = el.border_1().border_color(color);
    }
    if in_range {
        el = if crate::theme::is_pixel(cx) || crate::theme::is_high_contrast(cx) {
            el.border_2().border_color(theme.primary)
        } else {
            el.bg(theme.accent.opacity(0.35))
        };
    }
    el
}

/// Draw one cell. NULL is a dimmed italic badge, distinct from the empty string.
pub fn render_cell(cell: &GridCell, edit: &EditState, in_range: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let mut el = cell_frame(edit, in_range, cx);
    if cell.right {
        el = el.justify_end();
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

/// Draw one cell whose text is `link`, an element of its own; the box is that of [`render_cell`].
pub(crate) fn render_link_cell(
    cell: &GridCell,
    edit: &EditState,
    in_range: bool,
    link: AnyElement,
    cx: &App,
) -> AnyElement {
    cell_frame(edit, in_range, cx)
        .when(cell.right, |d| d.justify_end())
        .child(link)
        .into_any_element()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_number_column_fits_the_last_number() {
        assert_eq!(row_number_width(0), row_number_width(9), "a minimum width");
        assert!(row_number_width(1_000_000) > row_number_width(1_000));
        assert_eq!(row_number_width(99_999), row_number_width(10_000));
    }
}
