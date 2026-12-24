//! Which columns of the paged grid lead to another table: those of a foreign key leaving this one,
//! real or virtual (ADR-040), and how their values are drawn (ADR-093). Following a key is
//! `data_tab::fk`.

use std::collections::HashMap;

use gpui_kit::component::table::TableState;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, Context, Focusable as _, InteractiveElement as _, IntoElement as _, MouseButton,
    MouseDownEvent, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div,
};
use saveslot_core::VirtualForeignKey;
use saveslot_core::fk_nav::{Direction, fk_links};

use super::{GridCell, PagedTableDelegate};
use crate::actions::GoToReferencedRow;
use crate::i18n::t;

#[derive(Default)]
pub(super) struct Links {
    /// The profile's virtual keys, kept so that a description arriving later still sees them.
    declared: Vec<VirtualForeignKey>,
    /// Referencing column → referenced table.
    targets: HashMap<String, String>,
}

impl PagedTableDelegate {
    /// Take the virtual foreign keys as now declared; `true` when the links changed.
    pub fn set_virtual_keys(&mut self, keys: Vec<VirtualForeignKey>) -> bool {
        self.links.declared = keys;
        self.rebuild_links()
    }

    /// The name of the table that `column` references, if it is a foreign-key column.
    pub fn link_target(&self, column: &str) -> Option<&str> {
        self.links.targets.get(column).map(String::as_str)
    }

    /// The text of `cell` as a link, when it holds a value of a foreign-key column.
    pub(super) fn render_link(
        &self,
        row: usize,
        col: usize,
        cell: &GridCell,
        cx: &mut Context<TableState<Self>>,
    ) -> Option<AnyElement> {
        if cell.is_null || cell.text.is_empty() {
            return None;
        }
        let table = self.link_target(self.column_name(col)?)?.to_owned();
        Some(
            div()
                .id("fk-link")
                .debug_selector(|| format!("fk-link-{row}-{col}"))
                .truncate()
                .text_color(cx.theme().link)
                .underline()
                .cursor_pointer()
                .child(cell.text.clone())
                .tooltip(move |window, cx| {
                    let key = if cx.platform_info().is_mac() {
                        "Cmd"
                    } else {
                        "Ctrl"
                    };
                    Tooltip::new(t!("data-follow-link", key = key, table = table.as_str()))
                        .build(window, cx)
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |t, ev: &MouseDownEvent, window, cx| {
                        // Any other click belongs to the cell: it selects, extends or edits.
                        if !ev.modifiers.secondary(cx) {
                            return;
                        }
                        cx.stop_propagation();
                        t.delegate_mut().select_cell(row, col, false);
                        // The table keeps a selected cell of its own, which the arrow keys move.
                        t.set_selected_cell(row, col, cx);
                        // The action goes to the focused element, which may be the filter box or
                        // in the other grid of a split.
                        window.focus(&t.focus_handle(cx), cx);
                        window.dispatch_action(Box::new(GoToReferencedRow), cx);
                    }),
                )
                .into_any_element(),
        )
    }

    pub(super) fn rebuild_links(&mut self) -> bool {
        let mut targets = HashMap::new();
        if let Some(desc) = self.description() {
            for link in fk_links(desc, &self.links.declared) {
                if link.direction != Direction::Outgoing {
                    continue;
                }
                for column in link.columns {
                    // The first key wins, as it does when the key is followed
                    // (`fk_nav::outgoing_through`).
                    targets
                        .entry(column)
                        .or_insert_with(|| link.other.name.clone());
                }
            }
        }
        let changed = targets != self.links.targets;
        self.links.targets = targets;
        changed
    }
}
