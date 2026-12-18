//! Maintenance actions (Phase 15q) run for real on every engine, on a `phase15_maint` table that
//! is intact afterwards. The statements are the ones `saveslot_core::maintenance` generates.

use saveslot_conformance::{MYSQL_FAMILY, block_on, exec, ok, targets, targets_skipping};
use saveslot_core::EngineKind;
use saveslot_core::maintenance::{Action, Target, VacuumOptions, offered, statement};

const SKIP_MYSQL: &str =
    "table maintenance actions are in no 16a-16k checklist yet; proposed for 16k";

fn major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

#[test]
fn every_offered_action_runs_and_leaves_the_table_intact() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        let table = "phase15_maint";
        t.create_fixture(&s, table);
        let schema = t.schema().to_owned();
        let pg_major = (t.engine == EngineKind::Postgres)
            .then(|| major(&s.info().server_version))
            .flatten();
        let target = Target::Table {
            schema: schema.clone(),
            name: table.into(),
        };
        let mut actions = offered(t.engine, &target);
        // Options and the actions the defaults leave out.
        if t.engine == EngineKind::Postgres {
            actions.push(Action::Vacuum(VacuumOptions {
                full: true,
                analyze: true,
                ..Default::default()
            }));
            actions.push(Action::Reindex { concurrently: true });
        }
        for a in actions {
            let a = match a {
                Action::SplitAt { .. } => Action::SplitAt {
                    values: vec!["1".into(), "2".into()],
                },
                a => a,
            };
            let st = statement(t.engine, pg_major, &target, &a, true)
                .unwrap_or_else(|e| panic!("{} {a:?}: {e}", t.name()));
            ok(&t, &exec(&s, &st.sql), &st.sql);
        }
        // A whole-database VACUUM (SQLite: the file; PostgreSQL: every table).
        if t.engine != EngineKind::Cockroach {
            let db = if t.engine == EngineKind::Sqlite {
                "main".to_owned()
            } else {
                t.database().to_owned()
            };
            let st = statement(
                t.engine,
                pg_major,
                &Target::Database(db),
                &Action::Vacuum(Default::default()),
                true,
            )
            .unwrap();
            assert!(st.alone);
            ok(&t, &exec(&s, &st.sql), &st.sql);
        }
        let rs = block_on(s.query(&format!("SELECT count(*) FROM {table}"), 1)).unwrap();
        assert_eq!(rs.rows[0][0].as_str(), Some("3"), "{}", t.name());
        let drop = format!("DROP TABLE {table}");
        ok(&t, &exec(&s, &drop), &drop);
    }
}

#[test]
fn a_materialized_view_refreshes_concurrently_only_with_a_unique_index() {
    for t in targets()
        .into_iter()
        .filter(|t| t.engine == EngineKind::Postgres)
    {
        let s = t.connect();
        for sql in [
            "DROP MATERIALIZED VIEW IF EXISTS phase15_mv",
            "DROP TABLE IF EXISTS phase15_mv_src",
            "CREATE TABLE phase15_mv_src (id int primary key)",
            "INSERT INTO phase15_mv_src VALUES (1)",
            "CREATE MATERIALIZED VIEW phase15_mv AS SELECT id FROM phase15_mv_src",
        ] {
            ok(&t, &exec(&s, sql), sql);
        }
        let mv = Target::MaterializedView {
            schema: "public".into(),
            name: "phase15_mv".into(),
        };
        let concurrently = Action::Refresh { concurrently: true };
        // Without the unique index the server refuses, and so does the generator.
        assert!(statement(t.engine, Some(16), &mv, &concurrently, false).is_err());
        let bare = exec(
            &s,
            "REFRESH MATERIALIZED VIEW CONCURRENTLY public.phase15_mv",
        );
        assert!(
            matches!(bare.outcome, saveslot_core::StatementOutcome::Error(_)),
            "the server must refuse it too"
        );
        let sql = "CREATE UNIQUE INDEX phase15_mv_u ON phase15_mv (id)";
        ok(&t, &exec(&s, sql), sql);
        let st = statement(t.engine, Some(16), &mv, &concurrently, true).unwrap();
        ok(&t, &exec(&s, &st.sql), &st.sql);
        for sql in [
            "DROP MATERIALIZED VIEW phase15_mv",
            "DROP TABLE phase15_mv_src",
        ] {
            ok(&t, &exec(&s, sql), sql);
        }
    }
}
