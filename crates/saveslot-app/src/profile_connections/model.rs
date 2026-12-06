//! The object model of each database a profile has opened (phase 10.6/10.7): loaded from the local
//! cache first, so the explorer is browsable before the server answers (and offline), then brought
//! up to date by the introspection pipeline, which only re-reads schemas whose fingerprint changed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{AppContext as _, Context, Task};
use saveslot_core::{CoreError, dialect_for};
use saveslot_model::{DatabaseModel, ModelIndex};
use saveslot_pg::{PipelineOptions, Progress};
use saveslot_store::ModelStore;

use super::{ProfileConnections, ProfileEvent};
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

fn unix_now() -> u64 {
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

    /// Stop every running introspection (the connection is going away).
    pub fn cancel_models(&mut self) {
        for m in self.models.values() {
            m.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Load `db`'s model: from the cache if there is none in memory yet, then from the server.
    /// `force` re-reads even a ready model (the schemas whose fingerprint is unchanged are kept).
    pub fn load_model(&mut self, db: &str, force: bool, cx: &mut Context<Self>) {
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
        state.stale_error = None;
        let cancel = state.cancel.clone();
        let prior = state.model.clone();
        let db_name = db.to_owned();
        let db = db_name.clone();
        let profile_id = self.profile.id.to_string();
        let options = PipelineOptions {
            visibility: self.profile.visibility.clone(),
            include_system_schemas: self.include_system_schemas,
            ..PipelineOptions::default()
        };
        let store = ModelStore::new(cx.global::<AppState>().db.clone());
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
                    have_model = true;
                    prior = Some(model);
                }
            }
            let session = match ProfileConnections::session_for(&this, cx, &db).await {
                Ok(s) => s,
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

    fn set_model(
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
                cx.emit(ProfileEvent::Notice(
                    format!("Showing the saved schema of {db}: {text}").into(),
                ));
            } else {
                s.phase = ModelPhase::Failed(text);
            }
        }
        cx.notify();
    }
}
