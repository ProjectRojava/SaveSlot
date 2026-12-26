//! The ER diagram view (Phase 14r, SC-9): a schema, or a table with the tables related to it,
//! drawn on a canvas that pans and zooms. Tables can be dragged, added and removed; the
//! arrangement is kept per diagram. Layout and export are `saveslot-diagram`'s.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Bounds, ContentMask, Context, Entity, EventEmitter, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, PathBuilder, Pixels, Render, ScrollEvent, SharedString,
    Styled as _, Task, TextAlign, TextRun, Window, canvas, div, fill, outline, point, px, size,
};
use saveslot_core::{CoreError, RelationKind, RelationRef, VirtualSchema};
use saveslot_diagram::{
    Catalog, Detail, HEADER_HEIGHT, PADDING, Point, ROW_HEIGHT, Rect, Scene, TableId, arranged,
    end_marks, layout, rects, route,
};
use saveslot_model::SchemaModel;
use saveslot_store::{DiagramPosition, DiagramState, DiagramTable};
use uuid::Uuid;

use crate::profile_connections::ProfileConnections;
use crate::state::AppState;
use crate::tabs::SubView;
use crate::ui;

const MIN_ZOOM: f32 = 0.05;
const MAX_ZOOM: f32 = 3.0;
/// Below this zoom, and while panning, only the table names are drawn (S19).
const ROWS_ZOOM: f32 = 0.55;
const TITLE_ZOOM: f32 = 0.2;
const MAP_WIDTH: f32 = 180.0;
const MAP_HEIGHT: f32 = 120.0;
const MAP_MARGIN: f32 = 8.0;
/// The canvas size assumed until it has been painted once.
const UNPAINTED: (f32, f32) = (1200.0, 800.0);

pub enum DiagramEvent {
    Open { relation: RelationRef, sub: SubView },
}

impl EventEmitter<DiagramEvent> for DiagramTab {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Svg,
    Png,
    Mermaid,
    PlantUml,
    Dbml,
}

impl Format {
    const ALL: [Format; 5] = [
        Format::Svg,
        Format::Png,
        Format::Mermaid,
        Format::PlantUml,
        Format::Dbml,
    ];

    fn label(self) -> &'static str {
        match self {
            Format::Svg => "SVG",
            Format::Png => "PNG",
            Format::Mermaid => "Mermaid",
            Format::PlantUml => "PlantUML",
            Format::Dbml => "DBML",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Format::Svg => "svg",
            Format::Png => "png",
            Format::Mermaid => "mmd",
            Format::PlantUml => "puml",
            Format::Dbml => "dbml",
        }
    }
}

/// The diagram point at the canvas's top left corner, and the magnification.
#[derive(Debug, Clone, Copy, PartialEq)]
struct View {
    x: f32,
    y: f32,
    zoom: f32,
}

impl View {
    /// All of `rects`, centred, never magnified.
    fn fit(rects: &[Rect], (width, height): (f32, f32)) -> Self {
        let all = Rect::around(rects);
        let room = 0.92;
        let zoom = (width * room / all.w.max(1.0))
            .min(height * room / all.h.max(1.0))
            .clamp(MIN_ZOOM, 1.0);
        View {
            x: all.x - (width / zoom - all.w) / 2.0,
            y: all.y - (height / zoom - all.h) / 2.0,
            zoom,
        }
    }

    fn world(&self, (x, y): (f32, f32)) -> Point {
        Point {
            x: self.x + x / self.zoom,
            y: self.y + y / self.zoom,
        }
    }

    fn screen(&self, p: Point) -> (f32, f32) {
        ((p.x - self.x) * self.zoom, (p.y - self.y) * self.zoom)
    }

    /// Magnify by `factor`, keeping the diagram point under `at` where it is.
    fn zoomed(&self, factor: f32, at: (f32, f32)) -> Self {
        let zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let held = self.world(at);
        View {
            x: held.x - at.0 / zoom,
            y: held.y - at.1 / zoom,
            zoom,
        }
    }
}

/// Where the mini-map sits, and how diagram points map onto it.
#[derive(Debug, Clone, Copy)]
struct MiniMap {
    origin: (f32, f32),
    all: Rect,
    scale: f32,
}

impl MiniMap {
    fn new(rects: &[Rect], (width, height): (f32, f32)) -> Self {
        let all = Rect::around(rects);
        Self {
            origin: (
                width - MAP_WIDTH - MAP_MARGIN,
                height - MAP_HEIGHT - MAP_MARGIN,
            ),
            all,
            scale: (MAP_WIDTH / all.w.max(1.0)).min(MAP_HEIGHT / all.h.max(1.0)),
        }
    }

