//! The grid's other views (Phase 12f): transposed, record, text and tree. They show a snapshot of
//! rows the host takes when the user leaves the grid view ([`ViewRows`]: the selected rows, or
//! the rows of the result or on screen); switching between these views keeps the snapshot, going
//! back to the grid drops it. The layout logic is `saveslot_core::views`.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Icon, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, Context, Entity,
    InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, UniformListScrollHandle, Window, div, px,
    uniform_list,
};
use saveslot_core::value::TypeCategory;
use saveslot_core::views::{NodeKind, TreeNode, row_tree, text_table, transpose};
use saveslot_core::{Cell, ColumnMeta, Dialect, ResultSet};

use super::ResultSetDelegate;
use crate::i18n::t;
use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridView {
    Grid,
    Transposed,
    Record,
    Text,
    Tree,
}

impl GridView {
    pub const ALL: [GridView; 5] = [
        GridView::Grid,
        GridView::Transposed,
        GridView::Record,
        GridView::Text,
        GridView::Tree,
    ];

    fn label(self) -> String {
        match self {
            GridView::Grid => t!("view-grid"),
            GridView::Transposed => t!("view-transposed"),
            GridView::Record => t!("view-record"),
            GridView::Text => t!("view-text"),
            GridView::Tree => t!("view-tree"),
        }
    }
}

/// The rows a view shows, taken from the grid when the user leaves it.
pub struct ViewRows {
    pub headers: Vec<String>,
    /// Type names, for the record view's labels.
    pub types: Vec<String>,
    /// Column comments (tables only).
    pub comments: Vec<Option<String>>,
    pub categories: Vec<TypeCategory>,
    pub right_aligned: Vec<bool>,
    pub rows: Vec<Vec<Option<String>>>,
    /// Grid position of `rows[0]`, for row numbers.
    pub first_row: usize,
    /// The row the record view opens on, an index into `rows`.
    pub current: usize,
}

/// Columns the transposed view makes at most (one per row).
const MAX_TRANSPOSED_ROWS: usize = 200;
/// Characters per column in the text view.
const TEXT_COLUMN_WIDTH: usize = 60;

struct TreeLine {
    path: Vec<usize>,
    depth: usize,
    label: String,
    value: String,
    kind: NodeKind,
    has_children: bool,
    expanded: bool,
}

pub struct AltView {
    view: GridView,
    data: ViewRows,
    dialect: &'static dyn Dialect,
    record: usize,
    transposed: Option<Entity<TableState<ResultSetDelegate>>>,
    text: Option<(String, Entity<EditorState>)>,
    tree: Option<Vec<TreeNode>>,
    expanded: HashSet<Vec<usize>>,
    lines: Vec<TreeLine>,
    scroll: UniformListScrollHandle,
}

impl AltView {
    pub fn new(
        view: GridView,
        data: ViewRows,
        dialect: &'static dyn Dialect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let record = data.current.min(data.rows.len().saturating_sub(1));
        let mut this = Self {
            view,
            data,
            dialect,
            record,
            transposed: None,
            text: None,
            tree: None,
            expanded: HashSet::new(),
            lines: Vec::new(),
            scroll: UniformListScrollHandle::new(),
        };
        this.prepare(window, cx);
        this
    }

    pub fn view(&self) -> GridView {
        self.view
    }

    pub fn set_view(&mut self, view: GridView, window: &mut Window, cx: &mut Context<Self>) {
        self.view = view;
        self.prepare(window, cx);
        cx.notify();
    }

