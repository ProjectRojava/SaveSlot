//! Bookmarked lines in the editor: the bars in the margin, kept on their lines while typing.

use gpui_kit::component::input::{GutterDecoration, GutterDecorationCollection, Input, InputState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{WindowExt as _, v_flex};
use gpui_kit::{
    AppContext as _, Context, Focusable as _, ParentElement as _, SharedString, Window,
};
use saveslot_core::bookmarks::BookmarkTarget;

use super::QueryTab;
use crate::bookmarks_panel;
use crate::i18n::t;

#[derive(Default)]
pub(super) struct Marks {
    key: Option<String>,
    /// The text the line numbers belong to.
    base: SharedString,
    lines: Vec<(u32, Option<char>)>,
    decorations: Option<GutterDecorationCollection>,
}

impl QueryTab {
    /// The line the caret is on, from 1.
    pub(crate) fn caret_line(&self, cx: &gpui_kit::App) -> u32 {
        let (text, caret) = self.draft_text(cx);
        let line = text
            .get(..caret)
            .map_or(0, |before| before.matches('\n').count());
        u32::try_from(line + 1).unwrap_or(u32::MAX)
    }

    /// Read this file's or console's bookmarks again and draw them.
    pub(crate) fn reload_marks(&mut self, cx: &mut Context<Self>) {
        let key = self.history_key(cx);
        // A console saved as a file takes its bookmarks with it.
        if let (Some(old), Some(new)) = (&self.marks.key, &key)
            && old != new
            && old.starts_with("console:")
        {
            bookmarks_panel::change(cx, |marks| marks.rename(old, new));
        }
        self.marks.lines = key
            .as_ref()
            .map_or_else(Vec::new, |key| bookmarks_panel::load(cx).lines_of(key));
        self.marks.key = key;
        self.marks.base = self.editor.read(cx).value();
        self.draw_marks(cx);
    }

    /// The text changed: bookmarks stay with their lines.
    pub(super) fn follow_marks(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        if self.marks.lines.is_empty() || self.marks.base == text {
            return;
        }
        let base = std::mem::replace(&mut self.marks.base, text.clone());
        let Some(key) = self.marks.key.clone() else {
            return;
        };
        bookmarks_panel::change(cx, |marks| marks.follow(&key, &base, &text));
        self.marks.lines = bookmarks_panel::load(cx).lines_of(&key);
        self.draw_marks(cx);
    }

    fn line_target(&self, cx: &gpui_kit::App) -> Option<BookmarkTarget> {
        Some(BookmarkTarget::Line {
            key: self.history_key(cx)?,
            line: self.caret_line(cx),
        })
    }

    pub(crate) fn toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.line_target(cx) else {
            return;
        };
        bookmarks_panel::change(cx, |marks| {
            marks.toggle(target, "");
            true
        });
        self.reload_marks(cx);
    }

    /// Give the caret's line the digit or letter `c`.
    pub(crate) fn mnemonic_bookmark(&mut self, c: char, cx: &mut Context<Self>) {
        let Some(target) = self.line_target(cx) else {
            return;
        };
        bookmarks_panel::change(cx, |marks| marks.set_mnemonic(target, "", c));
        self.reload_marks(cx);
    }

    /// Ask for the digit or letter of the caret's line.
    pub(super) fn ask_mnemonic(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx));
        let me = cx.entity();
        let focus = input.read(cx).focus_handle(cx);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, input) = (me.clone(), input.clone());
            alert
                .title(t!("bookmarks-mnemonic"))
                .description(v_flex().child(Input::new(&input)))
                .ok_text(t!("files-ok"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    if let Some(c) = input.read(cx).value().trim().chars().next() {
                        me.update(cx, |q, cx| q.mnemonic_bookmark(c, cx));
                    }
                    true
                })
        });
        window.focus(&focus, cx);
    }

    /// The bars in the margin: the accent colour, or the warning colour with a digit or letter.
    fn draw_marks(&mut self, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let (plain, named) = (theme.primary, theme.warning);
        let text = &self.marks.base;
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        let decorations: Vec<GutterDecoration> = self
            .marks
            .lines
            .iter()
            .filter_map(|(line, mnemonic)| {
                let start = *starts.get((*line as usize).checked_sub(1)?)?;
                let end = starts
                    .get(*line as usize)
                    .map_or(text.len(), |next| next - 1);
                let end = end.max((start + 1).min(text.len()));
                let color = if mnemonic.is_some() { named } else { plain };
                Some(GutterDecoration::new(start..end).with_color(color))
            })
            .collect();
        match &self.marks.decorations {
            Some(collection) => collection.set(decorations, cx),
            // The strip in the margin appears with the first bookmark.
            None if !decorations.is_empty() => {
                let collection = self.editor.update(cx, |e, cx| {
                    e.create_gutter_decorations_collection(decorations, cx)
                });
                self.marks.decorations = Some(collection);
            }
            None => {}
        }
    }

    /// The lines marked in the margin, from 1.
    #[cfg(test)]
    pub(crate) fn marked_lines(&self, cx: &gpui_kit::App) -> Vec<u32> {
        let text = self.editor.read(cx).value();
        self.marks.decorations.as_ref().map_or_else(Vec::new, |d| {
            d.get_ranges(cx)
                .iter()
                .filter_map(|r| {
                    let before = text.get(..r.start)?;
                    u32::try_from(before.matches('\n').count() + 1).ok()
                })
                .collect()
        })
    }
}
