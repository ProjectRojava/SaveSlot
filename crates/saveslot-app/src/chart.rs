//! The Chart view of a query result (Phase 12l, VZ-1, ADR-036 and ADR-047): settings on the left,
//! the plot on the right. Series come from `saveslot_core::chart` (built off the main thread);
//! this module only paints the [`ChartLayout`] core computed for the canvas' size and the visible
//! x range, keeps hover, pan and zoom, and exports. The view lives on its result tab, so its
//! settings stay with a pinned result.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, IndexPath, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Bounds, ContentMask, Context, Entity, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, PathBuilder,
    Pixels, Render, ScrollEvent, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TextAlign, TextRun, Window, canvas, div, fill, point, px, size,
};
use saveslot_core::chart::{
    Aggregation, ChartData, ChartError, ChartKind, ChartLayout, ChartSettings, ChartSort,
    LayoutShape, SvgPalette, Target, XAxis, XView, build, to_svg,
};
use saveslot_core::value::TypeCategory;
use saveslot_core::{Dialect, EngineKind, ResultSet};

use crate::i18n::t;
use crate::notify::{Notice as UiNotice, Severity, notify};
use crate::ui;

/// Export size when the chart has not been painted yet (a test, or a hidden tab).
const DEFAULT_EXPORT_SIZE: (f32, f32) = (960.0, 540.0);
/// PNG exports are rendered at twice the on-screen size, for sharp text.
const PNG_SCALE: f32 = 2.0;
const LABEL_SIZE: f32 = 11.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartExport {
    Png,
    Svg,
}

/// The last layout painted, keyed by what it depends on, for hover and pan between frames.
struct Painted {
    bounds: Bounds<Pixels>,
    view: XView,
    data: Arc<ChartData>,
    layout: Arc<ChartLayout>,
}