    fn contains(&self, (x, y): (f32, f32)) -> bool {
        x >= self.origin.0 && y >= self.origin.1
    }

    fn screen(&self, p: Point) -> (f32, f32) {
        (
            self.origin.0 + (p.x - self.all.x) * self.scale,
            self.origin.1 + (p.y - self.all.y) * self.scale,
        )
    }

    fn world(&self, (x, y): (f32, f32)) -> Point {
        Point {
            x: self.all.x + (x - self.origin.0) / self.scale,
            y: self.all.y + (y - self.origin.1) / self.scale,
        }
    }
}

enum Drag {
    Pan {
        from: (f32, f32),
        view: View,
    },
    Table {
        index: usize,
        /// From the box's corner to where it was taken hold of.
        grip: Point,
        moved: bool,
    },
    Map,
}

pub struct DiagramTab {
    conns: Entity<ProfileConnections>,
    database: String,
    schema: String,
    /// The table the diagram was opened from; `None` for a whole schema.
    root: Option<String>,
    saved: DiagramState,
    /// The diagram's schema first, then every schema referenced from it.
    schemas: Arc<Vec<SchemaModel>>,
    virtual_schema: Arc<VirtualSchema>,
    catalog: Arc<Catalog>,
    tables: BTreeSet<TableId>,
    scene: Arc<Scene>,
    positions: Vec<Point>,
    view: Option<View>,
    canvas: Rc<Cell<Option<Bounds<Pixels>>>>,
    drag: Option<Drag>,
    hover: Option<usize>,
    selected: Option<TableId>,
    add: Entity<InputState>,
    message: Option<Result<String, String>>,
    reading: bool,
    arranging: bool,
    load: Option<Task<()>>,
    arrange: Option<Task<()>>,
    export: Option<Task<()>>,
}

impl DiagramTab {
    pub fn new(
        conns: Entity<ProfileConnections>,
        database: String,
        schema: String,
        root: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let add = cx.new(|cx| InputState::new(window, cx).placeholder("table or schema.table"));
        // Virtual keys are declared elsewhere, and can change while the diagram is open.
        cx.observe(&conns, |this, conns, cx| {
            if !Arc::ptr_eq(&this.virtual_schema, &conns.read(cx).virtual_schema) {
                this.read(cx);
            }
        })
        .detach();
        let mut tab = Self {
            virtual_schema: conns.read(cx).virtual_schema.clone(),
            conns,
            database,
            schema,
            root,
            saved: DiagramState::default(),
            schemas: Arc::default(),
            catalog: Arc::default(),
            tables: BTreeSet::new(),
            scene: Arc::default(),
            positions: Vec::new(),
            view: None,
            canvas: Rc::default(),
            drag: None,
            hover: None,
            selected: None,
            add,
            message: None,
            reading: false,
            arranging: false,
            load: None,
            arrange: None,
            export: None,
        };
        let (saved, notice) = cx
            .global::<AppState>()
            .store
            .load_diagram(tab.profile(cx), &tab.key());
        tab.saved = saved;
        tab.message = notice.map(Err);
        tab.read(cx);
        tab
    }

    fn profile(&self, cx: &App) -> Uuid {
        self.conns.read(cx).profile.id
    }

    /// Names the diagram in `diagrams.toml`: what it was opened from.
    fn key(&self) -> String {
        // Quoted, so that no name can be mistaken for two.
        format!(
            "{:?}.{:?}.{:?}",
            self.database,
            self.schema,
            self.root.as_deref().unwrap_or_default()
        )
    }

    fn detail(&self) -> Detail {
        match self.saved.detail.as_str() {
            "keys" => Detail::Keys,
            "names" => Detail::Names,
            _ => Detail::All,
        }
    }

    pub fn depth(&self) -> usize {
        self.saved.depth.unwrap_or(usize::from(self.root.is_some()))
    }

