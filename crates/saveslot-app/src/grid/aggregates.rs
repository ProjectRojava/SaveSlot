//! The aggregate panel under a grid (Phase 12f, ADR-034 §4): count, non-null, distinct, sum,
//! average, median, min and max of the selected cells, computed by `saveslot_core::aggregate`.
//! Hosts hand it the selected cells on every change; it skips a selection it has already
//! summarised (by a hash of the cells), and large selections are computed off the main thread,
//! the last figures staying until the new ones arrive. Clicking a figure copies it.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};

use gpui_kit::component::h_flex;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::{
    AppContext as _, ClipboardItem, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
};
use saveslot_core::EngineKind;
use saveslot_core::aggregate::{Aggregates, Stat, aggregate};
use saveslot_core::value::TypeCategory;

use crate::i18n::t;
use crate::ui;

/// Selected cells with their column's category, row by row.
pub type SelectedCells = Vec<(TypeCategory, Option<String>)>;

/// What the host has selected.
pub enum PanelInput {
    /// No range, or a single cell: no panel.
    None,
    /// The range reaches a row that is not loaded (1-based), so figures would be partial.
    Unloaded(usize),
    Cells(SelectedCells),
}

/// Selections up to this many cells are summarised at once; larger ones in the background.
const INLINE_CELLS: usize = 5_000;

enum State {
    Hidden,
    Unloaded(usize),
    Computing(usize),
    Ready(Aggregates),
}

pub struct AggregatePanel {
    state: State,
    /// Hash of the cells (and engine) the panel shows or is computing.
    key: Option<u64>,
    task: Option<Task<()>>,
}

impl AggregatePanel {
    pub fn new() -> Self {
        Self {
            state: State::Hidden,
            key: None,
            task: None,
        }
    }

    pub fn set(&mut self, engine: EngineKind, input: PanelInput, cx: &mut Context<Self>) {
        let cells = match input {
            PanelInput::None => return self.show(State::Hidden, None, cx),
            PanelInput::Unloaded(row) => return self.show(State::Unloaded(row), None, cx),
            PanelInput::Cells(cells) => cells,
        };
        let mut h = DefaultHasher::new();
        engine.hash(&mut h);
        cells.hash(&mut h);
        let key = Some(h.finish());
        if key == self.key {
            return;
        }
        let summarise = move |cells: SelectedCells| {
            aggregate(engine, cells.iter().map(|(c, v)| (*c, v.as_deref())))
        };
        if cells.len() <= INLINE_CELLS {
            return self.show(State::Ready(summarise(cells)), key, cx);
        }
        // Keep the last figures on screen until the new ones are ready.
        if !matches!(self.state, State::Ready(_)) {
            self.state = State::Computing(cells.len());
        }
        self.key = key;
        self.task = Some(cx.spawn(async move |this, cx| {
            let figures = cx.background_spawn(async move { summarise(cells) }).await;
            let _ = this.update(cx, |p, cx| {
                p.state = State::Ready(figures);
                p.task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show(&mut self, state: State, key: Option<u64>, cx: &mut Context<Self>) {
        self.state = state;
        self.key = key;
        self.task = None;
        cx.notify();
    }

    #[cfg(test)]
    pub fn figures_for_test(&self) -> Option<&Aggregates> {
        match &self.state {
            State::Ready(a) if self.task.is_none() => Some(a),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn is_visible_for_test(&self) -> bool {
        !matches!(self.state, State::Hidden)
    }
}

/// `(label, shown text, text copied, approximate)` of each figure worth showing, and the reason
/// some are unavailable.
fn figures(a: &Aggregates) -> (Vec<(String, String, bool)>, Option<&'static str>) {
    let mut out = vec![
        (t!("agg-count"), a.count.to_string(), false),
        (t!("agg-non-null"), a.non_null.to_string(), false),
        (t!("agg-distinct"), a.distinct.to_string(), false),
    ];
    let mut reason = None;
    for (label, stat) in [
        (t!("agg-sum"), &a.sum),
        (t!("agg-avg"), &a.avg),
        (t!("agg-median"), &a.median),
        (t!("agg-min"), &a.min),
        (t!("agg-max"), &a.max),
    ] {
        match stat {
            Stat::Exact(s) => out.push((label, s.clone(), false)),
            Stat::Approximate(s) => out.push((label, s.clone(), true)),
            Stat::Null => out.push((label, "NULL".into(), false)),
            Stat::NotNumeric => {}
            Stat::Unavailable(why) => {
                reason = Some(*why);
                out.push((label, "—".into(), false));
            }
        }
    }
    (out, reason)
}

impl Render for AggregatePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let row = h_flex()
            .id("aggregates")
            .flex_shrink_0()
            .gap(ui::space::MD)
            .px(ui::space::MD)
            .py(ui::space::XS)
            .border_t_1()
            .border_color(cx.theme().border)
            .text_size(ui::text::SM)
            .text_color(muted)
            .overflow_x_hidden();
        match &self.state {
            State::Hidden => div().into_any_element(),
            State::Unloaded(r) => row
                .child(t!("agg-unloaded", row = r.to_string()))
                .into_any_element(),
            State::Computing(n) => row
                .child(t!("agg-computing", cells = n.to_string()))
                .into_any_element(),
            State::Ready(a) => {
                let (items, reason) = figures(a);
                let fg = cx.theme().foreground;
                let mut row = row;
                for (i, (label, text, approx)) in items.into_iter().enumerate() {
                    let shown = if approx {
                        format!("≈{text}")
                    } else {
                        text.clone()
                    };
                    row = row.child(
                        h_flex()
                            .id(("agg", i))
                            .flex_shrink_0()
                            .gap(ui::space::XS)
                            .cursor_pointer()
                            .child(label)
                            .child(
                                div()
                                    .max_w(gpui_kit::px(240.))
                                    .truncate()
                                    .text_color(fg)
                                    .child(shown),
                            )
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                            }),
                    );
                }
                if let Some(why) = reason {
                    row = row.child(div().truncate().child(format!("— {why}")));
                }
                row.into_any_element()
            }
        }
    }
}
