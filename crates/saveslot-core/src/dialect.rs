//! SQL shape per engine (ADR-017): quoting, how values travel as text, placeholders, literals.
//! Statement builders (`page`, `edit`) take a `&dyn Dialect`; catalog queries stay in the drivers.
//!
//! Every engine binds values as text with `$n` placeholders. PostgreSQL and CockroachDB cast in
//! SQL (`$n::text::<type>`), as DuckDB does (`$n::VARCHAR::<type>`); SQLite binds the text and lets the column's affinity convert it (a
//! `CAST` would silently turn invalid input such as `abc` into `0`).

use crate::engine::EngineKind;
use crate::error::CoreError;
use crate::page::Dir;

pub trait Dialect: Send + Sync + std::fmt::Debug {
    fn engine(&self) -> EngineKind;

    /// `"name"`, doubling embedded quotes. All supported engines accept the SQL-standard form.
    fn quote_ident(&self, name: &str) -> Result<String, CoreError> {
        crate::sql::quote_ident(name)
    }

    /// Schemas the engine keeps for itself: hidden from the explorer unless asked for.
    fn is_system_schema(&self, name: &str) -> bool {
        crate::is_system_schema(name)
    }

    /// How the engine folds an unquoted identifier, for name lookups.
    fn fold_case(&self, name: &str) -> String {
        name.to_lowercase()
    }

    /// The text to write when `value` is put into a column of `type_name`: `value` itself, unless
    /// the engine would not read it as what was typed.
    fn stored_text(&self, _type_name: &str, value: String) -> String {
        value
    }

    /// A query that fails, with the engine's reason, when `$1` is not a value of `type_name`: asked
    /// before such a value becomes a pending change. `None` for types whose editor or server check
    /// is enough.
    fn cast_check_sql(&self, _type_name: &str) -> Option<String> {
        None
    }

    /// `expr` as text, the same text the driver returns for the value (used by the page query and
    /// by optimistic checks, which compare text).
    fn text_expr(&self, expr: &str) -> String;

    /// Parameter `n` (1-based, bound as text) used as a value of `type_name`.
    fn typed_param(&self, n: usize, type_name: &str) -> String;

    /// Parameter `n` used as text (for comparing with [`text_expr`](Self::text_expr)).
    fn text_param(&self, n: usize) -> String;

    /// A string literal (for the copyable script; never executed by SaveSlot).
    fn literal(&self, value: &str) -> String;