    /// Read the schema and the schemas it references, then draw.
    fn read(&mut self, cx: &mut Context<Self>) {
        self.virtual_schema = self.conns.read(cx).virtual_schema.clone();
        self.reading = true;
        let conns = self.conns.downgrade();
        let (database, schema) = (self.database.clone(), self.schema.clone());
        let virtual_keys = self.virtual_schema.clone();
        self.load = Some(cx.spawn(async move |this, cx| {
            let read = async {
                let tag = ActionTag::new(t!("action-diagram", target = schema.clone()));
                let session = ProfileConnections::session_in(&conns, cx, &database, &tag).await?;
                let mut schemas = Vec::new();
                let mut wanted = vec![schema.clone()];
                let mut asked: BTreeSet<String> = wanted.iter().cloned().collect();
                let mut failed = Vec::new();
                while let Some(name) = wanted.pop() {
                    match session
                        .introspect_schema(&name, saveslot_model::Level::Structure, 0)
                        .await
                    {
                        Ok(read) => {
                            let keys = virtual_keys
                                .foreign_keys
                                .iter()
                                .filter(|k| k.database == database && k.schema == name)
                                .map(|k| k.ref_schema.clone());
                            for next in referenced(&read).into_iter().chain(keys) {
                                if asked.insert(next.clone()) {
                                    wanted.push(next);
                                }
                            }
                            schemas.push(read);
                        }
                        Err(e) if name == schema => return Err(e),
                        Err(e) => {
                            failed.push(format!("{name}: {}", crate::grid::error_text(&e)));
                        }
                    }
                }
                Ok::<_, CoreError>((schemas, failed))
            }
            .await;
            this.update(cx, |t, cx| {
                t.reading = false;
                match read {
                    Ok((schemas, failed)) => {
                        t.schemas = Arc::new(schemas);
                        if !failed.is_empty() {
                            t.message = Some(Err(format!(
                                "Referenced schemas could not be read: {}",
                                failed.join("; ")
                            )));
                        }
                        t.rebuild(cx);
                    }
                    Err(e) => t.message = Some(Err(crate::grid::error_text(&e))),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Choose the tables and lay them out, off the UI thread.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<_> = self
            .virtual_schema
            .foreign_keys
            .iter()
            .filter(|k| k.database == self.database)
            .cloned()
            .collect();
        let catalog = Arc::new(Catalog::new(&self.schemas, &keys));
        let roots: BTreeSet<TableId> = match &self.root {
            Some(table) => BTreeSet::from([TableId::new(&self.schema, table)]),
            None => catalog
                .tables
                .keys()
                .filter(|t| t.schema == self.schema)
                .cloned()
                .collect(),
        };
        let mut tables = catalog.related(&roots, self.depth());
        let id = |t: &DiagramTable| TableId::new(&t.schema, &t.name);
        tables.extend(
            self.saved
                .added
                .iter()
                .map(id)
                .filter(|t| catalog.tables.contains_key(t)),
        );
        for gone in self.saved.removed.iter().map(id) {
            tables.remove(&gone);
        }
        let scene = Arc::new(Scene::new(&catalog, &tables, self.detail()));
        self.catalog = catalog;
        self.tables = tables;
        self.arranging = true;
        self.drag = None;
        let next = scene.clone();
        self.arrange = Some(cx.spawn(async move |this, cx| {
            let auto = cx.background_spawn(async move { layout(&next) }).await;
            this.update(cx, |t, cx| {
                let saved = t
                    .saved
                    .positions
                    .iter()
                    .map(|p| (TableId::new(&p.schema, &p.name), Point { x: p.x, y: p.y }));
                t.positions = arranged(&scene, auto, &saved.collect());
                t.scene = scene;
                t.hover = None;
                t.arranging = false;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let (profile, key) = (self.profile(cx), self.key());
        if let Err(e) = cx
            .global::<AppState>()
            .store
            .save_diagram(profile, &key, &self.saved)
        {
            self.message = Some(Err(format!("The arrangement could not be saved: {e}")));
            cx.notify();
        }
    }

    /// Keep where every table shown is now.
    fn remember_positions(&mut self, cx: &mut Context<Self>) {
        let shown: BTreeSet<&TableId> = self.scene.boxes.iter().map(|b| &b.id).collect();
        self.saved
            .positions
            .retain(|p| !shown.contains(&TableId::new(&p.schema, &p.name)));
        self.saved
            .positions
            .extend(
                self.scene
                    .boxes
                    .iter()
                    .zip(&self.positions)
                    .map(|(b, p)| DiagramPosition {
                        schema: b.id.schema.clone(),
                        name: b.id.name.clone(),
                        x: p.x,
                        y: p.y,
                    }),
            );
        self.save(cx);
    }

    fn set_detail(&mut self, detail: Detail, cx: &mut Context<Self>) {
        self.saved.detail = match detail {
            Detail::All => String::new(),
            Detail::Keys => "keys".into(),
            Detail::Names => "names".into(),
        };
        self.save(cx);
        self.rebuild(cx);
    }

    fn set_depth(&mut self, depth: usize, cx: &mut Context<Self>) {
        self.saved.depth = Some(depth);
        self.view = None;
        self.save(cx);
        self.rebuild(cx);
    }

    fn add_table(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = text.trim();
        // A name with a dot in it is tried whole, in the diagram's schema, first.
        let found = std::iter::once(TableId::new(&self.schema, text))
            .chain(
                text.split_once('.')
                    .map(|(schema, name)| TableId::new(schema, name)),
            )
            .find(|t| self.catalog.tables.contains_key(t));
        let Some(table) = found else {
            self.message = Some(Err(format!("There is no table {text} to add.")));
            cx.notify();
            return;
        };
        let entry = DiagramTable {
            schema: table.schema.clone(),
            name: table.name.clone(),
        };
        self.saved.removed.retain(|t| *t != entry);
        if !self.saved.added.contains(&entry) {
            self.saved.added.push(entry);
        }
        self.message = None;
        self.selected = Some(table);
        self.save(cx);
        self.rebuild(cx);
    }

    fn remove_selected(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.selected.take() else {
            return;
        };
        let entry = DiagramTable {
            schema: table.schema,
            name: table.name,
        };
        self.saved.added.retain(|t| *t != entry);
        if !self.saved.removed.contains(&entry) {
            self.saved.removed.push(entry);
        }
        self.save(cx);
        self.rebuild(cx);
    }

    fn relayout(&mut self, cx: &mut Context<Self>) {
        self.saved.positions.clear();
        self.view = None;
        self.save(cx);
        self.rebuild(cx);
    }

    fn open_selected(&mut self, sub: SubView, cx: &mut Context<Self>) {
        if let Some(t) = &self.selected {
            cx.emit(DiagramEvent::Open {
                relation: RelationRef {
                    database: self.database.clone(),
                    schema: t.schema.clone(),
                    name: t.name.clone(),
                    kind: RelationKind::Table,
                },
                sub,
            });
        }
    }

    // ---- pointer ------------------------------------------------------------------------------

    fn size(&self) -> (f32, f32) {
        self.canvas.get().map_or(UNPAINTED, |b| {
            (b.size.width.as_f32(), b.size.height.as_f32())
        })
    }

    fn current_view(&self) -> View {
        self.view
            .unwrap_or_else(|| View::fit(&rects(&self.scene, &self.positions), self.size()))
    }

    fn local(&self, at: gpui_kit::Point<Pixels>) -> (f32, f32) {
        let origin = self.canvas.get().map(|b| b.origin).unwrap_or_default();
        ((at.x - origin.x).as_f32(), (at.y - origin.y).as_f32())
    }

    fn table_at(&self, at: (f32, f32)) -> Option<usize> {
        let p = self.current_view().world(at);
        // The last drawn is on top.
        rects(&self.scene, &self.positions)
            .iter()
            .rposition(|r| r.contains(p))
    }

    fn center_on(&mut self, p: Point) {
        let view = self.current_view();
        let (w, h) = self.size();
        self.view = Some(View {
            x: p.x - w / view.zoom / 2.0,
            y: p.y - h / view.zoom / 2.0,
            zoom: view.zoom,
        });
    }

    /// The pointer went down at `at`, measured from the canvas's top left corner.
    fn press(&mut self, at: (f32, f32), cx: &mut Context<Self>) {
        if self.arranging || self.scene.boxes.is_empty() {
            return;
        }
        let view = self.current_view();
        self.view = Some(view);
        let map = MiniMap::new(&rects(&self.scene, &self.positions), self.size());
        self.drag = Some(if map.contains(at) {
            self.center_on(map.world(at));
            Drag::Map
        } else if let Some(index) = self.table_at(at) {
            let held = view.world(at);
            self.selected = Some(self.scene.boxes[index].id.clone());
            Drag::Table {
                index,
                grip: Point {
                    x: held.x - self.positions[index].x,
                    y: held.y - self.positions[index].y,
                },
                moved: false,
            }
        } else {
            self.selected = None;
            Drag::Pan { from: at, view }
        });
        cx.notify();
    }

    fn moved(&mut self, at: (f32, f32), pressed: bool, cx: &mut Context<Self>) {
        if !pressed {
            self.release(cx);
            let hover = self.table_at(at);
            if hover != self.hover {
                self.hover = hover;
                cx.notify();
            }
            return;
        }
        let view = self.current_view();
        match &mut self.drag {
            Some(Drag::Pan { from, view: was }) => {
                self.view = Some(View {
                    x: was.x - (at.0 - from.0) / was.zoom,
                    y: was.y - (at.1 - from.1) / was.zoom,
                    zoom: was.zoom,
                });
            }
            Some(Drag::Table { index, grip, moved }) => {
                let p = view.world(at);
                let to = Point {
                    x: p.x - grip.x,
                    y: p.y - grip.y,
                };
                if let Some(slot) = self.positions.get_mut(*index)
                    && *slot != to
                {
                    *slot = to;
                    *moved = true;
                }
            }
            Some(Drag::Map) => {
                let map = MiniMap::new(&rects(&self.scene, &self.positions), self.size());
                self.center_on(map.world(at));
            }
            None => return,
        }
        cx.notify();
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Table { moved: true, .. }) => self.remember_positions(cx),
            Some(_) => {}
            None => return,
        }
        cx.notify();
    }

    fn zoom_by(&mut self, factor: f32, at: (f32, f32), cx: &mut Context<Self>) {
        self.view = Some(self.current_view().zoomed(factor, at));
        cx.notify();
    }

    fn wheel(&mut self, ev: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let dy = ev.delta.pixel_delta(window.line_height()).y.as_f32();
        if dy != 0.0 {
            // Scrolling up (positive) zooms in.
            let factor = (1.0 + dy / 500.0).clamp(0.5, 2.0);
            self.zoom_by(factor, self.local(ev.position), cx);
        }
    }

    // ---- export -------------------------------------------------------------------------------

    fn ask_and_export(&mut self, format: Format, cx: &mut Context<Self>) {
        let name = format!(
            "{}.{}",
            self.root.as_deref().unwrap_or(&self.schema),
            format.extension()
        )
        .replace(['/', '\\'], "_");
        let asked = cx.prompt_for_new_path(&saveslot_store::default_export_dir(), Some(&name));
        self.export = Some(cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = asked.await {
                this.update(cx, |t, cx| t.write_export(format, path, cx))
                    .ok();
            }
        }));
    }

    fn write_export(&mut self, format: Format, path: PathBuf, cx: &mut Context<Self>) {
        let (scene, positions) = (self.scene.clone(), self.positions.clone());
        let (catalog, tables) = (self.catalog.clone(), self.tables.clone());
        self.export = Some(cx.spawn(async move |this, cx| {
            let done = cx
                .background_spawn(async move {
                    let mut note = "";
                    let bytes = match format {
                        Format::Svg => saveslot_diagram::svg(&scene, &positions).into_bytes(),
                        Format::Png => {
                            let svg = saveslot_diagram::svg(&scene, &positions);
                            let png = saveslot_diagram::png(&svg).map_err(|e| e.to_string())?;
                            if png.scaled_down {
                                note = " It was scaled down to fit 8192 pixels.";
                            }
                            png.bytes
                        }
                        Format::Mermaid => {
                            saveslot_diagram::mermaid(&catalog, &tables).into_bytes()
                        }
                        Format::PlantUml => {
                            saveslot_diagram::plantuml(&catalog, &tables).into_bytes()
                        }
                        Format::Dbml => saveslot_diagram::dbml(&catalog, &tables).into_bytes(),
                    };
                    saveslot_store::atomic_write(&path, &bytes, false)
                        .map_err(|e| format!("Could not write {}: {e}", path.display()))?;
                    Ok::<_, String>(format!("Saved {}.{note}", path.display()))
                })
                .await;
            this.update(cx, |t, cx| {
                t.message = Some(done);
                cx.notify();
            })
            .ok();
        }));
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let detail = self.detail();
        let depth = self.depth();
        let selected = self.selected.is_some();
        let runs = self.conns.read(cx).runs_statements();
        let button = |id: &'static str, label: &'static str| Button::new(id).small().label(label);
        let choose = |id: &'static str, label: &'static str, d: Detail, cx: &mut Context<Self>| {
            button(id, label)
                .ghost()
                .selected(detail == d)
                .on_click(cx.listener(move |this, _, _, cx| this.set_detail(d, cx)))
        };
        let exports: Vec<Button> = Format::ALL
            .into_iter()
            .map(|f| {
                Button::new(SharedString::from(format!(
                    "diagram-export-{}",
                    f.extension()
                )))
                .small()
                .ghost()
                .label(f.label())
                .disabled(self.scene.boxes.is_empty())
                .on_click(cx.listener(move |this, _, _, cx| this.ask_and_export(f, cx)))
            })
            .collect();
        h_flex()
            .flex_wrap()
            .gap(ui::space::SM)
            .p(ui::space::XS)
            .items_center()
            .child(
                h_flex()
                    .child(choose("diagram-all", "All columns", Detail::All, cx))
                    .child(choose("diagram-keys", "Keys", Detail::Keys, cx))
                    .child(choose("diagram-names", "Names", Detail::Names, cx)),
            )
            .child(
                h_flex()
                    .gap(ui::space::XS)
                    .items_center()
                    .child(ui::caption(format!("Related: {depth}"), cx))
                    .child(
                        button("diagram-fewer", "−")
                            .disabled(depth == 0)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_depth(depth.saturating_sub(1), cx)
                            })),
                    )
                    .child(button("diagram-more", "+").on_click(
                        cx.listener(move |this, _, _, cx| this.set_depth(depth + 1, cx)),
                    )),
            )
            .child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(div().w(px(180.)).child(Input::new(&self.add).small()))
                    .child(button("diagram-add", "Add table").on_click(cx.listener(
                        |this, _, _, cx| {
                            let text = this.add.read(cx).value().to_string();
                            this.add_table(&text, cx)
                        },
                    ))),
            )
            .child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(
                        button("diagram-remove", "Remove")
                            .disabled(!selected)
                            .on_click(cx.listener(|this, _, _, cx| this.remove_selected(cx))),
                    )
                    .children(runs.then(|| {
                        button("diagram-data", "Open data")
                            .debug_selector(|| "diagram-data".into())
                            .disabled(!selected)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.open_selected(SubView::Data, cx)),
                            )
                    }))
                    .child(
                        button("diagram-structure", "Structure")
                            .debug_selector(|| "diagram-structure".into())
                            .disabled(!selected)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_selected(SubView::Structure, cx)
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap(ui::space::XS)
                    .child(
                        button("diagram-relayout", "Re-layout")
                            .on_click(cx.listener(|this, _, _, cx| this.relayout(cx))),
                    )
                    .child(
                        button("diagram-fit", "Fit").on_click(cx.listener(|this, _, _, cx| {
                            this.view = None;
                            cx.notify();
                        })),
                    )
                    .child(button("diagram-out", "Zoom out").on_click(cx.listener(
                        |this, _, _, cx| {
                            let (w, h) = this.size();
                            this.zoom_by(0.8, (w / 2.0, h / 2.0), cx)
                        },
                    )))
                    .child(button("diagram-in", "Zoom in").on_click(cx.listener(
                        |this, _, _, cx| {
                            let (w, h) = this.size();
                            this.zoom_by(1.25, (w / 2.0, h / 2.0), cx)
                        },
                    ))),
            )
            .child(
                h_flex()
                    .items_center()
                    .child(ui::caption("Export".to_owned(), cx))
                    .children(exports),
            )
    }
}

impl Render for DiagramTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = if self.reading {
            Some(Ok("Reading the schema…".to_owned()))
        } else if self.arranging {
            Some(Ok("Laying out…".to_owned()))
        } else if self.message.is_some() {
            self.message.clone()
        } else if self.scene.boxes.is_empty() {
            Some(Ok("There are no tables to show.".to_owned()))
        } else {
            None
        };
        let status = status.map(|s| {
            let (color, text) = match s {
                Ok(text) => (cx.theme().muted_foreground, text),
                Err(text) => (cx.theme().danger, text),
            };
            div()
                .px(ui::space::SM)
                .text_size(ui::text::SM)
                .text_color(color)
                .child(text)
        });

