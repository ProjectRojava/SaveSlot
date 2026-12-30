//! The aggregate panel's figures for a selection of cells (Phase 12f, ADR-034 §4): count, count
//! non-null, distinct count, sum, average, median, min and max. Sums of integers and `numeric` are
//! exact (`Decimal` with checked arithmetic) and the average is rounded the way each engine rounds
//! `avg()`, so the panel shows the server's own text:
//!
//! * PostgreSQL: `numeric` division scale (`select_div_scale` in `numeric.c`): at least 16
//!   significant digits, never fewer decimals than the sum has, ties away from zero.
//! * CockroachDB: 20 significant digits, ties away from zero, printed in the General Decimal
//!   Arithmetic form (`5E-8`, `6.17E+22`) as the server prints decimals.
//! * SQLite: `avg()` is a float there, so it is a float here.
//!
//! Floats are summed as `f64` (the server's summation order can differ in the last digit, so the
//! panel marks them approximate). A value `Decimal` cannot hold, or an overflow, makes `sum`/`avg`
//! unavailable with a reason, never an approximation. Pure and synchronous: the UI runs it off the
//! main thread for large selections.

use std::cmp::Ordering;
use std::collections::HashSet;

use rust_decimal::Decimal;

use crate::EngineKind;
use crate::value::{Scalar, TypeCategory, Value, canonical_text, compare_cells, parse};

/// One figure of the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stat {
    /// Exact text, as the server would print it.
    Exact(String),
    /// A float result: the server may differ in the last digits.
    Approximate(String),
    /// No non-NULL values (the server's aggregate is NULL).
    Null,
    /// Numeric aggregates over a selection that is not all numbers.
    NotNumeric,
    /// Numbers SaveSlot cannot compute exactly; the reason.
    Unavailable(&'static str),
}

/// The panel's figures for one selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Aggregates {
    pub count: usize,
    pub non_null: usize,
    pub distinct: usize,
    pub sum: Stat,
    pub avg: Stat,
    pub median: Stat,
    /// Cell texts; `Null` when every cell is NULL, `NotNumeric` when the columns' types differ.
    pub min: Stat,
    pub max: Stat,
}

const TOO_LARGE: &str = "value too large to compute exactly here";

fn is_numeric(scalar: Scalar) -> bool {
    matches!(
        scalar,
        Scalar::Int | Scalar::Numeric | Scalar::Float32 | Scalar::Float64
    )
}

/// The figures for `cells`, each with its column's category, in any order.
pub fn aggregate<'a>(
    engine: EngineKind,
    cells: impl IntoIterator<Item = (TypeCategory, Option<&'a str>)>,
) -> Aggregates {
    let mut count = 0;
    let mut values: Vec<(TypeCategory, &str)> = Vec::new();
    for (category, cell) in cells {
        count += 1;
        if let Some(text) = cell {
            values.push((category, text));
        }
    }
    let distinct = values
        .iter()
        .map(|(c, t)| {
            let scalar = match c {
                TypeCategory::Scalar(s) | TypeCategory::Array(s) | TypeCategory::Range(s) => *s,
            };
            // Equal values with different spellings (`1.0`, `1.00`) count once, as in SQL.
            let key = match parse(*c, t) {
                Value::Decimal(d) => d.normalize().to_string(),
                v => canonical_text(&v, scalar, engine),
            };
            (*c, key)
        })
        .collect::<HashSet<_>>()
        .len();
    let (min, max) = min_max(engine, &values);
    let numbers = numbers(&values);
    let (sum, avg, median) = match numbers {
        Numbers::None => (Stat::Null, Stat::Null, Stat::Null),
        Numbers::NotNumeric => (Stat::NotNumeric, Stat::NotNumeric, Stat::NotNumeric),
        Numbers::TooLarge => (
            Stat::Unavailable(TOO_LARGE),
            Stat::Unavailable(TOO_LARGE),
            Stat::Unavailable(TOO_LARGE),
        ),
        Numbers::Exact(mut d) => (
            exact_sum(engine, &d),
            exact_avg(engine, &d),
            exact_median(engine, &mut d),
        ),
        Numbers::Float(mut f) => float_stats(engine, &mut f),
    };
    Aggregates {
        count,
        non_null: values.len(),
        distinct,
        sum,
        avg,
        median,
        min,
        max,
    }
}

