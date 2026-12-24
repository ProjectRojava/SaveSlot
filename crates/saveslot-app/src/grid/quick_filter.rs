//! The per-column quick filter (Phase 12d): a small bar above a grid that turns "contains",
//! "equals", a range or a NULL test on one column into [`ValueFilter`]s. The grid that opened it
//! applies them its own way: a table on the server, as bound parameters (ADR-037); query results
//! locally, with typed comparison (`ValueFilter::matches`). The bar itself never filters.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Selectable as _, Sizable as _, h_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, div,
};
use saveslot_core::{ValueFilter, ValueOp};

use crate::ui;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickOp {
    Contains,
    Equals,
    Range,
    IsNull,
    IsNotNull,
}

impl QuickOp {
    const ALL: [QuickOp; 5] = [
        QuickOp::Contains,
        QuickOp::Equals,
        QuickOp::Range,
        QuickOp::IsNull,
        QuickOp::IsNotNull,
    ];

    fn label(self) -> &'static str {
        match self {
            QuickOp::Contains => "contains",
            QuickOp::Equals => "equals",
            QuickOp::Range => "from … to",
            QuickOp::IsNull => "is NULL",
            QuickOp::IsNotNull => "is not NULL",
        }
    }
}

/// The conditions for `op` with the typed `value` (and `to`, a range's upper end). Text is taken
/// as typed, without trimming: spaces can matter in a value. A range needs at least one end and
/// leaves an empty end open.
pub fn quick_filters(
    column: &str,
    type_name: &str,
    op: QuickOp,
    value: &str,
    to: &str,
) -> Result<Vec<ValueFilter>, &'static str> {
    let f = |op, values: &[&str]| ValueFilter {
        column: column.to_owned(),
        type_name: type_name.to_owned(),
        op,
        values: values.iter().map(|v| (*v).to_owned()).collect(),
    };
    Ok(match op {
        QuickOp::IsNull => vec![f(ValueOp::IsNull, &[])],
        QuickOp::IsNotNull => vec![f(ValueOp::IsNotNull, &[])],
        QuickOp::Contains | QuickOp::Equals if value.is_empty() => {
            return Err("Type a value to filter by.");
        }
        QuickOp::Contains => vec![f(ValueOp::Contains, &[value])],
        QuickOp::Equals => vec![f(ValueOp::Eq, &[value])],
        QuickOp::Range => {
            let mut out = Vec::new();
            if !value.is_empty() {
                out.push(f(ValueOp::AtLeast, &[value]));
            }
            if !to.is_empty() {
                out.push(f(ValueOp::AtMost, &[to]));
            }
            if out.is_empty() {
                return Err("Type at least one end of the range.");
            }
            out
        }
    })
}

pub enum QuickFilterEvent {
    Apply(Vec<ValueFilter>),
    Close,
}

pub struct QuickFilterBar {
    column: String,
    type_name: String,
    op: QuickOp,
    value: Entity<InputState>,
    to: Entity<InputState>,
    error: Option<&'static str>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<QuickFilterEvent> for QuickFilterBar {}

impl QuickFilterBar {
    pub fn new(
        column: String,
        type_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let value = cx.new(|cx| InputState::new(window, cx).placeholder("value"));
        let to = cx.new(|cx| InputState::new(window, cx).placeholder("to"));
        let enter = |this: &mut Self,
                     _: &Entity<InputState>,
                     ev: &InputEvent,
                     _: &mut Window,
                     cx: &mut Context<Self>| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.apply(cx);
            }
        };
        let subs = vec![
            cx.subscribe_in(&value, window, enter),
            cx.subscribe_in(&to, window, enter),
        ];
        value.update(cx, |s, cx| s.focus(window, cx));
        Self {
            column,
            type_name,
            op: QuickOp::Contains,
            value,
            to,
            error: None,
            _subs: subs,
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let value = self.value.read(cx).value().to_string();
        let to = self.to.read(cx).value().to_string();
        match quick_filters(&self.column, &self.type_name, self.op, &value, &to) {
            Ok(filters) => {
                self.error = None;
                cx.emit(QuickFilterEvent::Apply(filters));
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn fill_for_test(
        &mut self,
        op: QuickOp,
        value: &str,
        to: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.op = op;
        let (value, to) = (value.to_owned(), to.to_owned());
        self.value
            .update(cx, |s, cx| s.set_value(value, window, cx));
        self.to.update(cx, |s, cx| s.set_value(to, window, cx));
        self.apply(cx);
    }
}

impl Render for QuickFilterBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let mut ops = h_flex().gap(ui::space::XS);
        for (i, op) in QuickOp::ALL.into_iter().enumerate() {
            ops = ops.child(
                Button::new(("quick-op", i))
                    .xsmall()
                    .ghost()
                    .label(op.label())
                    .selected(self.op == op)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.op = op;
                        this.error = None;
                        cx.notify();
                    })),
            );
        }
        let needs_value = !matches!(self.op, QuickOp::IsNull | QuickOp::IsNotNull);
        let mut bar = h_flex()
            .gap(ui::space::SM)
            .px(ui::space::SM)
            .py(ui::space::XS)
            .text_size(ui::text::SM)
            .child(
                div()
                    .text_color(muted)
                    .child(format!("Quick filter on {}", self.column)),
            )
            .child(ops);
        if needs_value {
            bar = bar.child(
                div()
                    .w(gpui_kit::px(160.))
                    .child(Input::new(&self.value).small()),
            );
        }
        if self.op == QuickOp::Range {
            bar = bar.child(
                div()
                    .w(gpui_kit::px(160.))
                    .child(Input::new(&self.to).small()),
            );
        }
        bar = bar
            .child(
                Button::new("quick-apply")
                    .xsmall()
                    .outline()
                    .label("Filter")
                    .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
            )
            .child(
                Button::new("quick-close")
                    .xsmall()
                    .icon(IconName::Close)
                    .with_variant(crate::ui::destructive(cx))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(QuickFilterEvent::Close))),
            );
        if let Some(e) = self.error {
            bar = bar.child(div().text_color(danger).child(e));
        }
        bar
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(r: Result<Vec<ValueFilter>, &'static str>) -> Vec<(ValueOp, Vec<String>)> {
        r.unwrap().into_iter().map(|f| (f.op, f.values)).collect()
    }

    #[test]
    fn each_quick_operator_becomes_value_filters() {
        let q = |op, v, to| quick_filters("total", "numeric", op, v, to);
        assert_eq!(
            ops(q(QuickOp::Contains, " a", "")),
            [(ValueOp::Contains, vec![" a".into()])]
        );
        assert_eq!(
            ops(q(QuickOp::Equals, "5", "")),
            [(ValueOp::Eq, vec!["5".into()])]
        );
        assert_eq!(
            ops(q(QuickOp::Range, "1", "9")),
            [
                (ValueOp::AtLeast, vec!["1".into()]),
                (ValueOp::AtMost, vec!["9".into()])
            ]
        );
        assert_eq!(
            ops(q(QuickOp::Range, "", "9")),
            [(ValueOp::AtMost, vec!["9".into()])]
        );
        assert_eq!(
            ops(q(QuickOp::IsNull, "ignored", "")),
            [(ValueOp::IsNull, vec![])]
        );
        assert!(q(QuickOp::Range, "", "").is_err());
        assert!(q(QuickOp::Contains, "", "").is_err());
        assert_eq!(q(QuickOp::Equals, "5", "").unwrap()[0].type_name, "numeric");
    }
}
