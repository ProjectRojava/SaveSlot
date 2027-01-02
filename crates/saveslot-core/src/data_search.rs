//! Finding a value in any table (Phase 13i, NAV-4): which columns of a table are searched, the
//! parameterised query per dialect and mode, and the preview of a hit. Running the queries is
//! `saveslot-pg::search`; the window is the app's.
//!
//! The text searched for is always a bound parameter, never part of the SQL. Every query is a
//! bounded `SELECT * … LIMIT n`.
//!
//! | | PostgreSQL / CockroachDB | SQLite |
//! |---|---|---|
//! | contains | `c::text ILIKE $1` (`LIKE` when case-sensitive) | `CAST(c AS TEXT) LIKE $1 ESCAPE '\'`; case-sensitive: `instr(…, $1) > 0` |
//! | exact | `lower(c::text) = lower($1)` (`c::text = $1`) | `… = $1 COLLATE NOCASE` (`= $1`) |
//! | regex | `c::text ~* $1` (`~`) | not supported |
//!
//! `$1` is the one parameter: a `LIKE` pattern (wildcards in the text escaped) for the `LIKE`
//! forms, else the text itself. A server refuses a value for a placeholder the statement does not
//! use, so there is never a second one. SQLite's `LIKE` ignores case for ASCII letters only, like
//! its `NOCASE`.

use crate::describe::{ColumnDef, TableDescription};
use crate::dialect::dialect_for;
use crate::filter::{ValueFilter, ValueOp};
use crate::schema::{RelationInfo, RelationKind};
use crate::value::{Scalar, TypeCategory};
use crate::{ColumnMeta, CoreError, EngineKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchMode {
    #[default]
    Contains,
    Exact,
    Regex,
}

impl SearchMode {
    pub const ALL: [SearchMode; 3] = [SearchMode::Contains, SearchMode::Exact, SearchMode::Regex];

    pub fn label(self) -> &'static str {
        match self {
            SearchMode::Contains => "Contains",
            SearchMode::Exact => "Exact",
            SearchMode::Regex => "Regular expression",
        }
    }
}

/// Which column types are searched besides text, which always is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExtraTypes {
    pub numeric: bool,
    pub uuid: bool,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchSpec {
    pub text: String,
    pub mode: SearchMode,
    pub case_sensitive: bool,
    pub types: ExtraTypes,
    /// Rows shown per table at most. The query reads one more, to tell whether there are more.
    pub max_per_table: usize,
}

impl SearchSpec {
    /// Why this search cannot run on `engine`, if it cannot.
    pub fn check(&self, engine: EngineKind) -> Result<(), CoreError> {
        if self.text.is_empty() {
            return Err(CoreError::Invalid("type the text to search for".into()));
        }
        if self.mode == SearchMode::Regex && engine == EngineKind::Sqlite {
            return Err(CoreError::Invalid(
                "SQLite has no regular expressions; search with \"contains\" or \"exact\"".into(),
            ));
        }
        Ok(())
    }
}

/// The query for one table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub sql: String,
    /// The value of `$1`.
    pub param: String,
    /// The columns searched.
    pub columns: Vec<String>,
}

/// The columns of `columns` this search looks in: text always, other types when asked.
/// Hidden columns (CockroachDB `rowid`) are left out.
pub fn searched_columns(
    engine: EngineKind,
    columns: &[ColumnDef],
    types: ExtraTypes,
) -> Vec<&ColumnDef> {
    let dialect = dialect_for(engine);
    columns
        .iter()
        .filter(|c| !c.hidden)
        .filter(|c| {
            let meta = ColumnMeta {
                name: c.name.clone(),
                type_oid: c.type_oid,
                type_name: Some(c.type_name.clone()),
                origin: None,
            };
            match TypeCategory::of_column(dialect, &meta) {
                TypeCategory::Scalar(Scalar::Text) => true,
                // A SQLite column without a declared type may hold text.
                TypeCategory::Scalar(Scalar::Other) => engine == EngineKind::Sqlite,
                TypeCategory::Scalar(
                    Scalar::Int | Scalar::Numeric | Scalar::Float32 | Scalar::Float64,
                ) => types.numeric,
                TypeCategory::Scalar(Scalar::Uuid) => types.uuid,
                TypeCategory::Scalar(Scalar::Json) => types.json,
                _ => false,
            }
        })
        .collect()
}

