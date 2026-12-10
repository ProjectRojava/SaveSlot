//! Phase 12b risk check: the cost of parsing a wide result into typed values. Run on demand:
//!
//! `cargo test -p saveslot-core --release --test value_parse_cost -- --ignored --nocapture`
//!
//! 100,000 rows × 30 columns of typical server text (ten kinds of column, three of each), parsed
//! once, as local sort or the aggregate panel would over a fully loaded result. The assertion only
//! guards the order of magnitude the phase plan relies on (a whole-result pass stays well under a
//! few seconds); the measured figure is recorded in the 12b phase doc.

use std::time::Instant;

use saveslot_core::value::{Scalar, TypeCategory, Value, parse};

const ROWS: usize = 100_000;

fn column(kind: usize, row: usize) -> (TypeCategory, String) {
    let s = TypeCategory::Scalar;
    match kind % 10 {
        0 => (s(Scalar::Int), (row as i64 * 7919 - 400_000).to_string()),
        1 => (s(Scalar::Numeric), format!("{}.{:02}", row * 31, row % 100)),
        2 => (s(Scalar::Float64), format!("{}", row as f64 / 7.0)),
        3 => (s(Scalar::Text), format!("customer-{row}@example.com")),
        4 => (
            s(Scalar::Bool),
            if row.is_multiple_of(2) { "t" } else { "f" }.to_owned(),
        ),
        5 => (
            s(Scalar::TimestampTz),
            format!(
                "2026-{:02}-{:02} 10:{:02}:{:02}.{:06}+00",
                row % 12 + 1,
                row % 28 + 1,
                row % 60,
                row % 59,
                row % 999_999
            ),
        ),
        6 => (
            s(Scalar::Date),
            format!("20{:02}-{:02}-{:02}", row % 100, row % 12 + 1, row % 28 + 1),
        ),
        7 => (
            s(Scalar::Uuid),
            format!("a0eebc99-9c0b-4ef8-bb6d-{:012x}", row),
        ),
        8 => (
            s(Scalar::Interval),
            format!("{} days {:02}:00:00", row % 400, row % 24),
        ),
        _ => (
            TypeCategory::Array(Scalar::Int),
            format!("{{{row},{},NULL}}", row + 1),
        ),
    }
}

#[test]
#[ignore = "measurement; run with --release --ignored"]
fn parsing_a_wide_result_stays_cheap() {
    let cells: Vec<Vec<(TypeCategory, String)>> = (0..ROWS)
        .map(|r| (0..30).map(|c| column(c, r)).collect())
        .collect();
    let start = Instant::now();
    let mut typed = 0usize;
    for row in &cells {
        for (category, text) in row {
            if !matches!(parse(*category, text), Value::Other(_)) {
                typed += 1;
            }
        }
    }
    let elapsed = start.elapsed();
    let per_cell = elapsed.as_nanos() as f64 / (ROWS * 30) as f64;
    println!(
        "parsed {} cells ({typed} typed) in {elapsed:?}: {per_cell:.0} ns per cell",
        ROWS * 30
    );
    assert_eq!(typed, ROWS * 30, "every sample cell is typed");
    assert!(elapsed.as_secs_f64() < 5.0, "{elapsed:?}");
}