fn min_max(engine: EngineKind, values: &[(TypeCategory, &str)]) -> (Stat, Stat) {
    let Some((first, _)) = values.first() else {
        return (Stat::Null, Stat::Null);
    };
    if values.iter().any(|(c, _)| c != first) {
        return (Stat::NotNumeric, Stat::NotNumeric);
    }
    let cmp = |a: &&(TypeCategory, &str), b: &&(TypeCategory, &str)| {
        compare_cells(engine, *first, Some(a.1), Some(b.1))
    };
    let text = |v: Option<&(TypeCategory, &str)>| {
        v.map_or(Stat::Null, |(_, t)| Stat::Exact((*t).to_owned()))
    };
    (
        text(values.iter().min_by(cmp)),
        text(values.iter().max_by(cmp)),
    )
}

enum Numbers {
    None,
    NotNumeric,
    TooLarge,
    Exact(Vec<Decimal>),
    Float(Vec<f64>),
}

fn numbers(values: &[(TypeCategory, &str)]) -> Numbers {
    if values.is_empty() {
        return Numbers::None;
    }
    let mut exact = Vec::with_capacity(values.len());
    let mut floats = Vec::new();
    let mut any_float = false;
    for (category, text) in values {
        let TypeCategory::Scalar(scalar) = category else {
            return Numbers::NotNumeric;
        };
        if !is_numeric(*scalar) {
            return Numbers::NotNumeric;
        }
        match parse(*category, text) {
            Value::Int(i) => {
                exact.push(Decimal::from(i));
                floats.push(i as f64);
            }
            Value::Decimal(d) => {
                floats.push(f64::try_from(d).unwrap_or(f64::NAN));
                exact.push(d);
            }
            Value::Float(f) => {
                any_float = true;
                floats.push(f);
            }
            // NaN, ±Infinity and values beyond `Decimal` (ADR-034 §2).
            Value::BigInt(_) => return Numbers::TooLarge,
            _ => return Numbers::NotNumeric,
        }
    }
    if any_float {
        Numbers::Float(floats)
    } else {
        Numbers::Exact(exact)
    }
}

/// The exact sum, at the largest scale of its terms as SQL's `sum` keeps it (`1.50 + 2.5` is
/// `4.00`). `rust_decimal` returns the other operand when adding zero, losing its scale, so the
/// scale is restored at the end.
fn checked_sum(d: &[Decimal]) -> Option<Decimal> {
    let mut sum = d
        .iter()
        .try_fold(Decimal::ZERO, |acc, x| acc.checked_add(*x))?;
    let scale = d.iter().map(Decimal::scale).max().unwrap_or(0);
    if sum.scale() < scale {
        sum.rescale(scale);
    }
    Some(sum)
}

/// A decimal as `engine` prints it.
fn decimal_text(engine: EngineKind, d: Decimal) -> String {
    let coefficient = d.mantissa().unsigned_abs();
    let negative = d.is_sign_negative() && coefficient != 0;
    match engine {
        EngineKind::Cockroach => gda_text(negative, coefficient, -i64::from(d.scale())),
        _ => d.to_string(),
    }
}

fn exact_sum(engine: EngineKind, d: &[Decimal]) -> Stat {
    match checked_sum(d) {
        Some(s) if engine == EngineKind::Sqlite && s.scale() > 0 => {
            // SQLite has no decimals: a sum with a fraction is a float there.
            Stat::Approximate(float_text(engine, f64::try_from(s).unwrap_or(f64::NAN)))
        }
        Some(s) => Stat::Exact(decimal_text(engine, s)),
        None => Stat::Unavailable(TOO_LARGE),
    }
}

fn exact_avg(engine: EngineKind, d: &[Decimal]) -> Stat {
    let Some(sum) = checked_sum(d) else {
        return Stat::Unavailable(TOO_LARGE);
    };
    let n = d.len() as u128;
    let text = match engine {
        EngineKind::Postgres => pg_avg(sum, n),
        EngineKind::Cockroach => crdb_avg(sum, n),
        // DuckDB's `avg` of decimals is a double too.
        EngineKind::Sqlite | EngineKind::DuckDb => {
            let f = f64::try_from(sum).unwrap_or(f64::NAN) / n as f64;
            return Stat::Approximate(float_text(engine, f));
        }
        EngineKind::MySql | EngineKind::MariaDb => {
            my_avg(sum, d.iter().map(Decimal::scale).max().unwrap_or(0), n)
        }
    };
    text.map_or(Stat::Unavailable(TOO_LARGE), Stat::Exact)
}

