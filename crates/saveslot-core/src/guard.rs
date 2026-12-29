//! Guard-rail rules: what the run pipeline does with a statement of a given kind on a connection
//! of a given environment tag (ADR-026). Pure data and decisions; the kinds themselves come from
//! `saveslot-lang`'s classification.

use std::collections::BTreeMap;

use crate::EnvTag;
use crate::engine::Capabilities;
use crate::mysql::transaction_after;
use crate::sql::TokenKind;
use crate::tx_mode::{Isolation, StatementClass, TxMode, begin_before, classify_statement};
use saveslot_sql::tokenize_with;

/// What a statement is, for the purpose of deciding whether to ask first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GuardClass {
    Read,
    Transaction,
    /// `SET`, `PRAGMA`, `ATTACH`, psql settings.
    Session,
    /// `INSERT`, `MERGE`, and `UPDATE` / `DELETE` with a real `WHERE`.
    WriteBounded,
    /// `UPDATE` / `DELETE` without a `WHERE`, or with one that is always true.
    WriteUnbounded,
    Ddl,
    Truncate,
    Drop,
    /// A statement SaveSlot does not understand. Treated as a write.
    Unknown,
}

impl GuardClass {
    /// Every class a rule can be set for (reads and transaction control are always allowed).
    pub const CONFIGURABLE: [GuardClass; 7] = [
        GuardClass::Session,
        GuardClass::WriteBounded,
        GuardClass::WriteUnbounded,
        GuardClass::Ddl,
        GuardClass::Truncate,
        GuardClass::Drop,
        GuardClass::Unknown,
    ];

    /// The name used in `settings.toml` and in messages.
    pub fn key(self) -> &'static str {
        match self {
            GuardClass::Read => "read",
            GuardClass::Transaction => "transaction",
            GuardClass::Session => "session",
            GuardClass::WriteBounded => "write-bounded",
            GuardClass::WriteUnbounded => "write-unbounded",
            GuardClass::Ddl => "ddl",
            GuardClass::Truncate => "truncate",
            GuardClass::Drop => "drop",
            GuardClass::Unknown => "unknown",
        }
    }

    /// A short phrase for dialogs: what the statement does.
    pub fn describe(self) -> &'static str {
        match self {
            GuardClass::Read => "reads data",
            GuardClass::Transaction => "controls the transaction",
            GuardClass::Session => "changes the session",
            GuardClass::WriteBounded => "changes rows",
            GuardClass::WriteUnbounded => {
                "changes every row (no WHERE, or one that is always true)"
            }
            GuardClass::Ddl => "changes the schema",
            GuardClass::Truncate => "removes every row",
            GuardClass::Drop => "drops objects",
            GuardClass::Unknown => "is not understood, so it is treated as a write",
        }
    }

    fn from_key(key: &str) -> Option<GuardClass> {
        Self::CONFIGURABLE.into_iter().find(|c| c.key() == key)
    }
}

/// From the least careful to the most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GuardAction {
    Allow,
    Confirm,
    Block,
}

impl GuardAction {
    fn from_key(key: &str) -> Option<GuardAction> {
        match key {
            "allow" => Some(GuardAction::Allow),
            "confirm" => Some(GuardAction::Confirm),
            "block" => Some(GuardAction::Block),
            _ => None,
        }
    }
}

/// Whether `stmt` makes the server commit the open transaction by itself (MySQL and MariaDB: DDL,
/// locking, account and administration statements; MySQL's "Statements That Cause an Implicit
/// Commit"). The list is of known cases only: a statement it does not recognise is `false`, so the
/// warning built on it stays quiet for ordinary statements. `CREATE`/`DROP TEMPORARY TABLE` and
/// `SET autocommit = 0` do not commit.
pub fn commits_implicitly(stmt: &str) -> bool {
    // The statement is read as MySQL reads it: `#` comments, `/*!… */` code, backtick names.
    let cfg = saveslot_sql::Dialect::MySql(saveslot_sql::MySqlSyntax::default()).lex_config();
    let words: Vec<String> = tokenize_with(stmt, cfg)
        .into_iter()
        .filter(|t| !t.kind.is_trivia() && t.kind != TokenKind::Semicolon)
        .map(|t| stmt[t.range].to_ascii_uppercase())
        .collect();
    let word = |i: usize| words.get(i).map(String::as_str).unwrap_or("");
    match word(0) {
        "CREATE" | "DROP" => word(1) != "TEMPORARY",
        "ALTER" | "RENAME" | "TRUNCATE" | "GRANT" | "REVOKE" | "BEGIN" | "START" | "INSTALL"
        | "UNINSTALL" | "CACHE" => true,
        "LOCK" | "UNLOCK" => matches!(word(1), "TABLE" | "TABLES"),
        "ANALYZE" | "OPTIMIZE" | "REPAIR" | "CHECK" => matches!(word(1), "TABLE" | "TABLES"),
        // `FLUSH` alone is not a statement.
        "FLUSH" => words.len() > 1,
        "SET" => sets_autocommit_on(&words) || word(1) == "PASSWORD",
        _ => false,
    }
}

