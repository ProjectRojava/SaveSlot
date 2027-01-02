//! Database engines and what each can do (ADR-017). The UI asks [`Capabilities`], never which
//! engine it talks to; the engine kind is for drivers, dialects and labels.

use serde::{Deserialize, Serialize};

/// The engine behind a profile or session. PostgreSQL and CockroachDB share the wire driver; the
/// kind of such a session is detected on connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    #[default]
    Postgres,
    Cockroach,
    Sqlite,
    /// Served by `saveslot-mysql` (ADR-082).
    MySql,
    MariaDb,
    /// Embedded, like SQLite (ADR-109).
    DuckDb,
}

impl EngineKind {
    pub const ALL: [EngineKind; 6] = [
        EngineKind::Postgres,
        EngineKind::Cockroach,
        EngineKind::Sqlite,
        EngineKind::MySql,
        EngineKind::MariaDb,
        EngineKind::DuckDb,
    ];

    /// MySQL and MariaDB: one driver and one SQL dialect family.
    pub fn is_mysql_family(self) -> bool {
        matches!(self, EngineKind::MySql | EngineKind::MariaDb)
    }

    /// Product name for labels.
    pub fn display_name(self) -> &'static str {
        match self {
            EngineKind::Postgres => "PostgreSQL",
            EngineKind::Cockroach => "CockroachDB",
            EngineKind::Sqlite => "SQLite",
            EngineKind::MySql => "MySQL",
            EngineKind::MariaDb => "MariaDB",
            EngineKind::DuckDb => "DuckDB",
        }
    }

    /// The engine a saved [`Self::display_name`] stands for.
    pub fn from_display_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.display_name() == name)
    }

    /// The name a new database file is offered under; `None` for a server engine.
    pub fn default_file_name(self) -> Option<&'static str> {
        match self {
            EngineKind::Sqlite => Some("database.sqlite"),
            EngineKind::DuckDb => Some("database.duckdb"),
            EngineKind::Postgres
            | EngineKind::Cockroach
            | EngineKind::MySql
            | EngineKind::MariaDb => None,
        }
    }

    /// Engines reached over the network (host, port, TLS, proxies, passwords).
    pub fn is_networked(self) -> bool {
        self.capabilities().contains(Capabilities::NETWORK)
    }

    pub fn capabilities(self) -> Capabilities {
        use Capabilities as C;
        let pg_wire = C::NETWORK
            | C::PGPASS_FILE
            | C::PG_SESSION_SETTINGS
            | C::TLS_VERIFY_CA
            | C::TRANSACTIONS
            | C::SAVEPOINTS
            | C::ISOLATION_LEVELS
            | C::MULTIPLE_DATABASES
            | C::SCHEMAS
            | C::SERVER_CANCEL
            | C::STATEMENT_TIMEOUT
            | C::COMMENTS
            | C::RETURNING
            | C::UPDATE_DEFAULT
            | C::ROLES
            | C::NOTICES
            | C::ACTIVITY
            | C::CANCEL_SESSIONS
            | C::LOCKS
            | C::SERVER_SETTINGS
            | C::STATEMENT_STATS
            | C::RETYPE_INDEXED_COLUMN
            | C::MAINTENANCE
            | C::RUNS_STATEMENTS
            | C::COLUMN_ORIGINS;
        let mysql_family = C::NETWORK
            | C::LOCAL_SOCKET
            | C::MY_CNF_FILE
            | C::TRANSACTIONS
            | C::SAVEPOINTS
            | C::ISOLATION_LEVELS
            | C::REPEATABLE_READ
            | C::SCHEMAS
            | C::SERVER_CANCEL
            | C::STATEMENT_TIMEOUT
            | C::COMMENTS
            | C::UPDATE_DEFAULT
            | C::IMPLICIT_COMMIT_DDL
            | C::AUTO_INCREMENT
            | C::MYSQL_CLIENT_TOOLS
            | C::ISOLATION_BY_SET
            | C::ONLINE_DDL_OPTIONS
            | C::TABLE_OPTIONS
            | C::INVISIBLE_COLUMNS
            | C::RENAME_COLUMN
            | C::ACTIVITY
            | C::CANCEL_SESSIONS
            | C::LOCKS
            | C::SERVER_SETTINGS
            | C::STATEMENT_STATS
            | C::ACCOUNTS_WITH_HOSTS
            | C::RETYPE_INDEXED_COLUMN
            | C::MAINTENANCE
            | C::RUNS_STATEMENTS
            | C::COLUMN_ORIGINS;
        match self {
            EngineKind::Postgres => {
                pg_wire
                    | C::MATERIALIZED_VIEWS
                    | C::PARTITIONS
                    | C::REPEATABLE_READ
                    | C::COPY_FROM_STDIN
                    | C::DISABLE_TRIGGERS
                    | C::PG_CLIENT_TOOLS
                    | C::TRANSACTIONAL_DDL
                    | C::DROP_CASCADE
                    | C::IDENTITY_COLUMNS
                    | C::ROUTINES
                    | C::TRIGGERS
                    | C::RULES
                    | C::USER_TYPES
                    | C::DOMAINS_AND_EXTENSIONS
                    | C::CONCURRENT_INDEX
                    | C::TABLE_STORAGE
                    | C::ROW_SECURITY
                    | C::GENERIC_PLAN
                    | C::VACUUM_OPTIONS
                    | C::COLUMN_PRIVILEGES
            }
            EngineKind::Cockroach => {
                pg_wire
                    | C::SNAPSHOT_READS
                    | C::JOBS
                    | C::CLUSTER_SETTINGS
                    | C::DISTSQL_PLAN
                    | C::BACKUP_RESTORE
                    | C::DROP_CASCADE
                    | C::IDENTITY_COLUMNS
                    | C::ROUTINES
                    | C::TRIGGERS
                    | C::USER_TYPES
                    | C::ROW_SECURITY
            }
            // Attached databases appear as schemas; cancel is `sqlite3_interrupt`, which is local.
            EngineKind::Sqlite => {
                C::TRANSACTIONS
                    | C::SAVEPOINTS
                    | C::SCHEMAS
                    | C::SERVER_CANCEL
                    | C::STATEMENT_TIMEOUT
                    | C::RETURNING
                    | C::LOCAL_FILE
                    | C::FILE_BACKUP
                    | C::ROW_ERRORS_KEEP_TRANSACTION
                    | C::TRANSACTIONAL_DDL
                    | C::TABLE_REBUILD
                    | C::TRIGGERS
                    | C::RETYPE_INDEXED_COLUMN
                    | C::MAINTENANCE
                    | C::RUNS_STATEMENTS
                    | C::COLUMN_ORIGINS
            }
            // A server's databases appear as schemas under one database node (ADR-083). Flags are
            // added by the subphase that builds the feature, so nothing is offered that is missing.
            EngineKind::MySql => mysql_family,
            EngineKind::MariaDb => mysql_family | C::RETURNING,
            // No savepoints: any error aborts the transaction (ADR-109).
            EngineKind::DuckDb => {
                C::LOCAL_FILE
                    | C::IN_MEMORY
                    | C::TRANSACTIONS
                    | C::MULTIPLE_DATABASES
                    | C::SCHEMAS
                    | C::SERVER_CANCEL
                    | C::STATEMENT_TIMEOUT
                    | C::COMMENTS
                    | C::RETURNING
                    | C::UPDATE_DEFAULT
                    | C::TRANSACTIONAL_DDL
                    | C::RUNS_STATEMENTS
            }
        }
    }
}

