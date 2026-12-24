//! What the MySQL and MariaDB catalogs say, turned into the model's terms (phase 16d). Pure text
//! work, so it is tested without a server; `saveslot-mysql` runs the queries and calls these.

use crate::MySqlFlavor;

/// Which optional parts of `information_schema` this server has. The catalogs differ by flavour
/// and version (MySQL gained check constraints in 8.0.16 and functional indexes in 8.0.13;
/// MariaDB has its own `LEVEL` column on checks), so the introspection asks instead of comparing
/// version numbers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CatalogShape {
    /// `CHECK_CONSTRAINTS` exists.
    pub check_constraints: bool,
    /// `STATISTICS.EXPRESSION` exists: an index key may be an expression.
    pub index_expressions: bool,
    /// `TABLE_CONSTRAINTS.ENFORCED` exists (`NOT ENFORCED` checks).
    pub enforced: bool,
    /// `CHECK_CONSTRAINTS.LEVEL` exists, and `TABLE_NAME` (MariaDB: check names are per table).
    pub check_levels: bool,
}

impl CatalogShape {
    /// `columns`: the `(table, column)` pairs the probe query found in `information_schema`,
    /// in any letter case (MySQL 8 reports upper case).
    pub fn from_columns<'a>(columns: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut shape = Self::default();
        for (table, column) in columns {
            match (
                table.to_ascii_uppercase().as_str(),
                column.to_ascii_uppercase().as_str(),
            ) {
                ("CHECK_CONSTRAINTS", "CONSTRAINT_NAME") => shape.check_constraints = true,
                ("CHECK_CONSTRAINTS", "LEVEL") => shape.check_levels = true,
                ("STATISTICS", "EXPRESSION") => shape.index_expressions = true,
                ("TABLE_CONSTRAINTS", "ENFORCED") => shape.enforced = true,
                _ => {}
            }
        }
        shape
    }
}

/// `column_type` as the model keeps it. MariaDB still reports integer display widths
/// (`int(11)`), which MySQL 8 dropped; they mean nothing without `ZEROFILL`, and `tinyint(1)` is
/// how both servers spell a boolean, so those stay.
pub fn normalize_column_type(flavor: MySqlFlavor, column_type: &str) -> String {
    if flavor != MySqlFlavor::MariaDb || column_type.to_ascii_lowercase().contains("zerofill") {
        return column_type.to_owned();
    }
    let lower = column_type.to_ascii_lowercase();
    let Some((base, rest)) = lower.split_once('(') else {
        return column_type.to_owned();
    };
    let integer = matches!(
        base,
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint"
    );
    let Some((width, after)) = rest.split_once(')') else {
        return column_type.to_owned();
    };
    if !integer || width.is_empty() || !width.bytes().all(|b| b.is_ascii_digit()) {
        return column_type.to_owned();
    }
    if base == "tinyint" && width == "1" {
        return column_type.to_owned();
    }
    format!("{base}{after}")
}

/// A column default as SQL text that can follow `DEFAULT`, or `None` for no default.
///
/// MariaDB already reports SQL text (`'new'`, `0.00`, and the word `NULL` for none). MySQL
/// reports the bare value, so a literal is quoted by the column's type, and an expression
/// default (`extra` says `DEFAULT_GENERATED`) is parenthesised unless it is `CURRENT_TIMESTAMP`.
pub fn default_text(
    flavor: MySqlFlavor,
    data_type: &str,
    raw: Option<&str>,
    extra: &str,
    no_backslash_escapes: bool,
) -> Option<String> {
    let raw = raw?;
    if flavor == MySqlFlavor::MariaDb {
        return (raw != "NULL").then(|| raw.to_owned());
    }
    if extra.to_ascii_uppercase().contains("DEFAULT_GENERATED") {
        return Some(
            if raw.to_ascii_uppercase().starts_with("CURRENT_TIMESTAMP") {
                raw.to_owned()
            } else {
                format!("({raw})")
            },
        );
    }
    let numeric = matches!(
        data_type.to_ascii_lowercase().as_str(),
        "tinyint"
            | "smallint"
            | "mediumint"
            | "int"
            | "integer"
            | "bigint"
            | "decimal"
            | "numeric"
            | "float"
            | "double"
            | "real"
            | "year"
            | "bit"
    );
    if numeric {
        return Some(raw.to_owned());
    }
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for c in raw.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' if !no_backslash_escapes => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('\'');
    Some(out)
}

