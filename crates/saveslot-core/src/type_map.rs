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
    // SQLite keeps whatever was declared, so a declared type always fits SQLite itself.
    if from == EngineKind::Sqlite && to == EngineKind::Sqlite {
        return TargetType {
            name: source.trim().to_owned(),
            fidelity: Fidelity::Exact,
        };
    }
    let (name, exact) = render(to, &parse(from, source));
    TargetType {
        name,
        fidelity: if exact {
            Fidelity::Exact
        } else {
            Fidelity::Approximate
        },
    }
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
            _ => approx("text"),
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
                Canon::Other => approx(if crdb { "string" } else { "text" }),
            }
        }
        // No driver yet: keep the source name, which may well not exist there.
        EngineKind::MySql | EngineKind::MariaDb => approx("text"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGINES: [(EngineKind, &str); 3] = [
        (EngineKind::Postgres, "PostgreSQL"),
        (EngineKind::Cockroach, "CockroachDB"),
        (EngineKind::Sqlite, "SQLite"),
    ];

    /// Source types per engine, spelled as each engine's catalog shows them.
    const SOURCES: [(EngineKind, &[&str]); 3] = [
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
            out.push_str("\n|---|---|---|---|\n");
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
