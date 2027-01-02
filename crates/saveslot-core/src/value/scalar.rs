//! Parsers for one scalar value in the server's text format. Each returns `None` for text it does
//! not recognise; the caller then keeps the text as `Value::Other`.

use std::borrow::Cow;
use std::net::IpAddr;

use chrono::{FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone as _};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{Scalar, Value, interval};

/// An `inet` or `cidr` value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Inet {
    pub addr: IpAddr,
    pub prefix: u8,
}

/// A geometry as (E)WKB bytes, with the SRID from the EWKB header when there is one. The shapes
/// themselves are decoded by the geo viewer (ADR-036), which needs them; sorting and display do not.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GeomView {
    pub srid: Option<u32>,
    pub bytes: Vec<u8>,
}

pub(super) fn parse(scalar: Scalar, text: &str) -> Option<Value<'_>> {
    Some(match scalar {
        Scalar::Bool => Value::Bool(match text {
            "t" | "true" => true,
            "f" | "false" => false,
            _ => return None,
        }),
        Scalar::Int => Value::Int(text.parse().ok()?),
        Scalar::Numeric => numeric(text)?,
        Scalar::Float32 | Scalar::Float64 => Value::Float(float(text)?),
        Scalar::Text => Value::Text(text),
        Scalar::Bytes => Value::Bytes(Cow::Owned(hex(text.strip_prefix("\\x")?)?)),
        Scalar::Uuid => Value::Uuid(Uuid::try_parse(text).ok()?),
        Scalar::Date => infinite(text).or_else(|| date(text).map(Value::Date))?,
        Scalar::Time => Value::Time(time(text)?),
        Scalar::TimeTz => {
            let (t, offset) = split_offset(text)?;
            Value::TimeTz(time(t)?, offset)
        }
        Scalar::Timestamp => infinite(text).or_else(|| timestamp(text).map(Value::Timestamp))?,
        Scalar::TimestampTz => infinite(text).or_else(|| timestamptz(text))?,
        Scalar::Interval => Value::Interval(interval::parse(text)?),
        Scalar::Json => Value::Json(text),
        Scalar::Inet | Scalar::Cidr => Value::Inet(inet(text)?),
        Scalar::Geometry => Value::Geometry(geometry(text)?),
        Scalar::Other => return None,
    })
}

/// ADR-034: `Decimal` when it holds the value exactly, otherwise the exact text. CockroachDB prints
/// some values in exponent form (`1E-9`, `1.0E+40`); a negative exponent only moves the scale, a
/// positive one would need digits `Decimal` keeps differently, so that stays text.
fn numeric(text: &str) -> Option<Value<'_>> {
    if matches!(text, "NaN" | "Infinity" | "-Infinity") {
        return Some(Value::BigInt(text));
    }
    let (mantissa, exponent) = match text.find(['e', 'E']) {
        Some(i) => (text.get(..i)?, text.get(i + 1..)?.parse::<i64>().ok()?),
        None => (text, 0),
    };
    if !is_plain_number(mantissa) {
        return None;
    }
    let exact = Decimal::from_str_exact(mantissa).ok().and_then(|mut d| {
        let scale = i64::from(d.scale()).checked_sub(exponent)?;
        let scale = u32::try_from(scale).ok()?;
        d.set_scale(scale).ok()?;
        Some(d)
    });
    Some(exact.map_or(Value::BigInt(text), Value::Decimal))
}

/// `-?digits[.digits]`, the only shape the servers print (no `+`, no spaces, no `_`).
fn is_plain_number(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = s.split_once('.').unwrap_or((s, "0"));
    !int.is_empty()
        && !frac.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.bytes().all(|b| b.is_ascii_digit())
}

fn float(text: &str) -> Option<f64> {
    match text {
        // The second spelling of each is DuckDB's.
        "NaN" | "nan" => Some(f64::NAN),
        "Infinity" | "inf" => Some(f64::INFINITY),
        "-Infinity" | "-inf" => Some(f64::NEG_INFINITY),
        // Rust's parser also takes `Inf`, `NAN` and `+1`, which no server prints.
        _ if text.bytes().any(|b| b.is_ascii_alphabetic() && b != b'e')
            || text.starts_with('+') =>
        {
            None
        }
        _ => text.parse().ok(),
    }
}

pub(super) fn hex(digits: &str) -> Option<Vec<u8>> {
    let (pairs, rest) = digits.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|[hi, lo]| Some((hex_digit(*hi)? << 4) | hex_digit(*lo)?))
        .collect()
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn infinite(text: &str) -> Option<Value<'static>> {
    match text {
        "infinity" => Some(Value::Infinity),
        "-infinity" => Some(Value::NegInfinity),
        _ => None,
    }
}

