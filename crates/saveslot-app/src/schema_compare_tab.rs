//! Schema compare (Phase 14o, SC-7, SC-8): two sides, each a schema of this connection, a saved
//! model snapshot, a folder of DDL files or a saved DDL folder; the differences with each object's
//! DDL side by side; and a migration script of the ticked changes. The script is never run from
//! here.

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::label::Label;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{
    Disableable as _, Icon, IndexPath, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, Window, div, prelude::FluentBuilder as _,
    px, relative,
};
use saveslot_core::text_diff::diff_text;
use saveslot_core::{Capabilities, ConnectionProfile, EngineKind};
use saveslot_model::{DatabaseModel, ObjectKind, SchemaModel};
use saveslot_pg::SessionHandle;
use saveslot_schema::{
    Change, DdlFile, DdlOptions, DiffOptions, Entry, GenerateOptions, Migration, Presence, Report,
    ReportKind, Selection, Side, Subject, comparable, describe_change, diff, generate_script,
    migration_text, read_ddl, renames,
};
use saveslot_store::{ModelSnapshots, SnapshotInfo, read_ddl_folder};

use crate::connection_manager::CancelOnDrop;
use crate::diff_view::DiffView;
use crate::notify::Severity;
use crate::profile_connections::{ProfileConnections, confined, default_schema, read_source};
use crate::state::AppState;
use crate::ui;

const LIST_WIDTH: f32 = 360.;
/// Room for the four kinds of one side.
const MIN_SIDE_WIDTH: f32 = 340.;
/// How much of the height beside the list the script takes; the rest shows the chosen change.
const SCRIPT_PART: f32 = 0.45;

pub enum SchemaCompareEvent {
    OpenQuery { database: String, sql: String },
}

impl EventEmitter<SchemaCompareEvent> for SchemaCompareTab {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Database,
    Snapshot,
    /// Any folder of DDL files, read in the other side's dialect.
    Folder,
    /// A folder of DDL files saved as a data source, which has its own dialect, schema and order.
    Source,
}

/// A saved DDL folder.
#[derive(Clone)]
struct SavedFolder {
    profile: ConnectionProfile,
    /// The folder of the workspace it belongs to, which it must not lead out of.
    workspace: Option<PathBuf>,
}

impl SavedFolder {
    fn label(&self) -> String {
        format!("{} · {}", self.profile.name, self.profile.summary())
    }
}

struct SideInput {
    kind: Kind,
    /// `(database, schema)` in the order of the select.
    schemas: Vec<(String, String)>,
    schema: Entity<SelectState<Vec<String>>>,
    snapshot: Entity<SelectState<Vec<String>>>,
    folder: Option<PathBuf>,
    source: Entity<SelectState<Vec<String>>>,
}

/// What one side turned out to hold.
struct Loaded {
    model: DatabaseModel,
    engine: EngineKind,
    /// The connected server's; the engine's own for a snapshot or files.
    capabilities: Capabilities,
    /// Profile and schema names, or the folder: what the script's header says.
    label: String,
    /// Where a script for this side can be opened: only in a database this window is connected to.
    database: Option<String>,
    /// What of its files is not in the model.
    unread: Vec<String>,
}

/// What to load for one side, read from the inputs.
enum Wanted {
    Database(String, String),
    Snapshot(i64, String),
    Folder(PathBuf),
    Source(Box<SavedFolder>),
}

/// A side that is files, for a background thread.
struct FileSide {
    from: Files,
    /// The database and the first schema of the other side, if that is loaded. Only that schema is
    /// compared.
    database: Option<String>,
    schema: Option<String>,
}

enum Files {
    Loose(PathBuf, EngineKind),
    Saved(Box<SavedFolder>),
}

impl FileSide {
    fn load(self, cancel: &AtomicBool) -> Result<Loaded, String> {
        // Set for a saved folder whose own schema is not the one compared.
        let mut other_schema = false;
        let (name, label, engine, read, only) = match self.from {
            Files::Loose(folder, engine) => {
                let (files, mut reports) = ddl_files(&folder, cancel)?;
                let database = self.database.as_deref().unwrap_or("files");
                let mut read = read_ddl(engine, database, self.schema.as_deref(), &files);
                reports.append(&mut read.reports);
                read.reports = reports;
                let name = folder.display().to_string();
                let label = format!("folder {name}");
                (name, label, engine, read, self.schema)
            }
            Files::Saved(folder) => {
                let mut p = confined(&folder.profile, folder.workspace.as_deref())?;
                // Names in the files can begin with the database's, which is the other side's.
                if let Some(database) = self.database {
                    p.database = database;
                }
                let read = read_source(&p, cancel)?;
                let label = t!("compare-source-label", name = p.name.clone());
                other_schema = self.schema.is_some() && self.schema != default_schema(&p);
                // With files on the other side too, the first saved folder says which schema.
                let only = self.schema.or_else(|| default_schema(&p));
                (p.name, label, p.engine, read, only)
            }
        };
        let mut model = read.model;
        if let Some(schema) = only {
            model.schemas.retain(|s| s.name == schema);
            if model.schemas.iter().all(|s| s.objects.is_empty()) {
                return Err(defines_nothing(&name, &schema, other_schema, &read.reports));
            }
        }
        Ok(Loaded {
            model,
            engine,
            capabilities: engine.capabilities(),
            label,
            database: None,
            unread: unread(&read.reports),
        })
    }
}

impl Loaded {
    fn side(&self) -> Side<'_> {
        Side {
            model: &self.model,
            engine: self.engine,
        }
    }
}

struct Compared {
    sides: [Loaded; 2],
    /// Left is changed to match right; else right to match left.
    forward: bool,
    migration: Migration,
    renames: Vec<String>,
    equal: Vec<String>,
    /// What of the files is not in the comparison.
    unread: Vec<String>,
    script: Result<String, String>,
    time: String,
}

impl Compared {
    /// `(changed, wanted)`.
    fn ends(&self) -> (&Loaded, &Loaded) {
        let [left, right] = &self.sides;
        if self.forward {
            (left, right)
        } else {
            (right, left)
        }
    }

    fn write_script(&mut self) {
        let (from, to) = self.ends();
        let options = DdlOptions {
            fixed_indexed_types: !from
                .capabilities
                .contains(Capabilities::RETYPE_INDEXED_COLUMN),
            ..DdlOptions::default()
        };
        self.script = self
            .migration
            .script(from.side(), to.side(), &options)
            .map(|statements| {
                migration_text(from.engine, &from.label, &to.label, &self.time, &statements)
            })
            .map_err(|e| e.to_string());
    }
}

