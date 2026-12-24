//! A file against its text at `HEAD`: the bars in the margin and *Diff with HEAD*.

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{GutterDecoration, GutterDecorationCollection};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::{
    AppContext as _, Context, ParentElement as _, SharedString, Styled as _, Task, Window, div, px,
};
use saveslot_core::text_diff::{LineChange, diff_text, line_changes};

use super::QueryTab;
use crate::diff_view::DiffView;
use crate::i18n::t;
use crate::workspace_state;

#[derive(Default)]
pub(super) struct GitMarks {
    /// The read of the status this `head` belongs to.
    generation: u64,
    head: Option<Arc<str>>,
    /// The text `changes` belong to.
    seen: SharedString,
    changes: Vec<(Range<usize>, LineChange)>,
    decorations: Option<GutterDecorationCollection>,
    /// Dropped, and so stopped, when a newer one starts.
    load: Option<Task<()>>,
    compare: Option<Task<()>>,
}

impl QueryTab {
    /// Read the file's text at `HEAD` again.
    pub(crate) fn load_head(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = workspace_state::current(cx) else {
            return;
        };
        let w = workspace.read(cx);
        self.git.generation = w.git_generation();
        let root = w.open.root.clone();
        let path = self
            .file
            .as_ref()
            .map(|f| f.path.clone())
            .filter(|p| w.holds(p) && w.git_status().is_some());
        let Some(path) = path else {
            self.git.load = None;
            self.set_head(None, cx);
            return;
        };
        self.git.load = Some(cx.spawn(async move |this, cx| {
            let head = cx
                .background_spawn(async move {
                    // A repository that cannot be read is said once, in the status bar.
                    saveslot_store::head_text(&root, &path).ok().flatten()
                })
                .await;
            this.update(cx, |this, cx| this.set_head(head.map(Into::into), cx))
                .ok();
        }));
    }

    /// The status was read again: `HEAD` may have moved.
    pub(super) fn follow_git_status(&mut self, cx: &mut Context<Self>) {
        let now = workspace_state::current(cx).map(|w| w.read(cx).git_generation());
        if now.is_some_and(|now| now != self.git.generation) {
            self.load_head(cx);
        }
    }

    fn set_head(&mut self, head: Option<Arc<str>>, cx: &mut Context<Self>) {
        if self.git.head == head {
            return;
        }
        self.git.head = head;
        self.compare_with_head(cx);
        cx.notify();
    }

    /// The text changed.
    pub(super) fn follow_head(&mut self, cx: &mut Context<Self>) {
        if self.git.head.is_some() && self.git.seen != self.editor.read(cx).value() {
            self.compare_with_head(cx);
        }
    }

    fn compare_with_head(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        self.git.seen = text.clone();
        let Some(head) = self.git.head.clone() else {
            self.git.compare = None;
            self.git.changes.clear();
            self.draw_changes(cx);
            return;
        };
        self.git.compare = Some(cx.spawn(async move |this, cx| {
            let changes = cx
                .background_spawn(async move { line_changes(&head, &text) })
                .await;
            this.update(cx, |this, cx| {
                this.git.changes = changes;
                this.draw_changes(cx);
            })
            .ok();
        }));
    }

    fn draw_changes(&mut self, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let (added, modified, deleted) = (theme.success, theme.info, theme.danger);
        let len = self.git.seen.len();
        let decorations: Vec<GutterDecoration> = self
            .git
            .changes
            .iter()
            .map(|(range, change)| {
                let (color, end) = match change {
                    // An empty range is drawn between two lines.
                    LineChange::Deleted => (deleted, range.end),
                    LineChange::Added => (added, range.end.max((range.start + 1).min(len))),
                    LineChange::Modified => (modified, range.end.max((range.start + 1).min(len))),
                };
                GutterDecoration::new(range.start..end).with_color(color)
            })
            .collect();
        match &self.git.decorations {
            Some(collection) => collection.set(decorations, cx),
            None if !decorations.is_empty() => {
                let collection = self.editor.update(cx, |e, cx| {
                    e.create_gutter_decorations_collection(decorations, cx)
                });
                self.git.decorations = Some(collection);
            }
            None => {}
        }
        cx.notify();
    }

    /// Whether there is a text at `HEAD` to compare with.
    pub(super) fn has_head(&self) -> bool {
        self.git.head.is_some()
    }

    pub(crate) fn diff_with_head(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(head) = self.git.head.clone() else {
            return;
        };
        let diff = diff_text(&head, &self.editor.read(cx).value());
        let view = cx.new(|cx| {
            DiffView::text(
                t!("git-head").into(),
                t!("history-current").into(),
                diff,
                cx,
            )
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(t!("git-diff-title"))
                .width(px(920.))
                .child(div().h(px(520.)).child(view.clone()))
        });
    }

    #[cfg(test)]
    pub(crate) fn head_for_test(&self) -> Option<&str> {
        self.git.head.as_deref()
    }

    /// The changed lines drawn in the margin: the first line of each run, from 1.
    #[cfg(test)]
    pub(crate) fn git_marks_for_test(&self, cx: &gpui_kit::App) -> Vec<(u32, LineChange)> {
        let drawn = self
            .git
            .decorations
            .as_ref()
            .map_or_else(Vec::new, |d| d.get_ranges(cx));
        assert_eq!(drawn.len(), self.git.changes.len(), "every change is drawn");
        drawn
            .iter()
            .zip(&self.git.changes)
            .filter_map(|(range, (_, change))| {
                let before = self.git.seen.get(..range.start)?;
                Some((
                    u32::try_from(before.matches('\n').count() + 1).ok()?,
                    *change,
                ))
            })
            .collect()
    }
}
