//! Phase 12f acceptance (criterion 2, ADR-034 §4): the aggregate panel's figures over 100k
//! selected `numeric` cells equal the server's own `sum()`, `avg()`, `min()`, `max()` and counts,
//! as text. SQLite has no decimals, so it gets integers there and its float `avg` is compared as a
//! float. Table `phase12_agg`, dropped at the end.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets_skipping};
use saveslot_core::EngineKind;
use saveslot_core::aggregate::{Stat, aggregate};
use std::sync::Arc;
use std::time::Duration;

use saveslot_core::value::TypeCategory;
use saveslot_core::{ExecOptions, ResultSet, StatementOutcome, dialect_for};
use saveslot_pg::SessionHandle;

const SKIP_MYSQL: &str =
    "panel aggregates need typed cells (16e) and the fixture uses PostgreSQL's generate_series";

const TABLE: &str = "phase12_agg";
const N: usize = 100_000;

/// The rows of `sql` with their column types, as the editor runs a statement.
fn rows(t: &Target, s: &SessionHandle, sql: &str) -> Arc<ResultSet> {
    let opts = ExecOptions {
        max_rows: Some(N + 1),
        statement_timeout: Some(Duration::from_secs(120)),
    };
    let r = block_on(s.execute(sql, opts)).expect("the session is open");
    ok(t, &r, sql);
    let StatementOutcome::Rows(rs) = r.outcome else {
        panic!("{}: `{sql}` returned no rows", t.name());
    };
    rs
}

fn query(t: &Target, s: &SessionHandle, sql: &str) -> Vec<Vec<Option<String>>> {
    rows(t, s, sql)
        .rows
        .iter()
        .map(|r| r.iter().map(|c| c.as_str().map(str::to_owned)).collect())
        .collect()
}

fn text(s: &Stat) -> Option<&str> {
    match s {
        Stat::Exact(t) | Stat::Approximate(t) => Some(t),
        _ => None,
    }
}

#[test]
fn panel_aggregates_over_100k_numeric_cells_equal_the_servers() {
    for t in targets_skipping(&MYSQL_FAMILY, SKIP_MYSQL) {
        let s = t.connect();
        t.drop_table(&s, TABLE);
        let sqlite = t.engine == EngineKind::Sqlite;
        // Mixed signs, a NULL every 97 rows, scale 3 on the servers.
        let value = "((g * 7919) % 1000003 - 500000)";
        let value = if sqlite {
            value.to_owned()
        } else {
            format!("{value} * 0.001")
        };
        let source = if sqlite {
            format!(
                "WITH RECURSIVE s(g) AS (SELECT 1 UNION ALL SELECT g + 1 FROM s WHERE g < {N}) \
                 SELECT g, CASE WHEN g % 97 = 0 THEN NULL ELSE {value} END FROM s"
            )
        } else {
            format!(
                "SELECT g, CASE WHEN g % 97 = 0 THEN NULL ELSE {value} END \
                 FROM generate_series(1, {N}) AS g"
            )
        };
        for sql in [
            format!("CREATE TABLE {TABLE} (id INTEGER PRIMARY KEY, x NUMERIC)"),
            format!("INSERT INTO {TABLE} (id, x) {source}"),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }

        let rs = rows(&t, &s, &format!("SELECT x FROM {TABLE}"));
        assert_eq!(rs.rows.len(), N, "{}", t.name());
        let category =
            TypeCategory::of_column(dialect_for(t.engine), rs.columns.first().expect("x"));
        let a = aggregate(
            t.engine,
            rs.rows
                .iter()
                .map(|r| (category, r.first().and_then(|c| c.as_str()))),
        );

        let cast = if sqlite { "" } else { "::text" };
        let server = query(
            &t,
            &s,
            &format!(
                "SELECT count(*){cast}, count(x){cast}, count(DISTINCT x){cast}, sum(x){cast}, \
                 avg(x){cast}, min(x){cast}, max(x){cast} FROM {TABLE}"
            ),
        );
        let server = server.first().expect("one row");
        let got = |i: usize| server.get(i).cloned().flatten().unwrap_or_default();
        let who = t.name();
        assert_eq!(a.count.to_string(), got(0), "{who}: count");
        assert_eq!(a.non_null.to_string(), got(1), "{who}: count non-null");
        assert_eq!(a.distinct.to_string(), got(2), "{who}: distinct");
        assert_eq!(a.sum, Stat::Exact(got(3)), "{who}: sum");
        if sqlite {
            let ours: f64 = text(&a.avg).expect("avg").parse().expect("a float");
            let theirs: f64 = got(4).parse().expect("a float");
            assert!(
                (ours - theirs).abs() <= theirs.abs() * 1e-12,
                "{who}: avg {ours} {theirs}"
            );
        } else {
            assert_eq!(a.avg, Stat::Exact(got(4)), "{who}: avg");
        }
        assert_eq!(a.min, Stat::Exact(got(5)), "{who}: min");
        assert_eq!(a.max, Stat::Exact(got(6)), "{who}: max");
        t.drop_table(&s, TABLE);
    }
}
