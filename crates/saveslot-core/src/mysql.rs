//! MySQL and MariaDB facts that need no connection (ADR-083): the flavour, the session's SQL mode,
//! the two dialects, and the `$n` → `?` rewrite their wire protocol needs.

use crate::dialect::Dialect;
use crate::engine::EngineKind;
use crate::error::CoreError;

/// Which server answered. The scheme of a URL is only a hint: the version string decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MySqlFlavor {
    MySql,
    MariaDb,
}

/// What parsing and quoting depend on, read once when a session opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MySqlServerInfo {
    pub flavor: MySqlFlavor,
    /// `@@sql_mode`, as the server reports it (comma separated).
    pub sql_mode: String,
    /// `@@lower_case_table_names`: 0 case-sensitive, 1 stored lower case, 2 compared lower case.
    pub lower_case_table_names: u8,
    pub character_set_server: String,
}

pub fn flavor_from_version(version_string: &str) -> MySqlFlavor {
    if version_string.to_ascii_lowercase().contains("mariadb") {
        MySqlFlavor::MariaDb
    } else {
        MySqlFlavor::MySql
    }
}

impl MySqlServerInfo {
    pub fn no_backslash_escapes(&self) -> bool {
        has_mode(&self.sql_mode, "NO_BACKSLASH_ESCAPES")
    }

    pub fn ansi_quotes(&self) -> bool {
        has_mode(&self.sql_mode, "ANSI_QUOTES") || has_mode(&self.sql_mode, "ANSI")
    }
}

fn has_mode(sql_mode: &str, mode: &str) -> bool {
    sql_mode
        .split(',')
        .any(|m| m.trim().eq_ignore_ascii_case(mode))
}

#[derive(Debug)]
pub struct MySqlDialect {
    flavor: MySqlFlavor,
    no_backslash_escapes: bool,
}

static MYSQL: MySqlDialect = MySqlDialect {
    flavor: MySqlFlavor::MySql,
    no_backslash_escapes: false,
};
static MYSQL_NO_BACKSLASH: MySqlDialect = MySqlDialect {
    flavor: MySqlFlavor::MySql,
    no_backslash_escapes: true,
};
static MARIADB: MySqlDialect = MySqlDialect {
    flavor: MySqlFlavor::MariaDb,
    no_backslash_escapes: false,
};
static MARIADB_NO_BACKSLASH: MySqlDialect = MySqlDialect {
    flavor: MySqlFlavor::MariaDb,
    no_backslash_escapes: true,
};

/// The dialect of a MySQL-family engine under a session's SQL mode. Other engines get theirs.
///
/// Only `NO_BACKSLASH_ESCAPES` changes what SaveSlot writes: identifiers use backticks, which every
/// mode accepts, and strings use single quotes, which `ANSI_QUOTES` leaves alone.
pub fn dialect_for_server(engine: EngineKind, sql_mode: &str) -> &'static dyn Dialect {
    let raw = has_mode(sql_mode, "NO_BACKSLASH_ESCAPES");
    match (engine, raw) {
        (EngineKind::MySql, false) => &MYSQL,
        (EngineKind::MySql, true) => &MYSQL_NO_BACKSLASH,
        (EngineKind::MariaDb, false) => &MARIADB,
        (EngineKind::MariaDb, true) => &MARIADB_NO_BACKSLASH,
        (other, _) => crate::dialect::dialect_for(other),
    }
}

const MYSQL_TYPES: &[&str] = &[
    "bigint",
    "bit",
    "blob",
    "char",
    "date",
    "datetime",
    "decimal",
    "double",
    "enum",
    "float",
    "int",
    "json",
    "longtext",
    "mediumint",
    "set",
    "smallint",
    "text",
    "time",
    "timestamp",
    "tinyint",
    "varbinary",
    "varchar",
    "year",
];

