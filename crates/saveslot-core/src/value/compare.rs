//! Typed comparison for local sort and filter (Phase 12d).
//!
//! Orders follow the session's server where that is cheap to know without a connection (checked
//! against `ORDER BY` by the conformance suite): numbers exactly (huge `numeric` text included),
//! `±infinity` around dates and timestamps, `timetz` by instant, ranges by bounds. The engines
//! differ on float `NaN` (PostgreSQL last, CockroachDB first) and `inet` (PostgreSQL by network
//! first, CockroachDB by prefix length first). Intervals compare by span with 30-day months, as
//! PostgreSQL does; CockroachDB agrees when an interval's months, days and time share a sign, but
//! orders some mixed-sign intervals (`-8 mons -33 days +416:00:37`) differently, by a
//! normalisation not modelled here. SQLite has none of these types and uses
//! PostgreSQL's rules. Text compares by code point: the server's collation is not known here, so a local sort
//! of text can differ from `ORDER BY` (the server-side mode exists for that). Values a parser did
//! not recognise, and pairs of different kinds, compare as text.

use std::cmp::Ordering;

use super::{ArrayItem, Inet, Interval, RangeView, TypeCategory, Value, parse};
use crate::EngineKind;

/// Order of two cells of a column of `category` on `engine`: NULLs last, then by typed value.
pub fn compare_cells(
    engine: EngineKind,
    category: TypeCategory,
    a: Option<&str>,
    b: Option<&str>,
) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => compare_text(engine, category, x, y),
    }
}

fn compare_text(engine: EngineKind, category: TypeCategory, x: &str, y: &str) -> Ordering {
    compare(engine, &parse(category, x), &parse(category, y)).unwrap_or_else(|| x.cmp(y))
}

/// Typed order of two values on `engine`; `None` when they are not comparable as typed values.
pub fn compare(engine: EngineKind, a: &Value, b: &Value) -> Option<Ordering> {
    let crdb = engine == EngineKind::Cockroach;
    use Value as V;
    Some(match (a, b) {
        (V::Bool(x), V::Bool(y)) => x.cmp(y),
        (V::Int(x), V::Int(y)) => x.cmp(y),
        (V::Float(x), V::Float(y)) => float(*x, *y, crdb),
        (V::Int(_) | V::Decimal(_) | V::BigInt(_), V::Int(_) | V::Decimal(_) | V::BigInt(_)) => {
            numeric(&number_text(a)?, &number_text(b)?)?
        }
        (V::Text(x), V::Text(y)) | (V::Json(x), V::Json(y)) => x.cmp(y),
        (V::Bytes(x), V::Bytes(y)) => x.cmp(y),
        (V::Uuid(x), V::Uuid(y)) => x.cmp(y),
        (V::NegInfinity, V::NegInfinity) | (V::Infinity, V::Infinity) => Ordering::Equal,
        (V::NegInfinity, _) | (_, V::Infinity) if temporal(a) && temporal(b) => Ordering::Less,
        (V::Infinity, _) | (_, V::NegInfinity) if temporal(a) && temporal(b) => Ordering::Greater,
        (V::Date(x), V::Date(y)) => x.cmp(y),
        (V::Time(x), V::Time(y)) => x.cmp(y),
        (V::Timestamp(x), V::Timestamp(y)) => x.cmp(y),
        (V::TimestampTz(x), V::TimestampTz(y)) => x.cmp(y),
        (V::TimeTz(tx, ox), V::TimeTz(ty, oy)) => {
            // The instant first; at the same instant, PostgreSQL puts the zone east first.
            let utc = |t: &chrono::NaiveTime, o: &chrono::FixedOffset| {
                i64::from(chrono::Timelike::num_seconds_from_midnight(t)) * 1_000_000
                    + i64::from(chrono::Timelike::nanosecond(t) / 1_000)
                    - i64::from(o.local_minus_utc()) * 1_000_000
            };
            utc(tx, ox)
                .cmp(&utc(ty, oy))
                .then_with(|| oy.local_minus_utc().cmp(&ox.local_minus_utc()))
        }
        (V::Interval(x), V::Interval(y)) => span(x).cmp(&span(y)),
        (V::Inet(x), V::Inet(y)) => inet(x, y, crdb),
        (V::Array(x), V::Array(y)) => items(engine, x.element, &x.items, &y.items)?,
        (V::Range(x), V::Range(y)) => range(engine, x, y)?,
        _ => return None,
    })
}

