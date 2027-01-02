//! Loading rows into a table (Phase 13e, ADR-049 §4–5): which load path an engine gets, the SQL
//! for each path, and the decisions an import wizard makes before anything is written (matching
//! file columns to table columns, a type for each column of a new table, value transforms).
//!
//! Values travel as text and the server casts them to the column's type, as edits do (ADR-003),
//! so a value that does not fit fails on the server with its SQLSTATE, never silently.

use chrono::{NaiveDate, NaiveDateTime};

use crate::{Affinity, Capabilities, Cell, CoreError, Dialect, EngineKind, dialect_for};

/// Most bind parameters one statement may have (the wire protocol's 16-bit count).
pub const MAX_PARAMS: usize = 65_535;
/// Most rows per multi-row `INSERT` (spike S17: larger statements stop getting faster).
pub const MAX_INSERT_ROWS: usize = 1_000;

/// How rows reach the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadPath {
    /// `COPY … FROM STDIN (FORMAT csv)`, fed CSV written by SaveSlot.
    Copy,
    /// `INSERT … VALUES (…), (…)` with up to this many rows per statement.
    MultiRowInsert { rows_per_statement: usize },
    /// One prepared single-row `INSERT`, reused for every row (an embedded engine's fastest path).
    PreparedInsert,
    /// `LOAD DATA LOCAL INFILE`, fed the text written by [`infile_rows`].
    LocalInfile,
}

/// The path for a table of `columns` columns on an engine with `caps`.
pub fn load_path(caps: Capabilities, columns: usize) -> LoadPath {
    if caps.contains(Capabilities::COPY_FROM_STDIN) {
        LoadPath::Copy
    } else if caps.contains(Capabilities::LOCAL_INFILE) {
        LoadPath::LocalInfile
    } else if caps.contains(Capabilities::ROW_ERRORS_KEEP_TRANSACTION) {
        LoadPath::PreparedInsert
    } else {
        LoadPath::MultiRowInsert {
            rows_per_statement: (MAX_PARAMS / columns.max(1)).clamp(1, MAX_INSERT_ROWS),
        }
    }
}

/// A target column: its name and its type as the table declares it (the cast for each value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadColumn {
    pub name: String,
    pub type_name: String,
}

/// The table rows are loaded into, and the columns that receive values (in the order of each
/// row's cells). Columns left out get their defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadTarget {
    /// `None`: the session's default schema.
    pub schema: Option<String>,
    pub table: String,
    pub columns: Vec<LoadColumn>,
}

impl LoadTarget {
    pub fn qualified(&self, d: &dyn Dialect) -> Result<String, CoreError> {
        let table = d.quote_ident(&self.table)?;
        Ok(match &self.schema {
            Some(s) => format!("{}.{table}", d.quote_ident(s)?),
            None => table,
        })
    }

    fn column_list(&self, d: &dyn Dialect) -> Result<String, CoreError> {
        let names: Result<Vec<_>, _> = self
            .columns
            .iter()
            .map(|c| d.quote_ident(&c.name))
            .collect();
        Ok(names?.join(", "))
    }
}

/// The expression for parameter `n` going into column `c`. On SQLite a `\x…` value bound to a
/// blob column becomes a blob, so a file SaveSlot exported (bytes shown as `\x…`) loads back as
/// the same bytes, and `true`/`false` going into a `BOOL…` column become `1`/`0`, as SQLite
/// stores booleans; its type affinity converts the rest. MySQL and MariaDB need the same for
/// their `tinyint(1)` booleans, and `\x…` bytes going into a spatial column.
fn value_expr(d: &dyn Dialect, n: usize, c: &LoadColumn) -> String {
    if d.engine() == EngineKind::Sqlite {
        // Only a declared BLOB: SQLite gives untyped columns blob affinity too, and those keep text.
        if Affinity::of(&c.type_name) == Affinity::Blob && !c.type_name.trim().is_empty() {
            return format!(
                "CASE WHEN substr(${n}, 1, 2) = '\\x' THEN unhex(substr(${n}, 3)) ELSE ${n} END"
            );
        }
        if c.type_name.to_ascii_uppercase().contains("BOOL") {
            return format!(
                "CASE lower(${n}) WHEN 'true' THEN 1 WHEN 't' THEN 1 WHEN 'false' THEN 0 \
                 WHEN 'f' THEN 0 ELSE ${n} END"
            );
        }
        return format!("${n}");
    }
    if matches!(d.engine(), EngineKind::MySql | EngineKind::MariaDb) {
        let ty = c.type_name.trim().to_ascii_lowercase();
        if matches!(ty.as_str(), "tinyint(1)" | "bool" | "boolean") {
            return format!(
                "CASE LOWER(${n}) WHEN 'true' THEN 1 WHEN 't' THEN 1 WHEN 'false' THEN 0 \
                 WHEN 'f' THEN 0 ELSE ${n} END"
            );
        }
        if is_spatial(&ty) {
            return format!(
                "CASE WHEN LEFT(${n}, 2) = 0x5c78 THEN UNHEX(SUBSTRING(${n}, 3)) ELSE ${n} END"
            );
        }
    }
    d.typed_param(n, &c.type_name)
}