pub struct ChartView {
    rs: Arc<ResultSet>,
    categories: Vec<TypeCategory>,
    engine: EngineKind,
    settings: ChartSettings,
    /// `None` while the series are being built.
    data: Option<Result<Arc<ChartData>, ChartError>>,
    build_task: Option<Task<()>>,
    full: XView,
    view: XView,
    hover: Option<Target>,
    painted: Rc<RefCell<Option<Painted>>>,
    /// Where a pan drag started (window x) and the view then.
    drag: Option<(f32, XView)>,
    x_select: Entity<SelectState<Vec<String>>>,
    split_select: Entity<SelectState<Vec<String>>>,
    agg_select: Entity<SelectState<Vec<String>>>,
    sort_select: Entity<SelectState<Vec<String>>>,
    export_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl ChartView {
    pub fn new(
        rs: Arc<ResultSet>,
        dialect: &dyn Dialect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let categories: Vec<TypeCategory> = rs
            .columns
            .iter()
            .map(|c| TypeCategory::of_column(dialect, c))
            .collect();
        let settings = ChartSettings::suggest(&rs.columns, &categories);
        let x_select = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let split_select = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let agg_select = cx.new(|cx| {
            let items = Aggregation::ALL
                .iter()
                .map(|a| aggregation_label(*a))
                .collect();
            SelectState::new(items, Some(IndexPath::new(0)), window, cx)
        });
        let sort_select = cx.new(|cx| {
            let items = ChartSort::ALL.iter().map(|s| sort_label(*s)).collect();
            SelectState::new(items, Some(IndexPath::new(0)), window, cx)
        });
        let picked = |select: &Entity<SelectState<Vec<String>>>, cx: &App| {
            select.read(cx).selected_index(cx).map(|ix| ix.row)
        };
        let subs = vec![
            cx.subscribe_in(&x_select, window, move |this, s, ev, _, cx| {
                if let SelectEvent::Confirm(Some(_)) = ev
                    && let Some(i) = picked(s, cx)
                {
                    // Item 0 is "Row number".
                    let x = i.checked_sub(1).and_then(|c| this.rs.columns.get(c));
                    this.settings.x = x.map(|c| c.name.clone());
                    this.rebuild(cx);
                }
            }),
            cx.subscribe_in(&split_select, window, move |this, s, ev, _, cx| {
                if let SelectEvent::Confirm(Some(_)) = ev
                    && let Some(i) = picked(s, cx)
                {
                    let split = i.checked_sub(1).and_then(|c| this.rs.columns.get(c));
                    this.settings.split = split.map(|c| c.name.clone());
                    this.rebuild(cx);
                }
            }),
            cx.subscribe_in(&agg_select, window, move |this, s, ev, _, cx| {
                if let SelectEvent::Confirm(Some(_)) = ev
                    && let Some(a) = picked(s, cx).and_then(|i| Aggregation::ALL.get(i))
                {
                    this.settings.aggregation = *a;
                    this.rebuild(cx);
                }
            }),
            cx.subscribe_in(&sort_select, window, move |this, s, ev, _, cx| {
                if let SelectEvent::Confirm(Some(_)) = ev
                    && let Some(o) = picked(s, cx).and_then(|i| ChartSort::ALL.get(i))
                {
                    this.settings.sort = *o;
                    this.rebuild(cx);
                }
            }),
        ];
        let mut this = ChartView {
            rs,
            categories,
            engine: dialect.engine(),
            settings,
            data: None,
            build_task: None,
            full: XView { lo: 0.0, hi: 1.0 },
            view: XView { lo: 0.0, hi: 1.0 },
            hover: None,
            painted: Rc::new(RefCell::new(None)),
            drag: None,
            x_select,
            split_select,
            agg_select,
            sort_select,
            export_task: None,
            _subs: subs,
        };
        this.sync_selects(window, cx);
        this.rebuild(cx);
        this
    }

    /// New rows for the same result (its query ran again): the settings stay.
    pub fn set_rows(
        &mut self,
        rs: Arc<ResultSet>,
        dialect: &dyn Dialect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.categories = rs
            .columns
            .iter()
            .map(|c| TypeCategory::of_column(dialect, c))
            .collect();
        self.rs = rs;
        self.sync_selects(window, cx);
        self.rebuild(cx);
    }

    #[cfg(test)]
    pub fn settings_for_test(&self) -> &ChartSettings {
        &self.settings
    }

    #[cfg(test)]
    pub fn update_settings_for_test(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ChartSettings),
    ) {
        f(&mut self.settings);
        self.sync_selects(window, cx);
        self.rebuild(cx);
    }

