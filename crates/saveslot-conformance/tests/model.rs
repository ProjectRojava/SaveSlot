//! Object-model introspection on every engine (phase 10.6): the same schema, the same expectations.
//! Tables are prefixed `phase10_model_` and dropped at the end of each test.

use saveslot_conformance::{MYSQL_FAMILY, block_on, exec, ok, targets, targets_skipping};
use saveslot_core::dialect_for;
use saveslot_model::{
    Body, ConstraintKind, DependencyKind, Level, ModelIndex, ObjectKind, SchemaModel,
    decode_schema, encode_schema,
};
use saveslot_pg::SessionHandle;

const SKIP_MYSQL: &str = "the multi-schema pipeline run is covered for MySQL in model_mysql.rs; the relation size has its own test below";

/// Engines whose schema is the connection's own database: tables carry the test's prefix and are
/// dropped one by one, there is no schema to create.
fn single_schema(t: &saveslot_conformance::Target) -> bool {
    t.engine == saveslot_core::EngineKind::Sqlite || MYSQL_FAMILY.contains(&t.engine)
}

const NOW: u64 = 1_700_000_000;

/// The schema a test works in: its own on servers (tests run in parallel and the shared `public`
/// schema changes under them), the only one on SQLite.
fn setup(t: &saveslot_conformance::Target, s: &SessionHandle, p: &str) -> String {
    let mut stmts = Vec::new();
    // DuckDB has no `ON DELETE` but the default.
    let on_delete = match t.engine {
        saveslot_core::EngineKind::DuckDb => "",
        _ => " ON DELETE CASCADE",
    };
    let schema = if MYSQL_FAMILY.contains(&t.engine) {
        // The database the session is in: the profile's, or one a test made for itself.
        s.info().current_database.clone()
    } else if single_schema(t) {
        t.schema().to_owned()
    } else {
        stmts.push(format!("DROP SCHEMA IF EXISTS {p} CASCADE"));
        stmts.push(format!("CREATE SCHEMA {p}"));
        stmts.push(format!("SET search_path TO {p}"));
        p.to_owned()
    };
    for sql in stmts.into_iter().chain([
        format!("DROP VIEW IF EXISTS {p}_view"),
        format!("DROP TABLE IF EXISTS {p}_child"),
        format!("DROP TABLE IF EXISTS {p}_parent"),
        format!("CREATE TABLE {p}_parent (id INTEGER PRIMARY KEY, name VARCHAR(255) NOT NULL)"),
        format!(
            // A table-level key: MySQL reads a column-level `REFERENCES` and ignores it.
            "CREATE TABLE {p}_child (id INTEGER PRIMARY KEY, parent_id INTEGER NOT NULL, qty INTEGER DEFAULT 1, FOREIGN KEY (parent_id) REFERENCES {p}_parent (id){on_delete})"
        ),
        format!("CREATE INDEX {p}_child_qty ON {p}_child (qty)"),
        format!(
            "CREATE VIEW {p}_view AS SELECT c.id, p.name FROM {p}_child c JOIN {p}_parent p ON p.id = c.parent_id"
        ),
    ]) {
        ok(t, &exec(s, &sql), &sql);
    }
    schema
}

fn teardown(t: &saveslot_conformance::Target, s: &SessionHandle, p: &str) {
    let drops = if single_schema(t) {
        vec![
            format!("DROP VIEW IF EXISTS {p}_view"),
            format!("DROP TABLE IF EXISTS {p}_child"),
            format!("DROP TABLE IF EXISTS {p}_parent"),
        ]
    } else {
        vec![format!("DROP SCHEMA IF EXISTS {p} CASCADE")]
    };
    for sql in drops {
        ok(t, &exec(s, &sql), &sql);
    }
}

fn introspect(s: &SessionHandle, schema: &str, level: Level) -> SchemaModel {
    block_on(s.introspect_schema(schema, level, NOW)).expect("introspection succeeds")
}

