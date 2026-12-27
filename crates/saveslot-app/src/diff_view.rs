//! `DiffView` (Phase 12k, ADR-045; text mode Phase 14m, ADR-066): aligned differences, coloured by
//! change, with next/previous difference (F7 / Shift+F7). It knows nothing about where they come
//! from. Cells: two panes of rows ([`DiffModel::from_results`] builds them from query results).
//! Text: two texts side by side or unified, with changed words and syntax coloured.
//!
//! One list draws both panes side by side, so a line's two halves always scroll together. A long
//! line of text goes on below itself; the other half grows with it, so the two stay level.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FocusHandle, Focusable, HighlightStyle, InteractiveElement as _,
    IntoElement, ListAlignment, ListOffset, ListState, ParentElement as _, Render, ScrollStrategy,
    SharedString, Styled as _, StyledText, UniformListScrollHandle, Window, div, list, px,
    uniform_list,
};
use saveslot_core::ResultSet;
use saveslot_core::keymap::Area;
use saveslot_core::row_diff::{DiffColumn, DiffSummary, RowChange, RowDiff};
use saveslot_core::text_diff::{TextDiff, TextLine, TokenClass, hunk_starts, unified};

use crate::actions::{NextDifference, PreviousDifference};
use crate::grid::cell::{GridCell, grid_cell};
use crate::i18n::t;
use crate::keymap::{CTX_DIFF_VIEW, with_keys};
use crate::ui;

const CELL_WIDTH: f32 = 140.;
const LINE_HEIGHT: f32 = 26.;
/// Of the text in a line, which has this and a little room above and below.
const TEXT_HEIGHT: f32 = 20.;
/// What is drawn of a text above and below what is seen.
const OVERDRAW: f32 = 300.;
/// The lines above a difference that stay in view with it.
const ABOVE: usize = 3;
const GUTTER: f32 = 24.;
const NUMBER_WIDTH: f32 = 48.;

/// One side of a line: a cell per comparison column (`None` where that side has no such column).
pub type DiffCells = Vec<Option<GridCell>>;

/// One aligned line.
pub struct DiffLine {
    pub change: RowChange,
    pub left: Option<DiffCells>,
    pub right: Option<DiffCells>,
    /// Per comparison column: does the cell differ?
    pub changed: Vec<bool>,
}

pub struct DiffModel {
    pub left_title: SharedString,
    pub right_title: SharedString,
    pub columns: Vec<DiffColumn>,
    pub lines: Vec<DiffLine>,
    pub summary: DiffSummary,
}

impl DiffModel {
    /// Display lines for `diff` of `left` against `right`.
    pub fn from_results(
        diff: RowDiff,
        left: &ResultSet,
        right: &ResultSet,
        left_title: SharedString,
        right_title: SharedString,
    ) -> Self {
        let side = |rs: &ResultSet, row: Option<usize>, pick: fn(&DiffColumn) -> Option<usize>| {
            let r = rs.rows.get(row?)?;
            Some(
                diff.columns
                    .iter()
                    .map(|c| {
                        let i = pick(c)?;
                        let class = rs
                            .columns
                            .get(i)?
                            .type_name
                            .as_deref()
                            .map_or(saveslot_core::TypeClass::Text, saveslot_core::classify);
                        Some(grid_cell(r.get(i)?, class, None))
                    })
                    .collect(),
            )
        };
        let lines = diff
            .rows
            .iter()
            .map(|d| DiffLine {
                change: d.change,
                left: side(left, d.left, |c| c.left),
                right: side(right, d.right, |c| c.right),
                changed: (0..diff.columns.len())
                    .map(|k| d.changed.contains(&k))
                    .collect(),
            })
            .collect();
        Self {
            left_title,
            right_title,
            columns: diff.columns,
            lines,
            summary: diff.summary,
        }
    }
}

struct TextContent {
    left_title: SharedString,
    right_title: SharedString,
    diff: TextDiff,
    /// The unified layout's entries: a row, and whether it shows the left line.
    unified: Vec<(usize, bool)>,
    /// The rows that start a run of differences.
    hunks: Vec<usize>,
}

#[derive(Clone)]
enum Content {
    Cells(Arc<DiffModel>),
    Text(Arc<TextContent>),
}

