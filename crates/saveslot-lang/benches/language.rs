//! Latency of the three things the editor does on every pause (Phase 11m): parse a big file,
//! analyse a long statement against a 10k-table model, and complete at the caret.
//! `cargo bench -p saveslot-lang --features testing`; the thresholds that fail CI live in
//! `src/perf_gates.rs` so they run under plain `cargo test --release`.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use saveslot_core::EngineKind;
use saveslot_lang::bench_inputs::{analysis_for, big_statement, fifty_thousand_lines};
use saveslot_lang::{SqlDialect, completions};

fn benches(c: &mut Criterion) {
    let file = fifty_thousand_lines();
    c.bench_function("parse 50k lines", |b| {
        b.iter(|| saveslot_sql::parse(black_box(&file), SqlDialect::Postgres));
    });
    let model = saveslot_lang::fixtures::large(EngineKind::Postgres);
    let stmt = big_statement();
    c.bench_function("analyse 200-line statement, 10k tables", |b| {
        b.iter(|| analysis_for(black_box(&stmt), model.clone()));
    });
    let (analysis, offset) = saveslot_lang::bench_inputs::completion_point(model);
    c.bench_function("complete a column, 10k tables", |b| {
        b.iter(|| completions(black_box(&analysis), offset));
    });
}

criterion_group!(language, benches);
criterion_main!(language);