    /// Make the selects show the settings (and the result's columns).
    fn sync_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<String> = self.rs.columns.iter().map(|c| c.name.clone()).collect();
        let position = |name: &Option<String>| {
            name.as_ref()
                .and_then(|n| names.iter().position(|c| c == n))
                .map_or(0, |i| i + 1)
        };
        let (x, split) = (position(&self.settings.x), position(&self.settings.split));
        let with_first = |first: String| {
            std::iter::once(first)
                .chain(names.iter().cloned())
                .collect::<Vec<_>>()
        };
        let x_items = with_first(t!("chart-row-number"));
        self.x_select.update(cx, |s, cx| {
            s.set_items(x_items, window, cx);
            s.set_selected_index(Some(IndexPath::new(x)), window, cx);
        });
        let split_items = with_first(t!("chart-no-split"));
        self.split_select.update(cx, |s, cx| {
            s.set_items(split_items, window, cx);
            s.set_selected_index(Some(IndexPath::new(split)), window, cx);
        });
        let agg = Aggregation::ALL
            .iter()
            .position(|a| *a == self.settings.aggregation)
            .unwrap_or(0);
        self.agg_select.update(cx, |s, cx| {
            s.set_selected_index(Some(IndexPath::new(agg)), window, cx)
        });
        let sort = ChartSort::ALL
            .iter()
            .position(|s| *s == self.settings.sort)
            .unwrap_or(0);
        self.sort_select.update(cx, |s, cx| {
            s.set_selected_index(Some(IndexPath::new(sort)), window, cx)
        });
    }

    /// Build the series again, off the main thread.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let (settings, rs, categories, engine) = (
            self.settings.clone(),
            self.rs.clone(),
            self.categories.clone(),
            self.engine,
        );
        self.data = None;
        self.hover = None;
        let work = cx.background_spawn(async move {
            build(&settings, &rs.columns, &categories, &rs.rows, engine).map(Arc::new)
        });
        self.build_task = Some(cx.spawn(async move |this, cx| {
            let data = work.await;
            this.update(cx, |this, cx| {
                this.build_task = None;
                if let Ok(d) = &data {
                    this.full = XView::full(d);
                    this.view = this.full;
                }
                this.data = Some(data);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn set_kind(&mut self, kind: ChartKind, cx: &mut Context<Self>) {
        if self.settings.kind != kind {
            self.settings.kind = kind;
            self.rebuild(cx);
        }
    }

    fn toggle_value(&mut self, name: &str, on: bool, cx: &mut Context<Self>) {
        self.settings.y.retain(|y| y != name);
        if on {
            // In the result's column order, whatever order they were ticked in.
            self.settings.y.push(name.to_string());
            let order = |n: &String| self.rs.columns.iter().position(|c| &c.name == n);
            self.settings.y.sort_by_key(order);
        }
        self.rebuild(cx);
    }

    fn reset_view(&mut self, cx: &mut Context<Self>) {
        self.view = self.full;
        self.hover = None;
        cx.notify();
    }

    fn ready(&self) -> Option<&Arc<ChartData>> {
        self.data.as_ref()?.as_ref().ok()
    }

    /// Whether x can be panned and zoomed (everything but a pie).
    fn movable(&self) -> bool {
        self.ready().is_some_and(|d| d.kind != ChartKind::Pie)
    }

    // ---- pointer ---------------------------------------------------------------------------------

    fn on_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let painted = self.painted.borrow();
        let Some(p) = painted.as_ref() else { return };
        let local = ev.position - p.bounds.origin;
        let (x, y) = (local.x.as_f32(), local.y.as_f32());
        if let Some((start, from)) = self.drag
            && ev.pressed_button == Some(MouseButton::Left)
        {
            let w = p.layout.plot.w.max(1.0);
            let view = from.pan(
                f64::from(start - ev.position.x.as_f32()) / f64::from(w),
                self.full,
            );
            drop(painted);
            if view != self.view {
                self.view = view;
                self.hover = None;
                cx.notify();
            }
            return;
        }
        let hover = p.layout.hit(x, y).cloned();
        drop(painted);
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn on_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        if !self.movable() {
            return;
        }
        if ev.click_count == 2 {
            self.drag = None;
            return self.reset_view(cx);
        }
        self.drag = Some((ev.position.x.as_f32(), self.view));
    }

    fn on_wheel(&mut self, ev: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        if !self.movable() {
            return;
        }
        let anchor = {
            let painted = self.painted.borrow();
            let Some(p) = painted.as_ref() else { return };
            let plot = p.layout.plot;
            let x = (ev.position - p.bounds.origin).x.as_f32();
            f64::from((x - plot.x) / plot.w.max(1.0))
        };
        let dy = ev.delta.pixel_delta(window.line_height()).y.as_f32();
        if dy == 0.0 {
            return;
        }
        // Scrolling up (positive) zooms in.
        let factor = (1.0 - f64::from(dy) / 500.0).clamp(0.5, 2.0);
        self.view = self.view.zoom(factor, anchor, self.full);
        self.hover = None;
        cx.notify();
    }

    // ---- export ----------------------------------------------------------------------------------

    /// The layout exports draw: what is on screen, at its size.
    fn export_layout(&self) -> Option<ChartLayout> {
        let data = self.ready()?;
        let (w, h) = self
            .painted
            .borrow()
            .as_ref()
            .map(|p| (p.bounds.size.width.as_f32(), p.bounds.size.height.as_f32()))
            .unwrap_or(DEFAULT_EXPORT_SIZE);
        Some(ChartLayout::new(data, self.view, w, h))
    }

    /// The chart as SVG text, in the current theme's colours.
    pub fn svg(&self, cx: &App) -> Option<String> {
        Some(to_svg(&self.export_layout()?, &svg_palette(cx)))
    }

    pub fn export(&mut self, format: ChartExport, window: &mut Window, cx: &mut Context<Self>) {
        let Some(svg) = self.svg(cx) else { return };
        let name = match format {
            ChartExport::Png => "chart.png",
            ChartExport::Svg => "chart.svg",
        };
        let dir = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
        let rx = cx.prompt_for_new_path(&dir, Some(name));
        self.export_task = Some(cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let write = cx
                .background_spawn(async move {
                    let bytes = match format {
                        ChartExport::Svg => svg.into_bytes(),
                        ChartExport::Png => png_from_svg(&svg)?,
                    };
                    std::fs::write(&path, bytes).map_err(|e| e.to_string())
                })
                .await;
            cx.update(|window, cx| match write {
                Ok(()) => notify(
                    window,
                    cx,
                    UiNotice::new(Severity::Success, t!("chart-title"), t!("chart-exported")),
                ),
                Err(e) => notify(
                    window,
                    cx,
                    UiNotice::new(
                        Severity::Error,
                        t!("chart-title"),
                        t!("chart-export-failed", message = e),
                    ),
                ),
            })
            .ok();
        }));
    }

    // ---- test accessors --------------------------------------------------------------------------

    #[cfg(test)]
    pub fn data_for_test(&self) -> Option<Result<Arc<ChartData>, ChartError>> {
        self.data.clone()
    }

    #[cfg(test)]
    pub fn building_for_test(&self) -> bool {
        self.build_task.is_some()
    }

    // ---- rendering -------------------------------------------------------------------------------

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut kinds = h_flex().flex_wrap().gap(px(2.));
        for (i, kind) in ChartKind::ALL.into_iter().enumerate() {
            kinds = kinds.child(
                Button::new(("chart-kind", i))
                    .xsmall()
                    .ghost()
                    .label(kind_label(kind))
                    .selected(kind == self.settings.kind)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_kind(kind, cx))),
            );
        }
        let count = self.settings.aggregation == Aggregation::Count;
        let mut values = v_flex().gap(ui::space::XS);
        for (i, c) in self.rs.columns.iter().enumerate() {
            let numeric = matches!(
                self.categories.get(i),
                Some(TypeCategory::Scalar(s)) if saveslot_core::chart::is_number(*s)
            );
            let checked = self.settings.y.contains(&c.name);
            let name = c.name.clone();
            values =
                values.child(
                    Checkbox::new(("chart-value", i))
                        .label(c.name.clone())
                        .checked(checked)
                        // Only numbers can be summed; anything can be counted.
                        .disabled(!numeric && !count && !checked)
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            this.toggle_value(&name, *on, cx)
                        })),
                );
        }
        let category_axis = matches!(
            self.ready().map(|d| &d.x_axis),
            Some(XAxis::Category(_)) | None
        );
        let field = |label: String, el: gpui_kit::AnyElement, cx: &App| {
            v_flex()
                .gap(ui::space::XS)
                .child(ui::caption(label, cx))
                .child(el)
        };
        v_flex()
            .id("chart-settings")
            .w(px(230.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .p(ui::space::SM)
            .gap(ui::space::MD)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(field(t!("chart-type"), kinds.into_any_element(), cx))
            .child(field(
                t!("chart-x"),
                Select::new(&self.x_select).small().into_any_element(),
                cx,
            ))
            .child(field(t!("chart-values"), values.into_any_element(), cx))
            .child(field(
                t!("chart-split"),
                Select::new(&self.split_select).small().into_any_element(),
                cx,
            ))
            .child(field(
                t!("chart-aggregation"),
                Select::new(&self.agg_select).small().into_any_element(),
                cx,
            ))
            .child(field(
                t!("chart-sort"),
                Select::new(&self.sort_select)
                    .small()
                    .disabled(!category_axis)
                    .into_any_element(),
                cx,
            ))
            .child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(
                        Button::new("chart-export-png")
                            .xsmall()
                            .outline()
                            .icon(IconName::Download)
                            .label(t!("chart-export-png"))
                            .disabled(self.ready().is_none())
                            .on_click(
                                cx.listener(|this, _, w, cx| this.export(ChartExport::Png, w, cx)),
                            ),
                    )
                    .child(
                        Button::new("chart-export-svg")
                            .xsmall()
                            .outline()
                            .icon(IconName::Download)
                            .label(t!("chart-export-svg"))
                            .disabled(self.ready().is_none())
                            .on_click(
                                cx.listener(|this, _, w, cx| this.export(ChartExport::Svg, w, cx)),
                            ),
                    ),
            )
    }

    fn render_plot(&self, data: &Arc<ChartData>, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = series_colors(cx);
        let legend_names: Vec<String> = match (&data.x_axis, data.kind) {
            (XAxis::Category(labels), ChartKind::Pie) => labels.clone(),
            _ => data.series.iter().map(|s| s.name.clone()).collect(),
        };
        let mut legend = h_flex()
            .flex_wrap()
            .gap(ui::space::MD)
            .px(ui::space::SM)
            .py(ui::space::XS)
            .text_size(ui::text::SM);
        for (i, name) in legend_names.iter().enumerate() {
            legend = legend.child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(div().size(px(10.)).rounded(px(2.)).bg(color(&colors, i)))
                    .child(name.clone()),
            );
        }

        let theme = cx.theme();
        let ink = Ink {
            series: colors.clone(),
            grid: theme.chart_grid,
            axis: theme.border,
            label: theme.muted_foreground,
            background: theme.background,
            hover: theme.foreground,
        };
        let painted = self.painted.clone();
        let (data_p, view) = (data.clone(), self.view);
        let hover_at = self.hover.as_ref().map(|t| t.at);
        let plot = canvas(
            move |bounds, _, _| {
                let mut slot = painted.borrow_mut();
                let reuse = slot.as_ref().filter(|p| {
                    p.bounds.size == bounds.size && p.view == view && Arc::ptr_eq(&p.data, &data_p)
                });
                let layout = match reuse {
                    Some(p) => p.layout.clone(),
                    None => Arc::new(ChartLayout::new(
                        &data_p,
                        view,
                        bounds.size.width.as_f32(),
                        bounds.size.height.as_f32(),
                    )),
                };
                *slot = Some(Painted {
                    bounds,
                    view,
                    data: data_p,
                    layout: layout.clone(),
                });
                layout
            },
            move |bounds, layout, window, cx| paint(&layout, bounds, &ink, hover_at, window, cx),
        )
        .size_full();

        let tooltip = self.hover.as_ref().map(|t| {
            let name = legend_names.get(t.series).cloned().unwrap_or_default();
            let x_name = if data.x_label.is_empty() {
                t!("chart-row-number")
            } else {
                data.x_label.clone()
            };
            let (left, top) = (t.at.0 + 12.0, (t.at.1 - 12.0).max(0.0));
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .p(ui::space::XS)
                .rounded(ui::RADIUS)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().popover)
                .text_size(ui::text::SM)
                .child(
                    h_flex()
                        .gap(ui::space::XS)
                        .child(
                            div()
                                .size(px(8.))
                                .rounded(px(2.))
                                .bg(color(&colors, t.series)),
                        )
                        .child(name),
                )
                .child(format!("{x_name}: {}", t.x_label))
                .child(t!("chart-tooltip-value", value = t.value_label()))
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(t!("chart-tooltip-row", row = t.row + 1)),
                )
        });

        let mut notes = Vec::new();
        notes.push(t!("chart-points", count = data.point_count()));
        if data.skipped > 0 {
            notes.push(t!("chart-skipped", count = data.skipped));
        }
        if data.dropped_series > 0 {
            notes.push(t!("chart-dropped-series", count = data.dropped_series));
        }
        if self.rs.truncated {
            notes.push(t!("chart-truncated"));
        }
        let zoomed = self.view != self.full;
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(legend)
            .child(
                div()
                    .id("chart-plot")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(plot)
                    .children(tooltip)
                    .on_mouse_move(
                        cx.listener(|this, ev: &MouseMoveEvent, _, cx| this.on_move(ev, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| this.on_down(ev, cx)),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.drag = None),
                    )
                    .on_scroll(
                        cx.listener(|this, ev: &ScrollEvent, w, cx| this.on_wheel(ev, w, cx)),
                    )
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !*hovered && this.hover.take().is_some() {
                            cx.notify();
                        }
                    })),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(ui::space::SM)
                    .px(ui::space::SM)
                    .h(ui::FOOTER_HEIGHT)
                    .text_size(ui::text::SM)
                    .text_color(cx.theme().muted_foreground)
                    .child(notes.join(" · "))
                    .child(ui::spacer())
                    .when(self.movable(), |el| el.child(t!("chart-hint")))
                    .when(zoomed, |el| {
                        el.child(
                            Button::new("chart-reset-zoom")
                                .xsmall()
                                .ghost()
                                .label(t!("chart-reset-zoom"))
                                .on_click(cx.listener(|this, _, _, cx| this.reset_view(cx))),
                        )
                    }),
            )
    }
}