/// Splits a trailing ` BC` (ISO DateStyle marks era that way, after the whole value). DuckDB
/// writes ` (BC)`.
fn era(text: &str) -> (&str, bool) {
    match text
        .strip_suffix(" BC")
        .or_else(|| text.strip_suffix(" (BC)"))
    {
        Some(rest) => (rest, true),
        None => (text, false),
    }
}

/// `YYYY-MM-DD` (four or more year digits), with ` BC` already removed. Year 1 BC is chrono's
/// year 0.
fn ymd(text: &str, bc: bool) -> Option<NaiveDate> {
    let mut parts = text.splitn(3, '-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if y.len() < 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let year: i32 = digits(y)?;
    let year = if bc { 1 - year } else { year };
    NaiveDate::from_ymd_opt(year, digits(m)?, digits(d)?)
}

fn digits<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

fn date(text: &str) -> Option<NaiveDate> {
    let (text, bc) = era(text);
    ymd(text, bc)
}

/// `HH:MM:SS[.ffffff]`. `24:00:00` (valid in PostgreSQL) has no `NaiveTime` and stays text.
pub(super) fn time(text: &str) -> Option<NaiveTime> {
    let (hms, frac) = text.split_once('.').unwrap_or((text, ""));
    let mut parts = hms.splitn(3, ':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    if h.len() != 2 || m.len() != 2 || s.len() != 2 || frac.len() > 6 {
        return None;
    }
    let micros = if frac.is_empty() {
        0
    } else {
        digits::<u32>(frac)? * 10u32.pow(6 - frac.len() as u32)
    };
    NaiveTime::from_hms_micro_opt(digits(h)?, digits(m)?, digits(s)?, micros)
}

fn timestamp(text: &str) -> Option<NaiveDateTime> {
    let (text, bc) = era(text);
    let (d, t) = text.split_once(' ')?;
    Some(ymd(d, bc)?.and_time(time(t)?))
}

fn timestamptz(text: &str) -> Option<Value<'_>> {
    let (text, bc) = era(text);
    let (d, rest) = text.split_once(' ')?;
    let (t, offset) = split_offset(rest)?;
    let local = ymd(d, bc)?.and_time(time(t)?);
    Some(Value::TimestampTz(
        offset.from_local_datetime(&local).single()?,
    ))
}

/// `<time>±HH[:MM[:SS]]`: the offset starts at the last sign.
fn split_offset(text: &str) -> Option<(&str, FixedOffset)> {
    let at = text.rfind(['+', '-'])?;
    let (t, off) = text.split_at(at);
    let sign = if off.starts_with('-') { -1 } else { 1 };
    let mut secs = 0;
    let parts: Vec<&str> = off.get(1..)?.split(':').collect();
    if parts.is_empty() || parts.len() > 3 {
        return None;
    }
    for (part, unit) in parts.iter().zip([3600, 60, 1]) {
        if part.len() != 2 {
            return None;
        }
        secs += digits::<i32>(part)? * unit;
    }
    Some((t, FixedOffset::east_opt(sign * secs)?))
}

fn inet(text: &str) -> Option<Inet> {
    let (addr, prefix) = match text.split_once('/') {
        Some((a, p)) => (a.parse::<IpAddr>().ok()?, Some(digits::<u8>(p)?)),
        None => (text.parse::<IpAddr>().ok()?, None),
    };
    let max = if addr.is_ipv4() { 32 } else { 128 };
    let prefix = prefix.unwrap_or(max);
    (prefix <= max).then_some(Inet { addr, prefix })
}