        let ink = Ink::new(cx);
        let painted = Painted {
            scene: self.scene.clone(),
            positions: self.positions.clone(),
            view: self.view,
            lit: self.hover.or_else(|| {
                let selected = self.selected.as_ref()?;
                self.scene.boxes.iter().position(|b| b.id == *selected)
            }),
            selected: self.selected.clone(),
            names_only: matches!(self.drag, Some(Drag::Pan { .. })),
        };
        let seen = self.canvas.clone();
        let surface = canvas(
            move |bounds, _, _| seen.set(Some(bounds)),
            move |bounds, _, window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    painted.paint(bounds, &ink, window, cx)
                });
            },
        )
        .size_full();

        v_flex()
            .size_full()
            .child(self.toolbar(cx))
            .children(status)
            .child(
                div()
                    .id("diagram-surface")
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .cursor_grab()
                    .child(surface)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                            this.press(this.local(ev.position), cx)
                        }),
                    )
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        let pressed = ev.pressed_button == Some(MouseButton::Left);
                        this.moved(this.local(ev.position), pressed, cx)
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, cx| this.release(cx)),
                    )
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, w, cx| this.wheel(ev, w, cx))),
            )
    }
}

/// The schemas the tables of `schema` reference.
fn referenced(schema: &SchemaModel) -> BTreeSet<String> {
    schema
        .objects
        .iter()
        .filter_map(|o| match &o.body {
            saveslot_model::Body::Table(t) => Some(t),
            _ => None,
        })
        .flat_map(|t| &t.constraints)
        .filter_map(|c| c.foreign.as_ref().map(|f| f.schema.clone()))
        .collect()
}