    /// The schema unqualified names resolve to on a fresh session (opened first in the sidebar).
    fn default_schema(&self) -> &'static str {
        "public"
    }

    /// The statement that makes `schema` the first place unqualified names are looked up. `None`
    /// when the engine has none, or `schema` cannot be a name.
    fn choose_schema_sql(&self, schema: &str) -> Option<String> {
        let quoted = self.quote_ident(schema).ok()?;
        Some(format!("SET search_path TO {quoted}"))
    }

    /// The statement that changes a server setting, for the console (never run by SaveSlot).
    /// `name` is the server's own setting name.
    fn set_setting_sql(&self, name: &str, value: &str) -> String {
        format!("ALTER SYSTEM SET {name} = {}", self.literal(value))
    }

    /// Type names offered for new columns and completion.
    fn type_catalog(&self) -> &'static [&'static str];

    /// Statement that makes a session read-only, when the engine enforces it with SQL. `None` means
    /// the driver enforces it another way (SQLite opens the file read-only).
    fn read_only_session_sql(&self) -> Option<&'static str>;

    /// `EXPLAIN` for `stmt` (`analyze` runs it). `None` when the engine has no such form.
    fn explain_sql(&self, stmt: &str, analyze: bool) -> Option<String>;

    /// Where `ORDER BY x ASC` puts NULLs without a `NULLS FIRST/LAST` clause (ADR-035): PostgreSQL
    /// last, CockroachDB and SQLite first. `DESC` puts them at the other end.
    fn nulls_first_when_ascending(&self) -> bool;

    /// What follows a sort column of a page to put NULLs where
    /// [`nulls_first_when_ascending`](Self::nulls_first_when_ascending) says. Empty where that is
    /// the engine's default for both directions: the clause would stop an index from serving the
    /// sort there.
    fn order_nulls(&self, _dir: Dir) -> &'static str {
        ""
    }

    /// Why a column of this type cannot be written: its text does not give the same value back.
    fn read_only_type(&self, _type_name: &str) -> Option<&'static str> {
        None
    }

    /// `a` equals `b`, a NULL being equal to a NULL (the optimistic checks of edits).
    fn not_distinct(&self, a: &str, b: &str) -> String {
        format!("{a} IS NOT DISTINCT FROM {b}")
    }

    /// A column (already quoted) as the text a page shows. The default is [`text_expr`]
    /// (Self::text_expr); a dialect whose driver cannot print a type the way the server compares it
    /// returns the server's own text.
    fn select_expr(&self, quoted_column: &str, _type_name: &str) -> String {
        self.text_expr(quoted_column)
    }

    /// A column as the text an optimistic check compares with what the grid read. PostgreSQL's
    /// text compares exactly; MySQL's collation does not (`'a'` equals `'A'` and `'a '`), so its
    /// form compares bytes.
    fn exact_text_expr(&self, quoted_column: &str, _type_name: &str) -> String {
        self.text_expr(quoted_column)
    }

    /// Parameter `n` as the text it is compared with by [`exact_text_expr`](Self::exact_text_expr).
    fn exact_text_param(&self, n: usize) -> String {
        self.text_param(n)
    }

    /// Whether `(a, b) > (x, y)` is one index range scan. MySQL and MariaDB read the index from its
    /// start and filter instead, so a deep page needs the expanded comparison there.
    fn row_comparison_seeks(&self) -> bool {
        true
    }

    /// The quoted alias every planner gives the table it reads (`"_t"`).
    fn row_alias(&self) -> String {
        self.quote_ident("_t").unwrap_or_else(|_| "\"_t\"".into())
    }

    /// The `ESCAPE` clause after a `LIKE` whose pattern escapes with a backslash (empty where
    /// the backslash is already the default).
    fn like_escape(&self) -> &'static str {
        " ESCAPE '\\'"
    }

    /// Whether `UPDATE` and `DELETE` can end in `RETURNING 1`, which is how the planner proves a
    /// row matched. Where not (MySQL), the driver counts the rows the server matched.
    fn counts_rows_by_returning(&self) -> bool {
        true
    }

    /// Whether `INSERT` can end in `RETURNING <columns>`. Where not, the plan carries a re-select.
    fn insert_returning(&self) -> bool {
        self.engine()
            .capabilities()
            .contains(crate::Capabilities::RETURNING)
    }

    /// An `INSERT` of one row with every column at its default.
    fn insert_default_values(&self, table: &str) -> String {
        format!("INSERT INTO {table} DEFAULT VALUES")
    }

    /// Whether `UPDATE … SET col = DEFAULT` is valid.
    fn update_default(&self) -> bool {
        self.engine()
            .capabilities()
            .contains(crate::Capabilities::UPDATE_DEFAULT)
    }
}

#[derive(Debug)]
pub struct PostgresDialect;
#[derive(Debug)]
pub struct CockroachDialect;
#[derive(Debug)]
pub struct SqliteDialect;

/// The dialect of an engine. A MySQL-family dialect here assumes the default SQL mode; a caller
/// holding a session's `ServerInfo` asks [`crate::mysql::dialect_for_server`] so literals follow
/// `NO_BACKSLASH_ESCAPES`.
pub fn dialect_for(engine: EngineKind) -> &'static dyn Dialect {
    match engine {
        EngineKind::Cockroach => &CockroachDialect,
        EngineKind::Sqlite => &SqliteDialect,
        EngineKind::Postgres => &PostgresDialect,
        EngineKind::MySql | EngineKind::MariaDb => crate::mysql::dialect_for_server(engine, ""),
        EngineKind::DuckDb => &crate::duckdb::DuckDbDialect,
    }
}

const PG_TYPES: &[&str] = &[
    "bigint",
    "boolean",
    "bytea",
    "date",
    "double precision",
    "integer",
    "interval",
    "jsonb",
    "numeric",
    "real",
    "smallint",
    "text",
    "time",
    "timestamp",
    "timestamp with time zone",
    "uuid",
    "varchar",
];

fn pg_literal(value: &str) -> String {
    crate::edit::quote_literal(value)
}

