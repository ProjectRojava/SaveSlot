//! The SQL dialects the parser knows. Differences are feature flags, not separate grammars
//! (ADR-022); this grows with the grammar in 11c and 11d.

use crate::lexer::{LexConfig, VersionedComments};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Dialect {
    #[default]
    Postgres,
    CockroachDb,
    Sqlite,
    /// MySQL and MariaDB (ADR-084): one grammar, the differences in the flags.
    MySql(MySqlSyntax),
}

/// What decides how MySQL or MariaDB text is read: the server's flavour and version, and the two
/// `sql_mode` flags that change what a quote means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct MySqlSyntax {
    pub mariadb: bool,
    /// `ANSI_QUOTES` (or `ANSI`): `"x"` is an identifier, not a string.
    pub ansi_quotes: bool,
    /// `NO_BACKSLASH_ESCAPES`: a backslash is an ordinary character in strings.
    pub no_backslash_escapes: bool,
    /// `major * 10000 + minor * 100 + patch`; 0 is unknown and read as the newest.
    pub version: u32,
}

impl Dialect {
    /// The parameter patterns this dialect uses natively. SQLite binds `?`, `?N` and `:name`;
    /// PostgreSQL and CockroachDB only `$n` (others are an editor setting, ED-7).
    pub fn lex_config(self) -> LexConfig {
        match self {
            Dialect::Postgres | Dialect::CockroachDb => LexConfig::default(),
            Dialect::Sqlite => LexConfig {
                colon_named: true,
                question: true,
                backtick_quote: true,
                bracket_quote: true,
                ..LexConfig::default()
            },
            // `?` binds a value and `$n` is the marker SaveSlot's own statements carry (the driver
            // rewrites it); `:name` is not a MySQL parameter.
            Dialect::MySql(m) => LexConfig {
                question: true,
                backtick_quote: true,
                hash_comment: true,
                dash_dash_needs_space: true,
                ansi_quotes: m.ansi_quotes,
                backslash_escapes: !m.no_backslash_escapes,
                user_variables: true,
                charset_introducer: true,
                versioned_comments: Some(VersionedComments {
                    mariadb: m.mariadb,
                    version: m.version,
                }),
                nested_comments: false,
                dollar_quotes: false,
                pg_string_prefixes: false,
                fixed_operators: true,
                delimiter_command: true,
                meta_commands: false,
                ..LexConfig::default()
            },
        }
    }
}
