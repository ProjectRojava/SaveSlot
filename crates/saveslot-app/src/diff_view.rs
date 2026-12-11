//! `DiffView` (Phase 12k, ADR-045): two aligned panes of rows of cells, coloured by change, with
//! changed cells highlighted and next/previous difference (F7 / Shift+F7). It knows nothing about
//! where the rows come from: [`DiffModel::from_results`] builds one from two query results, and a
//! text diff (Phase 14) can build one with a single column of lines.
//!
//! One list draws both panes side by side, so a line's two halves always scroll together.

use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, ScrollStrategy, SharedString, Styled as _, UniformListScrollHandle, Window, div, px,
    uniform_list,
};
use saveslot_core::ResultSet;
use saveslot_core::row_diff::{
    DiffColumn, DiffRow, DiffSummary, RowChange, RowDiff, next_difference,
};

use crate::actions::{NextDifference, PreviousDifference};
use crate::grid::cell::{GridCell, grid_cell};
use crate::i18n::t;
use crate::keymap::CTX_DIFF_VIEW;
use crate::ui;

const CELL_WIDTH: f32 = 140.;
const LINE_HEIGHT: f32 = 26.;
const GUTTER: f32 = 24.;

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

pub struct DiffView {
    model: Arc<DiffModel>,
    /// The line's change kinds, for navigation.
    rows: Vec<DiffRow>,
    /// The difference navigation is on.
    current: Option<usize>,
    differences: usize,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl DiffView {
    pub fn new(model: DiffModel, cx: &mut Context<Self>) -> Self {
        let differences = model
            .lines
            .iter()
            .filter(|l| l.change != RowChange::Same)
            .count();
        let rows = model
            .lines
            .iter()
            .map(|l| DiffRow {
                change: l.change,
                left: None,
                right: None,
                changed: Vec::new(),
            })
            .collect();
        let mut v = Self {
            rows,
            model: Arc::new(model),
            current: None,
            differences,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        };
        v.step(true);
        v
    }

    #[cfg(test)]
    pub fn summary(&self) -> DiffSummary {
        self.model.summary
    }

    /// Move to the next (or previous) difference; stays put at either end.
    pub fn step(&mut self, forward: bool) {
        if let Some(i) = next_difference(&self.rows, self.current, forward) {
            self.current = Some(i);
            self.scroll.scroll_to_item(i, ScrollStrategy::Center);
        }
    }

    fn position(&self) -> Option<usize> {
        let c = self.current?;
        Some(
            self.model.lines[..=c]
                .iter()
                .filter(|l| l.change != RowChange::Same)
                .count(),
        )
    }

    #[cfg(test)]
    pub fn current_for_test(&self) -> Option<usize> {
        self.current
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
                        cell = cell.bg(theme.warning.opacity(0.35));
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

    fn render_header(&self, title: SharedString, cx: &App) -> gpui_kit::Div {
        let theme = cx.theme();
        let mut row = h_flex().flex_1().min_w_0().overflow_hidden();
        for c in &self.model.columns {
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

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let s = self.model.summary;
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
        let position = match self.position() {
            Some(p) => t!("diff-position", at = p, total = self.differences),
            None => t!("diff-no-differences"),
        };
        let has_prev = next_difference(&self.rows, self.current, false).is_some();
        let has_next = next_difference(&self.rows, self.current, true).is_some();
        let bar = h_flex()
            .flex_shrink_0()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .h(ui::FOOTER_HEIGHT)
            .border_b_1()
            .border_color(theme.border)
            .text_size(ui::text::SM)
            .child(Icon::new(IconName::GitCompare).size_3())
            .child(summary)
            .child(ui::spacer())
            .child(div().text_color(theme.muted_foreground).child(position))
            .child(
                ui::icon_button("diff-previous", IconName::ChevronUp, t!("diff-previous"))
                    .xsmall()
                    .disabled(!has_prev)
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.step(false);
                        cx.notify();
                    })),
            )
            .child(
                ui::icon_button("diff-next", IconName::ChevronDown, t!("diff-next"))
                    .xsmall()
                    .disabled(!has_next)
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.step(true);
                        cx.notify();
                    })),
            );
        let header = h_flex()
            .flex_shrink_0()
            .text_size(ui::text::SM)
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.tab_bar)
            .child(self.render_header(self.model.left_title.clone(), cx))
            .child(div().w(px(GUTTER)).flex_shrink_0())
            .child(self.render_header(self.model.right_title.clone(), cx));

        let model = self.model.clone();
        let current = self.current;
        let list = uniform_list("diff-lines", model.lines.len(), move |range, _, cx| {
            let theme = cx.theme().clone();
            range
                .map(|i| {
                    let l = &model.lines[i];
                    let (left_bg, right_bg, mark, mark_color) = match l.change {
                        RowChange::Same => (None, None, "", theme.muted_foreground),
                        RowChange::Changed => (
                            Some(theme.warning.opacity(0.10)),
                            Some(theme.warning.opacity(0.10)),
                            "~",
                            theme.warning,
                        ),
                        RowChange::Added => {
                            (None, Some(theme.success.opacity(0.20)), "+", theme.success)
                        }
                        RowChange::Removed => {
                            (Some(theme.danger.opacity(0.16)), None, "−", theme.danger)
                        }
                    };
                    h_flex()
                        .id(("diff-line", i))
                        .h(px(LINE_HEIGHT))
                        .text_size(ui::text::SM)
                        .border_b_1()
                        .border_color(theme.border)
                        .when(current == Some(i), |el| {
                            el.border_1().border_color(theme.ring)
                        })
                        .child(Self::render_cells(l.left.as_ref(), &l.changed, left_bg, cx))
                        .child(
                            div()
                                .w(px(GUTTER))
                                .flex_shrink_0()
                                .text_center()
                                .text_color(mark_color)
                                .child(mark),
                        )
                        .child(Self::render_cells(
                            l.right.as_ref(),
                            &l.changed,
                            right_bg,
                            cx,
                        ))
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .flex_1();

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
