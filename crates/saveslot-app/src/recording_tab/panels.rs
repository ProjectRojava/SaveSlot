//! Beside and below the source: the variables, the calls, the messages and the result.

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::table::DataTable;
use gpui_kit::component::{Selectable as _, tooltip::Tooltip};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    KeyDownEvent, Role, SharedString, Stateful, StatefulInteractiveElement as _, point, relative,
    uniform_list,
};

use super::*;

const ROW: f32 = 24.;
/// The columns of the variables: the button that opens a record, the name, and how far in its
/// fields are.
const TOGGLE: f32 = 22.;
const NAME: f32 = 110.;
const INDENT: f32 = 12.;
/// The part of the side the call stack takes.
const STACK_PART: f32 = 0.35;

impl RecordingTab {
    /// In place of a list or a table: why there is none.
    fn note(text: String, cx: &App) -> Div {
        div()
            .px(ui::space::MD)
            .py(ui::space::SM)
            .child(ui::caption(text, cx))
    }

    /// The name of a part of the tab, above it.
    pub(super) fn band(icon: IconName, text: String, count: Option<usize>, cx: &App) -> Div {
        let muted = cx.theme().muted_foreground;
        ui::panel_head(cx)
            .text_color(cx.theme().foreground)
            .child(Icon::new(icon).size_3p5().text_color(muted))
            .child(
                ui::named_label(text)
                    .font_semibold()
                    .text_size(ui::text::SM),
            )
            .children(count.and_then(|n| ui::count(n, cx)))
    }