impl Dialect for MySqlDialect {
    fn engine(&self) -> EngineKind {
        match self.flavor {
            MySqlFlavor::MySql => EngineKind::MySql,
            MySqlFlavor::MariaDb => EngineKind::MariaDb,
        }
    }
    /// A server's own databases: the grant tables and metadata, which are not the user's data.
    fn is_system_schema(&self, name: &str) -> bool {
        matches!(
            name,
            "information_schema" | "mysql" | "performance_schema" | "sys"
        )
    }
    /// Backticks, doubled when embedded. Valid under `ANSI_QUOTES` too.
    fn quote_ident(&self, name: &str) -> Result<String, CoreError> {
        if name.is_empty() {
            return Err(CoreError::Invalid("identifier must not be empty".into()));
        }
        if name.contains('\0') {
            return Err(CoreError::Invalid("identifier must not contain NUL".into()));
        }
        Ok(format!("`{}`", name.replace('`', "``")))
    }
    fn text_expr(&self, expr: &str) -> String {
        format!("CAST({expr} AS CHAR)")
    }
    /// The bare marker: the server converts a string to the column's type exactly (a `CAST`
    /// target list has no `INT` or `VARCHAR`, and would turn invalid input into 0). `FLOAT` is the
    /// exception: the server compares it as a double, so `float_col = '0.1'` matches nothing and
    /// the value must be cast to the column's own type first (S23).
    fn typed_param(&self, n: usize, type_name: &str) -> String {
        if type_name
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("float")
        {
            format!("CAST(${n} AS FLOAT)")
        } else {
            format!("${n}")
        }
    }
    fn text_param(&self, n: usize) -> String {
        format!("CAST(${n} AS CHAR)")
    }
    fn literal(&self, value: &str) -> String {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('\'');
        for c in value.chars() {
            match c {
                '\'' => out.push_str("''"),
                '\\' if !self.no_backslash_escapes => out.push_str("\\\\"),
                '\0' if !self.no_backslash_escapes => out.push_str("\\0"),
                c => out.push(c),
            }
        }
        out.push('\'');
        out
    }
    /// A MySQL "schema" is a database and the default is the session's current one, which a
    /// static string cannot name; resolution takes it from the session (16g).
    fn default_schema(&self) -> &'static str {
        ""
    }
    fn type_catalog(&self) -> &'static [&'static str] {
        MYSQL_TYPES
    }
    fn read_only_session_sql(&self) -> Option<&'static str> {
        Some("SET SESSION TRANSACTION READ ONLY")
    }
    fn nulls_first_when_ascending(&self) -> bool {
        true
    }
    fn explain_sql(&self, stmt: &str, analyze: bool) -> Option<String> {
        Some(match (analyze, self.flavor) {
            (false, _) => format!("EXPLAIN {stmt}"),
            (true, MySqlFlavor::MySql) => format!("EXPLAIN ANALYZE {stmt}"),
            (true, MySqlFlavor::MariaDb) => format!("ANALYZE {stmt}"),
        })
    }
}

