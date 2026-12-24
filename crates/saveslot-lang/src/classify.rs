//! What a statement does to the database, decided from the text alone. The guard rails (11f) read
//! this before anything is sent to the server.
//!
//! Function calls are not analysed: `SELECT my_function()` is a read even when the function
//! writes. A statement the grammar does not cover is [`StatementClass::Unknown`], which callers
//! must treat as a write.

use std::ops::Range;

use saveslot_sql::ast::{AstNode, Statement, WhereClause};
use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode, SyntaxToken};

use crate::names::Name;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementClass {
    /// Returns rows or describes something; changes nothing.
    Read,
    /// Changes rows. `bounded` is false for an `UPDATE` or `DELETE` without a `WHERE` (or with a
    /// constant-true one), and for `TRUNCATE`: they touch every row.
    Write {
        bounded: bool,
    },
    /// Changes the schema, privileges or other objects (also maintenance such as `VACUUM`).
    Ddl,
    Transaction,
    /// Changes the session: `SET`, `PRAGMA`, `ATTACH`, a psql variable.
    Session,
    /// Not understood. Counts as a write.
    Unknown,
}

impl StatementClass {
    /// Might the statement change data or schema? True for `Unknown`.
    pub fn may_write(self) -> bool {
        matches!(
            self,
            StatementClass::Write { .. } | StatementClass::Ddl | StatementClass::Unknown
        )
    }
}

/// A relation or object a statement acts on, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationName {
    pub schema: Option<Name>,
    pub name: Name,
    pub range: Range<usize>,
}

pub(crate) fn tokens_range(first: &SyntaxToken, last: &SyntaxToken) -> Range<usize> {
    usize::from(first.text_range().start())..usize::from(last.text_range().end())
}

pub(crate) fn node_range(node: &SyntaxNode) -> Range<usize> {
    let r = node.text_range();
    usize::from(r.start())..usize::from(r.end())
}

/// The class of `statement` and the relations it acts on.
pub fn classify(statement: &Statement, dialect: Dialect) -> (StatementClass, Vec<RelationName>) {
    let mut targets = relation_names(statement);
    let class = match statement {
        Statement::Select(s) => {
            let mut class = if s
                .syntax()
                .descendants()
                .any(|n| n.kind() == SyntaxKind::INTO_CLAUSE)
            {
                StatementClass::Ddl
            } else {
                StatementClass::Read
            };
            // `WITH d AS (DELETE … RETURNING *) SELECT …` writes: the worst inner statement counts.
            for inner in s
                .syntax()
                .descendants()
                .skip(1)
                .filter(|n| {
                    matches!(
                        n.kind(),
                        SyntaxKind::INSERT_STMT
                            | SyntaxKind::UPDATE_STMT
                            | SyntaxKind::DELETE_STMT
                            | SyntaxKind::MERGE_STMT
                    )
                })
                .filter_map(Statement::cast)
            {
                let (inner_class, inner_targets) = classify(&inner, dialect);
                class = worse(class, inner_class);
                targets.extend(inner_targets);
            }
            class
        }
        Statement::Insert(_) | Statement::Merge(_) => StatementClass::Write { bounded: true },
        Statement::Update(u) => write_with_where(u.where_clause(), dialect),
        Statement::Delete(d) => write_with_where(d.where_clause(), dialect),
        Statement::Truncate(_) => StatementClass::Write { bounded: false },
        Statement::Create(_)
        | Statement::Alter(_)
        | Statement::Drop(_)
        | Statement::Comment(_)
        | Statement::Grant(_)
        | Statement::Backup(_)
        | Statement::Restore(_) => StatementClass::Ddl,
        Statement::Tx(_) => StatementClass::Transaction,
        Statement::Set(_) | Statement::Show(_) | Statement::Pragma(_) | Statement::Attach(_) => {
            StatementClass::Session
        }
        Statement::Meta(node) => meta_class(node),
        Statement::Opaque(node) => opaque_class(node),
    };
    (class, targets)
}