impl Dialect for PostgresDialect {
    fn engine(&self) -> EngineKind {
        EngineKind::Postgres
    }
    fn text_expr(&self, expr: &str) -> String {
        format!("{expr}::text")
    }
    fn typed_param(&self, n: usize, type_name: &str) -> String {
        format!("${n}::text::{type_name}")
    }
    fn text_param(&self, n: usize) -> String {
        format!("${n}::text")
    }
    fn literal(&self, value: &str) -> String {
        pg_literal(value)
    }
    fn type_catalog(&self) -> &'static [&'static str] {
        PG_TYPES
    }
    fn read_only_session_sql(&self) -> Option<&'static str> {
        Some("SET default_transaction_read_only = on")
    }
    fn nulls_first_when_ascending(&self) -> bool {
        false
    }
    fn explain_sql(&self, stmt: &str, analyze: bool) -> Option<String> {
        Some(if analyze {
            format!("EXPLAIN (ANALYZE, BUFFERS) {stmt}")
        } else {
            format!("EXPLAIN {stmt}")
        })
    }
}

impl Dialect for CockroachDialect {
    fn set_setting_sql(&self, name: &str, value: &str) -> String {
        format!("SET CLUSTER SETTING {name} = {}", self.literal(value))
    }
    fn engine(&self) -> EngineKind {
        EngineKind::Cockroach
    }
    fn text_expr(&self, expr: &str) -> String {
        PostgresDialect.text_expr(expr)
    }
    fn typed_param(&self, n: usize, type_name: &str) -> String {
        PostgresDialect.typed_param(n, type_name)
    }
    fn text_param(&self, n: usize) -> String {
        PostgresDialect.text_param(n)
    }
    fn literal(&self, value: &str) -> String {
        pg_literal(value)
    }
    fn type_catalog(&self) -> &'static [&'static str] {
        PG_TYPES
    }
    fn read_only_session_sql(&self) -> Option<&'static str> {
        PostgresDialect.read_only_session_sql()
    }
    fn nulls_first_when_ascending(&self) -> bool {
        true
    }
    fn explain_sql(&self, stmt: &str, analyze: bool) -> Option<String> {
        Some(if analyze {
            format!("EXPLAIN ANALYZE {stmt}")
        } else {
            format!("EXPLAIN {stmt}")
        })
    }
}

/// SQLite column affinity from a declared type (the rules of the SQLite manual, §3.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Affinity {
    Integer,
    Text,
    Blob,
    Real,
    Numeric,
}

impl Affinity {
    pub fn of(declared: &str) -> Self {
        let t = declared.to_ascii_uppercase();
        if t.contains("INT") {
            Affinity::Integer
        } else if t.contains("CHAR") || t.contains("CLOB") || t.contains("TEXT") {
            Affinity::Text
        } else if t.contains("BLOB") || t.trim().is_empty() {
            Affinity::Blob
        } else if t.contains("REAL") || t.contains("FLOA") || t.contains("DOUB") {
            Affinity::Real
        } else {
            Affinity::Numeric
        }
    }

    /// The storage class a value of this affinity normally has (`typeof()` spelling).
    pub fn storage_class(self) -> &'static str {
        match self {
            Affinity::Integer => "integer",
            Affinity::Text => "text",
            Affinity::Blob => "blob",
            Affinity::Real => "real",
            Affinity::Numeric => "numeric",
        }
    }
}

