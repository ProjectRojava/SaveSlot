//! What the run pipeline needs to know about one statement before it is sent: how risky it is,
//! whether a read-only connection must refuse it, and which schemas a DDL statement touches
//! (ADR-026). Built on the classification of ADR-025, and as conservative: anything not
//! understood is a write.

use saveslot_core::GuardClass;
use saveslot_sql::ast::{AstNode, Statement};
use saveslot_sql::{Dialect, SyntaxKind, parse};

use crate::classify::{RelationName, StatementClass, classify};
use crate::names::Name;

/// The verdict on one statement (or on a text that holds several: the worst counts).
#[derive(Debug, Clone, PartialEq)]
pub struct Guarded {
    pub class: StatementClass,
    pub guard: GuardClass,
    pub targets: Vec<RelationName>,
    /// Why a read-only connection must refuse it; `None` when it may run.
    pub read_only_violation: Option<String>,
    /// The statement is a transaction control statement (`BEGIN`, `COMMIT`, `ROLLBACK`, …).
    pub controls_transaction: bool,
}

fn rank(c: GuardClass) -> u8 {
    match c {
        GuardClass::Read => 0,
        GuardClass::Transaction => 1,
        GuardClass::Session => 2,
        GuardClass::WriteBounded => 3,
        GuardClass::WriteUnbounded => 4,
        GuardClass::Ddl => 5,
        GuardClass::Truncate => 6,
        GuardClass::Drop => 7,
        GuardClass::Unknown => 8,
    }
}

fn guard_class(stmt: &Statement, class: StatementClass) -> GuardClass {
    match class {
        StatementClass::Read => GuardClass::Read,
        StatementClass::Write { bounded: true } => GuardClass::WriteBounded,
        StatementClass::Write { bounded: false } if matches!(stmt, Statement::Truncate(_)) => {
            GuardClass::Truncate
        }
        StatementClass::Write { bounded: false } => GuardClass::WriteUnbounded,
        StatementClass::Ddl if matches!(stmt, Statement::Drop(_)) => GuardClass::Drop,
        StatementClass::Ddl => GuardClass::Ddl,
        StatementClass::Transaction => GuardClass::Transaction,
        StatementClass::Session => GuardClass::Session,
        StatementClass::Unknown => GuardClass::Unknown,
    }
}

/// Settings a read-only connection may change: they do not make writes possible.
const SAFE_SETTINGS: [&str; 16] = [
    "search_path",
    "timezone",
    "time",
    "statement_timeout",
    "lock_timeout",
    "idle_in_transaction_session_timeout",
    "application_name",
    "datestyle",
    "intervalstyle",
    "extra_float_digits",
    "client_encoding",
    "standard_conforming_strings",
    "bytea_output",
    "client_min_messages",
    "lc_messages",
    "lc_time",
];

fn read_only_violation(stmt: &Statement, guard: GuardClass) -> Option<String> {
    let refuse = |what: &str| {
        Some(format!(
            "This connection is read-only: the statement {what}."
        ))
    };
    match guard {
        GuardClass::Read => None,
        GuardClass::Transaction => {
            // `BEGIN READ WRITE` would lift the session's read-only default.
            let text = stmt.syntax().text().to_string().to_ascii_lowercase();
            let words: Vec<&str> = text.split_whitespace().collect();
            words.windows(2).any(|w| w == ["read", "write"]).then(|| {
                "This connection is read-only: it cannot start a read-write transaction.".to_owned()
            })
        }
        GuardClass::Session => match stmt {
            Statement::Show(_) | Statement::Meta(_) => None,
            Statement::Set(s) => {
                let name = s
                    .name_parts()
                    .first()
                    .map(|t| t.text().to_ascii_lowercase())
                    .unwrap_or_default();
                (!SAFE_SETTINGS.contains(&name.as_str()) && !name.starts_with("lc_"))
                    .then(|| {
                        format!(
                            "This connection is read-only: it cannot change the setting {name}, which could allow writes."
                        )
                    })
            }
            Statement::Pragma(p) => {
                // `PRAGMA name` reads; `PRAGMA name = x` and `PRAGMA name(x)` may write.
                let text = p.syntax().text().to_string();
                (text.contains('=') || text.contains('(')).then(|| {
                    "This connection is read-only: the PRAGMA may change the database.".to_owned()
                })
            }
            _ => refuse("changes the session"),
        },
        other => refuse(other.describe()),
    }
}

