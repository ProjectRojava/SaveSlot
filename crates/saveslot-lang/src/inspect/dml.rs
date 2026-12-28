//! Inspections about what a statement writes or says: unbounded writes, comparisons with NULL,
//! `SELECT *` in views, syntax the server does not have.

use saveslot_sql::ast::{AstNode, CreateStmt, InsertStmt, OnConflictClause, WhereClause};
use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode};

use super::util::{child_nodes, has_word, is_null_literal, non_trivia_tokens, operands, range};
use super::{Check, Finding, FixId, Inspection};
use crate::Severity;
use crate::classify::{const_bool, operator_of};

pub(super) struct DeleteWithoutWhere;

impl Inspection for DeleteWithoutWhere {
    fn id(&self) -> &'static str {
        "delete-without-where"
    }
    fn title(&self) -> &'static str {
        "UPDATE or DELETE that affects every row"
    }
    fn description(&self) -> &'static str {
        "An UPDATE or DELETE with no WHERE clause, or with one that is always true (`WHERE 1 = 1`), changes every row of the table. On a connection tagged production this is an error; the guard rails block it as well."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        for n in c
            .node
            .descendants()
            .filter(|n| matches!(n.kind(), SyntaxKind::UPDATE_STMT | SyntaxKind::DELETE_STMT))
        {
            let verb = if n.kind() == SyntaxKind::UPDATE_STMT {
                "UPDATE"
            } else {
                "DELETE"
            };
            let clause = n.children().find(|c| c.kind() == SyntaxKind::WHERE_CLAUSE);
            let always_true = clause
                .as_ref()
                .and_then(|w| WhereClause::cast(w.clone()))
                .and_then(|w| w.condition())
                .is_some_and(|cond| const_bool(&cond, c.dialect()) == Some(true));
            if clause.is_some() && !always_true {
                continue;
            }
            let target = n.children().find(|t| t.kind() == SyntaxKind::TARGET_REF);
            let name = target
                .as_ref()
                .map(|t| t.text().to_string())
                .unwrap_or_else(|| "the table".into());
            let span = range(&n).start..target.as_ref().map_or(range(&n).end, |t| range(t).end);
            let severity = if c.production() {
                Severity::Error
            } else {
                Severity::Warning
            };
            let (message, fix) = if clause.is_none() {
                (
                    format!("This {verb} has no WHERE clause, so it changes every row of {name}."),
                    Some(FixId::AddWhereStub),
                )
            } else {
                (
                    format!(
                        "The WHERE clause is always true, so this {verb} changes every row of {name}."
                    ),
                    None,
                )
            };
            let mut finding = Finding::new(self.id(), span, message, severity);
            if let Some(fix) = fix {
                finding = finding.fix(fix);
            }
            out.push(finding);
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "DELETE FROM users",
            "UPDATE users SET name = 'x'",
            "DELETE FROM orders WHERE 1 = 1",
            "UPDATE orders SET status = 'paid' WHERE true",
            "WITH d AS (DELETE FROM users RETURNING id) SELECT * FROM d",
            "DELETE FROM order_items oi",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "DELETE FROM users WHERE id = 1",
            "UPDATE users SET name = 'x' WHERE id = 1",
            "DELETE FROM orders WHERE status = 'void' AND total = 0",
            "UPDATE orders SET status = 'paid' WHERE user_id IN (SELECT id FROM users)",
            "SELECT * FROM users",
            "INSERT INTO users (id) VALUES (1)",
        ]
    }
}

pub(super) struct NullComparison;

impl Inspection for NullComparison {
    fn id(&self) -> &'static str {
        "null-comparison"
    }
    fn title(&self) -> &'static str {
        "Comparison with NULL using = or <>"
    }
    fn description(&self) -> &'static str {
        "`x = NULL` and `x <> NULL` are never true, so the condition matches no rows. Use `IS NULL` or `IS NOT NULL`."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        for n in c
            .node
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::BIN_EXPR)
        {
            let Some(op) = operator_of(&n) else { continue };
            let Some((l, r)) = operands(&n) else { continue };
            let equal = match op.as_str() {
                "=" | "==" => true,
                "<>" | "!=" => false,
                _ => continue,
            };
            if !(is_null_literal(&l) || is_null_literal(&r))
                || (is_null_literal(&l) && is_null_literal(&r))
            {
                continue;
            }
            let (written, better) = if equal {
                ("= NULL", "IS NULL")
            } else {
                ("<> NULL", "IS NOT NULL")
            };
            out.push(
                Finding::new(
                    self.id(),
                    range(&n),
                    format!("`{written}` is never true. Use {better}."),
                    Severity::Warning,
                )
                .fix(FixId::ReplaceNullComparison),
            );
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users WHERE email = NULL",
            "SELECT * FROM users WHERE email <> NULL",
            "SELECT * FROM users WHERE NULL = name",
            "DELETE FROM users WHERE name != NULL",
            "SELECT * FROM users u JOIN orders o ON o.user_id = NULL",
            "SELECT * FROM orders WHERE status = null AND total > 1",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users WHERE email IS NULL",
            "SELECT * FROM users WHERE email IS NOT NULL",
            "UPDATE users SET name = NULL WHERE id = 1",
            "INSERT INTO users (id, name) VALUES (1, NULL)",
            "SELECT * FROM users WHERE name = 'null'",
            "SELECT * FROM users WHERE email IS DISTINCT FROM name",
        ]
    }
}

