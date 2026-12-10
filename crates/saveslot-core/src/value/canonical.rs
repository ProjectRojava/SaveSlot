//! The text a server's output function prints for a parsed value. Tests use it to prove the parsers
//! lose nothing (`canonical_text(parse(text)) == text` on server-generated samples); the aggregate
//! panel uses it for values it computes (float sums) and as the distinct-count key. Cell display
//! never needs it, because the cell text is always at hand.

use std::fmt::Write as _;

use chrono::{Datelike as _, FixedOffset, NaiveDate, NaiveTime, Timelike as _};
use rust_decimal::Decimal;

use super::array::{ArrayItem, RangeView};
use super::{Interval, Scalar, Value};
use crate::EngineKind;

/// `scalar` is the column's (element) scalar: it decides the spelling where one value type has
/// several (`real` vs `double precision` digits, `inet` vs `cidr` prefixes). SQLite floats are not
/// covered (SQLite's own digits depend on its version; ask SQLite instead).
pub fn canonical_text(value: &Value<'_>, scalar: Scalar, engine: EngineKind) -> String {
    match value {
        Value::Bool(b) => if *b { "t" } else { "f" }.to_owned(),
        Value::Int(i) => i.to_string(),
        Value::BigInt(s) | Value::Text(s) | Value::Json(s) | Value::Other(s) => (*s).to_owned(),
        Value::Decimal(d) => match engine {
            EngineKind::Cockroach => decimal_gda(*d),
            _ => d.to_string(),
        },
        Value::Float(f) => float(*f, scalar == Scalar::Float32, engine),
        Value::Bytes(b) => {
            let mut s = String::from("\\x");
            for byte in b.iter() {
                let _ = write!(s, "{byte:02x}");
            }
            s
        }
        Value::Uuid(u) => u.hyphenated().to_string(),
        Value::Date(d) => {
            let (date, bc) = ymd(*d);
            format!("{date}{bc}")
        }
        Value::Time(t) => hms(*t),
        Value::TimeTz(t, off) => format!("{}{}", hms(*t), offset(*off)),
        Value::Timestamp(ts) => {
            let (date, bc) = ymd(ts.date());
            format!("{date} {}{bc}", hms(ts.time()))
        }
        Value::TimestampTz(ts) => {
            let local = ts.naive_local();
            let (date, bc) = ymd(local.date());
            format!("{date} {}{}{bc}", hms(local.time()), offset(*ts.offset()))
        }
        Value::Infinity => "infinity".to_owned(),
        Value::NegInfinity => "-infinity".to_owned(),
        Value::Interval(iv) => interval(*iv),
        Value::Inet(i) => {
            let max = if i.addr.is_ipv4() { 32 } else { 128 };
            if scalar == Scalar::Cidr || i.prefix != max {
                format!("{}/{}", i.addr, i.prefix)
            } else {
                i.addr.to_string()
            }
        }
        Value::Array(a) => {
            let mut s = a.dimensions.unwrap_or("").to_owned();
            array_items(&mut s, &a.items);
            s
        }
        Value::Range(r) => range(r),
        Value::Geometry(g) => {
            let mut s = String::with_capacity(g.bytes.len() * 2);
            for byte in &g.bytes {
                let _ = write!(s, "{byte:02X}");
            }
            s
        }
    }
}

/// CockroachDB prints decimals as the General Decimal Arithmetic "to-scientific-string": plain
/// unless the adjusted exponent is below -6.
fn decimal_gda(d: Decimal) -> String {
    let negative = d.is_sign_negative() && !d.is_zero();
    let coefficient = d.mantissa().unsigned_abs().to_string();
    let exponent = -i64::from(d.scale());
    let adjusted = exponent + coefficient.len() as i64 - 1;
    if adjusted >= -6 {
        return d.to_string();
    }
    let (first, rest) = coefficient.split_at(1);
    let point = if rest.is_empty() { "" } else { "." };
    format!(
        "{}{first}{point}{rest}E{adjusted}",
        if negative { "-" } else { "" }
    )
}