/// `SET [SESSION|LOCAL] autocommit = 1|ON|TRUE`, or with `@@` and `@@session.`/`@@local.`, from
/// the statement's words. `@autocommit` (a user variable) and `GLOBAL` do not count.
fn sets_autocommit_on(words: &[String]) -> bool {
    let mut rest = words.iter().skip(1).map(String::as_str).peekable();
    if matches!(rest.peek(), Some(&"SESSION" | &"LOCAL")) {
        rest.next();
    }
    let Some(name) = rest.next() else {
        return false;
    };
    let name = match name.strip_prefix("@@") {
        Some(n) => n
            .strip_prefix("SESSION.")
            .or(n.strip_prefix("LOCAL."))
            .unwrap_or(n),
        None if name.starts_with('@') => return false,
        None => name,
    };
    name == "AUTOCOMMIT"
        && matches!(
            rest.collect::<Vec<_>>().as_slice(),
            ["=" | ":=", "1" | "ON" | "TRUE"]
        )
}

/// The statements of `script` (by index) that will commit work SaveSlot is holding open: a known
/// auto-committing statement while a transaction has work in it. Replays what the console does
/// ([`begin_before`]): in Manual and Smart modes it opens the transaction before a statement that
/// needs one, so a script's own earlier writes count, and a lone DDL statement in a fresh
/// console commits an empty transaction and is not reported. Auto-commit holds none.
pub fn commits_open_work(script: &[&str], mode: TxMode, tx_open: bool) -> Vec<usize> {
    let mut found = Vec::new();
    if mode == TxMode::Auto {
        return found;
    }
    // A transaction that was already open is assumed to hold work; one SaveSlot opens holds
    // work after its first write.
    let mut open = tx_open;
    let mut has_work = tx_open;
    for (i, sql) in script.iter().enumerate() {
        let class = classify_statement(sql);
        if begin_before(mode, open, class, Isolation::Default, Capabilities::NONE).is_some() {
            open = true;
        }
        if commits_implicitly(sql) {
            if has_work {
                found.push(i);
            }
            open = false;
            has_work = false;
            continue;
        }
        open = transaction_after(open, sql);
        if !open {
            has_work = false;
        } else if matches!(class, StatementClass::Write | StatementClass::Ddl) {
            has_work = true;
        }
    }
    found
}

/// The tags rules are kept for: untagged and custom-coloured connections share `other`.
const TAGS: [&str; 4] = ["prod", "staging", "dev", "other"];

fn tag_key(tag: EnvTag) -> &'static str {
    match tag {
        EnvTag::Prod => "prod",
        EnvTag::Staging => "staging",
        EnvTag::Dev => "dev",
        EnvTag::None | EnvTag::Custom(_) => "other",
    }
}

/// The built-in rule: production asks before anything that changes every row, the schema, or that
/// is not understood; everything else is allowed.
fn default_action(tag: EnvTag, class: GuardClass) -> GuardAction {
    match (tag, class) {
        (
            EnvTag::Prod,
            GuardClass::WriteUnbounded
            | GuardClass::Ddl
            | GuardClass::Truncate
            | GuardClass::Drop
            | GuardClass::Unknown,
        ) => GuardAction::Confirm,
        _ => GuardAction::Allow,
    }
}

/// The user's overrides of the built-in rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuardRules {
    overrides: BTreeMap<(&'static str, GuardClass), GuardAction>,
}

impl GuardRules {
    /// Build from the `[guard]` table of `settings.toml`: `prod-ddl = "block"`. Keys that name no
    /// tag, class or action are ignored.
    pub fn from_settings(table: &BTreeMap<String, String>) -> GuardRules {
        let mut overrides = BTreeMap::new();
        for (key, value) in table {
            let Some(action) = GuardAction::from_key(value.trim()) else {
                continue;
            };
            for tag in TAGS {
                if let Some(class) = key
                    .strip_prefix(tag)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .and_then(GuardClass::from_key)
                {
                    overrides.insert((tag, class), action);
                }
            }
        }
        GuardRules { overrides }
    }

    /// Keep only the entries `from_settings` understands.
    pub fn sanitize_table(table: &mut BTreeMap<String, String>) {
        table.retain(|k, v| {
            GuardAction::from_key(v.trim()).is_some()
                && TAGS.iter().any(|t| {
                    k.strip_prefix(t)
                        .and_then(|r| r.strip_prefix('-'))
                        .and_then(GuardClass::from_key)
                        .is_some()
                })
        });
    }

