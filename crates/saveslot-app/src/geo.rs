//! The Map view of a query result (Phase 12m, VZ-2, ADR-036 §6 and ADR-048): a toolbar to pick
//! the location (a geometry column, or latitude and longitude columns), the map, and the result's
//! grid beside it. Features come from `saveslot_core::geo` (built off the main thread); this module
//! paints the [`GeoLayout`] core computes for the canvas' size and view, keeps hover, pan and zoom,
//! and follows the grid's selection both ways: rows selected in the grid are highlighted, and a
//! click on the map selects its row in the grid. Map tiles are drawn under the data only when the
//! user turned them on (see [`tiles`]).

mod tiles;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::table::TableState;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{IndexPath, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Bounds, Context, Corners, Entity, EntityId, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, PathBuilder, Pixels, Point, Render, RenderImage, ScrollEvent,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, canvas, div, point,
    px, size,
};
use saveslot_core::geo::{
    GeoData, GeoError, GeoLayout, GeoSource, MapShape, MapView, Space, build, feature_on_screen,
    geometry_columns, numeric_columns, suggest, tile_url, tiles as tile_grid, valid_tile_template,
};
use saveslot_core::value::TypeCategory;
use saveslot_core::{Dialect, ResultSet};

use crate::grid::ResultSetDelegate;
use crate::i18n::t;
use crate::state::AppState;
use crate::ui;

use self::tiles::TileStore;

/// Grid rows highlighted at most; a larger selection highlights its first rows.
const MAX_HIGHLIGHT: usize = 1_000;
/// Span (map units) shown around a single point when fitting: 2 km in Web Mercator.
const POINT_SPAN_MERCATOR: f64 = 2_000.0;
const POINT_SPAN_PLANAR: f64 = 10.0;
/// A press that moves less than this is a click, not a pan.
const CLICK_SLOP: f32 = 3.0;
const DOT_RADIUS: f32 = 3.5;

/// The last layout painted, keyed by what it depends on, for hover and clicks between frames.
struct Painted {
    bounds: Bounds<Pixels>,
    view: MapView,
    data: Arc<GeoData>,
    layout: Arc<GeoLayout>,
}

pub struct GeoView {
    rs: Arc<ResultSet>,
    categories: Vec<TypeCategory>,
    table: Entity<TableState<ResultSetDelegate>>,
    source: Option<GeoSource>,
    /// `None` while building, or when there is no source.
    data: Option<Result<Arc<GeoData>, GeoError>>,
    build_task: Option<Task<()>>,
    /// `None` until fitted to the data on the next paint (and after "Fit to data").
    view: Option<MapView>,
    /// Feature index under the pointer.
    hover: Option<usize>,
    /// Result rows selected in the grid.
    selected: Vec<usize>,
    painted: Rc<RefCell<Option<Painted>>>,
    /// Where a press started (window position) and the view then.
    press: Option<(Point<Pixels>, MapView)>,
    source_select: Entity<SelectState<Vec<String>>>,
    lat_select: Entity<SelectState<Vec<String>>>,
    lon_select: Entity<SelectState<Vec<String>>>,
    _subs: Vec<Subscription>,
}

/// Whether a result has anything to map: a geometry column, or two numeric columns that could be
/// latitude and longitude.
pub fn mappable(rs: &ResultSet, dialect: &dyn Dialect) -> bool {
    let categories = categories(rs, dialect);
    !geometry_columns(&categories).is_empty() || numeric_columns(&categories).len() >= 2
}

fn categories(rs: &ResultSet, dialect: &dyn Dialect) -> Vec<TypeCategory> {
    rs.columns
        .iter()
        .map(|c| TypeCategory::of_column(dialect, c))
        .collect()
}

