//! Inspections for MySQL and MariaDB (phase 16g): what the server does that the text does not
//! say. They apply to the MySQL dialect only, and say nothing while the session fact they depend
//! on (`sql_mode`, the server version, an open transaction) is unknown.

use saveslot_core::{commits_implicitly, transaction_after};
use saveslot_sql::{Dialect, MySqlSyntax, SyntaxKind};

use super::query::ungrouped_columns;
use super::util::non_trivia_tokens;
use super::{Check, Finding, FixId, Inspection};
use crate::Severity;
use crate::analysis::FileContext;
use crate::classify::first_token;

fn is_mysql(dialect: Dialect) -> bool {
    matches!(dialect, Dialect::MySql(_))
}

/// The fixtures run as MySQL 8.0.13: before `LATERAL`, enforced `CHECK` and `INVISIBLE`.
fn mysql_8_0_13() -> Dialect {
    Dialect::MySql(MySqlSyntax {
        version: 80013,
        ..MySqlSyntax::default()
    })
}

// ---- implicit-commit-in-transaction -------------------------------------------------------------

pub(super) struct ImplicitCommitInTransaction;

fn starts_transaction(sql: &str) -> bool {
    sql.split_whitespace().next().is_some_and(|w| {
        w.trim_end_matches(';').eq_ignore_ascii_case("begin")
            || w.trim_end_matches(';').eq_ignore_ascii_case("start")
    })
}

/// Whether a transaction is open after `sql`, given whether one was before it: a statement that
/// commits by itself ends it, unless it is the one that starts the next.
fn open_after(open: bool, sql: &str) -> bool {
    let after = transaction_after(open, sql);
    if commits_implicitly(sql) {
        after && starts_transaction(sql)
    } else {
        after
    }
}

impl Inspection for ImplicitCommitInTransaction {
    fn id(&self) -> &'static str {
        "implicit-commit-in-transaction"
    }
    fn title(&self) -> &'static str {
        "Statement that commits the open transaction"
    }
    fn description(&self) -> &'static str {
        "On MySQL and MariaDB, DDL, `LOCK TABLES`, account statements and a second `BEGIN` commit the open transaction by themselves, so the changes before them can no longer be rolled back. Only reported after a `BEGIN`, `START TRANSACTION` or `SET autocommit = 0` earlier in the script."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn applies_to(&self, dialect: Dialect) -> bool {
        is_mysql(dialect)
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        let text = c.analysis.text();
        let mut open = false;
        for statement in c.analysis.statements() {
            let Some(sql) = text.get(statement.range.clone()) else {
                continue;
            };
            if statement.range != c.statement.range {
                open = open_after(open, sql);
                continue;
            }
            if open
                && commits_implicitly(sql)
                && let Some(first) = first_token(&c.node)
            {
                let words: Vec<String> = sql
                    .split_whitespace()
                    .take(2)
                    .map(|w| w.trim_end_matches(';').to_ascii_uppercase())
                    .collect();
                out.push(Finding::new(
                    self.id(),
                    usize::from(first.text_range().start())..usize::from(first.text_range().end()),
                    format!(
                        "{} commits the transaction this script opened; the changes before it can no longer be rolled back.",
                        words.join(" ")
                    ),
                    Severity::Warning,
                ));
            }
            return;
        }
    }
    fn fixture_dialect(&self) -> Dialect {
        Dialect::MySql(MySqlSyntax::default())
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "BEGIN; UPDATE users SET name = 'x' WHERE id = 1; CREATE TABLE t (a int)",
            "START TRANSACTION; DELETE FROM users WHERE id = 1; ALTER TABLE users ADD COLUMN c int",
            "SET autocommit = 0; UPDATE users SET name = 'x' WHERE id = 1; TRUNCATE TABLE orders",
            "BEGIN; INSERT INTO users (id) VALUES (1); LOCK TABLES users WRITE",
            "BEGIN; UPDATE users SET name = 'x' WHERE id = 1; BEGIN",
            "BEGIN; DROP TABLE IF EXISTS t; COMMIT; BEGIN; GRANT SELECT ON users TO 'a'@'%'",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "CREATE TABLE t (a int)",
            "UPDATE users SET name = 'x' WHERE id = 1; ALTER TABLE users ADD COLUMN c int",
            "BEGIN; UPDATE users SET name = 'x' WHERE id = 1; COMMIT; CREATE TABLE t (a int)",
            "BEGIN; CREATE TEMPORARY TABLE t (a int); INSERT INTO t VALUES (1)",
            "BEGIN; UPDATE users SET name = 'x' WHERE id = 1; ROLLBACK; DROP TABLE IF EXISTS t",
            "SET autocommit = 1; ALTER TABLE users ADD COLUMN c int",
            "BEGIN; SELECT 1; INSERT INTO users (id) VALUES (1); COMMIT",
        ]
    }
}

