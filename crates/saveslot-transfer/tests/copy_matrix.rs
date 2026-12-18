//! Phase 13f: copying the type fixture between every pair of engines (SQLite, PostgreSQL,
//! CockroachDB, both directions and onto itself) with mapped types, its key and an index, then
//! comparing the copy with the fixture created natively on the target, as text, with `EXCEPT` both
//! ways. Columns whose values cannot survive a pair unchanged are listed with the reason. Tables
//! `phase13f_*`, dropped at the end.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::load::LoadSpec;
use saveslot_core::table_copy::{
    CopyExtras, CopyMode, SourceShape, copy_ddl, load_target, map_columns, select_sql,
};
use saveslot_core::{EngineKind, StatementOutcome};
use saveslot_pg::SessionHandle;
use saveslot_transfer::copy::copy_stream;
use saveslot_transfer::{BATCH_ROWS, Control, ErrorPolicy, TransferError};

const SKIP_MYSQL: &str = "copying between engines loads rows, which MySQL and MariaDB get in 16i";

const SOURCE: &str = "phase13f_src";
const COPY: &str = "phase13f_copy";
const REFERENCE: &str = "phase13f_ref";
const SOURCE2: &str = "phase13f_src2";
const COPY2: &str = "phase13f_copy2";

const COLUMNS: [&str; 12] = [
    "id", "b", "i", "n", "f", "t", "d", "ts", "tstz", "by", "j", "u",
];

/// Columns that cannot be equal after the copy, and why.
fn differs(from: EngineKind, to: EngineKind, column: &str) -> Option<&'static str> {
    use EngineKind::*;
    match (from, to, column) {
        // SQLite's NUMERIC affinity stores 30 digits as a double; servers keep them all.
        (Sqlite, Postgres | Cockroach, "n") => Some("SQLite rounded the source value"),
        _ => None,
    }
}

fn scalar(t: &Target, s: &SessionHandle, sql: &str) -> String {
    let r = exec(s, sql);
    ok(t, &r, sql);
    match r.outcome {
        StatementOutcome::Rows(rs) => rs.rows[0][0].as_str().unwrap_or("").to_owned(),
        other => panic!("{}: {sql}: {other:?}", t.name()),
    }
}

/// Copy `SOURCE` from `src` into `COPY` on `dst`.
fn copy(
    src: &Target,
    from: &SessionHandle,
    dst: &Target,
    to: &SessionHandle,
    mode: CopyMode,
    policy: ErrorPolicy,
) -> Result<saveslot_transfer::import::ImportSummary, TransferError> {
    copy_named(src, from, dst, to, (SOURCE, COPY), mode, policy)
}

/// Copy table `names.0` from `src` into `names.1` on `dst`.
fn copy_named(
    src: &Target,
    from: &SessionHandle,
    dst: &Target,
    to: &SessionHandle,
    (source, copy): (&str, &str),
    mode: CopyMode,
    policy: ErrorPolicy,
) -> Result<saveslot_transfer::import::ImportSummary, TransferError> {
    let desc = block_on(from.describe_table(src.database(), src.schema(), source)).unwrap();
    let columns = map_columns(src.engine, dst.engine, &desc.columns, &[]);
    let target = load_target(None, copy, &columns);
    let ddl = copy_ddl(
        dst.engine,
        &target,
        &columns,
        mode,
        &SourceShape::of(&desc),
        CopyExtras {
            indexes: true,
            foreign_keys: false,
        },
    )
    .unwrap();
    let spec = LoadSpec {
        target,
        setup_sql: ddl.setup,
        finish_sql: ddl.finish,
        truncate: false,
        disable_triggers: false,
        commit_every: None,
    };
    let sql = select_sql(src.schema(), source, &columns).unwrap() + " ORDER BY 1";
    let control = Control::default();
    block_on(async {
        let mut stream = from.stream(&sql, vec![], BATCH_ROWS, false).await.unwrap();
        let loader = to.load(spec).await.map_err(TransferError::Source)?;
        copy_stream(&mut stream, loader, columns.len(), policy, &control).await
    })
}

