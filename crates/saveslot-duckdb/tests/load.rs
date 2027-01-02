//! Loading rows (ADR-109): text staged in a temporary table and cast by DuckDB as it is inserted,
//! all or nothing, since there are no savepoints.

mod common;

use common::{EVERY_TYPE, check, memory, profile, rows, run, text};
use saveslot_core::load::{Creates, LoadColumn, LoadSpec, LoadTarget};
use saveslot_core::{Cell, CoreError, DuckDbOpenMode, TxStatus};
use saveslot_duckdb::Engine;

fn engine() -> Engine {
    Engine::open(&memory()).unwrap()
}

fn spec(table: &str, columns: &[(&str, &str)]) -> LoadSpec {
    LoadSpec {
        target: LoadTarget {
            schema: None,
            table: table.into(),
            columns: columns
                .iter()
                .map(|(name, type_name)| LoadColumn {
                    name: (*name).into(),
                    type_name: (*type_name).into(),
                })
                .collect(),
        },
        creates: None,
        setup_sql: vec![],
        finish_sql: vec![],
        truncate: false,
        disable_triggers: false,
        commit_every: None,
    }
}

fn row(values: &[&str]) -> Vec<Cell> {
    values.iter().map(|v| Cell::text(*v)).collect()
}

fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn count(engine: &mut Engine, table: &str) -> String {
    let result = rows(engine, &format!("SELECT count(*) FROM {table}"));
    text(&result)[0][0].unwrap().to_owned()
}

#[test]
fn every_type_loads_and_reads_back_equal() {
    let mut engine = engine();
    let columns: Vec<(String, &str)> = EVERY_TYPE
        .iter()
        .enumerate()
        .map(|(i, (ty, _))| (format!("c{i}"), *ty))
        .collect();
    let list: Vec<String> = columns.iter().map(|(n, t)| format!("{n} {t}")).collect();
    run(
        &mut engine,
        &format!("CREATE TABLE phase19_types ({})", list.join(", ")),
    )
    .unwrap();
    let columns: Vec<(&str, &str)> = columns.iter().map(|(n, t)| (n.as_str(), *t)).collect();
    let load = spec("phase19_types", &columns);
    let written: Vec<Cell> = EVERY_TYPE.iter().map(|(_, v)| Cell::text(*v)).collect();

    engine.load_begin(&load).unwrap();
    let report = engine.load_rows(&load.target, &[written], true).unwrap();
    assert_eq!(
        (report.loaded, report.failed.len()),
        (1, 0),
        "{:?}",
        report.failed
    );
    engine.load_finish(&[]).unwrap();

    for (i, (ty, value)) in EVERY_TYPE.iter().enumerate() {
        check(
            &mut engine,
            &format!(
                "(SELECT c{i} FROM phase19_types) IS NOT DISTINCT FROM {}::{ty}",
                quoted(value)
            ),
        );
    }
}

#[test]
fn backslash_x_text_loads_as_the_bytes_it_spells_under_every_name_for_a_blob() {
    let mut engine = engine();
    run(
        &mut engine,
        "CREATE TABLE phase19_bytes (a BLOB, b BYTEA, c VARBINARY)",
    )
    .unwrap();
    let load = spec(
        "phase19_bytes",
        &[("a", "BLOB"), ("b", "bytea"), ("c", "varbinary")],
    );
    engine.load_begin(&load).unwrap();
    let value = r"\x00ff10";
    engine
        .load_rows(&load.target, &[row(&[value, value, value])], true)
        .unwrap();
    engine.load_finish(&[]).unwrap();
    let result = rows(
        &mut engine,
        "SELECT octet_length(a), octet_length(b), octet_length(c) FROM phase19_bytes",
    );
    assert_eq!(text(&result), [[Some("3"), Some("3"), Some("3")]]);
}