#[derive(Clone, Copy)]
struct Ink {
    paper: Hsla,
    header: Hsla,
    border: Hsla,
    text: Hsla,
    muted: Hsla,
    lit: Hsla,
}

impl Ink {
    fn new(cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            paper: theme.background,
            header: theme.muted,
            border: theme.border,
            text: theme.foreground,
            muted: theme.muted_foreground,
            lit: theme.primary,
        }
    }
}

/// What one frame draws.
struct Painted {
    scene: Arc<Scene>,
    positions: Vec<Point>,
    view: Option<View>,
    /// The table whose edges stand out.
    lit: Option<usize>,
    selected: Option<TableId>,
    names_only: bool,
}

impl Painted {
    fn paint(&self, bounds: Bounds<Pixels>, ink: &Ink, window: &mut Window, cx: &mut App) {
        let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
        let rects = rects(&self.scene, &self.positions);
        if rects.is_empty() {
            return;
        }
        let view = self
            .view
            .unwrap_or_else(|| View::fit(&rects, (width, height)));
        let at = |(x, y): (f32, f32)| bounds.origin + point(px(x), px(y));
        let seen = Rect {
            x: view.x,
            y: view.y,
            w: width / view.zoom,
            h: height / view.zoom,
        };
        let visible = |r: &Rect| {
            r.x < seen.x + seen.w
                && seen.x < r.x + r.w
                && r.y < seen.y + seen.h
                && seen.y < r.y + r.h
        };

        for (edge, path) in self.scene.edges.iter().zip(route(&self.scene, &rects)) {
            let spans: Vec<Rect> = path
                .iter()
                .map(|p| Rect {
                    x: p.x - 1.0,
                    y: p.y - 1.0,
                    w: 2.0,
                    h: 2.0,
                })
                .collect();
            if !visible(&Rect::around(&spans)) {
                continue;
            }
            let lit = self.lit.is_some_and(|t| t == edge.from || t == edge.to);
            let color = if lit { ink.lit } else { ink.muted };
            let thick = if lit { 2.0 } else { 1.0 };
            let mut line = PathBuilder::stroke(px(thick));
            if edge.virtual_key {
                line = line.dash_array(&[px(6.0), px(4.0)]);
            }
            let mut points = path.iter().map(|p| at(view.screen(*p)));
            if let Some(first) = points.next() {
                line.move_to(first);
                points.for_each(|p| line.line_to(p));
                // A path too short to draw is left out.
                if let Ok(line) = line.build() {
                    window.paint_path(line, color);
                }
            }
            for (a, b) in end_marks(edge, &path) {
                let mut mark = PathBuilder::stroke(px(thick));
                mark.move_to(at(view.screen(a)));
                mark.line_to(at(view.screen(b)));
                if let Ok(mark) = mark.build() {
                    window.paint_path(mark, color);
                }
            }
        }

        let font = window.text_style().font();
        let mut write = |text: &str, p: (f32, f32), color: Hsla, window: &mut Window| {
            // One line only: a name may hold a line break.
            let text: SharedString = text.replace(char::is_control, " ").into();
            let run = TextRun {
                len: text.len(),
                font: font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let size = px(12.0 * view.zoom);
            let line = window.text_system().shape_line(text, size, &[run], None);
            // A label that cannot be drawn is no reason to fail the frame.
            let _ = line.paint(at(p), size * 1.3, TextAlign::Left, None, window, cx);
        };
        let rows_shown = view.zoom >= ROWS_ZOOM && !self.names_only;
        for (node, r) in self.scene.boxes.iter().zip(&rects) {
            if !visible(r) {
                continue;
            }
            let (x, y) = view.screen(Point { x: r.x, y: r.y });
            let z = view.zoom;
            let outer = Bounds::new(at((x, y)), size(px(r.w * z), px(r.h * z)));
            window.paint_quad(fill(outer, ink.paper));
            window.paint_quad(fill(
                Bounds::new(at((x, y)), size(px(r.w * z), px(HEADER_HEIGHT * z))),
                ink.header,
            ));
            let selected = self.selected.as_ref() == Some(&node.id);
            let border = if selected { ink.lit } else { ink.border };
            window.paint_quad(outline(outer, border, Default::default()));
            if z < TITLE_ZOOM {
                continue;
            }
            // Text is cut at the box's edge.
            window.with_content_mask(Some(ContentMask { bounds: outer }), |window| {
                write(
                    &node.title,
                    (x + PADDING * z, y + 6.0 * z),
                    ink.text,
                    window,
                );
                if !rows_shown {
                    return;
                }
                for (i, row) in node.rows.iter().enumerate() {
                    let top = y + (HEADER_HEIGHT + i as f32 * ROW_HEIGHT + 1.0) * z;
                    write(&row.marker, (x + PADDING * z, top), ink.muted, window);
                    write(&row.name, (x + (PADDING + 44.0) * z, top), ink.text, window);
                    let used = 44.0 + (row.name.chars().count() as f32 + 1.0) * 7.2;
                    let wanted = row.type_text.chars().count() as f32 * 7.2;
                    let left = (r.w - PADDING - wanted).max(PADDING + used);
                    write(&row.type_text, (x + left * z, top), ink.muted, window);
                }
            });
        }

        let map = MiniMap::new(&rects, (width, height));
        let frame = Bounds::new(at(map.origin), size(px(MAP_WIDTH), px(MAP_HEIGHT)));
        window.paint_quad(fill(frame, ink.header));
        window.paint_quad(outline(frame, ink.border, Default::default()));
        window.with_content_mask(Some(ContentMask { bounds: frame }), |window| {
            for r in &rects {
                let corner = map.screen(Point { x: r.x, y: r.y });
                window.paint_quad(fill(
                    Bounds::new(
                        at(corner),
                        size(
                            px((r.w * map.scale).max(1.0)),
                            px((r.h * map.scale).max(1.0)),
                        ),
                    ),
                    ink.muted,
                ));
            }
            let corner = map.screen(Point {
                x: seen.x,
                y: seen.y,
            });
            window.paint_quad(outline(
                Bounds::new(
                    at(corner),
                    size(px(seen.w * map.scale), px(seen.h * map.scale)),
                ),
                ink.lit,
                Default::default(),
            ));
        });
    }
}

#[cfg(test)]
mod for_test {
    use super::*;

