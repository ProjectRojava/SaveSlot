//! Writing values here as DuckDB writes them, for the statements it cannot be asked to do it for
//! (ADR-109 §6). The tests compare both.

use std::error::Error;
use std::fmt::Debug;

use duckdb::Connection;
use duckdb::arrow::array::{Array, ArrowPrimitiveType, AsArray};
use duckdb::arrow::datatypes::{
    DataType, Date32Type, Float32Type, Float64Type, Time64MicrosecondType, Time64NanosecondType,
    TimeUnit, TimestampMicrosecondType, TimestampMillisecondType, TimestampNanosecondType,
    TimestampSecondType,
};
use duckdb::arrow::util::display::{ArrayFormatter, FormatOptions};
use duckdb::core::LogicalTypeId;
use saveslot_core::Cell;

const SECONDS_IN_A_DAY: i64 = 86_400;

type Read = Result<Vec<Cell>, Box<dyn Error>>;

/// Whether [`cells`] writes a column of this type as DuckDB would.
pub(crate) fn can_write(id: LogicalTypeId) -> bool {
    use LogicalTypeId as T;
    matches!(
        id,
        T::Boolean
            | T::Tinyint
            | T::Smallint
            | T::Integer
            | T::Bigint
            | T::UTinyint
            | T::USmallint
            | T::UInteger
            | T::UBigint
            | T::Hugeint
            | T::Float
            | T::Double
            | T::Decimal
            | T::Varchar
            | T::Blob
            | T::Date
            | T::Time
            | T::TimeNs
            | T::Timestamp
            | T::TimestampS
            | T::TimestampMs
            | T::TimestampNs
            | T::TimestampTZ
            | T::Enum
            | T::Uuid
            | T::SqlNull
    )
}

/// DuckDB's name for one of those types, without a `DECIMAL`'s width or an `ENUM`'s labels.
pub(crate) fn type_name(id: LogicalTypeId) -> String {
    use LogicalTypeId as T;
    match id {
        T::TimeNs => "TIME_NS".into(),
        T::TimestampS => "TIMESTAMP_S".into(),
        T::TimestampMs => "TIMESTAMP_MS".into(),
        T::TimestampNs => "TIMESTAMP_NS".into(),
        T::TimestampTZ => "TIMESTAMP WITH TIME ZONE".into(),
        T::SqlNull => "NULL".into(),
        other => format!("{other:?}").to_ascii_uppercase(),
    }
}

/// One column as text. A column that was asked for as `VARCHAR` is text already. `conn` is asked
/// for the floats, so it must not be streaming a result.
pub(crate) fn cells(conn: &Connection, array: &dyn Array) -> Read {
    Ok(match array.data_type() {
        DataType::Null => vec![Cell::Null; array.len()],
        DataType::Utf8 => {
            let texts = array.as_string::<i32>().iter();
            texts.map(|t| t.map_or(Cell::Null, Cell::text)).collect()
        }
        DataType::Binary => {
            let blobs = array.as_binary::<i32>().iter();
            blobs
                .map(|blob| {
                    blob.map_or(Cell::Null, |blob| {
                        let hex: String = blob.iter().map(|byte| format!("{byte:02x}")).collect();
                        Cell::text(format!("\\x{hex}"))
                    })
                })
                .collect()
        }
        DataType::Float32 => floats::<Float32Type>(conn, array, "FLOAT")?,
        DataType::Float64 => floats::<Float64Type>(conn, array, "DOUBLE")?,
        DataType::Date32 => each::<Date32Type>(array, |days| match days {
            i32::MAX => "infinity".into(),
            days if days == -i32::MAX => "-infinity".into(),
            days => {
                let (date, era) = date(days.into());
                format!("{date}{era}")
            }
        }),
        DataType::Time64(TimeUnit::Microsecond) => {
            each::<Time64MicrosecondType>(array, |t| clock(t, 6))
        }
        DataType::Time64(TimeUnit::Nanosecond) => {
            each::<Time64NanosecondType>(array, |t| clock(t, 9))
        }
        DataType::Timestamp(unit, zone) => {
            // The session is in UTC.
            let zone = if zone.is_some() { "+00" } else { "" };
            match unit {
                TimeUnit::Second => each::<TimestampSecondType>(array, |t| timestamp(t, 0, zone)),
                TimeUnit::Millisecond => {
                    each::<TimestampMillisecondType>(array, |t| timestamp(t, 3, zone))
                }
                TimeUnit::Microsecond => {
                    each::<TimestampMicrosecondType>(array, |t| timestamp(t, 6, zone))
                }
                TimeUnit::Nanosecond => {
                    each::<TimestampNanosecondType>(array, |t| timestamp(t, 9, zone))
                }
            }
        }
        // Booleans, integers, decimals and enums, which Arrow writes as DuckDB does.
        _ => {
            let options = FormatOptions::new();
            let formatter = ArrayFormatter::try_new(array, &options)?;
            (0..array.len())
                .map(|at| {
                    Ok(if array.is_null(at) {
                        Cell::Null
                    } else {
                        Cell::text(formatter.value(at).try_to_string()?)
                    })
                })
                .collect::<Result<_, Box<dyn Error>>>()?
        }
    })
}

