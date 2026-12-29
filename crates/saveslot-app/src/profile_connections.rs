//! `ProfileConnections`: owns the metadata sessions of one profile (one per database, opened
//! lazily, capped and LRU-evicted) and the shared [`SchemaCache`].

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::{AsyncApp, Context, EventEmitter, SharedString, Task, WeakEntity};
use saveslot_core::VirtualSchema;
use saveslot_core::timing::ActionTag;
use saveslot_core::{
    Capabilities, ConnectionProfile, CoreError, Load, PoolEntry, SchemaCache, Secret,
    nothing_runs_here, pick_eviction,
};
use saveslot_model::{ObjectId, ObjectKind};
use saveslot_pg::{SessionHandle, SessionState};
use std::sync::Arc;

use crate::connect::describe_failure;
use crate::i18n::t;
use crate::state::AppState;

mod ddl;
mod model;
pub(crate) use ddl::{confined, ddl_files, default_schema, read_source, report_file, test_folder};
pub(crate) use model::unix_now;

pub use ddl::{DatabaseChoice, DdlState};
pub use model::{DbModelState, ModelPhase};

pub enum ProfileEvent {
    ConnectionLost,
    Reconnected,
    /// A notice for the user (e.g. the session cap was reached).
    Notice {
        title: SharedString,
        text: SharedString,
    },
    /// These objects no longer exist, so whatever shows them should close.
    Dropped {
        database: String,
        objects: Vec<Gone>,
    },
    /// A dialog's statements, to look at or run in a new query tab.
    OpenSql {
        database: String,
        sql: String,
    },
}

/// An object a drop removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gone {
    pub schema: String,
    pub name: String,
    pub kind: ObjectKind,
    /// Known for the object that was dropped, not for those that went with it.
    pub id: Option<ObjectId>,
}

impl EventEmitter<ProfileEvent> for ProfileConnections {}

/// What a session is used for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// Schema browsing (one per database).
    Metadata,
    /// A console or data tab; may be shared by several consoles.
    Console,
}

/// A session as the Services window shows it.
pub struct SessionRow {
    pub kind: SessionKind,
    pub database: String,
    pub handle: SessionHandle,
    /// Tab ids using this session (owner first). Empty for metadata sessions.
    pub consoles: Vec<u64>,
}

struct PooledSession {
    handle: SessionHandle,
    last_used: u64,
}

pub struct ProfileConnections {
    pub profile: ConnectionProfile,
    /// Virtual foreign keys and columns (Phase 14p); only SaveSlot knows them.
    pub virtual_schema: Arc<VirtualSchema>,
    /// Why `virtual.toml` could not be used.
    pub virtual_notice: Option<String>,
    password: Option<Secret>,
    /// The session opened at connect time (the profile's default database).
    pub session: SessionHandle,
    sessions: HashMap<String, PooledSession>,
    /// Dedicated per-tab sessions for table data, so a slow page fetch never blocks the tree.
    data_sessions: HashMap<u64, SessionHandle>,
    /// Console tab → the console whose session it shares (a shared transaction).
    attachments: HashMap<u64, u64>,
    tick: u64,
    pub max_sessions: usize,
    pub cache: SchemaCache,
    /// Set for a folder of DDL files, which has no server.
    pub ddl: Option<DdlState>,
    /// The object model of every database opened in the explorer (ADR-019).
    pub models: HashMap<String, DbModelState>,
    /// The explorer shows system objects: models include the engine's own schemas.
    include_system_schemas: bool,
    /// Per-schema introspection level chosen in the explorer, `(database, schema)` → level.
    level_overrides: HashMap<(String, String), saveslot_model::Level>,
    pub lost: bool,
    pub reconnecting: bool,
    pub reconnect_error: Option<SharedString>,
    watch_task: Option<Task<()>>,
    /// Periodic schema check (see `Connections::schema_refresh_minutes`).
    refresh_task: Option<Task<()>>,
    reconnect_task: Option<Task<()>>,
    load_tasks: Vec<Task<()>>,
    /// Last round trip to the server on the primary session (the status bar shows it); `None`
    /// before the first check, after a failed one, and for local files. Measured on connect,
    /// reconnect and request only, never on a timer (ADR-055).
    pub latency: Option<Duration>,
    latency_probe: Option<Task<()>>,
    /// The connect's action, for the first object load (ADR-080).
    pending_action: Option<ActionTag>,
    /// The connect's action, for the first list of databases.
    pending_list_action: Option<ActionTag>,
}