/// Rewrite the planners' `$n` markers into `?` placeholders in order of appearance, with the
/// values in that order (a marker used twice repeats its value). Markers inside strings,
/// identifiers and comments are left alone.
pub fn positionalize(
    sql: &str,
    params: &[Option<String>],
    no_backslash_escapes: bool,
) -> Result<(String, Vec<Option<String>>), CoreError> {
    let bytes = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let mut values = Vec::new();
    let mut i = 0;
    // Everything below only looks at ASCII bytes, so slicing at `i` stays on a character boundary.
    while i < bytes.len() {
        let c = bytes[i];
        let end = match c {
            b'\'' | b'"' | b'`' => quoted_end(bytes, i, no_backslash_escapes),
            b'#' => line_end(bytes, i),
            b'-' if bytes.get(i + 1) == Some(&b'-')
                && bytes
                    .get(i + 2)
                    .is_none_or(|b| b.is_ascii_whitespace() || b.is_ascii_control()) =>
            {
                line_end(bytes, i)
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => sql[i + 2..]
                .find("*/")
                .map_or(bytes.len(), |p| i + 2 + p + 2),
            b'$' => {
                let digits = bytes[i + 1..]
                    .iter()
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                if digits == 0 {
                    out.push('$');
                    i += 1;
                    continue;
                }
                let n: usize = sql[i + 1..i + 1 + digits].parse().unwrap_or(0);
                let value = n
                    .checked_sub(1)
                    .and_then(|k| params.get(k))
                    .ok_or_else(|| CoreError::Invalid(format!("parameter ${n} has no value")))?;
                out.push('?');
                values.push(value.clone());
                i += 1 + digits;
                continue;
            }
            _ => {
                let ch = sql[i..].chars().next().map_or(1, char::len_utf8);
                out.push_str(&sql[i..i + ch]);
                i += ch;
                continue;
            }
        };
        out.push_str(&sql[i..end]);
        i = end;
    }
    Ok((out, values))
}

/// The index just past the closing quote of the quoted text starting at `start` (or the end of
/// the input when it never closes). A doubled quote stays inside; a backslash escapes in strings
/// unless `NO_BACKSLASH_ESCAPES`.
fn quoted_end(bytes: &[u8], start: usize, no_backslash_escapes: bool) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if quote != b'`' && !no_backslash_escapes => i += 2,
            b if b == quote && bytes.get(i + 1) == Some(&quote) => i += 2,
            b if b == quote => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

fn line_end(bytes: &[u8], start: usize) -> usize {
    bytes[start..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |p| start + p + 1)
}

/// Whether a session is inside a transaction after the successful statement `sql`, given whether
/// it was before.
///
/// The driver does not expose the server's `SERVER_STATUS_IN_TRANS` flag and MySQL has no
/// `@@in_transaction` (MariaDB does), so the state is followed from the statement's first words:
/// the statements that open, close or implicitly commit a transaction. A statement this does not
/// recognise leaves the state alone; 16e checks the result against the server in its tests.
pub fn transaction_after(open: bool, sql: &str) -> bool {
    use crate::sql::{TokenKind, tokenize};
    let words: Vec<String> = tokenize(sql)
        .into_iter()
        .filter(|t| t.kind == TokenKind::Word)
        .take(4)
        .map(|t| sql[t.range].to_ascii_uppercase())
        .collect();
    let w = |i: usize| words.get(i).map(String::as_str).unwrap_or("");
    match w(0) {
        "BEGIN" | "START" => true,
        "COMMIT" => false,
        "ROLLBACK" => open && words.iter().any(|x| x == "TO"),
        // DDL commits the open transaction; on a temporary table it does not.
        "CREATE" | "DROP" => open && w(1) == "TEMPORARY",
        "ALTER" | "TRUNCATE" | "RENAME" => false,
        "SET" => match autocommit_value(sql) {
            Some(on) => !on,
            None => open,
        },
        _ => open,
    }
}

/// The value a `SET [@@][session.]autocommit = …` statement gives, when it is one.
fn autocommit_value(sql: &str) -> Option<bool> {
    let lower = sql.to_ascii_lowercase();
    let rest = lower.trim_start().strip_prefix("set")?;
    let rest = rest.trim_start().trim_start_matches("@@");
    let rest = rest.strip_prefix("session.").unwrap_or(rest);
    let value = rest
        .strip_prefix("autocommit")?
        .trim_start()
        .strip_prefix(['=', ':'])?
        .trim_start_matches('=')
        .trim()
        .trim_end_matches(';')
        .trim();
    match value {
        "0" | "off" | "false" => Some(false),
        "1" | "on" | "true" => Some(true),
        _ => None,
    }
}

/// The labels of a MySQL `ENUM(...)` or `SET(...)` column type (`information_schema`'s
/// `column_type`), in declared order. Quotes are doubled inside a label and a backslash escapes
/// the next character. Empty for any other type, and a label cut short is dropped.
pub fn enum_labels(column_type: &str) -> Vec<String> {
    let lower = column_type.trim_start().to_ascii_lowercase();
    let Some(open) = ["enum(", "set("]
        .iter()
        .find(|k| lower.starts_with(**k))
        .map(|k| k.len())
    else {
        return Vec::new();
    };
    // `to_ascii_lowercase` keeps byte offsets, so `open` indexes the original text too.
    let body = &column_type.trim_start()[open..];
    let mut labels = Vec::new();
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let mut label = String::new();
                let mut closed = false;
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => label.extend(chars.next()),
                        '\'' if chars.peek() == Some(&'\'') => {
                            chars.next();
                            label.push('\'');
                        }
                        '\'' => {
                            closed = true;
                            break;
                        }
                        c => label.push(c),
                    }
                }
                if !closed {
                    break;
                }
                labels.push(label);
            }
            ')' => break,
            _ => {}
        }
    }
    labels
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn info(mode: &str) -> MySqlServerInfo {
        MySqlServerInfo {
            flavor: MySqlFlavor::MySql,
            sql_mode: mode.into(),
            lower_case_table_names: 0,
            character_set_server: "utf8mb4".into(),
        }
    }

    #[test]
    fn flavor_comes_from_the_version_string_not_the_scheme() {
        assert_eq!(
            flavor_from_version("11.8.2-MariaDB-ubu2404"),
            MySqlFlavor::MariaDb
        );
        assert_eq!(
            flavor_from_version("10.11.6-mariadb-log"),
            MySqlFlavor::MariaDb
        );
        assert_eq!(flavor_from_version("8.4.3"), MySqlFlavor::MySql);
        assert_eq!(flavor_from_version("9.1.0-commercial"), MySqlFlavor::MySql);
    }

    #[test]
    fn sql_mode_flags_are_read_case_insensitively_and_ansi_implies_ansi_quotes() {
        let plain = info("STRICT_TRANS_TABLES,NO_ENGINE_SUBSTITUTION");
        assert!(!plain.no_backslash_escapes() && !plain.ansi_quotes());
        let both = info("ansi_quotes, No_Backslash_Escapes");
        assert!(both.no_backslash_escapes() && both.ansi_quotes());
        assert!(info("ANSI").ansi_quotes());
        assert!(!info("").no_backslash_escapes());
    }

    #[test]
    fn quote_ident_doubles_backticks() {
        let d = dialect_for_server(EngineKind::MySql, "");
        assert_eq!(d.quote_ident("a`b").unwrap(), "`a``b`");
        assert_eq!(d.quote_ident("plain").unwrap(), "`plain`");
        assert!(d.quote_ident("").is_err());
        assert!(d.quote_ident("a\0b").is_err());
    }

    #[test]
    fn literal_escapes_backslash_unless_no_backslash_escapes() {
        let default = dialect_for_server(EngineKind::MySql, "STRICT_TRANS_TABLES");
        let raw = dialect_for_server(EngineKind::MySql, "NO_BACKSLASH_ESCAPES");
        assert_eq!(default.literal(r"a\b'c"), r"'a\\b''c'");
        assert_eq!(raw.literal(r"a\b'c"), r"'a\b''c'");
        assert_eq!(default.literal("x\0y"), r"'x\0y'");
    }

    #[test]
    fn the_server_dialect_follows_the_flavour_and_the_mode() {
        for (engine, mode, want_engine) in [
            (EngineKind::MySql, "", EngineKind::MySql),
            (
                EngineKind::MariaDb,
                "NO_BACKSLASH_ESCAPES",
                EngineKind::MariaDb,
            ),
        ] {
            assert_eq!(dialect_for_server(engine, mode).engine(), want_engine);
        }
        assert_eq!(
            dialect_for_server(EngineKind::Postgres, "").engine(),
            EngineKind::Postgres
        );
    }

    /// The server's own rules for a quoted string, written independently of `literal`.
    fn unquote(lit: &str, no_backslash_escapes: bool) -> String {
        let inner = lit
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .expect("quoted");
        let mut out = String::new();
        let mut it = inner.chars().peekable();
        while let Some(c) = it.next() {
            match (c, it.peek().copied()) {
                ('\'', Some('\'')) => {
                    out.push('\'');
                    it.next();
                }
                ('\\', Some(n)) if !no_backslash_escapes => {
                    it.next();
                    out.push(match n {
                        '0' => '\0',
                        other => other,
                    });
                }
                _ => out.push(c),
            }
        }
        out
    }

    proptest! {
        #[test]
        fn literal_roundtrips_quotes_and_backslashes_in_every_mode(s in "\\PC{0,24}|[a-z'\\\\\"`\u{0}]{0,16}") {
            for mode in ["", "NO_BACKSLASH_ESCAPES", "ANSI_QUOTES", "ANSI_QUOTES,NO_BACKSLASH_ESCAPES"] {
                for engine in [EngineKind::MySql, EngineKind::MariaDb] {
                    let d = dialect_for_server(engine, mode);
                    let raw = mode.contains("NO_BACKSLASH_ESCAPES");
                    // NUL has no literal form when backslashes are plain characters.
                    if raw && s.contains('\0') { continue; }
                    prop_assert_eq!(unquote(&d.literal(&s), raw), s.clone());
                }
            }
        }
    }

    #[test]
    fn params_are_bare_markers_and_text_comparisons_cast_to_char() {
        let d = dialect_for_server(EngineKind::MySql, "");
        assert_eq!(d.typed_param(3, "bigint"), "$3");
        assert_eq!(d.text_param(2), "CAST($2 AS CHAR)");
        assert_eq!(d.text_expr("`c`"), "CAST(`c` AS CHAR)");
    }

    #[test]
    fn a_float_column_binds_through_cast_because_the_server_compares_it_as_a_double() {
        // Verified on MySQL 8.0 to 9 and MariaDB 10.11 and 11.8 (S23): `float_col = '0.1'` matches
        // nothing, `float_col = CAST('0.1' AS FLOAT)` does, and DOUBLE needs no cast.
        let d = dialect_for_server(EngineKind::MySql, "");
        assert_eq!(d.typed_param(2, "float"), "CAST($2 AS FLOAT)");
        assert_eq!(d.typed_param(2, "FLOAT UNSIGNED"), "CAST($2 AS FLOAT)");
        assert_eq!(d.typed_param(2, "double"), "$2");
        assert_eq!(d.typed_param(2, "decimal(10,2)"), "$2");
    }

    #[test]
    fn read_only_nulls_and_explain_follow_the_flavour() {
        let my = dialect_for_server(EngineKind::MySql, "");
        let maria = dialect_for_server(EngineKind::MariaDb, "");
        assert_eq!(
            my.read_only_session_sql(),
            Some("SET SESSION TRANSACTION READ ONLY")
        );
        assert!(my.nulls_first_when_ascending() && maria.nulls_first_when_ascending());
        assert_eq!(
            my.explain_sql("SELECT 1", false).as_deref(),
            Some("EXPLAIN SELECT 1")
        );
        assert_eq!(
            my.explain_sql("SELECT 1", true).as_deref(),
            Some("EXPLAIN ANALYZE SELECT 1")
        );
        assert_eq!(
            maria.explain_sql("SELECT 1", true).as_deref(),
            Some("ANALYZE SELECT 1")
        );
        assert_eq!(my.default_schema(), "");
    }

    fn p(v: &[&str]) -> Vec<Option<String>> {
        v.iter().map(|s| Some((*s).to_owned())).collect()
    }

    #[test]
    fn positionalize_replaces_markers_in_order() {
        let (sql, vals) =
            positionalize("UPDATE t SET a = $1 WHERE b = $2", &p(&["x", "y"]), false).unwrap();
        assert_eq!(sql, "UPDATE t SET a = ? WHERE b = ?");
        assert_eq!(vals, p(&["x", "y"]));
    }

    #[test]
    fn positionalize_repeats_a_reused_marker_and_reorders_values() {
        let (sql, vals) = positionalize("SELECT $2, $1, $2", &p(&["a", "b"]), false).unwrap();
        assert_eq!(sql, "SELECT ?, ?, ?");
        assert_eq!(vals, p(&["b", "a", "b"]));
    }

    #[test]
    fn positionalize_leaves_markers_inside_strings_identifiers_and_comments() {
        let sql = "SELECT '$1', \"$1\", `$1`, 'it''s $1', $1 -- $1\n# $1\n/* $1 */";
        let (out, vals) = positionalize(sql, &p(&["v"]), false).unwrap();
        assert_eq!(
            out,
            "SELECT '$1', \"$1\", `$1`, 'it''s $1', ? -- $1\n# $1\n/* $1 */"
        );
        assert_eq!(vals, p(&["v"]));
    }

    #[test]
    fn positionalize_reads_a_backslash_quote_as_part_of_the_string_unless_the_mode_says_otherwise()
    {
        let sql = r"SELECT 'a\' $1 'b' $1";
        // Backslash mode: `'a\' $1 '` is one string, then `b`, then an unterminated string.
        let (out, vals) = positionalize(sql, &p(&["v"]), false).unwrap();
        assert_eq!((out.as_str(), vals.len()), (sql, 0));
        // NO_BACKSLASH_ESCAPES: `'a\'` is a whole string, so both markers are code.
        let (out, vals) = positionalize(sql, &p(&["v"]), true).unwrap();
        assert_eq!(out, r"SELECT 'a\' ? 'b' ?");
        assert_eq!(vals.len(), 2);
    }

    #[test]
    fn positionalize_keeps_nulls_and_refuses_a_marker_without_a_value() {
        let (_, vals) = positionalize("SELECT $1", &[None], false).unwrap();
        assert_eq!(vals, vec![None]);
        assert!(positionalize("SELECT $2", &p(&["a"]), false).is_err());
        assert!(positionalize("SELECT $0", &p(&["a"]), false).is_err());
        // A dollar sign that starts no marker is plain text.
        assert_eq!(
            positionalize("SELECT 1 $ 2", &[], false).unwrap().0,
            "SELECT 1 $ 2"
        );
    }

    #[test]
    fn transaction_state_follows_the_statements_that_change_it() {
        let after = transaction_after;
        // Opening.
        assert!(after(false, "BEGIN"));
        assert!(after(false, "  begin work ;"));
        assert!(after(false, "START TRANSACTION READ ONLY"));
        assert!(after(false, "/* c */ START TRANSACTION"));
        // Closing.
        assert!(!after(true, "COMMIT"));
        assert!(!after(true, "rollback"));
        assert!(!after(true, "ROLLBACK WORK"));
        // A rollback to a savepoint stays inside the transaction.
        assert!(after(true, "ROLLBACK TO SAVEPOINT a"));
        assert!(after(true, "ROLLBACK WORK TO a"));
        assert!(after(true, "SAVEPOINT a"));
        // DDL commits implicitly, except on a temporary table.
        assert!(!after(true, "CREATE TABLE t (a INT)"));
        assert!(!after(true, "DROP TABLE t"));
        assert!(!after(true, "ALTER TABLE t ADD c INT"));
        assert!(!after(true, "TRUNCATE TABLE t"));
        assert!(!after(true, "RENAME TABLE a TO b"));
        assert!(after(true, "CREATE TEMPORARY TABLE t (a INT)"));
        assert!(after(true, "DROP TEMPORARY TABLE t"));
        // Autocommit.
        assert!(after(false, "SET autocommit = 0"));
        assert!(after(false, "SET @@autocommit=OFF"));
        assert!(!after(true, "SET autocommit = 1"));
        // Everything else leaves the state alone.
        assert!(after(true, "SELECT 1"));
        assert!(!after(false, "INSERT INTO t VALUES (1)"));
        assert!(!after(false, "SELECT 'BEGIN'"));
        assert!(!after(false, ""));
    }
}