#[test]
fn the_type_fixture_copies_between_every_pair_of_engines() {
    let all = targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL);
    for src in &all {
        let from = src.connect();
        src.create_type_fixture(&from, SOURCE);
        exec(
            &from,
            &format!("CREATE INDEX phase13f_src_t_idx ON {SOURCE} (t)"),
        );
        for dst in &all {
            let pair = format!("{} → {}", src.name(), dst.name());
            let to = dst.connect();
            dst.drop_table(&to, COPY);
            dst.create_type_fixture(&to, REFERENCE);
            let s = copy(src, &from, dst, &to, CopyMode::Create, ErrorPolicy::Stop)
                .unwrap_or_else(|e| panic!("{pair}: {e}"));
            assert_eq!((s.loaded, s.rejected), (4, 0), "{pair}");
            let mut bad = Vec::new();
            for c in COLUMNS {
                if differs(src.engine, dst.engine, c).is_some() {
                    continue;
                }
                for (a, b) in [(COPY, REFERENCE), (REFERENCE, COPY)] {
                    let sql = format!(
                        "SELECT count(*) FROM (SELECT id, CAST({c} AS TEXT) FROM {a} \
                         EXCEPT SELECT id, CAST({c} AS TEXT) FROM {b}) AS x"
                    );
                    if scalar(dst, &to, &sql) != "0" {
                        let rows = format!(
                            "SELECT string_agg(CAST(id AS TEXT) || '=' || coalesce(CAST({c} AS TEXT), 'NULL'), ' | ') FROM {a}"
                        );
                        let rows = if dst.engine == EngineKind::Sqlite {
                            rows.replace("string_agg(", "group_concat(")
                        } else {
                            rows
                        };
                        bad.push(format!("{c} in {a}: {}", scalar(dst, &to, &rows)));
                        break;
                    }
                }
            }
            assert!(bad.is_empty(), "{pair}: {bad:#?}");
            // The key and the index came along: a duplicate id is refused.
            let dup = exec(&to, &format!("INSERT INTO {COPY} (id) VALUES (1)"));
            assert!(
                matches!(dup.outcome, StatementOutcome::Error(_)),
                "{pair}: the primary key was copied"
            );
            dst.drop_table(&to, COPY);
            dst.drop_table(&to, REFERENCE);
        }
        src.drop_table(&from, SOURCE);
    }
}

#[test]
fn replace_and_append_and_a_bad_row_under_each_policy() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        // The source streams on one session while the other loads.
        let (s, w) = (t.connect(), t.connect());
        let name = t.name();
        t.create_type_fixture(&s, SOURCE2);
        t.drop_table(&s, COPY2);
        // Same engine, same database: the copy is a second table.
        copy_named(
            &t,
            &s,
            &t,
            &w,
            (SOURCE2, COPY2),
            CopyMode::Create,
            ErrorPolicy::Stop,
        )
        .unwrap();
        // Appending the same rows again breaks the key on every row.
        let stop = copy_named(
            &t,
            &s,
            &t,
            &w,
            (SOURCE2, COPY2),
            CopyMode::Append,
            ErrorPolicy::Stop,
        );
        assert!(
            matches!(&stop, Err(TransferError::Row(e)) if e.row == 1),
            "{name}: {stop:?}"
        );
        assert_eq!(
            scalar(&t, &s, &format!("SELECT count(*) FROM {COPY2}")),
            "4"
        );
        exec(&s, &format!("DELETE FROM {COPY2} WHERE id IN (2, 4)"));
        let skip = copy_named(
            &t,
            &s,
            &t,
            &w,
            (SOURCE2, COPY2),
            CopyMode::Append,
            ErrorPolicy::SkipAndLog { max_errors: 10 },
        )
        .unwrap();
        assert_eq!((skip.loaded, skip.rejected), (2, 2), "{name}");
        assert_eq!(
            skip.errors[0].row, 1,
            "{name}: rows are numbered in the source"
        );
        let too_many = copy_named(
            &t,
            &s,
            &t,
            &w,
            (SOURCE2, COPY2),
            CopyMode::Append,
            ErrorPolicy::SkipAndLog { max_errors: 1 },
        );
        assert!(
            matches!(too_many, Err(TransferError::TooManyErrors { .. })),
            "{name}"
        );
        exec(&s, &format!("DELETE FROM {COPY2}"));
        exec(&s, &format!("INSERT INTO {COPY2} (id) VALUES (99)"));
        let replaced = copy_named(
            &t,
            &s,
            &t,
            &w,
            (SOURCE2, COPY2),
            CopyMode::Replace,
            ErrorPolicy::Stop,
        )
        .unwrap();
        assert_eq!(replaced.loaded, 4, "{name}");
        assert_eq!(
            scalar(
                &t,
                &s,
                &format!("SELECT count(*) FROM {COPY2} WHERE id = 99")
            ),
            "0",
            "{name}: replace starts from an empty table"
        );
        t.drop_table(&s, COPY2);
        t.drop_table(&s, SOURCE2);
    }
}