fn is_spatial(ty: &str) -> bool {
    matches!(
        ty,
        "geometry"
            | "point"
            | "linestring"
            | "polygon"
            | "multipoint"
            | "multilinestring"
            | "multipolygon"
            | "geometrycollection"
            | "geomcollection"
    )
}

/// One load, as the session runs it (ADR-049 §5): everything in one transaction unless
/// `commit_every` is set; each batch under a savepoint, so a batch the server rejects is undone and
/// retried row by row to find the bad rows while the good ones load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadSpec {
    pub target: LoadTarget,
    /// Set when `setup_sql` creates the target. An engine whose DDL commits by itself
    /// (`Capabilities::IMPLICIT_COMMIT_DDL`) needs it to undo a failed load: it drops the new
    /// table, or puts the replaced one back.
    pub creates: Option<Creates>,
    /// Run first, in the same transaction: the `CREATE TABLE` of a new table (after a `DROP` when
    /// it replaces one).
    pub setup_sql: Vec<String>,
    /// Run after the last row, before the final commit: indexes of a copied table, built once
    /// rather than maintained row by row.
    pub finish_sql: Vec<String>,
    /// Empty the table first. The UI confirms this.
    pub truncate: bool,
    /// Turn user triggers off for the load (`Capabilities::DISABLE_TRIGGERS` only).
    pub disable_triggers: bool,
    /// Commit after at least this many rows; `None`: one transaction for the whole load.
    pub commit_every: Option<u64>,
}

/// What a load's setup does to its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Creates {
    /// A table that was not there.
    NewTable,
    /// A table in place of the one there is (`setup_sql` drops it first).
    Replacement,
}

/// A row the server refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowFailure {
    /// Index of the row in its batch.
    pub index: usize,
    pub error: crate::DbError,
}

/// What became of one batch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchReport {
    pub loaded: u64,
    /// Rows the server refused, in order. With `stop_at_first`, at most one, and the rows after it
    /// were not tried.
    pub failed: Vec<RowFailure>,
}

/// `INSERT INTO t (…) VALUES (…), …` for `rows` rows, parameters numbered row by row.
pub fn insert_sql(d: &dyn Dialect, t: &LoadTarget, rows: usize) -> Result<String, CoreError> {
    let width = t.columns.len();
    if width == 0 || rows == 0 || width * rows > MAX_PARAMS {
        return Err(CoreError::Invalid(format!(
            "cannot insert {rows} rows of {width} columns in one statement"
        )));
    }
    let mut sql = format!(
        "INSERT INTO {} ({}) VALUES ",
        t.qualified(d)?,
        t.column_list(d)?
    );
    for r in 0..rows {
        if r > 0 {
            sql.push_str(", ");
        }
        sql.push('(');
        for (i, c) in t.columns.iter().enumerate() {
            if i > 0 {
                sql.push_str(", ");
            }
            sql.push_str(&value_expr(d, r * width + i + 1, c));
        }
        sql.push(')');
    }
    Ok(sql)
}

/// `COPY t (…) FROM STDIN` in CSV format, matching [`copy_csv`].
pub fn copy_sql(t: &LoadTarget) -> Result<String, CoreError> {
    let d = dialect_for(EngineKind::Postgres);
    Ok(format!(
        "COPY {} ({}) FROM STDIN WITH (FORMAT csv)",
        t.qualified(d)?,
        t.column_list(d)?
    ))
}

/// Rows as `COPY` CSV: NULL is an empty unquoted field and every value is quoted, so an empty
/// string stays an empty string.
pub fn copy_csv(rows: &[Vec<Cell>], out: &mut Vec<u8>) {
    for row in rows {
        for (i, c) in row.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            if let Some(v) = c.as_str() {
                out.push(b'"');
                for b in v.bytes() {
                    if b == b'"' {
                        out.push(b'"');
                    }
                    out.push(b);
                }
                out.push(b'"');
            }
        }
        out.push(b'\n');
    }
}