impl GeoView {
    pub fn new(
        table: Entity<TableState<ResultSetDelegate>>,
        dialect: &dyn Dialect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rs = table.read(cx).delegate().result_set().clone();
        let categories = categories(&rs, dialect);
        let source = suggest(&rs.columns, &categories);
        let empty = |window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| SelectState::new(Vec::new(), None, window, cx))
        };
        let (source_select, lat_select, lon_select) =
            (empty(window, cx), empty(window, cx), empty(window, cx));
        let picked = |select: &Entity<SelectState<Vec<String>>>, cx: &App| {
            select.read(cx).selected_index(cx).map(|ix| ix.row)
        };
        let subs = vec![
            cx.subscribe_in(&source_select, window, move |this, s, ev, w, cx| {
                if let SelectEvent::Confirm(Some(_)) = ev
                    && let Some(i) = picked(s, cx)
                {
                    this.pick_source(i, w, cx);
                }
            }),
            cx.subscribe_in(&lat_select, window, move |this, s, ev, _, cx| {
                if let SelectEvent::Confirm(Some(_)) = ev
                    && let Some(name) = picked(s, cx).and_then(|i| this.numeric_name(i))
                    && let Some(GeoSource::LatLon { lat, .. }) = &mut this.source
                {
                    *lat = name;
                    this.rebuild(cx);
                }
            }),
            cx.subscribe_in(&lon_select, window, move |this, s, ev, _, cx| {
                if let SelectEvent::Confirm(Some(_)) = ev
                    && let Some(name) = picked(s, cx).and_then(|i| this.numeric_name(i))
                    && let Some(GeoSource::LatLon { lon, .. }) = &mut this.source
                {
                    *lon = name;
                    this.rebuild(cx);
                }
            }),
            // Follow the grid's selection.
            cx.observe(&table, |this, table, cx| {
                let rows = table.read(cx).delegate().selected_rows(MAX_HIGHLIGHT);
                if rows != this.selected {
                    this.selected = rows;
                    cx.notify();
                }
            }),
        ];
        let selected = table.read(cx).delegate().selected_rows(MAX_HIGHLIGHT);
        let mut this = GeoView {
            rs,
            categories,
            table,
            source,
            data: None,
            build_task: None,
            view: None,
            hover: None,
            selected,
            painted: Rc::new(RefCell::new(None)),
            press: None,
            source_select,
            lat_select,
            lon_select,
            _subs: subs,
        };
        this.sync_selects(window, cx);
        this.rebuild(cx);
        this
    }

    /// New rows for the same result (its query ran again): the location stays when its columns
    /// are still there, and the map fits the new data.
    pub fn set_rows(&mut self, dialect: &dyn Dialect, window: &mut Window, cx: &mut Context<Self>) {
        self.rs = self.table.read(cx).delegate().result_set().clone();
        self.categories = categories(&self.rs, dialect);
        let has = |name: &str| self.rs.columns.iter().any(|c| c.name == name);
        let keep = match &self.source {
            Some(GeoSource::Column(c)) => has(c),
            Some(GeoSource::LatLon { lat, lon }) => has(lat) && has(lon),
            None => false,
        };
        if !keep {
            self.source = suggest(&self.rs.columns, &self.categories);
        }
        self.view = None;
        self.selected = self.table.read(cx).delegate().selected_rows(MAX_HIGHLIGHT);
        self.sync_selects(window, cx);
        self.rebuild(cx);
    }

    fn numeric_name(&self, i: usize) -> Option<String> {
        let c = *numeric_columns(&self.categories).get(i)?;
        Some(self.rs.columns.get(c)?.name.clone())
    }

    /// Item `i` of the location select: a geometry column, then "Latitude and longitude".
    fn pick_source(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let geometry = geometry_columns(&self.categories);
        let name = |c: usize| self.rs.columns.get(c).map(|m| m.name.clone());
        self.source = match geometry.get(i) {
            Some(c) => name(*c).map(GeoSource::Column),
            None => match &self.source {
                Some(s @ GeoSource::LatLon { .. }) => Some(s.clone()),
                _ => {
                    let numeric = numeric_columns(&self.categories);
                    let (lat, lon) = (numeric.first(), numeric.get(1));
                    lat.and_then(|c| name(*c))
                        .zip(lon.and_then(|c| name(*c)))
                        .map(|(lat, lon)| GeoSource::LatLon { lat, lon })
                }
            },
        };
        self.view = None;
        self.sync_selects(window, cx);
        self.rebuild(cx);
    }

    /// Make the selects show the source (and the result's columns).
    fn sync_selects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names = |cols: &[usize]| -> Vec<String> {
            cols.iter()
                .filter_map(|c| self.rs.columns.get(*c).map(|m| m.name.clone()))
                .collect()
        };
        let geometry = names(&geometry_columns(&self.categories));
        let numeric = names(&numeric_columns(&self.categories));
        let mut items = geometry.clone();
        if numeric.len() >= 2 {
            items.push(t!("geo-lat-lon"));
        }
        let (source, lat, lon) = match &self.source {
            Some(GeoSource::Column(c)) => (geometry.iter().position(|g| g == c), None, None),
            Some(GeoSource::LatLon { lat, lon }) => (
                Some(geometry.len()),
                numeric.iter().position(|n| n == lat),
                numeric.iter().position(|n| n == lon),
            ),
            None => (None, None, None),
        };
        self.source_select.update(cx, |s, cx| {
            s.set_items(items, window, cx);
            s.set_selected_index(source.map(IndexPath::new), window, cx);
        });
        for (select, at) in [(&self.lat_select, lat), (&self.lon_select, lon)] {
            let items = numeric.clone();
            select.update(cx, |s, cx| {
                s.set_items(items, window, cx);
                s.set_selected_index(at.map(IndexPath::new), window, cx);
            });
        }
    }

    /// Build the features again, off the main thread.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        self.data = None;
        self.hover = None;
        self.build_task = None;
        let Some(source) = self.source.clone() else {
            cx.notify();
            return;
        };
        let (rs, categories) = (self.rs.clone(), self.categories.clone());
        let work = cx.background_spawn(async move {
            build(&source, &rs.columns, &categories, &rs.rows).map(Arc::new)
        });
        self.build_task = Some(cx.spawn(async move |this, cx| {
            let data = work.await;
            this.update(cx, |this, cx| {
                this.build_task = None;
                this.data = Some(data);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn ready(&self) -> Option<&Arc<GeoData>> {
        self.data.as_ref()?.as_ref().ok()
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        self.view = None;
        self.hover = None;
        cx.notify();
    }

    /// The view on screen and the map's size, once painted.
    fn on_screen(&self) -> Option<(MapView, Bounds<Pixels>)> {
        let p = self.painted.borrow();
        let p = p.as_ref()?;
        Some((self.view.unwrap_or(p.view), p.bounds))
    }

    // ---- pointer ---------------------------------------------------------------------------------

    fn on_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some((start, from)) = self.press
            && ev.pressed_button == Some(MouseButton::Left)
        {
            let d = ev.position - start;
            let view = from.pan(d.x.as_f32(), d.y.as_f32());
            if Some(view) != self.view {
                self.view = Some(view);
                self.hover = None;
                cx.notify();
            }
            return;
        }
        let hover = {
            let painted = self.painted.borrow();
            let Some(p) = painted.as_ref() else { return };
            let local = ev.position - p.bounds.origin;
            p.layout.hit(local.x.as_f32(), local.y.as_f32())
        };
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn on_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        if ev.click_count == 2 {
            self.press = None;
            return self.fit(cx);
        }
        self.press = self.on_screen().map(|(v, _)| (ev.position, v));
    }

    fn on_up(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some((start, _)) = self.press.take() else {
            return;
        };
        let d = ev.position - start;
        if d.x.as_f32().hypot(d.y.as_f32()) > CLICK_SLOP {
            return;
        }
        let row = {
            let painted = self.painted.borrow();
            let Some(p) = painted.as_ref() else { return };
            let local = ev.position - p.bounds.origin;
            p.layout
                .hit(local.x.as_f32(), local.y.as_f32())
                .and_then(|f| p.data.features.get(f))
                .map(|f| f.row)
        };
        if let Some(row) = row {
            self.select_row(row, cx);
        }
    }

    /// Select result row `row` in the grid and scroll to it; the grid's observer then highlights it.
    fn select_row(&mut self, row: usize, cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| {
            if let Some(display) = t.delegate_mut().select_row(row) {
                t.scroll_to_row(display, cx);
            }
            cx.notify();
        });
    }

    fn on_wheel(&mut self, ev: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let Some((view, bounds)) = self.on_screen() else {
            return;
        };
        let dy = ev.delta.pixel_delta(window.line_height()).y.as_f32();
        if dy == 0.0 {
            return;
        }
        let local = ev.position - bounds.origin;
        // Scrolling up (positive) zooms in.
        let factor = (1.0 - f64::from(dy) / 500.0).clamp(0.5, 2.0);
        self.view = Some(view.zoom(
            factor,
            local.x.as_f32(),
            local.y.as_f32(),
            bounds.size.width.as_f32(),
            bounds.size.height.as_f32(),
        ));
        self.hover = None;
        cx.notify();
    }

    // ---- test accessors --------------------------------------------------------------------------

    #[cfg(test)]
    pub fn data_for_test(&self) -> Option<Result<Arc<GeoData>, GeoError>> {
        self.data.clone()
    }

    #[cfg(test)]
    pub fn source_for_test(&self) -> Option<GeoSource> {
        self.source.clone()
    }

    #[cfg(test)]
    pub fn selected_for_test(&self) -> Vec<usize> {
        self.selected.clone()
    }

    #[cfg(test)]
    pub fn select_row_for_test(&mut self, row: usize, cx: &mut Context<Self>) {
        self.select_row(row, cx);
    }

    /// Dots and shapes in the last painted frame, once the map has been drawn.
    #[cfg(test)]
    pub fn painted_for_test(&self) -> Option<(usize, usize)> {
        let p = self.painted.borrow();
        p.as_ref()
            .map(|p| (p.layout.dots.len(), p.layout.shapes.len()))
    }

    // ---- rendering -------------------------------------------------------------------------------

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lat_lon = matches!(self.source, Some(GeoSource::LatLon { .. }));
        let labelled = |label: String, select: &Entity<SelectState<Vec<String>>>, cx: &App| {
            h_flex()
                .gap(ui::space::XS)
                .child(ui::caption(label, cx))
                .child(div().w(px(160.)).child(Select::new(select).xsmall()))
        };
        h_flex()
            .flex_shrink_0()
            .flex_wrap()
            .gap(ui::space::SM)
            .px(ui::space::SM)
            .py(ui::space::XS)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(labelled(t!("geo-location"), &self.source_select, cx))
            .when(lat_lon, |el| {
                el.child(labelled(t!("geo-latitude"), &self.lat_select, cx))
                    .child(labelled(t!("geo-longitude"), &self.lon_select, cx))
            })
            .child(ui::spacer())
            .child(
                Button::new("geo-fit")
                    .xsmall()
                    .ghost()
                    .label(t!("geo-fit"))
                    .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
            )
    }

    fn render_map(&self, data: &Arc<GeoData>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let ink = Ink {
            shape: theme.chart_1,
            selected: theme.chart_4,
            hover: theme.foreground,
            background: theme.background,
        };
        let map = cx.global::<AppState>().settings.user.map.clone();
        let template =
            (map.tiles && data.space == Space::WebMercator && valid_tile_template(&map.tile_url))
                .then(|| map.tile_url.clone());
        let attribution = template
            .as_ref()
            .map(|_| map.tile_attribution.clone())
            .filter(|a| !a.is_empty());
        let selected: Vec<usize> = self
            .selected
            .iter()
            .filter_map(|r| data.feature_of_row(*r))
            .collect();
        let painted = self.painted.clone();
        let (data_p, view, hover) = (data.clone(), self.view, self.hover);
        let entity = cx.entity_id();
        let map_canvas = canvas(
            move |bounds, window, cx| {
                let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
                let mut slot = painted.borrow_mut();
                let view = view.unwrap_or_else(|| fit(&data_p, w, h));
                let reuse = slot.as_ref().filter(|p| {
                    p.bounds.size == bounds.size && p.view == view && Arc::ptr_eq(&p.data, &data_p)
                });
                let layout = match reuse {
                    Some(p) => p.layout.clone(),
                    None => Arc::new(GeoLayout::new(&data_p, &view, w, h)),
                };
                let tiles = template
                    .as_deref()
                    .map(|t| ready_tiles(t, &view, w, h, entity, window, cx))
                    .unwrap_or_default();
                let overlay = |f: usize| {
                    data_p
                        .features
                        .get(f)
                        .map(|feature| feature_on_screen(feature, f, &view, w, h))
                };
                let highlighted = selected.iter().filter_map(|f| overlay(*f)).collect();
                let hovered = hover.and_then(overlay);
                *slot = Some(Painted {
                    bounds,
                    view,
                    data: data_p,
                    layout: layout.clone(),
                });
                Frame {
                    layout,
                    tiles,
                    highlighted,
                    hovered,
                }
            },
            move |bounds, frame, window, _| paint(&frame, bounds, &ink, window),
        )
        .size_full();

        let tooltip = self.hover.and_then(|f| {
            let row = data.features.get(f)?.row;
            let (x, y) = self.hover_at()?;
            Some(
                div()
                    .absolute()
                    .left(px(x + 12.0))
                    .top(px((y - 12.0).max(0.0)))
                    .p(ui::space::XS)
                    .rounded(ui::RADIUS)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().popover)
                    .text_size(ui::text::SM)
                    .children(self.row_summary(row))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(t!("geo-tooltip-row", row = row + 1)),
                    ),
            )
        });

        let attribution = attribution.map(|text| {
            div()
                .absolute()
                .right_0()
                .bottom_0()
                .px(ui::space::XS)
                .bg(cx.theme().background.opacity(0.8))
                .text_size(ui::text::XS)
                .text_color(cx.theme().muted_foreground)
                .child(text)
        });

        div()
            .id("geo-map")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .cursor_grab()
            .child(map_canvas)
            .children(attribution)
            .children(tooltip)
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| this.on_move(ev, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| this.on_down(ev, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _, cx| this.on_up(ev, cx)),
            )
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, w, cx| this.on_wheel(ev, w, cx)))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
    }

    /// Where the hovered feature is on screen, for its tooltip: its first point.
    fn hover_at(&self) -> Option<(f32, f32)> {
        let f = self.hover?;
        let painted = self.painted.borrow();
        let p = painted.as_ref()?;
        if let Some((x, y, _)) = p.layout.dots.iter().find(|d| d.2 == f) {
            return Some((*x, *y));
        }
        p.layout.shapes.iter().find_map(|s| match s {
            MapShape::Line { feature, points } if *feature == f => points.first().copied(),
            MapShape::Polygon { feature, rings } if *feature == f => {
                rings.first().and_then(|r| r.first()).copied()
            }
            _ => None,
        })
    }

    /// The row's first few non-location values, for the tooltip.
    fn row_summary(&self, row: usize) -> Vec<String> {
        let located = |c: &str| match &self.source {
            Some(GeoSource::Column(g)) => g == c,
            Some(GeoSource::LatLon { lat, lon }) => lat == c || lon == c,
            None => false,
        };
        let Some(cells) = self.rs.rows.get(row) else {
            return Vec::new();
        };
        self.rs
            .columns
            .iter()
            .zip(cells)
            .filter(|(c, _)| !located(&c.name))
            .take(3)
            .map(|(c, v)| {
                let value: String = v.as_str().unwrap_or("NULL").chars().take(60).collect();
                format!("{}: {value}", c.name)
            })
            .collect()
    }
}

