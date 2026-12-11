//! Compare two row results of a console (Phase 12k, RUN-5): choose the other result and whether
//! rows are matched by key columns or by position; the comparison opens as a result tab of its own
//! in a [`DiffView`]. The diff is computed off the main thread.

use std::collections::BTreeSet;

use gpui_kit::component::checkbox::Checkbox;
use saveslot_core::row_diff::{DiffMatch, DiffSide, diff_rows};

use super::*;
use crate::diff_view::{DiffModel, DiffView};

/// The compare dialog's choices.
struct CompareDialog {
    tab: gpui_kit::WeakEntity<QueryTab>,
    /// The result being compared (left).
    left: usize,
    /// Other row results: index and title.
    others: Vec<(usize, SharedString)>,
    right: usize,
    /// Columns of the left result that the right one has too, per right result.
    common: Vec<Vec<String>>,
    by_key: bool,
    keys: BTreeSet<String>,
}

impl CompareDialog {
    fn common_now(&self) -> &[String] {
        self.others
            .iter()
            .position(|(i, _)| *i == self.right)
            .and_then(|p| self.common.get(p))
            .map_or(&[], Vec::as_slice)
    }

    /// A column named `id` when both have one; otherwise by position.
    fn default_match(&mut self) {
        self.keys.clear();
        self.by_key = self.common_now().iter().any(|c| c == "id");
        if self.by_key {
            self.keys.insert("id".into());
        }
    }

    fn choice(&self) -> DiffMatch {
        if self.by_key {
            // In the left result's column order.
            DiffMatch::Key(
                self.common_now()
                    .iter()
                    .filter(|c| self.keys.contains(*c))
                    .cloned()
                    .collect(),
            )
        } else {
            DiffMatch::Position
        }
    }
}

