//! Typed values behind the text cells (roadmap §6.3, ADR-034).
//!
//! Cell text stays the source of truth: a [`Value`] is a view parsed on demand from the text the
//! server sent, for sorting, filtering, aggregates, formats and charts. Nothing here is ever written
//! back to a database; edits and apply keep using the cell text (ADR-003). A text a parser does not
//! recognise becomes [`Value::Other`], so an unknown type, an extension type or an unexpected
//! spelling still displays and edits as before.
//!
//! The parsers read the formats fixed by the session settings (design §6.5: `DateStyle = ISO, YMD`,
//! `IntervalStyle = postgres`, `extra_float_digits = 3`, `bytea_output = hex`), on PostgreSQL,
//! CockroachDB and SQLite. Both of PostgreSQL's spellings are accepted where a value's output text
//! and its `::text` cast differ (`t` / `true`, `10.0.0.1` / `10.0.0.1/32`).

mod array;
#[cfg(any(test, feature = "testing"))]
mod canonical;
mod category;
mod compare;
mod interval;
#[cfg(test)]
mod props;
mod scalar;

use std::borrow::Cow;

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use rust_decimal::Decimal;
use uuid::Uuid;

pub use array::{ArrayItem, ArrayView, RangeView};
#[cfg(any(test, feature = "testing"))]
pub use canonical::canonical_text;
pub use category::{Scalar, TypeCategory};
pub use compare::{compare, compare_cells};
pub use interval::Interval;
pub use scalar::{GeomView, Inet};

/// A cell's typed view, borrowing from the cell text where it can.
#[derive(Debug, Clone, PartialEq)]
pub enum Value<'a> {
    Bool(bool),
    Int(i64),
    /// A `numeric` that [`Decimal`] cannot hold exactly, or `NaN` / `±Infinity`: the exact text
    /// (ADR-034). Never rounded into another variant.
    BigInt(&'a str),
    Decimal(Decimal),
    Float(f64),
    Text(&'a str),
    Bytes(Cow<'a, [u8]>),
    Uuid(Uuid),
    Date(NaiveDate),
    Time(NaiveTime),
    TimeTz(NaiveTime, FixedOffset),
    Timestamp(NaiveDateTime),
    TimestampTz(DateTime<FixedOffset>),
    /// `infinity` of a date or timestamp type: after every other value.
    Infinity,
    /// `-infinity` of a date or timestamp type: before every other value.
    NegInfinity,
    Interval(Interval),
    /// JSON text as the server sent it; not validated here (a 5 MB document is parsed only by the
    /// views that need its structure).
    Json(&'a str),
    Inet(Inet),
    Array(ArrayView<'a>),
    Range(RangeView<'a>),
    Geometry(GeomView),
    /// Text of an unknown type, or text a parser did not recognise.
    Other(&'a str),
}

/// The typed view of `text`, a non-null cell of a column of `category`. Falls back to
/// [`Value::Other`] when the text is not in the expected format.
pub fn parse(category: TypeCategory, text: &str) -> Value<'_> {
    let parsed = match category {
        TypeCategory::Scalar(s) => scalar::parse(s, text),
        TypeCategory::Array(element) => array::parse_array(element, text).map(Value::Array),
        TypeCategory::Range(element) => array::parse_range(element, text).map(Value::Range),
    };
    parsed.unwrap_or(Value::Other(text))
}