pub struct SchemaCompareTab {
    conns: Entity<ProfileConnections>,
    inputs: [SideInput; 2],
    snapshots: Vec<SnapshotInfo>,
    /// The saved DDL folders, by name.
    sources: Vec<SavedFolder>,
    forward: bool,
    owners: bool,
    grants: bool,
    destructive_only: bool,
    show_equal: bool,
    kind: Option<ObjectKind>,
    compared: Option<Compared>,
    selected: Option<usize>,
    diff: Option<Entity<DiffView>>,
    script_editor: Option<Entity<EditorState>>,
    script_stale: bool,
    /// The comparison that is running, and what stops its reading of files.
    busy: Option<(CancelOnDrop, Task<()>)>,
    /// The schema being read and its session, for the status line and Cancel.
    reading: Option<(String, SessionHandle)>,
    message: Option<Result<String, String>>,
}

fn snapshot_label(s: &SnapshotInfo) -> String {
    let taken = chrono::DateTime::from_timestamp(s.taken, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default();
    let note = if s.readable { "" } else { " (unreadable)" };
    format!(
        "{} · {}.{} · {taken}{note}",
        s.profile, s.database, s.schema
    )
}

/// The DDL files of `folder`, and a report for each thing in it that could not be read.
fn ddl_files(folder: &Path, cancel: &AtomicBool) -> Result<(Vec<DdlFile>, Vec<Report>), String> {
    let read = read_ddl_folder(folder, &[], cancel).map_err(|e| e.to_string())?;
    if read.files.is_empty() {
        if read.unread.is_empty() {
            return Err(format!("{} holds no .sql files.", folder.display()));
        }
        let why: Vec<String> = read
            .unread
            .iter()
            .map(|u| format!("Cannot read {}: {}.", u.name, u.why))
            .collect();
        return Err(why.join(" "));
    }
    Ok(crate::profile_connections::ddl_files(read))
}

/// One line for a report: of a statement, of a whole file, or of the files as a whole.
fn report_text(r: &Report) -> String {
    if r.file.is_empty() {
        r.message.clone()
    } else if r.statement.is_empty() {
        format!("{}: {}", r.file, r.message)
    } else {
        format!("{}:{}: {} — {}", r.file, r.line, r.message, r.statement)
    }
}

/// A line for each report of something the model lacks.
fn unread(reports: &[Report]) -> Vec<String> {
    reports
        .iter()
        .filter(|r| r.kind == ReportKind::Unsupported)
        .map(report_text)
        .collect()
}

/// Why files without anything in `schema` are not compared. What was not read may be what defines
/// it, so the first of that is named. `other_schema` says that the files are a saved folder of
/// another schema, which can be compared as loose files.
fn defines_nothing(name: &str, schema: &str, other_schema: bool, reports: &[Report]) -> String {
    let mut why = t!(
        "compare-defines-nothing",
        name = name.to_owned(),
        schema = schema.to_owned()
    );
    if other_schema {
        why = format!(
            "{why} {}",
            t!("compare-other-schema", schema = schema.to_owned())
        );
    }
    let mut unread = reports
        .iter()
        .filter(|r| r.kind == ReportKind::Unsupported && !r.file.is_empty())
        .map(report_text);
    if let Some(first) = unread.next() {
        why.push(' ');
        why.push_str(&t!(
            "compare-first-unread",
            what = first,
            more = unread.count()
        ));
    }
    why
}

/// The DDL of one object, for the side-by-side view; empty when the side does not have it.
fn ddl_of(side: &Loaded, subject: &Subject, owners: bool, grants: bool) -> String {
    let (schema, selection): (&str, Option<(ObjectKind, &str)>) = match subject {
        Subject::Schema(name) => (name, None),
        Subject::Object(key) => (&key.schema, Some((key.kind, &key.name))),
    };
    let Some(found) = side.model.schema(schema) else {
        return String::new();
    };
    let Some((kind, name)) = selection else {
        return format!("CREATE SCHEMA {schema};");
    };
    let selection: Selection = [(kind, name.to_owned())].into_iter().collect();
    let options = GenerateOptions {
        owners,
        grants,
        comments: true,
        ..GenerateOptions::default()
    };
    match generate_script(
        side.engine,
        &side.model.name,
        found,
        Some(&selection),
        &options,
    ) {
        Ok(script) => script
            .before
            .iter()
            .filter(|s| !s.sql.starts_with("CREATE SCHEMA") && !s.sql.starts_with("SET "))
            .map(|s| format!("{}\n", s.script()))
            .collect(),
        Err(e) => format!("-- {e}"),
    }
}

/// The names of what both sides hold and no change touches.
fn equal_objects(a: &DatabaseModel, b: &DatabaseModel, migration: &Migration) -> Vec<String> {
    let changed: BTreeSet<(ObjectKind, &str)> = migration
        .changes()
        .iter()
        .filter_map(|c| match &c.object {
            Subject::Object(k) => Some((k.kind, k.name.as_str())),
            Subject::Schema(_) => None,
        })
        .collect();
    let mut out = BTreeSet::new();
    for schema in &a.schemas {
        let Some(other) = b.schema(&schema.name) else {
            continue;
        };
        for o in &schema.objects {
            let both = other
                .objects
                .iter()
                .any(|p| p.meta.kind == o.meta.kind && p.meta.name == o.meta.name);
            if both && !changed.contains(&(o.meta.kind, o.meta.name.as_str())) {
                out.insert(format!("{} ({})", o.meta.name, o.meta.kind.label()));
            }
        }
    }
    out.into_iter().collect()
}

fn one_schema(database: &str, schema: SchemaModel) -> DatabaseModel {
    DatabaseModel {
        name: database.to_owned(),
        schemas: vec![schema],
        shared: Vec::new(),
    }
}

impl SchemaCompareTab {
    pub fn new(
        conns: Entity<ProfileConnections>,
        database: String,
        schema: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut schemas: Vec<(String, String)> = {
            let c = conns.read(cx);
            c.models
                .iter()
                .filter_map(|(db, state)| Some((db, state.model.as_ref()?)))
                .flat_map(|(db, model)| {
                    model
                        .schemas
                        .iter()
                        .map(move |s| (db.clone(), s.name.clone()))
                })
                .collect()
        };
        let first = (database, schema);
        if !schemas.contains(&first) {
            schemas.push(first.clone());
        }
        schemas.sort();
        let current = schemas.iter().position(|s| *s == first).unwrap_or(0);
        let labels: Vec<String> = {
            let c = conns.read(cx);
            let label = |(d, s): &(String, String)| format!("{}.{s}", c.database_label(d));
            schemas.iter().map(label).collect()
        };
        let mut input = || SideInput {
            kind: Kind::Database,
            schemas: schemas.clone(),
            schema: cx.new(|cx| {
                SelectState::new(labels.clone(), Some(IndexPath::new(current)), window, cx)
            }),
            snapshot: cx.new(|cx| SelectState::new(Vec::new(), None, window, cx)),
            folder: None,
            source: cx.new(|cx| SelectState::new(Vec::new(), None, window, cx)),
        };
        let inputs = [input(), input()];
        let mut tab = Self {
            conns,
            inputs,
            snapshots: Vec::new(),
            sources: Vec::new(),
            forward: true,
            owners: false,
            grants: false,
            destructive_only: false,
            show_equal: false,
            kind: None,
            compared: None,
            selected: None,
            diff: None,
            script_editor: None,
            script_stale: false,
            busy: None,
            reading: None,
            message: None,
        };
        tab.list_snapshots(window, cx);
        tab.list_sources(window, cx);
        tab
    }

    fn store(cx: &Context<Self>) -> ModelSnapshots {
        ModelSnapshots::new(cx.global::<AppState>().db.clone())
    }

    fn list_snapshots(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Self::store(cx).list() {
            Ok(list) => self.snapshots = list,
            Err(e) => self.message = Some(Err(format!("Cannot list the snapshots: {e}"))),
        }
        let labels: Vec<String> = self.snapshots.iter().map(snapshot_label).collect();
        for input in &self.inputs {
            let labels = labels.clone();
            input.snapshot.update(cx, |s, cx| {
                s.set_items(labels, window, cx);
                s.set_selected_index(None, window, cx);
            });
        }
        cx.notify();
    }

    fn selected_snapshot(&self, side: usize, cx: &Context<Self>) -> Option<&SnapshotInfo> {
        let row = self.inputs[side].snapshot.read(cx).selected_index(cx)?.row;
        self.snapshots.get(row)
    }

    fn delete_snapshot(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.selected_snapshot(side, cx).map(|s| s.id) else {
            return;
        };
        if let Err(e) = Self::store(cx).delete(id) {
            self.message = Some(Err(format!("Cannot delete the snapshot: {e}")));
        }
        self.list_snapshots(window, cx);
    }

    /// Lists the saved DDL folders, of this computer and of the open workspace, but not the one of
    /// this window: it is there as the database. What was chosen stays chosen.
    fn list_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = cx.global::<AppState>().store.clone();
        let own = self.conns.read(cx).profile.id;
        let shared: Vec<SavedFolder> = crate::workspace_state::current(cx)
            .map(|w| {
                let w = w.read(cx);
                let saved = |p: &ConnectionProfile| SavedFolder {
                    profile: p.clone(),
                    workspace: Some(w.open.root.clone()),
                };
                w.sources().map(saved).collect()
            })
            .unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_spawn(async move { store.load_connections() })
                .await;
            this.update_in(cx, |this, window, cx| {
                let asked = this.inputs.iter().any(|i| i.kind == Kind::Source);
                if let Some(why) = loaded.notice.filter(|_| asked) {
                    this.message = Some(Err(why));
                }
                let of_this_computer = |profile| SavedFolder {
                    profile,
                    workspace: None,
                };
                let mut sources: Vec<SavedFolder> = loaded
                    .profiles
                    .into_iter()
                    .map(of_this_computer)
                    .chain(shared)
                    .filter(|s| {
                        s.profile.id != own
                            && !s
                                .profile
                                .capabilities()
                                .contains(Capabilities::RUNS_STATEMENTS)
                    })
                    .collect();
                sources.sort_by_cached_key(|s| (s.profile.name.to_lowercase(), s.label()));
                let labels: Vec<String> = sources.iter().map(SavedFolder::label).collect();
                for side in 0..this.inputs.len() {
                    let chosen = this.selected_source(side, cx).map(|s| s.profile.id);
                    let row = sources.iter().position(|s| Some(s.profile.id) == chosen);
                    let labels = labels.clone();
                    this.inputs[side].source.update(cx, |s, cx| {
                        s.set_items(labels, window, cx);
                        s.set_selected_index(row.map(IndexPath::new), window, cx);
                    });
                }
                this.sources = sources;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn selected_source(&self, side: usize, cx: &Context<Self>) -> Option<&SavedFolder> {
        let row = self.inputs[side].source.read(cx).selected_index(cx)?.row;
        self.sources.get(row)
    }

    fn wanted(&self, side: usize, cx: &Context<Self>) -> Result<Wanted, String> {
        let input = &self.inputs[side];
        let which = ["left", "right"][side.min(1)];
        match input.kind {
            Kind::Database => input
                .schema
                .read(cx)
                .selected_index(cx)
                .and_then(|i| input.schemas.get(i.row))
                .map(|(d, s)| Wanted::Database(d.clone(), s.clone()))
                .ok_or_else(|| format!("Choose a schema for the {which} side.")),
            Kind::Snapshot => match self.selected_snapshot(side, cx) {
                Some(s) if s.readable => Ok(Wanted::Snapshot(s.id, snapshot_label(s))),
                Some(_) => Err("Another version of SaveSlot wrote that snapshot.".into()),
                None => Err(format!("Choose a snapshot for the {which} side.")),
            },
            Kind::Folder => input
                .folder
                .clone()
                .map(Wanted::Folder)
                .ok_or_else(|| format!("Choose a folder for the {which} side.")),
            Kind::Source => self
                .selected_source(side, cx)
                .map(|s| Wanted::Source(Box::new(s.clone())))
                .ok_or_else(|| t!("compare-source-choose", side = which)),
        }
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        let wanted = self
            .wanted(0, cx)
            .and_then(|a| Ok([a, self.wanted(1, cx)?]));
        let wanted = match wanted {
            Ok(w) => w,
            Err(e) => {
                self.message = Some(Err(e));
                cx.notify();
                return;
            }
        };
        let (profile, engine) = {
            let c = self.conns.read(cx);
            (c.profile.name.clone(), c.session.info().engine)
        };
        let conns = self.conns.downgrade();
        let store = Self::store(cx);
        let snapshots = self.snapshots.clone();
        let (owners, grants) = (self.owners, self.grants);
        self.message = None;
        self.compared = None;
        self.selected = None;
        self.diff = None;
        let tag = ActionTag::new(t!("action-compare"));
        let stop = CancelOnDrop::default();
        let stopped = stop.0.clone();
        let task = cx.spawn(async move |this, cx| {
            let done = async {
                let mut sides: [Option<Loaded>; 2] = [None, None];
                for (i, want) in wanted.iter().enumerate() {
                    sides[i] = match want {
                        Wanted::Database(db, schema) => {
                            let session = ProfileConnections::session_in(&conns, cx, db, &tag)
                                .await
                                .map_err(|e| crate::grid::error_text(&e))?;
                            this.update(cx, |t, cx| {
                                let name = t.conns.read(cx).database_label(db);
                                t.reading = Some((format!("{name}.{schema}"), session));
                                cx.notify();
                            })
                            .ok();
                            let (session, read) =
                                ProfileConnections::read_table_schema(&conns, cx, db, schema, &tag)
                                    .await
                                    .map_err(|e| crate::grid::error_text(&e))?;
                            let info = session.info();
                            let model = one_schema(db, read);
                            Some(
                                if info.capabilities.contains(Capabilities::RUNS_STATEMENTS) {
                                    Loaded {
                                        model,
                                        engine: info.engine,
                                        capabilities: info.capabilities,
                                        label: format!("{profile}: {db}.{schema}"),
                                        database: Some(db.clone()),
                                        unread: Vec::new(),
                                    }
                                } else {
                                    // A script for a DDL folder is for a database of its dialect.
                                    let reports = conns
                                        .read_with(cx, |c, _| {
                                            c.ddl.as_ref().map(|ddl| ddl.reports.clone())
                                        })
                                        .ok()
                                        .flatten()
                                        .unwrap_or_default();
                                    Loaded {
                                        model,
                                        engine: info.engine,
                                        capabilities: info.engine.capabilities(),
                                        label: t!("compare-source-label", name = profile.clone()),
                                        database: None,
                                        unread: unread(&reports),
                                    }
                                },
                            )
                        }
                        Wanted::Snapshot(id, label) => {
                            let info = snapshots.iter().find(|s| s.id == *id);
                            let schema = store
                                .load(*id)
                                .map_err(|e| format!("Cannot load the snapshot: {e}"))?
                                .ok_or("That snapshot cannot be read.")?;
                            let database = info.map_or_else(String::new, |s| s.database.clone());
                            let engine = info
                                .and_then(|s| s.engine)
                                .ok_or("The snapshot's engine is not known.")?;
                            Some(Loaded {
                                model: one_schema(&database, schema),
                                engine,
                                capabilities: engine.capabilities(),
                                label: format!("snapshot {label}"),
                                database: None,
                                unread: Vec::new(),
                            })
                        }
                        Wanted::Folder(_) | Wanted::Source(_) => None,
                    };
                }
                // Files last: only what the other side holds of them is compared. Loose ones after
                // saved ones: they are read in the other side's dialect.
                for loose in [false, true] {
                    for i in 0..sides.len() {
                        let other = sides[1 - i].as_ref();
                        let from = match &wanted[i] {
                            Wanted::Source(folder) if !loose => {
                                if let Some(other) = other {
                                    let mut engines = [other.engine; 2];
                                    engines[i] = folder.profile.engine;
                                    comparable(engines[0], engines[1])
                                        .map_err(|e| e.to_string())?;
                                }
                                Files::Saved(folder.clone())
                            }
                            Wanted::Folder(folder) if loose => {
                                Files::Loose(folder.clone(), other.map_or(engine, |o| o.engine))
                            }
                            _ => continue,
                        };
                        let files = FileSide {
                            from,
                            database: other.map(|o| o.model.name.clone()),
                            schema: other
                                .and_then(|o| o.model.schemas.first().map(|s| s.name.clone())),
                        };
                        let stopped = stopped.clone();
                        sides[i] = Some(
                            cx.background_spawn(async move { files.load(&stopped) })
                                .await?,
                        );
                    }
                }
                let [Some(left), Some(right)] = sides else {
                    return Err("A side was not loaded.".to_owned());
                };
                let names = |l: &Loaded| l.model.schemas.first().map(|s| s.name.clone());
                let files = |w: &Wanted| matches!(w, Wanted::Folder(_) | Wanted::Source(_));
                if names(&left) != names(&right) && !wanted.iter().all(files) {
                    return Err(format!(
                        "Schemas are compared by name, and these are {} and {}.",
                        names(&left).unwrap_or_default(),
                        names(&right).unwrap_or_default()
                    ));
                }
                let mut sides = [left, right];
                // The direction can be changed while this runs; the script is for the one shown.
                loop {
                    let direction = |cx: &gpui_kit::AsyncApp| {
                        this.read_with(cx, |t, _| t.forward)
                            .map_err(|e| e.to_string())
                    };
                    let forward = direction(cx)?;
                    let compared = cx
                        .background_spawn(
                            async move { compare_sides(sides, forward, owners, grants) },
                        )
                        .await?;
                    if direction(cx)? == forward {
                        return Ok(compared);
                    }
                    sides = compared.sides;
                }
            }
            .await;
            this.update(cx, |t, cx| {
                t.busy = None;
                t.reading = None;
                match done {
                    Ok(compared) => {
                        t.compared = Some(compared);
                        t.script_stale = true;
                        t.select(0, cx);
                    }
                    Err(e) => t.message = Some(Err(e)),
                }
                cx.notify();
            })
            .ok();
        });
        self.busy = Some((stop, task));
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        // Dropping the task stops waiting; the server is told to stop the read too.
        self.busy = None;
        if let Some((_, session)) = self.reading.take() {
            let runtime = cx.global::<AppState>().runtime.clone();
            cx.background_spawn(async move {
                let _ = session
                    .cancel_until_idle(&runtime, std::time::Duration::from_secs(15))
                    .await;
            })
            .detach();
        }
        cx.notify();
    }

    /// Show the DDL of the object change `i` is about, side by side.
    fn select(&mut self, i: usize, cx: &mut Context<Self>) {
        let (owners, grants) = (self.owners, self.grants);
        let Some(compared) = &self.compared else {
            return;
        };
        let Some(change) = compared.migration.changes().get(i) else {
            return;
        };
        self.selected = Some(i);
        let [left, right] = &compared.sides;
        let texts = [left, right].map(|side| ddl_of(side, &change.object, owners, grants));
        let titles = [left, right].map(|side| SharedString::from(side.label.clone()));
        cx.spawn(async move |this, cx| {
            let diff = cx
                .background_spawn(async move { diff_text(&texts[0], &texts[1]) })
                .await;
            this.update(cx, |t, cx| {
                // Another change may have been picked meanwhile.
                if t.selected == Some(i) {
                    let [a, b] = titles;
                    t.diff = Some(cx.new(|cx| DiffView::text(a, b, diff, cx)));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn tick(&mut self, i: usize, on: bool, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.compared {
            c.migration.set(i, on);
            c.write_script();
            self.script_stale = true;
            cx.notify();
        }
    }

    fn set_direction(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.forward == forward {
            return;
        }
        self.forward = forward;
        let Some(c) = self.compared.take() else {
            cx.notify();
            return;
        };
        let (owners, grants) = (self.owners, self.grants);
        match compare_sides(c.sides, forward, owners, grants) {
            Ok(compared) => {
                self.compared = Some(compared);
                self.script_stale = true;
                self.select(0, cx);
            }
            Err(e) => self.message = Some(Err(e)),
        }
        cx.notify();
    }

    fn script_text(&self) -> Option<&str> {
        self.compared.as_ref()?.script.as_deref().ok()
    }

    pub(crate) fn save_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(text) = self.script_text().map(str::to_owned) else {
            return;
        };
        // The script of the time before stays in the file's local history.
        crate::history_view::snapshot_before(
            std::slice::from_ref(&path),
            saveslot_store::SnapshotReason::Migration,
            &crate::i18n::t!("history-before-migration"),
            cx,
        );
        cx.spawn(async move |this, cx| {
            let target = path.clone();
            let written = cx
                .background_spawn(async move {
                    saveslot_store::atomic_write(&target, text.as_bytes(), false)
                })
                .await;
            this.update(cx, |t, cx| {
                t.message = Some(match written {
                    Ok(()) => Ok(format!("Saved {}.", path.display())),
                    Err(e) => Err(format!("Cannot write {}: {e}", path.display())),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx =
            cx.prompt_for_new_path(&saveslot_store::default_export_dir(), Some("migration.sql"));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                this.update(cx, |t, cx| t.save_to(path, cx)).ok();
            }
        })
        .detach();
    }

    fn choose_folder(&mut self, side: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut paths))) = rx.await
                && let Some(path) = paths.pop()
            {
                this.update(cx, |t, cx| {
                    t.inputs[side].folder = Some(path);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// One side: what it is, and which one of those.
    fn side_card(&self, side: usize, cx: &mut Context<Self>) -> Div {
        let input = &self.inputs[side];
        let kinds = [
            (Kind::Database, t!("compare-kind-database")),
            (Kind::Snapshot, t!("compare-kind-snapshot")),
            (Kind::Folder, t!("compare-kind-files")),
            (Kind::Source, t!("compare-source")),
        ];
        let kinds = kinds.map(|(kind, label)| {
            let id = SharedString::from(format!("side-{side}-{kind:?}"));
            let button = ui::segment(id, label, input.kind == kind, cx)
                .xsmall()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.inputs[side].kind = kind;
                    if kind == Kind::Source {
                        // One may have been added since the tab was opened.
                        this.list_sources(window, cx);
                    }
                    cx.notify();
                }));
            div()
                .debug_selector(move || format!("side-{side}-{kind:?}"))
                .child(button)
        });
        let name = match side {
            0 => t!("compare-left"),
            _ => t!("compare-right"),
        };
        let row = h_flex().w_full().gap(ui::space::SM);
        let wide = || div().flex_1().min_w_0();
        let which = match input.kind {
            Kind::Database => row.child(wide().child(Select::new(&input.schema).small())),
            Kind::Snapshot => row
                .child(wide().child(Select::new(&input.snapshot).small()))
                .child(
                    Button::new(("delete-snapshot", side))
                        .small()
                        .label(t!("compare-delete-snapshot"))
                        .with_variant(ui::destructive(cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.delete_snapshot(side, window, cx);
                        })),
                ),
            Kind::Folder => row
                .child(
                    Button::new(("folder", side))
                        .small()
                        .outline()
                        .icon(IconName::FolderOpen)
                        .label(t!("compare-choose-folder"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.choose_folder(side, window, cx);
                        })),
                )
                .child(match &input.folder {
                    Some(f) => {
                        wide().child(Label::new(f.display().to_string()).id(("side-folder", side)))
                    }
                    None => wide().child(ui::caption(t!("compare-no-folder"), cx)),
                }),
            Kind::Source if self.sources.is_empty() => row.child(
                wide()
                    .debug_selector(|| "no-sources".into())
                    .text_size(ui::text::SM)
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("compare-no-sources")),
            ),
            Kind::Source => row.child(wide().child(Select::new(&input.source).small())),
        };
        ui::panel(cx)
            .flex_1()
            .min_w(px(MIN_SIDE_WIDTH))
            .p(ui::space::MD)
            .gap(ui::space::SM)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(ui::space::SM)
                    .child(ui::named_label(name).font_semibold())
                    .child(ui::spacer())
                    .child(ui::segments(kinds, cx)),
            )
            .child(which)
    }

    /// What is compared, and how the script goes.
    fn setup(&self, cx: &mut Context<Self>) -> Div {
        let forward = self.forward;
        let arrow = match forward {
            true => IconName::ArrowRight,
            false => IconName::ArrowLeft,
        };
        let directions = [
            (t!("compare-left-to-right"), true),
            (t!("compare-right-to-left"), false),
        ]
        .map(|(label, to)| {
            ui::segment(
                ("compare-direction", usize::from(to)),
                label,
                forward == to,
                cx,
            )
            .xsmall()
            .on_click(cx.listener(move |this, _, _, cx| this.set_direction(to, cx)))
        });
        let busy = self.busy.is_some().then(|| {
            let what = match &self.reading {
                Some((name, _)) => t!("compare-reading-schema", name = name.clone()),
                None => t!("compare-reading"),
            };
            h_flex()
                .gap(ui::space::SM)
                .child(ui::loading_inline(what, cx))
                .child(
                    Button::new("compare-cancel")
                        .small()
                        .label(t!("connections-cancel"))
                        .with_variant(ui::destructive(cx))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                )
        });
        let sides = h_flex()
            .items_stretch()
            .gap(ui::space::SM)
            .child(self.side_card(0, cx))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .child(Icon::new(arrow).text_color(cx.theme().primary)),
            )
            .child(self.side_card(1, cx));
        let options = h_flex()
            .flex_wrap()
            .gap(ui::space::MD)
            .child(
                h_flex()
                    .gap(ui::space::SM)
                    .child(ui::caption(t!("compare-script-makes"), cx))
                    .child(ui::segments(directions, cx)),
            )
            .child(ui::separator(cx))
            .child(ui::caption(t!("compare-also"), cx))
            .child(self.toggle(
                "cmp-owners",
                t!("compare-owners"),
                self.owners,
                |t, v| t.owners = v,
                cx,
            ))
            .child(self.toggle(
                "cmp-grants",
                t!("compare-grants"),
                self.grants,
                |t, v| t.grants = v,
                cx,
            ))
            .child(ui::spacer())
            .children(busy)
            .child(
                Button::new("compare")
                    .small()
                    .primary()
                    .label(t!("compare-run"))
                    .disabled(self.busy.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.compare(cx))),
            );
        v_flex()
            .flex_shrink_0()
            .p(ui::space::MD)
            .gap(ui::space::MD)
            .border_b(ui::border_width(cx))
            .border_color(cx.theme().border)
            .child(sides)
            .child(options)
    }

    /// Which of the entries are listed.
    fn is_listed(&self, entry: &Entry, changes: &[Change]) -> bool {
        let mut parts = entry.changes.iter().filter_map(|&i| changes.get(i));
        let kind = parts.clone().next().and_then(|c| kind_of(&c.object));
        (self.kind.is_none() || self.kind == kind)
            && (!self.destructive_only || parts.any(|c| c.destructive.is_some()))
    }

    /// The names over the list and what of it is shown.
    fn list_head(&self, compared: &Compared, count: usize, cx: &mut Context<Self>) -> Div {
        let changes = compared.migration.changes();
        let mut kinds: Vec<ObjectKind> =
            changes.iter().filter_map(|c| kind_of(&c.object)).collect();
        kinds.sort_unstable();
        kinds.dedup();
        let kinds = (kinds.len() > 1).then(|| {
            let choices = std::iter::once(None).chain(kinds.into_iter().map(Some));
            let choices: Vec<Button> = choices
                .map(|kind| {
                    let label = kind.map_or_else(|| t!("compare-all-kinds"), |k| k.label().into());
                    let id = SharedString::from(format!("kind-{label}"));
                    ui::segment(id, label, self.kind == kind, cx)
                        .xsmall()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.kind = kind;
                            cx.notify();
                        }))
                })
                .collect();
            h_flex().flex_wrap().gap(ui::space::XS).children(choices)
        });
        v_flex()
            .flex_shrink_0()
            .p(ui::space::MD)
            .gap(ui::space::SM)
            .border_b_1()
            .border_color(cx.theme().border)
            .child(ui::named_label(t!("compare-count", count = count)).font_semibold())
            .children(kinds)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(ui::space::MD)
                    .child(self.toggle(
                        "cmp-destructive",
                        t!("compare-destructive-only"),
                        self.destructive_only,
                        |t, v| t.destructive_only = v,
                        cx,
                    ))
                    .child(self.toggle(
                        "cmp-equal",
                        t!("compare-show-equal"),
                        self.show_equal,
                        |t, v| t.show_equal = v,
                        cx,
                    )),
            )
    }

    fn entry_row(
        &self,
        compared: &Compared,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let &first = entry.changes.first()?;
        let parts = || {
            let changes = compared.migration.changes();
            entry.changes.iter().filter_map(|&i| changes.get(i))
        };
        let object = &parts().next()?.object;
        let (icon, name, kind) = match object {
            Subject::Schema(name) => (IconName::Folder, name.clone(), "schema"),
            Subject::Object(k) => (
                crate::sidebar::object_icon(k.kind),
                match k.qualifier.is_empty() {
                    true => k.name.clone(),
                    false => format!("{} ({})", k.name, k.qualifier),
                },
                k.kind.label(),
            ),
        };
        let said = parts().map(describe_change).collect::<Vec<_>>().join(", ");
        let theme = cx.theme();
        let (danger, muted, hover) = (theme.danger, theme.muted_foreground, theme.list_hover);
        let line = crate::theme::edge(theme.border, 0.6, cx);
        let is_shown = self.selected.is_some_and(|i| entry.changes.contains(&i));
        let small = |text: String| ui::named_label(text).text_size(ui::text::SM);
        let what = (!entry.what.is_empty()).then(|| small(entry.what.clone()).text_color(muted));
        let risks = parts().filter_map(|c| c.destructive.as_ref());
        let risks =
            risks.map(|why| small(t!("compare-destructive", why = why.clone())).text_color(danger));
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                h_flex()
                    .gap(ui::space::SM)
                    .child(div().min_w_0().truncate().child(name))
                    .child(ui::caption(kind, cx)),
            )
            .children(what)
            .children(risks);
        Some(
            h_flex()
                .id(("change", first))
                .items_start()
                .px(ui::space::MD)
                .py(ui::space::SM)
                .gap(ui::space::SM)
                .border_b_1()
                .border_color(line)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .when(is_shown, |el| el.bg(cx.theme().list_active))
                .child(
                    Checkbox::new(("change-tick", first))
                        .mt(px(3.))
                        .accessibility_label(said)
                        .checked(compared.migration.is_ticked(first))
                        .on_click(cx.listener(move |this, on: &bool, _, cx| {
                            cx.stop_propagation();
                            this.tick(first, *on, cx);
                        })),
                )
                .child(
                    Icon::new(icon)
                        .size_4()
                        .mt(px(3.))
                        .flex_shrink_0()
                        .text_color(muted),
                )
                .child(words)
                .on_click(cx.listener(move |this, _, _, cx| this.select(first, cx))),
        )
    }

    fn change_list(&self, compared: &Compared, cx: &mut Context<Self>) -> Div {
        let all = compared.migration.entries();
        let changes = compared.migration.changes();
        let group_head = |title: String, note: Option<String>, count: usize, cx: &App| {
            ui::panel_head(cx)
                .child(ui::named_label(title).font_semibold())
                .children(ui::count(count, cx))
                .child(ui::spacer())
                .children(note)
        };
        // Which side holds what a drop removes.
        let (dropped, created) = if compared.forward {
            (t!("compare-only-left"), t!("compare-only-right"))
        } else {
            (t!("compare-only-right"), t!("compare-only-left"))
        };
        let groups = [
            (Presence::Dropped, dropped, t!("compare-will-drop")),
            (Presence::Created, created, t!("compare-will-create")),
            (
                Presence::Different,
                t!("compare-different"),
                t!("compare-will-change"),
            ),
        ];
        let mut list = v_flex()
            .id("compare-changes")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        for (presence, title, note) in groups {
            let of_group = all.iter().filter(|e| e.presence == presence);
            let rows: Vec<Stateful<Div>> = of_group
                .filter(|e| self.is_listed(e, changes))
                .filter_map(|e| self.entry_row(compared, e, cx))
                .collect();
            if !rows.is_empty() {
                list = list
                    .child(group_head(title, Some(note), rows.len(), cx))
                    .children(rows);
            }
        }
        if !compared.renames.is_empty() {
            let renames = compared.renames.iter().map(|r| ui::caption(r.clone(), cx));
            list = list.child(
                v_flex()
                    .p(ui::space::MD)
                    .gap(ui::space::XS)
                    .children(renames),
            );
        }
        if self.show_equal {
            let equal = compared
                .equal
                .iter()
                .map(|name| ui::caption(name.clone(), cx));
            list = list
                .child(group_head(
                    t!("compare-equal"),
                    None,
                    compared.equal.len(),
                    cx,
                ))
                .child(
                    v_flex()
                        .px(ui::space::MD)
                        .py(ui::space::SM)
                        .gap(ui::space::XS)
                        .children(equal),
                );
        }
        v_flex()
            .w(px(LIST_WIDTH))
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(cx.theme().border)
            .child(self.list_head(compared, all.len(), cx))
            .child(list)
    }

    /// The script of what is ticked, and what can be done with it.
    fn script(
        &self,
        compared: &Compared,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Div {
        let failed = compared.script.is_err();
        let database = compared.ends().0.database.clone();
        let entries = compared.migration.entries();
        let is_ticked = |e: &&Entry| e.changes.iter().any(|&i| compared.migration.is_ticked(i));
        let ticked = entries.iter().filter(is_ticked).count();
        let bar = ui::toolbar(cx)
            .px(ui::space::MD)
            .gap(ui::space::SM)
            .child(ui::named_label(t!("compare-script")).font_semibold())
            .child(ui::caption(
                t!(
                    "compare-script-count",
                    ticked = ticked,
                    count = entries.len()
                ),
                cx,
            ))
            .child(ui::spacer())
            .child(
                div().debug_selector(|| "migration-copy".into()).child(
                    Button::new("migration-copy")
                        .small()
                        .outline()
                        .icon(IconName::Copy)
                        .label(t!("compare-copy"))
                        .disabled(failed)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(text) = this.script_text() {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
                            }
                        })),
                ),
            )
            // A snapshot or a folder has no database to run it on.
            .children(database.map(|database| {
                div().debug_selector(|| "migration-console".into()).child(
                    Button::new("migration-console")
                        .small()
                        .outline()
                        .icon(IconName::SquareTerminal)
                        .label(t!("compare-open-console"))
                        .disabled(failed)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(sql) = this.script_text() {
                                let (database, sql) = (database.clone(), sql.to_owned());
                                cx.emit(SchemaCompareEvent::OpenQuery { database, sql });
                            }
                        })),
                )
            }))
            .child(
                div().debug_selector(|| "migration-save".into()).child(
                    Button::new("migration-save")
                        .small()
                        .outline()
                        .icon(IconName::Download)
                        .label(t!("compare-save"))
                        .disabled(failed)
                        .on_click(cx.listener(|this, _, window, cx| this.choose_file(window, cx))),
                ),
            );
        v_flex()
            .h(relative(SCRIPT_PART))
            .flex_shrink_0()
            .border_t(ui::border_width(cx))
            .border_color(cx.theme().border)
            .child(bar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(Editor::new(editor).h(relative(1.))),
            )
    }

    fn toggle(
        &self,
        id: &'static str,
        label: String,
        on: bool,
        set: fn(&mut Self, bool),
        cx: &mut Context<Self>,
    ) -> Checkbox {
        Checkbox::new(id)
            .label(label)
            .checked(on)
            .on_click(cx.listener(move |this, v: &bool, _, cx| {
                set(this, *v);
                cx.notify();
            }))
    }
}

