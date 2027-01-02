//! Display formatting of text-protocol values (design §9.2). Display strings are built once per
//! cell when a page arrives, never on every render.

use crate::model::Cell;

/// Rendering class derived from `format_type` output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeClass {
    Number,
    Bool,
    Text,
    Bytea,
    Json,
    Timestamp,
    Interval,
    Array,
    Other,
}

impl TypeClass {
    pub fn right_aligned(self) -> bool {
        matches!(self, TypeClass::Number)
    }
}

pub fn classify(type_name: &str) -> TypeClass {
    let t = type_name.to_lowercase();
    if t.ends_with("[]") || t.starts_with('_') {
        return TypeClass::Array;
    }
    let base = t.split('(').next().unwrap_or(&t).trim();
    // MySQL appends these to a result column's type.
    let base = base
        .trim_end_matches(" zerofill")
        .trim_end_matches(" unsigned");
    match base {
        "smallint" | "integer" | "bigint" | "int" | "int2" | "int4" | "int8" | "numeric"
        | "decimal" | "real" | "double precision" | "float" | "float4" | "float8" | "oid"
        | "money" | "serial" | "bigserial" | "tinyint" | "mediumint" | "double" | "year"
        // DuckDB's.
        | "utinyint" | "usmallint" | "uinteger" | "ubigint" | "hugeint" | "uhugeint" | "bignum" => {
            TypeClass::Number
        }
        "boolean" | "bool" => TypeClass::Bool,
        "text" | "character varying" | "varchar" | "character" | "char" | "bpchar" | "name"
        | "string" | "citext" | "uuid" | "tinytext" | "mediumtext" | "longtext" | "enum"
        | "set" => TypeClass::Text,
        // SQLite reports the declared type; its BLOB cells arrive as `\x…` hex like bytea.
        // MySQL's binary and spatial values arrive as `\x…` hex too.
        "bytea" | "bytes" | "blob" | "binary" | "varbinary" | "tinyblob" | "mediumblob"
        | "longblob" | "geometry" => TypeClass::Bytea,
        "json" | "jsonb" => TypeClass::Json,
        "timestamp"
        | "timestamptz"
        | "timestamp with time zone"
        | "timestamp without time zone"
        | "datetime"
        | "date"
        | "time"
        | "timetz"
        | "time with time zone"
        | "time without time zone"
        | "timestamp_s"
        | "timestamp_ms"
        | "timestamp_ns"
        | "time_ns" => TypeClass::Timestamp,
        "interval" => TypeClass::Interval,
        _ => TypeClass::Other,
    }
}

/// What the grid draws for one cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayCell {
    pub text: String,
    pub is_null: bool,
    pub right: bool,
}

/// Longest string handed to the renderer; the full value stays available to the inspector/copy.
pub const MAX_DISPLAY_CHARS: usize = 300;

pub fn display_value(cell: &Cell, class: TypeClass) -> DisplayCell {
    let Some(raw) = cell.as_str() else {
        return DisplayCell {
            text: "NULL".into(),
            is_null: true,
            right: false,
        };
    };
    let text = match class {
        TypeClass::Bool => match raw {
            "t" | "true" => "true".to_owned(),
            "f" | "false" => "false".to_owned(),
            other => other.to_owned(),
        },
        TypeClass::Bytea => bytea_summary(raw),
        TypeClass::Number => expand_exponent(raw).unwrap_or_else(|| single_line(raw)),
        TypeClass::Json => single_line(&json_compact(raw)),
        _ => single_line(raw),
    };
    DisplayCell {
        text: truncate_chars(text),
        is_null: false,
        right: class.right_aligned(),
    }
}

/// Largest power of ten written out in full: `4.455e+08` becomes `445500000`, `1e+30` stays.
const MAX_EXPANDED_UP: i64 = 20;
/// Smallest: `1.5e-07` becomes `0.00000015`.
const MAX_EXPANDED_DOWN: i64 = 10;