/// Classify the statement text `sql` (one statement, as the run pipeline splits it).
pub fn guard_statement(sql: &str, dialect: Dialect) -> Guarded {
    let root = parse(sql, dialect).syntax();
    let mut out = Guarded {
        class: StatementClass::Read,
        guard: GuardClass::Read,
        targets: Vec::new(),
        read_only_violation: None,
        controls_transaction: false,
    };
    let mut worst_rank = 0;
    let mut seen = false;
    for node in root.children() {
        let (stmt, class, targets) = match Statement::cast(node.clone()) {
            Some(stmt) => {
                let (class, targets) = classify(&stmt, dialect);
                (Some(stmt), class, targets)
            }
            // Text the parser could not place anywhere is not understood.
            None if node.kind() == SyntaxKind::ERROR => (None, StatementClass::Unknown, vec![]),
            None => continue,
        };
        seen = true;
        let guard = match &stmt {
            Some(s) => guard_class(s, class),
            None => GuardClass::Unknown,
        };
        out.controls_transaction |= matches!(stmt, Some(Statement::Tx(_)));
        out.targets.extend(targets);
        let violation = match &stmt {
            Some(s) => read_only_violation(s, guard),
            None => Some("This connection is read-only: the statement is not understood.".into()),
        };
        if out.read_only_violation.is_none() {
            out.read_only_violation = violation;
        }
        if rank(guard) >= worst_rank {
            worst_rank = rank(guard);
            out.guard = guard;
            out.class = class;
        }
    }
    if !seen && !sql.trim().is_empty() && !is_only_trivia(&root) {
        out.class = StatementClass::Unknown;
        out.guard = GuardClass::Unknown;
        out.read_only_violation =
            Some("This connection is read-only: the statement is not understood.".into());
    }
    out
}

fn is_only_trivia(root: &saveslot_sql::SyntaxNode) -> bool {
    root.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .all(|t| SyntaxKind::is_trivia(t.kind()) || t.kind() == SyntaxKind::SEMICOLON)
}

