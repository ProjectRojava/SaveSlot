//! Column metadata and the text form of one value (ADR-003, spike S23).

use mysql_async::Value;
use mysql_async::consts::{ColumnFlags, ColumnType};

/// How a column's bytes become text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnKind {
    /// `BIT(n)`: big-endian bytes on the wire, shown as an unsigned decimal.
    Bit,
    /// Binary strings and blobs: shown as `\x` followed by hex.
    Bytes,
    /// Spatial values: SRID and WKB, shown as hex (the grid reads `ST_AsText`).
    Geometry,
    Date,
    DateTime,
    Time,
    Year,
    /// Everything else arrives as text and is kept as it is.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    /// The table and column this value is read from, when it is one plain column (no expression).
    pub origin: Option<(String, String)>,
    /// The database (schema) of `origin`'s table; empty when there is no origin.
    pub schema: String,
    /// What the server calls the type, from the wire type and flags: `bigint unsigned`, `varchar`,
    /// `blob`, `text`, … MariaDB's `json` is `text` here; the catalog says otherwise (16d).
    pub type_name: String,
    pub kind: ColumnKind,
    /// Fractional digits of a temporal column.
    pub decimals: u8,
}

impl Column {
    /// A column about which nothing is known: its text is kept as it is.
    pub(crate) fn plain() -> Self {
        Self {
            name: String::new(),
            origin: None,
            schema: String::new(),
            type_name: String::new(),
            kind: ColumnKind::Other,
            decimals: 0,
        }
    }

    pub(crate) fn from_driver(c: &mysql_async::Column) -> Self {
        let table = c.org_table_str();
        let name = c.org_name_str();
        let binary_charset = c.character_set() == 63;
        let kind = match c.column_type() {
            ColumnType::MYSQL_TYPE_BIT => ColumnKind::Bit,
            ColumnType::MYSQL_TYPE_GEOMETRY => ColumnKind::Geometry,
            ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE => ColumnKind::Date,
            ColumnType::MYSQL_TYPE_DATETIME
            | ColumnType::MYSQL_TYPE_TIMESTAMP
            | ColumnType::MYSQL_TYPE_DATETIME2
            | ColumnType::MYSQL_TYPE_TIMESTAMP2 => ColumnKind::DateTime,
            ColumnType::MYSQL_TYPE_TIME | ColumnType::MYSQL_TYPE_TIME2 => ColumnKind::Time,
            ColumnType::MYSQL_TYPE_YEAR => ColumnKind::Year,
            ColumnType::MYSQL_TYPE_STRING
            | ColumnType::MYSQL_TYPE_VAR_STRING
            | ColumnType::MYSQL_TYPE_VARCHAR
            | ColumnType::MYSQL_TYPE_TINY_BLOB
            | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
            | ColumnType::MYSQL_TYPE_LONG_BLOB
            | ColumnType::MYSQL_TYPE_BLOB
                if binary_charset =>
            {
                ColumnKind::Bytes
            }
            _ => ColumnKind::Other,
        };
        let has_origin = !table.is_empty() && !name.is_empty();
        Self {
            name: c.name_str().into_owned(),
            origin: has_origin.then(|| (table.into_owned(), name.into_owned())),
            schema: if has_origin {
                c.schema_str().into_owned()
            } else {
                String::new()
            },
            type_name: type_name(c),
            kind,
            decimals: c.decimals(),
        }
    }
}