fn each<T: ArrowPrimitiveType>(
    array: &dyn Array,
    write: impl Fn(T::Native) -> String,
) -> Vec<Cell> {
    let values = array.as_primitive::<T>().iter();
    values
        .map(|value| value.map_or(Cell::Null, |value| Cell::text(write(value))))
        .collect()
}

/// Floats as DuckDB writes them, asked of DuckDB: its rounding and its digits are its own. Rust's
/// shortest form of a value reads back as that value.
fn floats<T>(conn: &Connection, array: &dyn Array, type_name: &str) -> Read
where
    T: ArrowPrimitiveType,
    T::Native: Debug,
{
    let values: Vec<String> = array
        .as_primitive::<T>()
        .iter()
        .map(|value| value.map_or("NULL".into(), |value| format!("'{value:?}'")))
        .collect();
    let sql = format!(
        "SELECT unnest([{}]::{type_name}[])::VARCHAR",
        values.join(",")
    );
    let texts = conn
        .prepare(&sql)?
        .query_map([], |row| row.get::<_, Option<String>>(0))?
        .map(|text| Ok(text?.map_or(Cell::Null, Cell::text)))
        .collect::<duckdb::Result<_>>()?;
    Ok(texts)
}

/// The date `days` after 1970-01-01, and the ` (BC)` that goes after it.
fn date(days: i64) -> (String, &'static str) {
    // Howard Hinnant's `civil_from_days`, which counts from 1 March of the year 0.
    let from_march = days + 719_468;
    let era = from_march.div_euclid(146_097);
    let day_of_era = from_march.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = (month_from_march + 2) % 12 + 1;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let (year, after) = if year > 0 {
        (year, "")
    } else {
        (1 - year, " (BC)")
    };
    (format!("{year:04}-{month:02}-{day:02}"), after)
}

/// The time of day `ticks` after midnight, each a second's `10^-decimals`. A fraction is written
/// without trailing zeros.
fn clock(ticks: i64, decimals: u32) -> String {
    let second = 10_i64.pow(decimals);
    let seconds = ticks / second;
    let mut text = format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    );
    let fraction = ticks % second;
    if fraction != 0 {
        let digits = format!("{fraction:0width$}", width = decimals as usize);
        text.push('.');
        text.push_str(digits.trim_end_matches('0'));
    }
    text
}

fn timestamp(ticks: i64, decimals: u32, zone: &str) -> String {
    if ticks == i64::MAX {
        return "infinity".into();
    }
    if ticks == -i64::MAX {
        return "-infinity".into();
    }
    let day = SECONDS_IN_A_DAY * 10_i64.pow(decimals);
    let (date, era) = date(ticks.div_euclid(day));
    format!(
        "{date}{era} {}{zone}",
        clock(ticks.rem_euclid(day), decimals)
    )
}