/// The schemas a successful DDL statement may have changed, as the explorer names them, or `None`
/// when that cannot be told (schema-level objects, no target, an unqualified name while
/// `search_path` is not the default). `default_schema` is where unqualified names land.
pub fn ddl_schemas(
    sql: &str,
    dialect: Dialect,
    default_schema: Option<&str>,
) -> Option<Vec<String>> {
    let root = parse(sql, dialect).syntax();
    let mut schemas: Vec<String> = Vec::new();
    let mut any = false;
    for stmt in root.children().filter_map(Statement::cast) {
        let kind = match &stmt {
            Statement::Create(c) => c.object_kind(),
            Statement::Alter(a) => a.object_kind(),
            Statement::Drop(d) => d.object_kind(),
            Statement::Comment(c) => c.object_kind(),
            Statement::Grant(_) => None,
            _ => continue,
        };
        // Objects that live above schemas, or whose home the text does not name.
        if matches!(
            kind.as_deref(),
            Some(
                "schema"
                    | "database"
                    | "extension"
                    | "role"
                    | "user"
                    | "group"
                    | "tablespace"
                    | "event"
                    | "publication"
                    | "subscription"
                    | "server"
                    | "foreign"
                    | "cast"
                    | "language"
                    | "region"
                    | "job"
                    | "changefeed"
            )
        ) {
            return None;
        }
        let mut targets = stmt.targets();
        // `CREATE INDEX i ON s.t`: the index lives where its table does.
        if matches!(stmt, Statement::Create(_)) && kind.as_deref() == Some("index") {
            targets = targets.split_off(targets.len().saturating_sub(1));
        }
        if targets.is_empty() {
            return None;
        }
        for t in targets {
            let parts = t.parts();
            let schema = match parts.len().checked_sub(2).and_then(|i| parts.get(i)) {
                Some(tok) => {
                    let n = Name::from_token(tok);
                    if n.quoted {
                        n.text
                    } else {
                        n.text.to_lowercase()
                    }
                }
                None => default_schema?.to_owned(),
            };
            if !schemas.contains(&schema) {
                schemas.push(schema);
            }
            any = true;
        }
    }
    any.then_some(schemas)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pg(sql: &str) -> Guarded {
        guard_statement(sql, Dialect::Postgres)
    }

    #[test]
    fn statements_map_to_guard_classes() {
        use GuardClass::*;
        for (sql, want) in [
            ("select 1", Read),
            ("-- nothing\n", Read),
            ("", Read),
            ("begin", Transaction),
            ("set search_path = a", Session),
            ("insert into t values (1)", WriteBounded),
            ("update t set a = 1 where id = 1", WriteBounded),
            ("update t set a = 1", WriteUnbounded),
            ("delete from t", WriteUnbounded),
            ("delete from t where id = 1", WriteBounded),
            ("truncate t", Truncate),
            ("drop table t", Drop),
            ("drop index i", Drop),
            ("alter table t drop column c", Ddl),
            ("create table t (a int)", Ddl),
            (
                "with d as (delete from t returning *) select * from d",
                WriteUnbounded,
            ),
            ("do $$ begin delete from t; end $$", Unknown),
            ("frobnicate", Unknown),
            ("select 1; delete from t", WriteUnbounded),
            ("select 1; drop table t; delete from t", Drop),
        ] {
            assert_eq!(pg(sql).guard, want, "{sql}");
        }
    }

    #[test]
    fn mysql_statements_map_to_guard_classes() {
        use GuardClass::*;
        let my = |sql: &str| guard_statement(sql, Dialect::MySql(Default::default())).guard;
        for (sql, want) in [
            ("replace into t (a) values (1)", WriteBounded),
            ("insert ignore into t (a) values (1)", WriteBounded),
            (
                "insert into t (a) values (1) on duplicate key update a = 2",
                WriteBounded,
            ),
            ("load data infile '/tmp/x' into table t", WriteBounded),
            (
                "update t1 join t2 on t1.id = t2.id set t1.a = 1",
                WriteUnbounded,
            ),
            (
                "update t1 join t2 on t1.id = t2.id set t1.a = 1 where t2.b = 1",
                WriteBounded,
            ),
            ("delete t1 from t1 join t2 on t1.id = t2.id", WriteUnbounded),
            (
                "delete t1 from t1 join t2 on t1.id = t2.id where t2.x = 1",
                WriteBounded,
            ),
            (
                "delete from t1 using t1 join t2 on t1.id = t2.id",
                WriteUnbounded,
            ),
            ("truncate table t", Truncate),
            ("create table t (a int) engine=InnoDB", Ddl),
            ("select a from t limit 1, 2", Read),
            ("delimiter $$", Session),
        ] {
            assert_eq!(my(sql), want, "{sql}");
        }
        // A read-only connection refuses every MySQL write form.
        for sql in [
            "replace into t (a) values (1)",
            "insert ignore into t (a) values (1)",
            "update t1 join t2 on t1.id = t2.id set t1.a = 1 where t2.b = 1",
            "delete t1 from t1 join t2 on t1.id = t2.id where t2.x = 1",
            "load data infile '/tmp/x' into table t",
        ] {
            let g = guard_statement(sql, Dialect::MySql(Default::default()));
            assert!(g.read_only_violation.is_some(), "{sql} must be refused");
        }
    }

    #[test]
    fn read_only_connections_refuse_what_could_change_data() {
        let refused = |sql: &str| pg(sql).read_only_violation.is_some();
        for sql in [
            "insert into t values (1)",
            "update t set a = 1 where id = 1",
            "delete from t where id = 1",
            "truncate t",
            "drop table t",
            "create table t (a int)",
            "call p()",
            "explain analyze delete from t",
            "set default_transaction_read_only = off",
            "set transaction read write",
            "set session characteristics as transaction read write",
            "begin read write",
            "start transaction read write",
            "reset all",
            "frobnicate",
            "select 1; delete from t where id = 1",
        ] {
            assert!(refused(sql), "{sql} must be refused");
        }
        for sql in [
            "select * from t",
            "with a as (select 1) select * from a",
            "begin",
            "begin read only",
            "commit",
            "set search_path = a, b",
            "set time zone 'utc'",
            "set statement_timeout = 5",
            "show all",
            "explain select 1",
            "\\set x 1",
            "",
        ] {
            assert!(
                !refused(sql),
                "{sql} must be allowed: {:?}",
                pg(sql).read_only_violation
            );
        }
        let lite = |sql: &str| {
            guard_statement(sql, Dialect::Sqlite)
                .read_only_violation
                .is_some()
        };
        assert!(!lite("pragma user_version"));
        assert!(lite("pragma user_version = 3"));
        assert!(lite("pragma journal_mode(wal)"));
        assert!(lite("attach 'x.db' as x"));
    }

    #[test]
    fn the_message_says_what_the_statement_does() {
        let msg = pg("delete from t").read_only_violation.unwrap();
        assert!(
            msg.contains("read-only") && msg.contains("every row"),
            "{msg}"
        );
    }

    #[test]
    fn transaction_control_is_flagged() {
        assert!(pg("commit").controls_transaction);
        assert!(pg("select 1; rollback").controls_transaction);
        assert!(!pg("select 1").controls_transaction);
    }

    #[test]
    fn ddl_names_the_schemas_it_touches() {
        let s = |sql: &str, d: Option<&str>| ddl_schemas(sql, Dialect::Postgres, d);
        assert_eq!(
            s("create table t (a int)", Some("public")),
            Some(vec!["public".into()])
        );
        assert_eq!(
            s("create table Sales.T (a int)", Some("public")),
            Some(vec!["sales".into()])
        );
        assert_eq!(
            s("drop table a.x, b.y", None),
            Some(vec!["a".into(), "b".into()])
        );
        assert_eq!(s("create index i on s.t (a)", None), Some(vec!["s".into()]));
        assert_eq!(
            s("create table \"Mixed\".t (a int)", None),
            Some(vec!["Mixed".into()])
        );
        assert_eq!(
            s("create table t (a int)", None),
            None,
            "unqualified without a known default"
        );
        assert_eq!(s("create schema s", Some("public")), None);
        assert_eq!(s("drop extension x", Some("public")), None);
        assert_eq!(s("create database d", Some("public")), None);
        assert_eq!(s("vacuum t", Some("public")), None);
        assert_eq!(s("select 1", Some("public")), None);
    }
}