pub(super) struct SelectStarInView;

fn has_star_item(select: &SyntaxNode) -> Option<SyntaxNode> {
    let core = select
        .children()
        .find(|c| c.kind() == SyntaxKind::SELECT_CORE)?;
    let clause = core
        .children()
        .find(|c| c.kind() == SyntaxKind::SELECT_CLAUSE)?;
    clause
        .children()
        .filter(|i| i.kind() == SyntaxKind::SELECT_ITEM)
        .find_map(|item| {
            let e = child_nodes(&item).into_iter().next()?;
            let star = e.kind() == SyntaxKind::STAR_EXPR
                || (e.kind() == SyntaxKind::COLUMN_REF
                    && non_trivia_tokens(&e)
                        .last()
                        .is_some_and(|t| t.text() == "*"));
            star.then_some(item)
        })
}

impl Inspection for SelectStarInView {
    fn id(&self) -> &'static str {
        "select-star-in-view"
    }
    fn title(&self) -> &'static str {
        "SELECT * in a view or INSERT … SELECT"
    }
    fn description(&self) -> &'static str {
        "A view defined with `SELECT *` keeps the columns the table had when it was created, and `INSERT … SELECT *` breaks silently when a column is added or reordered. List the columns."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        let select = if let Some(create) = CreateStmt::cast(c.node.clone()) {
            let is_view = create
                .object_kind()
                .is_some_and(|k| k.to_ascii_lowercase().contains("view"));
            if !is_view {
                return;
            }
            create.query()
        } else if let Some(insert) = InsertStmt::cast(c.node.clone()) {
            insert.source()
        } else {
            None
        };
        let Some(select) = select else { return };
        if let Some(item) = has_star_item(select.syntax()) {
            let what = if c.node.kind() == SyntaxKind::INSERT_STMT {
                "INSERT … SELECT *"
            } else {
                "A view defined with SELECT *"
            };
            out.push(Finding::new(
                self.id(),
                range(&item),
                format!(
                    "{what} depends on the column order of its source. List the columns instead."
                ),
                Severity::Warning,
            ));
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "CREATE VIEW v AS SELECT * FROM users",
            "CREATE OR REPLACE VIEW v AS SELECT u.* FROM users u",
            "CREATE MATERIALIZED VIEW v AS SELECT * FROM orders",
            "INSERT INTO users SELECT * FROM users",
            "INSERT INTO audit.log SELECT * FROM audit.log WHERE id > 1",
            "CREATE VIEW v AS SELECT *, 1 AS one FROM users",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "CREATE VIEW v AS SELECT id, email FROM users",
            "SELECT * FROM users",
            "INSERT INTO users (id) SELECT id FROM users",
            "CREATE VIEW v AS SELECT count(*) FROM users",
            "CREATE TABLE t AS SELECT * FROM users",
            "INSERT INTO users (id, email, name, created_at) VALUES (1, 'a', 'b', now())",
        ]
    }
}

pub(super) struct UnsupportedSyntax;

/// Syntax a version of an engine does not have yet.
struct Needs {
    dialect: Dialect,
    version: (u32, u32),
    what: &'static str,
    engine: &'static str,
}

const MERGE: Needs = Needs {
    dialect: Dialect::Postgres,
    version: (15, 0),
    what: "MERGE",
    engine: "PostgreSQL",
};
const NULLS_NOT_DISTINCT: Needs = Needs {
    dialect: Dialect::Postgres,
    version: (15, 0),
    what: "NULLS NOT DISTINCT",
    engine: "PostgreSQL",
};
const ANY_VALUE: Needs = Needs {
    dialect: Dialect::Postgres,
    version: (16, 0),
    what: "any_value()",
    engine: "PostgreSQL",
};
const ON_CONFLICT_SELECT: Needs = Needs {
    dialect: Dialect::Postgres,
    version: (19, 0),
    what: "ON CONFLICT DO SELECT",
    engine: "PostgreSQL",
};
const NULL_TREATMENT: Needs = Needs {
    dialect: Dialect::Postgres,
    version: (19, 0),
    what: "IGNORE NULLS and RESPECT NULLS",
    engine: "PostgreSQL",
};
const UPSERT: Needs = Needs {
    dialect: Dialect::Sqlite,
    version: (3, 24),
    what: "ON CONFLICT DO UPDATE",
    engine: "SQLite",
};
const RETURNING: Needs = Needs {
    dialect: Dialect::Sqlite,
    version: (3, 35),
    what: "RETURNING",
    engine: "SQLite",
};
const RIGHT_JOIN: Needs = Needs {
    dialect: Dialect::Sqlite,
    version: (3, 39),
    what: "RIGHT and FULL joins",
    engine: "SQLite",
};

