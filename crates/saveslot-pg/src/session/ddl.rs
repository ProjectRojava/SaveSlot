//! DDL folder sessions: the same [`SessionHandle`] with no server behind it. Questions about
//! structure are answered from the model the app hands over ([`SessionHandle::set_structure`]);
//! everything else is refused, whatever the UI offers. The profile's host, proxy, TLS settings and
//! password are never used.
//!
//! The dialect is only how the files are written. `is_embedded` and `is_mysql_family` are false here,
//! so a read without an answer of its own ends in a query, which the actor refuses.

use std::sync::atomic::AtomicU8;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use saveslot_core::{
    ApplyError, Capabilities, ConnectionProfile, CoreError, DatabaseInfo, DbError, ExecResult,
    RelationInfo, SchemaError, SchemaInfo, ServerInfo, StatementOutcome, StreamEvent, TlsState,
    TxStatus, nothing_runs_here,
};
use saveslot_model::{Body, DatabaseModel, SchemaModel, relation_kind_of};
use tokio::sync::{mpsc, watch};

use super::{Canceller, Command, Envelope, SessionHandle, SessionState};
use crate::DriverRuntime;

/// What a DDL folder's handles share.
#[derive(Clone)]
pub(super) struct Folder {
    /// The profile's name, for the refusal.
    name: Arc<str>,
    structure: Arc<RwLock<Arc<DatabaseModel>>>,
}

/// `0A000` is `feature_not_supported`.
fn refusal(name: &str) -> DbError {
    DbError {
        sqlstate: "0A000".into(),
        severity: "ERROR".into(),
        message: nothing_runs_here(name),
        detail: None,
        hint: None,
        position: None,
        context: None,
    }
}

impl SessionHandle {
    /// Check that the profile's folder is there and start the session. Its files are not read
    /// here: the structure is empty until [`set_structure`](Self::set_structure).
    pub(super) async fn connect_ddl(
        rt: &DriverRuntime,
        profile: &ConnectionProfile,
    ) -> Result<Self, CoreError> {
        let checked = profile.clone();
        // Looking at the folder can block (a network drive), so it is not done on the caller's
        // thread.
        rt.handle()
            .spawn_blocking(move || checked.validate())
            .await
            .map_err(|_| CoreError::Cancelled)??;
        let name: Arc<str> = Arc::from(profile.name.as_str());
        let info = Arc::new(ServerInfo {
            engine: profile.engine,
            capabilities: Capabilities::ddl_folder(profile.engine),
            version_string: String::new(),
            server_version: String::new(),
            current_user: String::new(),
            current_database: profile.database.clone(),
            tls: TlsState::Off,
            read_only: true,
            mysql: None,
        });
        let structure = Arc::new(DatabaseModel {
            name: profile.database.clone(),
            schemas: Vec::new(),
            shared: Vec::new(),
        });
        let (tx, rx) = mpsc::channel::<Envelope>(16);
        let (state_tx, state) = watch::channel(SessionState::Idle);
        rt.spawn(serve(name.clone(), rx, state_tx));
        Ok(Self {
            tx,
            cancel: Canceller::NothingRuns,
            state,
            info,
            tx_status: Arc::new(AtomicU8::new(TxStatus::Idle.to_u8())),
            cancels: Default::default(),
            timing: Default::default(),
            folder: Some(Folder {
                name,
                structure: Arc::new(RwLock::new(structure)),
            }),
        })
    }

    /// Replace the structure a DDL folder session answers from, for every clone of this handle.
    /// Does nothing on a session with a server.
    pub fn set_structure(&self, model: Arc<DatabaseModel>) {
        if let Some(folder) = &self.folder {
            // The old model may be large: it is dropped after the lock is released.
            let old = std::mem::replace(
                &mut *folder
                    .structure
                    .write()
                    .unwrap_or_else(PoisonError::into_inner),
                model,
            );
            drop(old);
        }
    }