impl Render for ChartView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.data {
            None => center(ui::caption(t!("chart-building"), cx)),
            Some(Err(e)) => center(ui::caption(error_text(e), cx)),
            Some(Ok(d)) if d.point_count() == 0 => center(ui::caption(t!("chart-empty"), cx)),
            Some(Ok(d)) => {
                let d = d.clone();
                self.render_plot(&d, cx).into_any_element()
            }
        };
        h_flex()
            .size_full()
            .child(self.render_settings(cx))
            .child(body)
    }
}

fn center(el: impl IntoElement) -> gpui_kit::AnyElement {
    div()
        .flex_1()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .child(el)
        .into_any_element()
}

fn error_text(e: &ChartError) -> String {
    match e {
        ChartError::NoValue => t!("chart-no-value"),
        ChartError::UnknownColumn(c) => t!("chart-unknown-column", column = c.clone()),
        ChartError::NotNumeric(c) => t!("chart-not-numeric", column = c.clone()),
    }
}

fn kind_label(kind: ChartKind) -> String {
    match kind {
        ChartKind::Line => t!("chart-kind-line"),
        ChartKind::Area => t!("chart-kind-area"),
        ChartKind::Bar => t!("chart-kind-bar"),
        ChartKind::Scatter => t!("chart-kind-scatter"),
        ChartKind::Pie => t!("chart-kind-pie"),
    }
}