/// Float output with `extra_float_digits > 0`: the shortest digits that round-trip, in fixed
/// notation for decimal exponents from -4 up to (not including) a limit, otherwise `d.ddde±XX`.
/// PostgreSQL's limit is 6 (`real`) or 15 (`double precision`); CockroachDB formats with Go's
/// `%g`, whose limit is 6 for both.
fn float(f: f64, single: bool, engine: EngineKind) -> String {
    if f.is_nan() {
        return "NaN".to_owned();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    let cockroach = engine == EngineKind::Cockroach;
    let sci = shortest_digits(f, single, cockroach);
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let limit = if single || cockroach { 6 } else { 15 };
    if (-4..limit).contains(&exp) {
        let len = digits.len() as i32;
        let body = if exp < 0 {
            format!("0.{}{digits}", "0".repeat((-exp - 1) as usize))
        } else if len <= exp + 1 {
            format!("{digits}{}", "0".repeat((exp + 1 - len) as usize))
        } else {
            let (int, frac) = digits.split_at((exp + 1) as usize);
            format!("{int}.{frac}")
        };
        format!("{sign}{body}")
    } else {
        let (first, rest) = digits.split_at(1);
        let point = if rest.is_empty() { "" } else { "." };
        let exp_sign = if exp < 0 { '-' } else { '+' };
        format!("{sign}{first}{point}{rest}e{exp_sign}{:02}", exp.abs())
    }
}

/// Scientific digits as the servers pick them: the shortest decimal inside the float's rounding
/// interval, nearest to the exact value, ties to an even last digit. PostgreSQL's Ryu port never
/// uses a bound of the interval (a decimal exactly halfway between two floats); Go (CockroachDB)
/// does when the float's mantissa is even, since such a decimal reads back as it. Rust's shortest
/// form differs from PostgreSQL in both edge cases: it may pick a halfway decimal
/// (`2.933807542809597e16`, PostgreSQL `2.9338075428095968e+16`) and rounds ties up
/// (`1.7024818876399063e15`, PostgreSQL `1.7024818876399062e+15`).
fn shortest_digits(f: f64, single: bool, accept_even_bounds: bool) -> String {
    if f == 0.0 {
        return if f.is_sign_negative() { "-0e0" } else { "0e0" }.to_owned();
    }
    // The exact decimal expansion: every float has a finite one, and Rust prints it exactly.
    let exact = if single {
        format!("{:.200e}", f as f32)
    } else {
        format!("{f:.800e}")
    };
    let (mantissa, exp) = exact.split_once('e').unwrap_or((&exact, "0"));
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).collect();
    let exp: i32 = exp.parse().unwrap_or(0);
    let reads_back = |text: &str| {
        if single {
            text.parse::<f32>().ok().map(f32::to_bits) == Some((f as f32).to_bits())
        } else {
            text.parse::<f64>().ok().map(f64::to_bits) == Some(f.to_bits())
        }
    };
    let max = if single { 9 } else { 17 };
    for p in 1..=max {
        let (nearest, e) = round_half_even(&digits, exp, p);
        let mut candidates = vec![(nearest.clone(), e)];
        // When the nearest is not usable, a neighbour in the last place may still be inside.
        candidates.extend(step(&nearest, e, true));
        candidates.extend(step(&nearest, e, false));
        for (d, e) in candidates {
            let text = sci(sign, &d, e);
            let even = if single {
                (f as f32).to_bits() & 1 == 0
            } else {
                f.to_bits() & 1 == 0
            };
            if reads_back(&text) && ((accept_even_bounds && even) || !is_tie(&text, single)) {
                return text;
            }
        }
    }
    format!("{sign}{}", exact.trim_start_matches('-'))
}

fn sci(sign: &str, digits: &[u8], exp: i32) -> String {
    let (first, rest) = digits.split_at(1);
    let point = if rest.is_empty() { "" } else { "." };
    format!(
        "{sign}{}{point}{}e{exp}",
        String::from_utf8_lossy(first),
        String::from_utf8_lossy(rest)
    )
}