#[test]
fn every_engine_describes_tables_keys_indexes_and_views() {
    for t in targets() {
        let p = "phase10_model_a";
        let s = t.connect();
        let schema_name = setup(&t, &s, p);
        let schema = introspect(&s, schema_name.as_str(), Level::Structure);
        let n = t.name();
        let find = |name: &str| {
            schema
                .objects
                .iter()
                .find(|o| o.meta.name == name)
                .unwrap_or_else(|| panic!("{n}: {name} is in the model"))
        };
        let child = find(&format!("{p}_child"));
        assert_eq!(child.meta.kind, ObjectKind::Table, "{n}");
        assert_eq!(child.meta.introspected_at, NOW, "{n}");
        let Body::Table(table) = &child.body else {
            panic!("{n}: a table body");
        };
        let names: Vec<_> = table.columns.iter().map(|c| c.name.as_str()).collect();
        assert!(
            names.starts_with(&["id", "parent_id", "qty"]),
            "{n}: {names:?}"
        );
        assert!(!table.columns[1].nullable, "{n}");
        assert!(table.columns[2].default.is_some(), "{n}");
        let fk = table
            .constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::ForeignKey)
            .unwrap_or_else(|| panic!("{n}: the foreign key"));
        let target = fk
            .foreign
            .as_ref()
            .expect("a foreign key references a table");
        assert_eq!(target.table, format!("{p}_parent"), "{n}");
        assert_eq!(target.columns, ["id"], "{n}");
        let on_delete = match t.engine {
            saveslot_core::EngineKind::DuckDb => "NO ACTION",
            _ => "CASCADE",
        };
        assert_eq!(target.on_delete, on_delete, "{n}");
        assert!(
            table.indexes.iter().any(|i| i.keys.len() == 1
                    // MySQL writes the identifier quoted, as its own `SHOW CREATE` does.
                    && i.keys[0].expr.trim_matches('`') == "qty"
                    && !i.unique),
            "{n}: the qty index in {:?}",
            table.indexes
        );
        assert!(
            table
                .constraints
                .iter()
                .any(|c| c.kind == ConstraintKind::PrimaryKey),
            "{n}: the primary key"
        );
        assert_eq!(
            find(&format!("{p}_view")).meta.kind,
            ObjectKind::View,
            "{n}"
        );
        teardown(&t, &s, p);
    }
}

#[test]
fn the_model_knows_what_a_view_and_a_child_table_depend_on() {
    for t in targets() {
        let p = "phase10_model_b";
        let s = t.connect();
        let schema_name = setup(&t, &s, p);
        let schema = introspect(&s, schema_name.as_str(), Level::Structure);
        let n = t.name();
        let mut db = saveslot_model::DatabaseModel {
            name: t.database().to_owned(),
            schemas: vec![],
            shared: vec![],
        };
        db.upsert_schema(schema);
        let dialect = dialect_for(t.engine);
        let index = ModelIndex::build(&db, dialect);
        let id = |name: &str| {
            index
                .find(&db, dialect, schema_name.as_str(), name)
                .first()
                .unwrap_or_else(|| panic!("{n}: {name} is indexed"))
                .meta
                .id
                .clone()
        };
        let parent = id(&format!("{p}_parent"));
        let child = id(&format!("{p}_child"));
        let view = id(&format!("{p}_view"));
        let uses = |from: &saveslot_model::ObjectId| -> Vec<saveslot_model::ObjectId> {
            index
                .depends_on(from)
                .iter()
                .map(|d| d.to.clone())
                .collect()
        };
        assert!(
            uses(&child).contains(&parent),
            "{n}: the child references the parent"
        );
        // SQLite keeps no dependency catalog; edges derived from view text arrive with Phase 11.
        // MySQL's views are read without their dependencies (ADR-083), and so are DuckDB's, until
        // DuckDB plan 5.
        if !single_schema(&t) && t.engine != saveslot_core::EngineKind::DuckDb {
            assert!(
                uses(&view).contains(&child),
                "{n}: the view reads the child"
            );
            assert!(
                uses(&view).contains(&parent),
                "{n}: the view reads the parent"
            );
        }
        assert!(
            index
                .used_by(&parent, Some(DependencyKind::Normal))
                .iter()
                .any(|d| d.from == child),
            "{n}: the parent is used by the child"
        );
        teardown(&t, &s, p);
    }
}