impl Inspection for UnsupportedSyntax {
    fn id(&self) -> &'static str {
        "unsupported-syntax"
    }
    fn title(&self) -> &'static str {
        "Syntax the connected server version does not have"
    }
    fn description(&self) -> &'static str {
        "The statement uses a feature that was added in a later version than the one the connection reports (for example MERGE before PostgreSQL 15, or RETURNING before SQLite 3.35). Nothing is reported while the server version is unknown."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn applies_to(&self, dialect: Dialect) -> bool {
        // MySQL and MariaDB have `unsupported-syntax-for-version`.
        matches!(dialect, Dialect::Postgres | Dialect::Sqlite)
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        let Some(have) = c.analysis.server_version() else {
            return;
        };
        let mut report = |needs: &Needs, at: std::ops::Range<usize>| {
            if needs.dialect == c.dialect() && have < needs.version {
                let (major, minor) = needs.version;
                let wanted = if minor == 0 {
                    major.to_string()
                } else {
                    format!("{major}.{minor}")
                };
                out.push(Finding::new(
                    self.id(),
                    at,
                    format!(
                        "{} needs {} {wanted} or newer; the server is {}.{}.",
                        needs.what, needs.engine, have.0, have.1
                    ),
                    Severity::Warning,
                ));
            }
        };
        for n in c.node.descendants() {
            match n.kind() {
                SyntaxKind::MERGE_STMT => report(&MERGE, range(&n)),
                SyntaxKind::ON_CONFLICT_CLAUSE
                    if OnConflictClause::cast(n.clone())
                        .is_some_and(|o| !o.set_items().is_empty()) =>
                {
                    report(&UPSERT, range(&n));
                }
                SyntaxKind::ON_CONFLICT_CLAUSE if has_word(&n, "select") => {
                    report(&ON_CONFLICT_SELECT, range(&n));
                }
                SyntaxKind::RETURNING_CLAUSE => report(&RETURNING, range(&n)),
                SyntaxKind::JOIN_CLAUSE if has_word(&n, "right") || has_word(&n, "full") => {
                    report(&RIGHT_JOIN, range(&n));
                }
                _ => {}
            }
        }
        // Words and word sequences the grammar has no node for.
        let tokens: Vec<_> = non_trivia_tokens(&c.node).collect();
        for (i, t) in tokens.iter().enumerate() {
            if t.kind() != SyntaxKind::WORD {
                continue;
            }
            let word = t.text().to_ascii_lowercase();
            let next = |k: usize| tokens.get(i + k).map(|t| t.text().to_ascii_lowercase());
            let at = usize::from(t.text_range().start())..usize::from(t.text_range().end());
            match word.as_str() {
                "nulls"
                    if next(1).as_deref() == Some("not")
                        && next(2).as_deref() == Some("distinct") =>
                {
                    report(&NULLS_NOT_DISTINCT, at);
                }
                "ignore" | "respect"
                    if next(1).as_deref() == Some("nulls")
                        && next(2).as_deref() == Some("over") =>
                {
                    report(&NULL_TREATMENT, at);
                }
                "any_value" if next(1).as_deref() == Some("(") => report(&ANY_VALUE, at),
                _ => {}
            }
        }
    }
    fn fixture_version(&self) -> Option<(u32, u32)> {
        Some((14, 0))
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "MERGE INTO users u USING orders o ON u.id = o.user_id WHEN MATCHED THEN DELETE",
            "CREATE UNIQUE INDEX i ON users (email) NULLS NOT DISTINCT",
            "SELECT any_value(email) FROM users",
            "ALTER TABLE users ADD CONSTRAINT u UNIQUE NULLS NOT DISTINCT (email)",
            "CREATE TABLE t (a int, UNIQUE NULLS NOT DISTINCT (a))",
            "INSERT INTO users (id) VALUES (1) ON CONFLICT (id) DO SELECT RETURNING id",
            "SELECT lag(id) IGNORE NULLS OVER (ORDER BY id) FROM users",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT 1",
            "INSERT INTO users (id) VALUES (1) ON CONFLICT DO NOTHING",
            "CREATE RULE r AS ON INSERT TO users DO SELECT 1",
            "CREATE UNIQUE INDEX i ON users (email)",
            "SELECT max(email) FROM users",
            "UPDATE users SET name = 'x' WHERE id = 1 RETURNING id",
        ]
    }
}
