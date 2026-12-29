//! Dump and restore (Phase 13g, IO-7, ADR-051). On PostgreSQL this runs the client tools:
//! `pg_dump`, then `pg_restore` (with the archive's contents to choose from) or `psql -f` for a
//! SQL file. On SQLite it uses the online backup API, and restores by copying a backup's tables
//! in. The tool, its version check and every argument come from `saveslot_core::pg_tools`; the
//! driver (`saveslot_pg::tools`) runs it. Runs are background tasks with a live log.
//!
//! Restores write: a read-only connection refuses, a production one needs a confirmation, and so
//! does "clean" (which drops objects first) and every SQLite, MySQL and MariaDB restore.
//!
//! MySQL and MariaDB use their own programs ([`saveslot_core::mysql_tools`]); that part of the
//! dialog is in [`mysql`].

mod mysql;

use crate::i18n::t;
use saveslot_core::timing::ActionTag;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::label::Label;
use gpui_kit::component::theme::ActiveTheme as _;
use gpui_kit::component::{Selectable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, Global, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, px,
};
use saveslot_core::mysql::flavor_from_version;
use saveslot_core::pg_tools::{
    ArchiveKind, Chosen, Content, DumpFormat, DumpOptions, RestoreOptions, TocItem, Tool, Version,
    archive_kind, choose, dump_args, list_args, needs_script_filter, needs_script_restore,
    parse_toc, toc_list,
};
use saveslot_core::tasks::{TaskKind, TaskState};
use saveslot_core::{Capabilities, ConnectionProfile, EnvTag, MySqlFlavor, Secret};
use saveslot_pg::tools::{
    ToolCommand, ToolEvent, ToolKiller, find_tools, plain_restore_command, restore_command,
    run_tool,
};
use saveslot_pg::{BackupProgress, DriverRuntime, SessionHandle};
use saveslot_transfer::Control;
use saveslot_transfer::generate::{GenerateJob, generate, with_referenced_tables};
use saveslot_transfer::script::{ScriptControl, ScriptOptions, run_script};

use crate::notify::{Notice, Severity};
use crate::profile_connections::ProfileConnections;
use crate::state::AppState;
use crate::task_manager::{NewTask, TaskManager};

/// What the dialog works on.
#[derive(Clone)]
pub struct DumpRequest {
    pub profile: ConnectionProfile,
    pub password: Option<Secret>,
    pub caps: Capabilities,
    pub server: Option<Version>,
    /// Set when the MySQL or MariaDB client programs do the work.
    pub mysql: Option<MySqlFlavor>,
    /// The schema the dump was asked for (preselected), from the schema's menu.
    pub schema: Option<String>,
    pub restore: bool,
}

/// The request for database `db` of the connected profile.
pub fn request_for(
    conns: &Entity<ProfileConnections>,
    db: &str,
    schema: Option<String>,
    restore: bool,
    cx: &App,
) -> DumpRequest {
    let c = conns.read(cx);
    let (profile, password) = c.connection_params(db);
    let info = c.session.info();
    let caps = info.engine.capabilities();
    DumpRequest {
        profile,
        password,
        mysql: caps
            .contains(Capabilities::MYSQL_CLIENT_TOOLS)
            .then(|| flavor_from_version(&info.version_string)),
        caps,
        server: saveslot_core::pg_tools::parse_version(&info.server_version),
        schema,
        restore,
    }
}

enum Tools {
    Finding,
    Found(HashMap<Tool, Option<Chosen>>),
    /// The one MySQL or MariaDB program the dialog needs.
    MySql(Option<Chosen>),
}

enum Contents {
    None,
    Loading,
    Plain,
    Archive(Vec<TocItem>),
    Failed(String),
}