/// The more dangerous of two classes a single statement can combine (a query and the writes in
/// its `WITH`).
fn worse(a: StatementClass, b: StatementClass) -> StatementClass {
    fn rank(c: StatementClass) -> u8 {
        match c {
            StatementClass::Write { bounded: true } => 1,
            StatementClass::Write { bounded: false } => 2,
            StatementClass::Ddl => 3,
            _ => 0,
        }
    }
    if rank(b) > rank(a) { b } else { a }
}

fn write_with_where(clause: Option<WhereClause>, dialect: Dialect) -> StatementClass {
    let bounded = match clause {
        None => false,
        Some(w) => match w.condition() {
            // `WHERE CURRENT OF cursor` names one row.
            None => true,
            Some(cond) => const_bool(&cond, dialect) != Some(true),
        },
    };
    StatementClass::Write { bounded }
}

/// The truth value of an expression that does not depend on any row, when it can be told from the
/// text: `true`, `1 = 1`, `not false`, `a = a`. `col = col` counts as true: it excludes only
/// NULLs, which is no bound.
pub(crate) fn const_bool(node: &SyntaxNode, dialect: Dialect) -> Option<bool> {
    const_bool_at(node, dialect, 0)
}

fn const_bool_at(node: &SyntaxNode, dialect: Dialect, depth: u32) -> Option<bool> {
    if depth > 64 {
        return None;
    }
    match node.kind() {
        SyntaxKind::PAREN_EXPR => const_bool_at(&node.children().next()?, dialect, depth + 1),
        SyntaxKind::LITERAL => {
            let tok = first_token(node)?;
            let text = tok.text().to_ascii_lowercase();
            match tok.kind() {
                SyntaxKind::WORD => match text.as_str() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                },
                // SQLite takes a number as a condition; PostgreSQL rejects it.
                SyntaxKind::NUMBER if dialect == Dialect::Sqlite => {
                    text.parse::<f64>().ok().map(|n| n != 0.0)
                }
                _ => None,
            }
        }
        SyntaxKind::PREFIX_EXPR => {
            let op = first_token(node)?;
            if op.text().eq_ignore_ascii_case("not") {
                const_bool_at(&node.children().next()?, dialect, depth + 1).map(|b| !b)
            } else {
                None
            }
        }
        SyntaxKind::BIN_EXPR => {
            let mut sides = node.children();
            let (l, r) = (sides.next()?, sides.next()?);
            let op = operator_of(node)?.to_ascii_lowercase();
            match op.as_str() {
                "and" => {
                    let (a, b) = (
                        const_bool_at(&l, dialect, depth + 1),
                        const_bool_at(&r, dialect, depth + 1),
                    );
                    match (a, b) {
                        (Some(false), _) | (_, Some(false)) => Some(false),
                        (Some(true), Some(true)) => Some(true),
                        _ => None,
                    }
                }
                "or" => {
                    let (a, b) = (
                        const_bool_at(&l, dialect, depth + 1),
                        const_bool_at(&r, dialect, depth + 1),
                    );
                    match (a, b) {
                        (Some(true), _) | (_, Some(true)) => Some(true),
                        (Some(false), Some(false)) => Some(false),
                        _ => None,
                    }
                }
                "=" | "<=" | ">=" | "==" => same_operand(&l, &r).then_some(true),
                "<>" | "!=" | "<" | ">" => same_operand(&l, &r).then_some(false),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Two operands that are the same constant or the same column, compared as written.
fn same_operand(l: &SyntaxNode, r: &SyntaxNode) -> bool {
    matches!(l.kind(), SyntaxKind::LITERAL | SyntaxKind::COLUMN_REF)
        && l.kind() == r.kind()
        && l.text()
            .to_string()
            .eq_ignore_ascii_case(&r.text().to_string())
}

pub(crate) fn first_token(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| !SyntaxKind::is_trivia(t.kind()))
}

/// The operator token of a binary expression: a symbol, or `and` / `or`.
pub(crate) fn operator_of(node: &SyntaxNode) -> Option<String> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| matches!(t.kind(), SyntaxKind::OPERATOR | SyntaxKind::WORD))
        .map(|t| t.text().to_owned())
}

