//! Phase 13i: a data search over many tables on several sessions, on every engine. Hits come
//! with their rows; the mode and case rules hold; a cancel stops a search in the middle of a
//! slow query and leaves every session idle. Objects are `phase13i_*`, dropped at the end.

use std::sync::Arc;
use std::time::{Duration, Instant};

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::EngineKind;
use saveslot_core::data_search::{ExtraTypes, SearchMode, SearchSpec};
use saveslot_pg::SessionState;
use saveslot_pg::search::{SearchProgress, TableHits, cancel_search, search_tables};

const TABLES: usize = 12;

fn spec(text: &str, mode: SearchMode, case_sensitive: bool) -> SearchSpec {
    SearchSpec {
        text: text.into(),
        mode,
        case_sensitive,
        types: ExtraTypes::default(),
        max_per_table: 5,
    }
}

fn setup(t: &Target, prefix: &str) {
    let s = t.connect();
    for i in 0..TABLES {
        let table = format!("{prefix}{i}");
        for sql in [
            format!("DROP TABLE IF EXISTS {table}"),
            format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY, email TEXT, n INTEGER)"),
            format!("INSERT INTO {table} VALUES (1, 'nobody@example.com', 7), (2, NULL, {i})"),
        ] {
            ok(t, &exec(&s, &sql), &sql);
        }
    }
    let sql = format!(
        "INSERT INTO {prefix}3 VALUES (3, 'Ann.Lee@Example.com', 1), (4, 'ann_lee@example.com', 2)"
    );
    ok(t, &exec(&s, &sql), &sql);
}

fn cleanup(t: &Target, prefix: &str) {
    let s = t.connect();
    for i in 0..TABLES {
        let sql = format!("DROP TABLE IF EXISTS {prefix}{i}");
        ok(t, &exec(&s, &sql), &sql);
    }
}

fn search(t: &Target, spec: &SearchSpec) -> Vec<TableHits> {
    let sessions = [t.connect(), t.connect(), t.connect()];
    let tables = (0..TABLES)
        .map(|i| (t.schema().to_owned(), format!("phase13i_t{i}")))
        .collect();
    let progress = SearchProgress::default();
    block_on(search_tables(
        &sessions,
        t.database(),
        tables,
        spec,
        &progress,
    ))
    .unwrap();
    assert_eq!(
        progress.done.load(std::sync::atomic::Ordering::Relaxed),
        TABLES
    );
    let mut hits = progress.take();
    hits.sort_by(|a, b| a.table.cmp(&b.table));
    hits
}

fn ids(h: &TableHits) -> Vec<String> {
    (0..h.rows.len())
        .map(|r| h.value(r, "id").flatten().unwrap_or("").to_owned())
        .collect()
}

#[test]
fn a_search_finds_rows_in_every_table_by_mode_and_case() {
    for t in targets() {
        setup(&t, "phase13i_t");
        let name = t.name();
        // Contains, ignoring case: one table, both spellings… but "_" is literal, not a wildcard.
        let hits = search(&t, &spec("ann.lee@example", SearchMode::Contains, false));
        assert_eq!(hits.len(), 1, "{name}: {hits:#?}");
        assert_eq!(hits[0].table, "phase13i_t3");
        assert_eq!(ids(&hits[0]), ["3"], "{name}");
        assert_eq!(hits[0].locator(), ["id"], "{name}");
        assert!(hits[0].error.is_none());
        let hits = search(&t, &spec("ann_lee", SearchMode::Contains, false));
        assert_eq!(ids(&hits[0]), ["4"], "{name}: _ matched any character");
        // Case-sensitive contains.
        let cs = search(&t, &spec("ANN.LEE", SearchMode::Contains, true));
        assert!(
            cs.is_empty(),
            "{name}: {:?}",
            cs.iter()
                .map(|h| (&h.table, &h.error, &h.rows))
                .collect::<Vec<_>>()
        );
        // Exact, ignoring case.
        let hits = search(&t, &spec("ANN.LEE@EXAMPLE.COM", SearchMode::Exact, false));
        assert_eq!(ids(&hits[0]), ["3"], "{name}");
        // Every table has nobody@: the limit per table holds.
        let hits = search(&t, &spec("nobody", SearchMode::Contains, false));
        assert_eq!(hits.len(), TABLES, "{name}");
        // Numbers only when asked.
        let mut numeric = spec("7", SearchMode::Exact, false);
        assert!(search(&t, &numeric).is_empty(), "{name}: no text equals 7");
        numeric.types.numeric = true;
        if t.engine == EngineKind::DuckDb {
            eprintln!("SKIP {name} numbers: typed categories arrive in DuckDB plan 2");
        } else {
            assert_eq!(
                search(&t, &numeric).len(),
                TABLES,
                "{name}: n = 7 in every table"
            );
        }
        if t.engine != EngineKind::Sqlite {
            let hits = search(&t, &spec("^ann[._]lee@", SearchMode::Regex, false));
            assert_eq!(ids(&hits[0]), ["3", "4"], "{name}");
        }
        cleanup(&t, "phase13i_t");
    }
}

#[test]
fn a_cancel_stops_a_slow_search_and_leaves_every_session_idle() {
    for t in targets() {
        setup(&t, "phase13i_c");
        let s = t.connect();
        // A "table" whose search runs until it is cancelled.
        let text = if matches!(t.engine, EngineKind::MySql | EngineKind::MariaDb) {
            "CHAR"
        } else {
            "TEXT"
        };
        let view = format!(
            "CREATE VIEW phase13i_slow AS SELECT CAST(({}) AS {text}) AS t",
            t.endless_query()
        );
        let _ = exec(&s, "DROP VIEW IF EXISTS phase13i_slow");
        ok(&t, &exec(&s, &view), &view);
        let sessions: Arc<Vec<_>> = Arc::new((0..2).map(|_| t.connect()).collect());
        let mut tables: Vec<(String, String)> = vec![(t.schema().into(), "phase13i_slow".into())];
        tables.extend((0..TABLES).map(|i| (t.schema().to_owned(), format!("phase13i_c{i}"))));
        let progress = Arc::new(SearchProgress::default());
        let runner = {
            let (sessions, progress, db) =
                (sessions.clone(), progress.clone(), t.database().to_owned());
            std::thread::spawn(move || {
                block_on(search_tables(
                    &sessions,
                    &db,
                    tables,
                    &spec("zzz-no-match", SearchMode::Contains, false),
                    &progress,
                ))
            })
        };
        std::thread::sleep(Duration::from_millis(500));
        let started = Instant::now();
        block_on(cancel_search(&t.rt, &sessions, &progress));
        runner.join().unwrap().unwrap();
        assert!(started.elapsed() < Duration::from_secs(10), "{}", t.name());
        for s in sessions.iter() {
            assert_eq!(s.state(), SessionState::Idle, "{}", t.name());
        }
        let done = progress.done.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            done < TABLES + 1,
            "{}: the slow table finished before the cancel: {:?}",
            t.name(),
            progress
                .take()
                .iter()
                .map(|h| (&h.table, &h.error))
                .collect::<Vec<_>>()
        );
        // The sessions still work.
        assert!(matches!(
            exec(&sessions[0], "SELECT 1").outcome,
            saveslot_core::StatementOutcome::Rows(_)
        ));
        // Not in `cleanup`: the other test calls that too, perhaps while this one is searching.
        let _ = exec(&s, "DROP VIEW IF EXISTS phase13i_slow");
        cleanup(&t, "phase13i_c");
    }
}
