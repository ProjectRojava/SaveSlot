//! Phase 13i acceptance (criterion 6), a benchmark, not run in CI: a search for an email across
//! 500 tables returns its hits, and a cancel in the middle of a second search returns quickly
//! with every session idle. `cargo test -p saveslot-conformance --test data_search_perf --
//! --ignored --nocapture`; `SAVESLOT_PERF_SEARCH_TABLES` changes the count, rows per table are
//! `SAVESLOT_PERF_SEARCH_ROWS` (default 200). Tables are `phase13i_perf_*`, dropped at the end.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::data_search::{ExtraTypes, SearchMode, SearchSpec};
use saveslot_pg::SessionState;
use saveslot_pg::search::{SearchProgress, cancel_search, search_tables};

const SKIP_MYSQL: &str = "the MySQL queries of data search are 16e";

fn env(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn spec(text: &str) -> SearchSpec {
    SearchSpec {
        text: text.into(),
        mode: SearchMode::Contains,
        case_sensitive: false,
        types: ExtraTypes::default(),
        max_per_table: 20,
    }
}

fn tables(t: &Target, n: usize) -> Vec<(String, String)> {
    (0..n)
        .map(|i| (t.schema().to_owned(), format!("phase13i_perf_{i}")))
        .collect()
}

#[test]
#[ignore = "benchmark"]
fn an_email_is_found_across_500_tables_and_the_search_can_be_cancelled() {
    let n = env("SAVESLOT_PERF_SEARCH_TABLES", 500);
    let rows = env("SAVESLOT_PERF_SEARCH_ROWS", 200);
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        let started = Instant::now();
        for i in 0..n {
            let table = format!("phase13i_perf_{i}");
            let hit = if i % 50 == 7 {
                "needle.person@example.com"
            } else {
                "x@example.com"
            };
            for sql in [
                format!("DROP TABLE IF EXISTS {table}"),
                format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY, email TEXT, note TEXT)"),
                format!(
                    "INSERT INTO {table} SELECT g, CASE WHEN g = 1 THEN '{hit}' ELSE 'user' || g || '@example.com' END, 'note ' || g FROM ({}) AS s",
                    series(&t, rows)
                ),
            ] {
                ok(&t, &exec(&s, &sql), &sql);
            }
        }
        println!(
            "{}: created {n} tables of {rows} rows in {:.1?}",
            t.name(),
            started.elapsed()
        );
        let sessions: Arc<Vec<_>> = Arc::new((0..4).map(|_| t.connect()).collect());
        // A whole search.
        let progress = SearchProgress::default();
        let started = Instant::now();
        block_on(search_tables(
            &sessions,
            t.database(),
            tables(&t, n),
            &spec("NEEDLE.person"),
            &progress,
        ))
        .unwrap();
        let hits = progress.take();
        println!(
            "{}: searched {n} tables on {} sessions in {:.1?}: {} with hits",
            t.name(),
            sessions.len(),
            started.elapsed(),
            hits.len()
        );
        assert_eq!(hits.len(), n.div_ceil(50), "{}", t.name());
        assert!(hits.iter().all(|h| h.error.is_none() && h.rows.len() == 1));
        // Cancelled partway.
        let progress = Arc::new(SearchProgress::default());
        let runner = {
            let (sessions, progress, db, list) = (
                sessions.clone(),
                progress.clone(),
                t.database().to_owned(),
                tables(&t, n),
            );
            std::thread::spawn(move || {
                block_on(search_tables(
                    &sessions,
                    &db,
                    list,
                    &spec("nobody-has-this"),
                    &progress,
                ))
            })
        };
        while progress.done.load(Ordering::Relaxed) < n / 4 {
            std::thread::sleep(Duration::from_millis(5));
        }
        let started = Instant::now();
        block_on(cancel_search(&t.rt, &sessions, &progress));
        runner.join().unwrap().unwrap();
        let done = progress.done.load(Ordering::Relaxed);
        println!(
            "{}: cancelled after {done} of {n} tables; stopped in {:.1?}",
            t.name(),
            started.elapsed()
        );
        assert!(done < n, "{}", t.name());
        assert!(started.elapsed() < Duration::from_secs(5), "{}", t.name());
        assert!(
            sessions.iter().all(|s| s.state() == SessionState::Idle),
            "{}",
            t.name()
        );
        for i in 0..n {
            let sql = format!("DROP TABLE IF EXISTS phase13i_perf_{i}");
            ok(&t, &exec(&s, &sql), &sql);
        }
    }
}

/// `1..=n` as a query of one column, `g`.
fn series(t: &Target, n: usize) -> String {
    match t.engine {
        saveslot_core::EngineKind::Sqlite => format!(
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c WHERE x < {n}) SELECT x AS g FROM c"
        ),
        _ => format!("SELECT generate_series(1, {n}) AS g"),
    }
}
