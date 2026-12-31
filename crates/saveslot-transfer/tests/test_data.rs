//! Phase 13j: test data on every engine. A fixture schema with foreign keys (customers,
//! products, orders, order items keyed by two foreign keys) is filled in foreign-key order with
//! the suggested plans; every row must satisfy every constraint, and every foreign key must point
//! at an existing row. The ignored benchmark is the acceptance run: 100k rows per table
//! (`SAVESLOT_PERF_TEST_DATA_ROWS`). Tables are `phase13j_*`, dropped at the end.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::time::Instant;

use saveslot_conformance::{DUCKDB_LOADS, Target, block_on, exec, ok, targets, targets_skipping};
use saveslot_core::test_data::{fk_order, plan_table};
use saveslot_core::{EngineKind, StatementOutcome};
use saveslot_transfer::Control;
use saveslot_transfer::generate::{GenerateJob, generate, preview, with_referenced_tables};

const TABLES: [&str; 4] = [
    "phase13j_items",
    "phase13j_orders",
    "phase13j_products",
    "phase13j_customers",
];

/// The tests share the fixture tables, so they run one at a time.
static FIXTURE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    FIXTURE.lock().unwrap_or_else(|e| e.into_inner())
}

fn setup(t: &Target) {
    let s = t.connect();
    for table in TABLES {
        let sql = format!("DROP TABLE IF EXISTS {table}");
        ok(t, &exec(&s, &sql), &sql);
    }
    for sql in [
        "CREATE TABLE phase13j_customers (id INTEGER PRIMARY KEY, email VARCHAR(40) NOT NULL UNIQUE, \
         first_name TEXT, city TEXT NOT NULL, created_at TIMESTAMP NOT NULL)",
        "CREATE TABLE phase13j_products (id INTEGER PRIMARY KEY, sku VARCHAR(12) NOT NULL UNIQUE, \
         name TEXT NOT NULL, price NUMERIC(8,2) NOT NULL, active BOOLEAN NOT NULL)",
        // Table constraints: MySQL reads and drops a `REFERENCES` written on a column.
        "CREATE TABLE phase13j_orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL, \
         placed_on DATE NOT NULL, note TEXT, \
         FOREIGN KEY (customer_id) REFERENCES phase13j_customers (id))",
        "CREATE TABLE phase13j_items (order_id INTEGER NOT NULL, \
         product_id INTEGER NOT NULL, qty SMALLINT NOT NULL, \
         PRIMARY KEY (order_id, product_id), \
         FOREIGN KEY (order_id) REFERENCES phase13j_orders (id), \
         FOREIGN KEY (product_id) REFERENCES phase13j_products (id))",
    ] {
        ok(t, &exec(&s, sql), sql);
    }
}

fn cleanup(t: &Target) {
    let s = t.connect();
    for table in TABLES {
        let sql = format!("DROP TABLE IF EXISTS {table}");
        ok(t, &exec(&s, &sql), &sql);
    }
}

fn count(t: &Target, sql: &str) -> i64 {
    let s = t.connect();
    match exec(&s, sql).outcome {
        StatementOutcome::Rows(rs) => rs
            .rows
            .first()
            .and_then(|r| r.first())
            .and_then(|c| c.as_str())
            .and_then(|v| v.parse().ok())
            .unwrap_or(-1),
        other => panic!("{}: {sql}: {other:?}", t.name()),
    }
}

/// Fill the fixture with `rows` per table (`rows / 2` for customers and products, so items
/// have key pairs to spare); seconds taken.
fn fill(t: &Target, rows: u64) -> f64 {
    let s = t.connect();
    let names: Vec<(String, String)> = TABLES
        .iter()
        .map(|n| (t.schema().to_owned(), (*n).to_owned()))
        .collect();
    let descs: Vec<_> = names
        .iter()
        .map(|(schema, table)| block_on(s.describe_table(t.database(), schema, table)).unwrap())
        .collect();
    let refs: Vec<_> = descs
        .iter()
        .flat_map(|d| {
            d.foreign_keys.iter().map(|f| {
                (
                    (f.schema.clone(), f.table.clone()),
                    (f.ref_schema.clone(), f.ref_table.clone()),
                )
            })
        })
        .collect();
    let order = fk_order(&names, &refs).unwrap();
    let ordered: Vec<&str> = order.iter().map(|&i| TABLES[i]).collect();
    assert_eq!(
        ordered.last().copied(),
        Some("phase13j_items"),
        "{}: {ordered:?}",
        t.name()
    );
    let jobs: Vec<GenerateJob> = order
        .iter()
        .map(|&i| {
            let plan = plan_table(t.engine, &descs[i]);
            assert!(
                plan.warnings().is_empty(),
                "{}: {:?}",
                t.name(),
                plan.warnings()
            );
            let parent = matches!(TABLES[i], "phase13j_customers" | "phase13j_products");
            GenerateJob {
                plan,
                rows: if parent { rows / 2 } else { rows },
                seed: 42 + i as u64,
            }
        })
        .collect();
    let control = Control {
        cancel: Arc::new(AtomicBool::new(false)),
        rows: Arc::new(AtomicU64::new(0)),
    };
    let started = Instant::now();
    let done =
        block_on(generate(&s, jobs, &control)).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
    assert_eq!(done.len(), 4);
    started.elapsed().as_secs_f64()
}