pub struct DumpDialog {
    req: DumpRequest,
    path: Entity<InputState>,
    database: Entity<InputState>,
    format: DumpFormat,
    schemas: Entity<InputState>,
    exclude_schemas: Entity<InputState>,
    tables: Entity<InputState>,
    exclude_tables: Entity<InputState>,
    content: Content,
    no_owner: bool,
    no_privileges: bool,
    jobs: Entity<InputState>,
    compress: Entity<InputState>,
    extra: Entity<InputState>,
    clean: bool,
    if_exists: bool,
    single_transaction: bool,
    routines: bool,
    triggers: bool,
    events: bool,
    tools: Tools,
    contents: Contents,
    selected: BTreeSet<u32>,
    old_tool_confirmed: bool,
    production_confirmed: bool,
    replace_confirmed: bool,
    error: Option<String>,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

fn input(
    window: &mut Window,
    cx: &mut Context<DumpDialog>,
    value: &str,
    hint: &str,
) -> Entity<InputState> {
    let (v, h) = (value.to_owned(), hint.to_owned());
    cx.new(|cx| InputState::new(window, cx).default_value(v).placeholder(h))
}

impl DumpDialog {
    pub fn new(req: DumpRequest, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let schemas = req.schema.clone().unwrap_or_default();
        let path = input(
            window,
            cx,
            "",
            if req.restore {
                "File to restore"
            } else {
                "File to write"
            },
        );
        // On MySQL a schema is a database: the one the dialog was asked from.
        let database = match (req.mysql, &req.schema) {
            (Some(_), Some(schema)) => schema.clone(),
            _ => req.profile.database.clone(),
        };
        let database = input(window, cx, &database, "Database");
        let mut subs = Vec::new();
        if req.restore {
            subs.push(cx.subscribe(&path, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    this.read_contents(cx);
                }
            }));
        }
        let mut d = Self {
            path,
            database,
            format: DumpFormat::Custom,
            schemas: input(
                window,
                cx,
                &schemas,
                "Schemas, comma-separated (all when empty)",
            ),
            exclude_schemas: input(window, cx, "", "Schemas to leave out"),
            tables: input(window, cx, "", "Tables (schema.table, patterns allowed)"),
            exclude_tables: input(window, cx, "", "Tables to leave out"),
            content: Content::All,
            no_owner: true,
            no_privileges: false,
            jobs: input(window, cx, "", "1"),
            compress: input(window, cx, "", "default"),
            extra: input(window, cx, "", "Extra arguments"),
            clean: false,
            if_exists: false,
            single_transaction: true,
            routines: true,
            triggers: true,
            events: true,
            tools: Tools::Finding,
            contents: Contents::None,
            selected: BTreeSet::new(),
            old_tool_confirmed: false,
            production_confirmed: false,
            replace_confirmed: false,
            error: None,
            _subs: subs,
            _tasks: Vec::new(),
            req,
        };
        d.find_tools(cx);
        d
    }

    fn uses_tools(&self) -> bool {
        self.req.caps.contains(Capabilities::PG_CLIENT_TOOLS)
    }

    fn find_tools(&mut self, cx: &mut Context<Self>) {
        if let Some(flavor) = self.req.mysql {
            self.find_my_tool(flavor, cx);
            return;
        }
        if !self.uses_tools() {
            self.tools = Tools::Found(HashMap::new());
            return;
        }
        let state = cx.global::<AppState>();
        let runtime = state.runtime.clone();
        let dir = state.settings.user.advanced.pg_tools_dir.clone();
        let configured = (!dir.is_empty()).then(|| PathBuf::from(dir));
        let server = self.req.server;
        let wanted: &[Tool] = if self.req.restore {
            &[Tool::PgRestore, Tool::Psql]
        } else {
            &[Tool::PgDump]
        };
        let wanted = wanted.to_vec();
        self._tasks.push(cx.spawn(async move |this, cx| {
            let mut out = HashMap::new();
            for t in wanted {
                let found = find_tools(&runtime, t, configured.clone()).await;
                out.insert(t, choose(t, &found, server));
            }
            this.update(cx, |d, cx| {
                d.tools = Tools::Found(out);
                d.read_contents(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    fn tool(&self, t: Tool) -> Option<&Chosen> {
        match &self.tools {
            Tools::Found(m) => m.get(&t)?.as_ref(),
            Tools::Finding | Tools::MySql(_) => None,
        }
    }

    fn file(&self, cx: &App) -> PathBuf {
        PathBuf::from(self.path.read(cx).value().trim())
    }

    pub fn set_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = path.to_string_lossy().into_owned();
        self.path.update(cx, |s, cx| s.set_value(text, window, cx));
        self.read_contents(cx);
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
        if self.req.restore {
            // A directory-format dump is a folder; any other is a file.
            let rx = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                files: true,
                directories: true,
                multiple: false,
                prompt: None,
            });
            self._tasks.push(cx.spawn_in(window, async move |this, cx| {
                if let Ok(Ok(Some(mut p))) = rx.await
                    && let Some(p) = p.pop()
                {
                    this.update_in(cx, |d, window, cx| d.set_path(&p, window, cx))
                        .ok();
                }
            }));
        } else {
            let name = self.default_name();
            let rx = cx.prompt_for_new_path(&dir, Some(&name));
            self._tasks.push(cx.spawn_in(window, async move |this, cx| {
                if let Ok(Ok(Some(p))) = rx.await {
                    this.update_in(cx, |d, window, cx| d.set_path(&p, window, cx))
                        .ok();
                }
            }));
        }
    }

    fn default_name(&self) -> String {
        let base = &self.req.profile.database;
        if self.req.mysql.is_some() {
            return format!("{base}.sql");
        }
        if !self.uses_tools() {
            return format!("{}-backup.sqlite", self.req.profile.name);
        }
        match self.format.extension() {
            "" => base.clone(),
            ext => format!("{base}.{ext}"),
        }
    }

    /// For a restore: what the chosen file is, and an archive's table of contents.
    fn read_contents(&mut self, cx: &mut Context<Self>) {
        if !self.req.restore || !self.uses_tools() {
            return;
        }
        let path = self.file(cx);
        if path.as_os_str().is_empty() {
            self.contents = Contents::None;
            return;
        }
        let Some(pg_restore) = self.tool(Tool::PgRestore).map(|c| c.found.path.clone()) else {
            return;
        };
        self.contents = Contents::Loading;
        let runtime = cx.global::<AppState>().runtime.clone();
        self._tasks.push(cx.spawn(async move |this, cx| {
            let p = path.clone();
            let kind = cx.background_spawn(async move { kind_of(&p) }).await;
            let contents = match kind {
                Err(e) => Contents::Failed(e),
                Ok(ArchiveKind::Plain) => Contents::Plain,
                Ok(ArchiveKind::Archive) => {
                    let exit = run_tool(
                        &runtime,
                        ToolCommand {
                            program: pg_restore,
                            args: list_args(&path),
                            connection: None,
                            capture_stdout: true,
                            script: None,
                        },
                    )
                    .await
                    .wait()
                    .await;
                    if exit.success() {
                        Contents::Archive(parse_toc(&exit.stdout))
                    } else {
                        Contents::Failed(exit.error.unwrap_or_else(|| {
                            "pg_restore could not read the archive's contents".into()
                        }))
                    }
                }
            };
            this.update(cx, |d, cx| {
                // A newer file was chosen meanwhile: its own read decides.
                if d.file(cx) != path {
                    return;
                }
                if let Contents::Archive(items) = &contents {
                    d.selected = items.iter().map(|i| i.id).collect();
                }
                d.contents = contents;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn list(&self, e: &Entity<InputState>, cx: &App) -> Vec<String> {
        e.read(cx)
            .value()
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn number(&self, e: &Entity<InputState>, what: &str, cx: &App) -> Result<Option<u32>, String> {
        let text = e.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return Ok(None);
        }
        text.parse()
            .map(Some)
            .map_err(|_| format!("{what} must be a whole number"))
    }

    fn checked_tool(&self, t: Tool) -> Result<PathBuf, String> {
        if matches!(self.tools, Tools::Finding) {
            return Err("Still looking for the PostgreSQL client tools…".into());
        }
        let Some(c) = self.tool(t) else {
            return Err(format!(
                "{} was not found. Install the PostgreSQL client tools, or choose their folder in \
                 Settings (Advanced).",
                t.file_name(false)
            ));
        };
        if c.warning.is_some() && !self.old_tool_confirmed {
            return Err(
                "The tool is older than the server: confirm that you want to run it.".into(),
            );
        }
        Ok(c.found.path.clone())
    }

    /// Whether the server is too old for what the chosen `pg_restore` sends it, so its SQL goes
    /// through `psql`.
    fn restores_through_psql(&self) -> bool {
        self.tool(Tool::PgRestore)
            .is_some_and(|c| needs_script_restore(self.req.server, c.found.version))
    }

    /// The job the dialog describes, or why it cannot run yet.
    pub fn job(&self, cx: &App) -> Result<ToolJob, String> {
        let path = self.file(cx);
        if path.as_os_str().is_empty() {
            return Err("Choose a file first.".into());
        }
        let db = self.database.read(cx).value().trim().to_owned();
        let mut profile = self.req.profile.clone();
        if self.uses_tools() || self.req.mysql.is_some() {
            if db.is_empty() {
                return Err("Name the database.".into());
            }
            profile.database = db.clone();
        }
        let password = self.req.password.clone();
        if let Some(flavor) = self.req.mysql {
            return self.mysql_job(flavor, (profile, password), path, db, cx);
        }
        if !self.req.restore {
            if path.exists() {
                return Err(format!(
                    "{} already exists; choose a new name.",
                    path.display()
                ));
            }
            if !self.uses_tools() {
                return Ok(ToolJob {
                    kind: TaskKind::Dump,
                    title: format!("{} to {}", profile.name, file_name(&path)),
                    database: profile.database.clone(),
                    result: Some(path.clone()),
                    run: RunJob::SqliteBackup {
                        profile,
                        password,
                        path,
                    },
                });
            }
            let mut o = DumpOptions::new(path.clone(), self.format);
            o.schemas = self.list(&self.schemas, cx);
            o.exclude_schemas = self.list(&self.exclude_schemas, cx);
            o.tables = self.list(&self.tables, cx);
            o.exclude_tables = self.list(&self.exclude_tables, cx);
            o.content = self.content;
            o.no_owner = self.no_owner;
            o.no_privileges = self.no_privileges;
            o.jobs = self.number(&self.jobs, "Jobs", cx)?.filter(|j| *j > 1);
            o.compress = self.number(&self.compress, "Compression", cx)?;
            o.extra = self.extra.read(cx).value().to_string();
            let args = dump_args(&o, &db).map_err(|e| e.to_string())?;
            let program = self.checked_tool(Tool::PgDump)?;
            return Ok(ToolJob {
                kind: TaskKind::Dump,
                title: format!("{db} to {}", file_name(&path)),
                database: db,
                result: Some(path),
                run: RunJob::Tool {
                    command: ToolCommand {
                        program,
                        args,
                        connection: Some((profile, password)),
                        capture_stdout: false,
                        script: None,
                    },
                    list: None,
                },
            });
        }
        // Restores write to the database.
        if profile.read_only {
            return Err("This connection is read-only, so nothing can be restored into it.".into());
        }
        if !path.exists() {
            return Err(format!("{} does not exist.", path.display()));
        }
        if profile.color == EnvTag::Prod && !self.production_confirmed {
            return Err("This is a production connection: confirm the restore first.".into());
        }
        if !self.uses_tools() {
            if !self.replace_confirmed {
                return Err("Confirm that the backup's tables replace this database's.".into());
            }
            return Ok(ToolJob {
                kind: TaskKind::Restore,
                title: format!("{} into {}", file_name(&path), profile.name),
                database: profile.database.clone(),
                result: None,
                run: RunJob::SqliteRestore {
                    profile,
                    password,
                    path,
                },
            });
        }
        if self.clean && !self.replace_confirmed {
            return Err(
                "\"Clean\" drops the objects before restoring them: confirm it first.".into(),
            );
        }
        let title = format!("{} into {db}", file_name(&path));
        let connection = (profile, password);
        let (command, list) = match &self.contents {
            Contents::Loading => return Err("Still reading the file…".into()),
            Contents::None => {
                // Without pg_restore the file is never read: say which is missing.
                self.checked_tool(Tool::PgRestore)?;
                return Err("Press Enter in the file box, or choose the file with Browse….".into());
            }
            Contents::Failed(e) => return Err(e.clone()),
            Contents::Plain => {
                if self.clean {
                    return Err("\"Clean\" needs an archive; a SQL file runs as it is.".into());
                }
                let command = plain_restore_command(
                    self.checked_tool(Tool::Psql)?,
                    &path,
                    needs_script_filter(self.req.server),
                    self.single_transaction,
                    &db,
                    connection,
                );
                (command, None)
            }
            Contents::Archive(items) => {
                if self.selected.is_empty() {
                    return Err("Select at least one item to restore.".into());
                }
                let all = self.selected.len() == items.len();
                let list = (!all).then(|| {
                    let ids: Vec<u32> = self.selected.iter().copied().collect();
                    toc_list(items, &ids)
                });
                let mut o = RestoreOptions::new(path.clone());
                o.clean = self.clean;
                o.if_exists = self.clean && self.if_exists;
                o.single_transaction = self.single_transaction;
                o.jobs = self.number(&self.jobs, "Jobs", cx)?.filter(|j| *j > 1);
                o.content = self.content;
                o.no_owner = self.no_owner;
                o.no_privileges = self.no_privileges;
                o.extra = self.extra.read(cx).value().to_string();
                // The list file's path is filled in when the run starts.
                o.list_file = list.as_ref().map(|_| PathBuf::from(LIST_PLACEHOLDER));
                let pg_restore = self.checked_tool(Tool::PgRestore)?;
                let through_psql = self
                    .restores_through_psql()
                    .then(|| self.checked_tool(Tool::Psql))
                    .transpose()?;
                let command = restore_command(pg_restore, through_psql, &o, &db, connection)
                    .map_err(|e| e.to_string())?;
                (command, list)
            }
        };
        Ok(ToolJob {
            kind: TaskKind::Restore,
            title,
            database: db,
            result: None,
            run: RunJob::Tool { command, list },
        })
    }

    pub fn start(&mut self, cx: &mut Context<Self>) -> Result<u64, String> {
        let job = self.job(cx)?;
        Ok(ToolRuns::global(cx).update(cx, |r, cx| r.start(job, cx)))
    }
}

/// Stands for the `-L` file in the arguments until the run writes it.
const LIST_PLACEHOLDER: &str = "\u{0}saveslot-list";

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn kind_of(path: &Path) -> Result<ArchiveKind, String> {
    use std::io::Read;
    let file = if path.is_dir() {
        let toc = path.join("toc.dat");
        if !toc.is_file() {
            return Err(format!(
                "{} is a folder without a dump (no toc.dat)",
                path.display()
            ));
        }
        toc
    } else {
        path.to_path_buf()
    };
    let mut head = Vec::with_capacity(512);
    std::fs::File::open(&file)
        .and_then(|f| f.take(512).read_to_end(&mut head))
        .map_err(|e| format!("{} could not be read: {e}", file.display()))?;
    Ok(archive_kind(&head))
}

fn choice(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    cx: &mut Context<DumpDialog>,
    set: impl Fn(&mut DumpDialog) + 'static,
) -> Button {
    Button::new(id)
        .small()
        .ghost()
        .label(label)
        .selected(on)
        .on_click(cx.listener(move |this, _, _, cx| {
            set(this);
            cx.notify();
        }))
}

fn flag(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<String>,
    on: bool,
    cx: &mut Context<DumpDialog>,
    set: impl Fn(&mut DumpDialog, bool) + 'static,
) -> Checkbox {
    Checkbox::new(id)
        .label(label.into())
        .checked(on)
        .on_click(cx.listener(move |this, v: &bool, _, cx| {
            set(this, *v);
            cx.notify();
        }))
}

#[track_caller]
fn row(label: &'static str) -> gpui_kit::Div {
    h_flex()
        .gap_2()
        .items_start()
        .child(div().w(px(130.)).child(crate::ui::named_label(label)))
}

fn field(e: &Entity<InputState>, width: f32) -> gpui_kit::Div {
    div().w(px(width)).child(Input::new(e))
}

impl Render for DumpDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, danger, warning, border) = (
            cx.theme().muted_foreground,
            cx.theme().danger,
            cx.theme().warning,
            cx.theme().border,
        );
        let restore = self.req.restore;
        let tools = self.uses_tools();
        let what = if restore {
            format!(
                "Restore into {} ({})",
                self.req.profile.name, self.req.profile.database
            )
        } else {
            format!(
                "Back up {} ({})",
                self.req.profile.name, self.req.profile.database
            )
        };
        let mut body = v_flex().gap_2().w_full().child(Label::new(what));
        body = body.child(
            row("File").child(field(&self.path, 460.)).child(
                Button::new("dump-browse")
                    .small()
                    .label("Browse…")
                    .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
            ),
        );
        if let Some(flavor) = self.req.mysql {
            body = self.mysql_body(body, flavor, cx);
        }
        if tools {
            // Which tool runs, and its version check (criterion 4: warn before running).
            let through_psql = restore && self.restores_through_psql();
            let needed: &[Tool] = match (&self.contents, restore) {
                (_, false) => &[Tool::PgDump],
                (Contents::Plain, true) => &[Tool::Psql],
                _ if through_psql => &[Tool::PgRestore, Tool::Psql],
                _ => &[Tool::PgRestore],
            };
            for (n, t) in needed.iter().enumerate() {
                let line = match (&self.tools, self.tool(*t)) {
                    (Tools::Finding, _) => {
                        Label::new("Looking for the PostgreSQL client tools…").text_color(muted)
                    }
                    (_, None) => Label::new(format!(
                        "{} was not found. Install the PostgreSQL client tools, or choose their \
                         folder in Settings (Advanced).",
                        t.file_name(false)
                    ))
                    .text_color(danger),
                    (_, Some(c)) => Label::new(format!(
                        "{} {} at {}",
                        t.file_name(false),
                        c.found.version,
                        c.found.path.display()
                    ))
                    .text_color(muted),
                };
                body = body.child(row("Tool").id(("tool", n)).child(line));
                if let Some(w) = self.tool(*t).and_then(|c| c.warning.clone()) {
                    body = body.child(
                        v_flex()
                            .id(("tool-warning", n))
                            .gap_2()
                            .child(Label::new(w).text_color(warning))
                            .child(flag(
                                "old-tool-ok",
                                "Run it anyway",
                                self.old_tool_confirmed,
                                cx,
                                |d, v| d.old_tool_confirmed = v,
                            )),
                    );
                }
            }
            if through_psql && !matches!(self.contents, Contents::Plain) {
                body = body.child(
                    Label::new(
                        "This server is older than pg_restore, so psql runs the SQL it writes. \
                         Parallel jobs are not available.",
                    )
                    .text_color(muted),
                );
            }
            if restore {
                body = body.child(row("Into database").child(field(&self.database, 240.)));
            }
        }
        if tools && !restore {
            let formats = h_flex().gap_1().children(DumpFormat::ALL.iter().map(|f| {
                let f = *f;
                choice(
                    ("format", f as usize),
                    f.label(),
                    self.format == f,
                    cx,
                    move |d| d.format = f,
                )
            }));
            body = body
                .child(row("Format").child(formats))
                .child(row("Schemas").child(field(&self.schemas, 460.)))
                .child(row("Leave out schemas").child(field(&self.exclude_schemas, 460.)))
                .child(row("Tables").child(field(&self.tables, 460.)))
                .child(row("Leave out tables").child(field(&self.exclude_tables, 460.)));
        }
        if tools {
            let contents = h_flex().gap_1().children(
                [
                    (Content::All, "Everything"),
                    (Content::SchemaOnly, "Structure only"),
                    (Content::DataOnly, "Data only"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (c, label))| {
                    choice(("content", i), label, self.content == c, cx, move |d| {
                        d.content = c
                    })
                }),
            );
            body = body.child(row("Content").child(contents)).child(
                row("Options").child(
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .child(flag("no-owner", "No owner", self.no_owner, cx, |d, v| {
                            d.no_owner = v
                        }))
                        .child(flag(
                            "no-privileges",
                            "No privileges",
                            self.no_privileges,
                            cx,
                            |d, v| d.no_privileges = v,
                        ))
                        .child(Label::new("Jobs"))
                        .child(field(&self.jobs, 60.)),
                ),
            );
            if !restore {
                body = body.child(row("Compression").child(field(&self.compress, 80.)));
            } else {
                body = body.child(
                    row("").child(
                        h_flex()
                            .gap_3()
                            .child(flag(
                                "clean",
                                "Clean (drop objects first)",
                                self.clean,
                                cx,
                                |d, v| d.clean = v,
                            ))
                            .child(flag(
                                "if-exists",
                                "If exists",
                                self.if_exists,
                                cx,
                                |d, v| d.if_exists = v,
                            ))
                            .child(flag(
                                "single-tx",
                                "Single transaction",
                                self.single_transaction,
                                cx,
                                |d, v| d.single_transaction = v,
                            )),
                    ),
                );
            }
            body = body.child(row("Extra arguments").child(field(&self.extra, 460.)));
        }
        if restore && tools {
            match &self.contents {
                Contents::None => {}
                Contents::Loading => {
                    body = body.child(Label::new("Reading the file…").text_color(muted))
                }
                Contents::Failed(e) => body = body.child(Label::new(e.clone()).text_color(danger)),
                Contents::Plain => {
                    body = body.child(
                        Label::new("A SQL file: it runs with psql and stops at the first error.")
                            .text_color(muted),
                    )
                }
                Contents::Archive(items) => {
                    let mut list = v_flex()
                        .id("toc")
                        .max_h(px(220.))
                        .overflow_y_scroll()
                        .border_1()
                        .border_color(border)
                        .p_1();
                    for (i, item) in items.iter().enumerate() {
                        let id = item.id;
                        let label = format!(
                            "{} {}{}",
                            item.kind,
                            if item.schema == "-" {
                                String::new()
                            } else {
                                format!("{}.", item.schema)
                            },
                            item.name
                        );
                        list = list.child(flag(
                            ("toc", i),
                            label,
                            self.selected.contains(&id),
                            cx,
                            move |d, v| {
                                if v {
                                    d.selected.insert(id);
                                } else {
                                    d.selected.remove(&id);
                                }
                            },
                        ));
                    }
                    let all: BTreeSet<u32> = items.iter().map(|i| i.id).collect();
                    body = body.child(
                        row("Contents").child(
                            v_flex()
                                .gap_1()
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .child(
                                            Label::new(format!(
                                                "{} of {} selected",
                                                self.selected.len(),
                                                items.len()
                                            ))
                                            .text_color(muted),
                                        )
                                        .child(choice("toc-all", "All", false, cx, move |d| {
                                            d.selected = all.clone()
                                        }))
                                        .child(choice("toc-none", "None", false, cx, |d| {
                                            d.selected.clear()
                                        })),
                                )
                                .child(list),
                        ),
                    );
                }
            }
        }
        if restore {
            if self.req.profile.color == EnvTag::Prod {
                body = body.child(flag(
                    "prod-ok",
                    "This is a production connection: I want to restore into it",
                    self.production_confirmed,
                    cx,
                    |d, v| d.production_confirmed = v,
                ));
            }
            if self.req.mysql.is_some() {
                body = body.child(flag(
                    "replace-ok",
                    "Tables in the file replace the ones with the same name",
                    self.replace_confirmed,
                    cx,
                    |d, v| d.replace_confirmed = v,
                ));
            } else if !tools {
                body = body.child(flag(
                    "replace-ok",
                    "Replace the rows of every table the backup has (tables only here are kept)",
                    self.replace_confirmed,
                    cx,
                    |d, v| d.replace_confirmed = v,
                ));
            } else if self.clean {
                body = body.child(flag(
                    "replace-ok",
                    "Drop and recreate the restored objects",
                    self.replace_confirmed,
                    cx,
                    |d, v| d.replace_confirmed = v,
                ));
            }
        }
        if let Some(e) = &self.error {
            body = body.child(Label::new(e.clone()).text_color(danger));
        }
        let go = if restore { "Restore" } else { "Back up" };
        body.child(
            h_flex()
                .gap_2()
                .child(div().flex_1())
                .child(
                    Button::new("dump-cancel")
                        .small()
                        .label("Cancel")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    Button::new("dump-go")
                        .small()
                        .primary()
                        .label(go)
                        .on_click(cx.listener(|this, _, window, cx| match this.start(cx) {
                            Ok(_) => {
                                window.close_dialog(cx);
                                crate::notify::notify(
                                    window,
                                    cx,
                                    Notice::new(
                                        Severity::Info,
                                        "Started",
                                        "Progress and the log are in Background tasks.",
                                    ),
                                );
                            }
                            Err(e) => {
                                this.error = Some(e);
                                cx.notify();
                            }
                        })),
                ),
        )
    }
}

pub fn open_dump_dialog(req: DumpRequest, window: &mut Window, cx: &mut App) -> Entity<DumpDialog> {
    let title = if req.restore { "Restore" } else { "Back up" };
    let dialog = cx.new(|cx| DumpDialog::new(req, window, cx));
    let d2 = dialog.clone();
    window.open_dialog(cx, move |d, _, _| {
        d.title(title).width(px(780.)).child(d2.clone())
    });
    dialog
}

/// A dump or restore to run.
#[derive(Clone)]
pub struct ToolJob {
    pub kind: TaskKind,
    pub title: String,
    /// The database it works on (refreshed in the tree after a restore).
    pub database: String,
    /// The file it writes, for "Show in folder".
    pub result: Option<PathBuf>,
    pub run: RunJob,
}

#[derive(Clone)]
pub enum RunJob {
    /// A client tool; `list` is the `-L` contents for a selected-items restore.
    Tool {
        command: ToolCommand,
        list: Option<String>,
    },
    SqliteBackup {
        profile: ConnectionProfile,
        password: Option<Secret>,
        path: PathBuf,
    },
    SqliteRestore {
        profile: ConnectionProfile,
        password: Option<Secret>,
        path: PathBuf,
    },
    /// A SQL file run statement by statement (Phase 13h).
    Script {
        profile: ConnectionProfile,
        password: Option<Secret>,
        path: PathBuf,
        options: ScriptOptions,
    },
    /// Test rows for a table (Phase 13j); with `referenced_rows`, the tables it references are
    /// filled first with that many rows each.
    TestData {
        profile: ConnectionProfile,
        password: Option<Secret>,
        job: GenerateJob,
        referenced_rows: Option<u64>,
    },
    /// Maintenance statements (Phase 15q), run one after the other on a session of their own in
    /// autocommit, so `VACUUM` and `REINDEX … CONCURRENTLY` work.
    Statements {
        profile: ConnectionProfile,
        password: Option<Secret>,
        statements: Vec<String>,
    },
}

pub enum ToolRunEvent {
    Finished {
        kind: TaskKind,
        database: String,
        outcome: Result<String, String>,
    },
}

/// The app-wide owner of running dumps and restores (they outlive their dialog).
#[derive(Default)]
pub struct ToolRuns {
    tasks: HashMap<u64, Task<()>>,
    /// Runs whose history entry is updated when they end, with when they began.
    history: HashMap<u64, (saveslot_store::HistoryEntry, std::time::Instant)>,
}

impl EventEmitter<ToolRunEvent> for ToolRuns {}

struct GlobalRuns(Entity<ToolRuns>);
impl Global for GlobalRuns {}

/// What cancel reaches while a run is going.
#[derive(Default)]
struct Stop {
    cancelled: AtomicBool,
    /// The flag a script or a test-data run checks between statements and batches.
    flag: Arc<AtomicBool>,
    killer: Mutex<Option<ToolKiller>>,
    session: Mutex<Option<(SessionHandle, Arc<DriverRuntime>)>>,
    backup: Mutex<Option<Arc<BackupProgress>>>,
}

impl Stop {
    fn stop(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.flag.store(true, Ordering::SeqCst);
        if let Some(k) = self.killer.lock().ok().and_then(|k| k.clone()) {
            k.kill();
        }
        if let Some(b) = self.backup.lock().ok().and_then(|b| b.clone()) {
            b.cancel.store(true, Ordering::Relaxed);
        }
        if let Some((s, rt)) = self.session.lock().ok().and_then(|s| s.clone()) {
            // The restore's statements stop at SQLite's next interrupt check.
            let rt2 = rt.clone();
            rt.spawn(async move {
                let _ = s
                    .cancel_until_idle(&rt2, std::time::Duration::from_secs(10))
                    .await;
            });
        }
    }
}

impl ToolRuns {
    /// [`start`](Self::start), and when the run ends set the outcome and duration of `entry`
    /// (written earlier as `unknown`) in the history.
    pub fn start_recorded(
        &mut self,
        job: ToolJob,
        entry: saveslot_store::HistoryEntry,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.start(job, cx);
        self.history.insert(id, (entry, std::time::Instant::now()));
        id
    }

    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(g) = cx.try_global::<GlobalRuns>() {
            return g.0.clone();
        }
        let e = cx.new(|_| ToolRuns::default());
        cx.set_global(GlobalRuns(e.clone()));
        e
    }

    pub fn start(&mut self, job: ToolJob, cx: &mut Context<Self>) -> u64 {
        let stop = Arc::new(Stop::default());
        let s2 = stop.clone();
        let manager = TaskManager::global(cx);
        let detail = match &job.run {
            RunJob::Tool { command, .. } => file_name(&command.program),
            RunJob::SqliteBackup { .. } => "SQLite online backup".into(),
            RunJob::SqliteRestore { .. } => "SQLite restore".into(),
            RunJob::Script { path, .. } => file_name(path),
            RunJob::TestData { job, .. } => format!("{}.{}", job.plan.schema, job.plan.table),
            RunJob::Statements { statements, .. } => statements.join("; "),
        };
        let unit = match &job.run {
            RunJob::Tool { .. } => "lines",
            RunJob::SqliteBackup { .. } => "pages",
            RunJob::SqliteRestore { .. } => "tables",
            RunJob::Script { .. } => "bytes",
            RunJob::TestData { .. } => "rows",
            RunJob::Statements { .. } => "statements",
        };
        let id = manager.update(cx, |m, cx| {
            let id = m.register(
                NewTask {
                    kind: job.kind,
                    title: job.title.clone(),
                    detail,
                    unit,
                    result: job.result.clone(),
                },
                move |_| s2.stop(),
                cx,
            );
            m.start(id, cx);
            id
        });
        let runtime = cx.global::<AppState>().runtime.clone();
        let task = cx.spawn(async move |this, cx| {
            let (kind, database) = (job.kind, job.database.clone());
            let outcome = match job.run {
                RunJob::Tool { command, list } => {
                    run_command(&runtime, command, list, &stop, id, &manager, cx).await
                }
                RunJob::SqliteBackup {
                    profile,
                    password,
                    path,
                } => {
                    let progress = Arc::new(BackupProgress::default());
                    if let Ok(mut b) = stop.backup.lock() {
                        *b = Some(progress.clone());
                    }
                    match crate::op_log::connect_in(&runtime, &profile, password, &ActionTag::new(t!("action-backup"))).await {
                        Err(e) => Err(e.to_string()),
                        Ok(s) => {
                            let job = s.sqlite_backup(path.clone(), progress.clone());
                            let ticker = progress.clone();
                            let m2 = manager.clone();
                            let r = with_ticks(job, cx, move |cx| {
                                let (d, t) = (
                                    ticker.done.load(Ordering::Relaxed),
                                    ticker.total.load(Ordering::Relaxed),
                                );
                                m2.update(cx, |m, cx| m.set_progress(id, d, Some(t), cx));
                            })
                            .await;
                            s.close();
                            r.map(|()| format!("Backed up to {}.", path.display()))
                                .map_err(|e| e.to_string())
                        }
                    }
                }
                RunJob::SqliteRestore {
                    profile,
                    password,
                    path,
                } => match crate::op_log::connect_in(&runtime, &profile, password, &ActionTag::new(t!("action-restore"))).await {
                    Err(e) => Err(e.to_string()),
                    Ok(s) => {
                        if let Ok(mut g) = stop.session.lock() {
                            *g = Some((s.clone(), runtime.clone()));
                        }
                        let r = s.sqlite_restore(path.clone()).await;
                        s.close();
                        r.map(|r| {
                            format!(
                                "Restored {} rows into {} tables from {}; {} indexes, views or triggers were added.",
                                saveslot_core::group_digits(r.rows as i64),
                                r.tables,
                                file_name(&path),
                                r.objects
                            )
                        })
                        .map_err(|e| e.to_string())
                    }
                },
                RunJob::Script {
                    profile,
                    password,
                    path,
                    options,
                } => run_script_job(&runtime, profile, password, path, options, &stop, id, &manager, cx).await,
                RunJob::Statements {
                    profile,
                    password,
                    statements,
                } => run_statements_job(&runtime, profile, password, statements, &stop, id, &manager, cx).await,
                RunJob::TestData {
                    profile,
                    password,
                    job,
                    referenced_rows,
                } => {
                    run_test_data_job(
                        &runtime,
                        profile,
                        password,
                        job,
                        referenced_rows,
                        &stop,
                        id,
                        &manager,
                        cx,
                    )
                    .await
                }
            };
            let cancelled = stop.cancelled.load(Ordering::Relaxed);
            let state = match (&outcome, cancelled) {
                (_, true) => TaskState::Cancelled,
                (Ok(_), false) => TaskState::Done,
                (Err(e), false) => TaskState::Failed(e.clone()),
            };
            let outcome = if cancelled { Err("Cancelled.".into()) } else { outcome };
            cx.update(|cx| manager.update(cx, |m, cx| m.finish(id, state, cx)));
            this.update(cx, |r, cx| {
                r.tasks.remove(&id);
                if let Some((entry, began)) = r.history.remove(&id) {
                    let word = if outcome.is_ok() { "ok" } else { "error" };
                    let ms = began.elapsed().as_millis() as u64;
                    if let Err(e) = cx.global::<AppState>().history.finish(&entry, word, ms) {
                        tracing::warn!(error = %e, "could not update query history");
                    }
                }
                cx.emit(ToolRunEvent::Finished {
                    kind,
                    database,
                    outcome,
                });
            })
            .ok();
        });
        self.tasks.insert(id, task);
        id
    }
}

/// Run a SQL file on a session of its own, with the file's bytes as progress and its failures
/// in the log.
#[allow(clippy::too_many_arguments)]
async fn run_script_job(
    runtime: &Arc<DriverRuntime>,
    mut profile: ConnectionProfile,
    password: Option<Secret>,
    path: PathBuf,
    options: ScriptOptions,
    stop: &Stop,
    id: u64,
    manager: &Entity<TaskManager>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<String, String> {
    // Like exports, a script is not cut off by the statement timeout: it may build indexes.
    profile
        .options
        .remove(saveslot_core::OPT_STATEMENT_TIMEOUT_MS);
    let total = std::fs::metadata(&path).map(|m| m.len()).ok();
    let session = crate::op_log::connect_in(
        runtime,
        &profile,
        password,
        &ActionTag::new(t!("action-run-script-file")),
    )
    .await
    .map_err(|e| e.to_string())?;
    if let Ok(mut g) = stop.session.lock() {
        *g = Some((session.clone(), runtime.clone()));
    }
    let mut control = ScriptControl::default();
    control.cancel = stop.flag.clone();
    let (s2, c2, p2) = (session.clone(), control.clone(), path.clone());
    let job = cx.background_spawn(async move { run_script(&s2, &p2, options, &c2).await });
    let (ticker, m2) = (control.clone(), manager.clone());
    let result = with_ticks(job, cx, move |cx| {
        let lines = ticker.take_log();
        let done = ticker.bytes.load(Ordering::Relaxed);
        m2.update(cx, |m, cx| {
            for l in lines {
                m.log(id, l, cx);
            }
            m.set_progress(id, done, total, cx);
        });
    })
    .await;
    // The last lines and progress, written after the final tick (a short script has none).
    let lines = control.take_log();
    let done = control.bytes.load(Ordering::Relaxed);
    cx.update(|cx| {
        manager.update(cx, |m, cx| {
            for l in lines {
                m.log(id, l, cx);
            }
            m.set_progress(id, done, total, cx);
        })
    });
    session.close();
    match result {
        Err(e) => Err(e.to_string()),
        Ok(s) => {
            let ran = s.succeeded + s.failed;
            let mut text = format!(
                "{} of {} statements ran without error",
                saveslot_core::group_digits(s.succeeded as i64),
                saveslot_core::group_digits(ran as i64)
            );
            if s.skipped > 0 {
                text.push_str(&format!("; {} psql commands were skipped", s.skipped));
            }
            match s.stopped_at {
                Some(f) if s.rolled_back => Err(format!(
                    "It stopped at {f}. The transaction was rolled back, so nothing was kept."
                )),
                Some(f) => Err(format!(
                    "It stopped at {f}. The {} statements before it were kept.",
                    s.succeeded
                )),
                None if s.failed > 0 => Ok(format!("{text}; {} failed (see the log).", s.failed)),
                None => Ok(format!("{text}.")),
            }
        }
    }
}

/// Run maintenance statements one by one; the server's notices (`VERBOSE` output) go to the log.
/// It stops at the first failure.
#[allow(clippy::too_many_arguments)]
async fn run_statements_job(
    runtime: &Arc<DriverRuntime>,
    mut profile: ConnectionProfile,
    password: Option<Secret>,
    statements: Vec<String>,
    stop: &Stop,
    id: u64,
    manager: &Entity<TaskManager>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<String, String> {
    // Maintenance can take far longer than the statement timeout.
    profile
        .options
        .remove(saveslot_core::OPT_STATEMENT_TIMEOUT_MS);
    let session = crate::op_log::connect_in(
        runtime,
        &profile,
        password,
        &ActionTag::new(t!("action-run-statements")),
    )
    .await
    .map_err(|e| e.to_string())?;
    if let Ok(mut g) = stop.session.lock() {
        *g = Some((session.clone(), runtime.clone()));
    }
    let total = statements.len() as u64;
    let mut outcome = Ok(());
    for (i, sql) in statements.iter().enumerate() {
        // A cancel that came while connecting found no session to interrupt.
        if stop.cancelled.load(Ordering::Relaxed) {
            break;
        }
        cx.update(|cx| {
            manager.update(cx, |m, cx| {
                m.log(id, sql.clone(), cx);
                m.set_progress(id, i as u64, Some(total), cx)
            })
        });
        let s2 = session.clone();
        let sql2 = sql.clone();
        let res = cx
            .background_spawn(async move {
                s2.execute(&sql2, saveslot_core::ExecOptions::default())
                    .await
            })
            .await;
        match res {
            Err(e) => {
                outcome = Err(e.to_string());
                break;
            }
            Ok(r) => {
                let mut lines: Vec<String> = r.notices.iter().map(|n| n.message.clone()).collect();
                // MySQL reports a failed maintenance action in the rows, not as an error.
                let report = match &r.outcome {
                    saveslot_core::StatementOutcome::Rows(rows) => {
                        saveslot_core::maintenance::server_report(rows)
                    }
                    _ => None,
                };
                let failure = report.and_then(|report| {
                    lines.extend(report.lines);
                    report.failure
                });
                cx.update(|cx| {
                    manager.update(cx, |m, cx| {
                        for l in lines {
                            m.log(id, l, cx);
                        }
                    })
                });
                if let saveslot_core::StatementOutcome::Error(e) = r.outcome {
                    outcome = Err(format!("{} ({})", e.message, e.sqlstate));
                    break;
                }
                if let Some(failure) = failure {
                    outcome = Err(failure);
                    break;
                }
            }
        }
    }
    session.close();
    cx.update(|cx| manager.update(cx, |m, cx| m.set_progress(id, total, Some(total), cx)));
    outcome.map(|()| format!("{total} statement(s) ran."))
}

#[allow(clippy::too_many_arguments)]
async fn run_test_data_job(
    runtime: &Arc<DriverRuntime>,
    mut profile: ConnectionProfile,
    password: Option<Secret>,
    job: GenerateJob,
    referenced_rows: Option<u64>,
    stop: &Stop,
    id: u64,
    manager: &Entity<TaskManager>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<String, String> {
    // Like an import, a large load is not cut off by the statement timeout.
    profile
        .options
        .remove(saveslot_core::OPT_STATEMENT_TIMEOUT_MS);
    let session = crate::op_log::connect_in(
        runtime,
        &profile,
        password,
        &ActionTag::new(t!("action-test-data")),
    )
    .await
    .map_err(|e| e.to_string())?;
    if let Ok(mut g) = stop.session.lock() {
        *g = Some((session.clone(), runtime.clone()));
    }
    let jobs = match referenced_rows {
        Some(n) => {
            let (s2, db) = (session.clone(), profile.database.clone());
            let r = cx
                .background_spawn(async move { with_referenced_tables(&s2, &db, job, n).await })
                .await;
            match r {
                Ok(jobs) => jobs,
                Err(e) => {
                    session.close();
                    return Err(e.to_string());
                }
            }
        }
        None => vec![job],
    };
    let total: u64 = jobs.iter().map(|j| j.rows).sum();
    let control = Control {
        cancel: stop.flag.clone(),
        rows: Arc::new(AtomicU64::new(0)),
    };
    let (s2, c2) = (session.clone(), control.clone());
    let job = cx.background_spawn(async move { generate(&s2, jobs, &c2).await });
    let (rows, m2) = (control.rows.clone(), manager.clone());
    let result = with_ticks(job, cx, move |cx| {
        let done = rows.load(Ordering::Relaxed);
        m2.update(cx, |m, cx| m.set_progress(id, done, Some(total), cx));
    })
    .await;
    let done = control.rows.load(Ordering::Relaxed);
    cx.update(|cx| manager.update(cx, |m, cx| m.set_progress(id, done, Some(total), cx)));
    session.close();
    let tables = result.map_err(|e| e.to_string())?;
    let rows: u64 = tables.iter().map(|(_, n)| n).sum();
    let each = tables
        .iter()
        .map(|(t, n)| format!("{t} ({})", saveslot_core::group_digits(*n as i64)))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(format!(
        "Generated {} rows: {each}.",
        saveslot_core::group_digits(rows as i64)
    ))
}

/// Await `job` while calling `tick` every quarter second (progress of a SQLite backup).
async fn with_ticks<T>(
    job: impl std::future::Future<Output = T>,
    cx: &mut gpui_kit::AsyncApp,
    tick: impl Fn(&mut App),
) -> T {
    let mut job = std::pin::pin!(job);
    loop {
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(250));
        match race(job.as_mut(), timer).await {
            Some(v) => return v,
            None => {
                cx.update(|cx| tick(cx));
            }
        }
    }
}

/// `Some` when `job` finished first, `None` when `timer` did.
async fn race<T>(
    mut job: std::pin::Pin<&mut impl std::future::Future<Output = T>>,
    timer: impl std::future::Future,
) -> Option<T> {
    let mut timer = std::pin::pin!(timer);
    std::future::poll_fn(move |cx| {
        if let std::task::Poll::Ready(v) = job.as_mut().poll(cx) {
            return std::task::Poll::Ready(Some(v));
        }
        timer.as_mut().poll(cx).map(|_| None)
    })
    .await
}

async fn run_command(
    runtime: &DriverRuntime,
    mut command: ToolCommand,
    list: Option<String>,
    stop: &Stop,
    id: u64,
    manager: &Entity<TaskManager>,
    cx: &mut gpui_kit::AsyncApp,
) -> Result<String, String> {
    // The selected-items list lives in a private temporary file for the run.
    let list_file = match list {
        None => None,
        Some(text) => {
            let mut f = tempfile::Builder::new()
                .prefix("saveslot-restore-list-")
                .tempfile()
                .map_err(|e| format!("the restore list could not be written: {e}"))?;
            std::io::Write::write_all(&mut f, text.as_bytes())
                .map_err(|e| format!("the restore list could not be written: {e}"))?;
            command.replace_arg(LIST_PLACEHOLDER, &f.path().to_string_lossy());
            Some(f)
        }
    };
    let tool = file_name(&command.program);
    let mut proc = run_tool(runtime, command).await;
    if let Ok(mut k) = stop.killer.lock() {
        *k = Some(proc.killer());
    }
    if stop.cancelled.load(Ordering::Relaxed) {
        proc.kill();
    }
    let mut lines = 0u64;
    let mut last = String::new();
    let exit = loop {
        match proc.next().await {
            Some(ToolEvent::Line(l)) => {
                lines += 1;
                last.clone_from(&l);
                cx.update(|cx| {
                    manager.update(cx, |m, cx| {
                        m.log(id, l, cx);
                        m.set_progress(id, lines, None, cx);
                    })
                });
            }
            Some(ToolEvent::Exit(x)) => break x,
            None => return Err(format!("{tool} stopped without an exit code")),
        }
    };
    drop(list_file);
    if let Some(e) = exit.error {
        return Err(e);
    }
    match exit.code {
        Some(0) => Ok(format!("{tool} finished.")),
        Some(c) if last.is_empty() => Err(format!("{tool} failed (exit code {c}).")),
        Some(c) => Err(format!("{tool} failed (exit code {c}): {last}")),
        None => Err(format!("{tool} was stopped.")),
    }
}

#[cfg(test)]
impl DumpDialog {
    pub fn tools_ready_for_test(&self) -> bool {
        !matches!(self.tools, Tools::Finding) && !matches!(self.contents, Contents::Loading)
    }

    pub fn toc_for_test(&self) -> Vec<TocItem> {
        match &self.contents {
            Contents::Archive(items) => items.clone(),
            _ => vec![],
        }
    }

    pub fn select_only_for_test(&mut self, ids: &[u32]) {
        self.selected = ids.iter().copied().collect();
    }

    pub fn set_tables_for_test(
        &mut self,
        tables: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let t = tables.to_owned();
        self.tables.update(cx, |i, cx| i.set_value(t, window, cx));
    }

    pub fn set_format_for_test(&mut self, f: DumpFormat) {
        self.format = f;
    }

    pub fn tool_warning_for_test(&self) -> Option<String> {
        self.tool(Tool::PgDump)?.warning.clone()
    }

    pub fn confirm_old_tool_for_test(&mut self) {
        self.old_tool_confirmed = true;
    }

    pub fn set_replace_confirmed_for_test(&mut self) {
        self.replace_confirmed = true;
    }
}
