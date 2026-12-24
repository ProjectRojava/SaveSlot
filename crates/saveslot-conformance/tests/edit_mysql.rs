//! Phase 16e: applying buffered edits on MySQL and MariaDB. One transaction, the optimistic
//! checks compare bytes (a collation would call `'a'`, `'A'` and `'a '` equal), a deadlock is
//! retried and a lost connection at `COMMIT` is never retried.
//!
//! Each test owns a table `phase16_edit_<test>` in the profile's database.

use std::time::Duration;

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::{
    ApplyError, ApplyOptions, CellInput, ChangeRef, ChangeSet, Chaos, EditPlan, PlanError,
    PlanOptions, RowKey, StatementOutcome, TxStatus, plan,
};
use saveslot_pg::SessionHandle;

fn mysql_targets() -> Vec<Target> {
    targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
        .collect()
}

fn run(t: &Target, s: &SessionHandle, sql: &str) {
    ok(t, &exec(s, sql), sql);
}

/// Rows `1..=5` named `abc`, `n2` … `n5`, with `qty` 10 … 50. `id` counts up from 100 for new rows.
fn fixture(t: &Target, s: &SessionHandle, table: &str) {
    run(t, s, &format!("DROP TABLE IF EXISTS {table}"));
    run(
        t,
        s,
        &format!(
            "CREATE TABLE {table} (id INT NOT NULL AUTO_INCREMENT PRIMARY KEY, \
             name VARCHAR(20) NOT NULL, qty INT NULL, big BIGINT NULL) \
             ENGINE=InnoDB AUTO_INCREMENT=100"
        ),
    );
    run(
        t,
        s,
        &format!(
            "INSERT INTO {table} (id, name, qty) VALUES \
             (1, 'abc', 10), (2, 'n2', 20), (3, 'n3', 30), (4, 'n4', 40), (5, 'n5', 50)"
        ),
    );
}

fn rows(t: &Target, s: &SessionHandle, sql: &str) -> Vec<Vec<Option<String>>> {
    let r = exec(s, sql);
    ok(t, &r, sql);
    let StatementOutcome::Rows(rs) = r.outcome else {
        panic!("{}: `{sql}` returned no rows", t.name());
    };
    rs.rows
        .iter()
        .map(|r| r.iter().map(|c| c.as_str().map(str::to_owned)).collect())
        .collect()
}

fn one(t: &Target, s: &SessionHandle, sql: &str) -> String {
    rows(t, s, sql)
        .first()
        .and_then(|r| r.first().cloned().flatten())
        .unwrap_or_else(|| "NULL".to_owned())
}

fn plan_for(t: &Target, s: &SessionHandle, table: &str, cs: &ChangeSet) -> EditPlan {
    let d = block_on(s.describe_table(t.database(), t.schema(), table)).expect("describe");
    plan(
        &d,
        cs,
        PlanOptions {
            read_only: false,
            engine: s.info().engine,
        },
    )
    .expect("plan")
}

fn key(v: &str) -> RowKey {
    RowKey(vec![v.to_owned()])
}

fn edit(cs: &mut ChangeSet, id: &str, col: &str, was: Option<&str>, now: &str) {
    cs.set_cell(
        &key(id),
        col,
        was.map(str::to_owned),
        CellInput::Value(now.to_owned()),
    )
    .expect("an editable row");
}