fn aggregation_label(a: Aggregation) -> String {
    match a {
        Aggregation::None => t!("chart-agg-none"),
        Aggregation::Sum => t!("chart-agg-sum"),
        Aggregation::Avg => t!("chart-agg-avg"),
        Aggregation::Count => t!("chart-agg-count"),
        Aggregation::Min => t!("chart-agg-min"),
        Aggregation::Max => t!("chart-agg-max"),
    }
}

fn sort_label(s: ChartSort) -> String {
    match s {
        ChartSort::Result => t!("chart-sort-result"),
        ChartSort::XAscending => t!("chart-sort-x-asc"),
        ChartSort::XDescending => t!("chart-sort-x-desc"),
        ChartSort::ValueAscending => t!("chart-sort-value-asc"),
        ChartSort::ValueDescending => t!("chart-sort-value-desc"),
    }
}

// ---- colours and painting ------------------------------------------------------------------------

/// The theme's five chart colours, then the same hues shifted, so 24 series stay distinguishable.
fn series_colors(cx: &App) -> Rc<Vec<Hsla>> {
    let t = cx.theme();
    let base = [t.chart_1, t.chart_2, t.chart_3, t.chart_4, t.chart_5];
    let colors = (0..saveslot_core::chart::MAX_SERIES)
        .map(|i| {
            let c = base[i % base.len()];
            let turn = (i / base.len()) as f32 * 0.13;
            Hsla {
                h: (c.h + turn).fract(),
                ..c
            }
        })
        .collect();
    Rc::new(colors)
}