fn type_name(c: &mysql_async::Column) -> String {
    let flags = c.flags();
    let binary = c.character_set() == 63;
    let base = match c.column_type() {
        ColumnType::MYSQL_TYPE_TINY => "tinyint",
        ColumnType::MYSQL_TYPE_SHORT => "smallint",
        ColumnType::MYSQL_TYPE_INT24 => "mediumint",
        ColumnType::MYSQL_TYPE_LONG => "int",
        ColumnType::MYSQL_TYPE_LONGLONG => "bigint",
        ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL => "decimal",
        ColumnType::MYSQL_TYPE_FLOAT => "float",
        ColumnType::MYSQL_TYPE_DOUBLE => "double",
        ColumnType::MYSQL_TYPE_BIT => "bit",
        ColumnType::MYSQL_TYPE_YEAR => "year",
        ColumnType::MYSQL_TYPE_DATE | ColumnType::MYSQL_TYPE_NEWDATE => "date",
        ColumnType::MYSQL_TYPE_DATETIME | ColumnType::MYSQL_TYPE_DATETIME2 => "datetime",
        ColumnType::MYSQL_TYPE_TIMESTAMP | ColumnType::MYSQL_TYPE_TIMESTAMP2 => "timestamp",
        ColumnType::MYSQL_TYPE_TIME | ColumnType::MYSQL_TYPE_TIME2 => "time",
        ColumnType::MYSQL_TYPE_JSON => "json",
        ColumnType::MYSQL_TYPE_GEOMETRY => "geometry",
        ColumnType::MYSQL_TYPE_ENUM => "enum",
        ColumnType::MYSQL_TYPE_SET => "set",
        ColumnType::MYSQL_TYPE_NULL => "null",
        // ENUM and SET columns travel as strings with a flag.
        ColumnType::MYSQL_TYPE_STRING
        | ColumnType::MYSQL_TYPE_VAR_STRING
        | ColumnType::MYSQL_TYPE_VARCHAR
            if flags.contains(ColumnFlags::ENUM_FLAG) =>
        {
            "enum"
        }
        ColumnType::MYSQL_TYPE_STRING
        | ColumnType::MYSQL_TYPE_VAR_STRING
        | ColumnType::MYSQL_TYPE_VARCHAR
            if flags.contains(ColumnFlags::SET_FLAG) =>
        {
            "set"
        }
        ColumnType::MYSQL_TYPE_STRING if binary => "binary",
        ColumnType::MYSQL_TYPE_STRING => "char",
        ColumnType::MYSQL_TYPE_VAR_STRING | ColumnType::MYSQL_TYPE_VARCHAR if binary => "varbinary",
        ColumnType::MYSQL_TYPE_VAR_STRING | ColumnType::MYSQL_TYPE_VARCHAR => "varchar",
        ColumnType::MYSQL_TYPE_TINY_BLOB
        | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
        | ColumnType::MYSQL_TYPE_LONG_BLOB
        | ColumnType::MYSQL_TYPE_BLOB
            if binary =>
        {
            "blob"
        }
        ColumnType::MYSQL_TYPE_TINY_BLOB
        | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
        | ColumnType::MYSQL_TYPE_LONG_BLOB
        | ColumnType::MYSQL_TYPE_BLOB => "text",
        _ => "unknown",
    };
    let numeric = matches!(
        base,
        "tinyint" | "smallint" | "mediumint" | "int" | "bigint" | "decimal" | "float" | "double"
    );
    if numeric && flags.contains(ColumnFlags::UNSIGNED_FLAG) {
        format!("{base} unsigned")
    } else {
        base.to_owned()
    }
}

/// The text form of one value, or `None` for SQL NULL. Total: no value can fail or panic.
///
/// A text-protocol result delivers everything as bytes; the other variants only appear for
/// prepared statements, and are written the way the server would print them.
pub fn value_to_text(column: &Column, value: Value) -> Option<String> {
    Some(match value {
        Value::NULL => return None,
        Value::Bytes(b) => bytes_text(column.kind, b),
        Value::Int(i) if column.kind == ColumnKind::Year => format!("{i:04}"),
        Value::UInt(u) if column.kind == ColumnKind::Year => format!("{u:04}"),
        Value::Int(i) => i.to_string(),
        Value::UInt(u) => u.to_string(),
        Value::Float(f) => float_text(f),
        Value::Double(d) => float_text(d),
        Value::Date(y, m, d, h, mi, s, us) => {
            let date = format!("{y:04}-{m:02}-{d:02}");
            if column.kind == ColumnKind::Date {
                date
            } else {
                format!(
                    "{date} {h:02}:{mi:02}:{s:02}{}",
                    fraction(column.decimals, us)
                )
            }
        }
        Value::Time(negative, days, h, m, s, us) => {
            let hours = u32::from(h) + days * 24;
            let sign = if negative { "-" } else { "" };
            format!(
                "{sign}{hours:02}:{m:02}:{s:02}{}",
                fraction(column.decimals, us)
            )
        }
    })
}

fn bytes_text(kind: ColumnKind, bytes: Vec<u8>) -> String {
    match kind {
        ColumnKind::Bit if bytes.len() <= 8 => bytes
            .iter()
            .fold(0u64, |acc, b| (acc << 8) | u64::from(*b))
            .to_string(),
        ColumnKind::Bit | ColumnKind::Bytes | ColumnKind::Geometry => hex_text(&bytes),
        _ => String::from_utf8(bytes).unwrap_or_else(|e| hex_text(e.as_bytes())),
    }
}

fn hex_text(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 + bytes.len() * 2);
    out.push_str("\\x");
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Shortest text that reads back to the same number; exponent form only where plain digits would
/// run to dozens of zeros.
fn float_text<T: std::fmt::Display + std::fmt::LowerExp + Copy + Into<f64>>(v: T) -> String {
    let magnitude: f64 = v.into().abs();
    if magnitude != 0.0 && !(1e-5..1e16).contains(&magnitude) {
        format!("{v:e}")
    } else {
        format!("{v}")
    }
}