/// The middle value, or the exact mean of the two middle values.
fn exact_median(engine: EngineKind, d: &mut [Decimal]) -> Stat {
    d.sort_unstable();
    let mid = d.len() / 2;
    let value = if d.len() % 2 == 1 {
        d.get(mid).copied()
    } else {
        d.get(mid - 1)
            .zip(d.get(mid))
            .and_then(|(a, b)| a.checked_add(*b)?.checked_div(Decimal::TWO))
    };
    // Halving can leave trailing zeros (`9.50`); the middle value itself is shown as stored.
    let value = if d.len() % 2 == 1 {
        value
    } else {
        value.map(|v| v.normalize())
    };
    value.map_or(Stat::Unavailable(TOO_LARGE), |v| {
        Stat::Exact(decimal_text(engine, v))
    })
}

fn float_stats(engine: EngineKind, f: &mut [f64]) -> (Stat, Stat, Stat) {
    let sum: f64 = f.iter().sum();
    let avg = sum / f.len() as f64;
    f.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let mid = f.len() / 2;
    let median = if f.len() % 2 == 1 {
        f.get(mid).copied()
    } else {
        f.get(mid - 1).zip(f.get(mid)).map(|(a, b)| (a + b) / 2.0)
    };
    let approx = |x: f64| Stat::Approximate(float_text(engine, x));
    (approx(sum), approx(avg), median.map_or(Stat::Null, approx))
}

fn float_text(engine: EngineKind, f: f64) -> String {
    canonical_text(&Value::Float(f), Scalar::Float64, engine)
}

fn digits(x: u128) -> u32 {
    x.checked_ilog10().map_or(1, |d| d + 1)
}

/// `round(a / n)` with ties away from zero.
fn div_round(a: u128, n: u128) -> Option<u128> {
    let q = a / n;
    let r = a % n;
    // r >= n/2 rounds up, ties included: compare 2r with n without overflow.
    if r >= n - r {
        q.checked_add(1)
    } else {
        Some(q)
    }
}

/// `value` (an unsigned coefficient scaled by `scale`) in plain decimal text.
fn plain_text(negative: bool, value: u128, scale: u32) -> String {
    let digits = value.to_string();
    let scale = scale as usize;
    let body = if scale == 0 {
        digits
    } else if digits.len() > scale {
        let (int, frac) = digits.split_at(digits.len() - scale);
        format!("{int}.{frac}")
    } else {
        format!("0.{}{digits}", "0".repeat(scale - digits.len()))
    };
    if negative && value != 0 {
        format!("-{body}")
    } else {
        body
    }
}

/// General Decimal Arithmetic "to-scientific-string", which CockroachDB uses for decimals: plain
/// when the exponent is not positive and the adjusted exponent is at least -6, else `d.dddE±n`.
fn gda_text(negative: bool, coefficient: u128, exponent: i64) -> String {
    let c = coefficient.to_string();
    let adjusted = exponent + c.len() as i64 - 1;
    if exponent <= 0 && adjusted >= -6 {
        return plain_text(negative, coefficient, exponent.unsigned_abs() as u32);
    }
    let (first, rest) = c.split_at(1);
    let point = if rest.is_empty() { "" } else { "." };
    let sign = if adjusted > 0 { "+" } else { "" };
    format!(
        "{}{first}{point}{rest}E{sign}{adjusted}",
        if negative && coefficient != 0 {
            "-"
        } else {
            ""
        }
    )
}

/// PostgreSQL: `sum / n` at `select_div_scale`'s result scale.
/// MySQL and MariaDB: the average of a `DECIMAL` has the terms' scale plus
/// `div_precision_increment` (4), the last digit rounded half away from zero.
fn my_avg(sum: Decimal, scale: u32, n: u128) -> Option<String> {
    let a = sum.mantissa().unsigned_abs();
    let rscale = scale + 4;
    let shift = rscale.checked_sub(sum.scale())?;
    let scaled = a.checked_mul(10u128.checked_pow(shift)?)?;
    let q = div_round(scaled, n)?;
    Some(plain_text(sum.is_sign_negative(), q, rscale))
}