fn color(colors: &[Hsla], i: usize) -> Hsla {
    colors
        .get(i % colors.len().max(1))
        .copied()
        .unwrap_or_default()
}

fn hex(c: Hsla) -> String {
    let rgb = c.to_rgb();
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", b(rgb.r), b(rgb.g), b(rgb.b))
}

fn svg_palette(cx: &App) -> SvgPalette {
    let t = cx.theme();
    SvgPalette {
        background: hex(t.background),
        foreground: hex(t.foreground),
        muted: hex(t.muted_foreground),
        grid: hex(t.chart_grid),
        series: series_colors(cx).iter().map(|c| hex(*c)).collect(),
    }
}

struct Ink {
    series: Rc<Vec<Hsla>>,
    grid: Hsla,
    axis: Hsla,
    label: Hsla,
    background: Hsla,
    hover: Hsla,
}

fn paint(
    layout: &ChartLayout,
    bounds: Bounds<Pixels>,
    ink: &Ink,
    hover: Option<(f32, f32)>,
    window: &mut Window,
    cx: &mut App,
) {
    let o = bounds.origin;
    let at = |x: f32, y: f32| point(o.x + px(x), o.y + px(y));
    let p = layout.plot;
    if p.w > 0.0 {
        for t in &layout.y_ticks {
            window.paint_quad(fill(
                Bounds::new(at(p.x, t.pos), size(px(p.w), px(1.))),
                ink.grid,
            ));
            text(
                &t.label,
                at(p.x - 6.0, t.pos - 7.0),
                TextAlign::Right,
                ink.label,
                window,
                cx,
            );
        }
        for t in &layout.x_ticks {
            text(
                &t.label,
                at(t.pos, p.y + p.h + 5.0),
                TextAlign::Center,
                ink.label,
                window,
                cx,
            );
        }
        window.paint_quad(fill(
            Bounds::new(at(p.x, p.y + p.h), size(px(p.w), px(1.))),
            ink.axis,
        ));
    }
    let clip = if p.w > 0.0 {
        Bounds::new(at(p.x, p.y), size(px(p.w), px(p.h + 1.0)))
    } else {
        bounds
    };
    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
        for shape in &layout.shapes {
            match shape {
                LayoutShape::Line { series, points } => {
                    stroke(points, color(&ink.series, *series), at, window);
                }
                LayoutShape::Area {
                    series,
                    points,
                    base,
                } => {
                    let c = color(&ink.series, *series);
                    if let (Some(first), Some(last)) = (points.first(), points.last()) {
                        let mut b = PathBuilder::fill();
                        b.move_to(at(first.0, *base));
                        for (x, y) in points {
                            b.line_to(at(*x, *y));
                        }
                        b.line_to(at(last.0, *base));
                        b.close();
                        if let Ok(path) = b.build() {
                            window.paint_path(path, c.opacity(0.25));
                        }
                    }
                    stroke(points, c, at, window);
                }
                LayoutShape::Bars { series, rects } => {
                    let c = color(&ink.series, *series);
                    for r in rects {
                        window
                            .paint_quad(fill(Bounds::new(at(r.x, r.y), size(px(r.w), px(r.h))), c));
                    }
                }
                LayoutShape::Dots {
                    series,
                    centers,
                    radius,
                } => {
                    // One path for all dots: one quad each costs ~5× more (spike S16).
                    let mut b = PathBuilder::fill();
                    for (x, y) in centers {
                        b.move_to(at(x - radius, *y));
                        b.line_to(at(*x, y - radius));
                        b.line_to(at(x + radius, *y));
                        b.line_to(at(*x, y + radius));
                        b.close();
                    }
                    if !centers.is_empty()
                        && let Ok(path) = b.build()
                    {
                        window.paint_path(path, color(&ink.series, *series));
                    }
                }
                LayoutShape::Wedge { series, points } => {
                    let mut b = PathBuilder::fill();
                    for (i, (x, y)) in points.iter().enumerate() {
                        if i == 0 {
                            b.move_to(at(*x, *y));
                        } else {
                            b.line_to(at(*x, *y));
                        }
                    }
                    b.close();
                    if let Ok(path) = b.build() {
                        window.paint_path(path, color(&ink.series, *series));
                    }
                    // A thin outline in the background colour separates slices.
                    stroke(points, ink.background, at, window);
                }
            }
        }
        if let Some((x, y)) = hover {
            let r = 4.0;
            window.paint_quad(
                fill(
                    Bounds::new(at(x - r, y - r), size(px(2.0 * r), px(2.0 * r))),
                    ink.hover,
                )
                .corner_radii(px(r)),
            );
        }
    });
}

