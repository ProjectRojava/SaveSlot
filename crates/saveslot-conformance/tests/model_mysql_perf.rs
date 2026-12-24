//! The Phase 10 budget on MySQL and MariaDB (phase 16d): the roadmap's large database, ten
//! thousand tables in forty databases (the server's schemas), loads into the object model in under
//! 30 seconds, a second run that finds nothing changed costs a fingerprint per database, and
//! completion over that model stays within the editor's 50 ms.
//!
//! Creating the tables takes minutes, so the test is `#[ignore]`d and run on demand:
//! `cargo test -p saveslot-conformance --test model_mysql_perf -- --ignored --nocapture`.
//! Databases and tables are named `phase16_big_NN` and dropped at the end, also after a failure of
//! an earlier run (they are dropped first).

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use saveslot_conformance::{MYSQL_FAMILY, block_on, exec, ok, targets};
use saveslot_core::{PatternList, Visibility};
use saveslot_model::{Body, Level};
use saveslot_pg::{PipelineOptions, SessionHandle};

const DATABASES: usize = 40;
const TABLES_PER_DATABASE: usize = 250;
const COLUMNS_PER_TABLE: usize = 21;
const BUDGET: Duration = Duration::from_secs(30);
/// The editor's completion budget (the same 50 ms the PostgreSQL gate holds).
const COMPLETION_BUDGET: Duration = Duration::from_millis(50);
const NOW: u64 = 1_700_000_000;

fn create_table_sql(table: usize) -> String {
    let columns: String = (1..COLUMNS_PER_TABLE)
        .map(|c| match c % 4 {
            0 => format!(", c{c} VARCHAR(40) NOT NULL DEFAULT ''"),
            1 => format!(", c{c} INT"),
            2 => format!(", c{c} DECIMAL(12,2)"),
            _ => format!(", c{c} DATETIME NULL"),
        })
        .collect();
    format!("CREATE TABLE t{table} (id BIGINT PRIMARY KEY{columns}, KEY i{table} (c1, c2))")
}

#[test]
#[ignore = "creates 10,000 tables (minutes); measurement, run on demand"]
fn ten_thousand_tables_load_within_the_phase_10_budget() {
    for t in targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
    {
        let n = t.name();
        let names: Vec<String> = (0..DATABASES)
            .map(|i| format!("phase16_big_{i:02}"))
            .collect();
        let started = Instant::now();
        let sessions: Vec<SessionHandle> = names
            .iter()
            .map(|name| t.create_private_database(name))
            .collect();
        std::thread::scope(|scope| {
            for chunk in sessions.chunks(DATABASES / 8) {
                let t = &t;
                scope.spawn(move || {
                    for s in chunk {
                        for table in 0..TABLES_PER_DATABASE {
                            let sql = create_table_sql(table);
                            ok(t, &exec(s, &sql), &sql);
                        }
                    }
                });
            }
        });
        eprintln!(
            "{n}: fixture of {} tables made in {:?}",
            DATABASES * TABLES_PER_DATABASE,
            started.elapsed()
        );

        let opts = PipelineOptions {
            visibility: Visibility {
                databases: PatternList::default(),
                schemas: PatternList {
                    include: vec!["phase16_big_*".into()],
                    exclude: vec![],
                },
            },
            ..PipelineOptions::default()
        };
        let go = |prior: Option<&saveslot_model::DatabaseModel>| {
            let started = Instant::now();
            let result = block_on(sessions[0].introspect_database(
                "server",
                prior,
                &opts,
                NOW,
                &AtomicBool::new(false),
                &mut |_| {},
            ))
            .unwrap_or_else(|e| panic!("{n}: the run failed: {e}"));
            (result, started.elapsed())
        };

        let (first, took) = go(None);
        let tables: usize = first
            .database
            .schemas
            .iter()
            .map(|s| {
                s.objects
                    .iter()
                    .filter(|o| matches!(o.body, Body::Table(_)))
                    .count()
            })
            .sum();
        let columns: usize = first
            .database
            .schemas
            .iter()
            .flat_map(|s| &s.objects)
            .map(|o| match &o.body {
                Body::Table(b) => b.columns.len(),
                _ => 0,
            })
            .sum();
        eprintln!(
            "{n}: first run {took:?}: {} schemas, {tables} tables, {columns} columns",
            first.database.schemas.len()
        );
        // Completion over the loaded model: a column after `t.` and every table after `FROM`.
        let completion = {
            let model = std::sync::Arc::new(saveslot_lang::ModelSnapshot::new(
                t.engine,
                std::sync::Arc::new(first.database.clone()),
            ));
            let points =
                saveslot_lang::bench_inputs::mysql_completion_points(model, "phase16_big_00", "t0");
            points
                .iter()
                .map(|(analysis, offset)| {
                    let mut samples: Vec<Duration> = (0..50)
                        .map(|_| {
                            let started = Instant::now();
                            std::hint::black_box(saveslot_lang::completions(analysis, *offset));
                            started.elapsed()
                        })
                        .collect();
                    samples.sort();
                    samples[samples.len() * 95 / 100]
                })
                .max()
                .unwrap_or_default()
        };
        eprintln!("{n}: completion p95 {completion:?}");
        let (again, kept_took) = go(Some(&first.database));
        eprintln!(
            "{n}: second run {kept_took:?}: {} kept",
            again.stats.kept.len()
        );

        for name in &names {
            t.drop_private_database(name);
        }
        assert_eq!(first.database.schemas.len(), DATABASES, "{n}");
        assert!(
            first
                .database
                .schemas
                .iter()
                .all(|s| s.level == Level::Structure),
            "{n}: every schema read at Structure"
        );
        assert_eq!(tables, DATABASES * TABLES_PER_DATABASE, "{n}");
        assert_eq!(columns, tables * COLUMNS_PER_TABLE, "{n}");
        assert!(
            took < BUDGET,
            "{n}: the first run took {took:?}, the budget is {BUDGET:?}"
        );
        assert!(
            completion < COMPLETION_BUDGET,
            "{n}: completion took {completion:?}, the budget is {COMPLETION_BUDGET:?}"
        );
        assert_eq!(
            again.stats.kept.len(),
            DATABASES,
            "{n}: nothing changed, nothing re-read"
        );
        assert!(
            kept_took < BUDGET / 6,
            "{n}: the second run took {kept_took:?}"
        );
    }
}