fn meta_class(node: &SyntaxNode) -> StatementClass {
    let text = node.text().to_string();
    let command = text.split_whitespace().next().unwrap_or("");
    match command {
        "\\set" | "\\unset" | "\\echo" | "\\qecho" | "\\warn" | "\\timing" | "\\pset" | "\\x"
        | "\\encoding" | "\\prompt" | "\\c" | "\\connect" | "\\conninfo" | "\\t" | "\\a"
        | "\\f" | "\\H" | "\\unsetenv" | "\\setenv" => StatementClass::Session,
        // MySQL's client command; it never reaches the server.
        c if c.eq_ignore_ascii_case("delimiter") => StatementClass::Session,
        _ => StatementClass::Unknown,
    }
}

fn opaque_class(node: &SyntaxNode) -> StatementClass {
    let words: Vec<String> = node
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == SyntaxKind::WORD)
        .map(|t| t.text().to_ascii_lowercase())
        .collect();
    match words.first().map(String::as_str) {
        // `EXPLAIN ANALYZE` runs the statement it explains.
        Some("explain") => {
            if words.iter().any(|w| w == "analyze" || w == "analyse") {
                StatementClass::Unknown
            } else {
                StatementClass::Read
            }
        }
        Some(
            "vacuum" | "analyze" | "analyse" | "reindex" | "cluster" | "refresh" | "checkpoint"
            | "security" | "import" | "reassign",
        ) => StatementClass::Ddl,
        // MySQL's `LOAD DATA` and `LOAD XML` insert rows; PostgreSQL's `LOAD 'library'` does not.
        Some("load") if matches!(words.get(1).map(String::as_str), Some("data" | "xml")) => {
            StatementClass::Write { bounded: true }
        }
        Some(
            "listen" | "unlisten" | "notify" | "discard" | "deallocate" | "close" | "declare"
            | "fetch" | "move" | "lock" | "load" | "detach",
        ) => StatementClass::Session,
        _ => StatementClass::Unknown,
    }
}