#[test]
fn levels_add_detail_and_sources_carry_definitions() {
    for t in targets() {
        let p = "phase10_model_c";
        let s = t.connect();
        let schema_name = setup(&t, &s, p);
        let n = t.name();
        let names = introspect(&s, schema_name.as_str(), Level::Names);
        let parent = names
            .objects
            .iter()
            .find(|o| o.meta.name == format!("{p}_parent"))
            .unwrap_or_else(|| panic!("{n}: the parent at level 1"));
        assert_eq!(parent.body, Body::None, "{n}: names only");
        assert_eq!(names.level, Level::Names, "{n}");

        let sources = introspect(&s, schema_name.as_str(), Level::Sources);
        let view = sources
            .objects
            .iter()
            .find(|o| o.meta.name == format!("{p}_view"))
            .unwrap_or_else(|| panic!("{n}: the view at level 3"));
        let Body::View(v) = &view.body else {
            panic!("{n}: a view body");
        };
        let def = v.definition.as_deref().unwrap_or_default();
        assert!(def.to_uppercase().contains("CREATE"), "{n}: {def}");
        assert!(def.contains(&format!("{p}_child")), "{n}: {def}");
        teardown(&t, &s, p);
    }
}

#[test]
fn the_fingerprint_changes_with_ddl_and_not_with_data() {
    for t in targets() {
        let p = "phase10_model_d";
        // The fingerprint covers the whole schema, so a MySQL test that other tests share the
        // database with (they run side by side) gets a database of its own.
        let mysql = MYSQL_FAMILY.contains(&t.engine);
        let s = if mysql {
            t.create_private_database(p)
        } else {
            t.connect()
        };
        let schema_name = setup(&t, &s, p);
        let n = t.name();
        let fp = || block_on(s.schema_fingerprint(schema_name.as_str())).expect("a fingerprint");
        let before = fp();
        assert_eq!(before, fp(), "{n}: stable while nothing changes");

        let sql = format!("INSERT INTO {p}_parent VALUES (1, 'x')");
        ok(&t, &exec(&s, &sql), &sql);
        assert_eq!(before, fp(), "{n}: data changes are not schema changes");

        let sql = format!("ALTER TABLE {p}_parent ADD COLUMN note TEXT");
        ok(&t, &exec(&s, &sql), &sql);
        let after = fp();
        assert_ne!(before, after, "{n}: a new column changes it");

        let sql = format!("CREATE INDEX {p}_parent_name ON {p}_parent (name)");
        ok(&t, &exec(&s, &sql), &sql);
        assert_ne!(after, fp(), "{n}: a new index changes it");
        if mysql {
            t.drop_private_database(p);
        } else {
            teardown(&t, &s, p);
        }
    }
}

#[test]
fn a_stored_model_loads_back_unchanged() {
    for t in targets() {
        let p = "phase10_model_e";
        let s = t.connect();
        let schema_name = setup(&t, &s, p);
        let schema = introspect(&s, schema_name.as_str(), Level::Sources);
        let bytes = encode_schema(&schema).expect("the model encodes");
        let back = decode_schema(&bytes).expect("a valid blob");
        assert_eq!(back, Some(schema), "{}", t.name());
        teardown(&t, &s, p);
    }
}

mod pipeline {
    use std::sync::atomic::{AtomicBool, Ordering};

