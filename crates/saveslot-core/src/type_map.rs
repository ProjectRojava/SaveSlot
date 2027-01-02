//! Column types across engines (ADR-049 §1): the type a column gets when its data moves from one
//! engine to another (copy between connections, a new table for an import), with a text fallback
//! for anything the target cannot hold faithfully, and the user's override when given.
//!
//! The full table is generated into `docs/type-mapping.md` and checked by a test, so the document
//! and the code cannot drift.

use crate::{Affinity, EngineKind};

/// Whether values survive the move unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fidelity {
    /// Same values, same meaning.
    Exact,
    /// The values load, but something may change: precision, formatting, a constraint the target
    /// type lacks, or the type itself (stored as text).
    Approximate,
    /// The user chose the target type.
    Chosen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetType {
    /// As written in `CREATE TABLE` on the target.
    pub name: String,
    pub fidelity: Fidelity,
}

/// The target type for a column of type `source` (as the source engine spells it, with or
/// without modifiers: `character varying(20)`, `DECIMAL(10,2)`, `_int4`, `TEXT[]`).
pub fn map_type(from: EngineKind, to: EngineKind, source: &str) -> TargetType {
    // SQLite keeps whatever was declared, so a declared type always fits SQLite itself, and
    // DuckDB's own types fit DuckDB.
    if from == to && matches!(to, EngineKind::Sqlite | EngineKind::DuckDb) {
        return TargetType {
            name: source.trim().to_owned(),
            fidelity: Fidelity::Exact,
        };
    }
    // MySQL and MariaDB spell each other's types; only MariaDB's own have no MySQL spelling.
    if is_mysql(from) && is_mysql(to) && (from == to || !mariadb_only(source)) {
        return TargetType {
            name: source.trim().to_owned(),
            fidelity: Fidelity::Exact,
        };
    }
    let canon = if is_mysql(from) {
        parse_mysql(source)
    } else {
        parse(from, source)
    };
    let (name, exact) = render(to, &canon);
    // Read and written as PostgreSQL's until DuckDB has its own table here, so never promised.
    let exact = exact && from != EngineKind::DuckDb && to != EngineKind::DuckDb;
    TargetType {
        name,
        fidelity: if exact {
            Fidelity::Exact
        } else {
            Fidelity::Approximate
        },
    }
}

fn is_mysql(e: EngineKind) -> bool {
    matches!(e, EngineKind::MySql | EngineKind::MariaDb)
}

fn mariadb_only(source: &str) -> bool {
    let s = source.trim().to_ascii_lowercase();
    matches!(s.as_str(), "uuid" | "inet4" | "inet6")
}

/// What a column of type `source` may lose on its way from `from` to `to`, for the copy preview.
/// `None`: nothing worth a warning.
pub fn lossy_reason(from: EngineKind, to: EngineKind, source: &str) -> Option<&'static str> {
    if from == to || (is_mysql(from) && is_mysql(to)) {
        return None;
    }
    if is_mysql(from) {
        return match parse_mysql(source) {
            Canon::Choice => Some(
                "SET and ENUM values become plain text; the list of allowed values is not kept",
            ),
            Canon::Year => Some("YEAR becomes a number"),
            Canon::Bit(_) => Some("BIT values become numbers"),
            Canon::Geometry => Some("spatial values become raw bytes"),
            Canon::Date | Canon::Timestamp | Canon::TimestampTz => {
                Some("a zero date (0000-00-00) is not a valid date on the target")
            }
            Canon::Time => Some("TIME values below zero or past 24 hours do not fit"),
            Canon::Numeric(_)
                if to == EngineKind::Sqlite && source.to_ascii_lowercase().contains("unsigned") =>
            {
                Some("unsigned values above 9223372036854775807 are rounded")
            }
            _ => None,
        };
    }
    if is_mysql(to) {
        return match parse(from, source) {
            Canon::TimestampTz => Some("the time zone is not kept: values are stored as UTC"),
            Canon::TimeTz => Some("the time zone offset is kept as text"),
            Canon::Interval => Some("intervals are stored as text"),
            Canon::Array(_) => Some("arrays are stored as text"),
            Canon::Numeric(None) => Some("more than 65 digits or 30 decimals do not fit"),
            Canon::Float4 | Canon::Float8 => Some("NaN and infinity are refused"),
            _ => None,
        };
    }
    None
}