/// The differences and the script of the changes ticked at the start.
fn compare_sides(
    sides: [Loaded; 2],
    forward: bool,
    owners: bool,
    grants: bool,
) -> Result<Compared, String> {
    let [left, right] = &sides;
    let (from, to) = if forward {
        (left, right)
    } else {
        (right, left)
    };
    let options = DiffOptions {
        ignore_owners: !owners,
        ignore_grants: !grants,
        ..DiffOptions::default()
    };
    let changes = diff(from.side(), to.side(), &options).map_err(|e| e.to_string())?;
    let suggestions = renames(&changes, from.side(), to.side())
        .into_iter()
        .map(|r| {
            let what = if r.column {
                format!("column of {}", r.table.name)
            } else {
                "table".to_owned()
            };
            format!("{} may be {} renamed ({what}); not applied.", r.to, r.from)
        })
        .collect();
    let migration = Migration::new(changes);
    let equal = equal_objects(&from.model, &to.model, &migration);
    let unread = match (&left.unread[..], &right.unread[..]) {
        (one, []) | ([], one) => one.to_vec(),
        // Both can have a file of the same name.
        (left, right) => {
            let of = |side, lines: &[String]| -> Vec<String> {
                let line =
                    |what: &String| t!("compare-unread-of", side = side, what = what.clone());
                lines.iter().map(line).collect()
            };
            [of("left", left), of("right", right)].concat()
        }
    };
    let mut compared = Compared {
        sides,
        forward,
        migration,
        renames: suggestions,
        equal,
        unread,
        script: Ok(String::new()),
        time: chrono::Local::now()
            .format("%Y-%m-%d %H:%M %:z")
            .to_string(),
    };
    compared.write_script();
    Ok(compared)
}