/// `LOAD DATA LOCAL INFILE` for `t`, matching [`infile_rows`]. The file name is a placeholder:
/// the driver hands over the rows itself, and never reads a file the server names. The field and
/// line marks are written as bytes, so `NO_BACKSLASH_ESCAPES` cannot change what they mean.
pub fn load_data_sql(d: &dyn Dialect, t: &LoadTarget) -> Result<String, CoreError> {
    let mut fields = Vec::with_capacity(t.columns.len());
    let mut sets = Vec::new();
    for (i, c) in t.columns.iter().enumerate() {
        let name = d.quote_ident(&c.name)?;
        let var = format!("@v{}", i + 1);
        let expr = value_expr(d, 1, c);
        // Only a conversion reads through a variable; the server casts everything else itself.
        if expr == "$1" || expr.starts_with("CAST($1 AS FLOAT)") {
            fields.push(name);
        } else {
            sets.push(format!("{name} = {}", expr.replace("$1", &var)));
            fields.push(var);
        }
    }
    let mut sql = format!(
        "LOAD DATA LOCAL INFILE 'saveslot' INTO TABLE {} CHARACTER SET utf8mb4 \
         FIELDS TERMINATED BY X'09' ESCAPED BY X'5C' LINES TERMINATED BY X'0A' ({})",
        t.qualified(d)?,
        fields.join(", ")
    );
    if !sets.is_empty() {
        sql.push_str(" SET ");
        sql.push_str(&sets.join(", "));
    }
    Ok(sql)
}

/// Rows as `LOAD DATA` reads them: fields split by tabs, `\N` for NULL, and a backslash before
/// whatever would otherwise end a field or a line.
pub fn infile_rows(rows: &[Vec<Cell>], out: &mut Vec<u8>) {
    for row in rows {
        for (i, c) in row.iter().enumerate() {
            if i > 0 {
                out.push(b'\t');
            }
            let Some(v) = c.as_str() else {
                out.extend_from_slice(b"\\N");
                continue;
            };
            for b in v.bytes() {
                match b {
                    b'\\' => out.extend_from_slice(b"\\\\"),
                    b'\t' => out.extend_from_slice(b"\\t"),
                    b'\n' => out.extend_from_slice(b"\\n"),
                    b'\r' => out.extend_from_slice(b"\\r"),
                    0 => out.extend_from_slice(b"\\0"),
                    b => out.push(b),
                }
            }
        }
        out.push(b'\n');
    }
}

/// Empties the table first (inside the load's transaction).
pub fn truncate_sql(d: &dyn Dialect, t: &LoadTarget) -> Result<String, CoreError> {
    Ok(match d.engine() {
        // SQLite has no TRUNCATE; an unqualified DELETE uses its truncate optimisation.
        // MySQL's TRUNCATE commits by itself, so a failed load could not undo it.
        EngineKind::Sqlite | EngineKind::MySql | EngineKind::MariaDb => {
            format!("DELETE FROM {}", t.qualified(d)?)
        }
        _ => format!("TRUNCATE {}", t.qualified(d)?),
    })
}

/// Turns user triggers off (or back on) for the load; only where
/// `Capabilities::DISABLE_TRIGGERS`. Transactional, so a failed load turns them back on too.
pub fn triggers_sql(t: &LoadTarget, enable: bool) -> Result<String, CoreError> {
    let verb = if enable { "ENABLE" } else { "DISABLE" };
    Ok(format!(
        "ALTER TABLE {} {verb} TRIGGER USER",
        t.qualified(dialect_for(EngineKind::Postgres))?
    ))
}

/// `CREATE TABLE` for a new import target.
pub fn create_table_sql(d: &dyn Dialect, t: &LoadTarget) -> Result<String, CoreError> {
    if t.columns.is_empty() {
        return Err(CoreError::Invalid(
            "a table needs at least one column".into(),
        ));
    }
    let mut seen = std::collections::HashSet::new();
    let mut cols = Vec::with_capacity(t.columns.len());
    for c in &t.columns {
        if c.type_name.trim().is_empty() {
            return Err(CoreError::Invalid(format!(
                "column {} needs a type",
                c.name
            )));
        }
        if !seen.insert(c.name.as_str()) {
            return Err(CoreError::Invalid(format!(
                "the column name {} is used twice",
                c.name
            )));
        }
        let ty = c.type_name.trim();
        let null = crate::table_copy::null_clause(d.engine(), ty, false);
        cols.push(format!("  {} {ty}{null}", d.quote_ident(&c.name)?));
    }
    Ok(format!(
        "CREATE TABLE {} (\n{}\n)",
        t.qualified(d)?,
        cols.join(",\n")
    ))
}

/// A name reduced for matching: lower case, runs of anything but letters and digits as one `_`.
pub fn normalize_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.trim().chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_owned()
}