/// `map_type`, unless the user chose a type for this column.
pub fn map_column(
    from: EngineKind,
    to: EngineKind,
    source: &str,
    chosen: Option<&str>,
) -> TargetType {
    match chosen.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => TargetType {
            name: c.to_owned(),
            fidelity: Fidelity::Chosen,
        },
        None => map_type(from, to, source),
    }
}

/// One spelling per type, for comparing two schemas (ADR-058): `int4` and `integer` are equal,
/// and so are unknown types that differ only in case and spacing.
pub fn canonical_type(engine: EngineKind, source: &str) -> String {
    match parse(engine, source) {
        Canon::Other => source
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase(),
        known => format!("{known:?}"),
    }
}

/// Whether every value of `from` fits `to` unchanged. Anything not listed counts as lossy.
pub fn widens(from: (EngineKind, &str), to: (EngineKind, &str)) -> bool {
    use Canon as C;
    let number = |a: &Option<String>| -> Option<(u32, u32)> {
        let a = a.as_deref()?;
        let (p, s) = a.split_once(',').unwrap_or((a, "0"));
        Some((p.parse().ok()?, s.parse().ok()?))
    };
    let length = |a: &Option<String>| a.as_deref().and_then(|a| a.parse::<u32>().ok());
    let (from, to) = (parse(from.0, from.1), parse(to.0, to.1));
    if from == to && from != C::Other {
        return true;
    }
    match (&from, &to) {
        (C::Int2, C::Int4 | C::Int8) | (C::Int4, C::Int8) | (C::Float4, C::Float8) => true,
        (C::Int2 | C::Int4 | C::Int8, C::Numeric(None)) => true,
        (C::Varchar(_) | C::Char(_) | C::Text, C::Text | C::Varchar(None)) => true,
        (C::Varchar(a), C::Varchar(b)) => {
            matches!((length(a), length(b)), (Some(a), Some(b)) if b >= a)
        }
        (C::Numeric(_), C::Numeric(None)) => true,
        (C::Numeric(a), C::Numeric(b)) => matches!(
            (number(a), number(b)),
            (Some((p, s)), Some((q, t))) if t >= s && q.saturating_sub(t) >= p.saturating_sub(s)
        ),
        _ => false,
    }
}

/// An engine-neutral type.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Canon {
    Bool,
    Int2,
    Int4,
    Int8,
    /// `(precision, scale)` text as written, e.g. `10,2`.
    Numeric(Option<String>),
    Float4,
    Float8,
    Text,
    Varchar(Option<String>),
    Char(Option<String>),
    Bytes,
    Uuid,
    Date,
    Time,
    TimeTz,
    Timestamp,
    TimestampTz,
    Interval,
    Json,
    Jsonb,
    Inet,
    Cidr,
    Array(Box<Canon>),
    /// MySQL's `YEAR`.
    Year,
    /// MySQL's `SET` and `ENUM`.
    Choice,
    /// MySQL's `BIT`, with its width; values travel as decimal numbers.
    Bit(u32),
    /// MySQL's spatial types; values travel as `\x` bytes.
    Geometry,
    /// Enums, domains, extension types, anything unknown.
    Other,
}