    /// Build what the current view needs, once per snapshot.
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let d = &self.data;
        match self.view {
            GridView::Grid | GridView::Record => {}
            GridView::Transposed if self.transposed.is_none() => {
                let n = d.rows.len().min(MAX_TRANSPOSED_ROWS);
                let (headers, rows) = transpose(&d.headers, &d.rows[..n], d.first_row);
                let rs = ResultSet {
                    columns: headers
                        .into_iter()
                        .map(|name| ColumnMeta {
                            name,
                            // `text`: the cells mix every column's type.
                            type_oid: 25,
                            type_name: Some("text".into()),
                            origin: None,
                        })
                        .collect(),
                    rows: rows
                        .into_iter()
                        .map(|r| {
                            r.into_iter()
                                .map(|v| v.map_or(Cell::Null, Cell::text))
                                .collect()
                        })
                        .collect(),
                    truncated: false,
                    command_tag: None,
                };
                let dialect = self.dialect;
                self.transposed = Some(cx.new(|cx| {
                    TableState::new(ResultSetDelegate::new(Arc::new(rs), dialect), window, cx)
                        .cell_selectable(true)
                }));
            }
            GridView::Text if self.text.is_none() => {
                let text = text_table(&d.headers, &d.right_aligned, &d.rows, TEXT_COLUMN_WIDTH);
                let shown = text.clone();
                let editor = cx.new(|cx| {
                    let mut s = EditorState::new(window, cx);
                    s.set_value(shown, window, cx);
                    s
                });
                self.text = Some((text, editor));
            }
            GridView::Tree if self.tree.is_none() => {
                let roots: Vec<TreeNode> = d
                    .rows
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let label = t!("view-row", n = (d.first_row + i + 1).to_string());
                        row_tree(label, &d.headers, &d.categories, r)
                    })
                    .collect();
                // One row opens expanded; many start as a list of rows.
                if roots.len() == 1 {
                    self.expanded.insert(vec![0]);
                }
                self.tree = Some(roots);
                self.flatten();
            }
            _ => {}
        }
    }

    fn flatten(&mut self) {
        fn walk(
            nodes: &[TreeNode],
            path: &mut Vec<usize>,
            expanded: &HashSet<Vec<usize>>,
            out: &mut Vec<TreeLine>,
        ) {
            for (i, n) in nodes.iter().enumerate() {
                path.push(i);
                let open = expanded.contains(path);
                out.push(TreeLine {
                    path: path.clone(),
                    depth: path.len() - 1,
                    label: n.label.clone(),
                    value: n.value.clone(),
                    kind: n.kind,
                    has_children: !n.children.is_empty(),
                    expanded: open,
                });
                if open {
                    walk(&n.children, path, expanded, out);
                }
                path.pop();
            }
        }
        let mut lines = Vec::new();
        if let Some(roots) = &self.tree {
            walk(roots, &mut Vec::new(), &self.expanded, &mut lines);
        }
        self.lines = lines;
    }

    fn toggle(&mut self, line: usize, cx: &mut Context<Self>) {
        let Some(l) = self.lines.get(line).filter(|l| l.has_children) else {
            return;
        };
        let path = l.path.clone();
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.flatten();
        cx.notify();
    }

    fn step_record(&mut self, delta: isize, cx: &mut Context<Self>) {
        let last = self.data.rows.len().saturating_sub(1);
        self.record = self.record.saturating_add_signed(delta).min(last);
        cx.notify();
    }

    #[cfg(test)]
    pub fn record_for_test(&self) -> (usize, Vec<(String, Option<String>)>) {
        let row = self.data.rows.get(self.record).cloned().unwrap_or_default();
        (
            self.data.first_row + self.record,
            self.data.headers.iter().cloned().zip(row).collect(),
        )
    }

    #[cfg(test)]
    pub fn comments_for_test(&self) -> Vec<Option<String>> {
        self.data.comments.clone()
    }

    #[cfg(test)]
    pub fn step_record_for_test(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.step_record(delta, cx);
    }

    #[cfg(test)]
    pub fn text_for_test(&self) -> Option<String> {
        self.text.as_ref().map(|(t, _)| t.clone())
    }

    #[cfg(test)]
    pub fn transposed_for_test(&self) -> Option<Entity<TableState<ResultSetDelegate>>> {
        self.transposed.clone()
    }

    /// The visible tree lines as `"  label: value"`, indented two spaces per level.
    #[cfg(test)]
    pub fn tree_lines_for_test(&self) -> Vec<String> {
        self.lines
            .iter()
            .map(|l| format!("{}{}: {}", "  ".repeat(l.depth), l.label, l.value))
            .collect()
    }

    #[cfg(test)]
    pub fn toggle_for_test(&mut self, line: usize, cx: &mut Context<Self>) {
        self.toggle(line, cx);
    }

    fn render_record(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        let n = self.data.rows.len();
        let row = self.data.rows.get(self.record);
        let header = h_flex()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::XS)
            .border_b_1()
            .border_color(border)
            .text_size(ui::text::SM)
            .child(
                Button::new("record-prev")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronLeft)
                    .tooltip(t!("view-record-prev"))
                    .disabled(self.record == 0)
                    .on_click(cx.listener(|this, _, _, cx| this.step_record(-1, cx))),
            )
            .child(
                Button::new("record-next")
                    .xsmall()
                    .ghost()
                    .icon(IconName::ChevronRight)
                    .tooltip(t!("view-record-next"))
                    .disabled(self.record + 1 >= n)
                    .on_click(cx.listener(|this, _, _, cx| this.step_record(1, cx))),
            )
            .child(div().text_color(muted).child(t!(
                "view-record-position",
                row = (self.data.first_row + self.record + 1).to_string(),
                index = (self.record + 1).to_string(),
                count = n.to_string()
            )));
        let mut fields = v_flex()
            .id("record-fields")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(ui::space::MD)
            .py(ui::space::SM)
            .gap(ui::space::SM);
        for (c, name) in self.data.headers.iter().enumerate() {
            let value = row.and_then(|r| r.get(c)).cloned().flatten();
            let ty = self.data.types.get(c).cloned().unwrap_or_default();
            let comment = self.data.comments.get(c).cloned().flatten();
            fields =
                fields.child(
                    h_flex()
                        .items_start()
                        .gap(ui::space::MD)
                        .child(
                            v_flex()
                                .w(px(220.))
                                .flex_shrink_0()
                                .child(div().text_size(ui::text::SM).child(name.clone()))
                                .child(div().text_size(ui::text::XS).text_color(muted).child(ty))
                                .children(comment.map(|c| {
                                    div().text_size(ui::text::XS).text_color(muted).child(c)
                                })),
                        )
                        .child(match value {
                            Some(v) => div().flex_1().min_w_0().child(v),
                            None => div().flex_1().text_color(muted).italic().child("NULL"),
                        }),
                );
        }
        v_flex()
            .size_full()
            .child(header)
            .child(fields)
            .into_any_element()
    }

    fn render_tree(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let view = cx.entity();
        let rows: Vec<(usize, String, String, NodeKind, bool, bool)> = self
            .lines
            .iter()
            .map(|l| {
                (
                    l.depth,
                    l.label.clone(),
                    l.value.clone(),
                    l.kind,
                    l.has_children,
                    l.expanded,
                )
            })
            .collect();
        uniform_list("tree-view", rows.len(), move |range, _, _| {
            range
                .map(|ix| {
                    let (depth, label, value, kind, has_children, expanded) = rows[ix].clone();
                    let view = view.clone();
                    let chevron = if !has_children {
                        div().w(px(14.)).into_any_element()
                    } else {
                        Icon::new(if expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        })
                        .size_3()
                        .into_any_element()
                    };
                    h_flex()
                        .id(("tree-line", ix))
                        .h(px(22.))
                        .pl(px(8. + depth as f32 * 16.))
                        .gap(ui::space::XS)
                        .text_size(ui::text::SM)
                        .when(has_children, |e| e.cursor_pointer())
                        .child(chevron)
                        .child(div().flex_shrink_0().child(format!("{label}:")))
                        .child(
                            div()
                                .truncate()
                                .when(kind != NodeKind::Leaf, |e| e.text_color(muted))
                                .child(value),
                        )
                        .on_click(move |_: &ClickEvent, _, cx: &mut App| {
                            view.update(cx, |v, cx| v.toggle(ix, cx));
                        })
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .size_full()
        .into_any_element()
    }
}

impl Render for AltView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.view {
            GridView::Grid => div().into_any_element(),
            GridView::Transposed => match &self.transposed {
                Some(t) => {
                    let cut = self.data.rows.len() > MAX_TRANSPOSED_ROWS;
                    v_flex()
                        .size_full()
                        .children(cut.then(|| {
                            div()
                                .px(ui::space::MD)
                                .py(ui::space::XS)
                                .text_size(ui::text::SM)
                                .text_color(cx.theme().muted_foreground)
                                .child(t!(
                                    "view-transposed-cut",
                                    count = MAX_TRANSPOSED_ROWS.to_string()
                                ))
                        }))
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .child(DataTable::new(t).stripe(true)),
                        )
                        .into_any_element()
                }
                None => div().into_any_element(),
            },
            GridView::Record => self.render_record(cx),
            GridView::Text => match &self.text {
                Some((text, editor)) => {
                    let copy = text.clone();
                    v_flex()
                        .size_full()
                        .child(
                            h_flex().px(ui::space::MD).py(ui::space::XS).child(
                                Button::new("text-copy")
                                    .xsmall()
                                    .ghost()
                                    .icon(IconName::Copy)
                                    .label(t!("view-text-copy"))
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy.clone(),
                                        ))
                                    }),
                            ),
                        )
                        .child(Editor::new(editor).readonly(true).flex_1())
                        .into_any_element()
                }
                None => div().into_any_element(),
            },
            GridView::Tree => self.render_tree(cx),
        };
        div().size_full().child(body)
    }
}

/// The view buttons for a grid footer. `on_pick` gets the chosen view.
/// `current` is `None` when none of these views is shown (the chart is).
pub fn view_switcher(
    current: Option<GridView>,
    on_pick: impl Fn(GridView, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let mut row = h_flex().gap(px(2.));
    for v in GridView::ALL {
        let pick = on_pick.clone();
        row = row.child(
            Button::new(("grid-view", v as usize))
                .xsmall()
                .ghost()
                .label(v.label())
                .selected(Some(v) == current)
                .on_click(move |_, w, cx| pick(v, w, cx)),
        );
    }
    row.into_any_element()
}