#[test]
fn an_insert_into_an_auto_increment_table_shows_the_generated_id() {
    const TABLE: &str = "phase16_edit_insert";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        let mut cs = ChangeSet::new();
        let first = cs.add_row();
        cs.set_new_cell(first, "name", Some(CellInput::Value("it's \\ ok".into())))
            .unwrap();
        let second = cs.add_row();
        cs.set_new_cell(second, "name", Some(CellInput::Value("日本語".into())))
            .unwrap();
        cs.set_new_cell(second, "qty", Some(CellInput::Value("7".into())))
            .unwrap();
        let third = cs.add_row();
        cs.set_new_cell(third, "id", Some(CellInput::Value("900".into())))
            .unwrap();
        cs.set_new_cell(third, "name", Some(CellInput::Value("explicit".into())))
            .unwrap();
        let p = plan_for(&t, &s, TABLE, &cs);
        let out = block_on(s.apply(p, ApplyOptions::default())).unwrap_or_else(|e| {
            panic!("{}: {e:?}", t.name());
        });
        let got: Vec<(u64, Vec<Option<String>>)> = out.inserted.clone();
        let v = |x: &str| Some(x.to_owned());
        assert_eq!(
            got,
            vec![
                (first, vec![v("100"), v("it's \\ ok"), None, None]),
                (second, vec![v("101"), v("日本語"), v("7"), None]),
                (third, vec![v("900"), v("explicit"), None, None]),
            ],
            "{}",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn a_change_of_only_the_case_of_a_value_is_a_conflict() {
    const TABLE: &str = "phase16_edit_case";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        // The grid read `abc`; somebody else makes it `ABC`.
        run(
            &t,
            &s,
            &format!("UPDATE {TABLE} SET name = 'ABC' WHERE id = 1"),
        );
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "name", Some("abc"), "mine");
        let p = plan_for(&t, &s, TABLE, &cs);
        let err = block_on(s.apply(p, ApplyOptions::default())).unwrap_err();
        assert!(
            matches!(&err, ApplyError::Conflict { origin } if *origin == ChangeRef::Update(key("1"))),
            "{}: {err:?}",
            t.name()
        );
        assert_eq!(
            one(&t, &s, &format!("SELECT name FROM {TABLE} WHERE id = 1")),
            "ABC",
            "{}: the other change stands",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn a_change_of_only_a_trailing_space_is_a_conflict() {
    const TABLE: &str = "phase16_edit_space";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        run(
            &t,
            &s,
            &format!("UPDATE {TABLE} SET name = 'abc ' WHERE id = 1"),
        );
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "name", Some("abc"), "mine");
        let p = plan_for(&t, &s, TABLE, &cs);
        let err = block_on(s.apply(p, ApplyOptions::default())).unwrap_err();
        assert!(
            matches!(err, ApplyError::Conflict { .. }),
            "{}: {err:?}",
            t.name()
        );
        // A delete checks the same.
        let mut del = ChangeSet::new();
        del.mark_delete(
            &key("1"),
            [("name".to_owned(), Some("abc".to_owned()))].into(),
        );
        let p = plan_for(&t, &s, TABLE, &del);
        let err = block_on(s.apply(p, ApplyOptions::default())).unwrap_err();
        assert!(
            matches!(err, ApplyError::Conflict { .. }),
            "{}: {err:?}",
            t.name()
        );
        assert_eq!(
            one(
                &t,
                &s,
                &format!("SELECT count(*) FROM {TABLE} WHERE id = 1")
            ),
            "1",
            "{}",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn a_concurrent_change_marks_the_row_and_nothing_is_applied() {
    const TABLE: &str = "phase16_edit_conflict";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        run(&t, &s, &format!("UPDATE {TABLE} SET qty = 99 WHERE id = 2"));
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "qty", Some("10"), "11");
        edit(&mut cs, "2", "qty", Some("20"), "21");
        let new = cs.add_row();
        cs.set_new_cell(new, "name", Some(CellInput::Value("never".into())))
            .unwrap();
        let p = plan_for(&t, &s, TABLE, &cs);
        let err = block_on(s.apply(p, ApplyOptions::default())).unwrap_err();
        assert!(
            matches!(&err, ApplyError::Conflict { origin } if *origin == ChangeRef::Update(key("2"))),
            "{}: {err:?}",
            t.name()
        );
        assert_eq!(
            rows(
                &t,
                &s,
                &format!("SELECT id, qty FROM {TABLE} WHERE id <= 2 ORDER BY id")
            ),
            [
                [Some("1".into()), Some("10".into())],
                [Some("2".into()), Some("99".into())]
            ],
            "{}: row 1 was rolled back too",
            t.name()
        );
        assert_eq!(
            one(&t, &s, &format!("SELECT count(*) FROM {TABLE}")),
            "5",
            "{}: the insert was rolled back",
            t.name()
        );
        assert_eq!(s.tx_status(), TxStatus::Idle, "{}", t.name());
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn an_update_that_changes_nothing_still_counts_as_matched() {
    const TABLE: &str = "phase16_edit_nochange";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        // `010` is the number the column already holds: the server matches the row and changes
        // nothing, and the plan must not read that as a lost row.
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "qty", Some("10"), "010");
        let p = plan_for(&t, &s, TABLE, &cs);
        block_on(s.apply(p, ApplyOptions::default())).unwrap_or_else(|e| {
            panic!("{}: {e:?}", t.name());
        });
        assert_eq!(
            one(&t, &s, &format!("SELECT qty FROM {TABLE} WHERE id = 1")),
            "10",
            "{}",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn a_huge_key_edits_only_its_own_row() {
    const TABLE: &str = "phase16_edit_bigkey";
    for t in mysql_targets() {
        let s = t.connect();
        run(&t, &s, &format!("DROP TABLE IF EXISTS {TABLE}"));
        run(
            &t,
            &s,
            &format!("CREATE TABLE {TABLE} (k BIGINT PRIMARY KEY, v VARCHAR(10))"),
        );
        run(
            &t,
            &s,
            &format!(
                "INSERT INTO {TABLE} VALUES (9223372036854775806, 'a'), (9223372036854775807, 'b')"
            ),
        );
        let mut cs = ChangeSet::new();
        cs.set_cell(
            &key("9223372036854775806"),
            "v",
            Some("a".into()),
            CellInput::Value("changed".into()),
        )
        .unwrap();
        let p = plan_for(&t, &s, TABLE, &cs);
        block_on(s.apply(p, ApplyOptions::default())).unwrap_or_else(|e| {
            panic!("{}: {e:?}", t.name());
        });
        assert_eq!(
            rows(&t, &s, &format!("SELECT k, v FROM {TABLE} ORDER BY k")),
            [
                [Some("9223372036854775806".into()), Some("changed".into())],
                [Some("9223372036854775807".into()), Some("b".into())]
            ],
            "{}: a key compared as a double would match both rows",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn a_read_only_session_refuses_before_begin() {
    const TABLE: &str = "phase16_edit_readonly";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        let ro = t.connect_read_only();
        let d = block_on(ro.describe_table(t.database(), t.schema(), TABLE)).unwrap();
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "qty", Some("10"), "11");
        // The planner refuses a read-only profile …
        assert_eq!(
            plan(
                &d,
                &cs,
                PlanOptions {
                    read_only: true,
                    engine: ro.info().engine
                }
            )
            .unwrap_err(),
            PlanError::ReadOnlyProfile
        );
        // … and the session refuses a plan made without that flag, without opening a transaction.
        let p = plan_for(&t, &ro, TABLE, &cs);
        let err = block_on(ro.apply(p, ApplyOptions::default())).unwrap_err();
        assert!(matches!(err, ApplyError::ReadOnly), "{}: {err:?}", t.name());
        assert_eq!(ro.tx_status(), TxStatus::Idle, "{}", t.name());
        assert_eq!(
            one(&t, &s, &format!("SELECT qty FROM {TABLE} WHERE id = 1")),
            "10",
            "{}",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn a_session_in_a_transaction_of_its_own_is_not_committed_by_an_apply() {
    const TABLE: &str = "phase16_edit_open_tx";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        // `START TRANSACTION` would commit this update behind the user's back.
        run(&t, &s, "START TRANSACTION");
        run(&t, &s, &format!("UPDATE {TABLE} SET qty = 77 WHERE id = 3"));
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "qty", Some("10"), "11");
        let p = plan_for(&t, &s, TABLE, &cs);
        let err = block_on(s.apply(p, ApplyOptions::default())).unwrap_err();
        assert!(
            matches!(err, ApplyError::Session(_)),
            "{}: {err:?}",
            t.name()
        );
        run(&t, &s, "ROLLBACK");
        assert_eq!(
            one(&t, &s, &format!("SELECT qty FROM {TABLE} WHERE id = 3")),
            "30",
            "{}: the user's transaction was theirs to roll back",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn a_deadlock_is_retried_and_succeeds() {
    const TABLE: &str = "phase16_edit_deadlock";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        let blocker = t.connect();
        // The applier edits qty of rows 1 then 2; the blocker takes 2, 3 and 4 first (the larger
        // transaction, so the server picks the applier as the deadlock victim), then wants row 1.
        run(&t, &blocker, "START TRANSACTION");
        run(
            &t,
            &blocker,
            &format!("UPDATE {TABLE} SET name = CONCAT(name, 'x') WHERE id IN (2, 3, 4)"),
        );
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "qty", Some("10"), "11");
        edit(&mut cs, "2", "qty", Some("20"), "21");
        let p = plan_for(&t, &s, TABLE, &cs);
        let applier = s.clone();
        // The closure's `Err` is the large `ApplyError`; the test only needs it by value.
        #[allow(clippy::result_large_err)]
        let running = std::thread::spawn(move || {
            block_on(applier.apply(
                p,
                ApplyOptions {
                    max_attempts: 5,
                    chaos: Chaos::None,
                },
            ))
        });
        // The applier now holds row 1 and waits for row 2.
        std::thread::sleep(Duration::from_millis(500));
        let r = exec(
            &blocker,
            &format!("UPDATE {TABLE} SET name = CONCAT(name, 'y') WHERE id = 1"),
        );
        ok(&t, &r, "the blocker's update of row 1");
        std::thread::sleep(Duration::from_millis(300));
        run(&t, &blocker, "COMMIT");
        let out = running
            .join()
            .expect("the applier thread")
            .unwrap_or_else(|e| {
                panic!("{}: {e:?}", t.name());
            });
        assert!(out.attempts >= 2, "{}: attempts {}", t.name(), out.attempts);
        assert_eq!(
            rows(
                &t,
                &s,
                &format!("SELECT id, qty, name FROM {TABLE} WHERE id <= 2 ORDER BY id")
            ),
            [
                [Some("1".into()), Some("11".into()), Some("abcy".into())],
                [Some("2".into()), Some("21".into()), Some("n2x".into())]
            ],
            "{}",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn retries_stop_at_the_attempt_limit() {
    const TABLE: &str = "phase16_edit_retry_limit";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "qty", Some("10"), "11");
        let p = plan_for(&t, &s, TABLE, &cs);
        let err = block_on(s.apply(
            p,
            ApplyOptions {
                max_attempts: 3,
                chaos: Chaos::SerializationFailures(10),
            },
        ))
        .unwrap_err();
        assert!(
            matches!(err, ApplyError::RetriesExhausted { attempts: 3 }),
            "{}: {err:?}",
            t.name()
        );
        assert_eq!(
            one(&t, &s, &format!("SELECT qty FROM {TABLE} WHERE id = 1")),
            "10",
            "{}",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn a_lost_connection_at_commit_is_ambiguous_and_not_retried() {
    const TABLE: &str = "phase16_edit_ambiguous";
    for t in mysql_targets() {
        let s = t.connect();
        fixture(&t, &s, TABLE);
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "qty", Some("10"), "11");
        let p = plan_for(&t, &s, TABLE, &cs);
        let err = block_on(s.apply(
            p,
            ApplyOptions {
                max_attempts: 5,
                chaos: Chaos::KillBeforeCommit,
            },
        ))
        .unwrap_err();
        assert!(
            matches!(err, ApplyError::Ambiguous(_)),
            "{}: {err:?}",
            t.name()
        );
        // The server dropped the uncommitted transaction with the connection.
        let side = t.connect();
        assert_eq!(
            one(&t, &side, &format!("SELECT qty FROM {TABLE} WHERE id = 1")),
            "10",
            "{}",
            t.name()
        );
        run(&t, &side, &format!("DROP TABLE {TABLE}"));
    }
}

#[test]
fn binary_bit_set_and_enum_cells_are_written_from_the_text_the_grid_shows() {
    const TABLE: &str = "phase16_edit_typed";
    for t in mysql_targets() {
        let s = t.connect();
        run(&t, &s, &format!("DROP TABLE IF EXISTS {TABLE}"));
        run(
            &t,
            &s,
            &format!(
                "CREATE TABLE {TABLE} (id INT NOT NULL PRIMARY KEY, b BLOB NULL, vb VARBINARY(8) NULL, \
                 bt BIT(8) NULL, st SET('a','b c','d') NULL, en ENUM('x','it''s') NULL)"
            ),
        );
        run(
            &t,
            &s,
            &format!(
                "INSERT INTO {TABLE} VALUES (1, 0x0001, 0x02, b'101', 'a', 'x'), \
                 (2, NULL, NULL, NULL, NULL, NULL)"
            ),
        );
        let mut cs = ChangeSet::new();
        edit(&mut cs, "1", "b", Some("\\x0001"), "\\x00ff7f");
        edit(&mut cs, "1", "vb", Some("\\x02"), "plain");
        edit(&mut cs, "1", "bt", Some("5"), "255");
        edit(&mut cs, "1", "st", Some("a"), "a,d");
        edit(&mut cs, "1", "en", Some("x"), "it's");
        edit(&mut cs, "2", "b", None, "\\x");
        edit(&mut cs, "2", "bt", None, "0");
        let p = plan_for(&t, &s, TABLE, &cs);
        block_on(s.apply(p, ApplyOptions::default()))
            .unwrap_or_else(|e| panic!("{}: {e:?}", t.name()));
        let read = |id: u32, col: &str| {
            one(
                &t,
                &s,
                &format!("SELECT {col} FROM {TABLE} WHERE id = {id}"),
            )
        };
        assert_eq!(read(1, "LOWER(HEX(b))"), "00ff7f", "{}", t.name());
        assert_eq!(
            read(1, "LOWER(HEX(vb))"),
            "706c61696e",
            "{}: text kept as typed",
            t.name()
        );
        assert_eq!(read(1, "CAST(bt AS UNSIGNED)"), "255", "{}", t.name());
        assert_eq!(read(1, "st"), "a,d", "{}", t.name());
        assert_eq!(read(1, "en"), "it's", "{}", t.name());
        assert_eq!(
            read(2, "HEX(b)"),
            "",
            "{}: an empty blob, not NULL",
            t.name()
        );
        assert_eq!(read(2, "CAST(bt AS UNSIGNED)"), "0", "{}", t.name());
        // Geometry shows as hex, which is not geometry: the server refuses it, nothing changes.
        run(&t, &s, &format!("ALTER TABLE {TABLE} ADD g GEOMETRY NULL"));
        run(
            &t,
            &s,
            &format!("UPDATE {TABLE} SET g = ST_GeomFromText('POINT(1 2)') WHERE id = 1"),
        );
        let mut cs = ChangeSet::new();
        let shown = format!("\\x{}", read(1, "LOWER(HEX(g))"));
        edit(&mut cs, "1", "g", Some(&shown), "\\x0102");
        let p = plan_for(&t, &s, TABLE, &cs);
        let err = block_on(s.apply(p, ApplyOptions::default())).unwrap_err();
        assert!(
            matches!(err, ApplyError::Db { .. }),
            "{}: {err:?}",
            t.name()
        );
        assert_eq!(read(1, "ST_AsText(g)"), "POINT(1 2)", "{}", t.name());
        run(&t, &s, &format!("DROP TABLE {TABLE}"));
    }
}
