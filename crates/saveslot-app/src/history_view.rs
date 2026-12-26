//! Local history (ADR-085): the snapshots of a file, a folder or a console, compared with what is
//! there now, and restored. Taking a snapshot lives here too.

use gpui_kit::component::button::ButtonVariants as _;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    px,
};
use saveslot_core::text_diff::diff_text;
use saveslot_store::{FileHistory, HistorySnapshot, SnapshotReason};

use crate::diff_view::DiffView;
use crate::i18n::t;
use crate::notify::{Notice, Severity, notify};
use crate::state::AppState;
use crate::ui;

/// Where the snapshots are kept.
pub(crate) fn history(cx: &App) -> FileHistory {
    FileHistory::new(cx.global::<AppState>().db.clone())
}

/// The key of a file or folder's history. A file that is gone keeps the path it had.
pub(crate) fn file_key(path: &Path) -> String {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    format!("file:{}", path.display())
}

/// The path a `file:` key names.
pub(crate) fn key_path(key: &str) -> Option<PathBuf> {
    key.strip_prefix("file:").map(PathBuf::from)
}

/// Returns whether it was kept.
pub(crate) fn keep(
    key: &str,
    text: &str,
    reason: SnapshotReason,
    label: Option<&str>,
    cx: &App,
) -> bool {
    let kept = history(cx).add(key, text, reason, label);
    if let Err(e) = &kept {
        tracing::warn!(error = %e, "could not keep a history snapshot");
    }
    kept.is_ok()
}

/// Keep what `paths` hold now under `label`, before something changes them. `false` when one of
/// them holds something that could not be kept (not text, too large, a failed write).
pub(crate) fn snapshot_before(
    paths: &[PathBuf],
    reason: SnapshotReason,
    label: &str,
    cx: &App,
) -> bool {
    let mut all = true;
    for path in paths {
        all &= match saveslot_store::read_text(path) {
            Ok(file) => String::from_utf8(file.bytes())
                .is_ok_and(|text| keep(&file_key(path), &text, reason, Some(label), cx)),
            Err(e) => matches!(e, saveslot_store::FileError::Missing),
        };
    }
    all
}

/// Without the byte-order mark and with `\n` line ends, as the editor holds text.
pub(crate) fn editor_form(text: &str) -> String {
    text.strip_prefix('\u{feff}')
        .unwrap_or(text)
        .replace("\r\n", "\n")
}

fn when(created: i64) -> String {
    chrono::DateTime::from_timestamp(created, 0).map_or_else(String::new, |t| {
        t.with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    })
}

fn reason_name(reason: SnapshotReason) -> String {
    match reason {
        SnapshotReason::Save => t!("history-reason-save"),
        SnapshotReason::Run => t!("history-reason-run"),
        SnapshotReason::External => t!("history-reason-external"),
        SnapshotReason::Interval => t!("history-reason-interval"),
        SnapshotReason::Refactor => t!("history-reason-refactor"),
        SnapshotReason::Migration => t!("history-reason-migration"),
        SnapshotReason::Restore => t!("history-reason-restore"),
        SnapshotReason::Manual => t!("history-reason-manual"),
    }
}

pub enum HistoryEvent {
    /// Put this text back where `key` points.
    Restore { key: String, text: String },
}

impl EventEmitter<HistoryEvent> for HistoryView {}

pub struct HistoryView {
    /// The key shown, or the folder whose files are shown.
    target: String,
    /// What the open tabs hold, by key: newer than the disk.
    open_texts: HashMap<String, String>,
    entries: Vec<HistorySnapshot>,
    selected: Option<i64>,
    /// The snapshot others are compared with, instead of the current text.
    pinned: Option<i64>,
    diff: Option<Entity<DiffView>>,
    #[cfg(test)]
    compared: Option<(String, String)>,
    task: Option<Task<()>>,
}