/// A float the server printed in exponent form (`1.5453025e+07`) as the plain decimal it stands for,
/// by moving the decimal point in the text: exact, nothing is parsed as a float. `None` for
/// anything else (`NaN`, plain numbers, a power too large or small to read as digits).
pub fn expand_exponent(raw: &str) -> Option<String> {
    let (neg, body) = match raw.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, raw),
    };
    let (mantissa, exp) = body.split_once(['e', 'E'])?;
    let exp: i64 = exp.strip_prefix('+').unwrap_or(exp).parse().ok()?;
    if !(-MAX_EXPANDED_DOWN..=MAX_EXPANDED_UP).contains(&exp) {
        return None;
    }
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if int.is_empty() || !digits(int) || !digits(frac) {
        return None;
    }
    let all = format!("{int}{frac}");
    let point = int.len() as i64 + exp;
    let mut out = if point <= 0 {
        format!("0.{}{all}", "0".repeat(point.unsigned_abs() as usize))
    } else if point as usize >= all.len() {
        format!("{all}{}", "0".repeat(point as usize - all.len()))
    } else {
        format!("{}.{}", &all[..point as usize], &all[point as usize..])
    };
    if out.contains('.') {
        out.truncate(out.trim_end_matches('0').trim_end_matches('.').len());
    }
    // `0003.5e+2`-style leading zeros are not what a float prints, but keep the output tidy anyway.
    let trimmed = out.trim_start_matches('0');
    let out = if trimmed.is_empty() || trimmed.starts_with('.') {
        format!("0{trimmed}")
    } else {
        trimmed.to_owned()
    };
    Some(if neg && out != "0" {
        format!("-{out}")
    } else {
        out
    })
}

/// Newlines shown as `⏎`, tabs as spaces.
pub fn single_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(MAX_DISPLAY_CHARS * 4));
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' | '\n' => out.push('⏎'),
            '\t' => out.push(' '),
            c => out.push(c),
        }
        if out.len() > MAX_DISPLAY_CHARS * 4 {
            break;
        }
    }
    out
}

fn truncate_chars(s: String) -> String {
    if s.chars().count() <= MAX_DISPLAY_CHARS {
        return s;
    }
    let mut t: String = s.chars().take(MAX_DISPLAY_CHARS).collect();
    t.push('…');
    t
}

/// `\x0a1b…` plus the size: `\x0a1b2c3d4e5f6071… [1.2 KB]`.
pub fn bytea_summary(hex: &str) -> String {
    let body = hex.strip_prefix("\\x").unwrap_or(hex);
    let bytes = body.len() / 2;
    let shown: String = body.chars().take(16).collect();
    let more = if body.len() > 16 { "…" } else { "" };
    format!("\\x{shown}{more} [{}]", format_bytes(bytes))
}

pub fn format_bytes(n: usize) -> String {
    const KB: f64 = 1024.0;
    let f = n as f64;
    if n < 1024 {
        format!("{n} B")
    } else if f < KB * KB {
        format!("{:.1} KB", f / KB)
    } else {
        format!("{:.1} MB", f / (KB * KB))
    }
}

/// A size of a relation or index: bytes up to terabytes (`format_bytes` stops at megabytes, which
/// is enough for cell previews but not for tables).
pub fn format_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// "just now", "5 minutes ago", "2 days ago" for an age in seconds.
pub fn format_age(secs: u64) -> String {
    let (n, unit) = match secs {
        0..=59 => return "just now".to_owned(),
        60..=3599 => (secs / 60, "minute"),
        3600..=86_399 => (secs / 3600, "hour"),
        _ => (secs / 86_400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Collapse whitespace outside string literals, leaving every token (numbers!) untouched.
pub fn json_compact(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut in_str, mut esc) = (false, false);
    for c in s.chars() {
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        } else if c == ' ' && out.ends_with([',', ':']) {
            // `jsonb` prints `{"a": 1, "b": 2}`; drop that cosmetic space, keep nothing else.
        }
    }
    out
}

/// Pretty-print valid JSON without altering any token. `None` when `s` is not valid JSON.
pub fn json_pretty(s: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(s).ok()?;
    let compact = json_compact(s);
    let mut out = String::with_capacity(compact.len() * 2);
    let (mut depth, mut in_str, mut esc) = (0usize, false, false);
    let chars: Vec<char> = compact.chars().collect();
    let nl = |out: &mut String, d: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(d));
    };
    for (i, &c) in chars.iter().enumerate() {
        if in_str {
            out.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                if matches!(chars.get(i + 1), Some('}') | Some(']')) {
                    continue;
                }
                depth += 1;
                nl(&mut out, depth);
            }
            '}' | ']' => {
                if !matches!(chars.get(i.wrapping_sub(1)), Some('{') | Some('[')) {
                    depth = depth.saturating_sub(1);
                    nl(&mut out, depth);
                }
                out.push(c);
            }
            ',' => {
                out.push(c);
                nl(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c => out.push(c),
        }
    }
    Some(out)
}