impl Render for SchemaCompareTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self
            .script_editor
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language("sql")
                        .line_number(true)
                })
            })
            .clone();
        if std::mem::take(&mut self.script_stale)
            && let Some(c) = &self.compared
        {
            let text = match &c.script {
                Ok(s) => s.clone(),
                Err(e) => format!("-- {e}"),
            };
            editor.update(cx, |e, cx| e.set_value(text, window, cx));
        }
        let message = self.message.clone().map(|m| {
            let (severity, text) = match m {
                Ok(text) => (Severity::Success, text),
                Err(text) => (Severity::Error, text),
            };
            ui::message(severity, text, None, cx)
        });
        let compared = self.compared.take();
        let unread = compared.as_ref().map_or(&[][..], |c| &c.unread);
        let unread = (!unread.is_empty()).then(|| {
            let title = t!("compare-unread", count = unread.len());
            let lines = unread.join("\n");
            div()
                .id("compare-reports")
                .debug_selector(|| "compare-reports".into())
                .max_h(px(110.))
                .overflow_y_scroll()
                .child(ui::message(Severity::Warning, title, Some(lines), cx))
        });
        let messages = (message.is_some() || unread.is_some()).then(|| {
            v_flex()
                .flex_shrink_0()
                .px(ui::space::MD)
                .pt(ui::space::MD)
                .pb(ui::space::MD)
                .gap(ui::space::SM)
                .border_b_1()
                .border_color(cx.theme().border)
                .children(message)
                .children(unread)
        });
        let root = v_flex()
            .size_full()
            .child(self.setup(cx))
            .children(messages);
        let Some(compared) = compared else {
            // While it reads, the line above says so.
            let start = (self.busy.is_none() && self.message.is_none()).then(|| {
                let (title, body) = (t!("compare-start"), t!("compare-start-hint"));
                ui::empty_state(title, body, Vec::new(), cx)
            });
            return root.children(start).into_any_element();
        };
        let is_equal = compared.migration.changes().is_empty();
        let shown = v_flex().flex_1().min_w_0().h_full();
        let shown = match is_equal {
            true => shown.child(ui::empty_state(
                t!("compare-no-differences"),
                t!("compare-no-differences-hint"),
                Vec::new(),
                cx,
            )),
            false => shown
                .child(div().flex_1().min_h_0().children(self.diff.clone()))
                .child(self.script(&compared, &editor, cx)),
        };
        let changes = self.change_list(&compared, cx);
        self.compared = Some(compared);
        root.child(
            h_flex()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(changes)
                .child(shown),
        )
        .into_any_element()
    }
}

