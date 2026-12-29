//! The object model of each database a profile has opened (phase 10.6/10.7): loaded from the local
//! cache first, so the explorer is browsable before the server answers (and offline), then brought
//! up to date by the introspection pipeline, which only re-reads schemas whose fingerprint changed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{AppContext as _, AsyncApp, Context, Task, WeakEntity};
use saveslot_core::timing::ActionTag;
use saveslot_core::{Capabilities, CoreError, dialect_for, is_system_schema};
use saveslot_model::{DatabaseModel, JobAction, JobInfo, Level, ModelIndex, RelationStats};
use saveslot_pg::{PipelineOptions, Progress, SessionHandle};
use saveslot_store::ModelStore;

use super::{ProfileConnections, ProfileEvent};
use crate::i18n::t;
use crate::state::AppState;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ModelPhase {
    #[default]
    Unloaded,
    /// Nothing to show yet: no cache and the first read is running.
    Loading,
    /// A model is available (it may be refreshing in the background, see `progress`).
    Ready,
    Failed(String),
}

#[derive(Default)]
pub struct DbModelState {
    pub phase: ModelPhase,
    pub model: Option<Arc<DatabaseModel>>,
    pub index: Option<Arc<ModelIndex>>,
    /// "schema 12/40" while the pipeline runs.
    pub progress: Option<String>,
    /// The last refresh failed but an older model is still shown.
    pub stale_error: Option<String>,
    cancel: Arc<AtomicBool>,
    task: Option<Task<()>>,
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl ProfileConnections {
    /// The source text the model holds for an object (view, routine and trigger bodies); tables
    /// have none and are described on demand.
    pub fn object_source(&self, db: &str, id: &saveslot_model::ObjectId) -> Option<String> {
        let st = self.models.get(db)?;
        let (model, index) = (st.model.as_ref()?, st.index.as_ref()?);
        index.get(model, id)?.source().map(str::to_owned)
    }

    /// The source text of one object, read now from the server: for an object whose schema was
    /// read below `Sources`, so the model holds no text. `None` when the object has none.
    pub async fn read_object_source(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
        schema: &str,
        id: &saveslot_model::ObjectId,
        action: &ActionTag,
    ) -> Result<Option<String>, CoreError> {
        let s = Self::session_in(this, cx, db, action).await?;
        s.object_source(schema, id).await
    }

    /// Sizes and the row estimate of a relation, read now (they change with every write, so they
    /// are never cached). A part the engine cannot tell is `None`.
    pub async fn relation_info(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
        schema: &str,
        name: &str,
        action: &ActionTag,
    ) -> Result<(RelationStats, Option<i64>), CoreError> {
        let s = Self::session_in(this, cx, db, action).await?;
        let stats = s.relation_stats(schema, name).await?;
        let estimate = s.estimate_rows(schema, name).await.ok().flatten();
        Ok((stats, estimate))
    }

    /// Run one statement on the metadata session of `db` (the explorer's own edits: comments,
    /// job control). A statement error comes back as its text, with the SQLSTATE.
    pub async fn run_statement(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
        sql: &str,
    ) -> Result<(), String> {
        let tag = ActionTag::new(t!("action-run-change"));
        let s = Self::session_in(this, cx, db, &tag)
            .await
            .map_err(|e| crate::grid::error_text(&e))?;
        match s
            .execute(sql, saveslot_core::ExecOptions::default())
            .await
            .map_err(|e| crate::grid::error_text(&e))?
            .outcome
        {
            saveslot_core::StatementOutcome::Error(e) => {
                Err(format!("{} (SQLSTATE {})", e.message, e.sqlstate))
            }
            _ => Ok(()),
        }
    }

    /// Every non-system schema of `db`, read now with its dependencies, for the drop preview
    /// (ADR-059 §5: the cached model may hold only some schemas). Also returns the session the
    /// change will run on.
    pub async fn read_for_drop(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
        action: &ActionTag,
    ) -> Result<(SessionHandle, DatabaseModel), CoreError> {
        let s = Self::session_in(this, cx, db, action).await?;
        // Without recorded dependencies the views' text is what is searched.
        let level = if s.info().capabilities.contains(Capabilities::DROP_CASCADE) {
            Level::Structure
        } else {
            Level::Sources
        };
        let now = unix_now();
        let mut model = DatabaseModel {
            name: db.to_owned(),
            schemas: Vec::new(),
            shared: Vec::new(),
        };
        for schema in s.list_schemas().await? {
            if !is_system_schema(&schema.name) {
                model
                    .schemas
                    .push(s.introspect_schema(&schema.name, level, now).await?);
            }
        }
        Ok((s, model))
    }

    /// One schema of `db` as it is now, down to view and trigger text: what the table dialog
    /// fills its form from and checks before running.
    pub async fn read_table_schema(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
        schema: &str,
        action: &ActionTag,
    ) -> Result<(SessionHandle, saveslot_model::SchemaModel), CoreError> {
        let s = Self::session_in(this, cx, db, action).await?;
        let mut read = s
            .introspect_schema(schema, Level::Sources, unix_now())
            .await?;
        s.read_create_details(&mut read).await?;
        Ok((s, read))
    }

    fn overrides_key(&self) -> String {
        format!("levels:{}", self.profile.id)
    }

    /// The saved per-schema levels of this profile (a JSON list in `saveslot.db`).
    pub(super) fn load_level_overrides(&mut self, cx: &mut Context<Self>) {
        let json = cx.global::<AppState>().db.kv_get(&self.overrides_key());
        if let Some(list) =
            json.and_then(|j| serde_json::from_str::<Vec<(String, String, Level)>>(&j).ok())
        {
            self.level_overrides = list.into_iter().map(|(d, s, l)| ((d, s), l)).collect();
        }
    }

    fn overrides_for(&self, db: &str) -> std::collections::HashMap<String, Level> {
        self.level_overrides
            .iter()
            .filter(|((d, _), _)| d == db)
            .map(|((_, s), l)| (s.clone(), *l))
            .collect()
    }

    pub fn schema_level(&self, db: &str, schema: &str) -> Option<Level> {
        self.level_overrides
            .get(&(db.to_owned(), schema.to_owned()))
            .copied()
    }

    /// Read `schema` at `level` from now on (`None` returns to the default by object count), and
    /// read it again if the stored model is not deep enough.
    pub fn set_schema_level(
        &mut self,
        db: &str,
        schema: &str,
        level: Option<Level>,
        cx: &mut Context<Self>,
    ) {
        let key = (db.to_owned(), schema.to_owned());
        match level {
            Some(l) => self.level_overrides.insert(key, l),
            None => self.level_overrides.remove(&key),
        };
        let mut list: Vec<(&String, &String, Level)> = self
            .level_overrides
            .iter()
            .map(|((d, s), l)| (d, s, *l))
            .collect();
        list.sort();
        if let Ok(json) = serde_json::to_string(&list)
            && let Err(e) = cx
                .global::<AppState>()
                .db
                .kv_set(&self.overrides_key(), &json)
        {
            tracing::warn!("schema levels could not be saved: {e}");
        }
        self.load_model(db, true, cx);
    }

    /// The server's jobs, read now.
    pub async fn list_jobs(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
    ) -> Result<Vec<JobInfo>, CoreError> {
        let tag = ActionTag::new(t!("action-list-jobs"));
        Self::session_in(this, cx, db, &tag)
            .await?
            .list_jobs()
            .await
    }

    /// Pause, resume or cancel a job.
    pub async fn control_job(
        this: &WeakEntity<Self>,
        cx: &mut AsyncApp,
        db: &str,
        id: &str,
        action: JobAction,
    ) -> Result<(), CoreError> {
        let tag = ActionTag::new(t!("action-control-job"));
        Self::session_in(this, cx, db, &tag)
            .await?
            .control_job(id, action)
            .await
    }

    /// Include (or drop) the engine's own schemas in every model; loaded models are refreshed, and
    /// only the schemas that are new to them are read.
    pub fn set_include_system_schemas(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.include_system_schemas == on {
            return;
        }
        self.include_system_schemas = on;
        let loaded: Vec<String> = self.models.keys().cloned().collect();
        for db in loaded {
            self.load_model(&db, true, cx);
        }
    }

    /// Every minute, count towards the user's interval and re-check the loaded models when it is
    /// up. Only schemas whose fingerprint changed are read again, so a check is cheap.
    pub(super) fn start_refresh_timer(&mut self, cx: &mut Context<Self>) {
        self.refresh_task = Some(cx.spawn(async move |this, cx| {
            let mut waited = 0u64;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(60))
                    .await;
                let alive = this.update(cx, |t, cx| {
                    let minutes = cx
                        .global::<AppState>()
                        .settings
                        .user
                        .connections
                        .schema_refresh_minutes;
                    waited += 1;
                    if minutes == 0 {
                        waited = 0;
                    } else if waited >= minutes {
                        waited = 0;
                        if !t.lost && !t.reconnecting {
                            let loaded: Vec<String> = t.models.keys().cloned().collect();
                            for db in loaded {
                                t.load_model_as(&db, true, LoadAs::Background, cx);
                            }
                        }
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Stop every running introspection (the connection is going away).
    pub fn cancel_models(&mut self) {
        for m in self.models.values() {
            m.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Load `db`'s model: from the cache if there is none in memory yet, then from the server.
    /// `force` re-reads even a ready model (the schemas whose fingerprint is unchanged are kept).
    pub fn load_model(&mut self, db: &str, force: bool, cx: &mut Context<Self>) {
        self.load_model_as(db, force, LoadAs::User(None), cx);
    }

    /// [`load_model`](Self::load_model) as a step of `tag` (a reconnect).
    pub(crate) fn load_model_in(
        &mut self,
        db: &str,
        force: bool,
        tag: ActionTag,
        cx: &mut Context<Self>,
    ) {
        self.load_model_as(db, force, LoadAs::User(Some(tag)), cx);
    }

    /// As [`load_model`](Self::load_model). A user's load is an action of its own unless it is
    /// part of one (ADR-080); the timed re-check is background work (ADR-079).
    fn load_model_as(&mut self, db: &str, force: bool, how: LoadAs, cx: &mut Context<Self>) {
        // A folder's structure is read from its files, not from a server.
        if !self.runs_statements() {
            return self.load_folder(force, cx);
        }
        let state = self.models.entry(db.to_owned()).or_default();
        let running = state.progress.is_some() || state.phase == ModelPhase::Loading;
        // A failed load is retried only on request (`force`): the explorer observes this entity, so
        // retrying here would loop on a dead session.
        let settled = matches!(state.phase, ModelPhase::Ready | ModelPhase::Failed(_));
        if running || (settled && !force) {
            return;
        }
        if state.model.is_none() {
            state.phase = ModelPhase::Loading;
        }
        state.cancel = Arc::new(AtomicBool::new(false));
        state.progress = Some("Reading…".into());
        let tag = match how {
            LoadAs::Background => None,
            LoadAs::User(tag) => Some(tag.or_else(|| self.pending_action.take()).unwrap_or_else(
                || ActionTag::new(t!("action-load-objects", target = db.to_owned())),
            )),
        };
        let state = self.models.entry(db.to_owned()).or_default();
        state.stale_error = None;
        let cancel = state.cancel.clone();
        let prior = state.model.clone();
        let db_name = db.to_owned();
        let db = db_name.clone();
        let profile_id = self.profile.id.to_string();
        let options = PipelineOptions {
            visibility: self.profile.visibility.clone(),
            include_system_schemas: self.include_system_schemas,
            level_overrides: self.overrides_for(&db_name),
            ..PipelineOptions::default()
        };
        let store = ModelStore::new(cx.global::<AppState>().db.clone());
        let started = std::time::Instant::now();
        let task = cx.spawn(async move |this, cx| {
            let mut have_model = prior.is_some();
            let mut prior = prior;
            if prior.is_none() {
                let (st, pid, d) = (store.clone(), profile_id.clone(), db.clone());
                let cached = cx
                    .background_spawn(async move { st.load_database(&pid, &d) })
                    .await;
                if let Ok(Some(m)) = cached
                    && let Ok(engine) = this.update(cx, |t, _| t.session.info().engine)
                {
                    let model = Arc::new(m);
                    let m2 = model.clone();
                    let index = cx
                        .background_spawn(
                            async move { ModelIndex::build(&m2, dialect_for(engine)) },
                        )
                        .await;
                    this.update(cx, |t, cx| {
                        t.set_model(&db, model.clone(), Arc::new(index), cx)
                    })
                    .ok();
                    crate::perf::since("saved_tree", started);
                    have_model = true;
                    prior = Some(model);
                }
            }
            let session =
                match ProfileConnections::session_for_in(&this, cx, &db, tag.as_ref()).await {
                    Ok(s) => match &tag {
                        Some(tag) => s.in_action(tag),
                        None => s.background(),
                    },
                    Err(e) => {
                        this.update(cx, |t, cx| t.model_failed(&db, &e, have_model, cx))
                            .ok();
                        return;
                    }
                };
            let engine = session.info().engine;
            let weak = this.clone();
            let mut async_cx = cx.clone();
            let db_for_progress = db.clone();
            let mut on_progress = move |p: Progress| {
                let text = format!("Reading schema {}/{}: {}", p.index, p.total, p.schema);
                weak.update(&mut async_cx, |t, cx| {
                    if let Some(m) = t.models.get_mut(&db_for_progress) {
                        m.progress = Some(text);
                    }
                    cx.notify();
                })
                .ok();
            };
            let res = session
                .step(t!("step-load-objects"))
                .introspect_database(
                    &db,
                    prior.as_deref(),
                    &options,
                    unix_now(),
                    &cancel,
                    &mut on_progress,
                )
                .await;
            match res {
                Ok(done) => {
                    let model = Arc::new(done.database);
                    let (st, pid, saved) = (store, profile_id, model.clone());
                    cx.background_spawn(async move {
                        if let Err(e) = st.save_database(&pid, &saved) {
                            tracing::warn!("the object model could not be cached: {e}");
                        }
                    })
                    .detach();
                    let m2 = model.clone();
                    let index = cx
                        .background_spawn(
                            async move { ModelIndex::build(&m2, dialect_for(engine)) },
                        )
                        .await;
                    this.update(cx, |t, cx| {
                        if let Some(s) = t.models.get_mut(&db) {
                            s.model = Some(model);
                            s.index = Some(Arc::new(index));
                            s.phase = ModelPhase::Ready;
                            s.progress = None;
                        }
                        cx.notify();
                    })
                    .ok();
                    crate::perf::since("tree_load", started);
                }
                Err(CoreError::Cancelled) => {
                    this.update(cx, |t, cx| {
                        if let Some(s) = t.models.get_mut(&db) {
                            s.progress = None;
                            if s.model.is_none() {
                                s.phase = ModelPhase::Unloaded;
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                }
                Err(e) => {
                    this.update(cx, |t, cx| t.model_failed(&db, &e, have_model, cx))
                        .ok();
                }
            }
        });
        if let Some(s) = self.models.get_mut(&db_name) {
            s.task = Some(task);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn set_model_for_test(&mut self, db: &str, model: DatabaseModel, cx: &mut Context<Self>) {
        let index = ModelIndex::build(&model, dialect_for(self.session.info().engine));
        self.models.entry(db.to_string()).or_default();
        self.set_model(db, Arc::new(model), Arc::new(index), cx);
    }

    pub(super) fn set_model(
        &mut self,
        db: &str,
        model: Arc<DatabaseModel>,
        index: Arc<ModelIndex>,
        cx: &mut Context<Self>,
    ) {
        if let Some(s) = self.models.get_mut(db) {
            s.model = Some(model);
            s.index = Some(index);
            s.phase = ModelPhase::Ready;
        }
        cx.notify();
    }

    fn model_failed(&mut self, db: &str, e: &CoreError, have_model: bool, cx: &mut Context<Self>) {
        let text = Self::failure_text(e);
        if let Some(s) = self.models.get_mut(db) {
            s.progress = None;
            if have_model && s.model.is_some() {
                s.stale_error = Some(text.clone());
                cx.emit(ProfileEvent::Notice {
                    title: t!("objects-not-refreshed").into(),
                    text: format!("Showing the saved schema of {db}: {text}").into(),
                });
            } else {
                s.phase = ModelPhase::Failed(text);
            }
        }
        cx.notify();
    }
}

/// Who asked for an object load.
enum LoadAs {
    /// The user, possibly as part of a larger action.
    User(Option<ActionTag>),
    /// The timed re-check.
    Background,
}