fn pg_avg(sum: Decimal, n: u128) -> Option<String> {
    let a = sum.mantissa().unsigned_abs();
    let scale = sum.scale();
    // Weight and first digit of each operand in base 10000 (NBASE), as `select_div_scale` sees them.
    let (w1, f1) = nbase_lead(a, scale);
    let (w2, f2) = nbase_lead(n, 0);
    let mut qweight = w1 - w2;
    if f1 <= f2 {
        qweight -= 1;
    }
    // NUMERIC_MIN_SIG_DIGITS = 16, DEC_DIGITS = 4; never below either operand's display scale.
    let rscale = (16 - qweight * 4).max(i64::from(scale)).clamp(0, 1000) as u32;
    let shift = rscale.checked_sub(scale)?;
    let scaled = a.checked_mul(10u128.checked_pow(shift)?)?;
    let q = div_round(scaled, n)?;
    Some(plain_text(sum.is_sign_negative(), q, rscale))
}

/// Weight and value of the first non-zero base-10000 digit of `a / 10^scale` (`(0, 0)` for 0).
fn nbase_lead(a: u128, scale: u32) -> (i64, u128) {
    if a == 0 {
        return (0, 0);
    }
    // Align to a multiple of 4 decimals, so base-10000 digits fall on 4-digit groups.
    let pad = (4 - scale % 4) % 4;
    let Some(aligned) = 10u128.checked_pow(pad).and_then(|p| a.checked_mul(p)) else {
        // Too many digits to align: fall back to the integer part's groups only.
        return (
            (i64::from(digits(a)) - i64::from(scale) - 1).div_euclid(4),
            1,
        );
    };
    let groups_after_point = i64::from((scale + pad) / 4);
    let ngroups = i64::from(digits(aligned)).saturating_sub(1) / 4 + 1;
    let first = aligned / 10000u128.pow((ngroups - 1) as u32);
    (ngroups - 1 - groups_after_point, first)
}

