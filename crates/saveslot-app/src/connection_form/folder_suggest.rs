//! The folder field's list of existing folders: typing filters it (`folders::matching`), Down
//! opens it with every folder, Enter or a click puts the folder in the field. A new folder is
//! still made by typing a path that does not exist yet.

use std::collections::BTreeSet;

use gpui_kit::component::IndexPath;
use gpui_kit::component::input::InputState;
use gpui_kit::component::list::{ListDelegate, ListItem, ListState};
use gpui_kit::{App, Context, Entity, ParentElement as _, Task, Window, div};
use saveslot_core::folders::matching;

pub(super) struct FolderSuggest {
    input: Entity<InputState>,
    paths: BTreeSet<String>,
    items: Vec<String>,
    selected: Option<IndexPath>,
}

impl FolderSuggest {
    pub fn new(input: Entity<InputState>) -> Self {
        Self {
            input,
            paths: BTreeSet::new(),
            items: Vec::new(),
            selected: None,
        }
    }

    pub fn set_paths(&mut self, paths: BTreeSet<String>) {
        self.paths = paths;
    }

    pub fn paths(&self) -> &BTreeSet<String> {
        &self.paths
    }

    #[cfg(test)]
    pub fn items_for_test(&self) -> &[String] {
        &self.items
    }
}

impl ListDelegate for FolderSuggest {
    type Item = ListItem;

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.items = matching(&self.paths, query);
        self.selected = None;
        cx.notify();
        Task::ready(())
    }

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.items.len()
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let path = self.items.get(ix.row)?.clone();
        Some(ListItem::new(ix.row).child(div().child(path)))
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(path) = self.selected.and_then(|ix| self.items.get(ix.row)).cloned() else {
            return;
        };
        self.input
            .update(cx, |input, cx| input.replace_all(path.as_str(), window, cx));
    }
}
