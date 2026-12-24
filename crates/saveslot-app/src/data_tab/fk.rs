//! Foreign-key navigation in the data view (Phase 12e, ADR-040): **Go to referenced row** from a
//! foreign-key cell, and **Show referencing rows** from any row, through a picker of the keys
//! that point at this table. The links and filters come from `saveslot_core::fk_nav`; the
//! main window opens (or reuses) the other table's tab with those filters as value filters, so a
//! navigated tab is an ordinary filtered table tab. The **detail split** is a second data view
//! below the grid, on its own data session, whose value filters follow the selected row.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, IntoElement as _,
    ParentElement as _, Styled as _, Subscription, Window, div, relative,
};
use saveslot_core::fk_nav::{Direction, FkLink, fk_links, outgoing_through, row_filters};
use saveslot_core::{RelationRef, ValueFilter};

use super::DataTab;
use crate::notify::{Notice, Severity, notify};
use crate::ui;

pub enum DataTabEvent {
    /// Open `target` filtered to `filters`, from the tab `from`.
    Navigate {
        target: RelationRef,
        filters: Vec<ValueFilter>,
        from: u64,
    },
    /// Go back to the tab navigation came from.
    Back(u64),
}

impl EventEmitter<DataTabEvent> for DataTab {}

/// Data-session ids of detail views: the owning tab's id with this bit set. Tab ids count up from
/// 1, so they never reach it.
const DETAIL_TAB_BIT: u64 = 1 << 62;

/// The data-session id of `tab`'s detail view, closed with the tab.
pub fn detail_tab_id(tab: u64) -> u64 {
    tab | DETAIL_TAB_BIT
}

/// The detail split: the referencing rows of the selected row through `link`.
pub(super) struct Detail {
    link: FkLink,
    view: Entity<DataTab>,
    /// The filters last given to `view`, so a repaint with the same row changes nothing.
    shown: Option<Vec<ValueFilter>>,
    _sub: Subscription,
}

/// Where a navigated tab came from, for its back button.
#[derive(Clone)]
pub(super) struct CameFrom {
    pub tab: u64,
    pub title: String,
}

impl DataTab {
    fn links(&self, cx: &gpui_kit::App) -> Vec<FkLink> {
        let declared = self.conns.read(cx).virtual_schema.clone();
        self.table()
            .and_then(|t| t.read(cx).delegate().description().cloned())
            .map(|d| fk_links(&d, &declared.foreign_keys))
            .unwrap_or_default()
    }

    fn say(window: &mut Window, cx: &mut Context<Self>, text: String) {
        notify(window, cx, Notice::new(Severity::Info, "Foreign key", text));
    }

    /// The links leaving this table through the selected cell's column (Ctrl/Cmd+B).
    pub(super) fn go_to_referenced_row(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        // An open cell editor stores its text on blur, which comes after this: without storing it
        // here the key would be followed by its old value, and past the pending-changes guard.
        if table.read(cx).delegate().editing_cell().is_some()
            && !self.finish_cell_edit(None, true, window, cx)
        {
            return;
        }
        let links = self.links(cx);
        let (filters, link) = {
            let d = table.read(cx).delegate();
            let Some((row, col)) = d.focus.or(d.anchor) else {
                return;
            };
            let Some(name) = d.column_name(col).map(str::to_owned) else {
                return;
            };
            let Some(link) = outgoing_through(&links, &name).first().copied().cloned() else {
                return Self::say(window, cx, format!("{name} is not a foreign key column."));
            };
            let Some(desc) = d.description() else {
                return;
            };
            (
                row_filters(desc, &link, |c| d.value_by_name(row, c, false)),
                link,
            )
        };
        match filters {
            Ok(filters) => cx.emit(DataTabEvent::Navigate {
                target: link.other,
                filters,
                from: self.tab_id,
            }),
            Err(e) => Self::say(window, cx, format!("{}: {e}.", link.name)),
        }
    }

