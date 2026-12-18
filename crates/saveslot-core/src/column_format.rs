//! Per-column display formats (Phase 12i, ADR-043): number grouping and decimals, date/time
//! patterns, the time zone timestamps are shown in, binary as hex/base64/text and booleans as text
//! or a check box. Formats change only what the grid draws: copy, edit and apply always use the
//! value the server sent. Anything a format cannot read (`NaN`, `infinity`, BC dates, `1e+20`) is
//! shown as the server sent it.

use std::fmt::Write as _;

use chrono::format::{Item, StrftimeItems};
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use serde::{Deserialize, Serialize};

use crate::display::{TypeClass, bytea_summary, format_bytes, single_line};

/// How one column's values are drawn. The default draws them as the server sent them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColumnFormat {
    /// Thousands separators in numbers (`1,234,567.5`).
    pub grouping: bool,
    /// Round numbers to this many decimals (half away from zero), padding with zeros.
    pub decimals: Option<u8>,
    /// A `strftime` pattern for dates, times and timestamps, e.g. `%d.%m.%Y %H:%M`.
    pub pattern: Option<String>,
    pub zone: ZoneDisplay,
    pub binary: BinaryDisplay,
    pub boolean: BoolDisplay,
}

/// The time zone timestamps with a time zone are shown in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ZoneDisplay {
    /// As the server sent it: the session's `TimeZone`.
    #[default]
    Session,
    /// This computer's time zone.
    Local,
    Utc,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BinaryDisplay {
    #[default]
    Hex,
    Base64,
    /// The bytes read as UTF-8 (invalid sequences shown as `�`).
    Text,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BoolDisplay {
    #[default]
    Text,
    CheckBox,
}

/// The offset of this computer's time zone at an instant (DST changes it), given by the UI.
pub type LocalOffset<'a> = &'a dyn Fn(DateTime<Utc>) -> FixedOffset;

/// Bytes decoded for a binary preview; the size shown is always the whole value's.
const BINARY_PREVIEW_BYTES: usize = 96;

impl ColumnFormat {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The display text of a non-NULL `raw` value of `class`, or `None` when the format does not
    /// change it (the caller then draws it as usual).
    pub fn apply(&self, raw: &str, class: TypeClass, local: LocalOffset) -> Option<String> {
        match class {
            TypeClass::Number => (self.grouping || self.decimals.is_some())
                .then(|| format_number(raw, self.grouping, self.decimals))
                .flatten(),
            TypeClass::Timestamp => (self.pattern.is_some() || self.zone != ZoneDisplay::Session)
                .then(|| format_datetime(raw, self.pattern.as_deref(), self.zone, local))
                .flatten(),
            TypeClass::Bytea => match self.binary {
                BinaryDisplay::Hex => None,
                BinaryDisplay::Base64 => Some(binary_preview(raw, base64)),
                BinaryDisplay::Text => Some(binary_preview(raw, |b| {
                    single_line(&String::from_utf8_lossy(b))
                })),
            },
            TypeClass::Bool => match (self.boolean, raw) {
                (BoolDisplay::CheckBox, "t" | "true") => Some("☑".into()),
                (BoolDisplay::CheckBox, "f" | "false") => Some("☐".into()),
                _ => None,
            },
            _ => None,
        }
    }
}

/// `-1234567.891` with grouping and 2 decimals → `-1,234,567.89`. `None` for anything that is not
/// a plain decimal (`NaN`, `Infinity`, exponents, `money` with its currency sign).
pub fn format_number(raw: &str, grouping: bool, decimals: Option<u8>) -> Option<String> {
    let expanded = crate::display::expand_exponent(raw);
    let raw = expanded.as_deref().unwrap_or(raw);
    let (neg, body) = match raw.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, raw),
    };
    let (int, frac) = body.split_once('.').unwrap_or((body, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() || !digits(int) || !digits(frac) || (body.contains('.') && frac.is_empty()) {
        return None;
    }
    let (mut int, mut frac): (Vec<u8>, Vec<u8>) = (int.bytes().collect(), frac.bytes().collect());
    if let Some(n) = decimals.map(usize::from) {
        if frac.len() > n {
            let round_up = frac[n] >= b'5';
            frac.truncate(n);
            if round_up && !increment(&mut frac) && !increment(&mut int) {
                int.insert(0, b'1');
            }
        }
        frac.resize(n, b'0');
    }
    let int = String::from_utf8(int).ok()?;
    let frac = String::from_utf8(frac).ok()?;
    let zero = int.bytes().all(|b| b == b'0') && frac.bytes().all(|b| b == b'0');
    let mut out = String::with_capacity(raw.len() + raw.len() / 3 + 2);
    if neg && !zero {
        out.push('-');
    }
    if grouping {
        for (i, c) in int.chars().enumerate() {
            if i > 0 && (int.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(c);
        }
    } else {
        out.push_str(&int);
    }
    if !frac.is_empty() {
        out.push('.');
        out.push_str(&frac);
    }
    Some(out)
}

/// Add one to a string of ASCII digits; false when it carried out of the first digit (`99` → `00`).
fn increment(digits: &mut [u8]) -> bool {
    for d in digits.iter_mut().rev() {
        if *d == b'9' {
            *d = b'0';
        } else {
            *d += 1;
            return true;
        }
    }
    false
}

/// Whether `pattern` is a `strftime` pattern chrono can format (an invalid one would fail).
pub fn valid_pattern(pattern: &str) -> bool {
    !StrftimeItems::new(pattern).any(|i| matches!(i, Item::Error))
}

/// A date, time or timestamp in `pattern` (default: ISO, as the server prints it) and, when it
/// carries an offset, in `zone`.
pub fn format_datetime(
    raw: &str,
    pattern: Option<&str>,
    zone: ZoneDisplay,
    local: LocalOffset,
) -> Option<String> {
    let pattern = pattern.filter(|p| valid_pattern(p));
    let mut out = String::new();
    if let Ok(t) = DateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S%.f%#z") {
        let t = match zone {
            ZoneDisplay::Session => t,
            ZoneDisplay::Utc => t.with_timezone(&FixedOffset::east_opt(0)?),
            ZoneDisplay::Local => t.with_timezone(&local(t.with_timezone(&Utc))),
        };
        match pattern {
            Some(p) => write!(out, "{}", t.format(p)).ok()?,
            None => {
                write!(out, "{}", t.format("%Y-%m-%d %H:%M:%S%.f")).ok()?;
                out.push_str(&pg_offset(t.offset().local_minus_utc()));
            }
        }
        return Some(out);
    }
    let p = pattern?;
    if let Ok(t) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S%.f") {
        write!(out, "{}", t.format(p)).ok()?;
    } else if let Ok(d) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        // A pattern with time fields cannot format a date: show the date unchanged.
        write!(out, "{}", d.format(p)).ok()?;
    } else if let Ok(t) = NaiveTime::parse_from_str(raw, "%H:%M:%S%.f") {
        write!(out, "{}", t.format(p)).ok()?;
    } else {
        return None;
    }
    Some(out)
}