    /// `list` in the place it fills, with the keys that scroll it.
    fn scrolls(
        id: &'static str,
        label: String,
        area: &ScrollArea,
        list: impl IntoElement,
        cx: &App,
    ) -> Stateful<Div> {
        let (focus, handle) = (area.focus.clone(), area.handle());
        let ring = cx.theme().ring;
        div()
            .id(id)
            .role(Role::List)
            .aria_label(label)
            .track_focus(&area.focus)
            .border_1()
            .border_color(cx.theme().transparent)
            .focus_visible(|s| s.border_color(ring))
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                if !focus.contains_focused(window, cx) || ev.keystroke.modifiers.modified() {
                    return;
                }
                let (now, most) = (handle.offset(), handle.max_offset().y);
                let page = handle.bounds().size.height - px(ROW);
                let y = match ev.keystroke.key.as_str() {
                    "up" => now.y + px(ROW),
                    "down" => now.y - px(ROW),
                    "pageup" => now.y + page,
                    "pagedown" => now.y - page,
                    "home" => px(0.),
                    "end" => -most,
                    _ => return,
                };
                handle.set_offset(point(now.x, y.clamp(-most, px(0.))));
                window.refresh();
                cx.stop_propagation();
            })
            .child(list)
    }

    pub(super) fn side(&self, r: &Recording, cx: &mut Context<Self>) -> Div {
        let border = cx.theme().border;
        let calls = r.moments.get(self.at).map_or(0, |m| m.stack.len());
        v_flex()
            .size_full()
            .border_l_1()
            .border_color(border)
            .child(Self::band(
                IconName::Braces,
                t!("recording-variables"),
                Some(self.variables.len()),
                cx,
            ))
            .child(
                Self::scrolls(
                    "recording-variables",
                    t!("recording-variables"),
                    &self.variables_area,
                    self.variables(cx),
                    cx,
                )
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0(),
            )
            .child(
                Self::band(IconName::Layers, t!("recording-calls"), Some(calls), cx).border_t_1(),
            )
            .child(self.calls(r, cx))
    }

    fn variables(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let list = v_flex()
            .id("recording-variables-list")
            .flex_1()
            .min_h_0()
            .track_scroll(&self.variables_area.handle())
            .overflow_y_scroll()
            .children(
                self.as_of
                    .map(|line| Self::note(t!("recording-as-of", line = line), cx)),
            );
        if self.variables.is_empty() {
            let why = match self.starting {
                true => t!("recording-at-declare"),
                false => t!("recording-no-variables"),
            };
            return list.child(Self::note(why, cx));
        }
        let rows: Vec<_> = self
            .variables
            .iter()
            .enumerate()
            .map(|(i, v)| self.variable(i, v, muted, cx))
            .collect();
        list.children(rows)
    }

    /// A record takes one line: its fields can be opened below it.
    fn value(text: Option<&str>, is_record: bool, muted: gpui_kit::Hsla, cx: &App) -> Div {
        let shown = match text {
            Some(text) => ui::named_label(text.to_owned()),
            None => ui::named_label("NULL").text_color(muted).italic(),
        };
        ui::data_font(div().flex_1().min_w_0(), cx).child(shown.when(is_record, |el| el.truncate()))
    }

    fn variable(
        &self,
        i: usize,
        v: &Variable,
        muted: gpui_kit::Hsla,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = (self.shown.0, v.name.clone());
        let open = self.open.contains(&key);
        let toggle = (!v.fields.is_empty()).then(|| {
            let (icon, tip) = match open {
                true => (
                    IconName::ChevronDown,
                    t!("recording-close-record", name = v.name.clone()),
                ),
                false => (
                    IconName::ChevronRight,
                    t!("recording-open-record", name = v.name.clone()),
                ),
            };
            ui::icon_button(("recording-record", i), icon, tip)
                .xsmall()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.open.remove(&key) {
                        this.open.insert(key.clone());
                    }
                    cx.notify();
                }))
        });
        let name = |name: &str, width: f32, cx: &App| {
            ui::data_font(div().w(px(width)).flex_shrink_0().truncate(), cx)
                .child(ui::named_label(name.to_owned()))
        };
        let fields = v
            .fields
            .iter()
            .filter(|_| open)
            .enumerate()
            .map(|(i, (field, value))| {
                h_flex()
                    .id(("field", i))
                    .items_start()
                    .gap(ui::space::XS)
                    // Under the name, a little further in; the values stay in one column.
                    .child(div().w(px(TOGGLE + INDENT)).flex_shrink_0())
                    .child(name(field, NAME - INDENT, cx).text_color(muted))
                    .child(Self::value(value.as_deref(), false, muted, cx))
            });
        let dot = v.changed.then(|| {
            h_flex()
                .flex_shrink_0()
                .gap(ui::space::XS)
                .child(div().size(px(6.)).rounded_full().bg(cx.theme().primary))
                .child(ui::caption(t!("recording-changed"), cx))
        });
        v_flex()
            .id(("variable", i))
            .px(ui::space::SM)
            .py(px(4.))
            .gap(px(2.))
            .border_b_1()
            .border_color(crate::theme::edge(cx.theme().border, 0.5, cx))
            .when(v.changed, |el| el.bg(cx.theme().accent.opacity(0.12)))
            .child(
                h_flex()
                    .items_start()
                    .gap(ui::space::XS)
                    .child(div().w(px(TOGGLE)).flex_shrink_0().children(toggle))
                    .child(name(&v.name, NAME, cx))
                    .child(Self::value(
                        v.text.as_deref(),
                        !v.fields.is_empty(),
                        muted,
                        cx,
                    ))
                    .children(dot),
            )
            .children(fields)
            .children(v.cut.then(|| {
                let chars = grouped(VALUE_CHARS);
                ui::caption(t!("recording-cut", chars = chars), cx)
            }))
    }

    fn calls(&self, r: &Recording, cx: &mut Context<Self>) -> Stateful<Div> {
        let count = r.moments.get(self.at).map_or(0, |m| m.stack.len());
        let list = uniform_list(
            "recording-calls-list",
            count,
            cx.processor(|this, range: Range<usize>, _, cx| {
                range.filter_map(|i| this.call(i, cx)).collect()
            }),
        )
        .track_scroll(&self.calls_area.list)
        .size_full();
        let label = t!("recording-calls");
        Self::scrolls("recording-calls", label, &self.calls_area, list, cx)
            .h(relative(STACK_PART))
            .flex_shrink_0()
    }

    fn call(&self, i: usize, cx: &mut Context<Self>) -> Option<Button> {
        let r = self.recording.as_ref()?;
        let frame = r.moments.get(self.at)?.stack.get(i)?;
        let routine = r.calls.get(frame.call)?.routine;
        let name = &r.routines.get(routine)?.name;
        let line = frame.line.or_else(|| {
            let step = r.moments.get(frame.moment?)?.step;
            Some(r.routines.get(routine)?.steps.get(step)?.line)
        });
        let label = match line {
            Some(line) => t!("recording-call", name = name.clone(), line = line),
            None => t!("recording-call-starts", name = name.clone()),
        };
        Some(
            Button::new(("recording-call", i))
                .small()
                .ghost()
                .w_full()
                .h(px(ROW))
                .accessibility_label(label.clone())
                .child(Self::from_the_left(label))
                .selected(i == self.frame)
                .on_click(cx.listener(move |this, _, window, cx| this.show_frame(i, window, cx))),
        )
    }

    pub(super) fn below(&self, r: &Recording, cx: &mut Context<Self>) -> Div {
        let tab = |id: &'static str, icon, label: String, below: Below, cx: &mut Context<Self>| {
            let ring = cx.theme().ring;
            ui::strip_tab(id, icon, label, self.below == below, cx)
                .debug_selector(move || id.to_owned())
                .role(Role::Tab)
                .aria_selected(self.below == below)
                .tab_index(0)
                .border_1()
                .border_color(cx.theme().transparent)
                .focus_visible(|s| s.border_color(ring))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.below = below;
                    cx.notify();
                }))
        };
        let messages = t!("recording-messages", count = r.messages.len());
        let body = match self.below {
            Below::Messages if r.messages.is_empty() => {
                Self::note(t!("recording-no-messages"), cx).into_any_element()
            }
            Below::Messages => {
                let list = uniform_list(
                    "recording-messages-list",
                    r.messages.len(),
                    cx.processor(|this, range: Range<usize>, _, cx| {
                        range.filter_map(|i| this.message(i, cx)).collect()
                    }),
                )
                .track_scroll(&self.messages_area.list)
                .size_full();
                Self::scrolls(
                    "recording-messages",
                    messages.clone(),
                    &self.messages_area,
                    list,
                    cx,
                )
                .size_full()
                .into_any_element()
            }
            Below::Result => self.result(r, cx),
        };
        v_flex()
            .size_full()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h(ui::TAB_HEIGHT)
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(tab(
                        "recording-messages-tab",
                        IconName::ScrollText,
                        messages,
                        Below::Messages,
                        cx,
                    ))
                    .child(tab(
                        "recording-result-tab",
                        IconName::Table,
                        t!("recording-result"),
                        Below::Result,
                        cx,
                    )),
            )
            .child(div().flex_1().min_h_0().relative().child(body))
    }

    /// As wide as its row: a button puts what is narrower in the middle.
    fn from_the_left(text: String) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .debug_selector(|| "recording-row".to_owned())
            .truncate()
            .child(text)
    }

    fn message(&self, i: usize, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let r = self.recording.as_ref()?;
        let m = r.messages.get(i)?;
        let first = m.text.lines().next().unwrap_or_default();
        let full: SharedString = m.text.clone().into();
        let to = m.after.unwrap_or(0);
        // Moment n is before step n runs, so what that step sends is still to come.
        let is_later =
            m.after.is_some_and(|after| after >= self.at) && self.at + 1 < r.moments.len();
        let mut line = format!("{}: {first}", m.severity);
        if is_later {
            line = format!("{line}, {}", t!("recording-message-later"));
        }
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let color = match m.severity.as_str() {
            "WARNING" => theme.warning,
            _ => theme.info,
        };
        let shown = h_flex()
            .w_full()
            .gap(ui::space::SM)
            .debug_selector(|| "recording-row".to_owned())
            .child(
                div()
                    .w(px(64.))
                    .flex_shrink_0()
                    .text_color(muted)
                    .child(t!("recording-message-step", step = to + 1)),
            )
            .child(ui::badge(
                m.severity.clone(),
                if is_later { muted } else { color },
                cx,
            ))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .when(is_later, |el| el.text_color(muted))
                    .child(first.to_owned()),
            )
            .children(is_later.then(|| ui::badge(t!("recording-message-later"), muted, cx)));
        Some(
            div()
                .id(("recording-message-row", i))
                .h(px(ROW))
                .child(
                    Button::new(("recording-message", i))
                        .small()
                        .ghost()
                        .w_full()
                        .accessibility_label(line)
                        .child(shown)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.go(Some(to), window, cx);
                        })),
                )
                .tooltip(move |window, cx| {
                    let full = full.clone();
                    Tooltip::element(move |_, _| div().max_w(px(520.)).child(full.clone()))
                        .build(window, cx)
                }),
        )
    }

    fn result(&self, r: &Recording, cx: &mut Context<Self>) -> AnyElement {
        match (&self.result, &r.end) {
            (Some(table), RunEnd::Finished(StatementOutcome::Rows(rows))) => {
                let more = rows
                    .truncated
                    .then(|| Self::note(t!("recording-first-rows", count = rows.rows.len()), cx));
                v_flex()
                    .size_full()
                    .children(more)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .child(DataTable::new(table).stripe(true)),
                    )
                    .into_any_element()
            }
            (_, RunEnd::Finished(StatementOutcome::Command { tag, rows_affected })) => {
                let said = t!(
                    "recording-command",
                    tag = tag.clone(),
                    count = *rows_affected
                );
                Self::note(said, cx).into_any_element()
            }
            _ => Self::note(t!("recording-no-result"), cx).into_any_element(),
        }
    }
}