/// The column a MariaDB `json_valid(`col`)` check guards. MariaDB stores `JSON` as `LONGTEXT`
/// with this check, so it is what tells a JSON column from a text one.
pub fn json_valid_column(check_clause: &str) -> Option<String> {
    let clause = check_clause.trim();
    let head = clause.get(..11)?;
    if !head.eq_ignore_ascii_case("json_valid(") {
        return None;
    }
    let inner = clause[11..].strip_suffix(')')?.trim();
    let name = inner.strip_prefix('`')?.strip_suffix('`')?;
    // A second unescaped backtick means more than one identifier.
    let mut chars = name.chars().peekable();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c == '`' && chars.next() != Some('`') {
            return None;
        }
        out.push(c);
    }
    Some(out)
}

/// `expr` without the one pair of parentheses that wraps all of it (`(a) and (b)` keeps its
/// own). MySQL reports a check as `(`qty` >= 0)`, MariaDB without them; the model keeps one form.
pub fn strip_outer_parens(expr: &str) -> &str {
    let Some(inner) = expr.strip_prefix('(').and_then(|e| e.strip_suffix(')')) else {
        return expr;
    };
    // The opening parenthesis must close only at the very end, and quoted text does not count.
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == '\\' && q != '`' => {
                chars.next();
            }
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '\'' | '"' | '`' => quote = Some(c),
                '(' => depth += 1,
                ')' => match depth.checked_sub(1) {
                    Some(d) => depth = d,
                    None => return expr,
                },
                _ => {}
            },
        }
    }
    if depth == 0 && quote.is_none() {
        inner
    } else {
        expr
    }
}

