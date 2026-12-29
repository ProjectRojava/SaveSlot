//! Latency thresholds that fail the build (Phase 11m). They only compile into optimised test
//! builds (`cargo test --release -p saveslot-lang perf_gates`): a debug build says nothing about
//! the speed users get. Thresholds sit well above the measured numbers in
//! `docs/metrics/parser.md`, so a slow CI runner passes and an accidental quadratic does not.

use std::time::{Duration, Instant};

use saveslot_core::EngineKind;
use saveslot_sql::Dialect;

use crate::bench_inputs::{analysis_for, big_statement, completion_point, fifty_thousand_lines};
use crate::completions;

/// What one completion may take, on PostgreSQL and on MySQL alike.
const COMPLETION_BUDGET: Duration = Duration::from_millis(50);

fn p95(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    samples[samples.len() * 95 / 100]
}

#[test]
fn parsing_fifty_thousand_lines_stays_under_a_second() {
    let file = fifty_thousand_lines();
    let samples = (0..5)
        .map(|_| {
            let t = Instant::now();
            let tree = saveslot_sql::parse(&file, Dialect::Postgres);
            std::hint::black_box(&tree);
            t.elapsed()
        })
        .collect();
    let slowest = p95(samples);
    println!("p95 {slowest:.1?}");
    assert!(slowest < Duration::from_millis(750), "{slowest:?}");
}

#[test]
fn analysing_a_long_statement_against_ten_thousand_tables_stays_under_fifty_milliseconds() {
    let model = crate::fixtures::large(EngineKind::Postgres);
    let sql = big_statement();
    let samples = (0..30)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(analysis_for(&sql, model.clone()));
            t.elapsed()
        })
        .collect();
    let slowest = p95(samples);
    println!("p95 {slowest:.1?}");
    assert!(slowest < COMPLETION_BUDGET, "{slowest:?}");
}

/// The routine tab asks this at every key press. Counting lines from the top for each step took
/// seconds here.
#[test]
fn the_steps_of_twenty_thousand_statements_are_found_in_half_a_second() {
    let body = "    total := total + f(1, p_a) * 2;\n".repeat(20_000);
    let text = format!(
        "CREATE FUNCTION f(p_a int) RETURNS int LANGUAGE plpgsql AS $$\n\
         DECLARE total int := 0;\nBEGIN\n{body}    RETURN total;\nEND $$"
    );
    let samples = (0..3)
        .map(|_| {
            let t = Instant::now();
            assert_eq!(crate::recordable(&text).map(|r| r.steps.len()), Ok(20_002));
            t.elapsed()
        })
        .collect();
    let slowest = p95(samples);
    println!("p95 {slowest:.1?}");
    assert!(slowest < Duration::from_millis(500), "{slowest:?}");
}

#[test]
fn completion_p95_stays_inside_the_fifty_millisecond_budget() {
    let (analysis, offset) = completion_point(crate::fixtures::large(EngineKind::Postgres));
    let samples = (0..200)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(completions(&analysis, offset));
            t.elapsed()
        })
        .collect();
    let slowest = p95(samples);
    println!("p95 {slowest:.1?}");
    assert!(slowest < COMPLETION_BUDGET, "{slowest:?}");
}

/// The synthetic model of `shape`, read as MySQL databases.
fn mysql_model(shape: saveslot_model::synthetic::Shape) -> std::sync::Arc<crate::ModelSnapshot> {
    let db = saveslot_model::synthetic::large_model(shape);
    std::sync::Arc::new(crate::ModelSnapshot::new(
        EngineKind::MySql,
        std::sync::Arc::new(db),
    ))
}

fn mysql_completion_p95(shape: saveslot_model::synthetic::Shape) -> Duration {
    let model = mysql_model(shape);
    crate::bench_inputs::mysql_completion_points(model, "schema_00", "table_00_00000")
        .iter()
        .map(|(analysis, offset)| {
            p95((0..100)
                .map(|_| {
                    let t = Instant::now();
                    std::hint::black_box(completions(analysis, *offset));
                    t.elapsed()
                })
                .collect())
        })
        .max()
        .unwrap_or_default()
}

#[test]
fn completion_on_a_thousand_mysql_tables_meets_the_postgres_budget() {
    let slowest = mysql_completion_p95(saveslot_model::synthetic::Shape {
        schemas: 4,
        tables: 1_000,
        columns_per_table: 20,
        views: 500,
        functions: 200,
    });
    println!("p95 {slowest:.1?}");
    assert!(slowest < COMPLETION_BUDGET, "{slowest:?}");
}

#[test]
#[ignore = "builds the 10,000-table model; run with --release -- --ignored"]
fn completion_on_ten_thousand_mysql_tables_meets_the_postgres_budget() {
    let slowest = mysql_completion_p95(saveslot_model::synthetic::Shape::LARGE);
    println!("p95 {slowest:.1?}");
    assert!(slowest < COMPLETION_BUDGET, "{slowest:?}");
}