impl Render for GeoView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match (&self.source, &self.data) {
            (None, _) => center(ui::caption(t!("geo-no-location"), cx)),
            (Some(_), None) => center(ui::caption(t!("geo-building"), cx)),
            (Some(_), Some(Err(e))) => center(ui::caption(error_text(e), cx)),
            (Some(_), Some(Ok(d))) if d.features.is_empty() => {
                center(ui::caption(t!("geo-empty"), cx))
            }
            (Some(_), Some(Ok(d))) => {
                let d = d.clone();
                self.render_map(&d, cx).into_any_element()
            }
        };
        let mut notes = Vec::new();
        if let Some(d) = self.ready() {
            notes.push(t!("geo-features", count = d.features.len()));
            if let Space::Planar(srid) = d.space {
                notes.push(match srid {
                    Some(s) => t!("geo-planar-srid", srid = s),
                    None => t!("geo-planar"),
                });
            }
            if d.skipped > 0 {
                notes.push(t!("geo-skipped", count = d.skipped));
            }
            if d.empty > 0 {
                notes.push(t!("geo-empty-rows", count = d.empty));
            }
            if d.other_srid > 0 {
                notes.push(t!("geo-other-srid", count = d.other_srid));
            }
        }
        if self.rs.truncated {
            notes.push(t!("geo-truncated"));
        }
        v_flex()
            .size_full()
            .child(self.render_toolbar(cx))
            .child(body)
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
                    .when(self.ready().is_some(), |el| el.child(t!("geo-hint"))),
            )
    }
}