fn kind_of(object: &Subject) -> Option<ObjectKind> {
    match object {
        Subject::Object(k) => Some(k.kind),
        Subject::Schema(_) => None,
    }
}

#[cfg(test)]
mod testing {
    use super::*;

    impl SchemaCompareTab {
        pub fn set_folder_for_test(&mut self, side: usize, folder: &Path, cx: &mut Context<Self>) {
            self.inputs[side].kind = Kind::Folder;
            self.inputs[side].folder = Some(folder.to_owned());
            cx.notify();
        }

        pub fn set_snapshot_for_test(
            &mut self,
            side: usize,
            row: usize,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            self.inputs[side].kind = Kind::Snapshot;
            self.inputs[side].snapshot.update(cx, |s, cx| {
                s.set_selected_index(Some(IndexPath::new(row)), window, cx);
            });
        }

        pub fn set_database_for_test(&mut self, side: usize, cx: &mut Context<Self>) {
            self.inputs[side].kind = Kind::Database;
            cx.notify();
        }

        pub fn compare_for_test(&mut self, cx: &mut Context<Self>) {
            self.compare(cx);
        }

        /// `None` while reading; else the changes with their ticks, or why there are none.
        pub fn result_for_test(&self) -> Option<Result<Vec<(String, bool)>, String>> {
            if self.busy.is_some() {
                return None;
            }
            if let Some(Err(e)) = &self.message {
                return Some(Err(e.clone()));
            }
            let m = &self.compared.as_ref()?.migration;
            Some(Ok(m
                .changes()
                .iter()
                .enumerate()
                .map(|(i, c)| (describe_change(c), m.is_ticked(i)))
                .collect()))
        }