/// The first `p` significant digits of `digits × 10^exp` (one digit before the point), rounded
/// half to even.
fn round_half_even(digits: &[u8], exp: i32, p: usize) -> (Vec<u8>, i32) {
    let mut head: Vec<u8> = digits.iter().take(p).copied().collect();
    head.resize(p, b'0');
    let next = digits.get(p).copied().unwrap_or(b'0');
    let rest_nonzero = digits.iter().skip(p + 1).any(|d| *d != b'0');
    let odd = head.last().is_some_and(|d| (d - b'0') % 2 == 1);
    let up = next > b'5' || (next == b'5' && (rest_nonzero || odd));
    if up {
        step(&head, exp, true).unwrap_or((head, exp))
    } else {
        (head, exp)
    }
}

/// `digits` plus or minus one in the last place, keeping the length (carrying into the exponent).
fn step(digits: &[u8], exp: i32, up: bool) -> Option<(Vec<u8>, i32)> {
    let mut out = digits.to_vec();
    for d in out.iter_mut().rev() {
        match (up, *d) {
            (true, b'9') => *d = b'0',
            (false, b'0') => *d = b'9',
            (true, _) => {
                *d += 1;
                return Some((out, exp));
            }
            (false, _) => {
                *d -= 1;
                // 1000 - 1 = 0999: one digit shorter, one power lower.
                return if out.first() == Some(&b'0') {
                    out.remove(0);
                    out.push(b'9');
                    Some((out, exp - 1))
                } else {
                    Some((out, exp))
                };
            }
        }
    }
    // 999 + 1 = 1000: carries out of the first digit.
    up.then(|| {
        let mut carried = vec![b'1'];
        carried.resize(digits.len(), b'0');
        (carried, exp + 1)
    })
}

/// Whether the decimal `text` lies exactly halfway between two floats: then a value just above it
/// and one just below it read back as different floats.
fn is_tie(text: &str, single: bool) -> bool {
    let (mantissa, exp) = text.split_once('e').unwrap_or((text, "0"));
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let Ok(exp) = exp.parse::<i32>() else {
        return false;
    };
    // `0.ddd…` scaled so the decimal point sits after the first digit again.
    let exp = exp + 1;
    let above = format!("{sign}0.{digits}{}1e{exp}", "0".repeat(40));
    let Some(below_digits) = decrement(&digits) else {
        return false;
    };
    let below = format!("{sign}0.{below_digits}{}e{exp}", "9".repeat(40));
    if single {
        above.parse::<f32>().ok().map(f32::to_bits) != below.parse::<f32>().ok().map(f32::to_bits)
    } else {
        above.parse::<f64>().ok().map(f64::to_bits) != below.parse::<f64>().ok().map(f64::to_bits)
    }
}

/// `digits - 1` in the last place, same length (`None` for all zeros).
fn decrement(digits: &str) -> Option<String> {
    let mut out: Vec<u8> = digits.bytes().collect();
    for b in out.iter_mut().rev() {
        if *b == b'0' {
            *b = b'9';
        } else {
            *b -= 1;
            return String::from_utf8(out).ok();
        }
    }
    None
}

/// ISO date and the era suffix (` BC` goes after the whole value).
fn ymd(d: NaiveDate) -> (String, &'static str) {
    let year = d.year();
    let (year, bc) = if year <= 0 {
        (1 - year, " BC")
    } else {
        (year, "")
    };
    (format!("{year:04}-{:02}-{:02}", d.month(), d.day()), bc)
}

fn hms(t: NaiveTime) -> String {
    let mut s = format!("{:02}:{:02}:{:02}", t.hour(), t.minute(), t.second());
    push_fraction(&mut s, i64::from(t.nanosecond() / 1000));
    s
}

/// `.ffffff` without trailing zeros, nothing for zero.
fn push_fraction(s: &mut String, micros: i64) {
    if micros != 0 {
        let frac = format!("{micros:06}");
        s.push('.');
        s.push_str(frac.trim_end_matches('0'));
    }
}