fn relation_names(statement: &Statement) -> Vec<RelationName> {
    statement
        .targets()
        .iter()
        .filter_map(|t| {
            let parts = t.parts();
            let last = parts.last()?;
            let schema = parts
                .len()
                .checked_sub(2)
                .and_then(|i| parts.get(i))
                .map(Name::from_token);
            Some(RelationName {
                schema,
                name: Name::from_token(last),
                range: tokens_range(parts.first()?, last),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use saveslot_sql::parse;

    use super::*;

    fn class_of(sql: &str, dialect: Dialect) -> (StatementClass, Vec<String>) {
        let root = parse(sql, dialect).syntax();
        let stmt = root
            .children()
            .find_map(Statement::cast)
            .expect("a statement");
        let (class, targets) = classify(&stmt, dialect);
        (
            class,
            targets
                .iter()
                .map(|t| match &t.schema {
                    Some(s) => format!("{}.{}", s.text, t.name.text),
                    None => t.name.text.clone(),
                })
                .collect(),
        )
    }

    fn pg(sql: &str) -> StatementClass {
        class_of(sql, Dialect::Postgres).0
    }

    #[test]
    fn statements_fall_into_classes() {
        use StatementClass::*;
        for (sql, want) in [
            ("select 1", Read),
            ("with a as (select 1) select * from a", Read),
            ("values (1)", Read),
            ("select * into backup from t", Ddl),
            ("select * from t for update", Read),
            (
                "with d as (delete from t returning *) select * from d",
                Write { bounded: false },
            ),
            (
                "with d as (delete from t where id = 1 returning *) select * from d",
                Write { bounded: true },
            ),
            ("with d as (select 1) select * from d", Read),
            ("delete from t where true", Write { bounded: false }),
            ("insert into t values (1)", Write { bounded: true }),
            ("insert into t select * from u", Write { bounded: true }),
            ("update t set a = 1 where id = 3", Write { bounded: true }),
            ("update t set a = 1", Write { bounded: false }),
            ("update t set a = 1 where true", Write { bounded: false }),
            ("update t set a = 1 where 1 = 1", Write { bounded: false }),
            ("update t set a = 1 where (1 = 1)", Write { bounded: false }),
            (
                "update t set a = 1 where not false",
                Write { bounded: false },
            ),
            ("update t set a = 1 where id = id", Write { bounded: false }),
            (
                "update t set a = 1 where a = 1 or true",
                Write { bounded: false },
            ),
            (
                "update t set a = 1 where a = 1 and true",
                Write { bounded: true },
            ),
            (
                "update t set a = 1 where a = 1 or b = 2",
                Write { bounded: true },
            ),
            ("update t set a = 1 where 1 = 2", Write { bounded: true }),
            (
                "update t set a = 1 where current of c",
                Write { bounded: true },
            ),
            ("delete from t", Write { bounded: false }),
            (
                "delete from t using u where t.id = u.id",
                Write { bounded: true },
            ),
            (
                "delete from t where id in (select id from u)",
                Write { bounded: true },
            ),
            ("truncate t", Write { bounded: false }),
            ("create table t (a int)", Ddl),
            ("alter table t add column b int", Ddl),
            ("drop table t", Ddl),
            ("comment on table t is 'x'", Ddl),
            ("grant select on t to bob", Ddl),
            ("begin", Transaction),
            ("commit", Transaction),
            ("rollback to savepoint a", Transaction),
            ("set search_path = a", Session),
            ("show all", Session),
            ("explain select 1", Read),
            ("explain analyze delete from t", Unknown),
            ("vacuum t", Ddl),
            ("listen ch", Session),
            ("call p()", Unknown),
            ("do $$ begin end $$", Unknown),
            ("copy t from stdin", Unknown),
            ("frobnicate the widgets", Unknown),
            ("\\set x 1", Session),
            ("\\gexec", Unknown),
        ] {
            assert_eq!(pg(sql), want, "{sql}");
        }
    }

    #[test]
    fn sqlite_numbers_are_conditions() {
        let lite = |sql| class_of(sql, Dialect::Sqlite).0;
        assert_eq!(
            lite("delete from t where 1"),
            StatementClass::Write { bounded: false }
        );
        assert_eq!(
            lite("delete from t where 0"),
            StatementClass::Write { bounded: true }
        );
        assert_eq!(lite("pragma user_version = 3"), StatementClass::Session);
        assert_eq!(lite("attach 'x.db' as x"), StatementClass::Session);
        assert_eq!(
            lite("replace into t values (1)"),
            StatementClass::Write { bounded: true }
        );
    }

    #[test]
    fn the_target_relations_are_exposed() {
        let t = |sql| class_of(sql, Dialect::Postgres).1;
        assert_eq!(t("insert into s.t values (1)"), ["s.t"]);
        assert_eq!(t("update t set a = 1"), ["t"]);
        assert_eq!(t("delete from \"My T\" where a"), ["My T"]);
        assert_eq!(t("truncate a, s.b"), ["a", "s.b"]);
        assert_eq!(t("drop table if exists a, b"), ["a", "b"]);
        assert_eq!(t("create index i on s.t (a)").len(), 2);
        assert!(t("select * from t").is_empty());
    }

    #[test]
    fn unknown_counts_as_a_write() {
        assert!(StatementClass::Unknown.may_write());
        assert!(StatementClass::Ddl.may_write());
        assert!(!StatementClass::Read.may_write());
        assert!(!StatementClass::Session.may_write());
    }
}