/// For each source column, the target column with the same normalised name, each target used once.
pub fn auto_match(source: &[String], target: &[String]) -> Vec<Option<usize>> {
    let norm: Vec<String> = target.iter().map(|t| normalize_name(t)).collect();
    let mut used = vec![false; target.len()];
    source
        .iter()
        .map(|s| {
            let n = normalize_name(s);
            let i = norm
                .iter()
                .enumerate()
                .position(|(i, t)| !used[i] && *t == n && !n.is_empty())?;
            used[i] = true;
            Some(i)
        })
        .collect()
}

/// A column name for a new table from a file's header (empty or duplicate names are made unique).
pub fn new_column_names(source: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(source.len());
    for (i, s) in source.iter().enumerate() {
        let base = {
            let n = normalize_name(s);
            if n.is_empty() {
                format!("column_{}", i + 1)
            } else {
                n
            }
        };
        let mut name = base.clone();
        let mut k = 2;
        while out.contains(&name) {
            name = format!("{base}_{k}");
            k += 1;
        }
        out.push(name);
    }
    out
}

/// What the values of a column look like, from the narrowest to the widest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Inferred {
    /// Only NULLs seen.
    Unknown,
    Bool,
    Integer,
    BigInt,
    Numeric,
    Float,
    Date,
    Timestamp,
    TimestampTz,
    Uuid,
    Json,
    Text,
}

impl Inferred {
    fn of(v: &str) -> Inferred {
        let t = v.trim();
        if t.is_empty() || t.len() != v.len() {
            return Inferred::Text;
        }
        if matches!(t, "true" | "false" | "t" | "f" | "TRUE" | "FALSE") {
            return Inferred::Bool;
        }
        if let Ok(n) = t.parse::<i64>() {
            // A leading zero (a zip code, an id with padding) is text, so it is kept.
            if t.len() > 1 && (t.starts_with('0') || t.starts_with("-0")) {
                return Inferred::Text;
            }
            return if i32::try_from(n).is_ok() {
                Inferred::Integer
            } else {
                Inferred::BigInt
            };
        }
        if is_decimal(t) {
            return if t.trim_start_matches('-').starts_with("00") {
                Inferred::Text
            } else {
                Inferred::Numeric
            };
        }
        if t.parse::<f64>().is_ok_and(f64::is_finite) && t.contains(['e', 'E']) {
            return Inferred::Float;
        }
        if NaiveDate::parse_from_str(t, "%Y-%m-%d").is_ok() {
            return Inferred::Date;
        }
        if chrono::DateTime::parse_from_rfc3339(t).is_ok()
            || chrono::DateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S%.f%#z").is_ok()
        {
            return Inferred::TimestampTz;
        }
        if NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S%.f").is_ok()
            || NaiveDateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%.f").is_ok()
        {
            return Inferred::Timestamp;
        }
        if uuid::Uuid::try_parse(t).is_ok() && t.len() == 36 {
            return Inferred::Uuid;
        }
        if (t.starts_with('{') || t.starts_with('['))
            && serde_json::from_str::<serde_json::Value>(t).is_ok()
        {
            return Inferred::Json;
        }
        Inferred::Text
    }

    /// The narrowest kind that holds both.
    fn join(self, other: Inferred) -> Inferred {
        use Inferred::*;
        match (self, other) {
            (Unknown, x) | (x, Unknown) => x,
            (a, b) if a == b => a,
            (Integer | BigInt, Integer | BigInt) => BigInt,
            (Integer | BigInt | Numeric, Integer | BigInt | Numeric) => Numeric,
            (Integer | BigInt | Numeric | Float, Integer | BigInt | Numeric | Float) => Float,
            (Timestamp | Date, Timestamp | Date) => Timestamp,
            _ => Text,
        }
    }

    /// The type a new column gets on `engine`.
    pub fn type_name(self, engine: EngineKind) -> &'static str {
        use Inferred::*;
        if engine == EngineKind::Sqlite {
            return match self {
                // SQLite stores it as an integer; the declared name is what makes the insert
                // turn `true` into 1, and the grid offer true and false.
                Bool => "BOOLEAN",
                Integer | BigInt => "INTEGER",
                Numeric => "NUMERIC",
                Float => "REAL",
                _ => "TEXT",
            };
        }
        if engine == EngineKind::DuckDb {
            // A bare `numeric` is DECIMAL(18,3) there, and there is no `jsonb`.
            match self {
                Numeric => return crate::duckdb::NEW_NUMBER_TYPE,
                Json => return "JSON",
                _ => {}
            }
        }
        match self {
            Bool => "boolean",
            Integer => "integer",
            BigInt => "bigint",
            Numeric => "numeric",
            Float => "double precision",
            Date => "date",
            Timestamp => "timestamp",
            TimestampTz => "timestamptz",
            Uuid => "uuid",
            Json => "jsonb",
            Unknown | Text => "text",
        }
    }
}

