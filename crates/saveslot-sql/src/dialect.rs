//! The SQL dialects the parser knows. Differences are feature flags, not separate grammars
//! (ADR-022); this grows with the grammar in 11c and 11d.

use crate::lexer::LexConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Dialect {
    #[default]
    Postgres,
    CockroachDb,
    Sqlite,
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
                dollar_brace: false,
                backtick_quote: true,
                bracket_quote: true,
            },
        }
    }
}