fn fit(data: &GeoData, w: f32, h: f32) -> MapView {
    let span = match data.space {
        Space::WebMercator => POINT_SPAN_MERCATOR,
        Space::Planar(_) => POINT_SPAN_PLANAR,
    };
    match data.bounds {
        Some(b) => MapView::fit(b, w, h, span),
        None => MapView {
            center: Default::default(),
            scale: 1.0,
        },
    }
}

fn center(el: impl IntoElement) -> gpui_kit::AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .items_center()
        .justify_center()
        .child(el)
        .into_any_element()
}

fn error_text(e: &GeoError) -> String {
    match e {
        GeoError::UnknownColumn(c) => t!("geo-unknown-column", column = c.clone()),
        GeoError::NotGeometry(c) => t!("geo-not-geometry", column = c.clone()),
        GeoError::NotNumeric(c) => t!("geo-not-numeric", column = c.clone()),
    }
}

// ---- tiles and painting --------------------------------------------------------------------------

type ScreenFeature = (Vec<(f32, f32)>, Vec<MapShape>);

struct Frame {
    layout: Arc<GeoLayout>,
    /// Decoded tiles and where they go (pixels from the map's top left, and their side).
    tiles: Vec<(f32, f32, f32, Arc<RenderImage>)>,
    highlighted: Vec<ScreenFeature>,
    hovered: Option<ScreenFeature>,
}