/// `text` as a `LIKE` pattern that matches it anywhere, with `\`, `%` and `_` escaped.
pub fn like_pattern(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('%');
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// The query for table `schema.table`, or `None` when it has no column to search.
pub fn search_query(
    engine: EngineKind,
    schema: &str,
    table: &str,
    columns: &[ColumnDef],
    spec: &SearchSpec,
) -> Result<Option<SearchQuery>, CoreError> {
    spec.check(engine)?;
    let cols = searched_columns(engine, columns, spec.types);
    if cols.is_empty() {
        return Ok(None);
    }
    let d = dialect_for(engine);
    let lite = engine == EngineKind::Sqlite;
    let my = matches!(engine, EngineKind::MySql | EngineKind::MariaDb);
    let duck = engine == EngineKind::DuckDb;
    let mut conds = Vec::with_capacity(cols.len());
    for c in &cols {
        let q = d.quote_ident(&c.name)?;
        if my {
            conds.push(mysql_condition(&d.text_expr(&q), spec));
            continue;
        }
        if duck {
            conds.push(duckdb_condition(&d.text_expr(&q), spec));
            continue;
        }
        let e = if lite {
            format!("CAST({q} AS TEXT)")
        } else {
            format!("{q}::text")
        };
        conds.push(match (spec.mode, spec.case_sensitive, lite) {
            (SearchMode::Contains, false, false) => format!("{e} ILIKE $1::text"),
            (SearchMode::Contains, true, false) => format!("{e} LIKE $1::text"),
            (SearchMode::Contains, false, true) => format!("{e} LIKE $1 ESCAPE '\\'"),
            (SearchMode::Contains, true, true) => format!("instr({e}, $1) > 0"),
            (SearchMode::Exact, false, false) => format!("lower({e}) = lower($1::text)"),
            (SearchMode::Exact, true, false) => format!("{e} = $1::text"),
            (SearchMode::Exact, false, true) => format!("{e} = $1 COLLATE NOCASE"),
            (SearchMode::Exact, true, true) => format!("{e} = $1"),
            (SearchMode::Regex, false, _) => format!("{e} ~* $1::text"),
            (SearchMode::Regex, true, _) => format!("{e} ~ $1::text"),
        });
    }
    let relation = format!("{}.{}", d.quote_ident(schema)?, d.quote_ident(table)?);
    let sql = format!(
        "SELECT * FROM {relation} WHERE {} LIMIT {}",
        conds.join(" OR "),
        spec.max_per_table.max(1) + 1
    );
    let pattern = spec.mode == SearchMode::Contains && !(lite && spec.case_sensitive);
    Ok(Some(SearchQuery {
        sql,
        param: if pattern {
            like_pattern(&spec.text)
        } else {
            spec.text.clone()
        },
        columns: cols.iter().map(|c| c.name.clone()).collect(),
    }))
}

/// One column's condition on MySQL and MariaDB. A column's collation decides case in a plain
/// comparison, so case-insensitive forms lower both sides and case-sensitive ones compare bytes.
fn mysql_condition(e: &str, spec: &SearchSpec) -> String {
    let bytes = |x: &str| format!("CAST({x} AS BINARY)");
    match (spec.mode, spec.case_sensitive) {
        (SearchMode::Contains, false) => format!("lower({e}) LIKE lower($1)"),
        (SearchMode::Contains, true) => format!("{} LIKE {}", bytes(e), bytes("$1")),
        (SearchMode::Exact, false) => format!("lower({e}) = lower($1)"),
        (SearchMode::Exact, true) => format!("{} = {}", bytes(e), bytes("$1")),
        // `(?i)` is understood by MariaDB (PCRE) and MySQL (ICU); lowering the pattern would break `\\S`.
        (SearchMode::Regex, false) => format!("{e} REGEXP CONCAT('(?i)', $1)"),
        (SearchMode::Regex, true) => format!("{} REGEXP {}", bytes(e), bytes("$1")),
    }
}

/// One column's condition on DuckDB, where `LIKE` has no escape character of its own.
fn duckdb_condition(e: &str, spec: &SearchSpec) -> String {
    match (spec.mode, spec.case_sensitive) {
        (SearchMode::Contains, false) => format!("{e} ILIKE $1::VARCHAR ESCAPE '\\'"),
        (SearchMode::Contains, true) => format!("{e} LIKE $1::VARCHAR ESCAPE '\\'"),
        (SearchMode::Exact, false) => format!("lower({e}) = lower($1::VARCHAR)"),
        (SearchMode::Exact, true) => format!("{e} = $1::VARCHAR"),
        (SearchMode::Regex, false) => format!("regexp_matches({e}, $1::VARCHAR, 'i')"),
        (SearchMode::Regex, true) => format!("regexp_matches({e}, $1::VARCHAR)"),
    }
}

/// Whether a relation is searched: tables, partitioned tables (their partitions are searched
/// through them, so not again) and materialized views. Views are left out: they may be costly to
/// run and only show what their tables hold.
pub fn is_searched_relation(info: &RelationInfo) -> bool {
    info.parent.is_none()
        && matches!(
            info.kind,
            RelationKind::Table | RelationKind::PartitionedTable | RelationKind::MaterializedView
        )
}

/// Whether `name` matches one of `patterns` (comma-separated in the window): `*` stands for any
/// characters, case is ignored. No pattern matches every name.
pub fn name_matches(patterns: &[String], name: &str) -> bool {
    fn glob(p: &[char], n: &[char]) -> bool {
        match p.split_first() {
            None => n.is_empty(),
            Some(('*', rest)) => (0..=n.len()).any(|i| glob(rest, &n[i..])),
            Some((c, rest)) => n
                .split_first()
                .is_some_and(|(h, nr)| h.to_lowercase().eq(c.to_lowercase()) && glob(rest, nr)),
        }
    }
    let name: Vec<char> = name.chars().collect();
    patterns.iter().all(|p| p.trim().is_empty())
        || patterns
            .iter()
            .filter(|p| !p.trim().is_empty())
            .any(|p| glob(&p.trim().chars().collect::<Vec<_>>(), &name))
}

/// The filters that show one hit in its table: equality on each `locator` column (`IS NULL` for
/// a NULL), typed from the description.
pub fn hit_filters(
    desc: &TableDescription,
    locator: &[String],
    value: impl Fn(&str) -> Option<Option<String>>,
) -> Vec<ValueFilter> {
    locator
        .iter()
        .filter_map(|c| {
            let v = value(c)?;
            let type_name = desc.column(c)?.type_name.clone();
            Some(match v {
                Some(v) => ValueFilter {
                    column: c.clone(),
                    type_name,
                    op: ValueOp::Eq,
                    values: vec![v],
                },
                None => ValueFilter {
                    column: c.clone(),
                    type_name,
                    op: ValueOp::IsNull,
                    values: vec![],
                },
            })
        })
        .collect()
}

/// Characters of context shown around a match.
const CONTEXT: usize = 30;

/// A short view of `value` around the first place `text` occurs in it (case folded unless
/// `case_sensitive`); the start of the value when it is not found (regex mode, numbers).
pub fn snippet(value: &str, text: &str, case_sensitive: bool) -> String {
    let chars: Vec<char> = value.chars().collect();
    let found = if text.is_empty() {
        None
    } else if case_sensitive {
        find_chars(&chars, &text.chars().collect::<Vec<_>>(), |a, b| a == b)
    } else {
        let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
        find_chars(&chars, &text.chars().collect::<Vec<_>>(), |a, b| {
            fold(a) == fold(b)
        })
    };
    let (start, end) = match found {
        Some(at) => (
            at.saturating_sub(CONTEXT),
            (at + text.chars().count() + CONTEXT).min(chars.len()),
        ),
        None => (0, (2 * CONTEXT).min(chars.len())),
    };
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(
        chars[start..end]
            .iter()
            .map(|c| if c.is_control() { ' ' } else { *c }),
    );
    if end < chars.len() {
        out.push('…');
    }
    out
}

fn find_chars(hay: &[char], needle: &[char], eq: impl Fn(char, char) -> bool) -> Option<usize> {
    if needle.len() > hay.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| needle.iter().zip(&hay[i..]).all(|(n, h)| eq(*h, *n)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::Generated;

    fn col(name: &str, type_name: &str, oid: u32) -> ColumnDef {
        ColumnDef {
            ordinal: 1,
            name: name.into(),
            type_name: type_name.into(),
            type_oid: oid,
            nullable: true,
            default: None,
            generated: Generated::None,
            hidden: false,
            comment: None,
            collation: None,
        }
    }

    fn pg_columns() -> Vec<ColumnDef> {
        vec![
            col("id", "integer", 23),
            col("email", "text", 25),
            col("Name", "character varying(40)", 1043),
            col("ref", "uuid", 2950),
            col("doc", "jsonb", 3802),
            col("at", "timestamp with time zone", 1184),
        ]
    }

    fn spec(mode: SearchMode, case_sensitive: bool) -> SearchSpec {
        SearchSpec {
            text: "a_b%c".into(),
            mode,
            case_sensitive,
            types: ExtraTypes::default(),
            max_per_table: 50,
        }
    }

    fn sql(engine: EngineKind, mode: SearchMode, cs: bool) -> String {
        let cols = if engine == EngineKind::Sqlite {
            vec![
                col("id", "INTEGER", 0),
                col("email", "TEXT", 0),
                col("Name", "VARCHAR(40)", 0),
                col("any", "", 0),
                col("data", "BLOB", 0),
            ]
        } else {
            pg_columns()
        };
        search_query(engine, "app", "users", &cols, &spec(mode, cs))
            .unwrap()
            .unwrap()
            .sql
    }

    #[test]
    fn duckdb_names_its_escape_character_and_its_own_regex_function() {
        let one = |mode, cs| {
            let cols = [col("email", "VARCHAR", 0)];
            let q = search_query(EngineKind::DuckDb, "main", "users", &cols, &spec(mode, cs));
            let sql = q.unwrap().unwrap().sql;
            sql.split_once(" WHERE ")
                .unwrap()
                .1
                .replace(" LIMIT 51", "")
        };
        let e = "\"email\"::VARCHAR";
        assert_eq!(
            one(SearchMode::Contains, false),
            format!("{e} ILIKE $1::VARCHAR ESCAPE '\\'")
        );
        assert_eq!(
            one(SearchMode::Contains, true),
            format!("{e} LIKE $1::VARCHAR ESCAPE '\\'")
        );
        assert_eq!(one(SearchMode::Exact, true), format!("{e} = $1::VARCHAR"));
        assert_eq!(
            one(SearchMode::Regex, false),
            format!("regexp_matches({e}, $1::VARCHAR, 'i')")
        );
    }

    /// Snapshot of every dialect and mode.
    #[test]
    fn queries_per_dialect_and_mode() {
        use EngineKind::*;
        use SearchMode::*;
        let got: Vec<String> = [
            (Postgres, Contains, false),
            (Postgres, Contains, true),
            (Postgres, Exact, false),
            (Postgres, Exact, true),
            (Postgres, Regex, false),
            (Cockroach, Regex, true),
            (Sqlite, Contains, false),
            (Sqlite, Contains, true),
            (Sqlite, Exact, false),
            (Sqlite, Exact, true),
        ]
        .into_iter()
        .map(|(e, m, cs)| format!("{e:?} {m:?} cs={cs}: {}", sql(e, m, cs)))
        .collect();
        let want = [
            r#"Postgres Contains cs=false: SELECT * FROM "app"."users" WHERE "email"::text ILIKE $1::text OR "Name"::text ILIKE $1::text LIMIT 51"#,
            r#"Postgres Contains cs=true: SELECT * FROM "app"."users" WHERE "email"::text LIKE $1::text OR "Name"::text LIKE $1::text LIMIT 51"#,
            r#"Postgres Exact cs=false: SELECT * FROM "app"."users" WHERE lower("email"::text) = lower($1::text) OR lower("Name"::text) = lower($1::text) LIMIT 51"#,
            r#"Postgres Exact cs=true: SELECT * FROM "app"."users" WHERE "email"::text = $1::text OR "Name"::text = $1::text LIMIT 51"#,
            r#"Postgres Regex cs=false: SELECT * FROM "app"."users" WHERE "email"::text ~* $1::text OR "Name"::text ~* $1::text LIMIT 51"#,
            r#"Cockroach Regex cs=true: SELECT * FROM "app"."users" WHERE "email"::text ~ $1::text OR "Name"::text ~ $1::text LIMIT 51"#,
            r#"Sqlite Contains cs=false: SELECT * FROM "app"."users" WHERE CAST("email" AS TEXT) LIKE $1 ESCAPE '\' OR CAST("Name" AS TEXT) LIKE $1 ESCAPE '\' OR CAST("any" AS TEXT) LIKE $1 ESCAPE '\' LIMIT 51"#,
            r#"Sqlite Contains cs=true: SELECT * FROM "app"."users" WHERE instr(CAST("email" AS TEXT), $1) > 0 OR instr(CAST("Name" AS TEXT), $1) > 0 OR instr(CAST("any" AS TEXT), $1) > 0 LIMIT 51"#,
            r#"Sqlite Exact cs=false: SELECT * FROM "app"."users" WHERE CAST("email" AS TEXT) = $1 COLLATE NOCASE OR CAST("Name" AS TEXT) = $1 COLLATE NOCASE OR CAST("any" AS TEXT) = $1 COLLATE NOCASE LIMIT 51"#,
            r#"Sqlite Exact cs=true: SELECT * FROM "app"."users" WHERE CAST("email" AS TEXT) = $1 OR CAST("Name" AS TEXT) = $1 OR CAST("any" AS TEXT) = $1 LIMIT 51"#,
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn the_text_is_a_parameter_with_wildcards_escaped() {
        let q = search_query(
            EngineKind::Postgres,
            "s",
            "t",
            &pg_columns(),
            &spec(SearchMode::Contains, false),
        )
        .unwrap()
        .unwrap();
        assert_eq!(q.param, "%a\\_b\\%c%");
        let exact = search_query(
            EngineKind::Postgres,
            "s",
            "t",
            &pg_columns(),
            &spec(SearchMode::Exact, false),
        )
        .unwrap()
        .unwrap();
        assert_eq!(exact.param, "a_b%c");
        assert!(!q.sql.contains("a_b"));
        assert_eq!(like_pattern("x\\y"), "%x\\\\y%");
    }

    #[test]
    fn other_types_are_searched_only_when_asked() {
        let cols = pg_columns();
        let names = |t: ExtraTypes| -> Vec<String> {
            searched_columns(EngineKind::Postgres, &cols, t)
                .into_iter()
                .map(|c| c.name.clone())
                .collect()
        };
        assert_eq!(names(ExtraTypes::default()), ["email", "Name"]);
        let all = ExtraTypes {
            numeric: true,
            uuid: true,
            json: true,
        };
        assert_eq!(names(all), ["id", "email", "Name", "ref", "doc"]);
        let mut hidden = col("rowid", "text", 25);
        hidden.hidden = true;
        assert!(searched_columns(EngineKind::Cockroach, &[hidden], all).is_empty());
        let none = search_query(
            EngineKind::Postgres,
            "s",
            "t",
            &[col("at", "date", 1082)],
            &spec(SearchMode::Exact, false),
        );
        assert_eq!(none.unwrap(), None);
    }

    #[test]
    fn sqlite_refuses_regular_expressions_and_empty_text_is_refused() {
        assert!(
            spec(SearchMode::Regex, false)
                .check(EngineKind::Sqlite)
                .is_err()
        );
        let mut s = spec(SearchMode::Contains, false);
        s.text.clear();
        assert!(s.check(EngineKind::Postgres).is_err());
    }

    #[test]
    fn table_name_patterns() {
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(name_matches(&p(&[]), "orders"));
        assert!(name_matches(&p(&[" "]), "orders"));
        assert!(name_matches(&p(&["ORD*"]), "orders"));
        assert!(name_matches(&p(&["x", "*_log"]), "audit_log"));
        assert!(
            !name_matches(&p(&["ord"]), "orders"),
            "whole names unless *"
        );
        assert!(name_matches(&p(&["*é*"]), "café_items"));
    }

    #[test]
    fn partitions_and_views_are_not_searched() {
        let r = |kind, parent: Option<(String, String)>| RelationInfo {
            name: "x".into(),
            kind,
            parent,
            estimated_rows: None,
            comment: None,
            has_row_identity: None,
        };
        assert!(is_searched_relation(&r(RelationKind::Table, None)));
        assert!(is_searched_relation(&r(
            RelationKind::PartitionedTable,
            None
        )));
        assert!(!is_searched_relation(&r(
            RelationKind::Table,
            Some(("s".into(), "p".into()))
        )));
        assert!(!is_searched_relation(&r(RelationKind::View, None)));
    }

    #[test]
    fn snippets_centre_on_the_match_and_respect_characters() {
        let long = format!("{}Ünïcode MATCH here{}", "x".repeat(50), "y".repeat(50));
        let s = snippet(&long, "match", false);
        assert!(s.starts_with('…') && s.ends_with('…'), "{s}");
        assert!(s.contains("MATCH"));
        assert_eq!(snippet("short", "nope", true), "short");
        assert_eq!(snippet("a\nb", "b", false), "a b");
        assert_eq!(
            snippet("日本語のテキスト", "テキ", true),
            "日本語のテキスト"
        );
    }
}