/// `-12.50`, `.5`, `3.`: digits with one point and an optional sign; no exponent.
fn is_decimal(t: &str) -> bool {
    let body = t.strip_prefix(['-', '+']).unwrap_or(t);
    let mut parts = body.splitn(2, '.');
    let (a, b) = (parts.next().unwrap_or(""), parts.next());
    b.is_some()
        && (!a.is_empty() || b.is_some_and(|b| !b.is_empty()))
        && a.bytes().all(|c| c.is_ascii_digit())
        && b.is_some_and(|b| b.bytes().all(|c| c.is_ascii_digit()))
}

/// The kind of a column from sample values (NULLs ignored).
pub fn infer<'a>(values: impl IntoIterator<Item = Option<&'a str>>) -> Inferred {
    values
        .into_iter()
        .flatten()
        .fold(Inferred::Unknown, |acc, v| {
            if acc == Inferred::Text {
                acc
            } else {
                acc.join(Inferred::of(v))
            }
        })
}

/// Words read as booleans when `Transform::bool_words` is on (compared case-insensitively).
pub const TRUE_WORDS: &[&str] = &["true", "t", "yes", "y", "on", "1"];
pub const FALSE_WORDS: &[&str] = &["false", "f", "no", "n", "off", "0"];

/// What happens to a source value before it is loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Transform {
    /// Remove white space at both ends.
    pub trim: bool,
    /// An empty value (after trimming) becomes NULL.
    pub empty_as_null: bool,
    /// A `strftime` pattern (`%d.%m.%Y`, `%m/%d/%Y %H:%M`) the values are read with; written as
    /// ISO 8601 for the server.
    pub date_pattern: Option<String>,
    /// `yes`/`no`, `on`/`off`, `y`/`n`, `1`/`0` become `true`/`false`.
    pub bool_words: bool,
}

impl Transform {
    pub fn is_identity(&self) -> bool {
        *self == Transform::default()
    }

    /// The value to load, or why it cannot be read.
    pub fn apply(&self, c: Cell) -> Result<Cell, String> {
        if self.is_identity() {
            return Ok(c);
        }
        let Some(v) = c.as_str() else {
            return Ok(c);
        };
        let v = if self.trim { v.trim() } else { v };
        if self.empty_as_null && v.is_empty() {
            return Ok(Cell::Null);
        }
        if self.bool_words {
            let l = v.to_lowercase();
            if TRUE_WORDS.contains(&l.as_str()) {
                return Ok(Cell::text("true"));
            }
            if FALSE_WORDS.contains(&l.as_str()) {
                return Ok(Cell::text("false"));
            }
            return Err(format!("{v:?} is not a yes/no value"));
        }
        if let Some(p) = &self.date_pattern {
            return parse_date(v, p).map(Cell::text);
        }
        Ok(Cell::text(v))
    }
}

/// Why `text` will not load into a column of type `type_name`, as far as can be told before the
/// server sees it; `None` when it looks right or cannot be checked here (SQLite takes any value,
/// text and unknown types are the server's call). Used to highlight the import preview; the
/// server still decides.
/// `type_oid` is the column's type OID when known (an existing table), else 0.
pub fn check_value(
    engine: EngineKind,
    type_oid: u32,
    type_name: &str,
    text: &str,
) -> Option<String> {
    use crate::value::{Scalar, TypeCategory, Value, parse};
    if engine == EngineKind::Sqlite {
        return None;
    }
    let s = if type_oid != 0 {
        let meta = crate::ColumnMeta {
            name: String::new(),
            type_oid,
            type_name: Some(type_name.to_owned()),
            origin: None,
        };
        match TypeCategory::of_column(crate::dialect_for(engine), &meta) {
            TypeCategory::Scalar(s) => s,
            _ => return None,
        }
    } else {
        scalar_of_name(type_name)?
    };
    let checked = matches!(
        s,
        Scalar::Bool
            | Scalar::Int
            | Scalar::Numeric
            | Scalar::Float32
            | Scalar::Float64
            | Scalar::Uuid
            | Scalar::Date
            | Scalar::Timestamp
            | Scalar::TimestampTz
            | Scalar::Json
    );
    if !checked {
        return None;
    }
    let bad = match parse(TypeCategory::Scalar(s), text) {
        Value::Other(_) => true,
        Value::Json(j) => serde_json::from_str::<serde_json::Value>(j).is_err(),
        _ => false,
    };
    bad.then(|| format!("{text:?} is not a valid {type_name}"))
}