impl EngineKind {
    /// What a CockroachDB server of `version` (`v26.4.0`) supports. An unreadable version counts as
    /// a current one: the server itself has the last word.
    pub fn cockroach_capabilities(version: &str) -> Capabilities {
        let caps = EngineKind::Cockroach.capabilities();
        let mut parts = version
            .trim_start_matches('v')
            .split('.')
            .map(|p| p.parse::<u32>().ok());
        match (parts.next().flatten(), parts.next().flatten()) {
            (Some(major), Some(minor)) if (major, minor) < (26, 4) => {
                caps.without(Capabilities::RETYPE_INDEXED_COLUMN)
            }
            _ => caps,
        }
    }
}

/// What an engine supports. A small bit set (no dependency for a few dozen flags).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Capabilities(u128);

impl Capabilities {
    pub const NONE: Self = Self(0);
    /// Host, port, TLS, proxies and passwords apply.
    pub const NETWORK: Self = Self(1);
    /// The database is a local file (path, open mode).
    pub const LOCAL_FILE: Self = Self(1 << 1);
    pub const TRANSACTIONS: Self = Self(1 << 2);
    pub const SAVEPOINTS: Self = Self(1 << 3);
    /// `BEGIN ISOLATION LEVEL …` is meaningful.
    pub const ISOLATION_LEVELS: Self = Self(1 << 4);
    pub const REPEATABLE_READ: Self = Self(1 << 5);
    /// One data source holds several databases, each needing its own session.
    pub const MULTIPLE_DATABASES: Self = Self(1 << 6);
    pub const SCHEMAS: Self = Self(1 << 7);
    /// A running statement can be interrupted from outside the session.
    pub const SERVER_CANCEL: Self = Self(1 << 8);
    pub const STATEMENT_TIMEOUT: Self = Self(1 << 9);
    /// `COMMENT ON …`.
    pub const COMMENTS: Self = Self(1 << 10);
    pub const RETURNING: Self = Self(1 << 11);
    /// `UPDATE … SET col = DEFAULT`.
    pub const UPDATE_DEFAULT: Self = Self(1 << 12);
    pub const ROLES: Self = Self(1 << 13);
    /// Server notices (`RAISE NOTICE`).
    pub const NOTICES: Self = Self(1 << 14);
    pub const MATERIALIZED_VIEWS: Self = Self(1 << 15);
    pub const PARTITIONS: Self = Self(1 << 16);
    /// Contention-free historical reads (CockroachDB `AS OF SYSTEM TIME`).
    pub const SNAPSHOT_READS: Self = Self(1 << 17);
    /// Background jobs that can be listed, paused, resumed and cancelled (CockroachDB).
    pub const JOBS: Self = Self(1 << 18);
    /// `COPY … FROM STDIN` through the extended protocol, the fastest load path (ADR-049 §4).
    /// CockroachDB refuses it there (spike S17).
    pub const COPY_FROM_STDIN: Self = Self(1 << 19);
    /// `ALTER TABLE … DISABLE TRIGGER USER` inside a transaction, for imports.
    pub const DISABLE_TRIGGERS: Self = Self(1 << 20);
    /// `pg_dump`, `pg_restore` and `psql` can dump and restore it (PostgreSQL; CockroachDB has
    /// its own `BACKUP`, and `pg_dump` cannot read its catalogs).
    pub const PG_CLIENT_TOOLS: Self = Self(1 << 21);
    /// DDL rolls back with its transaction. Not CockroachDB: it commits before DDL by default and
    /// can report a schema change failing after `COMMIT` (spike S26, ADR-059).
    pub const TRANSACTIONAL_DDL: Self = Self(1 << 22);
    /// `DROP … CASCADE` exists.
    pub const DROP_CASCADE: Self = Self(1 << 23);
    /// Changing a table may mean rebuilding it, which can also put its columns in another order
    /// (SQLite).
    pub const TABLE_REBUILD: Self = Self(1 << 24);
    /// `GENERATED … AS IDENTITY` columns.
    pub const IDENTITY_COLUMNS: Self = Self(1 << 25);
    /// Stored functions and procedures.
    pub const ROUTINES: Self = Self(1 << 26);
    /// Triggers.
    pub const TRIGGERS: Self = Self(1 << 27);
    /// Query rewrite rules (PostgreSQL).
    pub const RULES: Self = Self(1 << 28);
    /// Sequences, enum and composite types and schemas can be made.
    pub const USER_TYPES: Self = Self(1 << 29);
    /// Domains and extensions.
    pub const DOMAINS_AND_EXTENSIONS: Self = Self(1 << 30);
    /// `CREATE INDEX CONCURRENTLY`.
    pub const CONCURRENT_INDEX: Self = Self(1 << 31);
    /// Unlogged tables, storage parameters and tablespaces.
    pub const TABLE_STORAGE: Self = Self(1 << 32);
    /// Row-level security.
    pub const ROW_SECURITY: Self = Self(1 << 33);
    /// Who is connected and what they run (`pg_stat_activity`, `SHOW CLUSTER SESSIONS`).
    pub const ACTIVITY: Self = Self(1 << 34);
    /// Cancel another session's query or end the session (ADR-076).
    pub const CANCEL_SESSIONS: Self = Self(1 << 35);
    /// Who blocks whom.
    pub const LOCKS: Self = Self(1 << 36);
    /// The server's settings can be listed.
    pub const SERVER_SETTINGS: Self = Self(1 << 37);
    /// Per-statement statistics (`pg_stat_statements`, CockroachDB statement statistics).
    pub const STATEMENT_STATS: Self = Self(1 << 38);
    /// `EXPLAIN (GENERIC_PLAN)` for a parameterised statement.
    pub const GENERIC_PLAN: Self = Self(1 << 39);
    /// Settings are cluster-wide and changed with `SET CLUSTER SETTING`.
    pub const CLUSTER_SETTINGS: Self = Self(1 << 40);
    /// Maintenance actions (`VACUUM`, `ANALYZE`, `REINDEX`, `SPLIT AT`, …) exist.
    pub const MAINTENANCE: Self = Self(1 << 41);
    /// `BACKUP`, `RESTORE`, `EXPORT` and `IMPORT INTO` as server jobs (CockroachDB).
    pub const BACKUP_RESTORE: Self = Self(1 << 42);
    /// `VACUUM (FULL, FREEZE, …)` options and `ANALYZE (VERBOSE)` (PostgreSQL).
    pub const VACUUM_OPTIONS: Self = Self(1 << 43);
    /// `GRANT SELECT (column) …` (PostgreSQL).
    pub const COLUMN_PRIVILEGES: Self = Self(1 << 44);
    /// `EXPLAIN (DISTSQL)`: a link that draws how CockroachDB distributes a query.
    pub const DISTSQL_PLAN: Self = Self(1 << 45);
    /// DDL commits the open transaction by itself (MySQL, MariaDB): the inverse of
    /// `TRANSACTIONAL_DDL`, so Manual and Smart modes warn before such a statement.
    pub const IMPLICIT_COMMIT_DDL: Self = Self(1 << 46);
    /// `AUTO_INCREMENT` columns: the generated key is read back after an insert.
    pub const AUTO_INCREMENT: Self = Self(1 << 47);
    /// `mysqldump`/`mysql` (or the MariaDB names) can dump and restore.
    pub const MYSQL_CLIENT_TOOLS: Self = Self(1 << 48);
    /// The server can also be reached through a socket file on this computer (MySQL, MariaDB).
    pub const LOCAL_SOCKET: Self = Self(1 << 49);
    /// A password can come from `~/.pgpass`.
    pub const PGPASS_FILE: Self = Self(1 << 50);
    /// A password can come from `~/.my.cnf`.
    pub const MY_CNF_FILE: Self = Self(1 << 51);
    /// Sessions take `SET` settings: lock and idle-in-transaction timeouts, an application name,
    /// extra `SET` lines and a startup script (the PostgreSQL wire).
    pub const PG_SESSION_SETTINGS: Self = Self(1 << 52);
    /// TLS can check the certificate chain without the host name (`verify-ca`). The MySQL driver
    /// cannot (ADR-083).
    pub const TLS_VERIFY_CA: Self = Self(1 << 53);
    /// The isolation level of the next transaction is set by `SET TRANSACTION ISOLATION LEVEL …`
    /// before `START TRANSACTION`, not inside `BEGIN` (MySQL, MariaDB).
    pub const ISOLATION_BY_SET: Self = Self(1 << 54);
    /// `ALTER TABLE … ALGORITHM=…, LOCK=…` and the same on `CREATE`/`DROP INDEX` (MySQL, MariaDB).
    pub const ONLINE_DDL_OPTIONS: Self = Self(1 << 55);
    /// Table options in the table's own definition: engine, character set, collation, row
    /// format and the `AUTO_INCREMENT` start (MySQL, MariaDB).
    pub const TABLE_OPTIONS: Self = Self(1 << 56);
    /// A column can be made `INVISIBLE`: left out of `SELECT *` (MySQL 8.0.23, MariaDB 10.3).
    pub const INVISIBLE_COLUMNS: Self = Self(1 << 57);
    /// `ALTER TABLE … RENAME COLUMN` (MySQL 8.0, MariaDB 10.5.2); older servers rename with
    /// `CHANGE`, which restates the column.
    pub const RENAME_COLUMN: Self = Self(1 << 58);
    /// The server accepts `LOAD DATA LOCAL INFILE` (`local_infile`, read at connect).
    pub const LOCAL_INFILE: Self = Self(1 << 59);
    /// Accounts and roles are `user@host`, granted the MySQL way.
    pub const ACCOUNTS_WITH_HOSTS: Self = Self(1 << 60);
    /// The type of a column that is in an index can be changed (CockroachDB 26.4; every version of
    /// the others).
    pub const RETYPE_INDEXED_COLUMN: Self = Self(1 << 61);
    /// Statements, edits, loads and schema changes can be run. Every engine has it; a folder of
    /// DDL files does not.
    pub const RUNS_STATEMENTS: Self = Self(1 << 62);
    /// The whole database file can be backed up to another file and restored from it (SQLite's
    /// backup API).
    pub const FILE_BACKUP: Self = Self(1 << 63);
    /// A row the engine refuses leaves the open transaction usable, so rows can be loaded one by
    /// one without savepoints (SQLite).
    pub const ROW_ERRORS_KEEP_TRANSACTION: Self = Self(1 << 64);
    /// The database can also be held in memory, with no file.
    pub const IN_MEMORY: Self = Self(1 << 65);
    /// A result says which table column each of its columns comes from, which editing a query's
    /// rows needs (ADR-044).
    pub const COLUMN_ORIGINS: Self = Self(1 << 66);

