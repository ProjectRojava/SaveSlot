//! The console's and file's side of local history: what its key is, and when it is kept.

use std::time::Duration;

use gpui_kit::{Context, Window};
use saveslot_store::{SnapshotReason, TextFile};

use super::{QueryEvent, QueryTab};
use crate::history_view;

impl QueryTab {
    /// `file:<path>`, or `console:<profile>/<number>` for a console.
    pub(crate) fn history_key(&self, cx: &gpui_kit::App) -> Option<String> {
        match (&self.file, self.param_slot) {
            (Some(file), _) => Some(history_view::file_key(&file.path)),
            (None, Some(slot)) => {
                Some(format!("console:{}/{slot}", self.conns.read(cx).profile.id))
            }
            (None, None) => None,
        }
    }

    /// The editor's text as the file would hold it (line ends, byte-order mark).
    pub(crate) fn text_as_stored(&self, cx: &gpui_kit::App) -> String {
        let text = self.text(cx);
        match &self.file {
            Some(file) => {
                let out = TextFile {
                    text,
                    ..file.disk.clone()
                };
                String::from_utf8(out.bytes()).unwrap_or(out.text)
            }
            None => text,
        }
    }

    pub(crate) fn snapshot(&mut self, reason: SnapshotReason, cx: &mut Context<Self>) {
        self.keep_text(reason, None, cx);
    }

    /// Keep the text under a label naming the refactoring that is about to change it.
    pub(super) fn snapshot_before_refactoring(&mut self, label: &str, cx: &mut Context<Self>) {
        self.keep_text(SnapshotReason::Refactor, Some(label), cx);
    }

    fn keep_text(&mut self, reason: SnapshotReason, label: Option<&str>, cx: &mut Context<Self>) {
        let Some(key) = self.history_key(cx) else {
            return;
        };
        let text = self.text_as_stored(cx);
        if text.trim().is_empty() {
            return;
        }
        history_view::keep(&key, &text, reason, label, cx);
        self.edited = false;
        self.last_snapshot = cx.background_executor().now();
    }

    /// Keep what was typed, once `every` has passed since the last snapshot.
    pub(crate) fn snapshot_if_due(&mut self, every: Duration, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if self.edited && now.saturating_duration_since(self.last_snapshot) >= every {
            self.snapshot(SnapshotReason::Interval, cx);
        }
    }

    /// The text changed: there is something the next timed snapshot should keep.
    pub(super) fn note_edit(&mut self, cx: &gpui_kit::App) {
        let text = self.editor.read(cx).value();
        if self.edit_seen != *text {
            self.edit_seen = text;
            self.edited = true;
        }
    }

    /// Put a snapshot of this tab back: what is here is kept first, and a file is saved.
    pub(crate) fn restore_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.snapshot(SnapshotReason::Restore, cx);
        self.replace_text(history_view::editor_form(text), window, cx);
        self.sync_file_dirty(cx);
        if self.file.is_some() {
            self.save_file(window, cx);
        }
    }

    /// Ask the main window to show this tab's local history.
    pub(crate) fn show_history(&mut self, cx: &mut Context<Self>) {
        cx.emit(QueryEvent::ShowHistory);
    }
}