/// `.` and the first `decimals` digits of the microseconds, or nothing for a whole-second column.
fn fraction(decimals: u8, microseconds: u32) -> String {
    if decimals == 0 {
        return String::new();
    }
    let digits = format!("{microseconds:06}");
    let kept = digits.get(..usize::from(decimals.min(6))).unwrap_or("");
    format!(".{kept}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(kind: ColumnKind, decimals: u8) -> Column {
        Column {
            kind,
            decimals,
            ..Column::plain()
        }
    }
    fn text(kind: ColumnKind, decimals: u8, v: Value) -> Option<String> {
        value_to_text(&col(kind, decimals), v)
    }

    #[test]
    fn null_is_none_and_text_is_kept_exactly() {
        assert_eq!(text(ColumnKind::Other, 0, Value::NULL), None);
        for s in [
            "",
            "😀é中 \\ ' \"",
            "multi\nline",
            "12345678901234567890.123456789012345678901234567890",
        ] {
            assert_eq!(
                text(ColumnKind::Other, 0, Value::Bytes(s.into())).as_deref(),
                Some(s)
            );
        }
    }

    #[test]
    fn bit_becomes_an_unsigned_decimal() {
        let bit = |b: &[u8]| text(ColumnKind::Bit, 0, Value::Bytes(b.to_vec()));
        assert_eq!(bit(&[0x05]).as_deref(), Some("5"));
        assert_eq!(bit(&[0]).as_deref(), Some("0"));
        assert_eq!(bit(&[0, 0, 0, 0, 0, 0, 0, 5]).as_deref(), Some("5"));
        assert_eq!(bit(&[0xff; 8]).as_deref(), Some("18446744073709551615"));
        // More than 64 bits cannot happen; if it ever does the bytes are kept, not truncated.
        assert_eq!(bit(&[1; 9]).as_deref(), Some("\\x010101010101010101"));
    }

    #[test]
    fn binary_and_spatial_values_are_hex() {
        assert_eq!(
            text(ColumnKind::Bytes, 0, Value::Bytes(vec![0x61, 0x62, 0, 0])).as_deref(),
            Some("\\x61620000")
        );
        assert_eq!(
            text(ColumnKind::Bytes, 0, Value::Bytes(vec![])).as_deref(),
            Some("\\x")
        );
        assert_eq!(
            text(ColumnKind::Geometry, 0, Value::Bytes(vec![0, 0, 0, 0, 1])).as_deref(),
            Some("\\x0000000001")
        );
    }

    #[test]
    fn text_that_is_not_utf8_is_never_cut_or_replaced() {
        assert_eq!(
            text(ColumnKind::Other, 0, Value::Bytes(vec![0xff, 0xfe])).as_deref(),
            Some("\\xfffe")
        );
    }

    #[test]
    fn integers_are_exact_at_both_ends() {
        assert_eq!(
            text(ColumnKind::Other, 0, Value::Int(i64::MIN)).as_deref(),
            Some("-9223372036854775808")
        );
        assert_eq!(
            text(ColumnKind::Other, 0, Value::UInt(u64::MAX)).as_deref(),
            Some("18446744073709551615")
        );
    }

    #[test]
    fn floats_print_the_shortest_text_that_reads_back() {
        let f32s = |v: f32| text(ColumnKind::Other, 0, Value::Float(v)).unwrap();
        let f64s = |v: f64| text(ColumnKind::Other, 0, Value::Double(v)).unwrap();
        assert_eq!(f32s(0.1), "0.1");
        assert_eq!(f32s(16_777_216.0), "16777216");
        assert_eq!(f32s(f32::MAX), "3.4028235e38");
        assert_eq!(f64s(0.30000000000000004), "0.30000000000000004");
        assert_eq!(f64s(1e-300), "1e-300");
        assert_eq!(f64s(-0.0), "-0");
        for v in [1.5f32, 1.175_494_4e-38, 3.4e38] {
            assert_eq!(f32s(v).parse::<f32>().unwrap(), v);
        }
    }

    #[test]
    fn temporal_values_keep_zero_dates_fraction_digits_and_long_times() {
        let date = |y, m, d| text(ColumnKind::Date, 0, Value::Date(y, m, d, 0, 0, 0, 0));
        assert_eq!(date(2024, 2, 29).as_deref(), Some("2024-02-29"));
        assert_eq!(date(0, 0, 0).as_deref(), Some("0000-00-00"));
        let dt = |dec, us| {
            text(
                ColumnKind::DateTime,
                dec,
                Value::Date(2024, 2, 29, 23, 59, 59, us),
            )
        };
        assert_eq!(dt(6, 123456).as_deref(), Some("2024-02-29 23:59:59.123456"));
        assert_eq!(dt(3, 120000).as_deref(), Some("2024-02-29 23:59:59.120"));
        assert_eq!(dt(0, 0).as_deref(), Some("2024-02-29 23:59:59"));
        assert_eq!(
            text(ColumnKind::DateTime, 6, Value::Date(0, 0, 0, 0, 0, 0, 0)).as_deref(),
            Some("0000-00-00 00:00:00.000000")
        );
        let time = |neg, days, h, dec, us| {
            text(ColumnKind::Time, dec, Value::Time(neg, days, h, 59, 59, us))
        };
        assert_eq!(time(true, 34, 22, 0, 0).as_deref(), Some("-838:59:59"));
        assert_eq!(
            time(false, 0, 12, 3, 789000).as_deref(),
            Some("12:59:59.789")
        );
        assert_eq!(
            text(ColumnKind::Year, 0, Value::Int(2024)).as_deref(),
            Some("2024")
        );
        assert_eq!(
            text(ColumnKind::Year, 0, Value::Int(0)).as_deref(),
            Some("0000")
        );
    }
}
