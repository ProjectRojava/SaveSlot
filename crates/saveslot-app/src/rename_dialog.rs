//! The small dialog that asks for the new name of an alias, a WITH query or one of its columns
//! (Phase 15g). The editor has no linked editing (S30), so the name is typed here and the
//! refactoring is refused, with its reason, until the name is acceptable.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Window, px,
};
use saveslot_lang::RenameTarget;

use crate::query_tab::QueryTab;

struct RenameDialog {
    tab: Entity<QueryTab>,
    target: RenameTarget,
    input: Entity<InputState>,
    error: Option<String>,
    _sub: Subscription,
}

impl RenameDialog {
    fn new(
        tab: Entity<QueryTab>,
        target: RenameTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = target.name.clone();
        let input = cx.new(|cx| {
            let mut s = InputState::new(window, cx);
            s.set_value(name, window, cx);
            s
        });
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.confirm(window, cx);
            }
        });
        Self {
            tab,
            target,
            input,
            error: None,
            _sub: sub,
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.input.read(cx).value().to_string();
        let at = self.target.range.start;
        let result = self
            .tab
            .update(cx, |t, cx| t.rename_at(at, &name, window, cx));
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(e) => {
                self.error = Some(e);
                cx.notify();
            }
        }
    }
}

impl Render for RenameDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let danger = cx.theme().danger;
        let mut col = v_flex()
            .gap_2()
            .p_2()
            .child(Label::new(format!(
                "Rename the {} {} everywhere it is used in this script.",
                self.target.what.label(),
                self.target.name
            )))
            .child(Input::new(&self.input));
        if let Some(e) = &self.error {
            col = col.child(Label::new(e.clone()).text_color(danger));
        }
        col.child(
            h_flex()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("rename-cancel")
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("rename-ok")
                        .primary()
                        .label("Rename")
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                ),
        )
    }
}

pub fn open(
    tab: Entity<QueryTab>,
    target: RenameTarget,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    let title = format!("Rename {}", target.what.label());
    let view = cx.new(|cx| RenameDialog::new(tab, target, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(title.clone()).width(px(460.)).child(view.clone())
    });
}