    use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};

    use crate::SKIP_MYSQL;
    use saveslot_core::{CoreError, EngineKind, PatternList, Visibility};
    use saveslot_model::{DatabaseModel, Level};
    use saveslot_pg::{PipelineOptions, PipelineResult, SessionHandle};

    const NOW: u64 = 1_700_000_000;

    /// Two schemas on servers (`phase10_pipe_a`, `phase10_pipe_b`), `main` on SQLite, each with one
    /// table; the options admit only those.
    fn setup(t: &Target, s: &SessionHandle, tag: &str) -> (Vec<String>, PipelineOptions) {
        let names: Vec<String> = if t.engine == EngineKind::Sqlite {
            vec!["main".into()]
        } else {
            vec![
                format!("phase10_pipe_{tag}_a"),
                format!("phase10_pipe_{tag}_b"),
            ]
        };
        for n in &names {
            let mut stmts = Vec::new();
            if t.engine != EngineKind::Sqlite {
                stmts.push(format!("DROP SCHEMA IF EXISTS {n} CASCADE"));
                stmts.push(format!("CREATE SCHEMA {n}"));
            } else {
                stmts.push("DROP TABLE IF EXISTS phase10_pipe_t".to_owned());
            }
            let table = if t.engine == EngineKind::Sqlite {
                "phase10_pipe_t".to_owned()
            } else {
                format!("{n}.t")
            };
            stmts.push(format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY)"));
            for sql in stmts {
                ok(t, &exec(s, &sql), &sql);
            }
        }
        let opts = PipelineOptions {
            visibility: Visibility {
                databases: PatternList::default(),
                schemas: PatternList {
                    include: if t.engine == EngineKind::Sqlite {
                        vec!["main".into()]
                    } else {
                        vec![format!("phase10_pipe_{tag}_*")]
                    },
                    exclude: vec![],
                },
            },
            ..PipelineOptions::default()
        };
        (names, opts)
    }

    fn teardown(t: &Target, s: &SessionHandle, names: &[String]) {
        let drops: Vec<String> = if t.engine == EngineKind::Sqlite {
            vec!["DROP TABLE IF EXISTS phase10_pipe_t".into()]
        } else {
            names
                .iter()
                .map(|n| format!("DROP SCHEMA IF EXISTS {n} CASCADE"))
                .collect()
        };
        for sql in drops {
            ok(t, &exec(s, &sql), &sql);
        }
    }

    fn run(
        s: &SessionHandle,
        prior: Option<&DatabaseModel>,
        opts: &PipelineOptions,
        cancel: &AtomicBool,
        steps: &mut Vec<(usize, usize)>,
    ) -> Result<PipelineResult, CoreError> {
        block_on(
            s.introspect_database("db", prior, opts, NOW, cancel, &mut |p| {
                steps.push((p.index, p.total))
            }),
        )
    }

    #[test]
    fn only_visible_schemas_are_read_and_progress_counts_them() {
        for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
            let s = t.connect();
            let (names, opts) = setup(&t, &s, "visible");
            let mut steps = Vec::new();
            let r = run(&s, None, &opts, &AtomicBool::new(false), &mut steps).expect("a run");
            let n = t.name();
            let got: Vec<_> = r.database.schemas.iter().map(|s| s.name.clone()).collect();
            assert_eq!(got, names, "{n}: only the admitted schemas");
            let total = names.len();
            assert_eq!(
                steps,
                (1..=total).map(|i| (i, total)).collect::<Vec<_>>(),
                "{n}"
            );
            assert!(
                r.database
                    .schemas
                    .iter()
                    .all(|s| s.level == Level::Structure),
                "{n}"
            );
            teardown(&t, &s, &names);
        }
    }

    #[test]
    fn a_second_run_keeps_unchanged_schemas_and_refreshes_changed_ones() {
        for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
            let s = t.connect();
            let (names, opts) = setup(&t, &s, "keep");
            let n = t.name();
            let first = run(&s, None, &opts, &AtomicBool::new(false), &mut vec![]).expect("run 1");
            let again = run(
                &s,
                Some(&first.database),
                &opts,
                &AtomicBool::new(false),
                &mut vec![],
            )
            .expect("run 2");
            assert!(again.stats.refreshed.is_empty(), "{n}: {:?}", again.stats);
            assert_eq!(again.stats.kept, names, "{n}");

            let changed = names.last().expect("a schema").clone();
            let table = if t.engine == EngineKind::Sqlite {
                "phase10_pipe_t".to_owned()
            } else {
                format!("{changed}.t")
            };
            let sql = format!("ALTER TABLE {table} ADD COLUMN extra TEXT");
            ok(&t, &exec(&s, &sql), &sql);
            let third = run(
                &s,
                Some(&again.database),
                &opts,
                &AtomicBool::new(false),
                &mut vec![],
            )
            .expect("run 3");
            assert_eq!(
                third.stats.refreshed,
                [changed],
                "{n}: only the changed schema"
            );
            teardown(&t, &s, &names);
        }
    }

    #[test]
    fn pinning_a_schema_reads_its_sources_and_a_vanished_schema_is_reported() {
        for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
            let s = t.connect();
            let (names, mut opts) = setup(&t, &s, "pin");
            let n = t.name();
            let first = run(&s, None, &opts, &AtomicBool::new(false), &mut vec![]).expect("run 1");
            opts.pinned.insert(names[0].clone());
            let second = run(
                &s,
                Some(&first.database),
                &opts,
                &AtomicBool::new(false),
                &mut vec![],
            )
            .expect("run 2");
            assert_eq!(
                second.database.schema(&names[0]).map(|s| s.level),
                Some(Level::Sources),
                "{n}: pinned means Sources"
            );
            if t.engine != EngineKind::Sqlite {
                let sql = format!("DROP SCHEMA {} CASCADE", names[1]);
                ok(&t, &exec(&s, &sql), &sql);
                let third = run(
                    &s,
                    Some(&second.database),
                    &opts,
                    &AtomicBool::new(false),
                    &mut vec![],
                )
                .expect("run 3");
                assert_eq!(third.stats.removed, [names[1].clone()], "{n}");
                assert!(third.database.schema(&names[1]).is_none(), "{n}");
            }
            teardown(&t, &s, &names);
        }
    }

    #[test]
    fn a_cancelled_run_returns_nothing_and_leaves_the_prior_model_to_the_caller() {
        for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
            let s = t.connect();
            let (names, opts) = setup(&t, &s, "cancel");
            let cancel = AtomicBool::new(false);
            cancel.store(true, Ordering::SeqCst);
            let r = run(&s, None, &opts, &cancel, &mut vec![]);
            assert!(matches!(r, Err(CoreError::Cancelled)), "{}", t.name());
            teardown(&t, &s, &names);
        }
    }
}