impl ProfileConnections {
    pub fn new(
        profile: ConnectionProfile,
        password: Option<Secret>,
        session: SessionHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let primary = session.tree_database();
        let mut sessions = HashMap::new();
        sessions.insert(
            primary,
            PooledSession {
                handle: session.clone(),
                last_used: 0,
            },
        );
        // A workspace data source keeps its virtual keys with the workspace.
        let (virtual_schema, virtual_notice) = crate::workspace_state::current(cx)
            .and_then(|w| w.read(cx).load_virtual(profile.id))
            .unwrap_or_else(|| cx.global::<AppState>().store.load_virtual(profile.id));
        let workspace = crate::workspace_state::current(cx)
            .and_then(|w| w.read(cx).root_of(profile.id).map(Into::into));
        let mut this = Self {
            virtual_schema: Arc::new(virtual_schema),
            virtual_notice,
            ddl: DdlState::new(&profile, workspace),
            profile,
            password,
            session,
            sessions,
            data_sessions: HashMap::new(),
            attachments: HashMap::new(),
            tick: 0,
            max_sessions: cx
                .global::<AppState>()
                .settings
                .user
                .connections
                .max_sessions,
            cache: SchemaCache::default(),
            models: HashMap::new(),
            include_system_schemas: false,
            level_overrides: HashMap::new(),
            lost: false,
            reconnecting: false,
            reconnect_error: None,
            watch_task: None,
            refresh_task: None,
            reconnect_task: None,
            load_tasks: Vec::new(),
            latency: None,
            latency_probe: None,
            pending_action: None,
            pending_list_action: None,
        };
        this.load_level_overrides(cx);
        this.watch(cx);
        // A folder is followed as it changes instead.
        if this.ddl.is_none() {
            this.start_refresh_timer(cx);
        }
        this.check_latency(cx);
        this
    }

    /// Count the next object load towards `tag`: the connect that opened this profile (ADR-080).
    pub fn adopt_action(&mut self, tag: ActionTag) {
        self.pending_list_action = Some(tag.clone());
        self.pending_action = Some(tag);
    }

    /// Whether statements can be sent: a data source without a server only knows structure.
    pub fn runs_statements(&self) -> bool {
        self.session
            .info()
            .capabilities
            .contains(Capabilities::RUNS_STATEMENTS)
    }

    /// Why nothing runs here; `None` with a server.
    pub fn refusal(&self) -> Option<String> {
        (!self.runs_statements()).then(|| nothing_runs_here(&self.profile.name))
    }

    /// Refuse, with a notice, what needs a server. `false` with one: go on.
    pub fn refuse_without_server(&self, cx: &mut Context<Self>) -> bool {
        let Some(why) = self.refusal() else {
            return false;
        };
        cx.emit(ProfileEvent::Notice {
            title: t!("needs-server").into(),
            text: why.into(),
        });
        true
    }

    pub fn primary_database(&self) -> String {
        self.session.tree_database()
    }

    /// Number of open metadata sessions (shown in the status bar).
    pub fn session_count(&self) -> usize {
        if self.lost {
            0
        } else {
            self.sessions.len() + self.data_sessions.len()
        }
    }