/// CockroachDB: `sum / n` to 20 significant digits, ties away from zero.
fn crdb_avg(sum: Decimal, n: u128) -> Option<String> {
    const PRECISION: u32 = 20;
    let a = sum.mantissa().unsigned_abs();
    let scale = i64::from(sum.scale());
    let negative = sum.is_sign_negative();
    if a == 0 {
        return Some(gda_text(false, 0, -scale));
    }
    // Scale the dividend so the integer quotient has more than PRECISION digits, then round off
    // the extra ones.
    let k = i64::from(PRECISION) + 1 + i64::from(digits(n)) - i64::from(digits(a));
    let (dividend, divisor) = if k >= 0 {
        (a.checked_mul(10u128.checked_pow(k as u32)?)?, n)
    } else {
        (a, n.checked_mul(10u128.checked_pow((-k) as u32)?)?)
    };
    let q = dividend / divisor;
    let extra = digits(q).saturating_sub(PRECISION);
    let p = 10u128.pow(extra);
    let mut coefficient = q / p;
    let dropped = q % p;
    // At or above half of the dropped place rounds away from zero; exactly half with a remainder
    // left in `dividend % divisor` is above half too.
    if extra > 0 && dropped * 2 >= p {
        coefficient += 1;
    }
    let mut exponent = -scale - k + i64::from(extra);
    if digits(coefficient) > PRECISION {
        coefficient /= 10;
        exponent += 1;
    }
    Some(gda_text(negative, coefficient, exponent))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NUM: TypeCategory = TypeCategory::Scalar(Scalar::Numeric);
    const INT: TypeCategory = TypeCategory::Scalar(Scalar::Int);

    fn agg(engine: EngineKind, cat: TypeCategory, cells: &[Option<&str>]) -> Aggregates {
        aggregate(engine, cells.iter().map(|c| (cat, *c)))
    }

    fn avg(engine: EngineKind, cells: &[&str]) -> Stat {
        agg(
            engine,
            NUM,
            &cells.iter().map(|c| Some(*c)).collect::<Vec<_>>(),
        )
        .avg
    }

    fn exact(s: &str) -> Stat {
        Stat::Exact(s.into())
    }

    /// Server output recorded on PostgreSQL 18 and CockroachDB (2026-12); the conformance test
    /// `aggregates.rs` checks the same against the live servers.
    /// Recorded on MySQL 8.4 and MariaDB 11.8: `avg(x)` of `decimal(20,3)` values prints seven digits.
    #[test]
    fn a_mysql_average_has_four_more_digits_than_its_terms() {
        for engine in [EngineKind::MySql, EngineKind::MariaDb] {
            assert_eq!(avg(engine, &["1.50", "2.25"]), exact("1.875000"));
            assert_eq!(avg(engine, &["1", "2", "2"]), exact("1.6667"));
            assert_eq!(avg(engine, &["-1", "-2", "-2"]), exact("-1.6667"));
            assert_eq!(avg(engine, &["0.001", "0.002"]), exact("0.0015000"));
        }
    }

    #[test]
    fn averages_are_rounded_as_each_server_rounds_them() {
        let pg = EngineKind::Postgres;
        let crdb = EngineKind::Cockroach;
        let cases: &[(&[&str], &str, &str)] = &[
            (
                &["1", "2", "2"],
                "1.6666666666666667",
                "1.6666666666666666667",
            ),
            (
                &["1", "2", "3"],
                "2.0000000000000000",
                "2.0000000000000000000",
            ),
            (
                &["0.5", "0.25"],
                "0.37500000000000000000",
                "0.37500000000000000000",
            ),
            (
                &["1.10", "2.205"],
                "1.6525000000000000",
                "1.6525000000000000000",
            ),
            (
                &["12345.678", "-0.001", "7"],
                "4117.5590000000000000",
                "4117.5590000000000000",
            ),
            (
                &["0.00000001", "0.00000002", "0.00000002"],
                "0.000000016666666666666667",
                "1.6666666666666666667E-8",
            ),
            (
                &["0.00000000000000005", "0"],
                "0.000000000000000025000000000000000000",
                "2.5000000000000000000E-17",
            ),
            (
                &["123456789012345678901234", "1"],
                "61728394506172839450618",
                "6.1728394506172839451E+22",
            ),
            (&["0", "0"], "0.00000000000000000000", "0"),
            (&["0.00", "0"], "0.00000000000000000000", "0.00"),
            (&["-1", "1"], "0.00000000000000000000", "0"),
        ];
        for (cells, want_pg, want_crdb) in cases {
            assert_eq!(avg(pg, cells), exact(want_pg), "pg {cells:?}");
            assert_eq!(avg(crdb, cells), exact(want_crdb), "crdb {cells:?}");
        }
        // Ties go away from zero on both.
        assert_eq!(
            avg(crdb, &["2.0000000000000000001", "0"]),
            exact("1.0000000000000000001")
        );
        assert_eq!(
            avg(crdb, &["-2.0000000000000000001", "0"]),
            exact("-1.0000000000000000001")
        );
        assert_eq!(
            avg(pg, &["-0.00000000000000005", "0"]),
            exact("-0.000000000000000025000000000000000000")
        );
    }

    #[test]
    fn sums_keep_the_scale_and_the_servers_spelling() {
        let s = |e, cells: &[&str]| {
            agg(e, NUM, &cells.iter().map(|c| Some(*c)).collect::<Vec<_>>()).sum
        };
        assert_eq!(s(EngineKind::Postgres, &["1.50", "2.5"]), exact("4.00"));
        assert_eq!(s(EngineKind::Cockroach, &["1.50", "2.5"]), exact("4.00"));
        assert_eq!(
            s(
                EngineKind::Cockroach,
                &["0.00000001", "0.00000002", "0.00000002"]
            ),
            exact("5E-8")
        );
        assert_eq!(
            s(
                EngineKind::Postgres,
                &["0.00000001", "0.00000002", "0.00000002"]
            ),
            exact("0.00000005")
        );
    }

    #[test]
    fn counts_min_max_and_median_work_on_any_selection() {
        let a = agg(
            EngineKind::Postgres,
            NUM,
            &[Some("10"), None, Some("9"), Some("10.0"), Some("2")],
        );
        assert_eq!((a.count, a.non_null, a.distinct), (5, 4, 3), "10 = 10.0");
        // 10 and 10.0 tie for max; either spelling is the same value.
        assert_eq!((a.min, a.max), (exact("2"), exact("10.0")));
        assert_eq!(a.median, exact("9.5"));
        assert_eq!(a.sum, exact("31.0"));
        let text = agg(
            EngineKind::Postgres,
            TypeCategory::Scalar(Scalar::Text),
            &[Some("b"), Some("a")],
        );
        assert_eq!(text.sum, Stat::NotNumeric);
        assert_eq!(text.min, exact("a"));
        let nulls = agg(EngineKind::Postgres, INT, &[None, None]);
        assert_eq!((nulls.sum, nulls.min), (Stat::Null, Stat::Null));
    }

    #[test]
    fn values_beyond_decimal_and_floats_are_never_passed_off_as_exact() {
        let big = agg(EngineKind::Postgres, NUM, &[Some("1e40"), Some("NaN")]);
        assert_eq!(big.sum, Stat::Unavailable(TOO_LARGE));
        let floats = aggregate(
            EngineKind::Postgres,
            [
                (TypeCategory::Scalar(Scalar::Float64), Some("0.1")),
                (TypeCategory::Scalar(Scalar::Float64), Some("0.2")),
            ],
        );
        assert!(
            matches!(floats.sum, Stat::Approximate(_)),
            "{:?}",
            floats.sum
        );
        let sqlite = agg(EngineKind::Sqlite, INT, &[Some("1"), Some("2"), Some("2")]);
        assert_eq!(sqlite.sum, exact("5"));
        assert!(matches!(sqlite.avg, Stat::Approximate(_)));
        let mixed = aggregate(EngineKind::Postgres, [(INT, Some("1")), (NUM, Some("2.5"))]);
        assert_eq!(mixed.sum, exact("3.5"), "int and numeric columns add up");
        assert_eq!(
            mixed.min,
            Stat::NotNumeric,
            "min over mixed types is not shown"
        );
    }

    mod props {
        use proptest::prelude::*;

        use super::*;

        fn cell() -> impl Strategy<Value = Option<String>> {
            prop_oneof![
                1 => Just(None),
                8 => (-1_000_000_000i64..1_000_000_000, 0u32..6).prop_map(|(m, scale)| {
                    Some(Decimal::new(m, scale).to_string())
                }),
            ]
        }

        proptest! {
            /// The panel's figures depend on the selected values, not on their order, and the
            /// exact sum equals the sum of the parts as integers at a common scale.
            #[test]
            fn figures_do_not_depend_on_selection_order(
                cells in proptest::collection::vec(cell(), 0..40),
                seed in any::<u64>(),
            ) {
                let mut shuffled = cells.clone();
                let n = shuffled.len();
                for i in (1..n).rev() {
                    let j = (seed.wrapping_mul(i as u64 + 7) % (i as u64 + 1)) as usize;
                    shuffled.swap(i, j);
                }
                for engine in [EngineKind::Postgres, EngineKind::Cockroach] {
                    let a = aggregate(engine, cells.iter().map(|c| (NUM, c.as_deref())));
                    let b = aggregate(engine, shuffled.iter().map(|c| (NUM, c.as_deref())));
                    prop_assert_eq!(&a.sum, &b.sum);
                    prop_assert_eq!(&a.avg, &b.avg);
                    prop_assert_eq!(&a.median, &b.median);
                    prop_assert_eq!((a.count, a.non_null, a.distinct), (b.count, b.non_null, b.distinct));
                }
                let values: Vec<Decimal> =
                    cells.iter().flatten().map(|c| c.parse().expect("generated decimal")).collect();
                let scale = values.iter().map(Decimal::scale).max().unwrap_or(0);
                let units: i128 = values
                    .iter()
                    .map(|d| d.mantissa() * 10i128.pow(scale - d.scale()))
                    .sum();
                let a = aggregate(EngineKind::Postgres, cells.iter().map(|c| (NUM, c.as_deref())));
                if values.is_empty() {
                    prop_assert_eq!(a.sum, Stat::Null);
                } else {
                    let want = Decimal::from_i128_with_scale(units, scale).to_string();
                    prop_assert_eq!(a.sum, Stat::Exact(want));
                }
            }
        }
    }
}