fn offset(off: FixedOffset) -> String {
    let secs = off.local_minus_utc();
    let sign = if secs < 0 { '-' } else { '+' };
    let secs = secs.abs();
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    let mut out = format!("{sign}{h:02}");
    if m != 0 || s != 0 {
        let _ = write!(out, ":{m:02}");
    }
    if s != 0 {
        let _ = write!(out, ":{s:02}");
    }
    out
}

/// PostgreSQL's `EncodeInterval` for `IntervalStyle = postgres`.
fn interval(iv: Interval) -> String {
    let mut out = String::new();
    let mut is_zero = true;
    let mut is_before = false;
    let mut part = |value: i32, unit: &str, out: &mut String| {
        if value == 0 {
            return;
        }
        let _ = write!(
            out,
            "{}{}{value} {unit}{}",
            if is_zero { "" } else { " " },
            if is_before && value > 0 { "+" } else { "" },
            if value != 1 { "s" } else { "" }
        );
        is_before = value < 0;
        is_zero = false;
    };
    part(iv.months / 12, "year", &mut out);
    part(iv.months % 12, "mon", &mut out);
    part(iv.days, "day", &mut out);
    if is_zero || iv.micros != 0 {
        let negative = iv.micros < 0;
        let total = iv.micros.unsigned_abs();
        let secs = total / 1_000_000;
        let _ = write!(
            out,
            "{}{}{:02}:{:02}:{:02}",
            if is_zero { "" } else { " " },
            if negative {
                "-"
            } else if is_before {
                "+"
            } else {
                ""
            },
            secs / 3600,
            secs / 60 % 60,
            secs % 60
        );
        push_fraction(&mut out, (total % 1_000_000) as i64);
    }
    out
}

fn array_items(out: &mut String, items: &[ArrayItem<'_>]) {
    out.push('{');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        match item {
            ArrayItem::Null => out.push_str("NULL"),
            ArrayItem::Nested(inner) => array_items(out, inner),
            ArrayItem::Text(t) => {
                let needs_quotes = t.is_empty()
                    || t.eq_ignore_ascii_case("NULL")
                    || t.chars()
                        .any(|c| matches!(c, '{' | '}' | ',' | '"' | '\\') || is_pg_space(c));
                if needs_quotes {
                    out.push('"');
                    for c in t.chars() {
                        if c == '"' || c == '\\' {
                            out.push('\\');
                        }
                        out.push(c);
                    }
                    out.push('"');
                } else {
                    out.push_str(t);
                }
            }
        }
    }
    out.push('}');
}

/// The scanner's whitespace (`scanner_isspace`): space, tab, newline, carriage return, form feed.
fn is_pg_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