/// The tiles under `view` that are ready to draw; missing ones are requested, and the map
/// (`entity`) is redrawn as each arrives.
fn ready_tiles(
    template: &str,
    view: &MapView,
    w: f32,
    h: f32,
    entity: EntityId,
    window: &mut Window,
    cx: &mut App,
) -> Vec<(f32, f32, f32, Arc<RenderImage>)> {
    let mut out = Vec::new();
    for tile in tile_grid(view, w, h) {
        let Some(url) = tile_url(template, &tile) else {
            continue;
        };
        if let Some(image) = TileStore::get(cx, &url) {
            // Decoding happens in the background; the map is redrawn when it is done.
            if let Some(render) = image.use_render_image(window, cx) {
                out.push((tile.left, tile.top, tile.size, render));
            }
        } else if !TileStore::known(cx, &url)
            && let Some(rx) = TileStore::request(cx, url.clone())
        {
            cx.spawn(async move |cx| {
                let bytes = rx.await.unwrap_or_else(|_| Err("cancelled".into()));
                cx.update(|cx| {
                    TileStore::finish(cx, &url, bytes);
                    cx.notify(entity);
                });
            })
            .detach();
        }
    }
    out
}

struct Ink {
    shape: Hsla,
    selected: Hsla,
    hover: Hsla,
    background: Hsla,
}