fn check(t: &Target, rows: i64) {
    let name = t.name();
    assert_eq!(
        count(t, "SELECT count(*) FROM phase13j_customers"),
        rows / 2,
        "{name}"
    );
    assert_eq!(
        count(t, "SELECT count(*) FROM phase13j_items"),
        rows,
        "{name}"
    );
    // Every foreign key points at an existing row (SQLite does not enforce them by default).
    for sql in [
        "SELECT count(*) FROM phase13j_orders o WHERE NOT EXISTS \
         (SELECT 1 FROM phase13j_customers c WHERE c.id = o.customer_id)",
        "SELECT count(*) FROM phase13j_items i WHERE NOT EXISTS \
         (SELECT 1 FROM phase13j_orders o WHERE o.id = i.order_id) OR NOT EXISTS \
         (SELECT 1 FROM phase13j_products p WHERE p.id = i.product_id)",
        "SELECT count(*) FROM phase13j_customers WHERE length(email) > 40 OR email NOT LIKE '%@%'",
        "SELECT count(*) FROM (SELECT email FROM phase13j_customers GROUP BY email HAVING count(*) > 1) d",
    ] {
        assert_eq!(count(t, sql), 0, "{name}: {sql}");
    }
}

#[test]
fn generated_rows_satisfy_every_constraint_on_every_engine() {
    let _fixture = lock();
    for t in targets_skipping(&[EngineKind::DuckDb], DUCKDB_LOADS) {
        setup(&t);
        // The preview is the start of what is loaded: same seed, same first rows.
        let s = t.connect();
        let desc =
            block_on(s.describe_table(t.database(), t.schema(), "phase13j_customers")).unwrap();
        let plan = plan_table(t.engine, &desc);
        let (cols, first) = block_on(preview(&s, plan.clone(), 7, 20, false)).unwrap();
        assert_eq!(first.len(), 20, "{}", t.name());
        assert!(cols.contains(&"email".to_owned()));
        fill(&t, 2_000);
        check(&t, 2_000);
        // A second run continues the keys after the first.
        let control = Control {
            cancel: Arc::new(AtomicBool::new(false)),
            rows: Arc::new(AtomicU64::new(0)),
        };
        block_on(generate(
            &s,
            vec![GenerateJob {
                plan,
                rows: 500,
                seed: 7,
            }],
            &control,
        ))
        .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        assert_eq!(
            count(&t, "SELECT count(*) FROM phase13j_customers"),
            1_500,
            "{}",
            t.name()
        );
        cleanup(&t);
    }
}

#[test]
fn a_table_whose_parent_is_empty_is_refused_and_nothing_is_kept() {
    let _fixture = lock();
    for t in targets() {
        setup(&t);
        let s = t.connect();
        let desc = block_on(s.describe_table(t.database(), t.schema(), "phase13j_orders")).unwrap();
        let control = Control {
            cancel: Arc::new(AtomicBool::new(false)),
            rows: Arc::new(AtomicU64::new(0)),
        };
        let err = block_on(generate(
            &s,
            vec![GenerateJob {
                plan: plan_table(t.engine, &desc),
                rows: 10,
                seed: 1,
            }],
            &control,
        ))
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("phase13j_customers has no rows"),
            "{}: {err}",
            t.name()
        );
        assert_eq!(count(&t, "SELECT count(*) FROM phase13j_orders"), 0);
        cleanup(&t);
    }
}

#[test]
fn referenced_tables_are_filled_first() {
    let _fixture = lock();
    for t in targets_skipping(&[EngineKind::DuckDb], DUCKDB_LOADS) {
        setup(&t);
        let s = t.connect();
        let desc = block_on(s.describe_table(t.database(), t.schema(), "phase13j_items")).unwrap();
        let plan = plan_table(t.engine, &desc);
        // Before the parents exist, the preview shows placeholders for their keys.
        let (_, rows) = block_on(preview(&s, plan.clone(), 3, 5, true)).unwrap();
        assert!(
            rows[0][0].as_str().is_some_and(|v| v.starts_with('…')),
            "{}",
            t.name()
        );
        let jobs = block_on(with_referenced_tables(
            &s,
            t.database(),
            GenerateJob {
                plan,
                rows: 300,
                seed: 3,
            },
            100,
        ))
        .unwrap();
        let order: Vec<&str> = jobs.iter().map(|j| j.plan.table.as_str()).collect();
        assert_eq!(order.len(), 4, "{}: {order:?}", t.name());
        assert_eq!(order.last(), Some(&"phase13j_items"));
        let pos = |n: &str| order.iter().position(|o| *o == n).unwrap();
        assert!(pos("phase13j_customers") < pos("phase13j_orders"));
        let control = Control {
            cancel: Arc::new(AtomicBool::new(false)),
            rows: Arc::new(AtomicU64::new(0)),
        };
        block_on(generate(&s, jobs, &control)).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        assert_eq!(
            count(&t, "SELECT count(*) FROM phase13j_items"),
            300,
            "{}",
            t.name()
        );
        assert_eq!(
            count(&t, "SELECT count(*) FROM phase13j_customers"),
            100,
            "{}",
            t.name()
        );
        cleanup(&t);
    }
}

#[test]
#[ignore = "benchmark"]
fn a_hundred_thousand_rows_per_table_load_without_constraint_errors() {
    let _fixture = lock();
    let rows: u64 = std::env::var("SAVESLOT_PERF_TEST_DATA_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100_000);
    for t in targets() {
        setup(&t);
        let secs = fill(&t, rows);
        check(&t, rows as i64);
        let total = rows * 3;
        println!(
            "{}: {total} rows into 4 tables in {secs:.1} s ({:.0} rows/s)",
            t.name(),
            total as f64 / secs
        );
        cleanup(&t);
    }
}