#[test]
fn a_relations_size_is_read_on_demand() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        if t.engine == saveslot_core::EngineKind::DuckDb {
            eprintln!("SKIP DuckDB: it tells no size per table");
            continue;
        }
        let p = "phase10_model_f";
        let s = t.connect();
        let schema = setup(&t, &s, p);
        let sql = format!(
            "INSERT INTO {p}_parent SELECT i, repeat('x', 200) FROM generate_series(1, 500) g(i)"
        );
        // SQLite has no generate_series: a recursive CTE does the same.
        let sql = if t.engine == saveslot_core::EngineKind::Sqlite {
            format!(
                "INSERT INTO {p}_parent WITH RECURSIVE g(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM g WHERE i < 500) SELECT i, hex(zeroblob(100)) FROM g"
            )
        } else {
            sql
        };
        ok(&t, &exec(&s, &sql), &sql);
        let stats = block_on(s.relation_stats(&schema, &format!("{p}_parent"))).expect("stats");
        let total = stats
            .total_bytes
            .unwrap_or_else(|| panic!("{}: a total size", t.name()));
        assert!(total > 0, "{}: {stats:?}", t.name());
        teardown(&t, &s, p);
    }
}

/// Measurement on the roadmap's large database. Load it first
/// (`dev/fixtures/large/generate.sh | psql "$SAVESLOT_TEST_PG_URL"`), then
/// `cargo test -p saveslot-conformance --test model -- --ignored --nocapture large_database`.
/// The numbers go into ADR-019.
#[test]
#[ignore = "needs dev/fixtures/large loaded; measurement, run on demand"]
fn large_database_introspection_times() {
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use saveslot_core::{PatternList, Visibility};
    use saveslot_pg::PipelineOptions;

    for t in targets()
        .into_iter()
        .filter(|t| t.engine != saveslot_core::EngineKind::Sqlite)
    {
        let s = t.connect();
        let opts = PipelineOptions {
            visibility: Visibility {
                databases: PatternList::default(),
                schemas: PatternList {
                    include: vec!["large_*".into()],
                    exclude: vec![],
                },
            },
            ..PipelineOptions::default()
        };
        for (label, forced) in [
            ("default (Names above 2000 objects, else Structure)", None),
            ("Names", Some(Level::Names)),
            ("Sources", Some(Level::Sources)),
        ] {
            let mut o = opts.clone();
            if let Some(l) = forced {
                // Per-schema overrides cover every large schema.
                for i in 0..40 {
                    o.level_overrides.insert(format!("large_{i:02}"), l);
                }
            }
            let started = Instant::now();
            let r = block_on(s.introspect_database(
                "db",
                None,
                &o,
                NOW,
                &AtomicBool::new(false),
                &mut |_| {},
            ))
            .expect("a run");
            let objects: usize = r.database.schemas.iter().map(|s| s.objects.len()).sum();
            println!(
                "{}: {label}: {} schemas, {objects} objects in {:.1?}",
                t.name(),
                r.database.schemas.len(),
                started.elapsed()
            );
        }
        // Everything unchanged: only fingerprints are read.
        let first = block_on(s.introspect_database(
            "db",
            None,
            &opts,
            NOW,
            &AtomicBool::new(false),
            &mut |_| {},
        ))
        .expect("a run");
        let started = Instant::now();
        let again = block_on(s.introspect_database(
            "db",
            Some(&first.database),
            &opts,
            NOW,
            &AtomicBool::new(false),
            &mut |_| {},
        ))
        .expect("a run");
        println!(
            "{}: fingerprint check of {} unchanged schemas: {:.1?} ({} kept)",
            t.name(),
            again.stats.kept.len(),
            started.elapsed(),
            again.stats.kept.len()
        );
    }
}

