//! Workspace tab contents: table tabs with Data | Structure | DDL sub-views.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AnyView, AppContext as _, Context, Entity, EventEmitter, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window, div,
};
use saveslot_core::RelationRef;

use crate::data_tab::DataTab;
use crate::info_tab::InfoTab;
use crate::profile_connections::ProfileConnections;
use crate::structure::{Mode, StructureEvent, StructureTab};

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

    pub fn label(self) -> &'static str {
        match self {
            SubView::Data => "Data",
            SubView::Structure => "Structure",
            SubView::Ddl => "DDL",
            SubView::Info => "Info",
        }
    }
}

/// What a table tab asks the workspace to do.
pub enum TableTabEvent {
    /// Open (or focus) another table, e.g. a foreign key target.
    Open(RelationRef),
    OpenQuery {
        database: String,
        sql: String,
    },
}

impl EventEmitter<TableTabEvent> for TableTab {}

/// A tab showing one table/view. Its entity (and the data grid inside it) lives as long as the
/// tab, so scroll position, selection and filter survive tab switches.
pub struct TableTab {
    pub object: RelationRef,
    pub sub: SubView,
    pub data: Entity<DataTab>,
    pub structure: Entity<StructureTab>,
    pub info: Entity<InfoTab>,
    _sub: Subscription,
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
        let data = cx.new(|cx| DataTab::new(conns.clone(), tab_id, object.clone(), window, cx));
        let info = cx.new(|_| InfoTab::new(conns.clone(), object.clone()));
        let structure = cx.new(|_| StructureTab::new(conns, object.clone()));
        // The description is cheap and also feeds the sidebar's lock badge, so load it right away.
        structure.update(cx, |s, cx| s.ensure_loaded(cx));
        let sub_handle = cx.subscribe(&structure, |_, _, ev: &StructureEvent, cx| match ev {
            StructureEvent::Open(r) => cx.emit(TableTabEvent::Open(r.clone())),
            StructureEvent::OpenQuery { database, sql } => cx.emit(TableTabEvent::OpenQuery {
                database: database.clone(),
                sql: sql.clone(),
            }),
        });
        Self {
            object,
            sub,
            data,
            structure,
            info,
            _sub: sub_handle,
        }
    }
}

impl Render for TableTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.sub;
        let buttons = SubView::ALL.iter().map(|sv| {
            let sv = *sv;
            let b = Button::new(sv.label()).small().label(sv.label());
            let b = if sv == current {
                b.primary()
            } else {
                b.ghost()
            };
            b.on_click(cx.listener(move |this, _, _, cx| {
                this.sub = sv;
                cx.notify();
            }))
        });
        let buttons: Vec<_> = buttons.collect();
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
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .gap_2()
                    .p_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(Label::new(self.object.qualified()))
                    .child(div().flex_1())
                    .children(buttons),
            )
            .child(div().flex_1().child(body))
    }
}