    impl DiagramTab {
        pub fn painted(&self) -> bool {
            self.canvas.get().is_some()
        }

        pub fn ready(&self) -> bool {
            !self.reading && !self.arranging
        }

        pub fn table_names(&self) -> Vec<String> {
            self.scene.boxes.iter().map(|b| b.id.name.clone()).collect()
        }

        pub fn virtual_edges(&self) -> usize {
            self.scene.edges.iter().filter(|e| e.virtual_key).count()
        }

        pub fn edges(&self) -> usize {
            self.scene.edges.len()
        }

        pub fn position(&self, table: &str) -> Option<Point> {
            let i = self.scene.boxes.iter().position(|b| b.id.name == table)?;
            self.positions.get(i).copied()
        }

        /// Drag the header of `table` by `(dx, dy)` diagram units.
        pub fn drag_for_test(&mut self, table: &str, dx: f32, dy: f32, cx: &mut Context<Self>) {
            let from = self.position(table).expect("shown");
            let view = self.current_view();
            let (x, y) = view.screen(Point {
                x: from.x + 4.0,
                y: from.y + 4.0,
            });
            self.press((x, y), cx);
            self.moved((x + dx * view.zoom, y + dy * view.zoom), true, cx);
            self.release(cx);
        }

        pub fn selected_name(&self) -> Option<String> {
            self.selected.as_ref().map(|t| t.name.clone())
        }

        pub fn add_for_test(&mut self, text: &str, cx: &mut Context<Self>) {
            self.add_table(text, cx);
        }

        pub fn remove_for_test(&mut self, cx: &mut Context<Self>) {
            self.remove_selected(cx);
        }

        pub fn set_depth_for_test(&mut self, depth: usize, cx: &mut Context<Self>) {
            self.set_depth(depth, cx);
        }

        pub fn relayout_for_test(&mut self, cx: &mut Context<Self>) {
            self.relayout(cx);
        }

        pub fn export_for_test(&mut self, format: Format, path: PathBuf, cx: &mut Context<Self>) {
            self.write_export(format, path, cx);
        }

        pub fn message(&self) -> Option<Result<String, String>> {
            self.message.clone()
        }
    }
}