#[test]
fn a_mysql_relations_size_follows_its_rows_and_a_view_has_none() {
    for t in targets().into_iter().filter(|t| t.engine.is_mysql_family()) {
        let s = t.connect();
        let n = t.name();
        let schema = t.schema().to_owned();
        let (table, view) = ("phase16k_size", "phase16k_size_v");
        let drop = [
            format!("DROP VIEW IF EXISTS {view}"),
            format!("DROP TABLE IF EXISTS {table}"),
        ];
        let create = [
            format!(
                "CREATE TABLE {table} (id INT PRIMARY KEY, note VARCHAR(200), KEY k_note (note))"
            ),
            format!("CREATE VIEW {view} AS SELECT id FROM {table}"),
        ];
        for sql in drop.iter().chain(&create) {
            ok(&t, &exec(&s, sql), sql);
        }
        let total = |stats: saveslot_model::RelationStats| stats.total_bytes.expect(n);
        let empty = total(block_on(s.relation_stats(&schema, table)).expect(n));
        for sql in [
            format!(
                "INSERT INTO {table} WITH RECURSIVE g(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM g WHERE i < 900) SELECT i, REPEAT('x', 200) FROM g"
            ),
            format!("ANALYZE TABLE {table}"),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }
        let stats = block_on(s.relation_stats(&schema, table)).expect(n);
        assert!(total(stats) > empty, "{n}: {stats:?} after {empty}");
        let (rows, indexes) = (stats.table_bytes.expect(n), stats.index_bytes.expect(n));
        assert!(indexes > 0, "{n}: {stats:?}");
        assert_eq!(total(stats), rows + indexes, "{n}");
        // A view holds nothing: unknown sizes, not an error.
        let of_view = block_on(s.relation_stats(&schema, view)).expect(n);
        assert_eq!(of_view, saveslot_model::RelationStats::default(), "{n}");
        for sql in &drop {
            ok(&t, &exec(&s, sql), sql);
        }
    }
}