impl HistoryView {
    pub fn new(
        target: String,
        open_texts: HashMap<String, String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            entries: history(cx).list(&target),
            target,
            open_texts,
            selected: None,
            pinned: None,
            diff: None,
            #[cfg(test)]
            compared: None,
            task: None,
        };
        if let Some(first) = this.entries.first().map(|e| e.id) {
            this.select(first, cx);
        }
        this
    }

    #[cfg(test)]
    pub fn entries(&self) -> &[HistorySnapshot] {
        &self.entries
    }

    /// The two texts being compared, older first.
    #[cfg(test)]
    pub fn compared(&self) -> Option<(String, String)> {
        self.compared.clone()
    }

    fn entry(&self, id: i64) -> Option<&HistorySnapshot> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Show what changed from snapshot `id` to the current text (or from the pinned snapshot).
    pub fn select(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(entry) = self.entry(id).cloned() else {
            return;
        };
        self.selected = Some(id);
        let store = history(cx);
        let pinned = self.pinned.filter(|p| *p != id).and_then(|p| {
            let title = when(self.entry(p)?.created);
            Some((title, store.text(p)?))
        });
        let open = self.open_texts.get(&entry.key).cloned();
        let older_title = when(entry.created);
        self.task = Some(cx.spawn(async move |this, cx| {
            let (left, right, titles, diff) = cx
                .background_spawn(async move {
                    let snapshot = store.text(id).unwrap_or_default();
                    let (left_title, left, right_title, right) = match pinned {
                        Some((title, text)) => (title, text, older_title, snapshot),
                        None => {
                            let now = open.or_else(|| {
                                let path = key_path(&entry.key)?;
                                let file = saveslot_store::read_text(&path).ok()?;
                                Some(file.text)
                            });
                            (
                                older_title,
                                snapshot,
                                t!("history-current"),
                                now.unwrap_or_default(),
                            )
                        }
                    };
                    let (left, right) = (editor_form(&left), editor_form(&right));
                    let diff = diff_text(&left, &right);
                    (left, right, (left_title, right_title), diff)
                })
                .await;
            this.update(cx, |v, cx| {
                v.diff =
                    Some(cx.new(|cx| DiffView::text(titles.0.into(), titles.1.into(), diff, cx)));
                #[cfg(test)]
                {
                    v.compared = Some((left, right));
                }
                #[cfg(not(test))]
                let _ = (left, right);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn restore(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.selected.and_then(|id| self.entry(id)) else {
            return;
        };
        let (key, id) = (entry.key.clone(), entry.id);
        if let Some(text) = history(cx).text(id) {
            cx.emit(HistoryEvent::Restore { key, text });
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.entries = history(cx).list(&self.target);
        if self.selected.is_some_and(|id| self.entry(id).is_none()) {
            self.selected = None;
            self.diff = None;
        }
        cx.notify();
    }

    pub fn set_label(&mut self, id: i64, label: &str, cx: &mut Context<Self>) {
        if let Err(e) = history(cx).set_label(id, Some(label)) {
            tracing::warn!(error = %e, "could not name a history snapshot");
        }
        self.reload(cx);
    }

    pub fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.selected else { return };
        if let Err(e) = history(cx).delete(id) {
            tracing::warn!(error = %e, "could not delete a history snapshot");
        }
        self.pinned = self.pinned.filter(|p| *p != id);
        self.reload(cx);
    }

    fn ask_label(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.selected.and_then(|id| self.entry(id)) else {
            return;
        };
        let (id, label) = (entry.id, entry.label.clone().unwrap_or_default());
        let input = cx.new(|cx| InputState::new(window, cx).default_value(label));
        let me = cx.entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (me, input) = (me.clone(), input.clone());
            alert
                .title(t!("history-label"))
                .description(v_flex().child(Input::new(&input)))
                .ok_text(t!("files-ok"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let name = input.read(cx).value().to_string();
                    me.update(cx, |v, cx| v.set_label(id, &name, cx));
                    true
                })
        });
    }

    fn row(&self, entry: &HistorySnapshot, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let theme = cx.theme();
        let (muted, hover, active) = (
            theme.muted_foreground,
            theme.list_hover,
            crate::theme::tint(theme.primary, 0.2, cx),
        );
        let id = entry.id;
        // In a folder's history, which file.
        let file = (entry.key != self.target)
            .then(|| key_path(&entry.key))
            .flatten()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
        let mut about = reason_name(entry.reason);
        if let Some(label) = &entry.label {
            about = format!("{label} · {about}");
        }
        let mut row = v_flex()
            .id(("snapshot", id as usize))
            .px(ui::space::SM)
            .py(ui::space::XS)
            .rounded(ui::RADIUS)
            .cursor_pointer()
            .child(h_flex().gap(ui::space::SM).child(when(entry.created)))
            .child(div().truncate().text_color(muted).child(about))
            .on_click(cx.listener(move |v, _, _, cx| v.select(id, cx)));
        if let Some(file) = file {
            row = row.child(div().truncate().child(file));
        }
        row = if self.selected == Some(id) {
            row.bg(active)
        } else {
            row.hover(move |s| s.bg(hover))
        };
        row.into_any_element()
    }
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let rows: Vec<_> = self
            .entries
            .clone()
            .iter()
            .map(|e| self.row(e, cx))
            .collect();
        let none = self.selected.is_none();
        let pinned = self.pinned.is_some();
        let list = v_flex()
            .id("snapshots")
            .w(px(240.))
            .h_full()
            .overflow_y_scroll()
            .children(rows);
        let buttons = h_flex()
            .gap(ui::space::SM)
            .child(
                Button::new("history-restore")
                    .small()
                    .label(t!("history-restore"))
                    .disabled(none)
                    .on_click(cx.listener(|v, _, _, cx| v.restore(cx))),
            )
            .child(
                Button::new("history-pin")
                    .small()
                    .label(if pinned {
                        t!("history-unpin")
                    } else {
                        t!("history-pin")
                    })
                    .disabled(none && !pinned)
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.pinned = if v.pinned.is_some() { None } else { v.selected };
                        if let Some(id) = v.selected {
                            v.select(id, cx);
                        }
                    })),
            )
            .child(
                Button::new("history-name")
                    .small()
                    .label(t!("history-label"))
                    .disabled(none)
                    .on_click(cx.listener(|v, _, window, cx| v.ask_label(window, cx))),
            )
            .child(
                Button::new("history-delete")
                    .small()
                    .label(t!("history-delete"))
                    .disabled(none)
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|v, _, _, cx| v.delete_selected(cx))),
            );
        let shown = match &self.diff {
            Some(diff) => div().flex_1().min_h_0().child(diff.clone()),
            None => div().flex_1().text_color(muted).child(t!("history-empty")),
        };
        h_flex()
            .size_full()
            .items_start()
            .gap(ui::space::MD)
            .child(list)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap(ui::space::SM)
                    .child(buttons)
                    .child(shown),
            )
    }
}