    /// What a folder of DDL files read in `dialect` offers: its structure and nothing more.
    pub const fn ddl_folder(dialect: EngineKind) -> Self {
        // Every dialect has schemas today; a new engine has to say whether it does.
        match dialect {
            EngineKind::Postgres
            | EngineKind::Cockroach
            | EngineKind::Sqlite
            | EngineKind::MySql
            | EngineKind::MariaDb
            | EngineKind::DuckDb => Self::SCHEMAS,
        }
    }

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// These capabilities without the ones in `other`.
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl std::ops::BitOr for Capabilities {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cockroachdb_changes_the_type_of_an_indexed_column_from_26_4_on() {
        let can = |version| {
            EngineKind::cockroach_capabilities(version)
                .contains(Capabilities::RETYPE_INDEXED_COLUMN)
        };
        for version in [
            "v26.4.0",
            "v26.4.3",
            "v26.10.0",
            "v27.1.0-beta.1",
            "unknown",
            "",
        ] {
            assert!(can(version), "{version}");
        }
        for version in ["v26.3.9", "v25.4.0", "v23.1.11", "v26.3.0-rc.2"] {
            assert!(!can(version), "{version}");
        }
        assert_eq!(
            EngineKind::cockroach_capabilities("v26.4.0"),
            EngineKind::Cockroach.capabilities()
        );
    }

    #[test]
    fn connection_features_follow_the_engine_family() {
        use Capabilities as C;
        for e in [EngineKind::Postgres, EngineKind::Cockroach] {
            let c = e.capabilities();
            assert!(c.contains(C::PGPASS_FILE | C::PG_SESSION_SETTINGS), "{e:?}");
            assert!(
                !c.contains(C::LOCAL_SOCKET) && !c.contains(C::MY_CNF_FILE),
                "{e:?}"
            );
        }
        for e in [EngineKind::MySql, EngineKind::MariaDb] {
            let c = e.capabilities();
            assert!(c.contains(C::LOCAL_SOCKET | C::MY_CNF_FILE), "{e:?}");
            assert!(
                !c.contains(C::PGPASS_FILE) && !c.contains(C::PG_SESSION_SETTINGS),
                "{e:?}"
            );
        }
        assert!(
            EngineKind::Postgres
                .capabilities()
                .contains(C::TLS_VERIFY_CA)
        );
        assert!(!EngineKind::MySql.capabilities().contains(C::TLS_VERIFY_CA));
        let lite = EngineKind::Sqlite.capabilities();
        assert!(!lite.contains(C::LOCAL_SOCKET) && !lite.contains(C::PGPASS_FILE));
    }

    #[test]
    fn a_file_engine_names_a_new_file_and_only_duckdb_offers_memory() {
        assert_eq!(
            EngineKind::Sqlite.default_file_name(),
            Some("database.sqlite")
        );
        assert_eq!(
            EngineKind::DuckDb.default_file_name(),
            Some("database.duckdb")
        );
        assert_eq!(EngineKind::Postgres.default_file_name(), None);
        for engine in EngineKind::ALL {
            assert_eq!(
                engine.capabilities().contains(Capabilities::IN_MEMORY),
                engine == EngineKind::DuckDb,
                "{engine:?}"
            );
        }
    }

    #[test]
    fn capabilities_separate_the_engines() {
        let pg = EngineKind::Postgres.capabilities();
        let crdb = EngineKind::Cockroach.capabilities();
        let lite = EngineKind::Sqlite.capabilities();
        assert!(pg.contains(Capabilities::NETWORK | Capabilities::REPEATABLE_READ));
        assert!(!crdb.contains(Capabilities::REPEATABLE_READ));
        assert!(crdb.contains(Capabilities::SNAPSHOT_READS));
        assert!(pg.contains(Capabilities::COPY_FROM_STDIN));
        assert!(!crdb.contains(Capabilities::COPY_FROM_STDIN));
        assert!(pg.contains(Capabilities::PG_CLIENT_TOOLS));
        assert!(!crdb.contains(Capabilities::PG_CLIENT_TOOLS));
        assert!(!lite.contains(Capabilities::PG_CLIENT_TOOLS));
        assert!(lite.contains(Capabilities::LOCAL_FILE | Capabilities::RETURNING));
        assert!(!lite.contains(Capabilities::NETWORK));
        assert!(pg.contains(Capabilities::ROUTINES | Capabilities::TRIGGERS | Capabilities::RULES));
        assert!(crdb.contains(Capabilities::ROUTINES | Capabilities::TRIGGERS));
        assert!(!crdb.contains(Capabilities::RULES));
        assert!(lite.contains(Capabilities::TRIGGERS));
        assert!(!lite.contains(Capabilities::ROUTINES));
        assert!(!lite.contains(Capabilities::UPDATE_DEFAULT));
    }

    #[test]
    fn mysql_capabilities_have_no_transactional_ddl_and_mariadb_has_returning() {
        let my = EngineKind::MySql.capabilities();
        let maria = EngineKind::MariaDb.capabilities();
        for caps in [my, maria] {
            assert!(caps.contains(Capabilities::NETWORK | Capabilities::SCHEMAS));
            assert!(caps.contains(Capabilities::SERVER_CANCEL | Capabilities::SAVEPOINTS));
            assert!(
                caps.contains(Capabilities::IMPLICIT_COMMIT_DDL | Capabilities::AUTO_INCREMENT)
            );
            assert!(caps.contains(Capabilities::MYSQL_CLIENT_TOOLS));
            assert!(caps.contains(Capabilities::ISOLATION_BY_SET));
            assert!(!caps.contains(Capabilities::TRANSACTIONAL_DDL));
            assert!(!caps.contains(Capabilities::MULTIPLE_DATABASES));
            assert!(!caps.contains(Capabilities::PG_CLIENT_TOOLS));
        }
        assert!(maria.contains(Capabilities::RETURNING) && !my.contains(Capabilities::RETURNING));
        // The other engines keep the new flags to themselves.
        for engine in [
            EngineKind::Postgres,
            EngineKind::Cockroach,
            EngineKind::Sqlite,
        ] {
            let caps = engine.capabilities();
            assert!(!caps.contains(Capabilities::IMPLICIT_COMMIT_DDL));
            assert!(!caps.contains(Capabilities::AUTO_INCREMENT));
            assert!(!caps.contains(Capabilities::ISOLATION_BY_SET));
        }
    }

    #[test]
    fn the_default_dialect_of_a_mysql_family_engine_is_its_own() {
        assert_eq!(
            crate::dialect_for(EngineKind::MySql).engine(),
            EngineKind::MySql
        );
        assert_eq!(
            crate::dialect_for(EngineKind::MariaDb).engine(),
            EngineKind::MariaDb
        );
    }

    #[test]
    fn every_engine_runs_statements_and_a_ddl_folder_does_not() {
        for e in EngineKind::ALL {
            let (live, folder) = (e.capabilities(), Capabilities::ddl_folder(e));
            assert!(live.contains(Capabilities::RUNS_STATEMENTS), "{e:?}");
            assert!(!folder.contains(Capabilities::RUNS_STATEMENTS), "{e:?}");
            assert_eq!(
                folder.contains(Capabilities::SCHEMAS),
                live.contains(Capabilities::SCHEMAS),
                "{e:?}"
            );
        }
        assert!(
            EngineKind::cockroach_capabilities("v23.1.0").contains(Capabilities::RUNS_STATEMENTS)
        );
    }
}