fn paint(frame: &Frame, bounds: Bounds<Pixels>, ink: &Ink, window: &mut Window) {
    let o = bounds.origin;
    let at = |x: f32, y: f32| point(o.x + px(x), o.y + px(y));
    window.with_content_mask(Some(gpui_kit::ContentMask { bounds }), |window| {
        for (left, top, side, image) in &frame.tiles {
            let b = Bounds::new(at(*left, *top), size(px(*side), px(*side)));
            let _ = window.paint_image(b, b, Corners::default(), image.clone(), 0, false);
        }
        let layout = &frame.layout;
        paint_shapes(&layout.shapes, ink.shape, ink.background, 1.5, &at, window);
        let dots: Vec<(f32, f32)> = layout.dots.iter().map(|(x, y, _)| (*x, *y)).collect();
        paint_dots(&dots, DOT_RADIUS, ink.shape, &at, window);
        for (dots, shapes) in &frame.highlighted {
            paint_shapes(shapes, ink.selected, ink.selected, 2.5, &at, window);
            paint_dots(dots, DOT_RADIUS + 1.5, ink.selected, &at, window);
        }
        if let Some((dots, shapes)) = &frame.hovered {
            paint_shapes(shapes, ink.hover, ink.hover, 2.0, &at, window);
            paint_dots(dots, DOT_RADIUS + 1.0, ink.hover, &at, window);
        }
    });
}