fn temporal(v: &Value) -> bool {
    matches!(
        v,
        Value::Date(_)
            | Value::Timestamp(_)
            | Value::TimestampTz(_)
            | Value::Infinity
            | Value::NegInfinity
    )
}

/// `NaN` equals itself and follows every number (PostgreSQL) or precedes it (CockroachDB);
/// `-0 = 0`.
fn float(x: f64, y: f64, nan_first: bool) -> Ordering {
    let nan = if nan_first {
        Ordering::Less
    } else {
        Ordering::Greater
    };
    match (x.is_nan(), y.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => nan,
        (false, true) => nan.reverse(),
        (false, false) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
    }
}

fn number_text<'a>(v: &'a Value) -> Option<std::borrow::Cow<'a, str>> {
    match v {
        Value::Int(i) => Some(i.to_string().into()),
        Value::Decimal(d) => Some(d.to_string().into()),
        Value::BigInt(t) => Some((*t).into()),
        _ => None,
    }
}

/// A numeric's rank among `-Infinity < finite < Infinity < NaN`.
fn rank(t: &str) -> u8 {
    match t {
        "-Infinity" => 0,
        "Infinity" => 2,
        "NaN" => 3,
        _ => 1,
    }
}

/// Exact order of two numeric texts (plain or scientific). `None` if one is not a number.
fn numeric(a: &str, b: &str) -> Option<Ordering> {
    let (ra, rb) = (rank(a), rank(b));
    if ra != 1 || rb != 1 {
        return Some(ra.cmp(&rb));
    }
    let (x, y) = (Exact::of(a)?, Exact::of(b)?);
    Some(match (x.negative, y.negative) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        (false, false) => x.magnitude(&y),
        (true, true) => y.magnitude(&x),
    })
}

/// A number as `0.digits × 10^exponent` with no leading or trailing zero digits (zero: no digits).
struct Exact {
    negative: bool,
    digits: Vec<u8>,
    exponent: i64,
}

impl Exact {
    fn of(text: &str) -> Option<Exact> {
        let (negative, rest) = match text.as_bytes().first()? {
            b'-' => (true, text.get(1..)?),
            b'+' => (false, text.get(1..)?),
            _ => (false, text),
        };
        let (mantissa, shift) = match rest.find(['e', 'E']) {
            Some(i) => (rest.get(..i)?, rest.get(i + 1..)?.parse::<i64>().ok()?),
            None => (rest, 0),
        };
        let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if !int.bytes().chain(frac.bytes()).all(|c| c.is_ascii_digit())
            || int.len() + frac.len() == 0
        {
            return None;
        }
        let all: Vec<u8> = int.bytes().chain(frac.bytes()).map(|c| c - b'0').collect();
        let lead = all.iter().take_while(|d| **d == 0).count();
        let mut digits = all.get(lead..)?.to_vec();
        while digits.last() == Some(&0) {
            digits.pop();
        }
        let exponent = i64::try_from(int.len()).ok()? - i64::try_from(lead).ok()? + shift;
        Some(Exact {
            negative: negative && !digits.is_empty(),
            digits,
            exponent,
        })
    }

    /// Order of the absolute values.
    fn magnitude(&self, other: &Exact) -> Ordering {
        match (self.digits.is_empty(), other.digits.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => self
                .exponent
                .cmp(&other.exponent)
                .then_with(|| self.digits.cmp(&other.digits)),
        }
    }
}

const DAY: i128 = 86_400_000_000;

/// An interval's span in microseconds, months counted as 30 days (PostgreSQL's `interval_cmp`).
fn span(i: &Interval) -> i128 {
    (i128::from(i.months) * 30 + i128::from(i.days)) * DAY + i128::from(i.micros)
}