/// `2026-12-03 09:41` (UTC) for a unix timestamp. Civil-from-days (Howard Hinnant), no time crate.
pub fn format_unix_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        rem / 3_600,
        (rem % 3_600) / 60
    )
}

/// Hex dump (offset, hex bytes, ASCII) of a `\x…` bytea value, 16 bytes per line.
pub fn hex_dump(hex: &str) -> String {
    let body = hex.strip_prefix("\\x").unwrap_or(hex);
    let bytes: Vec<u8> = (0..body.len() / 2)
        .filter_map(|i| u8::from_str_radix(&body[i * 2..i * 2 + 2], 16).ok())
        .collect();
    let mut out = String::new();
    for (n, chunk) in bytes.chunks(16).enumerate() {
        let hexpart: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let ascii: String = chunk
            .iter()
            .map(|b| {
                if (0x20..0x7f).contains(b) {
                    *b as char
                } else {
                    '.'
                }
            })
            .collect();
        out.push_str(&format!(
            "{:08x}  {:<47}  {ascii}\n",
            n * 16,
            hexpart.join(" ")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes_and_ages_read_naturally() {
        use super::{format_age, format_size};
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 GB");
        assert_eq!(format_age(5), "just now");
        assert_eq!(format_age(60), "1 minute ago");
        assert_eq!(format_age(7200), "2 hours ago");
        assert_eq!(format_age(86_400 * 3), "3 days ago");
    }

    use super::*;

    fn t(s: &str) -> Cell {
        Cell::text(s)
    }

    #[test]
    fn null_and_empty_string_are_distinct() {
        let n = display_value(&Cell::Null, TypeClass::Text);
        let e = display_value(&t(""), TypeClass::Text);
        assert!(n.is_null && n.text == "NULL");
        assert!(!e.is_null && e.text.is_empty());
        assert_ne!(n, e);
    }

    #[test]
    fn classification() {
        for (n, c) in [
            ("integer", TypeClass::Number),
            ("numeric(20,6)", TypeClass::Number),
            ("double precision", TypeClass::Number),
            ("boolean", TypeClass::Bool),
            ("text", TypeClass::Text),
            ("character varying(30)", TypeClass::Text),
            ("bytea", TypeClass::Bytea),
            // MySQL and MariaDB spell these differently, unsigned included.
            ("int unsigned", TypeClass::Number),
            ("tinyint(1)", TypeClass::Number),
            ("double", TypeClass::Number),
            ("datetime", TypeClass::Timestamp),
            ("varbinary", TypeClass::Bytea),
            ("longblob", TypeClass::Bytea),
            ("geometry", TypeClass::Bytea),
            ("jsonb", TypeClass::Json),
            ("timestamp with time zone", TypeClass::Timestamp),
            ("interval", TypeClass::Interval),
            ("integer[]", TypeClass::Array),
            ("tsrange", TypeClass::Other),
        ] {
            assert_eq!(classify(n), c, "{n}");
        }
    }

    #[test]
    fn duckdbs_own_type_names_are_classed() {
        for n in [
            "UTINYINT",
            "USMALLINT",
            "UINTEGER",
            "UBIGINT",
            "HUGEINT",
            "UHUGEINT",
            "BIGNUM",
        ] {
            assert_eq!(classify(n), TypeClass::Number, "{n}");
        }
        for n in ["TIMESTAMP_S", "TIMESTAMP_MS", "TIMESTAMP_NS", "TIME_NS"] {
            assert_eq!(classify(n), TypeClass::Timestamp, "{n}");
        }
    }

    #[test]
    fn numbers_right_align_and_booleans_spell_out() {
        assert!(display_value(&t("42"), TypeClass::Number).right);
        assert!(!display_value(&t("x"), TypeClass::Text).right);
        assert_eq!(display_value(&t("t"), TypeClass::Bool).text, "true");
        assert_eq!(display_value(&t("false"), TypeClass::Bool).text, "false");
    }

    #[test]
    fn newlines_become_symbols_and_long_text_is_capped() {
        assert_eq!(
            display_value(&t("a\nb\r\nc\td"), TypeClass::Text).text,
            "a⏎b⏎c d"
        );
        let long = "x".repeat(10_000);
        let d = display_value(&t(&long), TypeClass::Text);
        assert_eq!(d.text.chars().count(), MAX_DISPLAY_CHARS + 1);
        assert!(d.text.ends_with('…'));
    }

    #[test]
    fn bytea_shows_prefix_and_size() {
        assert_eq!(bytea_summary("\\xdeadbeef"), "\\xdeadbeef [4 B]");
        let big = format!("\\x{}", "ab".repeat(2048));
        assert_eq!(bytea_summary(&big), "\\xabababababababab… [2.0 KB]");
        assert_eq!(bytea_summary("\\x"), "\\x [0 B]");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn json_is_compacted_without_touching_values() {
        assert_eq!(
            json_compact("{\"a\": [1, 2.50, {\"b\": null}], \"s\": \"x  y: z\"}"),
            "{\"a\":[1,2.50,{\"b\":null}],\"s\":\"x  y: z\"}"
        );
        assert_eq!(json_compact("1e400"), "1e400");
        let d = display_value(&t("{\"a\": 1,\n \"b\": [1, 2]}"), TypeClass::Json);
        assert_eq!(d.text, "{\"a\":1,\"b\":[1,2]}");
    }

    #[test]
    fn json_pretty_prints_valid_json_only() {
        assert_eq!(
            json_pretty("{\"a\":[1,2],\"b\":{}}").unwrap(),
            "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {}\n}"
        );
        assert_eq!(json_pretty("[]").unwrap(), "[]");
        assert!(json_pretty("not json").is_none());
        assert!(json_pretty("{\"a\":").is_none());
        // Big numbers survive untouched.
        assert!(
            json_pretty("{\"n\": 12345678901234567890.123456789}")
                .unwrap()
                .contains("12345678901234567890.123456789")
        );
    }

    #[test]
    fn unix_time_formatting() {
        assert_eq!(format_unix_utc(0), "1970-01-01 00:00");
        assert_eq!(format_unix_utc(951_782_400), "2000-02-29 00:00");
        assert_eq!(format_unix_utc(1_796_290_188), "2026-12-03 09:29");
        assert_eq!(format_unix_utc(86_399), "1970-01-01 23:59");
    }

    #[test]
    fn hex_dump_layout() {
        let d = hex_dump("\\x48656c6c6f00");
        assert!(d.starts_with("00000000  48 65 6c 6c 6f 00"));
        assert!(d.trim_end().ends_with("Hello."));
    }

    #[test]
    fn timestamps_arrays_and_unknown_types_are_raw() {
        assert_eq!(
            display_value(&t("2024-02-29 12:34:56.789+00"), TypeClass::Timestamp).text,
            "2024-02-29 12:34:56.789+00"
        );
        assert_eq!(
            display_value(&t("{1,2,NULL}"), TypeClass::Array).text,
            "{1,2,NULL}"
        );
        assert_eq!(display_value(&t("[1,5)"), TypeClass::Other).text, "[1,5)");
    }

    #[test]
    fn exponent_text_is_written_out_exactly_within_a_readable_range() {
        for (raw, want) in [
            ("4.455e+08", "445500000"),
            ("1.5453025e+07", "15453025"),
            ("-6.0327664e+07", "-60327664"),
            ("1.232e+08", "123200000"),
            ("1.2491415563182161e+10", "12491415563.182161"),
            ("1e+20", "100000000000000000000"),
            ("1.5e-07", "0.00000015"),
            ("1e-05", "0.00001"),
            ("2.5E+1", "25"),
            ("1.0e+3", "1000"),
            ("0e+00", "0"),
        ] {
            assert_eq!(expand_exponent(raw).as_deref(), Some(want), "{raw}");
        }
        for raw in [
            "1e+30", "1e-11", "NaN", "Infinity", "12.5", "5", "e+5", "1.2.3e+4", "abc", "1e",
            "1e+x", "",
        ] {
            assert_eq!(expand_exponent(raw), None, "{raw}");
        }
        // Only number columns are rewritten; text that looks like one is left alone.
        assert_eq!(
            display_value(&t("4.455e+08"), TypeClass::Number).text,
            "445500000"
        );
        assert_eq!(
            display_value(&t("4.455e+08"), TypeClass::Text).text,
            "4.455e+08"
        );
        assert_eq!(display_value(&t("1e+30"), TypeClass::Number).text, "1e+30");
    }
}