/// Hex EWKB as PostGIS and CockroachDB print it: byte order, type with flag bits, then the SRID
/// when the `0x2000_0000` flag is set.
fn geometry(text: &str) -> Option<GeomView> {
    let bytes = hex(text)?;
    let word = |at: usize| -> Option<u32> {
        let b: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(match bytes.first()? {
            0 => u32::from_be_bytes(b),
            1 => u32::from_le_bytes(b),
            _ => return None,
        })
    };
    let kind = word(1)?;
    let srid = if kind & 0x2000_0000 != 0 {
        Some(word(5)?)
    } else {
        None
    };
    Some(GeomView { srid, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{TypeCategory, parse as parse_value};

    fn p(s: Scalar, text: &str) -> Value<'_> {
        parse_value(TypeCategory::Scalar(s), text)
    }

    #[test]
    fn booleans_accept_both_spellings() {
        assert_eq!(p(Scalar::Bool, "t"), Value::Bool(true));
        assert_eq!(p(Scalar::Bool, "false"), Value::Bool(false));
        assert_eq!(p(Scalar::Bool, "yes"), Value::Other("yes"));
    }

    #[test]
    fn numerics_are_exact_or_stay_text() {
        assert_eq!(
            p(Scalar::Numeric, "1.10"),
            Value::Decimal(Decimal::new(110, 2))
        );
        assert_eq!(
            p(Scalar::Numeric, "1E-9"),
            Value::Decimal(Decimal::new(1, 9))
        );
        assert_eq!(p(Scalar::Numeric, "NaN"), Value::BigInt("NaN"));
        let big = "123456789012345678901234567890.5";
        assert_eq!(p(Scalar::Numeric, big), Value::BigInt(big));
        assert_eq!(
            p(Scalar::Numeric, "1.0000000000000000000E+40"),
            Value::BigInt("1.0000000000000000000E+40")
        );
        assert_eq!(p(Scalar::Numeric, "1,5"), Value::Other("1,5"));
        assert_eq!(p(Scalar::Numeric, "+1"), Value::Other("+1"));
    }

    #[test]
    fn floats_take_only_server_spellings() {
        assert_eq!(p(Scalar::Float64, "1e+22"), Value::Float(1e22));
        assert_eq!(
            p(Scalar::Float64, "-Infinity"),
            Value::Float(f64::NEG_INFINITY)
        );
        assert!(matches!(p(Scalar::Float64, "NaN"), Value::Float(f) if f.is_nan()));
        assert_eq!(p(Scalar::Float64, "Inf"), Value::Other("Inf"));
    }

    #[test]
    fn dates_and_timestamps_cover_era_and_infinity() {
        assert_eq!(
            p(Scalar::Date, "0001-01-01 BC"),
            Value::Date(NaiveDate::from_ymd_opt(0, 1, 1).unwrap())
        );
        assert_eq!(p(Scalar::Timestamp, "infinity"), Value::Infinity);
        assert_eq!(
            p(Scalar::Timestamp, "2026-01-02 03:04:05.000123"),
            Value::Timestamp(
                NaiveDate::from_ymd_opt(2026, 1, 2)
                    .unwrap()
                    .and_hms_micro_opt(3, 4, 5, 123)
                    .unwrap()
            )
        );
        let Value::TimestampTz(t) = p(Scalar::TimestampTz, "2026-01-02 03:04:05+05:30") else {
            panic!("timestamptz parses");
        };
        assert_eq!(t.offset().local_minus_utc(), 5 * 3600 + 30 * 60);
        assert_eq!(p(Scalar::Time, "24:00:00"), Value::Other("24:00:00"));
    }

    #[test]
    fn bytes_inet_and_geometry() {
        assert_eq!(
            p(Scalar::Bytes, "\\x00ff"),
            Value::Bytes(Cow::Owned(vec![0, 255]))
        );
        assert_eq!(p(Scalar::Bytes, "\\x0"), Value::Other("\\x0"));
        assert_eq!(p(Scalar::Inet, "10.0.0.1"), p(Scalar::Inet, "10.0.0.1/32"));
        assert_eq!(p(Scalar::Inet, "10.0.0.1/33"), Value::Other("10.0.0.1/33"));
        let Value::Geometry(g) = p(
            Scalar::Geometry,
            "0101000020E6100000000000000000F83F0000000000000440",
        ) else {
            panic!("EWKB parses");
        };
        assert_eq!(g.srid, Some(4326));
    }

    #[test]
    fn multi_byte_text_never_panics() {
        for s in Scalar::ALL {
            for text in ["é", "1é", "ü:ü:ü", "2026-é-01", "\\xé", "é/1", "12:00:00+é"] {
                let _ = p(s, text);
            }
        }
    }

    #[test]
    fn duckdbs_spellings_of_non_finite_floats_and_old_dates_are_read() {
        assert_eq!(p(Scalar::Float64, "inf"), Value::Float(f64::INFINITY));
        assert_eq!(p(Scalar::Float32, "-inf"), Value::Float(f64::NEG_INFINITY));
        assert!(matches!(p(Scalar::Float64, "nan"), Value::Float(f) if f.is_nan()));
        assert_eq!(
            p(Scalar::Date, "0001-01-01 (BC)"),
            p(Scalar::Date, "0001-01-01 BC")
        );
        assert!(matches!(p(Scalar::Date, "0044-03-15 (BC)"), Value::Date(_)));
    }
}