pub struct DiffView {
    content: Content,
    /// Text only: one column of lines instead of two panes.
    one_column: bool,
    /// The list entries next and previous difference go to.
    targets: Vec<usize>,
    /// Which of `targets` navigation is on.
    current: Option<usize>,
    /// Of the cells, whose lines are all as high.
    scroll: UniformListScrollHandle,
    /// Of the texts, whose lines are as high as they need to be.
    text_lines: ListState,
    focus: FocusHandle,
}

impl DiffView {
    pub fn new(model: DiffModel, cx: &mut Context<Self>) -> Self {
        Self::with(Content::Cells(Arc::new(model)), cx)
    }

    /// Two texts. The caller computes `diff` off the UI thread.
    pub fn text(
        left_title: SharedString,
        right_title: SharedString,
        diff: TextDiff,
        cx: &mut Context<Self>,
    ) -> Self {
        let content = TextContent {
            left_title,
            right_title,
            unified: unified(&diff.rows),
            hunks: hunk_starts(&diff.rows),
            diff,
        };
        Self::with(Content::Text(Arc::new(content)), cx)
    }

    fn with(content: Content, cx: &mut Context<Self>) -> Self {
        let mut v = Self {
            content,
            one_column: false,
            targets: Vec::new(),
            current: None,
            scroll: UniformListScrollHandle::new(),
            text_lines: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            focus: cx.focus_handle(),
        };
        v.find_targets();
        v.step(true);
        v
    }

    fn find_targets(&mut self) {
        if let Content::Text(t) = &self.content {
            self.text_lines.reset(match self.one_column {
                true => t.unified.len(),
                false => t.diff.rows.len(),
            });
        }
        self.targets = match &self.content {
            Content::Cells(m) => (0..m.lines.len())
                .filter(|&i| m.lines[i].change != RowChange::Same)
                .collect(),
            Content::Text(t) if self.one_column => t
                .hunks
                .iter()
                .filter_map(|h| t.unified.iter().position(|(row, _)| row == h))
                .collect(),
            Content::Text(t) => t.hunks.clone(),
        };
    }

    #[cfg(test)]
    pub fn summary(&self) -> DiffSummary {
        match &self.content {
            Content::Cells(m) => m.summary,
            Content::Text(_) => DiffSummary::default(),
        }
    }

    /// Move to the next (or previous) difference; stays put at either end.
    pub fn step(&mut self, forward: bool) {
        if let Some(i) = self.neighbour(forward) {
            self.current = Some(i);
            self.show_current();
        }
    }

    fn neighbour(&self, forward: bool) -> Option<usize> {
        let next = match self.current {
            None => 0,
            Some(c) if forward => c + 1,
            Some(c) => c.checked_sub(1)?,
        };
        (next < self.targets.len()).then_some(next)
    }

    fn show_current(&mut self) {
        if let Some(&row) = self.current.and_then(|c| self.targets.get(c)) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
            self.text_lines.scroll_to(ListOffset {
                item_ix: row.saturating_sub(ABOVE),
                offset_in_item: px(0.),
            });
        }
    }

    /// Text only: side by side or unified, staying on the same difference.
    pub fn set_one_column(&mut self, one_column: bool) {
        if self.one_column != one_column {
            self.one_column = one_column;
            self.find_targets();
            self.show_current();
        }
    }

    #[cfg(test)]
    pub fn current_for_test(&self) -> Option<usize> {
        self.current.and_then(|c| self.targets.get(c).copied())
    }

    fn render_cells(
        cells: Option<&DiffCells>,
        changed: &[bool],
        line_bg: Option<gpui_kit::Hsla>,
        cx: &App,
    ) -> gpui_kit::Div {
        let theme = cx.theme();
        let mut half = h_flex().flex_1().min_w_0().overflow_hidden().h_full();
        match cells {
            None => half.bg(theme.tab_bar),
            Some(cells) => {
                if let Some(bg) = line_bg {
                    half = half.bg(bg);
                }
                for (k, c) in cells.iter().enumerate() {
                    let mut cell = div()
                        .flex_shrink_0()
                        .w(px(CELL_WIDTH))
                        .h_full()
                        .px_2()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .border_r_1()
                        .border_color(theme.border);
                    if changed.get(k).copied().unwrap_or(false) {
                        cell = cell.bg(crate::theme::tint(theme.warning, 0.35, cx));
                    }
                    cell = match c {
                        Some(c) => cell
                            .when(c.is_null, |el| el.text_color(theme.muted_foreground))
                            .when(c.right, |el| el.text_right())
                            .child(c.text.clone()),
                        None => cell.bg(theme.tab_bar),
                    };
                    half = half.child(cell);
                }
                half
            }
        }
    }

    fn render_header(columns: &[DiffColumn], title: SharedString, cx: &App) -> gpui_kit::Div {
        let theme = cx.theme();
        let mut row = h_flex().flex_1().min_w_0().overflow_hidden();
        for c in columns {
            row = row.child(
                div()
                    .flex_shrink_0()
                    .w(px(CELL_WIDTH))
                    .px_2()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .border_r_1()
                    .border_color(theme.border)
                    .child(c.name.clone()),
            );
        }
        v_flex()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .px_2()
                    .text_color(theme.muted_foreground)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(title),
            )
            .child(row)
    }
}