/// An event's schedule as `ON SCHEDULE` words, from the `information_schema.events` columns.
pub fn event_schedule(
    event_type: &str,
    execute_at: Option<&str>,
    interval_value: Option<&str>,
    interval_field: Option<&str>,
    starts: Option<&str>,
    ends: Option<&str>,
) -> String {
    if event_type.eq_ignore_ascii_case("ONE TIME") {
        return match execute_at {
            Some(at) => format!("AT '{at}'"),
            None => event_type.to_owned(),
        };
    }
    let (Some(value), Some(field)) = (interval_value, interval_field) else {
        return event_type.to_owned();
    };
    let mut out = format!("EVERY {value} {field}");
    if let Some(at) = starts {
        out.push_str(&format!(" STARTS '{at}'"));
    }
    if let Some(at) = ends {
        out.push_str(&format!(" ENDS '{at}'"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use MySqlFlavor::{MariaDb, MySql};

    #[test]
    fn the_catalog_shape_follows_the_columns_the_probe_finds() {
        let mysql8 = CatalogShape::from_columns([
            ("CHECK_CONSTRAINTS", "CONSTRAINT_NAME"),
            ("STATISTICS", "EXPRESSION"),
            ("TABLE_CONSTRAINTS", "ENFORCED"),
        ]);
        assert_eq!(
            mysql8,
            CatalogShape {
                check_constraints: true,
                index_expressions: true,
                enforced: true,
                check_levels: false
            }
        );
        let mariadb = CatalogShape::from_columns([
            ("check_constraints", "constraint_name"),
            ("check_constraints", "level"),
        ]);
        assert!(mariadb.check_constraints && mariadb.check_levels);
        assert!(!mariadb.index_expressions && !mariadb.enforced);
        // MySQL before 8.0.16 has no check table: nothing is probed, nothing is read.
        assert_eq!(CatalogShape::from_columns([]), CatalogShape::default());
        assert!(!CatalogShape::default().check_constraints);
    }

    #[test]
    fn mariadb_integer_widths_are_dropped_and_booleans_and_zerofill_kept() {
        for (given, want) in [
            ("int(11)", "int"),
            ("int(10) unsigned", "int unsigned"),
            ("bigint(20)", "bigint"),
            ("smallint(6)", "smallint"),
            ("tinyint(1)", "tinyint(1)"),
            ("tinyint(4)", "tinyint"),
            ("int(5) unsigned zerofill", "int(5) unsigned zerofill"),
            ("varchar(40)", "varchar(40)"),
            ("decimal(10,2)", "decimal(10,2)"),
            ("enum('a','b')", "enum('a','b')"),
            ("text", "text"),
        ] {
            assert_eq!(normalize_column_type(MariaDb, given), want, "{given}");
        }
        assert_eq!(normalize_column_type(MySql, "int(11)"), "int(11)");
    }

    #[test]
    fn mysql_defaults_become_sql_text_by_column_type() {
        let d = |ty: &str, raw: Option<&str>, extra: &str, nb: bool| {
            default_text(MySql, ty, raw, extra, nb)
        };
        assert_eq!(d("int", None, "", false), None);
        assert_eq!(d("int", Some("5"), "", false).as_deref(), Some("5"));
        assert_eq!(
            d("decimal", Some("0.00"), "", false).as_deref(),
            Some("0.00")
        );
        assert_eq!(d("enum", Some("new"), "", false).as_deref(), Some("'new'"));
        assert_eq!(
            d("varchar", Some("it's"), "", false).as_deref(),
            Some("'it''s'")
        );
        assert_eq!(
            d("varchar", Some(r"a\b"), "", false).as_deref(),
            Some(r"'a\\b'")
        );
        assert_eq!(
            d("varchar", Some(r"a\b"), "", true).as_deref(),
            Some(r"'a\b'")
        );
        assert_eq!(
            d("date", Some("2020-01-01"), "", false).as_deref(),
            Some("'2020-01-01'")
        );
        assert_eq!(d("bit", Some("b'1'"), "", false).as_deref(), Some("b'1'"));
        assert_eq!(
            d(
                "datetime",
                Some("CURRENT_TIMESTAMP(3)"),
                "DEFAULT_GENERATED",
                false
            )
            .as_deref(),
            Some("CURRENT_TIMESTAMP(3)")
        );
        assert_eq!(
            d("varchar", Some("uuid()"), "DEFAULT_GENERATED", false).as_deref(),
            Some("(uuid())")
        );
        // An empty string is a default, not no default.
        assert_eq!(d("varchar", Some(""), "", false).as_deref(), Some("''"));
    }

    #[test]
    fn mariadb_defaults_are_already_sql_and_the_word_null_means_none() {
        let d = |raw: Option<&str>| default_text(MariaDb, "varchar", raw, "", false);
        assert_eq!(d(Some("NULL")), None);
        assert_eq!(d(None), None);
        assert_eq!(d(Some("'new'")).as_deref(), Some("'new'"));
        assert_eq!(
            d(Some("current_timestamp()")).as_deref(),
            Some("current_timestamp()")
        );
        // The quoted string 'NULL' is a value.
        assert_eq!(d(Some("'NULL'")).as_deref(), Some("'NULL'"));
    }

    #[test]
    fn a_json_valid_check_names_its_column() {
        assert_eq!(
            json_valid_column("json_valid(`doc`)").as_deref(),
            Some("doc")
        );
        assert_eq!(
            json_valid_column("JSON_VALID(`a``b`)").as_deref(),
            Some("a`b")
        );
        assert_eq!(json_valid_column("json_valid(`doc`) and `x` > 1"), None);
        assert_eq!(json_valid_column("`qty` >= 0"), None);
        assert_eq!(json_valid_column("json_valid(`a`b`)"), None);
        assert_eq!(json_valid_column("json_valid("), None);
        // A multi-byte clause shorter than the keyword never splits a character.
        assert_eq!(json_valid_column("é€é€é€é€"), None);
    }

    #[test]
    fn one_pair_of_outer_parentheses_is_dropped_only_when_it_wraps_everything() {
        assert_eq!(strip_outer_parens("(`qty` >= 0)"), "`qty` >= 0");
        assert_eq!(strip_outer_parens("`qty` >= 0"), "`qty` >= 0");
        assert_eq!(strip_outer_parens("(a) and (b)"), "(a) and (b)");
        assert_eq!(strip_outer_parens("((a and (b)))"), "(a and (b))");
        assert_eq!(strip_outer_parens("(a = ')')"), "a = ')'");
        assert_eq!(strip_outer_parens("(`a)` = 1)"), "`a)` = 1");
        assert_eq!(strip_outer_parens("(a"), "(a");
        assert_eq!(strip_outer_parens("()"), "");
        assert_eq!(strip_outer_parens(""), "");
        assert_eq!(strip_outer_parens("(é = '€')"), "é = '€'");
    }

    #[test]
    fn an_event_schedule_reads_like_the_statement_that_made_it() {
        let every = |v, f, st, en| event_schedule("RECURRING", None, Some(v), Some(f), st, en);
        assert_eq!(every("1", "DAY", None, None), "EVERY 1 DAY");
        assert_eq!(
            every(
                "2",
                "HOUR",
                Some("2030-01-01 00:00:00"),
                Some("2031-01-01 00:00:00")
            ),
            "EVERY 2 HOUR STARTS '2030-01-01 00:00:00' ENDS '2031-01-01 00:00:00'"
        );
        assert_eq!(
            event_schedule(
                "ONE TIME",
                Some("2030-05-06 07:08:09"),
                None,
                None,
                None,
                None
            ),
            "AT '2030-05-06 07:08:09'"
        );
        // A catalog row that lacks its parts says what it knows, not a made-up schedule.
        assert_eq!(
            event_schedule("RECURRING", None, None, None, None, None),
            "RECURRING"
        );
        assert_eq!(
            event_schedule("ONE TIME", None, None, None, None, None),
            "ONE TIME"
        );
    }
}