    #[cfg(test)]
    pub fn session_databases(&self) -> Vec<String> {
        let mut v: Vec<String> = self.sessions.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn busy(&self) -> bool {
        self.sessions
            .values()
            .any(|s| s.handle.state() == SessionState::Busy)
            || self
                .data_sessions
                .values()
                .any(|s| s.state() == SessionState::Busy)
    }

    /// Profile (pointing at `db`) and password for opening an extra session.
    pub fn connection_params(&self, db: &str) -> (ConnectionProfile, Option<Secret>) {
        let mut p = self.profile.clone();
        p.database = self.session.node_database(db, &self.profile.database);
        (p, self.password.clone())
    }

    pub fn register_data_session(&mut self, tab: u64, s: SessionHandle, cx: &mut Context<Self>) {
        self.data_sessions.insert(tab, s);
        cx.notify();
    }

    /// A console's session closes with it, unless other consoles share it: then the first of them
    /// takes it over (the connection and any open transaction live on).
    pub fn close_data_session(&mut self, tab: u64, cx: &mut Context<Self>) {
        if self.attachments.remove(&tab).is_some() {
            cx.notify();
            return;
        }
        let Some(s) = self.data_sessions.remove(&tab) else {
            return;
        };
        let mut sharers: Vec<u64> = self
            .attachments
            .iter()
            .filter(|(_, owner)| **owner == tab)
            .map(|(t, _)| *t)
            .collect();
        sharers.sort_unstable();
        if let Some((&heir, rest)) = sharers.split_first() {
            self.attachments.remove(&heir);
            for t in rest {
                self.attachments.insert(*t, heir);
            }
            self.data_sessions.insert(heir, s);
        } else {
            s.close();
        }
        cx.notify();
    }

    /// Does `tab` run on a session that another console uses too?
    pub fn shares_session(&self, tab: u64) -> bool {
        self.attachments.contains_key(&tab) || self.attachments.values().any(|o| *o == tab)
    }

    /// Make console `tab` use the session of console `owner`. `None` when `owner` has no session.
    pub fn attach(
        &mut self,
        tab: u64,
        owner: u64,
        cx: &mut Context<Self>,
    ) -> Option<SessionHandle> {
        let owner = self.attachments.get(&owner).copied().unwrap_or(owner);
        if owner == tab {
            return None;
        }
        let s = self.data_sessions.get(&owner)?.clone();
        self.attachments.insert(tab, owner);
        cx.notify();
        Some(s)
    }

    /// One row per session, for the Services window.
    pub fn session_rows(&self) -> Vec<SessionRow> {
        let mut rows: Vec<SessionRow> = self
            .sessions
            .iter()
            .map(|(db, p)| SessionRow {
                kind: SessionKind::Metadata,
                database: db.clone(),
                handle: p.handle.clone(),
                consoles: vec![],
            })
            .collect();
        rows.sort_by(|a, b| a.database.cmp(&b.database));
        let mut owners: Vec<u64> = self.data_sessions.keys().copied().collect();
        owners.sort_unstable();
        for owner in owners {
            let mut consoles = vec![owner];
            let mut shared: Vec<u64> = self
                .attachments
                .iter()
                .filter(|(_, o)| **o == owner)
                .map(|(t, _)| *t)
                .collect();
            shared.sort_unstable();
            consoles.extend(shared);
            let handle = self.data_sessions[&owner].clone();
            rows.push(SessionRow {
                kind: SessionKind::Console,
                database: handle.info().current_database.clone(),
                handle,
                consoles,
            });
        }
        rows
    }

    // ---- liveness --------------------------------------------------------------------------

    /// Watch the primary session's liveness; emits `ConnectionLost` when the connection ends.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let mut rx = self.session.watch_state();
        self.watch_task = Some(cx.spawn(async move |this, cx| {
            loop {
                if *rx.borrow_and_update() == SessionState::Broken {
                    break;
                }
                if rx.changed().await.is_err() {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.lost = true;
                this.latency = None;
                cx.emit(ProfileEvent::ConnectionLost);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Send an empty statement on the primary session and keep how long it took. Skipped while
    /// the session is busy (the reply would measure the queue, not the network), the connection
    /// is down, or there is no network (a local file). The empty statement touches no data and
    /// opens no transaction. Not repeated on a timer: an idle connection stays quiet (ADR-055).
    pub fn check_latency(&mut self, cx: &mut Context<Self>) {
        if self.lost
            || self.reconnecting
            || self.session.state() != SessionState::Idle
            || !self
                .session
                .info()
                .capabilities
                .contains(Capabilities::NETWORK)
        {
            return;
        }
        let session = self.session.clone();
        self.latency_probe = Some(cx.spawn(async move |this, cx| {
            let measured = session.ping().await.ok();
            this.update(cx, |t, cx| {
                t.latency = measured;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Re-run the bootstrap (connect + init) for this profile.
    pub fn reconnect(&mut self, cx: &mut Context<Self>) {
        if self.reconnecting {
            return;
        }
        self.reconnecting = true;
        self.reconnect_error = None;
        let rt = cx.global::<AppState>().runtime.clone();
        let (profile, password) = (self.profile.clone(), self.password.clone());
        let tag = ActionTag::new(t!("action-reconnect", target = profile.name.clone()));
        self.reconnect_task = Some(cx.spawn(async move |this, cx| {
            let res = SessionHandle::connect_in(&rt, &profile, password, Some(&tag)).await;
            this.update(cx, |this, cx| {
                this.reconnecting = false;
                match res {
                    Ok(s) => {
                        for p in this.sessions.values() {
                            p.handle.close();
                        }
                        this.sessions.clear();
                        this.sessions.insert(
                            s.tree_database(),
                            PooledSession {
                                handle: s.clone(),
                                last_used: 0,
                            },
                        );
                        this.hand_structure_to(&s);
                        this.session = s;
                        this.lost = false;
                        this.cache.mark_all_stale();
                        let opened: Vec<String> = this.models.keys().cloned().collect();
                        for db in opened {
                            this.load_model_in(&db, true, tag.clone(), cx);
                        }
                        this.watch(cx);
                        this.check_latency(cx);
                        cx.emit(ProfileEvent::Reconnected);
                    }
                    Err(e) => {
                        let (title, hint, _) = describe_failure(&e, this.profile.expected_flavor);
                        this.reconnect_error = Some(format!("{title}. {hint}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn close(&mut self) {
        self.cancel_models();
        if let Some(ddl) = &mut self.ddl {
            ddl.stop();
        }
        for p in self.sessions.values() {
            p.handle.close();
        }
        for s in self.data_sessions.values() {
            s.close();
        }
        self.session.close();
    }

    // ---- per-database sessions ---------------------------------------------------------------

    /// An existing live session for `db`, marking it recently used.
    fn existing_session(&mut self, db: &str) -> Option<SessionHandle> {
        self.tick += 1;
        let tick = self.tick;
        let broken = self
            .sessions
            .get(db)
            .is_some_and(|p| p.handle.state() == SessionState::Broken);
        if broken && db != self.primary_database() {
            self.sessions.remove(db);
        }
        let p = self.sessions.get_mut(db)?;
        p.last_used = tick;
        Some(p.handle.clone())
    }

    /// Make room for a new session: close the least-recently-used idle one at the cap.
    fn make_room(&mut self, for_db: &str) -> Result<(), String> {
        let entries: Vec<PoolEntry> = self
            .sessions
            .iter()
            .map(|(db, p)| PoolEntry {
                database: db.clone(),
                last_used: p.last_used,
                busy: p.handle.state() == SessionState::Busy,
            })
            .collect();
        match pick_eviction(&entries, self.max_sessions, for_db) {
            Ok(None) => Ok(()),
            Ok(Some(victim)) => {
                if let Some(p) = self.sessions.remove(&victim) {
                    p.handle.close();
                }
                Ok(())
            }
            Err(()) => Err(format!(
                "Session limit reached ({}): close a database or wait for running queries to finish.",
                self.max_sessions
            )),
        }
    }

    pub fn set_virtual_schema(
        &mut self,
        schema: VirtualSchema,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        match crate::workspace_state::current(cx)
            .and_then(|w| w.read(cx).save_virtual(self.profile.id, &schema))
        {
            Some(saved) => saved,
            None => cx
                .global::<AppState>()
                .store
                .save_virtual(self.profile.id, &schema)
                .map_err(|e| e.to_string()),
        }
        .map_err(|e| format!("Cannot save virtual.toml: {e}"))?;
        self.virtual_schema = Arc::new(schema);
        cx.notify();
        Ok(())
    }

    /// The metadata session for `db`, tagged with `action` (ADR-080): a connect it needs and all
    /// it is used for count towards the action.
    pub(crate) async fn session_in(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
        action: &ActionTag,
    ) -> Result<SessionHandle, CoreError> {
        Ok(Self::session_for_in(this, cx, db, Some(action))
            .await?
            .in_action(action))
    }

    /// Open (or reuse) the metadata session for `db`; a connect it makes is a step of `action`.
    /// The session returned is not tagged.
    pub(crate) async fn session_for_in(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
        action: Option<&ActionTag>,
    ) -> Result<SessionHandle, CoreError> {
        let step = this.update(cx, |t, cx| {
            // It has one session, and another would not know its structure.
            if t.ddl.is_some() {
                return Ok(Ok(t.session.clone()));
            }
            if let Some(s) = t.existing_session(db) {
                return Ok(Ok(s));
            }
            match t.make_room(db) {
                Ok(()) => {
                    let mut p = t.profile.clone();
                    p.database = t.session.node_database(db, &t.profile.database);
                    let rt = cx.global::<AppState>().runtime.clone();
                    Ok(Err((p, t.password.clone(), rt)))
                }
                Err(msg) => {
                    cx.emit(ProfileEvent::Notice {
                        title: t!("session-limit").into(),
                        text: msg.clone().into(),
                    });
                    Err(CoreError::Invalid(msg))
                }
            }
        });
        let (profile, password, rt) = match step {
            Ok(Ok(Ok(s))) => return Ok(s),
            Ok(Ok(Err(args))) => args,
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(CoreError::Cancelled),
        };
        let handle = SessionHandle::connect_in(&rt, &profile, password, action).await?;
        this.update(cx, |t, cx| {
            t.tick += 1;
            let tick = t.tick;
            t.sessions.insert(
                db.to_owned(),
                PooledSession {
                    handle: handle.clone(),
                    last_used: tick,
                },
            );
            cx.notify();
        })
        .ok();
        Ok(handle)
    }

    /// Describe a relation on the metadata session of `db`, plus its DDL (a DDL failure does not hide
    /// the structure).
    pub async fn describe(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
        schema: &str,
        table: &str,
        action: Option<&ActionTag>,
    ) -> Result<(saveslot_core::TableDescription, Result<String, CoreError>), CoreError> {
        let s = Self::session_for_in(this, cx, db, action).await?;
        let s = match action {
            Some(tag) => s.in_action(tag),
            None => s,
        };
        let d = s
            .step(t!("step-describe"))
            .describe_table(db, schema, table)
            .await?;
        let engine = s.info().engine;
        let ddl = s
            .step(t!("step-read-ddl"))
            .table_ddl(&d)
            .await
            .and_then(|ddl| match ddl {
                saveslot_pg::TableDdl::Text(text) => Ok(text),
                saveslot_pg::TableDdl::Model(read) => {
                    let model = saveslot_model::DatabaseModel {
                        name: db.to_owned(),
                        schemas: vec![*read],
                        shared: Vec::new(),
                    };
                    saveslot_schema::ddl_text(&model, engine, schema, table)
                        .map_err(|e| CoreError::Invalid(e.to_string()))
                }
            });
        Ok((d, ddl))
    }

    /// Remember whether the relation is editable, for the sidebar lock badge.
    pub fn record_row_identity(
        &mut self,
        d: &saveslot_core::TableDescription,
        cx: &mut Context<Self>,
    ) {
        let o = &d.object;
        if self.cache.set_row_identity(
            &o.database,
            &o.schema,
            &o.name,
            d.row_identity.is_editable(),
        ) {
            cx.notify();
        }
    }

    // ---- cache loading ---------------------------------------------------------------------

    fn spawn_load<F, Fut>(&mut self, cx: &mut Context<Self>, f: F)
    where
        F: FnOnce(WeakEntity<Self>, AsyncApp) -> Fut + 'static,
        Fut: std::future::Future<Output = ()> + 'static,
    {
        self.load_tasks.retain(|t| !t.is_ready());
        let task = cx.spawn(async move |this, cx| f(this, cx.clone()).await);
        self.load_tasks.push(task);
    }

    fn failure_text(e: &CoreError) -> String {
        match e {
            CoreError::Db(d) => d.message.clone(),
            other => {
                let (title, hint, details) = describe_failure(other, None);
                if details.is_empty() {
                    format!("{title}. {hint}")
                } else {
                    format!("{title}: {details}")
                }
            }
        }
    }

    /// Load the database list (no-op unless unloaded/stale or `force`).
    pub fn load_databases(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.cache.databases.is_loading()
            || !(force
                || self.cache.databases.needs_load()
                || matches!(self.cache.databases, Load::Unloaded))
        {
            return;
        }
        self.cache.databases = Load::Loading;
        let primary = self.primary_database();
        let tag = self
            .pending_list_action
            .take()
            .unwrap_or_else(|| ActionTag::new(t!("action-list-databases")));
        self.spawn_load(cx, move |this, mut cx| async move {
            let res = match Self::session_in(&this, &mut cx, &primary, &tag).await {
                Ok(s) => s.step(t!("step-list-databases")).list_databases().await,
                Err(e) => Err(e),
            };
            this.update(&mut cx, |t, cx| {
                t.cache.databases = match res {
                    Ok(v) => Load::loaded(v),
                    Err(e) => Load::Failed(Self::failure_text(&e)),
                };
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    /// `DdlExecuted { database, schemas }` (emitted by `QueryTab`): what the statement touched may
    /// be stale. With the schemas known only those are marked; without them the whole database is.
    pub fn ddl_executed(&mut self, db: &str, schemas: Option<&[String]>, cx: &mut Context<Self>) {
        match schemas {
            Some(schemas) => schemas
                .iter()
                .for_each(|s| self.cache.mark_schema_stale(db, s)),
            None => self.cache.mark_database_stale(db),
        }
        // Only schemas whose fingerprint changed are read again, so this is cheap.
        if self.models.contains_key(db) {
            self.load_model(db, true, cx);
        }
        cx.notify();
    }

    /// `RowsChanged { table }` (Phase 6): only the row estimate is affected.
    pub fn rows_changed(&mut self, db: &str, schema: &str, cx: &mut Context<Self>) {
        self.cache.mark_estimate_stale(db, schema);
        cx.notify();
    }
}