impl Render for CompareDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut others = v_flex().gap(ui::space::XS);
        for (i, (ix, title)) in self.others.iter().enumerate() {
            let ix = *ix;
            others = others.child(
                Button::new(("compare-with", i))
                    .small()
                    .ghost()
                    .selected(ix == self.right)
                    .label(title.clone())
                    .on_click(cx.listener(move |d, _, _, cx| {
                        d.right = ix;
                        d.default_match();
                        cx.notify();
                    })),
            );
        }
        let mode = h_flex()
            .gap(ui::space::SM)
            .child(
                Button::new("compare-by-key")
                    .small()
                    .selected(self.by_key)
                    .label(t!("compare-by-key"))
                    .on_click(cx.listener(|d, _, _, cx| {
                        d.by_key = true;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("compare-by-position")
                    .small()
                    .selected(!self.by_key)
                    .label(t!("compare-by-position"))
                    .on_click(cx.listener(|d, _, _, cx| {
                        d.by_key = false;
                        cx.notify();
                    })),
            );
        let mut keys = v_flex()
            .id("compare-keys")
            .gap(ui::space::XS)
            .max_h(px(240.))
            .overflow_y_scroll();
        if self.by_key {
            let common = self.common_now().to_vec();
            if common.is_empty() {
                keys = keys.child(ui::caption(t!("compare-no-common-columns"), cx));
            }
            for (i, name) in common.into_iter().enumerate() {
                let n = name.clone();
                keys = keys.child(
                    Checkbox::new(("compare-key", i))
                        .label(name.clone())
                        .checked(self.keys.contains(&name))
                        .on_click(cx.listener(move |d, checked: &bool, _, cx| {
                            if *checked {
                                d.keys.insert(n.clone());
                            } else {
                                d.keys.remove(&n);
                            }
                            cx.notify();
                        })),
                );
            }
        }
        let ready = !self.by_key || !self.keys.is_empty();
        v_flex()
            .gap(ui::space::MD)
            .child(ui::caption(t!("compare-with"), cx))
            .child(others)
            .child(ui::caption(t!("compare-match"), cx))
            .child(mode)
            .child(keys)
            .child(
                h_flex().justify_end().child(
                    Button::new("compare-run")
                        .primary()
                        .label(t!("compare-run"))
                        .disabled(!ready)
                        .on_click(cx.listener(|d, _, w, cx| {
                            let (left, right, by) = (d.left, d.right, d.choice());
                            w.close_dialog(cx);
                            d.tab
                                .update(cx, |q, cx| q.compare_results(left, right, by, w, cx))
                                .ok();
                        })),
                ),
            )
    }
}

impl QueryTab {
    fn rows_of(&self, ix: usize, cx: &gpui_kit::App) -> Option<Arc<ResultSet>> {
        match &self.results.get(ix)?.body {
            ResultBody::Rows { table, .. } => Some(table.read(cx).delegate().result_set().clone()),
            _ => None,
        }
    }

    /// Row results other than `ix`, to compare it with.
    pub(crate) fn compare_candidates(&self, ix: usize) -> Vec<usize> {
        self.results
            .iter()
            .enumerate()
            .filter(|(i, r)| *i != ix && matches!(r.body, ResultBody::Rows { .. }))
            .map(|(i, _)| i)
            .collect()
    }

    /// "Compare with…" on result `ix`.
    pub fn open_compare(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(left) = self.rows_of(ix, cx) else {
            return;
        };
        let candidates = self.compare_candidates(ix);
        let Some(&first) = candidates.first() else {
            return notify(
                window,
                cx,
                UiNotice::new(Severity::Info, t!("compare-title"), t!("compare-need-two")),
            );
        };
        let left_names: Vec<String> = left.columns.iter().map(|c| c.name.clone()).collect();
        let others = candidates
            .iter()
            .map(|i| (*i, self.results[*i].title.clone()))
            .collect();
        let common = candidates
            .iter()
            .map(|i| {
                let right = self.rows_of(*i, cx);
                left_names
                    .iter()
                    .filter(|n| {
                        right
                            .as_ref()
                            .is_some_and(|r| r.columns.iter().any(|c| &c.name == *n))
                    })
                    .cloned()
                    .collect()
            })
            .collect();
        let tab = cx.entity().downgrade();
        let dialog = cx.new(|_| {
            let mut d = CompareDialog {
                tab,
                left: ix,
                others,
                right: first,
                common,
                by_key: false,
                keys: BTreeSet::new(),
            };
            d.default_match();
            d
        });
        let title = t!(
            "compare-title-of",
            result = self.results[ix].title.to_string()
        );
        window.open_dialog(cx, move |d, _, _| {
            d.title(title.clone()).width(px(460.)).child(dialog.clone())
        });
    }

    /// Diff result `left` against `right` and open the comparison as a result tab.
    pub fn compare_results(
        &mut self,
        left: usize,
        right: usize,
        by: DiffMatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(l), Some(r)) = (self.rows_of(left, cx), self.rows_of(right, cx)) else {
            return;
        };
        let (lt, rt) = (
            self.results[left].title.clone(),
            self.results[right].title.clone(),
        );
        let title: SharedString = t!(
            "compare-tab-title",
            left = lt.to_string(),
            right = rt.to_string()
        )
        .into();
        let work = cx.background_spawn(async move {
            let names = |rs: &ResultSet| -> Vec<String> {
                rs.columns.iter().map(|c| c.name.clone()).collect()
            };
            let (ln, rn) = (names(&l), names(&r));
            diff_rows(
                DiffSide {
                    columns: &ln,
                    rows: &l.rows,
                },
                DiffSide {
                    columns: &rn,
                    rows: &r.rows,
                },
                &by,
            )
            .map(|d| DiffModel::from_results(d, &l, &r, lt, rt))
        });
        self.compare_task = Some(cx.spawn_in(window, async move |this, cx| {
            let model = work.await;
            this.update_in(cx, |q, window, cx| {
                q.compare_task = None;
                match model {
                    Ok(model) => {
                        let view = cx.new(|cx| DiffView::new(model, cx));
                        q.results.push(ResultTab {
                            title,
                            pinned: false,
                            body: ResultBody::Diff { view: view.clone() },
                            elapsed: Duration::ZERO,
                        });
                        q.active = Some(q.results.len() - 1);
                        window.focus(&view.focus_handle(cx), cx);
                    }
                    Err(e) => notify(
                        window,
                        cx,
                        UiNotice::new(Severity::Warning, t!("compare-title"), e.to_string()),
                    ),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    #[cfg(test)]
    pub fn compare_busy_for_test(&self) -> bool {
        self.compare_task.is_some()
    }

    #[cfg(test)]
    pub fn diff_view_for_test(&self, ix: usize) -> Option<Entity<DiffView>> {
        match &self.results.get(ix)?.body {
            ResultBody::Diff { view } => Some(view.clone()),
            _ => None,
        }
    }
}