    /// This handle over the structure as it is now: a later
    /// [`set_structure`](Self::set_structure) does not reach it. The same handle for a session
    /// with a server.
    pub(crate) fn with_structure_as_it_is(mut self) -> Self {
        if let Some(now) = self.structure()
            && let Some(folder) = &mut self.folder
        {
            folder.structure = Arc::new(RwLock::new(now));
        }
        self
    }

    /// Whether this session is a folder of DDL files, with no server behind it.
    pub(crate) fn is_ddl_folder(&self) -> bool {
        self.folder.is_some()
    }

    /// The structure of a DDL folder; `None` for a session with a server.
    pub(crate) fn structure(&self) -> Option<Arc<DatabaseModel>> {
        let folder = self.folder.as_ref()?;
        Some(
            folder
                .structure
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        )
    }

    /// The refusal of a DDL folder, for calls that would otherwise fail for another reason (or do
    /// something) before their command reaches the actor.
    pub fn check_runs_statements(&self) -> Result<(), CoreError> {
        match &self.folder {
            Some(folder) => Err(refusal(&folder.name).into()),
            None => Ok(()),
        }
    }

    /// [`check_runs_statements`](Self::check_runs_statements) as text, for errors of other types.
    pub(super) fn why_nothing_runs(&self) -> Option<String> {
        self.folder.as_ref().map(|f| nothing_runs_here(&f.name))
    }

    /// The one database of a DDL folder. It is never a system one, even when it is called
    /// `postgres`.
    pub(crate) fn folder_database(&self) -> DatabaseInfo {
        DatabaseInfo {
            name: self.info().current_database.clone(),
            owner: None,
            comment: None,
            is_system: false,
        }
    }

    pub(crate) fn folder_schemas(&self, structure: &DatabaseModel) -> Vec<SchemaInfo> {
        let dialect = self.info().dialect();
        structure
            .schemas
            .iter()
            .map(|s| SchemaInfo {
                is_system: dialect.is_system_schema(&s.name),
                owner: s.owner.clone(),
                name: s.name.clone(),
            })
            .collect()
    }
}

/// The schema of a DDL folder's structure called `name`.
pub(crate) fn schema_named<'a>(
    structure: &'a DatabaseModel,
    name: &str,
) -> Result<&'a SchemaModel, CoreError> {
    structure
        .schema(name)
        .ok_or_else(|| CoreError::Invalid(format!("no schema named {name}")))
}

/// The tables, views and other relations of a schema, as the live engines list them.
pub(crate) fn relations(schema: &SchemaModel) -> Vec<RelationInfo> {
    schema
        .objects
        .iter()
        .filter_map(|o| {
            let parent = match &o.body {
                Body::Table(t) => t.partition.as_ref().and_then(|p| p.parent.clone()),
                _ => None,
            };
            Some(RelationInfo {
                name: o.meta.name.clone(),
                kind: relation_kind_of(o.meta.kind)?,
                parent,
                estimated_rows: None,
                comment: o.meta.comment.clone(),
                has_row_identity: None,
            })
        })
        .collect()
}

