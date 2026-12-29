//! Bookmarks: reading and writing them, and the window that lists them.

use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use saveslot_core::bookmarks::{Bookmark, BookmarkTarget, Bookmarks};
use saveslot_core::keymap::Area;

use crate::history_view::key_path;
use crate::i18n::t;
use crate::keymap::shown;
use crate::state::AppState;
use crate::ui;

fn places(cx: &App) -> (Option<PathBuf>, PathBuf) {
    let root = crate::workspace_state::current(cx).map(|w| w.read(cx).open.root.clone());
    (root, cx.global::<AppState>().store.config_dir.clone())
}

pub(crate) fn load(cx: &App) -> Bookmarks {
    let (root, config) = places(cx);
    saveslot_store::load_bookmarks(root.as_deref(), &config)
}

/// Change the bookmarks; written when `change` says something did.
pub(crate) fn change(cx: &App, change: impl FnOnce(&mut Bookmarks) -> bool) {
    let (root, config) = places(cx);
    let mut marks = saveslot_store::load_bookmarks(root.as_deref(), &config);
    if change(&mut marks)
        && let Err(e) = saveslot_store::save_bookmarks(root.as_deref(), &config, &marks)
    {
        tracing::warn!(error = %e, "could not save the bookmarks");
    }
}

/// A row of the window.
#[derive(Debug, Clone)]
pub struct BookmarkRow {
    pub bookmark: Bookmark,
    /// `file.sql:12`, or what the object is called.
    pub title: String,
    /// The bookmarked line.
    pub detail: String,
}

pub enum BookmarksEvent {
    Jump(BookmarkTarget),
}

impl EventEmitter<BookmarksEvent> for BookmarksView {}

pub struct BookmarksView {
    /// The text and title of each open tab, by history key.
    open: Vec<(String, String, String)>,
    rows: Vec<BookmarkRow>,
}

impl BookmarksView {
    pub fn new(open: Vec<(String, String, String)>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            open,
            rows: Vec::new(),
        };
        this.reload(cx);
        this
    }

    fn row(&self, bookmark: Bookmark, root: Option<&PathBuf>) -> BookmarkRow {
        let (title, detail) = match &bookmark.target {
            BookmarkTarget::Object(o) => (format!("{} {}", o.kind, bookmark.text), String::new()),
            BookmarkTarget::Line { key, line } => {
                let tab = self.open.iter().find(|(k, ..)| k == key);
                let path = key_path(key);
                let name = match (&path, tab) {
                    (Some(path), _) => root
                        .and_then(|r| path.strip_prefix(r).ok())
                        .unwrap_or(path)
                        .display()
                        .to_string(),
                    (None, Some((_, _, title))) => title.clone(),
                    (None, None) => key.clone(),
                };
                let text = tab.map(|(_, text, _)| text.clone()).or_else(|| {
                    saveslot_store::read_text(path.as_ref()?)
                        .ok()
                        .map(|f| f.text)
                });
                let detail = text
                    .as_deref()
                    .and_then(|t| t.lines().nth((*line as usize).saturating_sub(1)))
                    .map_or_else(String::new, |l| l.trim().chars().take(120).collect());
                (format!("{name}:{line}"), detail)
            }
        };
        BookmarkRow {
            bookmark,
            title,
            detail,
        }
    }

    /// Lettered and numbered ones first, in their order; the rest as they were added.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let root = places(cx).0;
        let mut items = load(cx).items;
        items.sort_by_key(|b| (b.mnemonic.is_none(), b.mnemonic));
        self.rows = items
            .into_iter()
            .map(|b| self.row(b, root.as_ref()))
            .collect();
        cx.notify();
    }

    #[cfg(test)]
    pub fn rows(&self) -> &[BookmarkRow] {
        &self.rows
    }

    pub fn jump(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(ix) {
            cx.emit(BookmarksEvent::Jump(row.bookmark.target.clone()));
        }
    }

    fn remove(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(target) = self.rows.get(ix).map(|r| r.bookmark.target.clone()) else {
            return;
        };
        change(cx, |marks| {
            marks.items.retain(|b| b.target != target);
            true
        });
        self.reload(cx);
    }
}

fn empty_text(cx: &App) -> String {
    match shown("ToggleBookmark", Area::SqlEditor, cx) {
        Some(keys) => t!("bookmarks-empty", keys = keys),
        None => t!("bookmarks-empty-no-shortcut"),
    }
}

impl Render for BookmarksView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let mut list = v_flex().id("bookmarks").max_h(px(420.)).overflow_y_scroll();
        if self.rows.is_empty() {
            list = list.child(div().text_color(muted).child(empty_text(cx)));
        }
        for (ix, row) in self.rows.iter().enumerate() {
            let mnemonic = row.bookmark.mnemonic.map_or_else(String::new, String::from);
            list = list.child(
                h_flex()
                    .id(("bookmark", ix))
                    .gap(ui::space::SM)
                    .px(ui::space::SM)
                    .py(ui::space::XS)
                    .rounded(ui::RADIUS)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(div().w(px(16.)).child(mnemonic))
                    .child(div().child(row.title.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(row.detail.clone()),
                    )
                    .child(
                        Button::new(("bookmark-remove", ix))
                            .xsmall()
                            .label(t!("bookmarks-remove"))
                            .with_variant(crate::ui::destructive(cx))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                v.remove(ix, cx)
                            })),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| v.jump(ix, cx))),
            );
        }
        list
    }
}