/// The colour and weight of one segment.
fn style_of(class: TokenClass, changed: bool, cx: &App) -> Option<HighlightStyle> {
    let theme = cx.theme();
    let name = match class {
        TokenClass::Plain => None,
        TokenClass::Keyword => Some("keyword"),
        TokenClass::String => Some("string"),
        TokenClass::Number => Some("number"),
        TokenClass::Comment => Some("comment"),
    };
    let mut style = name.and_then(|n| theme.highlight_theme.style.syntax.style(n));
    if changed {
        style.get_or_insert_default().background_color =
            Some(crate::theme::tint(theme.warning, 0.35, cx));
    }
    style
}

#[cfg(test)]
pub(crate) fn string_color_for_test(cx: &App) -> Option<gpui_kit::Hsla> {
    style_of(TokenClass::String, false, cx)?.color
}

fn styled(line: &TextLine, cx: &App) -> StyledText {
    let highlights: Vec<_> = line
        .segments
        .iter()
        .filter_map(|s| Some((s.range.clone(), style_of(s.class, s.changed, cx)?)))
        .collect();
    StyledText::new(line.text.clone()).with_highlights(highlights)
}

fn number(line: Option<usize>, cx: &App) -> gpui_kit::Div {
    div()
        .w(px(NUMBER_WIDTH))
        .flex_shrink_0()
        .px_2()
        .text_right()
        .text_color(cx.theme().muted_foreground)
        .children(line.map(|i| (i + 1).to_string()))
}

/// The background, mark and mark colour of a change.
fn look(change: RowChange, left: bool, cx: &App) -> (Option<gpui_kit::Hsla>, &'static str) {
    let theme = cx.theme();
    match change {
        RowChange::Same => (None, ""),
        RowChange::Changed if left => (Some(crate::theme::tint(theme.danger, 0.10, cx)), "−"),
        RowChange::Changed => (Some(crate::theme::tint(theme.success, 0.12, cx)), "+"),
        RowChange::Added => (Some(crate::theme::tint(theme.success, 0.20, cx)), "+"),
        RowChange::Removed => (Some(crate::theme::tint(theme.danger, 0.16, cx)), "−"),
    }
}

/// One half of a line: its number and text, blank where this side has no line.
fn text_half(
    lines: &[TextLine],
    at: Option<usize>,
    change: RowChange,
    left: bool,
    cx: &App,
) -> gpui_kit::Div {
    let half = text_part().flex_1().min_w_0().overflow_hidden();
    let Some((i, line)) = at.and_then(|i| Some((i, lines.get(i)?))) else {
        return half.bg(cx.theme().tab_bar);
    };
    let (bg, _) = look(change, left, cx);
    half.when_some(bg, |el, bg| el.bg(bg))
        .child(number(Some(i), cx))
        .child(text_of(line, cx))
}

/// Its text starts at the top, beside the first line of a longer one.
fn text_part() -> gpui_kit::Div {
    h_flex()
        .items_start()
        .py(px((LINE_HEIGHT - TEXT_HEIGHT) / 2.))
}