/// Family, then network bits, then prefix length, then the whole address (PostgreSQL); family,
/// then prefix length, then the address (CockroachDB).
fn inet(x: &Inet, y: &Inet, crdb: bool) -> Ordering {
    let bytes = |i: &Inet| match i.addr {
        std::net::IpAddr::V4(a) => a.octets().to_vec(),
        std::net::IpAddr::V6(a) => a.octets().to_vec(),
    };
    let masked = |b: &[u8], bits: u8| -> Vec<u8> {
        b.iter()
            .enumerate()
            .map(|(i, byte)| {
                let keep = (i32::from(bits) - (i as i32) * 8).clamp(0, 8);
                if keep == 0 {
                    0
                } else {
                    byte & (0xffu8 << (8 - keep))
                }
            })
            .collect()
    };
    let (bx, by) = (bytes(x), bytes(y));
    if crdb {
        return bx
            .len()
            .cmp(&by.len())
            .then_with(|| x.prefix.cmp(&y.prefix))
            .then_with(|| bx.cmp(&by));
    }
    let common = x.prefix.min(y.prefix);
    bx.len()
        .cmp(&by.len())
        .then_with(|| masked(&bx, common).cmp(&masked(&by, common)))
        .then_with(|| x.prefix.cmp(&y.prefix))
        .then_with(|| bx.cmp(&by))
}

/// Element by element, NULL elements last, then the shorter array first.
fn items(
    engine: EngineKind,
    element: super::Scalar,
    x: &[ArrayItem],
    y: &[ArrayItem],
) -> Option<Ordering> {
    for (a, b) in x.iter().zip(y) {
        let o = match (a, b) {
            (ArrayItem::Null, ArrayItem::Null) => Ordering::Equal,
            (ArrayItem::Null, _) => Ordering::Greater,
            (_, ArrayItem::Null) => Ordering::Less,
            (ArrayItem::Text(s), ArrayItem::Text(t)) => {
                compare_text(engine, TypeCategory::Scalar(element), s, t)
            }
            (ArrayItem::Nested(s), ArrayItem::Nested(t)) => items(engine, element, s, t)?,
            _ => return None,
        };
        if o != Ordering::Equal {
            return Some(o);
        }
    }
    Some(x.len().cmp(&y.len()))
}