#[test]
fn a_bad_value_names_its_row_and_column_and_leaves_the_table_as_it_was() {
    let mut engine = engine();
    run(
        &mut engine,
        "CREATE TABLE phase19_bad (id INTEGER PRIMARY KEY, n INTEGER NOT NULL, xs INTEGER[])",
    )
    .unwrap();
    run(&mut engine, "INSERT INTO phase19_bad VALUES (1, 1, [1])").unwrap();
    let columns = [("id", "INTEGER"), ("n", "INTEGER"), ("xs", "INTEGER[]")];
    let load = spec("phase19_bad", &columns);

    for (bad, column, reason, state) in [
        (
            row(&["4", "4", "[1, 'x']"]),
            "\"xs\"",
            "Could not convert",
            "22",
        ),
        (
            vec![Cell::text("4"), Cell::Null, Cell::text("[4]")],
            "\"n\"",
            "NULL",
            "23502",
        ),
    ] {
        engine.load_begin(&load).unwrap();
        let good = [row(&["2", "2", "[2]"])];
        engine.load_rows(&load.target, &good, true).unwrap();
        let batch = [row(&["3", "3", "[3]"]), bad, row(&["5", "5", "[5]"])];
        let report = engine.load_rows(&load.target, &batch, true).unwrap();
        assert_eq!(report.loaded, 0);
        let [ref failed] = report.failed[..] else {
            panic!("{:?}", report.failed)
        };
        assert_eq!(failed.index, 1);
        let message = &failed.error.message;
        assert!(
            message.contains(column) && message.contains(reason),
            "{message}"
        );
        assert!(
            failed.error.sqlstate.starts_with(state),
            "{:?}",
            failed.error
        );
        // Nothing of the load is left to commit.
        assert!(engine.load_finish(&[]).is_err());
        assert_eq!(count(&mut engine, "phase19_bad"), "1");
        assert_eq!(engine.tx_status(), TxStatus::Idle);
    }

    // A key that is already there: DuckDB names the key, and no row is guessed at.
    engine.load_begin(&load).unwrap();
    let taken = engine.load_rows(&load.target, &[row(&["1", "1", "[1]"])], true);
    let Err(CoreError::Db(e)) = taken else {
        panic!("{taken:?}")
    };
    assert!(e.message.contains("id: 1"), "{}", e.message);
    engine.load_abort();
    assert_eq!(count(&mut engine, "phase19_bad"), "1");
}

#[test]
fn skipping_bad_rows_is_refused_because_there_are_no_savepoints() {
    let mut engine = engine();
    run(&mut engine, "CREATE TABLE phase19_skip (id INTEGER)").unwrap();
    let load = spec("phase19_skip", &[("id", "INTEGER")]);
    engine.load_begin(&load).unwrap();
    let refused = engine.load_rows(&load.target, &[row(&["1"])], false);
    let message = refused.unwrap_err().to_string();
    assert!(message.contains("no savepoints"), "{message}");
    // Named as the wizard names the option, and unpunctuated: the app closes the sentence.
    assert!(message.ends_with("“Stop and load nothing”"), "{message}");
    engine.load_abort();
    assert_eq!(count(&mut engine, "phase19_skip"), "0");
}

#[test]
fn a_read_only_session_refuses_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("phase19_ro.duckdb");
    let mut writer = Engine::open(&profile(&path, DuckDbOpenMode::Create)).unwrap();
    run(&mut writer, "CREATE TABLE phase19_ro AS SELECT 1 AS id").unwrap();
    let mut read_only = profile(&path, DuckDbOpenMode::ReadWrite);
    read_only.read_only = true;
    let mut reader = Engine::open(&read_only).unwrap();
    let mut load = spec("phase19_ro", &[("id", "INTEGER")]);
    load.truncate = true;
    let refused = reader.load_begin(&load).unwrap_err().to_string();
    assert!(refused.contains("read-only"), "{refused}");
    assert_eq!(count(&mut writer, "phase19_ro"), "1");
}

