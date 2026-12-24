//! Main window tab contents: table tabs with Data | Structure | DDL sub-views.

use gpui_kit::assets::IconName;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AnyView, AppContext as _, Context, Entity, EventEmitter, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div,
};
use saveslot_core::RelationRef;

use crate::data_tab::{DataTab, DataTabEvent};
use crate::i18n::t;
use crate::info_tab::InfoTab;
use crate::profile_connections::ProfileConnections;
use crate::structure::{Mode, StructureEvent, StructureTab};
use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubView {
    Data,
    Structure,
    Ddl,
    Info,
}

impl SubView {
    pub const ALL: [SubView; 4] = [
        SubView::Data,
        SubView::Structure,
        SubView::Ddl,
        SubView::Info,
    ];

    pub fn label(self) -> String {
        t!(match self {
            SubView::Data => "table-data",
            SubView::Structure => "table-structure",
            SubView::Ddl => "table-ddl",
            SubView::Info => "table-info",
        })
    }

    fn icon(self) -> IconName {
        match self {
            SubView::Data => IconName::Rows3,
            SubView::Structure => IconName::Columns3,
            SubView::Ddl => IconName::FileCode,
            SubView::Info => IconName::Info,
        }
    }
}

/// What a table tab asks the main window to do.
pub enum TableTabEvent {
    /// Open (or focus) another table, e.g. a foreign key target.
    Open(RelationRef),
    /// "Modify table…" on the Structure tab.
    Modify(RelationRef),
    OpenQuery {
        database: String,
        sql: String,
    },
    /// Foreign-key navigation: open `target` filtered to `filters`, from tab `from`.
    Navigate {
        target: RelationRef,
        filters: Vec<saveslot_core::ValueFilter>,
        from: u64,
    },
    /// Go back to tab `0` (the navigated tab's back button).
    Back(u64),
}

impl EventEmitter<TableTabEvent> for TableTab {}

/// A tab showing one table/view. Its entity (and the data grid inside it) lives as long as the
/// tab, so scroll position, selection and filter survive tab switches.
pub struct TableTab {
    pub sub: SubView,
    pub data: Entity<DataTab>,
    pub structure: Entity<StructureTab>,
    pub info: Entity<InfoTab>,
    /// The quoted name shown beside the sub-view tabs.
    title: String,
    _subs: Vec<Subscription>,
}

impl TableTab {
    pub fn new(
        object: RelationRef,
        sub: SubView,
        conns: Entity<ProfileConnections>,
        tab_id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let open = crate::data_tab::open_action(&object);
        let title = object.qualified(conns.read(cx).session.info().dialect());
        let data = cx.new(|cx| {
            DataTab::new(
                conns.clone(),
                tab_id,
                object.clone(),
                Some(open.clone()),
                window,
                cx,
            )
        });
        let info = cx.new(|_| InfoTab::new(conns.clone(), object.clone()));
        let structure = cx.new(|_| StructureTab::new(conns, object.clone()));
        // The description is cheap and also feeds the sidebar's lock badge, so load it right away,
        // as part of opening the table.
        structure.update(cx, |s, cx| {
            s.adopt_action(open);
            s.ensure_loaded(cx)
        });
        let sub_handle = cx.subscribe(&structure, |_, _, ev: &StructureEvent, cx| match ev {
            StructureEvent::Open(r) => cx.emit(TableTabEvent::Open(r.clone())),
            StructureEvent::Modify(r) => cx.emit(TableTabEvent::Modify(r.clone())),
            StructureEvent::OpenQuery { database, sql } => cx.emit(TableTabEvent::OpenQuery {
                database: database.clone(),
                sql: sql.clone(),
            }),
        });
        let data_handle = cx.subscribe(&data, |_, _, ev: &DataTabEvent, cx| match ev {
            DataTabEvent::Navigate {
                target,
                filters,
                from,
            } => cx.emit(TableTabEvent::Navigate {
                target: target.clone(),
                filters: filters.clone(),
                from: *from,
            }),
            DataTabEvent::Back(tab) => cx.emit(TableTabEvent::Back(*tab)),
        });
        Self {
            sub,
            data,
            structure,
            info,
            title,
            _subs: vec![sub_handle, data_handle],
        }
    }
}

impl Render for TableTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.sub;
        let tabs: Vec<_> = SubView::ALL
            .iter()
            .map(|sv| {
                let sv = *sv;
                ui::strip_tab(
                    ("sub-view", sv as usize),
                    sv.icon(),
                    sv.label(),
                    sv == current,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sub = sv;
                    cx.notify();
                }))
            })
            .collect();
        let body: AnyElement = match current {
            SubView::Data => AnyView::from(self.data.clone()).into_any_element(),
            SubView::Info => {
                self.info.update(cx, |i, cx| i.ensure_loaded(cx));
                AnyView::from(self.info.clone()).into_any_element()
            }
            other => {
                let mode = if other == SubView::Ddl {
                    Mode::Ddl
                } else {
                    Mode::Structure
                };
                self.structure.update(cx, |s, cx| {
                    s.mode = mode;
                    s.ensure_loaded(cx);
                });
                AnyView::from(self.structure.clone()).into_any_element()
            }
        };
        let muted = cx.theme().muted_foreground;
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h(ui::TAB_HEIGHT)
                    .pr(ui::space::MD)
                    .bg(cx.theme().tab_bar)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .children(tabs)
                    .child(ui::spacer())
                    .child(
                        h_flex()
                            .gap(ui::space::XS)
                            .min_w_0()
                            .text_size(ui::text::SM)
                            .text_color(muted)
                            .child(Icon::new(IconName::Table).size_3())
                            .child(self.title.clone()),
                    ),
            )
            .child(div().flex_1().min_h_0().child(body))
    }
}
