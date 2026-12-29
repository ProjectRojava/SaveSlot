//! Latency of what the editor does on every pause (Phase 11m): parse a big file, analyse and check
//! a long statement against a 10k-table model, and complete at the caret. Also formatting, and one
//! key press in Search Everywhere. The numbers of a release are in `docs/perf/`.
//! `cargo bench -p saveslot-lang --features testing`; the thresholds that fail CI live in
//! `src/perf_gates.rs` so they run under plain `cargo test --release`.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use saveslot_core::EngineKind;
use saveslot_lang::bench_inputs::{analysis_for, big_statement, fifty_thousand_lines};
use saveslot_lang::{
    FormatStyle, InspectionProfile, SqlDialect, completions, format_text, inspect,
};
use saveslot_model::synthetic::{Shape, large_model};
use saveslot_model::{Boosts, SearchIndex, fuzzy_match};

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
    let profile = InspectionProfile::default();
    c.bench_function("analyse and inspect 200-line statement, 10k tables", |b| {
        b.iter(|| inspect(&analysis_for(black_box(&stmt), model.clone()), &profile));
    });
    let script: String = file.split_inclusive('\n').take(2_000).collect();
    c.bench_function("format 2,000 lines", |b| {
        b.iter(|| {
            let style = FormatStyle::default();
            format_text(black_box(&script), SqlDialect::Postgres, &style)
        });
    });
    let index = SearchIndex::build([&large_model(Shape {
        tables: 30_000,
        columns_per_table: 2,
        views: 15_000,
        functions: 5_000,
        ..Shape::LARGE
    })]);
    assert!(index.len() >= 50_000);
    let files: Vec<String> = (0..5_000)
        .map(|i| format!("reports/{:02}/monthly_total_{i:04}.sql", i % 40))
        .collect();
    c.bench_function("search 50k objects and 5k files", |b| {
        b.iter(|| {
            let query = black_box("t_05_0");
            let files = files.iter().filter_map(|f| fuzzy_match(f, query)).count();
            (index.search(query, Boosts::default(), 50), files)
        });
    });
    let (analysis, offset) = saveslot_lang::bench_inputs::completion_point(model);
    c.bench_function("complete a column, 10k tables", |b| {
        b.iter(|| completions(black_box(&analysis), offset));
    });
}

criterion_group!(language, benches);
criterion_main!(language);
