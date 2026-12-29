//! The question a script with query parameters asks before it runs (ADR-029): each parameter's
//! name, type, value and a NULL switch, the values used before, and, when `${var}` pastes text
//! into the statement, the statement as it will be sent. The answer goes back to the query tab,
//! which holds the script meanwhile.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, Window, div, px,
};
use saveslot_lang::ParamKind;

use crate::query_tab::{ParamEntry, QueryTab};

/// Earlier values offered as buttons.
const RECENT_SHOWN: usize = 4;
/// Characters of a value shown on its button.
const RECENT_CHARS: usize = 24;
/// Statements shown in the preview before "and N more".
const PREVIEW_STATEMENTS: usize = 4;

struct Row {
    input: Entity<InputState>,
    null: bool,
}

struct ParamDialog {
    tab: Entity<QueryTab>,
    rows: Vec<Row>,
    _subs: Vec<Subscription>,
}

fn short(v: &Option<String>) -> String {
    match v {
        None => "NULL".to_owned(),
        Some(s) => {
            let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
            if one.chars().count() > RECENT_CHARS {
                format!("{}…", one.chars().take(RECENT_CHARS).collect::<String>())
            } else {
                one
            }
        }
    }
}

impl ParamDialog {
    fn new(
        tab: Entity<QueryTab>,
        entries: &[ParamEntry],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut rows = Vec::new();
        let mut subs = Vec::new();
        for e in entries {
            let (value, secret) = (e.value.clone(), e.secret);
            let input = cx.new(|cx| {
                let mut s = InputState::new(window, cx).masked(secret);
                s.set_value(value, window, cx);
                s
            });
            subs.push(
                cx.subscribe_in(
                    &input,
                    window,
                    |this, _, ev: &InputEvent, window, cx| match ev {
                        InputEvent::PressEnter { .. } => this.confirm(window, cx),
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    },
                ),
            );
            rows.push(Row {
                input,
                null: e.null,
            });
        }
        Self {
            tab,
            rows,
            _subs: subs,
        }
    }

    /// The values as typed, one per parameter (`None` is NULL).
    fn values(&self, cx: &gpui_kit::App) -> Vec<Option<String>> {
        self.rows
            .iter()
            .map(|r| (!r.null).then(|| r.input.read(cx).value().to_string()))
            .collect()
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = self.values(cx);
        let ok = self
            .tab
            .read(cx)
            .pending_params()
            .is_some_and(|p| p.bind(&values).is_ok());
        if !ok {
            return;
        }
        window.close_dialog(cx);
        self.tab
            .update(cx, |t, cx| t.confirm_params(values, window, cx));
    }
}

impl Render for ParamDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let tab = self.tab.read(cx);
        let Some(pending) = tab.pending_params() else {
            return v_flex().p_2().child(Label::new("Nothing is waiting."));
        };
        let values = self.values(cx);
        let verdict = pending.preview(&values);
        let mut col = v_flex().gap_2().p_2();
        for (i, e) in pending.entries.iter().enumerate() {
            let Some(row) = self.rows.get(i) else {
                continue;
            };
            let label = match e.kind {
                ParamKind::Text => format!("{} (pasted as text)", e.notation),
                ParamKind::Bound => format!("{} ({})", e.notation, e.type_name),
            };
            let mut line = h_flex()
                .id(("param", i))
                .gap_2()
                .items_center()
                .child(div().w(px(190.)).child(Label::new(label)))
                .child(
                    div()
                        .flex_1()
                        .child(Input::new(&row.input).disabled(row.null)),
                );
            if e.kind == ParamKind::Bound {
                line = line.child(
                    Checkbox::new(("param-null", i))
                        .label("NULL")
                        .checked(row.null)
                        .on_click(cx.listener(move |this, v: &bool, _, cx| {
                            if let Some(r) = this.rows.get_mut(i) {
                                r.null = *v;
                            }
                            cx.notify();
                        })),
                );
            }
            col = col.child(line);
            if !e.recent.is_empty() {
                let mut recent = h_flex()
                    .id(("param-before", i))
                    .gap_1()
                    .pl(px(198.))
                    .items_center();
                recent = recent.child(Label::new("Before:").text_color(muted));
                for (j, v) in e.recent.iter().take(RECENT_SHOWN).enumerate() {
                    let v = v.clone();
                    recent = recent.child(
                        Button::new(("param-recent", i * 100 + j))
                            .small()
                            .label(short(&v))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(r) = this.rows.get_mut(i) {
                                    r.null = v.is_none();
                                    let text = v.clone().unwrap_or_default();
                                    r.input.update(cx, |s, cx| s.set_value(text, window, cx));
                                }
                                cx.notify();
                            })),
                    );
                }
                col = col.child(recent);
            }
        }
        let mut can_run = true;
        match &verdict {
            Ok(sql) if pending.has_text_substitution() => {
                col = col.child(Label::new("The statement will be sent as:").text_color(muted));
                for (n, s) in sql.iter().take(PREVIEW_STATEMENTS).enumerate() {
                    col = col.child(Label::new(s.clone()).id(("statement", n)));
                }
                if sql.len() > PREVIEW_STATEMENTS {
                    col = col.child(
                        Label::new(format!("and {} more", sql.len() - PREVIEW_STATEMENTS))
                            .text_color(muted),
                    );
                }
            }
            Ok(_) => {}
            Err(e) => {
                can_run = false;
                col = col.child(Label::new(e.to_string()).text_color(danger));
            }
        }
        col.child(
            h_flex()
                .gap_2()
                .items_center()
                .child(div().flex_1())
                .child(
                    Button::new("param-cancel")
                        .small()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.tab.update(cx, |t, cx| t.cancel_params(cx));
                            window.close_dialog(cx);
                        })),
                )
                .child(
                    Button::new("param-run")
                        .small()
                        .primary()
                        .label("Run")
                        .disabled(!can_run)
                        .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                ),
        )
    }
}

/// Ask for the parameters of the script `tab` is holding back.
pub fn open(
    tab: Entity<QueryTab>,
    entries: &[ParamEntry],
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    let view = cx.new(|cx| ParamDialog::new(tab, entries, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title("Query parameters")
            .width(px(680.))
            .child(view.clone())
    });
}