    /// Open the picker of the keys pointing at this table.
    pub(super) fn open_referencing_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .links(cx)
            .iter()
            .any(|l| l.direction == Direction::Incoming)
        {
            return Self::say(window, cx, "No other table references this one.".into());
        }
        self.referencing_picker = true;
        cx.notify();
    }

    /// The referencing rows of the selected row through `link`.
    fn show_referencing(&mut self, link: FkLink, window: &mut Window, cx: &mut Context<Self>) {
        let Some(table) = self.table().cloned() else {
            return;
        };
        let filters = {
            let d = table.read(cx).delegate();
            let Some((row, _)) = d.focus.or(d.anchor) else {
                return Self::say(window, cx, "Select a row first.".into());
            };
            let Some(desc) = d.description() else {
                return;
            };
            row_filters(desc, &link, |c| d.value_by_name(row, c, true))
        };
        self.referencing_picker = false;
        match filters {
            Ok(filters) => cx.emit(DataTabEvent::Navigate {
                target: link.other,
                filters,
                from: self.tab_id,
            }),
            Err(e) => Self::say(window, cx, format!("{}: {e}.", link.name)),
        }
        cx.notify();
    }

    /// Open the detail split below the grid for `link`, replacing one already open.
    fn show_below(&mut self, link: FkLink, window: &mut Window, cx: &mut Context<Self>) {
        // A detail's own detail would share its session id; one level is enough.
        if self.tab_id & DETAIL_TAB_BIT != 0 {
            return Self::say(
                window,
                cx,
                "Open this table in a tab to show its referencing rows below.".into(),
            );
        }
        self.close_detail(cx);
        let id = detail_tab_id(self.tab_id);
        let target = link.other.clone();
        let conns = self.conns.clone();
        let view = cx.new(|cx| DataTab::new(conns, id, target, None, window, cx));
        // Navigating from inside the detail opens tabs as if from this tab.
        let from = self.tab_id;
        let sub = cx.subscribe(&view, move |_, _, ev: &DataTabEvent, cx| {
            if let DataTabEvent::Navigate {
                target, filters, ..
            } = ev
            {
                cx.emit(DataTabEvent::Navigate {
                    target: target.clone(),
                    filters: filters.clone(),
                    from,
                });
            }
        });
        self.detail = Some(Detail {
            link,
            view,
            shown: None,
            _sub: sub,
        });
        self.referencing_picker = false;
        self.follow_selection(window, cx);
        cx.notify();
    }

    pub(super) fn close_detail(&mut self, cx: &mut Context<Self>) {
        if self.detail.take().is_some() {
            let id = detail_tab_id(self.tab_id);
            self.conns.update(cx, |c, cx| c.close_data_session(id, cx));
            cx.notify();
        }
    }

    /// Point the detail at the selected row's referencing rows. A row without a usable key (none
    /// selected, NULL, a new row) leaves it as it was.
    pub(super) fn follow_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(detail), Some(table)) = (&self.detail, self.table().cloned()) else {
            return;
        };
        let filters = {
            let d = table.read(cx).delegate();
            let (Some((row, _)), Some(desc)) = (d.focus.or(d.anchor), d.description()) else {
                return;
            };
            row_filters(desc, &detail.link, |c| d.value_by_name(row, c, true))
        };
        let Ok(filters) = filters else {
            return;
        };
        if detail.shown.as_ref() == Some(&filters) {
            return;
        }
        let view = detail.view.clone();
        if let Some(d) = self.detail.as_mut() {
            d.shown = Some(filters.clone());
        }
        view.update(cx, |v, cx| v.navigate_here(filters, None, window, cx));
    }

    /// The detail split, below the grid.
    pub(super) fn render_detail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let detail = self.detail.as_ref()?;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let link = detail.link.clone();
        Some(
            gpui_kit::component::v_flex()
                .h(relative(0.45))
                .flex_shrink_0()
                .border_t_1()
                .border_color(border)
                .child(
                    h_flex()
                        .gap(ui::space::SM)
                        .px(ui::space::SM)
                        .py(ui::space::XS)
                        .text_size(ui::text::SM)
                        .child(div().flex_1().text_color(muted).child(format!(
                            "Rows referencing the selected row: {}",
                            link.label()
                        )))
                        .child(
                            Button::new("fk-detail-open")
                                .xsmall()
                                .ghost()
                                .label("Open in tab")
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.show_referencing(link.clone(), w, cx)
                                })),
                        )
                        .child(
                            Button::new("fk-detail-close")
                                .xsmall()
                                .label("Close")
                                .with_variant(crate::ui::destructive(cx))
                                .on_click(cx.listener(|this, _, _, cx| this.close_detail(cx))),
                        ),
                )
                .child(div().flex_1().min_h_0().child(detail.view.clone()))
                .into_any_element(),
        )
    }

    /// Show the rows navigation selected: the value filters become exactly `filters` (through the
    /// pending-changes guard), or wait for the grid when it is not loaded yet.
    pub fn navigate_here(
        &mut self,
        filters: Vec<ValueFilter>,
        came_from: Option<(u64, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Following a key in the detail split below leaves this grid's editor open, and its blur
        // comes after this: store its text first, so the pending-changes guard sees it.
        if self
            .table()
            .is_some_and(|t| t.read(cx).delegate().editing_cell().is_some())
            && !self.finish_cell_edit(None, false, window, cx)
        {
            return;
        }
        self.came_from = came_from.map(|(tab, title)| CameFrom { tab, title });
        if self.table().is_some() {
            self.update_value_filters(window, cx, move |v| *v = filters.clone());
        } else {
            self.pending_value_filters = Some(filters);
        }
        cx.notify();
    }

    /// The picker and the back button, under the filter bar.
    pub(super) fn render_navigation(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let back = self.came_from.clone();
        let picker = self.referencing_picker;
        if back.is_none() && !picker {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let mut row = h_flex()
            .flex_wrap()
            .gap(ui::space::XS)
            .px(ui::space::SM)
            .pb(ui::space::SM)
            .text_size(ui::text::SM);
        if let Some(b) = back {
            let tab = b.tab;
            row = row.child(
                Button::new("fk-back")
                    .xsmall()
                    .ghost()
                    .label(format!("← Back to {}", b.title))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(DataTabEvent::Back(tab)))),
            );
        }
        if picker {
            row = row.child(
                div()
                    .text_color(muted)
                    .child("Show rows referencing this row in:"),
            );
            for (i, link) in self
                .links(cx)
                .into_iter()
                .filter(|l| l.direction == Direction::Incoming)
                .enumerate()
            {
                let label = link.label();
                let below = link.clone();
                row = row
                    .child(
                        Button::new(("fk-referencing", i))
                            .xsmall()
                            .outline()
                            .label(label)
                            .tooltip("Open the referencing rows in a tab")
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.show_referencing(link.clone(), w, cx)
                            })),
                    )
                    .child(
                        Button::new(("fk-referencing-below", i))
                            .xsmall()
                            .ghost()
                            .label("Show below")
                            .on_click(cx.listener(move |this, _, w, cx| {
                                this.show_below(below.clone(), w, cx)
                            })),
                    );
            }
            row = row.child(
                Button::new("fk-picker-close")
                    .xsmall()
                    .ghost()
                    .label("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.referencing_picker = false;
                        cx.notify();
                    })),
            );
        }
        Some(row.into_any_element())
    }

    /// Open the detail split through the incoming link at `index`; the detail view.
    #[cfg(test)]
    pub fn show_below_for_test(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DataTab>> {
        let link = self
            .links(cx)
            .into_iter()
            .filter(|l| l.direction == Direction::Incoming)
            .nth(index)?;
        self.show_below(link, window, cx);
        self.detail.as_ref().map(|d| d.view.clone())
    }

    #[cfg(test)]
    pub fn go_to_referenced_row_for_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to_referenced_row(window, cx);
    }

    /// Show referencing rows through the incoming link at `index` (in [`fk_links`] order).
    #[cfg(test)]
    pub fn show_referencing_for_test(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(link) = self
            .links(cx)
            .into_iter()
            .filter(|l| l.direction == Direction::Incoming)
            .nth(index)
        {
            self.show_referencing(link, window, cx);
        }
    }
}