fn text_of(line: &TextLine, cx: &App) -> gpui_kit::Div {
    div()
        .flex_1()
        .min_w_0()
        .pr(ui::space::SM)
        .whitespace_normal()
        .child(styled(line, cx))
}

fn line_frame(i: usize, current: bool, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    let theme = cx.theme();
    h_flex()
        .id(("diff-line", i))
        // Without it a line is as wide as its text, and the halves do not line up.
        .w_full()
        .items_stretch()
        .min_h(px(LINE_HEIGHT))
        .line_height(px(TEXT_HEIGHT))
        .text_size(ui::text::SM)
        .font_family(theme.mono_font_family.clone())
        .when(current, |el| el.border_1().border_color(theme.ring))
}

fn text_line(
    content: &TextContent,
    one_column: bool,
    i: usize,
    current: Option<usize>,
    cx: &App,
) -> Option<AnyElement> {
    let diff = &content.diff;
    let frame = line_frame(i, current == Some(i), cx);
    if !one_column {
        let row = diff.rows.get(i)?;
        let line = frame
            .child(text_half(&diff.left, row.left, row.change, true, cx))
            .child(div().w(px(1.)).flex_shrink_0().bg(cx.theme().border))
            .child(
                text_half(&diff.right, row.right, row.change, false, cx)
                    .debug_selector(move || format!("diff-right-{i}")),
            );
        return Some(line.into_any_element());
    }
    let &(row, left) = content.unified.get(i)?;
    let row = diff.rows.get(row)?;
    let same = row.change == RowChange::Same;
    let line = if left {
        diff.left.get(row.left?)?
    } else {
        diff.right.get(row.right?)?
    };
    let (bg, mark) = look(row.change, left, cx);
    let part = text_part()
        .flex_1()
        .min_w_0()
        .child(number(row.left.filter(|_| left), cx))
        .child(number(row.right.filter(|_| same || !left), cx))
        .child(
            div()
                .w(px(GUTTER))
                .flex_shrink_0()
                .text_center()
                .child(mark),
        )
        .child(text_of(line, cx));
    let line = frame.when_some(bg, |el, bg| el.bg(bg)).child(part);
    Some(line.into_any_element())
}