fn paint_shapes(
    shapes: &[MapShape],
    c: Hsla,
    outline_under: Hsla,
    width: f32,
    at: &impl Fn(f32, f32) -> Point<Pixels>,
    window: &mut Window,
) {
    for s in shapes {
        match s {
            MapShape::Polygon { rings, .. } => {
                // Rings are sub-paths of one fill, so holes stay empty (even-odd).
                let mut b = PathBuilder::fill();
                let mut any = false;
                for ring in rings.iter().filter(|r| r.len() >= 3) {
                    trace(&mut b, ring, at);
                    b.close();
                    any = true;
                }
                if any && let Ok(path) = b.build() {
                    window.paint_path(path, c.opacity(0.25));
                }
                for ring in rings {
                    stroke(ring, c, width, true, at, window);
                }
            }
            MapShape::Line { points, .. } => {
                // A thin halo keeps lines readable over tiles.
                stroke(
                    points,
                    outline_under.opacity(0.6),
                    width + 2.0,
                    false,
                    at,
                    window,
                );
                stroke(points, c, width, false, at, window);
            }
        }
    }
}

fn paint_dots(
    dots: &[(f32, f32)],
    r: f32,
    c: Hsla,
    at: &impl Fn(f32, f32) -> Point<Pixels>,
    window: &mut Window,
) {
    if dots.is_empty() {
        return;
    }
    // One path for all dots: one quad each costs ~5× more (spike S16).
    let mut b = PathBuilder::fill();
    for (x, y) in dots {
        b.move_to(at(x - r, *y));
        b.line_to(at(*x, y - r));
        b.line_to(at(x + r, *y));
        b.line_to(at(*x, y + r));
        b.close();
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, c);
    }
}

fn trace(b: &mut PathBuilder, points: &[(f32, f32)], at: &impl Fn(f32, f32) -> Point<Pixels>) {
    for (i, (x, y)) in points.iter().enumerate() {
        if i == 0 {
            b.move_to(at(*x, *y));
        } else {
            b.line_to(at(*x, *y));
        }
    }
}

fn stroke(
    points: &[(f32, f32)],
    c: Hsla,
    width: f32,
    closed: bool,
    at: &impl Fn(f32, f32) -> Point<Pixels>,
    window: &mut Window,
) {
    if points.len() < 2 {
        return;
    }
    let mut b = PathBuilder::stroke(px(width));
    trace(&mut b, points, at);
    if closed {
        b.close();
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, c);
    }
}