/// Show `view` over the window.
pub(crate) fn show(title: String, view: Entity<HistoryView>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .width(px(920.))
            .child(div().h(px(520.)).child(view.clone()))
    });
}

/// Write `text` (a snapshot, as the file held it) back to `path`, keeping what is there first.
pub(crate) fn write_back(path: &Path, text: &str, window: &mut Window, cx: &mut App) -> bool {
    let kept = snapshot_before(
        &[path.to_path_buf()],
        SnapshotReason::Restore,
        &t!("history-before-restore"),
        cx,
    );
    let root = crate::workspace_state::current(cx).map(|w| w.read(cx).open.root.clone());
    let written = if !kept {
        Err(t!("history-not-kept"))
    } else if root.is_some_and(|root| crate::query_tab::leads_out(path, &root)) {
        Err(t!("file-leads-out"))
    } else {
        let file = saveslot_store::TextFile {
            text: text.to_string(),
            stamp: saveslot_store::FileStamp {
                len: 0,
                modified: None,
                hash: [0; 32],
            },
            crlf: false,
            bom: false,
        };
        path.parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .map_err(|e| e.to_string())
            .and_then(|()| saveslot_store::save_text(path, &file, None).map_err(|e| e.to_string()))
            .map(|_| ())
    };
    match written {
        Ok(()) => true,
        Err(why) => {
            notify(
                window,
                cx,
                Notice::new(Severity::Error, t!("history-not-restored"), why),
            );
            false
        }
    }
}