fn parse(from: EngineKind, source: &str) -> Canon {
    let s = source.trim().to_ascii_lowercase();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(inner) = s.strip_suffix("[]") {
        return Canon::Array(Box::new(parse(from, inner)));
    }
    if let Some(inner) = s.strip_suffix(" array") {
        return Canon::Array(Box::new(parse(from, inner)));
    }
    // PostgreSQL's internal array names (`_int4`) as result columns report them.
    if from != EngineKind::Sqlite
        && let Some(inner) = s.strip_prefix('_')
    {
        return Canon::Array(Box::new(parse(from, inner)));
    }
    let (base, args) = match s.split_once('(') {
        Some((b, rest)) => (
            b.trim().to_owned(),
            rest.trim_end_matches(')').replace(' ', "").into(),
        ),
        None => (s.clone(), None),
    };
    let args: Option<String> = args.filter(|a: &String| !a.is_empty());
    let known = match base.as_str() {
        "bool" | "boolean" => Some(Canon::Bool),
        "int2" | "smallint" => Some(Canon::Int2),
        // SQLite integers and reals are 64-bit whatever the declaration; CockroachDB's INT is
        // 64-bit; PostgreSQL's is 32-bit.
        "int4" | "integer" | "int" if from == EngineKind::Sqlite => Some(Canon::Int8),
        "real" | "float4" if from == EngineKind::Sqlite => Some(Canon::Float8),
        "int4" | "integer" => Some(Canon::Int4),
        "int" if from == EngineKind::Cockroach => Some(Canon::Int8),
        "int" => Some(Canon::Int4),
        "int8" | "bigint" | "int64" => Some(Canon::Int8),
        "numeric" | "decimal" | "dec" => Some(Canon::Numeric(args.clone())),
        "float4" | "real" => Some(Canon::Float4),
        "float"
            if args
                .as_deref()
                .and_then(|a| a.parse::<u8>().ok())
                .is_some_and(|p| p <= 24) =>
        {
            Some(Canon::Float4)
        }
        "float8" | "double precision" | "float" | "double" => Some(Canon::Float8),
        "text" | "string" | "name" | "citext" => Some(Canon::Text),
        "varchar" | "character varying" | "varchar2" => Some(Canon::Varchar(args.clone())),
        "char" | "character" | "bpchar" => Some(Canon::Char(args.clone())),
        "bytea" | "bytes" | "blob" => Some(Canon::Bytes),
        "uuid" => Some(Canon::Uuid),
        "date" => Some(Canon::Date),
        "time" | "time without time zone" => Some(Canon::Time),
        "timetz" | "time with time zone" => Some(Canon::TimeTz),
        "timestamp" | "timestamp without time zone" | "datetime" => Some(Canon::Timestamp),
        "timestamptz" | "timestamp with time zone" => Some(Canon::TimestampTz),
        "interval" => Some(Canon::Interval),
        "json" => Some(Canon::Json),
        "jsonb" => Some(Canon::Jsonb),
        "inet" => Some(Canon::Inet),
        "cidr" => Some(Canon::Cidr),
        _ => None,
    };
    // CockroachDB's `STRING(20)` is a length-limited string, like `VARCHAR(20)`.
    let known = match (base.as_str(), &known) {
        ("string", Some(Canon::Text)) if args.is_some() => Some(Canon::Varchar(args)),
        _ => known,
    };
    match known {
        Some(c) => c,
        // SQLite accepts any declared type and stores by affinity.
        None if from == EngineKind::Sqlite => match Affinity::of(&base) {
            Affinity::Integer => Canon::Int8,
            Affinity::Text => Canon::Text,
            Affinity::Real => Canon::Float8,
            Affinity::Numeric => Canon::Numeric(None),
            // A column without a type holds anything.
            Affinity::Blob if base.is_empty() => Canon::Other,
            Affinity::Blob => Canon::Bytes,
        },
        None => Canon::Other,
    }
}