impl Dialect for SqliteDialect {
    fn choose_schema_sql(&self, _: &str) -> Option<String> {
        None
    }
    fn engine(&self) -> EngineKind {
        EngineKind::Sqlite
    }
    /// Blobs become `\x` + lower-case hex (as PostgreSQL shows `bytea`), everything else SQLite's
    /// own text conversion. The driver formats values the same way.
    fn text_expr(&self, expr: &str) -> String {
        format!(
            "CASE WHEN typeof({expr}) = 'blob' THEN '\\x' || lower(hex({expr})) ELSE CAST({expr} AS TEXT) END"
        )
    }
    /// SQLite has no boolean type: a `BOOLEAN` column holds 1 and 0, and the text `true` or `t`
    /// stored in it counts as false.
    fn stored_text(&self, type_name: &str, value: String) -> String {
        if crate::classify(type_name) == crate::TypeClass::Bool {
            let is = |words: [&str; 2]| words.iter().any(|w| value.eq_ignore_ascii_case(w));
            if is(["true", "t"]) {
                return "1".to_owned();
            }
            if is(["false", "f"]) {
                return "0".to_owned();
            }
        }
        value
    }
    fn typed_param(&self, n: usize, _type_name: &str) -> String {
        format!("${n}")
    }
    fn text_param(&self, n: usize) -> String {
        format!("${n}")
    }
    /// Backslashes are not special in SQLite strings.
    fn literal(&self, value: &str) -> String {
        format!("'{}'", value.replace('\'', "''"))
    }
    fn default_schema(&self) -> &'static str {
        "main"
    }
    fn type_catalog(&self) -> &'static [&'static str] {
        &["INTEGER", "REAL", "TEXT", "BLOB", "NUMERIC"]
    }
    fn read_only_session_sql(&self) -> Option<&'static str> {
        None
    }
    fn nulls_first_when_ascending(&self) -> bool {
        true
    }
    fn explain_sql(&self, stmt: &str, analyze: bool) -> Option<String> {
        (!analyze).then(|| format!("EXPLAIN QUERY PLAN {stmt}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affinity_follows_the_sqlite_rules() {
        assert_eq!(Affinity::of("INTEGER"), Affinity::Integer);
        assert_eq!(Affinity::of("bigint"), Affinity::Integer);
        // "CHARINT" contains INT: rule 1 wins, as in SQLite.
        assert_eq!(Affinity::of("CHARINT"), Affinity::Integer);
        assert_eq!(Affinity::of("VARCHAR(20)"), Affinity::Text);
        assert_eq!(Affinity::of(""), Affinity::Blob);
        assert_eq!(Affinity::of("DOUBLE PRECISION"), Affinity::Real);
        assert_eq!(Affinity::of("DECIMAL(10,2)"), Affinity::Numeric);
        assert_eq!(Affinity::of("DATETIME"), Affinity::Numeric);
    }

    #[test]
    fn values_travel_as_text_in_every_dialect() {
        assert_eq!(
            dialect_for(EngineKind::Postgres).typed_param(2, "integer"),
            "$2::text::integer"
        );
        assert_eq!(
            dialect_for(EngineKind::Sqlite).typed_param(2, "INTEGER"),
            "$2"
        );
        assert_eq!(
            dialect_for(EngineKind::Sqlite).literal("a\\b'c"),
            "'a\\b''c'"
        );
        assert_eq!(
            dialect_for(EngineKind::Postgres).literal("a\\b"),
            "E'a\\\\b'"
        );
        assert!(
            dialect_for(EngineKind::Sqlite)
                .read_only_session_sql()
                .is_none()
        );
        assert_eq!(dialect_for(EngineKind::Sqlite).default_schema(), "main");
        assert_eq!(
            dialect_for(EngineKind::Cockroach).default_schema(),
            "public"
        );
        assert!(
            dialect_for(EngineKind::Sqlite)
                .explain_sql("select 1", true)
                .is_none()
        );
    }
}

#[cfg(test)]
mod setting_tests {
    use super::*;

    #[test]
    fn a_schema_is_chosen_in_each_engines_own_words() {
        let choose = |engine, name| dialect_for(engine).choose_schema_sql(name);
        for engine in [EngineKind::Postgres, EngineKind::Cockroach] {
            let sql = choose(engine, "my \"x");
            assert_eq!(sql.as_deref(), Some("SET search_path TO \"my \"\"x\""));
        }
        for engine in [EngineKind::MySql, EngineKind::MariaDb] {
            assert_eq!(choose(engine, "my `x").as_deref(), Some("USE `my ``x`"));
        }
        // A session cannot be told to look somewhere else first.
        assert_eq!(choose(EngineKind::Sqlite, "main"), None);
        assert_eq!(choose(EngineKind::Postgres, "a\0b"), None);
    }

    #[test]
    fn a_setting_is_set_in_each_engines_own_words() {
        let set = |engine, value| dialect_for(engine).set_setting_sql("max_x", value);
        assert_eq!(
            set(EngineKind::Postgres, "o'n"),
            "ALTER SYSTEM SET max_x = 'o''n'"
        );
        assert_eq!(
            set(EngineKind::Cockroach, "5"),
            "SET CLUSTER SETTING max_x = '5'"
        );
        // MySQL refuses a quoted number for a numeric variable.
        for engine in [EngineKind::MySql, EngineKind::MariaDb] {
            assert_eq!(set(engine, "151"), "SET GLOBAL max_x = 151");
            assert_eq!(set(engine, "-1.5"), "SET GLOBAL max_x = -1.5");
            assert_eq!(set(engine, "OFF"), "SET GLOBAL max_x = OFF");
            assert_eq!(set(engine, "a'b"), "SET GLOBAL max_x = 'a''b'");
            assert_eq!(set(engine, ""), "SET GLOBAL max_x = ''");
            assert_eq!(set(engine, "1.2.3"), "SET GLOBAL max_x = '1.2.3'");
        }
    }
}
