//! Transaction modes for a console (TX-1…TX-4): when SaveSlot opens a transaction for the user, which
//! isolation levels exist, and the savepoint bookkeeping. Pure logic; the query tab sends the SQL.
//!
//! * **Auto:** every statement commits on its own (the server's behaviour). SaveSlot never sends `BEGIN`.
//! * **Manual:** the first statement starts a transaction; nothing commits until the user does.
//! * **Smart:** reads run auto-committed; the first write or DDL statement starts a transaction and
//!   the console stays in it until commit or rollback.

use crate::engine::Capabilities;
use crate::sql::{TokenKind, quote_ident, tokenize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TxMode {
    #[default]
    Auto,
    Manual,
    Smart,
}

impl TxMode {
    pub const ALL: [TxMode; 3] = [TxMode::Auto, TxMode::Manual, TxMode::Smart];

    pub fn label(self) -> &'static str {
        match self {
            TxMode::Auto => "Auto-commit",
            TxMode::Manual => "Manual",
            TxMode::Smart => "Smart",
        }
    }

    /// The default for a new console: Smart on production-tagged profiles (an `UPDATE` never commits by itself).
    pub fn default_for(production: bool) -> Self {
        if production {
            TxMode::Smart
        } else {
            TxMode::Auto
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Isolation {
    /// Whatever the server defaults to.
    #[default]
    Default,
    ReadCommitted,
    RepeatableRead,
    Serializable,
}

impl Isolation {
    pub fn label(self) -> &'static str {
        match self {
            Isolation::Default => "Server default",
            Isolation::ReadCommitted => "READ COMMITTED",
            Isolation::RepeatableRead => "REPEATABLE READ",
            Isolation::Serializable => "SERIALIZABLE",
        }
    }

    /// The levels worth offering. CockroachDB only has the two it implements (`READ COMMITTED`
    /// must also be enabled on the cluster: the server says if it is not); SQLite transactions
    /// are always serializable, so only the default is offered.
    pub fn available(caps: Capabilities) -> &'static [Isolation] {
        if !caps.contains(Capabilities::ISOLATION_LEVELS) {
            &[Isolation::Default]
        } else if caps.contains(Capabilities::REPEATABLE_READ) {
            &[
                Isolation::Default,
                Isolation::ReadCommitted,
                Isolation::RepeatableRead,
                Isolation::Serializable,
            ]
        } else {
            &[
                Isolation::Default,
                Isolation::ReadCommitted,
                Isolation::Serializable,
            ]
        }
    }

    pub fn begin_sql(self) -> String {
        match self {
            Isolation::Default => "BEGIN".into(),
            other => format!("BEGIN ISOLATION LEVEL {}", other.label()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementClass {
    /// Reads data and changes nothing (as far as the text shows).
    Read,
    /// `INSERT`, `UPDATE`, `DELETE`, `CALL` … (anything that may change data).
    Write,
    /// Schema changes.
    Ddl,
    /// `BEGIN`, `COMMIT`, `ROLLBACK`, `SAVEPOINT` …: the user manages the transaction.
    TxControl,
    /// `SET`, `VACUUM`, `CREATE DATABASE` …: never wrapped, because several of these refuse to run in a transaction.
    Other,
}

/// Classify one statement by its text. It is conservative: when a statement might write it counts as
/// a write (a function call in a `SELECT` that writes is not detectable).
pub fn classify_statement(stmt: &str) -> StatementClass {
    let words: Vec<String> = tokenize(stmt)
        .into_iter()
        .filter(|t| t.kind == TokenKind::Word)
        .map(|t| stmt[t.range].to_uppercase())
        .collect();
    let has = |w: &str| words.iter().any(|x| x == w);
    let second = words.get(1).map(String::as_str);
    match words.first().map(String::as_str) {
        Some(
            "BEGIN" | "START" | "COMMIT" | "END" | "ROLLBACK" | "ABORT" | "SAVEPOINT" | "RELEASE",
        ) => StatementClass::TxControl,
        Some("SELECT") if has("INTO") => StatementClass::Write,
        Some("SELECT" | "SHOW" | "VALUES" | "TABLE") => StatementClass::Read,
        Some("EXPLAIN") => {
            if has("ANALYZE") || has("ANALYSE") {
                StatementClass::Write
            } else {
                StatementClass::Read
            }
        }
        Some("WITH") => {
            if ["INSERT", "UPDATE", "DELETE", "MERGE", "UPSERT"]
                .iter()
                .any(|w| has(w))
            {
                StatementClass::Write
            } else {
                StatementClass::Read
            }
        }
        Some(
            "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "UPSERT" | "TRUNCATE" | "COPY" | "CALL"
            | "DO" | "EXECUTE" | "LOCK" | "REFRESH" | "IMPORT",
        ) => StatementClass::Write,
        Some("VACUUM") => StatementClass::Other,
        Some("CREATE" | "DROP") if matches!(second, Some("DATABASE" | "TABLESPACE")) => {
            StatementClass::Other
        }
        Some("CREATE" | "DROP" | "REINDEX") if has("CONCURRENTLY") => StatementClass::Other,
        Some("ALTER") if matches!(second, Some("SYSTEM")) => StatementClass::Other,
        Some(
            "CREATE" | "ALTER" | "DROP" | "GRANT" | "REVOKE" | "COMMENT" | "RENAME" | "REINDEX"
            | "CLUSTER",
        ) => StatementClass::Ddl,
        _ => StatementClass::Other,
    }
}

/// The `BEGIN` to send before running a statement, if the mode wants one. `tx_open` is the server's
/// transaction state as last reported.
pub fn begin_before(
    mode: TxMode,
    tx_open: bool,
    class: StatementClass,
    isolation: Isolation,
) -> Option<String> {
    if tx_open {
        return None;
    }
    let wants = match (mode, class) {
        (TxMode::Auto, _) | (_, StatementClass::TxControl | StatementClass::Other) => false,
        (TxMode::Manual, _) => true,
        (TxMode::Smart, StatementClass::Write | StatementClass::Ddl) => true,
        (TxMode::Smart, StatementClass::Read) => false,
    };
    wants.then(|| isolation.begin_sql())
}

/// Savepoints in the open transaction, oldest first. The list follows the SQL that *succeeded*
/// ([`observe`](Self::observe)), so savepoints typed by hand and ones made with the buttons agree
/// with the server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Savepoints {
    names: Vec<String>,
}

/// An identifier as the server reads it: quoted ones keep their case, bare ones are lower-cased.
fn read_ident(tokens: &[(TokenKind, String)], at: usize) -> Option<String> {
    let (kind, text) = tokens.get(at)?;
    match kind {
        TokenKind::QuotedIdent => {
            let inner = text.strip_prefix('"')?.strip_suffix('"')?;
            Some(inner.replace("\"\"", "\""))
        }
        TokenKind::Word => Some(text.to_lowercase()),
        _ => None,
    }
}

impl Savepoints {
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// `sp_1`, `sp_2`, …: the first number not in use.
    pub fn suggest_name(&self) -> String {
        (1..)
            .map(|n| format!("sp_{n}"))
            .find(|n| !self.names.contains(n))
            .unwrap_or_else(|| "sp".into())
    }

    pub fn create_sql(name: &str) -> Result<String, crate::CoreError> {
        Ok(format!("SAVEPOINT {}", quote_ident(name.trim())?))
    }

    pub fn rollback_sql(name: &str) -> Result<String, crate::CoreError> {
        Ok(format!("ROLLBACK TO SAVEPOINT {}", quote_ident(name)?))
    }

    /// Record a statement that ran successfully. Understands `SAVEPOINT x`, `RELEASE [SAVEPOINT] x`
    /// and `ROLLBACK [WORK|TRANSACTION] TO [SAVEPOINT] x`; a plain `COMMIT`/`ROLLBACK`/`END` clears the list.
    pub fn observe(&mut self, stmt: &str) {
        let toks: Vec<(TokenKind, String)> = tokenize(stmt)
            .into_iter()
            .filter(|t| !t.kind.is_trivia() && t.kind != TokenKind::Semicolon)
            .map(|t| (t.kind, stmt[t.range].to_owned()))
            .collect();
        let word = |i: usize| {
            toks.get(i)
                .filter(|(k, _)| *k == TokenKind::Word)
                .map(|(_, t)| t.to_uppercase())
        };
        match word(0).as_deref() {
            Some("SAVEPOINT") => {
                if let Some(name) = read_ident(&toks, 1) {
                    // Re-using a name hides the older one, as on the server.
                    self.names.retain(|n| *n != name);
                    self.names.push(name);
                }
            }
            Some("RELEASE") => {
                let at = if word(1).as_deref() == Some("SAVEPOINT") {
                    2
                } else {
                    1
                };
                if let Some(name) = read_ident(&toks, at)
                    && let Some(i) = self.names.iter().position(|n| *n == name)
                {
                    self.names.truncate(i);
                }
            }
            Some("ROLLBACK" | "ABORT") => {
                let to = (1..4).find(|i| word(*i).as_deref() == Some("TO"));
                match to {
                    Some(t) => {
                        let at = if word(t + 1).as_deref() == Some("SAVEPOINT") {
                            t + 2
                        } else {
                            t + 1
                        };
                        if let Some(name) = read_ident(&toks, at)
                            && let Some(i) = self.names.iter().position(|n| *n == name)
                        {
                            self.names.truncate(i + 1);
                        }
                    }
                    None => self.names.clear(),
                }
            }
            Some("COMMIT" | "END") => self.names.clear(),
            _ => {}
        }
    }

    /// The transaction ended (or the session was replaced).
    pub fn clear(&mut self) {
        self.names.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineKind;
    use StatementClass::*;

    #[test]
    fn statements_are_classified_conservatively() {
        let cases = [
            ("select 1", Read),
            ("  -- c\n SELECT * from t", Read),
            ("show search_path", Read),
            ("values (1)", Read),
            ("table t", Read),
            ("explain select 1", Read),
            ("explain analyze update t set a = 1", Write),
            ("with x as (select 1) select * from x", Read),
            (
                "with d as (delete from t returning *) select * from d",
                Write,
            ),
            ("select * into new_t from t", Write),
            ("insert into t values (1)", Write),
            ("UPDATE t SET a = 1", Write),
            ("upsert into t values (1)", Write),
            ("call p()", Write),
            ("do $$ begin null; end $$", Write),
            ("truncate t", Write),
            ("create table t (a int)", Ddl),
            ("alter table t add column b int", Ddl),
            ("drop index i", Ddl),
            ("grant select on t to u", Ddl),
            ("create index concurrently i on t(a)", Other),
            ("create database d", Other),
            ("alter system set x = 1", Other),
            ("vacuum", Other),
            ("set search_path = x", Other),
            ("reset all", Other),
            ("begin", TxControl),
            ("start transaction", TxControl),
            ("commit", TxControl),
            ("rollback to savepoint a", TxControl),
            ("savepoint a", TxControl),
            ("release savepoint a", TxControl),
            ("", Other),
        ];
        for (sql, want) in cases {
            assert_eq!(classify_statement(sql), want, "{sql}");
        }
    }

    #[test]
    fn each_mode_begins_when_it_should() {
        let b = |m, open, c| begin_before(m, open, c, Isolation::Default);
        for c in [Read, Write, Ddl, TxControl, Other] {
            assert_eq!(b(TxMode::Auto, false, c), None, "auto never begins");
            assert_eq!(
                b(TxMode::Manual, true, c),
                None,
                "nothing to begin inside a transaction"
            );
            assert_eq!(b(TxMode::Smart, true, c), None);
        }
        for c in [Read, Write, Ddl] {
            assert_eq!(b(TxMode::Manual, false, c).as_deref(), Some("BEGIN"));
        }
        assert_eq!(b(TxMode::Smart, false, Read), None);
        assert_eq!(b(TxMode::Smart, false, Write).as_deref(), Some("BEGIN"));
        assert_eq!(b(TxMode::Smart, false, Ddl).as_deref(), Some("BEGIN"));
        for m in [TxMode::Manual, TxMode::Smart] {
            assert_eq!(
                b(m, false, TxControl),
                None,
                "the user's own BEGIN/COMMIT is left alone"
            );
            assert_eq!(b(m, false, Other), None, "SET, VACUUM … are never wrapped");
        }
        assert_eq!(
            begin_before(TxMode::Manual, false, Read, Isolation::Serializable).as_deref(),
            Some("BEGIN ISOLATION LEVEL SERIALIZABLE")
        );
    }

    #[test]
    fn smart_is_the_default_only_for_production() {
        assert_eq!(TxMode::default_for(true), TxMode::Smart);
        assert_eq!(TxMode::default_for(false), TxMode::Auto);
    }

    #[test]
    fn isolation_levels_depend_on_the_server() {
        assert!(
            Isolation::available(EngineKind::Postgres.capabilities())
                .contains(&Isolation::RepeatableRead)
        );
        assert!(
            !Isolation::available(EngineKind::Cockroach.capabilities())
                .contains(&Isolation::RepeatableRead)
        );
        assert!(
            Isolation::available(EngineKind::Cockroach.capabilities())
                .contains(&Isolation::ReadCommitted)
        );
    }

    #[test]
    fn savepoints_follow_the_sql_that_ran() {
        let mut s = Savepoints::default();
        assert_eq!(s.suggest_name(), "sp_1");
        s.observe("SAVEPOINT sp_1");
        assert_eq!(s.suggest_name(), "sp_2");
        s.observe("savepoint \"Before Update\";");
        s.observe("SAVEPOINT sp_2");
        assert_eq!(s.names(), ["sp_1", "Before Update", "sp_2"]);
        assert_eq!(Savepoints::create_sql("a b").unwrap(), "SAVEPOINT \"a b\"");
        assert_eq!(
            Savepoints::rollback_sql("Before Update").unwrap(),
            "ROLLBACK TO SAVEPOINT \"Before Update\""
        );
        // Rolling back keeps the target and drops the later ones.
        s.observe("ROLLBACK TO SAVEPOINT \"Before Update\"");
        assert_eq!(s.names(), ["sp_1", "Before Update"]);
        s.observe("rollback to sp_1");
        assert_eq!(s.names(), ["sp_1"]);
        s.observe("rollback work to savepoint sp_1");
        assert_eq!(s.names(), ["sp_1"]);
        // Re-using a name moves it to the end; releasing drops it and everything after it.
        s.observe("SAVEPOINT a");
        s.observe("SAVEPOINT b");
        s.observe("SAVEPOINT a");
        assert_eq!(s.names(), ["sp_1", "b", "a"]);
        s.observe("RELEASE SAVEPOINT b");
        assert_eq!(s.names(), ["sp_1"]);
        // Unknown names change nothing; ending the transaction clears everything.
        s.observe("rollback to nowhere");
        s.observe("release nowhere");
        assert_eq!(s.names(), ["sp_1"]);
        s.observe("SAVEPOINT x");
        s.observe("COMMIT");
        assert!(s.names().is_empty());
        s.observe("SAVEPOINT x");
        s.observe("ROLLBACK");
        assert!(s.names().is_empty());
        assert!(Savepoints::create_sql("").is_err());
        assert_eq!(
            Savepoints::create_sql("quo\"te").unwrap(),
            "SAVEPOINT \"quo\"\"te\""
        );
    }

    mod props {
        use super::*;
        use proptest::prelude::*;

        const STATEMENTS: &[&str] = &[
            "select 1",
            "insert into t values (1)",
            "update t set a = 1",
            "create table x (a int)",
            "set search_path = x",
            "vacuum",
            "begin",
            "commit",
            "rollback",
            "savepoint a",
        ];

        fn run(mode: TxMode, seq: &[usize]) -> Result<(), TestCaseError> {
            let mut open = false;
            for &i in seq {
                let sql = STATEMENTS[i % STATEMENTS.len()];
                let class = classify_statement(sql);
                if let Some(b) = begin_before(mode, open, class, Isolation::Default) {
                    prop_assert!(!open, "never begins inside a transaction");
                    prop_assert!(mode != TxMode::Auto, "auto-commit never begins");
                    prop_assert_eq!(b, "BEGIN");
                    open = true;
                }
                if matches!(class, StatementClass::Write | StatementClass::Ddl)
                    && mode != TxMode::Auto
                {
                    prop_assert!(open, "{sql} would have auto-committed in {mode:?}");
                }
                match sql {
                    "begin" => open = true,
                    "commit" | "rollback" => open = false,
                    _ => {}
                }
            }
            Ok(())
        }

        proptest! {
            #[test]
            fn manual_and_smart_never_let_a_write_auto_commit(seq in proptest::collection::vec(0usize..100, 0..40)) {
                run(TxMode::Manual, &seq)?;
                run(TxMode::Smart, &seq)?;
                run(TxMode::Auto, &seq)?;
            }
        }
    }
}