    /// Whether some statement is let through here with less asking than by `other`.
    pub fn allows_more_than(&self, other: &GuardRules) -> bool {
        let tags = [EnvTag::Prod, EnvTag::Staging, EnvTag::Dev, EnvTag::None];
        let rules = self.overrides.keys().chain(other.overrides.keys());
        rules.into_iter().any(|(tag, class)| {
            tags.into_iter()
                .filter(|t| tag_key(*t) == *tag)
                .any(|t| self.action(t, *class) < other.action(t, *class))
        })
    }

    /// Whether some statement is let through with less asking when the tag goes from `was` to `is`.
    pub fn loosens(&self, was: EnvTag, is: EnvTag) -> bool {
        let mut classes = GuardClass::CONFIGURABLE.into_iter();
        classes.any(|c| self.action(is, c) < self.action(was, c))
    }

    pub fn action(&self, tag: EnvTag, class: GuardClass) -> GuardAction {
        if matches!(class, GuardClass::Read | GuardClass::Transaction) {
            return GuardAction::Allow;
        }
        self.overrides
            .get(&(tag_key(tag), class))
            .copied()
            .unwrap_or_else(|| default_action(tag, class))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TxMode;

    #[test]
    fn statements_that_commit_on_their_own_are_recognised() {
        for sql in [
            "CREATE TABLE t (a int)",
            "alter table t add b int",
            "DROP TABLE t",
            "DROP DATABASE d",
            "RENAME TABLE a TO b",
            "TRUNCATE TABLE t",
            "/* x */ ALTER TABLE t ADD c INT",
            "-- c\nCREATE INDEX i ON t (a)",
            "# c\nALTER TABLE t ADD c INT",
            "/*!50000 ALTER TABLE t ADD c INT */",
            "ALTER TABLE `t` ADD c INT",
            "BEGIN",
            "begin work",
            "START TRANSACTION",
            "SET autocommit = 1",
            "set @@autocommit=ON",
            "SET SESSION autocommit = TRUE",
            "LOCK TABLES t WRITE",
            "UNLOCK TABLES",
            "ANALYZE TABLE t",
            "OPTIMIZE TABLE t",
            "REPAIR TABLE t",
            "CHECK TABLE t",
            "FLUSH TABLES",
            "CREATE USER u",
            "ALTER USER u IDENTIFIED BY 'x'",
            "DROP USER u",
            "RENAME USER a TO b",
            "GRANT SELECT ON t TO u",
            "REVOKE ALL ON t FROM u",
            "SET PASSWORD = 'x'",
        ] {
            assert!(commits_implicitly(sql), "{sql}");
        }
    }

    #[test]
    fn statements_that_do_not_commit_are_left_alone() {
        for sql in [
            "SELECT 1",
            "select 'ALTER TABLE t'",
            "/* ALTER TABLE t */ SELECT 1",
            "-- ALTER\nSELECT 1",
            "INSERT INTO t VALUES (1)",
            "UPDATE t SET a = 1",
            "DELETE FROM t",
            "REPLACE INTO t VALUES (1)",
            "LOAD DATA INFILE 'f' INTO TABLE t",
            "COMMIT",
            "ROLLBACK",
            "SAVEPOINT a",
            "ROLLBACK TO SAVEPOINT a",
            "RELEASE SAVEPOINT a",
            "SET autocommit = 0",
            "SET @@session.autocommit = 0",
            "SET GLOBAL autocommit = 1",
            "SET @x = 1",
            "SET @autocommit = 1",
            "SET @@global.autocommit = 1",
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
            "CREATE TEMPORARY TABLE t (a int)",
            "DROP TEMPORARY TABLE t",
            "ANALYZE SELECT 1",
            "EXPLAIN ALTER TABLE t ADD c INT",
            "WITH x AS (SELECT 1) SELECT * FROM x",
            "SHOW TABLES",
            "USE d",
            "CALL p()",
            "FLUSH",
            "",
        ] {
            assert!(!commits_implicitly(sql), "{sql}");
        }
    }

    #[test]
    fn a_script_commits_open_work_only_where_work_is_open() {
        let at = |mode, open: bool, script: &[&str]| commits_open_work(script, mode, open);
        // An open transaction and a DDL statement: the statement commits it.
        assert_eq!(
            at(
                TxMode::Manual,
                true,
                &["SELECT 1", "ALTER TABLE t ADD c INT"]
            ),
            [1]
        );
        // Nothing open: SaveSlot opens an empty transaction for the statement, and it holds no work.
        assert!(at(TxMode::Manual, false, &["ALTER TABLE t ADD c INT"]).is_empty());
        assert!(
            at(
                TxMode::Smart,
                false,
                &["SELECT 1", "ALTER TABLE t ADD c INT"]
            )
            .is_empty()
        );
        // An earlier statement of the same script does the work that the DDL then commits.
        assert_eq!(
            at(
                TxMode::Manual,
                false,
                &["UPDATE t SET a = 1", "ALTER TABLE t ADD c INT"]
            ),
            [1]
        );
        assert_eq!(
            at(
                TxMode::Smart,
                false,
                &["INSERT INTO t VALUES (1)", "CREATE TABLE u (a int)"]
            ),
            [1]
        );
        // Ending the transaction first leaves nothing to lose.
        assert!(at(TxMode::Manual, true, &["COMMIT", "ALTER TABLE t ADD c INT"]).is_empty());
        assert!(at(TxMode::Manual, true, &["ROLLBACK", "DROP TABLE t"]).is_empty());
        // A BEGIN or `SET autocommit = 1` inside a transaction commits it too.
        assert_eq!(at(TxMode::Manual, true, &["BEGIN"]), [0]);
        assert_eq!(at(TxMode::Smart, true, &["SET autocommit = 1"]), [0]);
        // Once a statement has committed, the next one has nothing to commit.
        assert_eq!(
            at(TxMode::Manual, true, &["DROP TABLE a", "DROP TABLE b"]),
            [0]
        );
        // Auto-commit never warns: there is no transaction SaveSlot is holding.
        assert!(at(TxMode::Auto, true, &["ALTER TABLE t ADD c INT"]).is_empty());
        assert!(at(TxMode::Auto, false, &["UPDATE t SET a = 1", "DROP TABLE t"]).is_empty());
    }

    fn table(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn the_default_matrix() {
        let rules = GuardRules::default();
        let tags = [
            EnvTag::None,
            EnvTag::Dev,
            EnvTag::Staging,
            EnvTag::Prod,
            EnvTag::Custom([1, 2, 3]),
        ];
        let risky = [
            GuardClass::WriteUnbounded,
            GuardClass::Ddl,
            GuardClass::Truncate,
            GuardClass::Drop,
            GuardClass::Unknown,
        ];
        for tag in tags {
            for class in [GuardClass::Read, GuardClass::Transaction]
                .into_iter()
                .chain(GuardClass::CONFIGURABLE)
            {
                let want = if tag == EnvTag::Prod && risky.contains(&class) {
                    GuardAction::Confirm
                } else {
                    GuardAction::Allow
                };
                assert_eq!(rules.action(tag, class), want, "{tag:?} {class:?}");
            }
        }
    }

    #[test]
    fn settings_override_one_cell_of_the_matrix() {
        let rules = GuardRules::from_settings(&table(&[
            ("prod-ddl", "block"),
            ("prod-write-unbounded", "allow"),
            ("staging-drop", "confirm"),
            ("other-unknown", "confirm"),
            ("dev-read", "block"),
            ("prod-nonsense", "block"),
            ("qa-ddl", "block"),
            ("prod-truncate", "maybe"),
        ]));
        assert_eq!(
            rules.action(EnvTag::Prod, GuardClass::Ddl),
            GuardAction::Block
        );
        assert_eq!(
            rules.action(EnvTag::Prod, GuardClass::WriteUnbounded),
            GuardAction::Allow
        );
        assert_eq!(
            rules.action(EnvTag::Prod, GuardClass::Truncate),
            GuardAction::Confirm
        );
        assert_eq!(
            rules.action(EnvTag::Staging, GuardClass::Drop),
            GuardAction::Confirm
        );
        assert_eq!(
            rules.action(EnvTag::None, GuardClass::Unknown),
            GuardAction::Confirm
        );
        assert_eq!(
            rules.action(EnvTag::Custom([9, 9, 9]), GuardClass::Unknown),
            GuardAction::Confirm
        );
        // Reads cannot be blocked, and untouched cells keep the default.
        assert_eq!(
            rules.action(EnvTag::Dev, GuardClass::Read),
            GuardAction::Allow
        );
        assert_eq!(
            rules.action(EnvTag::Dev, GuardClass::Ddl),
            GuardAction::Allow
        );
    }

    #[test]
    fn sanitizing_drops_what_is_not_understood() {
        let mut t = table(&[
            ("prod-ddl", "block"),
            ("prod-ddl-x", "block"),
            ("qa-ddl", "block"),
            ("dev-drop", "perhaps"),
            ("other-session", " confirm "),
        ]);
        GuardRules::sanitize_table(&mut t);
        assert_eq!(
            t.keys().map(String::as_str).collect::<Vec<_>>(),
            ["other-session", "prod-ddl"]
        );
    }
}