// ---- non-aggregated-column ----------------------------------------------------------------------

pub(super) struct NonAggregatedColumn;

impl Inspection for NonAggregatedColumn {
    fn id(&self) -> &'static str {
        "non-aggregated-column"
    }
    fn title(&self) -> &'static str {
        "Column that is neither grouped nor aggregated"
    }
    fn description(&self) -> &'static str {
        "With `ONLY_FULL_GROUP_BY` off, MySQL and MariaDB accept a select list column that is not in the `GROUP BY` and not inside an aggregate, and return the value of any one row of the group. Reported only when the session's `sql_mode` is known to lack `ONLY_FULL_GROUP_BY`, and not for queries with a join (the server may deduce the column from a key)."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn applies_to(&self, dialect: Dialect) -> bool {
        is_mysql(dialect)
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        if c.analysis.only_full_group_by() != Some(false) {
            return;
        }
        ungrouped_columns(c, true, |text, at| {
            out.push(
                Finding::new(
                    self.id(),
                    at,
                    format!(
                        "{text} is neither grouped nor aggregated; the server returns the value of any one row of each group."
                    ),
                    Severity::Warning,
                )
                .fix(FixId::AddToGroupBy),
            );
        });
    }
    fn fixture_dialect(&self) -> Dialect {
        Dialect::MySql(MySqlSyntax::default())
    }
    fn fixture_context(&self) -> FileContext {
        FileContext {
            sql_mode: Some("STRICT_TRANS_TABLES,NO_ENGINE_SUBSTITUTION".into()),
            name_rules: Some(saveslot_core::NameRules {
                lower_case_table_names: 1,
                default_schema: Some("public".into()),
            }),
            ..FileContext::default()
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT user_id, status, count(*) FROM orders GROUP BY user_id",
            "SELECT status, count(*) FROM orders",
            "SELECT o.user_id, o.status FROM orders o GROUP BY o.user_id",
            "SELECT email, count(*) FROM users GROUP BY name",
            "SELECT user_id, sum(total), placed_at FROM orders GROUP BY 1",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT user_id, count(*) FROM orders GROUP BY user_id",
            "SELECT count(*) FROM orders",
            "SELECT status, count(*) FROM orders GROUP BY 1",
            "SELECT u.id, u.email, count(*) FROM users u GROUP BY u.id",
            "SELECT user_id AS u, count(*) FROM orders GROUP BY u",
            "SELECT * FROM orders",
            // A join: the server may deduce `u.name` from the key, so nothing is said.
            "SELECT u.name, count(*) FROM users u JOIN orders o ON o.user_id = u.id GROUP BY o.user_id",
        ]
    }
}

// ---- unsupported-syntax-for-version -------------------------------------------------------------

pub(super) struct UnsupportedSyntaxForVersion;

type Version = (u32, u32, u32);

/// A feature and the first version of each flavour that has it (`None`: no version has it).
struct Feature {
    what: &'static str,
    mysql: Version,
    mariadb: Option<Version>,
}

const LATERAL: Feature = Feature {
    what: "LATERAL",
    mysql: (8, 0, 14),
    // MariaDB has no LATERAL: the parser reports it, so there is nothing to add here.
    mariadb: None,
};
const WINDOW: Feature = Feature {
    what: "Window functions",
    mysql: (8, 0, 0),
    mariadb: Some((10, 2, 0)),
};
const CTE: Feature = Feature {
    what: "WITH (common table expressions)",
    mysql: (8, 0, 0),
    mariadb: Some((10, 2, 1)),
};
const CHECK: Feature = Feature {
    what: "CHECK constraints (they are parsed, not enforced, before)",
    mysql: (8, 0, 16),
    mariadb: Some((10, 2, 1)),
};
const INVISIBLE: Feature = Feature {
    what: "INVISIBLE columns",
    mysql: (8, 0, 23),
    mariadb: Some((10, 3, 3)),
};

/// `(mariadb, (major, minor, patch))` from the dialect's version, or the context's `(major,
/// minor)` when the dialect carries none.
fn server(c: &Check<'_>) -> Option<(bool, Version)> {
    let Dialect::MySql(m) = c.dialect() else {
        return None;
    };
    let triple = if m.version != 0 {
        (m.version / 10_000, m.version / 100 % 100, m.version % 100)
    } else {
        let (major, minor) = c.analysis.server_version()?;
        (major, minor, 0)
    };
    Some((m.mariadb, triple))
}