/// The actor: refuses every command until every handle is gone or `Close`. There is no `_` arm, so
/// a command added later has to be decided here. `_state` is held only for its end, which tells
/// watchers that the session is over.
async fn serve(
    name: Arc<str>,
    mut rx: mpsc::Receiver<Envelope>,
    _state: watch::Sender<SessionState>,
) {
    let refused = || CoreError::from(refusal(&name));
    while let Some(envelope) = rx.recv().await {
        // A reply that cannot be sent has a caller that went away.
        match envelope.open() {
            Command::Ping { reply } => {
                let _ = reply.send(Ok(Duration::ZERO));
            }
            Command::Query { reply, .. }
            | Command::Params { reply, .. }
            | Command::Sleep { reply, .. } => {
                let _ = reply.send(Err(refused()));
            }
            Command::Exec { reply, .. } => {
                let _ = reply.send(ExecResult {
                    outcome: StatementOutcome::Error(refusal(&name)),
                    elapsed: Duration::ZERO,
                    notices: Vec::new(),
                    tx: TxStatus::Idle,
                });
            }
            Command::Apply { reply, .. } => {
                let _ = reply.send(Err(ApplyError::Session(nothing_runs_here(&name))));
            }
            Command::RunSchema { reply, .. } => {
                let _ = reply.send(Err(SchemaError::Session(nothing_runs_here(&name))));
            }
            Command::Stream { out, .. } => {
                let _ = out.send(StreamEvent::Failed(refused())).await;
            }
            Command::Load { ready, .. } => {
                let _ = ready.send(Err(refused()));
            }
            // Dropping the job drops its reply; `on_embedded` and `on_mysql` refuse before this.
            Command::Embedded(_) | Command::Sqlite(_) | Command::MySql(_) => {}
            Command::Close => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Debug;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use saveslot_core::data_search::{ExtraTypes, SearchMode, SearchSpec};
    use saveslot_core::load::{LoadColumn, LoadSpec, LoadTarget};
    use saveslot_core::{
        ApplyError, ApplyOptions, Binds, Capabilities, ConnectionProfile, CoreError, DdlSettings,
        Dir, EditPlan, EngineKind, ExecOptions, KeyColumn, ObjectRef, PageRequest, RelationKind,
        RelationRef, RowIdentity, SchemaError, SchemaStatement, Secret, Seek, StatementOutcome,
        StreamEvent, TableColumn, TableDescription, TlsMode, TlsState, Transport, TxStatus,
    };
    use saveslot_model::{
        Body, DatabaseModel, JobAction, Level, Object, ObjectId, ObjectKind, Partition,
        SchemaModel, TableBody, ViewBody,
    };
    use tokio::sync::{mpsc, oneshot};

    use super::super::{Command, SessionHandle, SessionState};
    use crate::tools::{ToolCommand, run_tool};
    use crate::{DriverRuntime, PipelineOptions, TableDdl};

    const REFUSAL: &str = "Shop schema is a folder of DDL files, so nothing runs here.";

    fn runtime() -> DriverRuntime {
        DriverRuntime::new(1).expect("a runtime")
    }

    /// Named `Shop schema` over the database name `shop`, as after a rename.
    fn profile(folder: &tempfile::TempDir, dialect: EngineKind) -> ConnectionProfile {
        let mut p = ConnectionProfile::ddl_folder(
            "Shop schema",
            dialect,
            DdlSettings {
                path: folder.path().to_owned(),
                schema: Some("a".into()),
                read_first: Vec::new(),
            },
        );
        p.database = "shop".into();
        p
    }

    fn open(rt: &DriverRuntime, dialect: EngineKind) -> SessionHandle {
        let folder = tempfile::tempdir().expect("a folder");
        rt.handle()
            .block_on(SessionHandle::connect(rt, &profile(&folder, dialect), None))
            .expect("a folder opens")
    }

    fn table(schema: &str, name: &str, parent: Option<&str>) -> Object {
        let id = ObjectId::path(["table", schema, name]);
        let mut o = Object::named(id, name, ObjectKind::Table, Level::Sources);
        o.meta.comment = Some(format!("about {name}"));
        o.body = Body::Table(TableBody {
            partition: parent.map(|p| Partition {
                parent: Some((schema.to_owned(), p.to_owned())),
                ..Partition::default()
            }),
            ..TableBody::default()
        });
        o
    }

    fn view(schema: &str, name: &str) -> Object {
        let id = ObjectId::path(["view", schema, name]);
        let mut o = Object::named(id, name, ObjectKind::View, Level::Sources);
        o.body = Body::View(ViewBody {
            definition: Some("SELECT 1".into()),
            ..ViewBody::default()
        });
        o
    }

    /// Schemas `a` (table `t`, its partition `t_1`, view `v`, a sequence) and `b` (empty), and
    /// one object outside them.
    fn shop() -> Arc<DatabaseModel> {
        let mut a = SchemaModel::new("a", Level::Sources);
        let sequence = ObjectId::path(["sequence", "a", "s"]);
        a.objects = vec![
            table("a", "t", None),
            table("a", "t_1", Some("t")),
            view("a", "v"),
            Object::named(sequence, "s", ObjectKind::Sequence, Level::Sources),
        ];
        let publication = ObjectId::path(["publication", "p"]);
        Arc::new(DatabaseModel {
            name: "shop".into(),
            schemas: vec![a, SchemaModel::new("b", Level::Sources)],
            shared: vec![Object::named(
                publication,
                "p",
                ObjectKind::Publication,
                Level::Sources,
            )],
        })
    }

    fn only_schema(name: &str) -> Arc<DatabaseModel> {
        Arc::new(DatabaseModel {
            name: "shop".into(),
            schemas: vec![SchemaModel::new(name, Level::Sources)],
            shared: Vec::new(),
        })
    }

    fn description(schema: &str, name: &str) -> TableDescription {
        TableDescription {
            object: ObjectRef {
                database: "shop".into(),
                schema: schema.into(),
                name: name.into(),
            },
            kind: RelationKind::Table,
            comment: None,
            columns: vec![],
            primary_key: None,
            unique_keys: vec![],
            foreign_keys: vec![],
            referenced_by: vec![],
            checks: vec![],
            indexes: vec![],
            partition: None,
            partition_of: None,
            view_definition: None,
            row_identity: RowIdentity::None {
                reason: String::new(),
            },
        }
    }

    fn load_spec() -> LoadSpec {
        LoadSpec {
            target: LoadTarget {
                schema: Some("a".into()),
                table: "t".into(),
                columns: vec![LoadColumn {
                    name: "id".into(),
                    type_name: "int".into(),
                }],
            },
            creates: None,
            setup_sql: vec![],
            finish_sql: vec![],
            truncate: false,
            disable_triggers: false,
            commit_every: None,
        }
    }

    fn assert_refused<T: Debug>(what: &str, res: Result<T, CoreError>) {
        match res {
            Err(CoreError::Db(e)) => {
                assert_eq!(
                    (e.sqlstate.as_str(), e.message.as_str()),
                    ("0A000", REFUSAL)
                );
            }
            other => panic!("{what}: {other:?}"),
        }
    }

    #[test]
    fn a_folder_says_what_it_is() {
        let rt = runtime();
        for dialect in EngineKind::ALL {
            let s = open(&rt, dialect);
            let info = s.info();
            assert_eq!(info.engine, dialect);
            assert_eq!(info.capabilities, Capabilities::ddl_folder(dialect));
            assert_eq!(info.current_database, "shop");
            assert!(info.read_only);
            assert_eq!((info.server_version.as_str(), &info.mysql), ("", &None));
            assert_eq!(info.tls, TlsState::Off);
            assert_eq!(s.state(), SessionState::Idle);
        }
    }

    #[test]
    fn structure_is_answered_from_the_model() {
        let rt = runtime();
        for dialect in EngineKind::ALL {
            let s = open(&rt, dialect);
            rt.handle().block_on(async {
                assert!(s.list_schemas().await.unwrap().is_empty(), "before a read");
                let model = shop();
                s.set_structure(model.clone());

                let databases = s.list_databases().await.unwrap();
                let names: Vec<_> = databases.iter().map(|d| d.name.as_str()).collect();
                assert_eq!(names, ["shop"], "{dialect:?}");
                assert!(!databases[0].is_system);
                assert_eq!(s.tree_database(), "shop");
                assert_eq!(s.node_database("shop", "other"), "shop");

                let schemas = s.list_schemas().await.unwrap();
                let names: Vec<_> = schemas.iter().map(|s| s.name.as_str()).collect();
                assert_eq!(names, ["a", "b"]);

                let relations = s.list_relations("a").await.unwrap();
                let found: Vec<_> = relations
                    .iter()
                    .map(|r| (r.name.as_str(), r.kind, r.parent.clone()))
                    .collect();
                let parent = Some(("a".to_owned(), "t".to_owned()));
                assert_eq!(
                    found,
                    [
                        ("t", RelationKind::Table, None),
                        ("t_1", RelationKind::Table, parent),
                        ("v", RelationKind::View, None),
                    ]
                );
                assert_eq!(relations[0].comment.as_deref(), Some("about t"));

                let a = &model.schemas[0];
                for level in [Level::Names, Level::Structure, Level::Sources] {
                    assert_eq!(&s.introspect_schema("a", level, 7).await.unwrap(), a);
                }
                let form = s.read_table_form_schema("a", Some("t"), 7).await.unwrap();
                assert_eq!(&form, a);
                let mut detailed = form.clone();
                s.read_create_details(&mut detailed).await.unwrap();
                assert_eq!(&detailed, a);
                assert_eq!(s.introspect_shared(7).await.unwrap(), model.shared);

                let (t, v) = (&a.objects[0].meta.id, &a.objects[2].meta.id);
                assert_eq!(s.object_source("a", t).await.unwrap(), None);
                let source = s.object_source("a", v).await.unwrap();
                assert_eq!(source.as_deref(), Some("SELECT 1"));
                match s.table_ddl(&description("a", "t")).await.unwrap() {
                    TableDdl::Model(m) => assert_eq!(&*m, a),
                    TableDdl::Text(text) => panic!("{dialect:?}: {text}"),
                }
                assert_eq!(s.ping().await.unwrap(), Duration::ZERO);

                for unknown in [
                    s.introspect_schema("c", Level::Sources, 7).await.err(),
                    s.read_table_form_schema("c", None, 7).await.err(),
                    s.list_relations("c").await.err(),
                    s.object_source("c", v).await.err(),
                    s.table_ddl(&description("c", "t")).await.err(),
                ] {
                    let e = unknown.expect("an unknown schema").to_string();
                    assert!(e.contains("no schema named c"), "{e}");
                }

                s.clone()
                    .step("another handle")
                    .set_structure(only_schema("c"));
                let schemas = s.list_schemas().await.unwrap();
                assert_eq!(schemas.len(), 1);
                assert_eq!(schemas[0].name, "c");
            });
        }
    }

    #[test]
    fn a_database_read_follows_the_structure() {
        let rt = runtime();
        for dialect in EngineKind::ALL {
            let s = open(&rt, dialect);
            rt.handle().block_on(async {
                let (options, never) = (PipelineOptions::default(), Default::default());
                let mut progress = |_| {};
                let model = shop();
                s.set_structure(model.clone());
                let first = s
                    .introspect_database("shop", None, &options, 1, &never, &mut progress)
                    .await
                    .unwrap();
                assert_eq!(first.database, *model, "{dialect:?}");

                // The same schema names, so only the content can tell them apart.
                let mut changed = (*model).clone();
                changed.schemas[0].objects.pop();
                s.set_structure(Arc::new(changed.clone()));
                let prior = Some(&first.database);
                let second = s
                    .introspect_database("shop", prior, &options, 2, &never, &mut progress)
                    .await
                    .unwrap();
                assert_eq!(second.database, changed, "{dialect:?}");
            });
        }
    }

    /// The files can change while the app reads a database's model schema by schema.
    #[test]
    fn a_database_read_is_of_one_structure() {
        let rt = runtime();
        let s = open(&rt, EngineKind::Postgres);
        let before = shop();
        // The same schemas, so that a mixed read would not fail but be wrong.
        let mut after = (*before).clone();
        after.schemas[0].objects.pop();
        after.schemas[1].objects.push(table("b", "new", None));
        after.shared.clear();
        s.set_structure(before.clone());
        let other = s.clone();
        let mut change = |p: crate::Progress| {
            if p.index == 1 {
                other.set_structure(Arc::new(after.clone()));
            }
        };
        let (options, never) = (PipelineOptions::default(), Default::default());
        let read = rt
            .handle()
            .block_on(s.introspect_database("shop", None, &options, 1, &never, &mut change))
            .unwrap();
        assert_eq!(read.database, *before);
        assert_eq!(
            s.structure().as_deref(),
            Some(&after),
            "the next read sees it"
        );
    }

    /// Every public call that would reach a server.
    async fn assert_everything_is_refused(rt: &DriverRuntime, s: &SessionHandle) {
        let sql = "DELETE FROM a.t";
        assert_refused("query", s.query(sql, 1).await);
        let limit = Some(Duration::from_secs(1));
        assert_refused("query_timeout", s.query_timeout(sql, 1, limit).await);
        assert_refused("query_params", s.query_params(sql, vec!["1".into()]).await);
        assert_refused("sleep", s.sleep(Duration::from_secs(60)).await);

        for done in [
            s.execute(sql, ExecOptions::default()).await,
            s.execute("BEGIN", ExecOptions::default()).await,
            s.execute_bound(sql, Binds::default(), ExecOptions::default())
                .await,
        ] {
            let done = done.expect("a result that holds the refusal");
            match done.outcome {
                StatementOutcome::Error(e) => {
                    assert_eq!(
                        (e.sqlstate.as_str(), e.message.as_str()),
                        ("0A000", REFUSAL)
                    );
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(done.tx, TxStatus::Idle);
            assert_eq!(s.tx_status(), TxStatus::Idle);
        }

        let plan = EditPlan {
            statements: vec![],
            engine: s.info().engine,
        };
        let applied = s.apply(plan, ApplyOptions::default()).await;
        assert_eq!(applied.unwrap_err(), ApplyError::Session(REFUSAL.into()));
        let statements = vec![SchemaStatement::new("DROP TABLE a.t", "a.t")];
        match s.run_schema(statements).await {
            Err(SchemaError::Session(why)) => assert_eq!(why, REFUSAL),
            other => panic!("{other:?}"),
        }
        assert_refused("load", s.load(load_spec()).await.map(|_| ()));
        let mut rows = s.stream(sql, vec![], 10, false).await.expect("a stream");
        match rows.next().await {
            StreamEvent::Failed(e) => assert_refused("stream", Err::<(), _>(e)),
            other => panic!("{other:?}"),
        }

        // Reads of what only a server knows.
        assert_refused("describe_table", s.describe_table("shop", "a", "t").await);
        assert_refused("table_columns", s.table_columns("a", "t").await);
        assert_refused("estimate_rows", s.estimate_rows("a", "t").await);
        assert_refused("relation_stats", s.relation_stats("a", "t").await);
        assert_refused("enum_labels", s.enum_labels(1).await);
        assert_refused("origin_table", s.origin_table(1).await);
        assert_refused("schema_fingerprint", s.schema_fingerprint("a").await);
        let page = PageRequest {
            table: RelationRef {
                database: "shop".into(),
                schema: "a".into(),
                name: "t".into(),
                kind: RelationKind::Table,
            },
            columns: vec!["id".into()],
            computed: vec![],
            order: vec![],
            default_order: vec!["id".into()],
            filter: None,
            value_filters: vec![],
            limit: 10,
            offset: 0,
        };
        let meta = [TableColumn {
            name: "id".into(),
            type_name: "int".into(),
            type_oid: 23,
            hidden: false,
            pk_position: Some(1),
            not_null: true,
        }];
        let keys = [KeyColumn {
            name: "id".into(),
            type_name: "int".into(),
            dir: Dir::Asc,
            nullable: false,
        }];
        assert_refused("fetch_page", s.fetch_page(&page, &meta).await);
        let last = s.fetch_keyset_page(&page, &keys, &Seek::End, &meta).await;
        assert_refused("fetch_keyset_page", last);
        assert_refused("count_exact", s.count_exact(&page.table, &None, &[]).await);

        // Administration.
        assert_refused("list_activity", s.list_activity().await);
        assert_refused("list_blocking", s.list_blocking().await);
        assert_refused("signal_session", s.signal_session("1", true).await);
        assert_refused("list_settings", s.list_settings().await);
        assert_refused("top_statements", s.top_statements().await);
        assert_refused("role_overview", s.role_overview().await);
        assert_refused("list_roles", s.list_roles().await);
        assert_refused("roles", s.roles().await);
        assert_refused("available_extensions", s.available_extensions().await);
        let allowed = s.effective_table_privileges("r", "a", "t").await;
        assert_refused("effective_table_privileges", allowed);
        assert_refused("object_grants", s.object_grants("a", Some("t"), true).await);
        assert_refused("schema_grant_form", s.schema_grant_form("a").await);
        assert_refused("has_unique_index", s.has_unique_index("a", "t").await);
        assert_refused("list_default_privileges", s.list_default_privileges().await);
        assert_refused("set_role_password", s.set_role_password("r", "x").await);
        assert_refused("list_jobs", s.list_jobs().await);
        assert_refused("control_job", s.control_job("1", JobAction::Cancel).await);

        // A SQLite dialect has no file either.
        let file = PathBuf::from("backup.db");
        let backup = s.sqlite_backup(file.clone(), Arc::default()).await;
        assert_refused("sqlite_backup", backup);
        assert_refused("sqlite_restore", s.sqlite_restore(file).await);

        let progress = crate::search::SearchProgress::default();
        let spec = SearchSpec {
            text: "x".into(),
            mode: SearchMode::Contains,
            case_sensitive: false,
            types: ExtraTypes::default(),
            max_per_table: 1,
        };
        let (sessions, tables) = ([s.clone()], vec![("a".into(), "t".into())]);
        crate::search::search_tables(&sessions, "shop", tables, &spec, &progress)
            .await
            .expect("a search reports by table");
        let hits = progress.take();
        assert_eq!(hits.len(), 1);
        let why = hits[0].error.as_deref().unwrap_or_default();
        assert!(why.contains(REFUSAL), "{why}");

        s.cancel(rt).await.expect("nothing to cancel");
        crate::search::cancel_search(rt, &sessions, &progress).await;
        assert_eq!(s.state(), SessionState::Idle);
    }

    #[test]
    fn everything_that_would_run_is_refused() {
        let rt = runtime();
        for dialect in EngineKind::ALL {
            let mut s = open(&rt, dialect);
            s.set_structure(shop());
            rt.handle().block_on(assert_everything_is_refused(&rt, &s));

            // The refusal is the session's own, not the read-only flag's.
            let mut info = (**s.info()).clone();
            info.read_only = false;
            s.info = Arc::new(info);
            rt.handle().block_on(assert_everything_is_refused(&rt, &s));
        }
    }

    /// The handle refuses some calls before it queues anything; the actor must not rely on that.
    #[test]
    fn the_actor_refuses_what_the_handle_would_have_stopped() {
        let rt = runtime();
        let s = open(&rt, EngineKind::Postgres);
        rt.handle().block_on(async {
            let (reply, rx) = oneshot::channel();
            let (plan, opts) = (
                EditPlan {
                    statements: vec![],
                    engine: EngineKind::Postgres,
                },
                ApplyOptions::default(),
            );
            let apply = Command::Apply { plan, opts, reply };
            s.send(apply, None).await.unwrap();
            let refused = rx.await.unwrap().unwrap_err();
            assert_eq!(refused, ApplyError::Session(REFUSAL.into()));

            let (reply, rx) = oneshot::channel();
            let run = Command::RunSchema {
                statements: vec![SchemaStatement::new("DROP TABLE a.t", "a.t")],
                atomic: false,
                reply,
            };
            s.send(run, None).await.unwrap();
            assert!(matches!(
                rx.await.unwrap(),
                Err(SchemaError::Session(why)) if why == REFUSAL
            ));

            let (ready, started) = oneshot::channel();
            let load = Command::Load {
                spec: load_spec(),
                rx: mpsc::channel(1).1,
                ready,
            };
            s.send(load, None).await.unwrap();
            assert_refused("load", started.await.unwrap());

            // Another engine's work is dropped unrun, and the session carries on.
            let (ran, never) = oneshot::channel::<()>();
            let job = Command::Sqlite(Box::new(move |_| {
                let _ = ran.send(());
            }));
            s.send(job, None).await.unwrap();
            assert!(never.await.is_err());
            assert_eq!(s.ping().await.unwrap(), Duration::ZERO);
        });
    }

    #[test]
    fn nothing_reaches_the_profiles_host_or_proxy() {
        let rt = runtime();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let port = server.local_addr().unwrap().port();
        for dialect in EngineKind::ALL {
            for proxied in [false, true] {
                let folder = tempfile::tempdir().unwrap();
                let mut p = profile(&folder, dialect);
                p.host = "127.0.0.1".into();
                p.port = port;
                // Reading this would fail the connection.
                p.tls.mode = TlsMode::VerifyFull;
                p.tls.ca_path = Some("/no/such/ca.pem".into());
                if proxied {
                    p.transport = Transport::Socks5 {
                        host: "127.0.0.1".into(),
                        port,
                        user: None,
                    };
                }
                let password = Some(Secret::new("not used"));
                let tool = ToolCommand {
                    program: "/no/such/tool".into(),
                    args: vec![],
                    connection: Some((p.clone(), password.clone())),
                    capture_stdout: false,
                    script: None,
                };
                rt.handle().block_on(async {
                    let s = SessionHandle::connect(&rt, &p, password).await.unwrap();
                    assert_everything_is_refused(&rt, &s).await;
                    let ran = run_tool(&rt, tool).await;
                    assert_eq!(ran.pid(), None);
                    assert_eq!(ran.wait().await.error.as_deref(), Some(REFUSAL));
                });
            }
        }
        let reached = server.accept().map(|(_, from)| from);
        let none = std::io::ErrorKind::WouldBlock;
        assert_eq!(reached.unwrap_err().kind(), none);
    }

    #[test]
    fn cancel_and_close_return_at_once() {
        let rt = runtime();
        for dialect in EngineKind::ALL {
            let s = open(&rt, dialect);
            rt.handle().block_on(async {
                let started = Instant::now();
                s.cancel_until_idle(&rt, Duration::from_secs(5))
                    .await
                    .unwrap();
                s.cancel_in_background(&rt, Duration::from_secs(5));
                assert_refused("after a cancel", s.query("SELECT 1", 1).await);

                let mut state = s.watch_state();
                assert!(!state.has_changed().expect("open until closed"));
                s.close();
                let ended = tokio::time::timeout(Duration::from_secs(5), state.changed()).await;
                assert!(ended.expect("the watch ends").is_err());
                assert!(started.elapsed() < Duration::from_secs(1));
            });
        }
    }

    #[test]
    fn a_missing_folder_does_not_connect() {
        let rt = runtime();
        for dialect in EngineKind::ALL {
            let folder = tempfile::tempdir().unwrap();
            let p = profile(&folder, dialect);
            folder.close().unwrap();
            match rt.handle().block_on(SessionHandle::connect(&rt, &p, None)) {
                Err(CoreError::Invalid(why)) => assert!(why.contains("folder not found"), "{why}"),
                Err(e) => panic!("{dialect:?}: {e}"),
                Ok(_) => panic!("{dialect:?} connected"),
            }
        }
    }
}