/// A type as MySQL and MariaDB spell it (`int(10) unsigned`, `enum('a','b')`). Kept apart from
/// [`parse`], which schema comparison uses: there `int unsigned` and `bigint` must stay different.
fn parse_mysql(source: &str) -> Canon {
    let lower = source.trim().to_ascii_lowercase();
    let (head, tail) = match lower.split_once('(') {
        Some((h, rest)) => {
            let (args, after) = rest.rsplit_once(')').unwrap_or((rest, ""));
            (h.trim(), (Some(args.replace(' ', "")), after))
        }
        None => (lower.as_str(), (None, "")),
    };
    let (args, after) = tail;
    let mut words = head.split_whitespace().chain(after.split_whitespace());
    let base = words.next().unwrap_or("");
    let unsigned = words.any(|w| w == "unsigned" || w == "zerofill");
    let args = args.filter(|a| !a.is_empty());
    match base {
        "bool" | "boolean" => Canon::Bool,
        "tinyint" => Canon::Int2,
        "smallint" if unsigned => Canon::Int4,
        "smallint" => Canon::Int2,
        "mediumint" => Canon::Int4,
        "int" | "integer" if unsigned => Canon::Int8,
        "int" | "integer" => Canon::Int4,
        "bigint" if unsigned => Canon::Numeric(Some("20,0".into())),
        "bigint" => Canon::Int8,
        "decimal" | "numeric" | "dec" | "fixed" => {
            Canon::Numeric(Some(args.unwrap_or_else(|| "10,0".into())))
        }
        "float" => Canon::Float4,
        "double" | "real" => Canon::Float8,
        "tinytext" | "text" | "mediumtext" | "longtext" => Canon::Text,
        "varchar" => Canon::Varchar(args),
        "char" => Canon::Char(args),
        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" => Canon::Bytes,
        "date" => Canon::Date,
        "datetime" => Canon::Timestamp,
        "timestamp" => Canon::TimestampTz,
        "time" => Canon::Time,
        "year" => Canon::Year,
        "json" => Canon::Json,
        "enum" | "set" => Canon::Choice,
        "bit" => Canon::Bit(args.and_then(|a| a.parse().ok()).unwrap_or(64)),
        "geometry" | "point" | "linestring" | "polygon" | "multipoint" | "multilinestring"
        | "multipolygon" | "geometrycollection" | "geomcollection" => Canon::Geometry,
        "uuid" => Canon::Uuid,
        "inet4" | "inet6" => Canon::Inet,
        _ => Canon::Other,
    }
}

/// The MySQL and MariaDB spellings. `TEXT` and `BLOB` are the long forms: the short ones stop at
/// 64 KiB.
fn render_mysql(to: EngineKind, c: &Canon) -> (String, bool) {
    let exact = |s: &str| (s.to_owned(), true);
    let approx = |s: &str| (s.to_owned(), false);
    let length = |a: &Option<String>| a.as_deref().and_then(|a| a.parse::<u32>().ok());
    let fits = |a: &str| {
        let (p, s) = a.split_once(',').unwrap_or((a, "0"));
        matches!(
            (p.parse::<u32>(), s.parse::<u32>()),
            (Ok(p), Ok(s)) if p <= 65 && s <= 30 && s <= p
        )
    };
    match c {
        Canon::Bool => exact("tinyint(1)"),
        Canon::Int2 => exact("smallint"),
        Canon::Int4 => exact("int"),
        Canon::Int8 => exact("bigint"),
        Canon::Numeric(Some(a)) if fits(a) => (format!("decimal({a})"), true),
        Canon::Numeric(_) => approx("decimal(65,30)"),
        Canon::Float4 => exact("float"),
        Canon::Float8 => exact("double"),
        Canon::Text => exact("longtext"),
        Canon::Varchar(a) => match length(a) {
            Some(n) if n <= 16_383 => (format!("varchar({n})"), true),
            _ => approx("longtext"),
        },
        Canon::Char(a) => match length(a) {
            Some(n) if n <= 255 => (format!("char({n})"), true),
            _ => approx("longtext"),
        },
        Canon::Bytes => exact("longblob"),
        Canon::Uuid if to == EngineKind::MariaDb => exact("uuid"),
        Canon::Uuid => approx("char(36)"),
        Canon::Date => exact("date"),
        Canon::Time => exact("time(6)"),
        Canon::TimeTz => approx("varchar(32)"),
        Canon::Timestamp => exact("datetime(6)"),
        Canon::TimestampTz => approx("datetime(6)"),
        Canon::Interval => approx("varchar(64)"),
        Canon::Json => exact("json"),
        Canon::Jsonb => approx("json"),
        Canon::Inet | Canon::Cidr => approx("varchar(43)"),
        Canon::Year => exact("year"),
        Canon::Bit(n) => (format!("bit({n})"), true),
        Canon::Geometry => approx("longblob"),
        Canon::Array(_) | Canon::Choice | Canon::Other => approx("longtext"),
    }
}