/// What may follow a modifier word in a column definition (as opposed to a type, which means the
/// word was a column's name).
fn ends_modifier(next: Option<&str>) -> bool {
    matches!(
        next,
        None | Some(
            "," | ")"
                | ";"
                | "comment"
                | "after"
                | "first"
                | "default"
                | "not"
                | "null"
                | "collate"
                | "unique"
                | "primary"
                | "key"
                | "references"
                | "check"
                | "generated"
                | "as"
        )
    )
}

impl Inspection for UnsupportedSyntaxForVersion {
    fn id(&self) -> &'static str {
        "unsupported-syntax-for-version"
    }
    fn title(&self) -> &'static str {
        "MySQL or MariaDB syntax newer than the connected server"
    }
    fn description(&self) -> &'static str {
        "The statement uses a feature the connected server's version does not have or does not enforce yet: `LATERAL` before MySQL 8.0.14, window functions and `WITH` before MySQL 8.0 and MariaDB 10.2, `CHECK` constraints before MySQL 8.0.16 and MariaDB 10.2.1 (they are accepted and ignored), `INVISIBLE` columns before MySQL 8.0.23 and MariaDB 10.3.3. Nothing is reported while the server version is unknown. `RETURNING` on MySQL is a syntax error."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn applies_to(&self, dialect: Dialect) -> bool {
        is_mysql(dialect)
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        let Some((mariadb, have)) = server(c) else {
            return;
        };
        let mut report = |feature: &Feature, at: std::ops::Range<usize>| {
            let needs = if mariadb {
                feature.mariadb
            } else {
                Some(feature.mysql)
            };
            if let Some(needs) = needs
                && have < needs
            {
                let flavour = if mariadb { "MariaDB" } else { "MySQL" };
                out.push(Finding::new(
                    self.id(),
                    at,
                    format!(
                        "{} needs {flavour} {}.{}.{} or newer; the server is {}.{}.{}.",
                        feature.what, needs.0, needs.1, needs.2, have.0, have.1, have.2
                    ),
                    Severity::Warning,
                ));
            }
        };
        let ddl = matches!(
            c.node.kind(),
            SyntaxKind::CREATE_STMT | SyntaxKind::ALTER_STMT
        );
        for n in c.node.descendants() {
            match n.kind() {
                SyntaxKind::OVER_CLAUSE => report(&WINDOW, super::util::range(&n)),
                SyntaxKind::WITH_CLAUSE => report(&CTE, super::util::range(&n)),
                _ => {}
            }
        }
        let tokens: Vec<_> = non_trivia_tokens(&c.node).collect();
        for (i, t) in tokens.iter().enumerate() {
            if t.kind() != SyntaxKind::WORD {
                continue;
            }
            let word = t.text().to_ascii_lowercase();
            let lower =
                |k: Option<&saveslot_sql::SyntaxToken>| k.map(|t| t.text().to_ascii_lowercase());
            let next = lower(tokens.get(i + 1));
            let prev = i.checked_sub(1).and_then(|p| tokens.get(p));
            if prev.is_some_and(|p| p.text() == ".") {
                continue;
            }
            let at = usize::from(t.text_range().start())..usize::from(t.text_range().end());
            match word.as_str() {
                "lateral" if next.as_deref() == Some("(") => report(&LATERAL, at),
                "check" if ddl && next.as_deref() == Some("(") => report(&CHECK, at),
                "invisible" if ddl && i > 0 && ends_modifier(next.as_deref()) => {
                    report(&INVISIBLE, at);
                }
                _ => {}
            }
        }
    }
    fn fixture_dialect(&self) -> Dialect {
        mysql_8_0_13()
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users u, LATERAL (SELECT 1 AS x FROM orders o WHERE o.user_id = u.id) d",
            "SELECT * FROM users u JOIN LATERAL (SELECT 1 AS x FROM orders o WHERE o.user_id = u.id) d ON true",
            "CREATE TABLE t (a int, CHECK (a > 0))",
            "CREATE TABLE t (a int CHECK (a > 0))",
            "ALTER TABLE users ADD CONSTRAINT c CHECK (id > 0)",
            "ALTER TABLE users ADD COLUMN note text INVISIBLE",
            "CREATE TABLE t (a int, b int INVISIBLE)",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT 1",
            "SELECT id FROM users WHERE id = 1",
            "CREATE TABLE t (a int)",
            "INSERT INTO users (id) VALUES (1) ON DUPLICATE KEY UPDATE id = 1",
            "CHECK TABLE users",
            // A column that is called `invisible`.
            "ALTER TABLE users ADD COLUMN invisible int",
            "CREATE TABLE t (invisible int, check_flag int)",
            // Fine on 8.0.13.
            "WITH w AS (SELECT 1 AS a) SELECT * FROM w",
            "SELECT id, row_number() OVER (ORDER BY id) FROM users",
        ]
    }
}