/// An offset as PostgreSQL prints it: `+00`, `+05:30`, `-03:30`.
fn pg_offset(secs: i32) -> String {
    let sign = if secs < 0 { '-' } else { '+' };
    let (h, m) = (secs.abs() / 3600, secs.abs() % 3600 / 60);
    if m == 0 {
        format!("{sign}{h:02}")
    } else {
        format!("{sign}{h:02}:{m:02}")
    }
}

/// The first bytes of a `\x…` value rendered by `show`, with the whole value's size.
fn binary_preview(raw: &str, show: impl Fn(&[u8]) -> String) -> String {
    let hex = raw.strip_prefix("\\x").unwrap_or(raw);
    let total = hex.len() / 2;
    let shown = hex.get(..BINARY_PREVIEW_BYTES * 2).unwrap_or(hex);
    let bytes: Option<Vec<u8>> = (0..shown.len() / 2)
        .map(|i| u8::from_str_radix(shown.get(i * 2..i * 2 + 2)?, 16).ok())
        .collect();
    let Some(bytes) = bytes else {
        return bytea_summary(raw);
    };
    let more = if total > bytes.len() { "…" } else { "" };
    format!("{}{more} [{}]", show(&bytes), format_bytes(total))
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(A[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn utc(_: DateTime<Utc>) -> FixedOffset {
        FixedOffset::east_opt(0).unwrap()
    }

    fn tokyo(_: DateTime<Utc>) -> FixedOffset {
        FixedOffset::east_opt(9 * 3600).unwrap()
    }

    #[test]
    fn numbers_group_and_round_half_away_from_zero() {
        let f = |raw, g, d| format_number(raw, g, d);
        assert_eq!(
            f("1234567.891", true, None).as_deref(),
            Some("1,234,567.891")
        );
        assert_eq!(
            f("1234567.891", true, Some(2)).as_deref(),
            Some("1,234,567.89")
        );
        assert_eq!(f("-999.995", true, Some(2)).as_deref(), Some("-1,000.00"));
        assert_eq!(f("0.5", false, Some(0)).as_deref(), Some("1"));
        assert_eq!(f("-0.004", false, Some(2)).as_deref(), Some("0.00"));
        assert_eq!(f("12", false, Some(3)).as_deref(), Some("12.000"));
        assert_eq!(f("123", true, None).as_deref(), Some("123"));
        // Exponent text a float column holds is read as the number it is.
        assert_eq!(
            f("1.5453025e+07", true, Some(1)).as_deref(),
            Some("15,453,025.0")
        );
        assert_eq!(f("123456", true, None).as_deref(), Some("123,456"));
        for raw in [
            "NaN",
            "Infinity",
            "-Infinity",
            "1e+40",
            "$1,000.00",
            "",
            "-",
            "1.",
            ".5",
        ] {
            assert_eq!(f(raw, true, Some(2)), None, "{raw}");
        }
    }

    #[test]
    fn timestamps_convert_zones_and_follow_patterns() {
        let raw = "2024-02-29 23:34:56.789+05:30";
        let p = Some("%d.%m.%Y %H:%M");
        assert_eq!(
            format_datetime(raw, None, ZoneDisplay::Utc, &utc).as_deref(),
            Some("2024-02-29 18:04:56.789+00")
        );
        assert_eq!(
            format_datetime(raw, p, ZoneDisplay::Local, &tokyo).as_deref(),
            Some("01.03.2024 03:04")
        );
        assert_eq!(
            format_datetime(raw, p, ZoneDisplay::Session, &utc).as_deref(),
            Some("29.02.2024 23:34")
        );
        assert_eq!(
            format_datetime("2024-02-29 12:00:00+00", None, ZoneDisplay::Local, &tokyo).as_deref(),
            Some("2024-02-29 21:00:00+09")
        );
        // No offset: the pattern applies, the zone cannot.
        assert_eq!(
            format_datetime("2024-02-29 12:00:00", p, ZoneDisplay::Utc, &tokyo).as_deref(),
            Some("29.02.2024 12:00")
        );
        assert_eq!(
            format_datetime("2024-02-29", Some("%d %b %Y"), ZoneDisplay::Session, &utc).as_deref(),
            Some("29 Feb 2024")
        );
        assert_eq!(
            format_datetime("13:05:00", Some("%I:%M %p"), ZoneDisplay::Session, &utc).as_deref(),
            Some("01:05 PM")
        );
        for raw in [
            "infinity",
            "-infinity",
            "2024-02-29 12:00:00 BC",
            "0044-03-15 BC",
        ] {
            assert_eq!(
                format_datetime(raw, p, ZoneDisplay::Utc, &utc),
                None,
                "{raw}"
            );
        }
        // An invalid pattern is ignored rather than failing.
        assert!(!valid_pattern("%Q"));
        assert_eq!(
            format_datetime("2024-02-29", Some("%Q"), ZoneDisplay::Session, &utc),
            None
        );
    }

    #[test]
    fn binary_shows_base64_or_text_with_the_full_size() {
        let fmt = |binary| ColumnFormat {
            binary,
            ..Default::default()
        };
        let raw = "\\x68656c6c6f";
        assert_eq!(
            fmt(BinaryDisplay::Base64)
                .apply(raw, TypeClass::Bytea, &utc)
                .as_deref(),
            Some("aGVsbG8= [5 B]")
        );
        assert_eq!(
            fmt(BinaryDisplay::Text)
                .apply(raw, TypeClass::Bytea, &utc)
                .as_deref(),
            Some("hello [5 B]")
        );
        assert_eq!(
            fmt(BinaryDisplay::Hex).apply(raw, TypeClass::Bytea, &utc),
            None
        );
        let big = format!("\\x{}", "ff".repeat(1000));
        let shown = fmt(BinaryDisplay::Text)
            .apply(&big, TypeClass::Bytea, &utc)
            .unwrap();
        assert!(shown.ends_with("… [1000 B]"), "{shown}");
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
    }

    #[test]
    fn booleans_as_check_boxes_and_defaults_change_nothing() {
        let cb = ColumnFormat {
            boolean: BoolDisplay::CheckBox,
            ..Default::default()
        };
        assert_eq!(cb.apply("t", TypeClass::Bool, &utc).as_deref(), Some("☑"));
        assert_eq!(
            cb.apply("false", TypeClass::Bool, &utc).as_deref(),
            Some("☐")
        );
        let d = ColumnFormat::default();
        assert!(d.is_default());
        for (raw, class) in [
            ("1234.5", TypeClass::Number),
            ("2024-01-01 00:00:00+00", TypeClass::Timestamp),
            ("\\x00", TypeClass::Bytea),
            ("t", TypeClass::Bool),
        ] {
            assert_eq!(d.apply(raw, class, &utc), None);
        }
    }

    proptest! {
        #[test]
        fn number_formatting_never_panics_and_keeps_the_digits(
            raw in "-?[0-9]{1,30}(\\.[0-9]{0,12})?", g: bool, d in proptest::option::of(0u8..8)
        ) {
            if let Some(s) = format_number(&raw, g, d) {
                let plain: String = s.chars().filter(|c| *c != ',').collect();
                prop_assert!(plain.parse::<f64>().is_ok(), "{}", s);
                if d.is_none() {
                    prop_assert_eq!(plain.trim_start_matches('-'), raw.trim_start_matches('-'));
                }
            }
        }

        #[test]
        fn any_text_formats_without_panicking(raw in "\\PC{0,40}", p in "\\PC{0,12}") {
            let f = ColumnFormat {
                grouping: true,
                decimals: Some(2),
                pattern: Some(p),
                zone: ZoneDisplay::Utc,
                binary: BinaryDisplay::Text,
                boolean: BoolDisplay::CheckBox,
            };
            for class in [TypeClass::Number, TypeClass::Timestamp, TypeClass::Bytea, TypeClass::Bool] {
                let _ = f.apply(&raw, class, &utc);
            }
        }
    }
}