fn range(r: &RangeView<'_>) -> String {
    if r.empty {
        return "empty".to_owned();
    }
    let mut out = String::from(if r.lower_inclusive { "[" } else { "(" });
    let bound = |out: &mut String, b: Option<&str>| {
        let Some(b) = b else { return };
        let needs_quotes = b.is_empty()
            || b.chars()
                .any(|c| matches!(c, '"' | '\\' | '(' | ')' | '[' | ']' | ',') || is_pg_space(c));
        if !needs_quotes {
            out.push_str(b);
            return;
        }
        out.push('"');
        for c in b.chars() {
            if c == '"' || c == '\\' {
                out.push(c);
            }
            out.push(c);
        }
        out.push('"');
    };
    bound(&mut out, r.lower.as_deref());
    out.push(',');
    bound(&mut out, r.upper.as_deref());
    out.push(if r.upper_inclusive { ']' } else { ')' });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{Scalar, TypeCategory, parse};

    /// Server output collected from PostgreSQL 18 and CockroachDB v26.4 with the design §6.5
    /// session settings; the integration test checks many more against live servers.
    #[test]
    fn known_server_text_round_trips() {
        use EngineKind::{Cockroach as C, Postgres as P};
        use Scalar::*;
        let cases: &[(TypeCategory, &str, EngineKind)] = &[
            (TypeCategory::Scalar(Float64), "1e+22", P),
            (TypeCategory::Scalar(Float64), "1.2345678901234568e+17", P),
            (TypeCategory::Scalar(Float64), "2.9338075428095968e+16", P),
            (TypeCategory::Scalar(Float64), "1.7024818876399062e+15", P),
            (TypeCategory::Scalar(Float64), "0.0001", P),
            (TypeCategory::Scalar(Float64), "1e-05", P),
            (TypeCategory::Scalar(Float64), "1.5e-07", P),
            (TypeCategory::Scalar(Float64), "-0", P),
            (TypeCategory::Scalar(Float64), "100", P),
            (TypeCategory::Scalar(Float64), "1.7976931348623157e+308", P),
            (TypeCategory::Scalar(Float32), "1.6777216e+07", P),
            (TypeCategory::Scalar(Float32), "3.4e+38", P),
            (TypeCategory::Scalar(Float32), "0.1", P),
            (TypeCategory::Scalar(Float64), "1.2491415563182161e+10", C),
            (TypeCategory::Scalar(Float64), "100", C),
            (TypeCategory::Scalar(Float64), "1e+15", C),
            (TypeCategory::Scalar(Numeric), "1.10", P),
            (TypeCategory::Scalar(Numeric), "0.000000001", P),
            (TypeCategory::Scalar(Numeric), "1E-9", C),
            (TypeCategory::Scalar(Numeric), "0.0", C),
            (TypeCategory::Scalar(Timestamp), "0044-03-15 12:00:00 BC", P),
            (
                TypeCategory::Scalar(Timestamp),
                "2026-01-02 03:04:05.000123",
                P,
            ),
            (
                TypeCategory::Scalar(TimestampTz),
                "2026-01-02 03:04:05.25+00",
                P,
            ),
            (TypeCategory::Scalar(TimeTz), "03:04:05+05:30", P),
            (TypeCategory::Scalar(Date), "-infinity", P),
            (TypeCategory::Scalar(Interval), "1 day 02:03:04", P),
            (TypeCategory::Scalar(Interval), "1 mon -1 days +01:00:00", P),
            (TypeCategory::Scalar(Interval), "-00:00:01", P),
            (TypeCategory::Scalar(Interval), "00:00:00", P),
            (TypeCategory::Scalar(Interval), "100:00:00", P),
            (TypeCategory::Scalar(Interval), "10 mons", P),
            (TypeCategory::Scalar(Bytes), "\\x", P),
            (TypeCategory::Scalar(Bytes), "\\x00ff10", P),
            (
                TypeCategory::Scalar(Uuid),
                "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11",
                P,
            ),
            (TypeCategory::Scalar(Inet), "192.168.0.1", P),
            (TypeCategory::Scalar(Inet), "192.168.0.1/24", P),
            (TypeCategory::Scalar(Cidr), "192.168.0.0/24", P),
            (TypeCategory::Scalar(Cidr), "2001:db8::/32", P),
            (
                TypeCategory::Array(Text),
                r#"{"a b","c\"d","e\\f",NULL,"","NULL","{x}",é}"#,
                P,
            ),
            (TypeCategory::Array(Int), "{{1,2},{3,4}}", P),
            (
                TypeCategory::Array(Timestamp),
                r#"{"2026-01-01 00:00:00"}"#,
                P,
            ),
            (TypeCategory::Range(Numeric), "[1.5,)", P),
            (
                TypeCategory::Range(Timestamp),
                r#"["2026-01-01 00:00:00","2026-02-01 00:00:00")"#,
                P,
            ),
            (TypeCategory::Range(Int), "empty", P),
            (
                TypeCategory::Scalar(Geometry),
                "0101000020E6100000000000000000F83F0000000000000440",
                C,
            ),
        ];
        for (cat, text, engine) in cases {
            let v = parse(*cat, text);
            assert!(!matches!(v, Value::Other(_)), "{text} did not parse");
            assert_eq!(canonical_text(&v, cat.scalar(), *engine), *text, "{v:?}");
        }
    }
}