/// The wizard lets the `CREATE TABLE` be edited, so it is checked like a typed statement.
#[test]
fn setup_and_finish_statements_pass_the_same_checks_as_typed_ones() {
    let mut engine = engine();
    let mut two = spec("phase19_two", &[("id", "INTEGER")]);
    two.setup_sql = vec!["CREATE TABLE phase19_two (id INTEGER); DROP TABLE phase19_two".into()];
    assert!(engine.load_begin(&two).is_err());
    assert_eq!(engine.tx_status(), TxStatus::Idle);

    let mut good = spec("phase19_two", &[("id", "INTEGER")]);
    good.setup_sql = vec!["CREATE TABLE phase19_two (id INTEGER)".into()];
    engine.load_begin(&good).unwrap();
    let finish = ["INSTALL httpfs".to_owned()];
    assert!(engine.load_finish(&finish).is_err());
    assert_eq!(engine.tx_status(), TxStatus::Idle);
    assert!(
        run(&mut engine, "SELECT * FROM phase19_two").is_err(),
        "the table stayed"
    );
}

#[test]
fn a_replaced_table_takes_keys_it_already_had_and_left_out_columns_their_default() {
    // In a file, as a transaction may write to only one database besides the temporary one.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("phase19_again.duckdb");
    let mut engine = Engine::open(&profile(&path, DuckDbOpenMode::Create)).unwrap();
    run(
        &mut engine,
        "CREATE TABLE phase19_again (id INTEGER PRIMARY KEY, note VARCHAR DEFAULT 'none')",
    )
    .unwrap();
    run(&mut engine, "INSERT INTO phase19_again VALUES (1, 'old')").unwrap();
    let mut load = spec("phase19_again", &[("id", "INTEGER")]);
    load.truncate = true;
    engine.load_begin(&load).unwrap();
    let report = engine.load_rows(&load.target, &[row(&["1"]), row(&["2"])], true);
    assert_eq!(report.unwrap().loaded, 2);
    engine.load_finish(&[]).unwrap();
    let result = rows(
        &mut engine,
        "SELECT id, note FROM phase19_again ORDER BY id",
    );
    assert_eq!(
        text(&result),
        [[Some("1"), Some("none")], [Some("2"), Some("none")]]
    );
}

/// SaveSlot picks `DECIMAL(38,10)` for a new number column, having seen only the first rows.
#[test]
fn a_new_number_column_refuses_what_it_would_round() {
    let mut engine = engine();
    let columns = [("n", "DECIMAL(38,10)")];
    let mut load = spec("phase19_round", &columns);
    load.creates = Some(Creates::NewTable);
    load.setup_sql = vec!["CREATE TABLE phase19_round (n DECIMAL(38,10))".into()];
    engine.load_begin(&load).unwrap();
    let fits = [row(&["0.0123456789"]), row(&["1.50000000000000"])];
    assert_eq!(
        engine.load_rows(&load.target, &fits, true).unwrap().loaded,
        2
    );
    let report = engine
        .load_rows(&load.target, &[row(&["1"]), row(&["0.12345678901"])], true)
        .unwrap();
    let [ref failed] = report.failed[..] else {
        panic!("{report:?}")
    };
    assert_eq!((report.loaded, failed.index), (0, 1));
    assert!(
        failed.error.message.contains("\"n\""),
        "{}",
        failed.error.message
    );
    assert!(
        failed.error.message.contains("round"),
        "{}",
        failed.error.message
    );
    engine.load_abort();

    // A table that was already there rounds as it always has.
    run(&mut engine, "CREATE TABLE phase19_round (n DECIMAL(38,10))").unwrap();
    let load = spec("phase19_round", &columns);
    engine.load_begin(&load).unwrap();
    let report = engine.load_rows(&load.target, &[row(&["0.12345678901"])], true);
    assert_eq!(report.unwrap().loaded, 1);
    engine.load_finish(&[]).unwrap();
}