        /// What of the folders is not in the comparison.
        pub fn reports_for_test(&self) -> Vec<String> {
            self.compared
                .as_ref()
                .map_or_else(Vec::new, |c| c.unread.clone())
        }

        /// The DDL sources offered.
        pub fn sources_for_test(&self) -> Vec<String> {
            self.sources.iter().map(SavedFolder::label).collect()
        }

        /// Chooses `profile`, which must be among the DDL sources offered.
        pub fn set_source_for_test(
            &mut self,
            side: usize,
            profile: &ConnectionProfile,
            cx: &mut Context<Self>,
        ) {
            let row = self
                .sources
                .iter()
                .position(|s| s.profile.id == profile.id)
                .expect("a DDL source of the list");
            self.inputs[side].kind = Kind::Source;
            let select = self.inputs[side].source.clone();
            cx.windows()[0]
                .update(cx, |_, window, cx| {
                    select.update(cx, |s, cx| {
                        s.set_selected_index(Some(IndexPath::new(row)), window, cx);
                    });
                })
                .expect("a window");
        }

        /// Set when the comparison that is running is told to stop.
        pub fn stopped_for_test(&self) -> Option<std::sync::Arc<AtomicBool>> {
            self.busy.as_ref().map(|(stop, _)| stop.0.clone())
        }

        pub fn tick_all_for_test(&mut self, cx: &mut Context<Self>) {
            let count = self
                .compared
                .as_ref()
                .map_or(0, |c| c.migration.changes().len());
            for i in 0..count {
                self.tick(i, true, cx);
            }
        }

        pub fn script_for_test(&self) -> Option<String> {
            self.script_text().map(str::to_owned)
        }

        pub fn has_diff_for_test(&self) -> bool {
            self.diff.is_some()
        }

        pub fn set_direction_for_test(&mut self, forward: bool, cx: &mut Context<Self>) {
            self.set_direction(forward, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_about_no_file_is_only_its_message() {
        let mut report = Report {
            kind: ReportKind::Unsupported,
            file: String::new(),
            line: 0,
            message: "a refers to b, which no file defines".to_owned(),
            statement: String::new(),
        };
        assert_eq!(report_text(&report), report.message);
        report.file = "c.sql".to_owned();
        report.message = "it is not UTF-8 text".to_owned();
        assert_eq!(report_text(&report), "c.sql: it is not UTF-8 text");
    }
}