/// The target spelling and whether it is exact.
fn render(to: EngineKind, c: &Canon) -> (String, bool) {
    let with = |name: &str, args: &Option<String>| match args {
        Some(a) => format!("{name}({a})"),
        None => name.to_owned(),
    };
    let exact = |s: &str| (s.to_owned(), true);
    let approx = |s: &str| (s.to_owned(), false);
    match to {
        EngineKind::Sqlite => match c {
            Canon::Int2 | Canon::Int4 | Canon::Int8 => exact("integer"),
            Canon::Float4 | Canon::Float8 => exact("real"),
            Canon::Text | Canon::Varchar(_) | Canon::Char(_) => exact("text"),
            Canon::Bytes => exact("blob"),
            // NUMERIC affinity stores integers and doubles: more than 15 digits are rounded.
            Canon::Numeric(_) => approx("numeric"),
            // Stored as the text the source printed; SQLite has no such types.
            Canon::Bool => approx("boolean"),
            Canon::Date => approx("date"),
            Canon::Timestamp => approx("datetime"),
            Canon::Year => approx("integer"),
            Canon::Bit(_) => approx("numeric"),
            Canon::Geometry => approx("blob"),
            _ => approx("text"),
        },
        // DuckDB takes PostgreSQL's names, except where they mean something else or nothing.
        EngineKind::DuckDb => match c {
            Canon::Numeric(None) => approx(crate::duckdb::NEW_NUMBER_TYPE),
            Canon::Json | Canon::Jsonb => approx("JSON"),
            Canon::Inet | Canon::Cidr => approx("varchar"),
            Canon::Array(e) => (format!("{}[]", render(to, e).0), false),
            other => render(EngineKind::Postgres, other),
        },
        EngineKind::Postgres | EngineKind::Cockroach => {
            let crdb = to == EngineKind::Cockroach;
            match c {
                Canon::Bool => exact(if crdb { "bool" } else { "boolean" }),
                Canon::Int2 => exact(if crdb { "int2" } else { "smallint" }),
                Canon::Int4 => exact(if crdb { "int4" } else { "integer" }),
                Canon::Int8 => exact(if crdb { "int8" } else { "bigint" }),
                Canon::Numeric(a) => (with(if crdb { "decimal" } else { "numeric" }, a), true),
                Canon::Float4 => exact(if crdb { "float4" } else { "real" }),
                Canon::Float8 => exact(if crdb { "float8" } else { "double precision" }),
                Canon::Text => exact(if crdb { "string" } else { "text" }),
                Canon::Varchar(a) => (with("varchar", a), true),
                Canon::Char(a) => (with("char", a), true),
                Canon::Bytes => exact(if crdb { "bytes" } else { "bytea" }),
                Canon::Uuid => exact("uuid"),
                Canon::Date => exact("date"),
                Canon::Time => exact("time"),
                Canon::TimeTz => exact("timetz"),
                Canon::Timestamp => exact("timestamp"),
                Canon::TimestampTz => exact("timestamptz"),
                Canon::Interval => exact("interval"),
                // CockroachDB's JSON is JSONB: key order, spacing and duplicate keys are not kept.
                Canon::Json if crdb => approx("jsonb"),
                Canon::Json => exact("json"),
                Canon::Jsonb => exact("jsonb"),
                Canon::Inet => exact("inet"),
                // CockroachDB has no CIDR: INET accepts the values but not the host-bits check.
                Canon::Cidr if crdb => approx("inet"),
                Canon::Cidr => exact("cidr"),
                Canon::Array(e) => {
                    let inner = match e.as_ref() {
                        // PostgreSQL arrays are multi-dimensional whatever the declaration;
                        // CockroachDB has no nested arrays.
                        Canon::Array(_) if crdb => return approx("string"),
                        Canon::Array(_) => render(to, e),
                        other => render(to, other),
                    };
                    let (name, ok) = inner;
                    if name.ends_with("[]") {
                        (name, ok)
                    } else {
                        (format!("{name}[]"), ok)
                    }
                }
                Canon::Year => approx(if crdb { "int2" } else { "smallint" }),
                Canon::Bit(1) => approx(if crdb { "int2" } else { "smallint" }),
                Canon::Bit(_) => approx(if crdb {
                    "decimal(20,0)"
                } else {
                    "numeric(20,0)"
                }),
                Canon::Geometry => approx(if crdb { "bytes" } else { "bytea" }),
                Canon::Choice | Canon::Other => approx(if crdb { "string" } else { "text" }),
            }
        }
        EngineKind::MySql | EngineKind::MariaDb => render_mysql(to, c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGINES: [(EngineKind, &str); 5] = [
        (EngineKind::Postgres, "PostgreSQL"),
        (EngineKind::Cockroach, "CockroachDB"),
        (EngineKind::Sqlite, "SQLite"),
        (EngineKind::MySql, "MySQL"),
        (EngineKind::MariaDb, "MariaDB"),
    ];

    /// Source types per engine, spelled as each engine's catalog shows them.
    const MYSQL_SOURCES: &[&str] = &[
        "tinyint(1)",
        "tinyint unsigned",
        "smallint",
        "mediumint",
        "int",
        "int unsigned",
        "bigint",
        "bigint unsigned",
        "decimal(10,2)",
        "float",
        "double",
        "varchar(20)",
        "char(3)",
        "text",
        "longtext",
        "varbinary(16)",
        "blob",
        "date",
        "time",
        "datetime(6)",
        "timestamp",
        "year",
        "bit(8)",
        "json",
        "enum('a','b')",
        "set('a','b')",
        "geometry",
    ];

    const SOURCES: [(EngineKind, &[&str]); 5] = [
        (EngineKind::MySql, MYSQL_SOURCES),
        (EngineKind::MariaDb, MYSQL_SOURCES),
        (
            EngineKind::Postgres,
            &[
                "boolean",
                "smallint",
                "integer",
                "bigint",
                "numeric",
                "numeric(10,2)",
                "real",
                "double precision",
                "text",
                "character varying(20)",
                "character(3)",
                "bytea",
                "uuid",
                "date",
                "time without time zone",
                "time with time zone",
                "timestamp without time zone",
                "timestamp with time zone",
                "interval",
                "json",
                "jsonb",
                "inet",
                "cidr",
                "integer[]",
                "text[]",
                "_int4",
                "my_enum",
                "geometry",
            ],
        ),
        (
            EngineKind::Cockroach,
            &[
                "BOOL",
                "INT2",
                "INT4",
                "INT8",
                "INT",
                "DECIMAL",
                "DECIMAL(10,2)",
                "FLOAT4",
                "FLOAT8",
                "STRING",
                "STRING(20)",
                "VARCHAR(20)",
                "CHAR(3)",
                "BYTES",
                "UUID",
                "DATE",
                "TIME",
                "TIMETZ",
                "TIMESTAMP",
                "TIMESTAMPTZ",
                "INTERVAL",
                "JSONB",
                "INET",
                "INT8[]",
                "STRING[]",
                "my_enum",
            ],
        ),
        (
            EngineKind::Sqlite,
            &[
                "INTEGER",
                "INT",
                "BIGINT",
                "REAL",
                "DOUBLE",
                "NUMERIC",
                "DECIMAL(10,2)",
                "TEXT",
                "VARCHAR(255)",
                "BLOB",
                "",
                "BOOLEAN",
                "DATE",
                "DATETIME",
                "TIMESTAMP",
                "JSON",
                "UUID",
            ],
        ),
    ];

    fn cell(t: &TargetType) -> String {
        if t.name.is_empty() {
            return "(no type)".into();
        }
        match t.fidelity {
            Fidelity::Exact => format!("`{}`", t.name),
            _ => format!("`{}` ≈", t.name),
        }
    }

    fn render_table() -> String {
        let mut out = String::new();
        for (from, types) in SOURCES {
            let from_name = ENGINES
                .iter()
                .find(|(e, _)| *e == from)
                .map(|(_, n)| *n)
                .unwrap_or("?");
            out.push_str(&format!("\n### From {from_name}\n\n| Source type |"));
            for (_, n) in ENGINES {
                out.push_str(&format!(" {n} |"));
            }
            out.push_str(&format!("\n|---|{}\n", "---|".repeat(ENGINES.len())));
            for t in types {
                let shown = if t.is_empty() {
                    "(no type)".to_owned()
                } else {
                    format!("`{t}`")
                };
                out.push_str(&format!("| {shown} |"));
                for (to, _) in ENGINES {
                    out.push_str(&format!(" {} |", cell(&map_type(from, to, t))));
                }
                out.push('\n');
            }
        }
        out
    }

    const START: &str = "<!-- generated:start -->\n";
    const END: &str = "<!-- generated:end -->";

    /// The table in `docs/type-mapping.md` is this test's snapshot. To update it after changing
    /// the mapping, run the test with `SAVESLOT_BLESS=1`.
    #[test]
    fn a_copy_into_duckdb_names_no_type_that_would_change_values() {
        use EngineKind::{DuckDb, Postgres};
        // A bare `numeric` is DECIMAL(18,3) there.
        assert_eq!(map_type(Postgres, DuckDb, "numeric").name, "DECIMAL(38,10)");
        assert_eq!(
            map_type(Postgres, DuckDb, "numeric(12,4)").name,
            "numeric(12,4)"
        );
        assert_eq!(map_type(Postgres, DuckDb, "jsonb").name, "JSON");
    }

    #[test]
    fn the_documented_mapping_table_matches_the_code() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/type-mapping.md");
        let doc = std::fs::read_to_string(path)
            .expect("docs/type-mapping.md exists")
            .replace("\r\n", "\n");
        let (head, rest) = doc.split_once(START).expect("start marker");
        let (_, tail) = rest.split_once(END).expect("end marker");
        let table = render_table();
        let want = format!("{head}{START}{table}\n{END}{tail}");
        if std::env::var_os("SAVESLOT_BLESS").is_some() {
            std::fs::write(path, &want).unwrap();
            return;
        }
        assert!(
            want == doc,
            "docs/type-mapping.md is out of date; run with SAVESLOT_BLESS=1:\n{table}"
        );
    }

    #[test]
    fn same_engine_keeps_known_types_exactly() {
        for (e, types) in SOURCES {
            for t in types.iter().filter(|t| !t.is_empty()) {
                let m = map_type(e, e, t);
                if !matches!(*t, "my_enum" | "geometry") {
                    assert_eq!(m.fidelity, Fidelity::Exact, "{e:?} {t} → {}", m.name);
                }
            }
        }
    }

    #[test]
    fn integers_keep_their_width_and_crdb_int_is_64_bit() {
        assert_eq!(
            map_type(EngineKind::Cockroach, EngineKind::Postgres, "INT").name,
            "bigint"
        );
        assert_eq!(
            map_type(EngineKind::Postgres, EngineKind::Cockroach, "integer").name,
            "int4"
        );
        assert_eq!(
            map_type(EngineKind::Postgres, EngineKind::Postgres, "_int4").name,
            "integer[]"
        );
        assert_eq!(
            map_type(EngineKind::Sqlite, EngineKind::Postgres, "INTEGER").name,
            "bigint"
        );
        assert_eq!(
            map_type(EngineKind::Sqlite, EngineKind::Cockroach, "REAL").name,
            "float8"
        );
        let t = map_type(EngineKind::Sqlite, EngineKind::Sqlite, "DATETIME");
        assert_eq!((t.name.as_str(), t.fidelity), ("DATETIME", Fidelity::Exact));
    }

    #[test]
    fn what_a_target_cannot_hold_falls_back_and_is_marked() {
        let t = map_type(EngineKind::Postgres, EngineKind::Cockroach, "cidr");
        assert_eq!(
            (t.name.as_str(), t.fidelity),
            ("inet", Fidelity::Approximate)
        );
        let t = map_type(EngineKind::Postgres, EngineKind::Sqlite, "numeric(30,10)");
        assert_eq!(t.fidelity, Fidelity::Approximate);
        let t = map_type(EngineKind::Postgres, EngineKind::Cockroach, "integer[][]");
        assert_eq!(
            (t.name.as_str(), t.fidelity),
            ("string", Fidelity::Approximate)
        );
        let t = map_type(EngineKind::Postgres, EngineKind::Postgres, "my_enum");
        assert_eq!(
            (t.name.as_str(), t.fidelity),
            ("text", Fidelity::Approximate)
        );
    }

    #[test]
    fn mysql_types_keep_their_meaning_on_other_engines() {
        use EngineKind::*;
        let m = |to, s: &str| {
            let t = map_type(MySql, to, s);
            (t.name, t.fidelity)
        };
        let exact = |n: &str| (n.to_owned(), Fidelity::Exact);
        assert_eq!(m(Postgres, "int"), exact("integer"));
        assert_eq!(m(Postgres, "int(11)"), exact("integer"));
        assert_eq!(m(Postgres, "int unsigned"), exact("bigint"));
        assert_eq!(m(Postgres, "bigint unsigned"), exact("numeric(20,0)"));
        assert_eq!(m(Postgres, "tinyint(1)"), exact("smallint"));
        assert_eq!(m(Postgres, "datetime(6)"), exact("timestamp"));
        assert_eq!(m(Postgres, "timestamp"), exact("timestamptz"));
        assert_eq!(m(Postgres, "longtext"), exact("text"));
        assert_eq!(m(Postgres, "varbinary(16)"), exact("bytea"));
        assert_eq!(m(Sqlite, "int"), exact("integer"));
        for lossy in ["year", "set('a','b')", "enum('a')", "geometry", "bit(8)"] {
            assert_eq!(m(Postgres, lossy).1, Fidelity::Approximate, "{lossy}");
        }
    }

    #[test]
    fn other_engines_types_get_mysql_spellings() {
        use EngineKind::*;
        let m = |s: &str| map_type(Postgres, MySql, s).name;
        assert_eq!(m("boolean"), "tinyint(1)");
        assert_eq!(m("integer"), "int");
        assert_eq!(m("text"), "longtext");
        assert_eq!(m("bytea"), "longblob");
        assert_eq!(m("timestamp without time zone"), "datetime(6)");
        assert_eq!(m("timestamp with time zone"), "datetime(6)");
        assert_eq!(m("uuid"), "char(36)");
        assert_eq!(m("jsonb"), "json");
        assert_eq!(m("character varying(20)"), "varchar(20)");
        assert_eq!(m("numeric"), "decimal(65,30)");
        assert_eq!(map_type(MariaDb, MySql, "uuid").name, "char(36)");
        assert_eq!(map_type(Postgres, MariaDb, "uuid").name, "uuid");
    }

    #[test]
    fn lossy_pairs_say_why() {
        use EngineKind::*;
        assert!(lossy_reason(MySql, Postgres, "set('a')").is_some());
        assert!(lossy_reason(MySql, Postgres, "datetime").is_some_and(|r| r.contains("zero date")));
        assert!(
            lossy_reason(Postgres, MySql, "timestamp with time zone")
                .is_some_and(|r| r.contains("zone"))
        );
        assert_eq!(lossy_reason(MySql, Postgres, "int"), None);
        assert_eq!(lossy_reason(MySql, MySql, "set('a')"), None);
    }

    #[test]
    fn a_chosen_type_wins_and_blank_means_none() {
        let t = map_column(
            EngineKind::Postgres,
            EngineKind::Sqlite,
            "uuid",
            Some(" blob "),
        );
        assert_eq!((t.name.as_str(), t.fidelity), ("blob", Fidelity::Chosen));
        let t = map_column(EngineKind::Postgres, EngineKind::Sqlite, "uuid", Some("  "));
        assert_eq!(t.name, "text");
    }
}