fn stroke(
    points: &[(f32, f32)],
    c: Hsla,
    at: impl Fn(f32, f32) -> gpui_kit::Point<Pixels>,
    window: &mut Window,
) {
    if points.len() < 2 {
        return;
    }
    let mut b = PathBuilder::stroke(px(1.5));
    for (i, (x, y)) in points.iter().enumerate() {
        if i == 0 {
            b.move_to(at(*x, *y));
        } else {
            b.line_to(at(*x, *y));
        }
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, c);
    }
}

fn text(
    label: &str,
    origin: gpui_kit::Point<Pixels>,
    align: TextAlign,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let text = SharedString::from(label.to_string());
    let run = TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text, px(LABEL_SIZE), &[run], None);
    let origin = match align {
        TextAlign::Right => origin - point(line.width(), px(0.)),
        TextAlign::Center => origin - point(line.width() / 2., px(0.)),
        _ => origin,
    };
    let _ = line.paint(
        origin,
        px(LABEL_SIZE + 2.0),
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

/// PNG bytes of an SVG chart, at [`PNG_SCALE`] times its size, with the system's fonts.
pub fn png_from_svg(svg: &str) -> Result<Vec<u8>, String> {
    use resvg::{tiny_skia, usvg};
    let mut options = usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_str(svg, &options).map_err(|e| e.to_string())?;
    let size = tree.size();
    let (w, h) = (
        (size.width() * PNG_SCALE).ceil() as u32,
        (size.height() * PNG_SCALE).ceil() as u32,
    );
    let mut pixmap =
        tiny_skia::Pixmap::new(w, h).ok_or_else(|| format!("cannot make a {w}×{h} image"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(PNG_SCALE, PNG_SCALE),
        &mut pixmap.as_mut(),
    );
    pixmap.encode_png().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_svg_chart_rasterises_to_a_png_twice_its_size() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20" viewBox="0 0 40 20"><rect width="100%" height="100%" fill="#ffffff"/><text x="2" y="12" font-family="sans-serif" font-size="11">a</text></svg>"##;
        let png = png_from_svg(svg).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        // IHDR: width and height, big-endian, after the 8-byte signature and 8-byte chunk header.
        let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
        assert_eq!((w, h), (80, 40));
    }

    #[test]
    fn colours_are_written_as_hex() {
        assert_eq!(hex(gpui_kit::rgb(0x2563eb).into()), "#2563eb");
    }
}
