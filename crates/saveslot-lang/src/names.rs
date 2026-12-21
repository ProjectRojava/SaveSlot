//! Identifiers as the engine compares them. An unquoted name folds to lower case on PostgreSQL
//! and CockroachDB; a quoted one matches exactly. SQLite compares every name case-insensitively.
//! MySQL does too, except tables and databases, which follow `lower_case_table_names`.

use saveslot_core::NameRules;
use saveslot_sql::SyntaxToken;
use saveslot_sql::ast::ident_text;
use saveslot_sql::{Dialect, SyntaxKind};

/// An identifier as written: its value (quotes removed) and whether it was quoted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Name {
    pub text: String,
    pub quoted: bool,
}

impl Name {
    pub fn from_token(token: &SyntaxToken) -> Name {
        Name {
            text: ident_text(token),
            quoted: token.kind() == SyntaxKind::QUOTED_IDENT,
        }
    }

    /// A name that matches exactly (a schema from the model or the file context).
    pub fn exact(text: impl Into<String>) -> Name {
        Name {
            text: text.into(),
            quoted: true,
        }
    }

    /// An unquoted name, as typed in a script.
    pub fn plain(text: impl Into<String>) -> Name {
        Name {
            text: text.into(),
            quoted: false,
        }
    }
}

/// How names compare under one dialect.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Folding {
    insensitive: bool,
    /// MySQL with `lower_case_table_names = 0`: tables and databases match exactly, quoted or not.
    exact_tables: bool,
}

impl Folding {
    pub(crate) fn new(dialect: Dialect) -> Self {
        Self::with_rules(dialect, None)
    }

    /// MySQL compares columns, aliases and routines without regard to case; tables and databases
    /// follow the server's `lower_case_table_names`, and stay lenient while it is unknown.
    pub(crate) fn with_rules(dialect: Dialect, rules: Option<&NameRules>) -> Self {
        let mysql = matches!(dialect, Dialect::MySql(_));
        Self {
            insensitive: dialect == Dialect::Sqlite || mysql,
            exact_tables: mysql && rules.is_some_and(|r| r.lower_case_table_names == 0),
        }
    }

    /// The comparison key of a name written in a script.
    pub(crate) fn key(&self, name: &Name) -> String {
        if name.quoted && !self.insensitive {
            name.text.clone()
        } else {
            name.text.to_lowercase()
        }
    }

    /// The comparison key of a name the model holds (already as the catalog stores it).
    pub(crate) fn model_key(&self, name: &str) -> String {
        if self.insensitive {
            name.to_lowercase()
        } else {
            name.to_owned()
        }
    }

    pub(crate) fn matches(&self, model_name: &str, name: &Name) -> bool {
        self.model_key(model_name) == self.key(name)
    }

    /// Like [`matches`](Self::matches) for a schema (a MySQL database) or a relation, which the
    /// server's case rule for tables decides.
    pub(crate) fn matches_table(&self, model_name: &str, name: &Name) -> bool {
        if self.exact_tables {
            model_name == name.text
        } else {
            self.matches(model_name, name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_follows_the_engine() {
        let pg = Folding::new(Dialect::Postgres);
        let lite = Folding::new(Dialect::Sqlite);
        assert!(pg.matches("users", &Name::plain("USERS")));
        assert!(!pg.matches("Users", &Name::plain("Users")));
        assert!(pg.matches("Users", &Name::exact("Users")));
        assert!(!pg.matches("users", &Name::exact("USERS")));
        assert!(lite.matches("Users", &Name::exact("USERS")));
        assert!(lite.matches("users", &Name::plain("Users")));
    }
}