/// A socket file (`/run/mysqld/mysqld.sock`) or a Windows named pipe (`\\.\pipe\MySQL`) where a
/// host name would be: how a MySQL or MariaDB profile says it connects locally.
pub fn is_socket_path(host: &str) -> bool {
    host.starts_with('/') || host.starts_with("\\\\")
}

#[cfg(test)]
mod socket_path_tests {
    use super::is_socket_path;

    #[test]
    fn a_host_that_is_a_path_is_a_socket() {
        assert!(is_socket_path("/run/mysqld/mysqld.sock"));
        assert!(is_socket_path(r"\\.\pipe\MySQL"));
        assert!(!is_socket_path("localhost"));
        assert!(!is_socket_path("db.example.com"));
        assert!(!is_socket_path("127.0.0.1"));
        assert!(!is_socket_path(""));
    }
}

#[cfg(test)]
mod enum_label_tests {
    use super::enum_labels;

    #[test]
    fn labels_come_out_of_an_enum_or_set_type_in_order() {
        assert_eq!(
            enum_labels("enum('new','paid','void')"),
            ["new", "paid", "void"]
        );
        assert_eq!(enum_labels("set('a','b')"), ["a", "b"]);
        assert_eq!(enum_labels("ENUM('x')"), ["x"]);
    }

    #[test]
    fn quotes_commas_and_backslashes_inside_a_label_survive() {
        assert_eq!(
            enum_labels(r"enum('it''s','a,b','c\\d','','é €')"),
            ["it's", "a,b", r"c\d", "", "é €"]
        );
    }

    #[test]
    fn other_types_and_broken_text_have_no_labels() {
        assert!(enum_labels("varchar(20)").is_empty());
        assert!(enum_labels("int unsigned").is_empty());
        assert!(enum_labels("enum(").is_empty());
        // A cut label is dropped, never invented.
        assert_eq!(enum_labels("enum('a','b"), ["a"]);
    }
}
