//! Latency thresholds that fail the build (Phase 11m). They only compile into optimised test
//! builds (`cargo test --release -p saveslot-lang perf_gates`): a debug build says nothing about
//! the speed users get. Thresholds sit well above the measured numbers in
//! `docs/metrics/parser.md`, so a slow CI runner passes and an accidental quadratic does not.

use std::time::{Duration, Instant};

use saveslot_core::EngineKind;
use saveslot_sql::Dialect;

use crate::bench_inputs::{analysis_for, big_statement, completion_point, fifty_thousand_lines};
use crate::completions;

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
    assert!(slowest < Duration::from_millis(50), "{slowest:?}");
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
    assert!(slowest < Duration::from_millis(50), "{slowest:?}");
}