/// The parser for a built-in type written by name (`integer`, `timestamp with time zone`,
/// `numeric(10,2)`); arrays and other types are left to the server.
fn scalar_of_name(name: &str) -> Option<crate::value::Scalar> {
    use crate::value::Scalar;
    let n = name.trim().to_ascii_lowercase();
    if n.ends_with(']') {
        return None;
    }
    let base = n.split('(').next().unwrap_or("").trim();
    Some(match base {
        "bool" | "boolean" => Scalar::Bool,
        "int" | "int2" | "int4" | "int8" | "smallint" | "integer" | "bigint" => Scalar::Int,
        "numeric" | "decimal" => Scalar::Numeric,
        "real" | "float4" => Scalar::Float32,
        "double precision" | "float8" | "float" => Scalar::Float64,
        "uuid" => Scalar::Uuid,
        "date" => Scalar::Date,
        "timestamp" | "timestamp without time zone" => Scalar::Timestamp,
        "timestamptz" | "timestamp with time zone" => Scalar::TimestampTz,
        "json" | "jsonb" => Scalar::Json,
        _ => return None,
    })
}

/// `v` read with pattern `p`, as ISO 8601 (a date, or a date and time).
fn parse_date(v: &str, p: &str) -> Result<String, String> {
    if let Ok(dt) = NaiveDateTime::parse_from_str(v, p) {
        return Ok(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string());
    }
    if let Ok(d) = NaiveDate::parse_from_str(v, p) {
        return Ok(d.format("%Y-%m-%d").to_string());
    }
    Err(format!("{v:?} does not match the date pattern {p}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialect_for;

    fn target(cols: &[(&str, &str)]) -> LoadTarget {
        LoadTarget {
            schema: Some("public".into()),
            table: "Orders".into(),
            columns: cols
                .iter()
                .map(|(n, t)| LoadColumn {
                    name: (*n).into(),
                    type_name: (*t).into(),
                })
                .collect(),
        }
    }

    #[test]
    fn each_engine_gets_its_load_path() {
        let pg = EngineKind::Postgres.capabilities();
        let crdb = EngineKind::Cockroach.capabilities();
        let lite = EngineKind::Sqlite.capabilities();
        assert_eq!(load_path(pg, 3), LoadPath::Copy);
        assert_eq!(load_path(lite, 3), LoadPath::PreparedInsert);
        // A refused row aborts DuckDB's transaction, so rows cannot be tried one by one.
        assert_ne!(
            load_path(EngineKind::DuckDb.capabilities(), 3),
            LoadPath::PreparedInsert
        );
        assert_eq!(
            load_path(crdb, 3),
            LoadPath::MultiRowInsert {
                rows_per_statement: 1_000
            }
        );
        assert_eq!(
            load_path(crdb, 200),
            LoadPath::MultiRowInsert {
                rows_per_statement: 327
            }
        );
        assert_eq!(
            load_path(crdb, 70_000),
            LoadPath::MultiRowInsert {
                rows_per_statement: 1
            }
        );
    }

    #[test]
    fn mysql_loads_quote_with_backticks_and_convert_what_a_bound_string_cannot_say() {
        let t = target(&[("a`b", "int"), ("ok", "tinyint(1)"), ("g", "point")]);
        for engine in [EngineKind::MySql, EngineKind::MariaDb] {
            let d = dialect_for(engine);
            assert_eq!(
                insert_sql(d, &t, 1).unwrap(),
                "INSERT INTO `public`.`Orders` (`a``b`, `ok`, `g`) VALUES ($1, \
                 CASE LOWER($2) WHEN 'true' THEN 1 WHEN 't' THEN 1 WHEN 'false' THEN 0 \
                 WHEN 'f' THEN 0 ELSE $2 END, \
                 CASE WHEN LEFT($3, 2) = 0x5c78 THEN UNHEX(SUBSTRING($3, 3)) ELSE $3 END)"
            );
            // `TRUNCATE` commits on its own, so it could not be undone with the load.
            assert_eq!(
                truncate_sql(d, &t).unwrap(),
                "DELETE FROM `public`.`Orders`"
            );
            assert!(
                create_table_sql(d, &t)
                    .unwrap()
                    .starts_with("CREATE TABLE `public`.`Orders` (\n  `a``b` int,")
            );
        }
    }

    #[test]
    fn infile_text_escapes_what_would_end_a_field_or_a_line_and_keeps_null_apart() {
        let mut out = Vec::new();
        infile_rows(
            &[
                vec![Cell::text("a\tb\nc\rd\0e\\N"), Cell::Null, Cell::text("")],
                vec![Cell::text("NULL"), Cell::text("é"), Cell::text("\\")],
            ],
            &mut out,
        );
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "a\\tb\\nc\\rd\\0e\\\\N\t\\N\t\nNULL\té\t\\\\\n"
        );
    }

    #[test]
    fn load_data_names_columns_and_converts_through_variables() {
        let t = target(&[("a`b", "int"), ("b", "varbinary(8)"), ("ok", "tinyint(1)")]);
        let sql = load_data_sql(dialect_for(EngineKind::MySql), &t).unwrap();
        assert_eq!(
            sql,
            "LOAD DATA LOCAL INFILE 'saveslot' INTO TABLE `public`.`Orders` CHARACTER SET utf8mb4 \
             FIELDS TERMINATED BY X'09' ESCAPED BY X'5C' LINES TERMINATED BY X'0A' \
             (`a``b`, @v2, @v3) SET \
             `b` = CASE WHEN LEFT(@v2, 2) = 0x5c78 THEN UNHEX(SUBSTRING(@v2, 3)) ELSE @v2 END, \
             `ok` = CASE LOWER(@v3) WHEN 'true' THEN 1 WHEN 't' THEN 1 WHEN 'false' THEN 0 \
             WHEN 'f' THEN 0 ELSE @v3 END"
        );
        let mysql = EngineKind::MySql.capabilities();
        assert!(matches!(
            load_path(mysql, 3),
            LoadPath::MultiRowInsert { .. }
        ));
        assert_eq!(
            load_path(mysql | Capabilities::LOCAL_INFILE, 3),
            LoadPath::LocalInfile
        );
    }

    #[test]
    fn insert_and_copy_sql_quote_names_and_cast_values() {
        let t = target(&[("id", "integer"), ("Note", "text")]);
        let pg = dialect_for(EngineKind::Postgres);
        assert_eq!(
            insert_sql(pg, &t, 2).unwrap(),
            "INSERT INTO \"public\".\"Orders\" (\"id\", \"Note\") VALUES ($1::text::integer, $2::text::text), ($3::text::integer, $4::text::text)"
        );
        assert_eq!(
            copy_sql(&t).unwrap(),
            "COPY \"public\".\"Orders\" (\"id\", \"Note\") FROM STDIN WITH (FORMAT csv)"
        );
        let lite = dialect_for(EngineKind::Sqlite);
        let b = target(&[("b", "BLOB")]);
        assert_eq!(
            insert_sql(lite, &b, 1).unwrap(),
            "INSERT INTO \"public\".\"Orders\" (\"b\") VALUES (CASE WHEN substr($1, 1, 2) = '\\x' THEN unhex(substr($1, 3)) ELSE $1 END)"
        );
        assert!(
            insert_sql(lite, &target(&[("ok", "BOOLEAN")]), 1)
                .unwrap()
                .contains("WHEN 'true' THEN 1")
        );
        assert!(insert_sql(pg, &t, 40_000).is_err());
        assert_eq!(
            truncate_sql(lite, &t).unwrap(),
            "DELETE FROM \"public\".\"Orders\""
        );
        assert_eq!(
            triggers_sql(&t, false).unwrap(),
            "ALTER TABLE \"public\".\"Orders\" DISABLE TRIGGER USER"
        );
    }

    #[test]
    fn copy_csv_keeps_null_and_empty_apart() {
        let mut out = Vec::new();
        copy_csv(
            &[vec![Cell::Null, Cell::text(""), Cell::text("a \"b\",\nc")]],
            &mut out,
        );
        assert_eq!(out, b",\"\",\"a \"\"b\"\",\nc\"\n");
    }

    #[test]
    fn a_new_table_gets_unique_names_and_checked_types() {
        let names = new_column_names(&["Order Date".into(), "".into(), "order-date".into()]);
        assert_eq!(names, ["order_date", "column_2", "order_date_2"]);
        let t = target(&[("id", "bigint"), ("v", "text")]);
        assert_eq!(
            create_table_sql(dialect_for(EngineKind::Postgres), &t).unwrap(),
            "CREATE TABLE \"public\".\"Orders\" (\n  \"id\" bigint,\n  \"v\" text\n)"
        );
        assert!(
            create_table_sql(
                dialect_for(EngineKind::Postgres),
                &target(&[("a", "int"), ("a", "int")])
            )
            .is_err()
        );
        assert!(
            create_table_sql(dialect_for(EngineKind::Postgres), &target(&[("a", " ")])).is_err()
        );
    }

    #[test]
    fn columns_match_by_normalised_name_once() {
        let src = vec![
            "Order ID".into(),
            "NAME".into(),
            "name".into(),
            "extra".into(),
        ];
        let dst = vec!["order_id".into(), "name".into(), "created".into()];
        assert_eq!(auto_match(&src, &dst), [Some(0), Some(1), None, None]);
    }

    #[test]
    fn types_are_inferred_from_samples() {
        let i = |v: &[Option<&str>]| infer(v.iter().copied());
        assert_eq!(i(&[Some("1"), None, Some("-20")]), Inferred::Integer);
        assert_eq!(i(&[Some("1"), Some("3000000000")]), Inferred::BigInt);
        assert_eq!(i(&[Some("1"), Some("2.50")]), Inferred::Numeric);
        assert_eq!(i(&[Some("1.5"), Some("1e10")]), Inferred::Float);
        assert_eq!(i(&[Some("007")]), Inferred::Text, "leading zeros are kept");
        assert_eq!(i(&[Some("true"), Some("f")]), Inferred::Bool);
        assert_eq!(
            i(&[Some("2026-01-31"), Some("2026-02-01 10:00:00")]),
            Inferred::Timestamp
        );
        assert_eq!(i(&[Some("2026-01-31T10:00:00Z")]), Inferred::TimestampTz);
        assert_eq!(i(&[Some("2026-01-31 10:00:00+02")]), Inferred::TimestampTz);
        assert_eq!(
            i(&[Some("6f1c1d0e-0a3b-4c2d-9e8f-1a2b3c4d5e6f")]),
            Inferred::Uuid
        );
        assert_eq!(i(&[Some("{\"a\": 1}")]), Inferred::Json);
        assert_eq!(i(&[Some("1"), Some("x")]), Inferred::Text);
        assert_eq!(i(&[Some(" 1")]), Inferred::Text, "padded values stay text");
        assert_eq!(i(&[None]), Inferred::Unknown);
        assert_eq!(Inferred::Unknown.type_name(EngineKind::Postgres), "text");
        // Declared BOOLEAN, so the insert stores 1 and 0 rather than the text of the file.
        assert_eq!(Inferred::Bool.type_name(EngineKind::Sqlite), "BOOLEAN");
        // DuckDB reads a bare `numeric` as three decimals, and has no `jsonb`.
        let duck = |i: Inferred| i.type_name(EngineKind::DuckDb);
        assert_eq!(duck(Inferred::Numeric), "DECIMAL(38,10)");
        assert_eq!(duck(Inferred::Json), "JSON");
    }

    #[test]
    fn values_are_checked_against_the_target_type() {
        let pg = EngineKind::Postgres;
        assert_eq!(check_value(pg, 0, "integer", "12"), None);
        assert!(check_value(pg, 0, "integer", "12x").is_some());
        assert!(check_value(pg, 23, "int4", "12x").is_some(), "by OID");
        assert!(check_value(pg, 0, "date", "31.01.2026").is_some());
        assert_eq!(check_value(pg, 0, "date", "2026-01-31"), None);
        assert!(check_value(pg, 0, "jsonb", "{bad").is_some());
        assert_eq!(check_value(pg, 0, "numeric(10,2)", "1.5"), None);
        assert_eq!(check_value(pg, 0, "text", "anything"), None);
        assert_eq!(check_value(pg, 0, "integer[]", "x"), None);
        assert_eq!(check_value(EngineKind::Sqlite, 0, "INTEGER", "x"), None);
    }

    #[test]
    fn transforms_trim_null_dates_and_words() {
        let t = Transform {
            trim: true,
            empty_as_null: true,
            ..Default::default()
        };
        assert_eq!(t.apply(Cell::text("  a ")).unwrap(), Cell::text("a"));
        assert_eq!(t.apply(Cell::text("   ")).unwrap(), Cell::Null);
        let d = Transform {
            date_pattern: Some("%d.%m.%Y".into()),
            ..Default::default()
        };
        assert_eq!(
            d.apply(Cell::text("31.01.2026")).unwrap(),
            Cell::text("2026-01-31")
        );
        assert!(d.apply(Cell::text("2026-01-31")).is_err());
        let dt = Transform {
            date_pattern: Some("%m/%d/%Y %H:%M".into()),
            ..Default::default()
        };
        assert_eq!(
            dt.apply(Cell::text("01/31/2026 09:05")).unwrap(),
            Cell::text("2026-01-31 09:05:00")
        );
        let b = Transform {
            bool_words: true,
            ..Default::default()
        };
        assert_eq!(b.apply(Cell::text("Yes")).unwrap(), Cell::text("true"));
        assert_eq!(b.apply(Cell::text("off")).unwrap(), Cell::text("false"));
        assert!(b.apply(Cell::text("maybe")).is_err());
        assert_eq!(b.apply(Cell::Null).unwrap(), Cell::Null);
    }
}