/// Empty first; then lower bounds (unbounded first, inclusive before exclusive), then upper bounds
/// (unbounded last, exclusive before inclusive).
fn range(engine: EngineKind, x: &RangeView, y: &RangeView) -> Option<Ordering> {
    match (x.empty, y.empty) {
        (true, true) => return Some(Ordering::Equal),
        (true, false) => return Some(Ordering::Less),
        (false, true) => return Some(Ordering::Greater),
        _ => {}
    }
    let category = TypeCategory::Scalar(x.element);
    let lower = match (&x.lower, &y.lower) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(a), Some(b)) => compare_text(engine, category, a, b)
            .then_with(|| y.lower_inclusive.cmp(&x.lower_inclusive)),
    };
    let upper = || match (&x.upper, &y.upper) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => compare_text(engine, category, a, b)
            .then_with(|| x.upper_inclusive.cmp(&y.upper_inclusive)),
    };
    Some(lower.then_with(upper))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Scalar;

    const PG: EngineKind = EngineKind::Postgres;

    fn s(scalar: Scalar) -> TypeCategory {
        TypeCategory::Scalar(scalar)
    }

    fn sorted(category: TypeCategory, values: &[Option<&str>]) -> Vec<Option<String>> {
        let mut v = values.to_vec();
        v.sort_by(|a, b| compare_cells(PG, category, *a, *b));
        v.into_iter().map(|x| x.map(str::to_owned)).collect()
    }

    fn texts(values: &[Option<&str>]) -> Vec<Option<String>> {
        values.iter().map(|x| x.map(str::to_owned)).collect()
    }

    #[test]
    fn numerics_sort_exactly_including_huge_and_special_values() {
        let got = sorted(
            s(Scalar::Numeric),
            &[
                Some("NaN"),
                Some("1E+40"),
                None,
                Some("-Infinity"),
                Some("10"),
                Some("9.99999999999999999999999999999999"),
                Some("-0.000000000000000000000000000000001"),
                Some("0"),
                Some("Infinity"),
                Some("1.0000000000000000000E+40"),
                Some("-2"),
            ],
        );
        assert_eq!(
            got,
            texts(&[
                Some("-Infinity"),
                Some("-2"),
                Some("-0.000000000000000000000000000000001"),
                Some("0"),
                Some("9.99999999999999999999999999999999"),
                Some("10"),
                Some("1E+40"),
                Some("1.0000000000000000000E+40"),
                Some("Infinity"),
                Some("NaN"),
                None,
            ])
        );
        assert_eq!(
            compare_cells(
                PG,
                s(Scalar::Numeric),
                Some("1E+40"),
                Some("1.0000000000000000000E+40")
            ),
            Ordering::Equal
        );
    }

    #[test]
    fn floats_put_nan_last_and_integers_sort_numerically() {
        assert_eq!(
            sorted(
                s(Scalar::Float64),
                &[Some("NaN"), Some("-Infinity"), Some("1e-05"), Some("-0")]
            ),
            texts(&[Some("-Infinity"), Some("-0"), Some("1e-05"), Some("NaN")])
        );
        assert_eq!(
            sorted(s(Scalar::Int), &[Some("10"), Some("9"), Some("-100")]),
            texts(&[Some("-100"), Some("9"), Some("10")])
        );
    }

    #[test]
    fn dates_and_timestamps_sort_by_time_with_infinities_outside() {
        assert_eq!(
            sorted(
                s(Scalar::Timestamp),
                &[
                    Some("infinity"),
                    Some("2026-01-02 00:00:00"),
                    Some("-infinity"),
                    Some("2025-12-31 23:59:59.5")
                ]
            ),
            texts(&[
                Some("-infinity"),
                Some("2025-12-31 23:59:59.5"),
                Some("2026-01-02 00:00:00"),
                Some("infinity"),
            ])
        );
        // 10:00+02 is 08:00 UTC, before 09:00+00.
        assert_eq!(
            compare_cells(
                PG,
                s(Scalar::TimeTz),
                Some("10:00:00+02"),
                Some("09:00:00+00")
            ),
            Ordering::Less
        );
    }

    #[test]
    fn intervals_compare_by_span_with_thirty_day_months() {
        let c = s(Scalar::Interval);
        assert_eq!(
            compare_cells(PG, c, Some("1 mon"), Some("30 days")),
            Ordering::Equal
        );
        assert_eq!(
            compare_cells(PG, c, Some("1 day"), Some("23:59:59")),
            Ordering::Greater
        );
        assert_eq!(
            compare_cells(PG, c, Some("-1 days"), Some("00:00:01")),
            Ordering::Less
        );
    }

    #[test]
    fn arrays_ranges_and_inet_follow_the_server_order() {
        let ints = TypeCategory::Array(Scalar::Int);
        assert_eq!(
            compare_cells(PG, ints, Some("{1,10}"), Some("{1,9}")),
            Ordering::Greater
        );
        assert_eq!(
            compare_cells(PG, ints, Some("{1,NULL}"), Some("{1,2}")),
            Ordering::Greater
        );
        assert_eq!(
            compare_cells(PG, ints, Some("{1}"), Some("{1,0}")),
            Ordering::Less
        );
        let r = TypeCategory::Range(Scalar::Int);
        assert_eq!(
            sorted(
                r,
                &[Some("[2,5)"), Some("empty"), Some("(,3)"), Some("[2,4)")]
            ),
            texts(&[Some("empty"), Some("(,3)"), Some("[2,4)"), Some("[2,5)")])
        );
        let i = s(Scalar::Inet);
        assert_eq!(
            compare_cells(PG, i, Some("10.0.0.0/8"), Some("10.0.0.1")),
            Ordering::Less
        );
        assert_eq!(
            compare_cells(PG, i, Some("192.168.0.1"), Some("::1")),
            Ordering::Less
        );
    }

    #[test]
    fn unrecognised_text_and_mixed_kinds_fall_back_to_text() {
        assert_eq!(
            compare_cells(PG, s(Scalar::Int), Some("abc"), Some("abd")),
            Ordering::Less
        );
        assert_eq!(
            compare_cells(PG, s(Scalar::Date), Some("not a date"), Some("2026-01-01")),
            "not a date".cmp("2026-01-01")
        );
    }

    #[test]
    fn cockroach_orders_float_nan_and_inet_its_own_way() {
        let crdb = EngineKind::Cockroach;
        let f = s(Scalar::Float64);
        assert_eq!(
            compare_cells(crdb, f, Some("NaN"), Some("-Infinity")),
            Ordering::Less
        );
        assert_eq!(
            compare_cells(PG, f, Some("NaN"), Some("-Infinity")),
            Ordering::Greater
        );
        let n = s(Scalar::Inet);
        assert_eq!(
            compare_cells(crdb, n, Some("251.0.0.1/1"), Some("5.0.0.1/2")),
            Ordering::Less
        );
        assert_eq!(
            compare_cells(PG, n, Some("251.0.0.1/1"), Some("5.0.0.1/2")),
            Ordering::Greater
        );
    }
}