fn cell_list(
    model: Arc<DiffModel>,
    current: Option<usize>,
    scroll: &UniformListScrollHandle,
) -> gpui_kit::UniformList {
    uniform_list("diff-lines", model.lines.len(), move |range, _, cx| {
        let theme = cx.theme().clone();
        range
            .map(|i| {
                let l = &model.lines[i];
                let (left_bg, right_bg, mark, mark_color) = match l.change {
                    RowChange::Same => (None, None, "", theme.muted_foreground),
                    RowChange::Changed => (
                        Some(crate::theme::tint(theme.warning, 0.10, cx)),
                        Some(crate::theme::tint(theme.warning, 0.10, cx)),
                        "~",
                        theme.warning,
                    ),
                    RowChange::Added => (
                        None,
                        Some(crate::theme::tint(theme.success, 0.20, cx)),
                        "+",
                        theme.success,
                    ),
                    RowChange::Removed => (
                        Some(crate::theme::tint(theme.danger, 0.16, cx)),
                        None,
                        "−",
                        theme.danger,
                    ),
                };
                h_flex()
                    .id(("diff-line", i))
                    .w_full()
                    .h(px(LINE_HEIGHT))
                    .text_size(ui::text::SM)
                    .border_b_1()
                    .border_color(theme.border)
                    .when(current == Some(i), |el| {
                        el.border_1().border_color(theme.ring)
                    })
                    .child(DiffView::render_cells(
                        l.left.as_ref(),
                        &l.changed,
                        left_bg,
                        cx,
                    ))
                    .child(
                        div()
                            .w(px(GUTTER))
                            .flex_shrink_0()
                            .text_center()
                            .text_color(mark_color)
                            .child(mark),
                    )
                    .child(
                        DiffView::render_cells(l.right.as_ref(), &l.changed, right_bg, cx)
                            .debug_selector(move || format!("diff-right-{i}")),
                    )
            })
            .collect()
    })
    .track_scroll(scroll)
    .flex_1()
}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let summary = match &self.content {
            Content::Cells(m) => {
                let s = m.summary;
                let mut summary = t!(
                    "diff-summary",
                    changed = s.changed,
                    added = s.added,
                    removed = s.removed,
                    same = s.same
                );
                if s.duplicate_keys > 0 {
                    summary.push_str(" · ");
                    summary.push_str(&t!("diff-duplicate-keys", count = s.duplicate_keys));
                }
                summary
            }
            Content::Text(t) => t!("diff-text-summary", count = t.hunks.len()),
        };
        let position = match self.current {
            Some(c) => t!("diff-position", at = c + 1, total = self.targets.len()),
            None => t!("diff-no-differences"),
        };
        let has_prev = self.neighbour(false).is_some();
        let has_next = self.neighbour(true).is_some();
        let is_text = matches!(self.content, Content::Text(_));
        let layout = |label: String, id: &'static str, one_column: bool| {
            ui::segment(id, label, self.one_column == one_column, cx)
                .xsmall()
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.set_one_column(one_column);
                    cx.notify();
                }))
        };
        let layouts = is_text.then(|| {
            let layouts = [
                layout(t!("diff-side-by-side"), "diff-side-by-side", false),
                layout(t!("diff-unified"), "diff-unified", true),
            ];
            ui::segments(layouts, cx)
        });
        let bar = h_flex()
            .flex_shrink_0()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .h(ui::TAB_HEIGHT)
            .border_b_1()
            .border_color(theme.border)
            .text_size(ui::text::SM)
            .child(Icon::new(IconName::GitCompare).size_3())
            .child(summary)
            .child(ui::spacer())
            .children(layouts)
            .child(div().text_color(theme.muted_foreground).child(position))
            .child(
                ui::icon_button(
                    "diff-previous",
                    IconName::ChevronUp,
                    with_keys(
                        t!("diff-previous"),
                        "PreviousDifference",
                        Area::Comparison,
                        cx,
                    ),
                )
                .xsmall()
                .disabled(!has_prev)
                .on_click(cx.listener(|v, _, _, cx| {
                    v.step(false);
                    cx.notify();
                })),
            )
            .child(
                ui::icon_button(
                    "diff-next",
                    IconName::ChevronDown,
                    with_keys(t!("diff-next"), "NextDifference", Area::Comparison, cx),
                )
                .xsmall()
                .disabled(!has_next)
                .on_click(cx.listener(|v, _, _, cx| {
                    v.step(true);
                    cx.notify();
                })),
            );
        let title = |title: SharedString| {
            div()
                .flex_1()
                .min_w_0()
                .px_2()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(theme.muted_foreground)
                .child(title)
        };
        let header = h_flex()
            .flex_shrink_0()
            .text_size(ui::text::SM)
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.tab_bar);
        let current = self.current.and_then(|c| self.targets.get(c).copied());
        let (header, list) = match self.content.clone() {
            Content::Cells(m) => (
                header
                    .child(Self::render_header(&m.columns, m.left_title.clone(), cx))
                    .child(div().w(px(GUTTER)).flex_shrink_0())
                    .child(Self::render_header(&m.columns, m.right_title.clone(), cx)),
                cell_list(m, current, &self.scroll).into_any_element(),
            ),
            Content::Text(t) => (
                header.child(title(t.left_title.clone())).child(
                    title(t.right_title.clone())
                        .border_l_1()
                        .border_color(theme.border),
                ),
                {
                    let one_column = self.one_column;
                    list(self.text_lines.clone(), move |i, _, cx| {
                        let line = text_line(&t, one_column, i, current, cx);
                        line.unwrap_or_else(|| div().into_any_element())
                    })
                    .flex_1()
                    .into_any_element()
                },
            ),
        };
        v_flex()
            .size_full()
            .key_context(CTX_DIFF_VIEW)
            .track_focus(&self.focus)
            .on_action(cx.listener(|v, _: &NextDifference, _, cx| {
                v.step(true);
                cx.notify();
            }))
            .on_action(cx.listener(|v, _: &PreviousDifference, _, cx| {
                v.step(false);
                cx.notify();
            }))
            .child(bar)
            .child(header)
            .child(list)
    }
}