#[cfg(test)]
mod tests {
    use saveslot_sql::{Dialect, MySqlSyntax};

    use super::super::tests::analyse_with;
    use super::super::{InspectionProfile, Setting, inspect, registry};
    use crate::FileContext;

    fn found(sql: &str, mariadb: bool, version: u32, context: FileContext) -> Vec<String> {
        let dialect = Dialect::MySql(MySqlSyntax {
            mariadb,
            version,
            ..MySqlSyntax::default()
        });
        let profile = registry()
            .iter()
            .fold(InspectionProfile::default(), |p, i| {
                p.with(i.id(), Setting::Level(i.default_severity()))
            });
        inspect(&analyse_with(dialect, sql, context), &profile)
            .into_iter()
            .filter(|f| f.inspection == "unsupported-syntax-for-version")
            .map(|f| f.message)
            .collect()
    }

    #[test]
    fn windows_and_with_need_mysql_8_and_mariadb_10_2() {
        let window = "SELECT id, row_number() OVER (ORDER BY id) FROM users";
        let with = "WITH w AS (SELECT 1 AS a) SELECT * FROM w";
        let none = FileContext::default;
        assert_eq!(found(window, false, 50744, none()).len(), 1);
        assert_eq!(found(with, false, 50744, none()).len(), 1);
        assert!(found(window, false, 80000, none()).is_empty());
        assert!(found(with, false, 80000, none()).is_empty());
        assert_eq!(found(window, true, 100108, none()).len(), 1);
        assert_eq!(found(with, true, 100108, none()).len(), 1);
        assert!(found(window, true, 100200, none()).is_empty());
        assert!(found(with, true, 110801, none()).is_empty());
    }

    #[test]
    fn invisible_and_check_follow_the_flavour() {
        let invisible = "ALTER TABLE users ADD COLUMN note text INVISIBLE";
        let check = "CREATE TABLE t (a int, CHECK (a > 0))";
        let none = FileContext::default;
        assert_eq!(found(invisible, false, 80022, none()).len(), 1);
        assert!(found(invisible, false, 80023, none()).is_empty());
        assert_eq!(found(invisible, true, 100202, none()).len(), 1);
        assert!(found(invisible, true, 100303, none()).is_empty());
        assert_eq!(found(check, false, 80015, none()).len(), 1);
        assert!(found(check, false, 80016, none()).is_empty());
        assert_eq!(found(check, true, 100100, none()).len(), 1);
        assert!(found(check, true, 100201, none()).is_empty());
    }

    #[test]
    fn nothing_is_said_while_the_version_is_unknown() {
        let sql = "SELECT id, row_number() OVER (ORDER BY id) FROM users";
        assert!(found(sql, false, 0, FileContext::default()).is_empty());
        // The context's version is used when the dialect has none.
        let context = FileContext {
            server_version: Some((5, 7)),
            ..FileContext::default()
        };
        assert_eq!(found(sql, false, 0, context).len(), 1);
    }

    #[test]
    fn the_group_by_inspection_follows_the_session_sql_mode() {
        let sql = "SELECT user_id, status, count(*) FROM orders GROUP BY user_id";
        let ids = |mode: Option<&str>| -> Vec<&'static str> {
            let context = FileContext {
                sql_mode: mode.map(str::to_owned),
                name_rules: Some(saveslot_core::NameRules {
                    lower_case_table_names: 1,
                    default_schema: Some("public".into()),
                }),
                ..FileContext::default()
            };
            let profile = registry()
                .iter()
                .fold(InspectionProfile::default(), |p, i| {
                    p.with(i.id(), Setting::Level(i.default_severity()))
                });
            inspect(
                &analyse_with(Dialect::MySql(MySqlSyntax::default()), sql, context),
                &profile,
            )
            .iter()
            .map(|f| f.inspection)
            .filter(|id| matches!(*id, "non-aggregated-column" | "group-by-missing"))
            .collect()
        };
        assert_eq!(ids(Some("STRICT_TRANS_TABLES")), ["non-aggregated-column"]);
        // The server rejects it itself; no second opinion, and none while the mode is unknown.
        assert!(ids(Some("ONLY_FULL_GROUP_BY,STRICT_TRANS_TABLES")).is_empty());
        assert!(ids(Some("ANSI")).is_empty());
        assert!(ids(None).is_empty());
    }
}
