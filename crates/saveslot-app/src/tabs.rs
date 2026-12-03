//! Workspace tab contents. Table tabs have Data | Structure | DDL sub-views; Structure and DDL are
//! placeholders until Phase 5.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AnyView, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Window, div, px,
};
use saveslot_core::RelationRef;

use crate::data_tab::DataTab;
use crate::profile_connections::ProfileConnections;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubView {
    Data,
    Structure,
    Ddl,
}

impl SubView {
    pub const ALL: [SubView; 3] = [SubView::Data, SubView::Structure, SubView::Ddl];

    pub fn label(self) -> &'static str {
        match self {
            SubView::Data => "Data",
            SubView::Structure => "Structure",
            SubView::Ddl => "DDL",
        }
    }

    /// The phase that fills this view in.
    pub fn phase(self) -> u8 {
        match self {
            SubView::Data => 3,
            SubView::Structure => 5,
            SubView::Ddl => 5,
        }
    }
}

/// A tab showing one table/view. Its entity (and the data grid inside it) lives as long as the
/// tab, so scroll position, selection and filter survive tab switches.
pub struct TableTab {
    pub object: RelationRef,
    pub sub: SubView,
    pub data: Entity<DataTab>,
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
        let data = cx.new(|cx| DataTab::new(conns, tab_id, object.clone(), window, cx));
        Self { object, sub, data }
    }
}

impl Render for TableTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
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
        let body: AnyElement = match current {
            SubView::Data => AnyView::from(self.data.clone()).into_any_element(),
            other => div()
                .p_4()
                .child(
                    Label::new(format!(
                        "{} arrives in Phase {}.",
                        other.label(),
                        other.phase()
                    ))
                    .text_color(muted)
                    .text_size(px(13.)),
                )
                .into_any_element(),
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
