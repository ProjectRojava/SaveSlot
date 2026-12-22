//! The grants editor's model (Phase 15p, AD-2): roles × privileges for one table, view, sequence
//! or schema, with grant option and column privileges. Edits change a copy; `statements` writes
//! the `GRANT`/`REVOKE` for the difference, which the dialog previews and runs unchanged.

use std::collections::BTreeSet;

use saveslot_core::{Dialect, EngineKind, SchemaStatement, dialect_for};
use saveslot_model::Grant;

use crate::DraftError;

fn invalid(m: impl Into<String>) -> DraftError {
    DraftError::Invalid(m.into())
}

/// MySQL and MariaDB: accounts have hosts, the grant option belongs to the object and not to
/// one privilege, and there is no `PUBLIC`, sequence or default privilege.
fn mysql_family(engine: EngineKind) -> bool {
    matches!(engine, EngineKind::MySql | EngineKind::MariaDb)
}

/// The column that stands for `WITH GRANT OPTION` on MySQL and MariaDB.
const GRANT_OPTION: &str = "GRANT OPTION";

/// `'user'@'host'` for a MySQL or MariaDB account written `user@host`, split at the last `@`
/// (the host is `%` when left out; an empty host names a MariaDB role).
pub fn account_sql(d: &dyn Dialect, name: &str) -> Result<String, DraftError> {
    let (user, host) = name.rsplit_once('@').unwrap_or((name, "%"));
    // An anonymous account has an empty user and a host; nothing at all is not an account.
    if user.is_empty() && (host.is_empty() || !name.contains('@')) {
        return Err(invalid("The account needs a name."));
    }
    Ok(if host.is_empty() {
        d.literal(user)
    } else {
        format!("{}@{}", d.literal(user), d.literal(host))
    })
}

/// What the grants are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantKind {
    /// A table, view or materialized view.
    Relation,
    Sequence,
    Schema,
}

impl GrantKind {
    fn noun(self) -> &'static str {
        match self {
            GrantKind::Relation => "TABLE",
            GrantKind::Sequence => "SEQUENCE",
            GrantKind::Schema => "SCHEMA",
        }
    }
}

/// One cell of the matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    None,
    Granted,
    WithGrantOption,
}

#[derive(Debug, Clone)]
pub struct GrantsEditor {
    engine: EngineKind,
    kind: GrantKind,
    /// `"schema"."name"`, or the schema's name quoted.
    target: String,
    object: String,
    original: Vec<Grant>,
    current: Vec<Grant>,
    roles: Vec<String>,
    column_privileges: bool,
    /// Quotes names and accounts; MySQL's follows the session's SQL mode.
    dialect: &'static dyn Dialect,
    /// MySQL database grants: the target with `_` and `%` escaped (they are wildcards there),
    /// and the accounts whose grant the server holds under the plain name.
    escaped_target: Option<String>,
    literal_for: BTreeSet<String>,
}

/// The privilege columns of a kind. CockroachDB has no `TRUNCATE`, `REFERENCES` or `TRIGGER` to
/// grant; PostgreSQL has them all.
pub fn privileges_for(engine: EngineKind, kind: GrantKind) -> &'static [&'static str] {
    if mysql_family(engine) {
        return match kind {
            GrantKind::Relation => &[
                "SELECT",
                "INSERT",
                "UPDATE",
                "DELETE",
                "CREATE",
                "DROP",
                "ALTER",
                "INDEX",
                "REFERENCES",
                "TRIGGER",
                GRANT_OPTION,
            ],
            GrantKind::Schema => &[
                "SELECT",
                "INSERT",
                "UPDATE",
                "DELETE",
                "CREATE",
                "DROP",
                "ALTER",
                "INDEX",
                "REFERENCES",
                "TRIGGER",
                "EXECUTE",
                "CREATE VIEW",
                GRANT_OPTION,
            ],
            GrantKind::Sequence => &[],
        };
    }
    match (kind, engine == EngineKind::Postgres) {
        (GrantKind::Relation, true) => &[
            "SELECT",
            "INSERT",
            "UPDATE",
            "DELETE",
            "TRUNCATE",
            "REFERENCES",
            "TRIGGER",
        ],
        (GrantKind::Relation, false) => &["SELECT", "INSERT", "UPDATE", "DELETE"],
        (GrantKind::Sequence, _) => &["USAGE", "SELECT", "UPDATE"],
        (GrantKind::Schema, _) => &["USAGE", "CREATE"],
    }
}

impl GrantsEditor {
    /// `grants` are what the server holds now; `roles` the names that may be given privileges
    /// (`PUBLIC` is always offered). `column_privileges` is whether the engine has them.
    pub fn new(
        engine: EngineKind,
        kind: GrantKind,
        schema: &str,
        name: Option<&str>,
        grants: Vec<Grant>,
        roles: Vec<String>,
        column_privileges: bool,
    ) -> Result<Self, DraftError> {
        if mysql_family(engine) && kind == GrantKind::Sequence {
            return Err(invalid("This server grants nothing on sequences."));
        }
        let d = dialect_for(engine);
        let q = |n: &str| d.quote_ident(n).map_err(|e| invalid(e.to_string()));
        let (target, object) = match (kind, name) {
            (GrantKind::Schema, _) if mysql_family(engine) => {
                (format!("{}.*", q(schema)?), schema.to_owned())
            }
            (GrantKind::Schema, _) => (q(schema)?, schema.to_owned()),
            (_, Some(n)) => (format!("{}.{}", q(schema)?, q(n)?), format!("{schema}.{n}")),
            (_, None) => return Err(invalid("Grants need an object.")),
        };
        let mut all: BTreeSet<String> = roles.into_iter().collect();
        all.extend(grants.iter().map(|g| g.grantee.clone()));
        all.remove("PUBLIC");
        let everyone = (!mysql_family(engine)).then(|| "PUBLIC".to_owned());
        let roles = everyone.into_iter().chain(all).collect();
        Ok(Self {
            engine,
            kind,
            target,
            object,
            original: grants.clone(),
            current: grants,
            roles,
            column_privileges: column_privileges && kind == GrantKind::Relation,
            dialect: d,
            escaped_target: None,
            literal_for: BTreeSet::new(),
        })
    }

    /// How the server takes this MySQL database grant: `escape` unless it reads names literally
    /// (`partial_revokes`), and `literal_for` the accounts already granted on the plain name,
    /// which a `REVOKE` must repeat.
    pub fn with_schema_form(mut self, escape: bool, literal_for: Vec<String>) -> Self {
        let escaped = self.object.replace('_', "\\_").replace('%', "\\%");
        self.escaped_target = (escape
            && mysql_family(self.engine)
            && self.kind == GrantKind::Schema
            && escaped != self.object)
            .then(|| self.dialect.quote_ident(&escaped).ok())
            .flatten()
            .map(|quoted| format!("{quoted}.*"));
        self.literal_for = literal_for.into_iter().collect();
        self
    }

    /// Quote with the session's own dialect (MySQL strings depend on its SQL mode).
    pub fn with_dialect(mut self, dialect: &'static dyn Dialect) -> Self {
        self.dialect = dialect;
        self
    }

    /// Whether this is a schema whose future objects can be given privileges in advance.
    pub fn has_default_privileges(&self) -> bool {
        self.kind == GrantKind::Schema && !mysql_family(self.engine)
    }

    pub fn privileges(&self) -> &'static [&'static str] {
        privileges_for(self.engine, self.kind)
    }

    pub fn roles(&self) -> &[String] {
        &self.roles
    }

    pub fn has_column_privileges(&self) -> bool {
        self.column_privileges
    }

    fn whole(&self, role: &str, privilege: &str) -> Option<&Grant> {
        self.current
            .iter()
            .find(|g| g.column.is_none() && g.grantee == role && g.privilege == privilege)
    }

    pub fn cell(&self, role: &str, privilege: &str) -> Cell {
        match self.whole(role, privilege) {
            None => Cell::None,
            Some(g) if g.grantable => Cell::WithGrantOption,
            Some(_) => Cell::Granted,
        }
    }

    pub fn set(&mut self, role: &str, privilege: &str, cell: Cell) {
        if !self.privileges().contains(&privilege) || !self.roles.iter().any(|r| r == role) {
            return;
        }
        self.current
            .retain(|g| !(g.column.is_none() && g.grantee == role && g.privilege == privilege));
        if cell != Cell::None {
            self.current.push(Grant {
                grantee: role.to_owned(),
                privilege: privilege.to_owned(),
                grantable: cell == Cell::WithGrantOption && !mysql_family(self.engine),
                column: None,
            });
        }
    }

    /// None → granted → granted with grant option → none (what a click does).
    pub fn cycle(&mut self, role: &str, privilege: &str) {
        let next = match self.cell(role, privilege) {
            Cell::None => Cell::Granted,
            Cell::Granted if mysql_family(self.engine) => Cell::None,
            Cell::Granted => Cell::WithGrantOption,
            Cell::WithGrantOption => Cell::None,
        };
        self.set(role, privilege, next);
    }

    /// The column privileges as lines the user can edit: `role: PRIVILEGE (col, col)`.
    pub fn column_text(&self) -> String {
        let mut groups: Vec<(String, String, Vec<String>)> = Vec::new();
        for g in self.current.iter().filter(|g| g.column.is_some()) {
            let col = g.column.clone().unwrap_or_default();
            match groups
                .iter_mut()
                .find(|(r, p, _)| *r == g.grantee && *p == g.privilege)
            {
                Some((_, _, cols)) => cols.push(col),
                None => groups.push((g.grantee.clone(), g.privilege.clone(), vec![col])),
            }
        }
        groups
            .into_iter()
            .map(|(r, p, c)| format!("{r}: {p} ({})", c.join(", ")))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Replace the column privileges with those written in `text` (one `role: PRIVILEGE (a, b)`
    /// per line). Columns keep the grant option they had, if any.
    pub fn set_column_text(&mut self, text: &str) -> Result<(), DraftError> {
        if !self.column_privileges {
            return if text.trim().is_empty() {
                Ok(())
            } else {
                Err(invalid("This server has no column privileges."))
            };
        }
        let mut parsed = Vec::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (role, rest) = line.split_once(':').ok_or_else(|| {
                invalid(format!("`{line}`: write role: PRIVILEGE (column, column)"))
            })?;
            let (privilege, cols) = rest
                .split_once('(')
                .ok_or_else(|| invalid(format!("`{line}`: the columns go in parentheses")))?;
            let cols = cols
                .strip_suffix(')')
                .ok_or_else(|| invalid(format!("`{line}`: close the parentheses")))?;
            let (role, privilege) = (role.trim(), privilege.trim().to_ascii_uppercase());
            if !["SELECT", "INSERT", "UPDATE", "REFERENCES"].contains(&privilege.as_str()) {
                return Err(invalid(format!(
                    "{privilege} cannot be granted on a column."
                )));
            }
            if !self.roles.iter().any(|r| r == role) {
                return Err(invalid(format!("{role} is not a role here.")));
            }
            for c in cols.split(',').map(str::trim).filter(|c| !c.is_empty()) {
                let grantable = self.current.iter().any(|g| {
                    g.column.as_deref() == Some(c)
                        && g.grantee == role
                        && g.privilege == privilege
                        && g.grantable
                });
                parsed.push(Grant {
                    grantee: role.to_owned(),
                    privilege: privilege.clone(),
                    grantable,
                    column: Some(c.to_owned()),
                });
            }
        }
        self.current.retain(|g| g.column.is_none());
        self.current.extend(parsed);
        Ok(())
    }

    pub fn is_unchanged(&self) -> bool {
        key_set(&self.original) == key_set(&self.current)
    }

    /// `REVOKE`s then `GRANT`s for the difference between what the server has and the matrix.
    pub fn statements(&self) -> Result<Vec<SchemaStatement>, DraftError> {
        let d = self.dialect;
        let quote = |n: &str| d.quote_ident(n).map_err(|e| invalid(e.to_string()));
        let (old, new) = (key_set(&self.original), key_set(&self.current));
        let mut out = Vec::new();
        for (verb, list) in [
            ("REVOKE", old.difference(&new)),
            ("GRANT", new.difference(&old)),
        ] {
            for (column, grantee, privilege, grantable) in list {
                let what = match column {
                    Some(c) => format!("{privilege} ({})", quote(c)?),
                    None => (*privilege).to_owned(),
                };
                let who = if mysql_family(self.engine) {
                    account_sql(d, grantee)?
                } else if *grantee == "PUBLIC" {
                    "PUBLIC".to_owned()
                } else {
                    quote(grantee)?
                };
                // MySQL names the object alone: `db`.`t` or `db`.*.
                let on = if mysql_family(self.engine) {
                    match &self.escaped_target {
                        Some(escaped) if !self.literal_for.contains(*grantee) => escaped.clone(),
                        _ => self.target.clone(),
                    }
                } else {
                    format!("{} {}", self.kind.noun(), self.target)
                };
                let sql = if verb == "GRANT" {
                    let option = if *grantable { " WITH GRANT OPTION" } else { "" };
                    format!("GRANT {what} ON {on} TO {who}{option}")
                } else {
                    format!("REVOKE {what} ON {on} FROM {who}")
                };
                out.push(SchemaStatement::new(sql, self.object.clone()));
            }
        }
        Ok(out)
    }
}

type Key<'a> = (Option<&'a str>, &'a str, &'a str, bool);

fn key_set(grants: &[Grant]) -> BTreeSet<Key<'_>> {
    grants
        .iter()
        .map(|g| {
            (
                g.column.as_deref(),
                g.grantee.as_str(),
                g.privilege.as_str(),
                g.grantable,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(who: &str, p: &str, option: bool) -> Grant {
        Grant {
            grantee: who.into(),
            privilege: p.into(),
            grantable: option,
            column: None,
        }
    }

    fn editor(engine: EngineKind, grants: Vec<Grant>) -> GrantsEditor {
        GrantsEditor::new(
            engine,
            GrantKind::Relation,
            "app",
            Some("orders"),
            grants,
            vec!["alice".into(), "bob".into()],
            engine == EngineKind::Postgres,
        )
        .unwrap()
    }

    fn sql(e: &GrantsEditor) -> Vec<String> {
        e.statements().unwrap().into_iter().map(|s| s.sql).collect()
    }

    #[test]
    fn clicking_cycles_a_cell_and_the_difference_becomes_grant_and_revoke() {
        let mut e = editor(
            EngineKind::Postgres,
            vec![
                grant("alice", "SELECT", false),
                grant("bob", "DELETE", false),
            ],
        );
        assert!(e.is_unchanged() && sql(&e).is_empty());
        e.cycle("alice", "SELECT"); // → with grant option
        e.cycle("bob", "DELETE"); // → with option
        e.cycle("bob", "DELETE"); // → none
        e.cycle("PUBLIC", "SELECT"); // → granted
        assert_eq!(
            sql(&e),
            [
                r#"REVOKE SELECT ON TABLE "app"."orders" FROM "alice""#,
                r#"REVOKE DELETE ON TABLE "app"."orders" FROM "bob""#,
                r#"GRANT SELECT ON TABLE "app"."orders" TO PUBLIC"#,
                r#"GRANT SELECT ON TABLE "app"."orders" TO "alice" WITH GRANT OPTION"#,
            ]
        );
        // Back to where it was: nothing to run.
        e.cycle("PUBLIC", "SELECT");
        e.cycle("PUBLIC", "SELECT");
        e.set("alice", "SELECT", Cell::Granted);
        e.set("bob", "DELETE", Cell::Granted);
        assert!(e.is_unchanged() && sql(&e).is_empty());
    }

    #[test]
    fn privileges_the_engine_does_not_have_are_not_offered_and_unknown_ones_are_left_alone() {
        let crdb = editor(EngineKind::Cockroach, Vec::new());
        assert_eq!(crdb.privileges(), ["SELECT", "INSERT", "UPDATE", "DELETE"]);
        let mut e = editor(
            EngineKind::Postgres,
            vec![grant("alice", "MAINTAIN", false)],
        );
        e.set("alice", "SELECT", Cell::Granted);
        e.set("alice", "BOGUS", Cell::Granted);
        assert_eq!(
            sql(&e),
            [r#"GRANT SELECT ON TABLE "app"."orders" TO "alice""#]
        );
        let mut schema = GrantsEditor::new(
            EngineKind::Postgres,
            GrantKind::Schema,
            "app",
            None,
            Vec::new(),
            vec!["alice".into()],
            true,
        )
        .unwrap();
        schema.set("alice", "USAGE", Cell::WithGrantOption);
        assert_eq!(
            sql(&schema),
            [r#"GRANT USAGE ON SCHEMA "app" TO "alice" WITH GRANT OPTION"#]
        );
        assert!(
            GrantsEditor::new(
                EngineKind::Postgres,
                GrantKind::Relation,
                "app",
                None,
                Vec::new(),
                Vec::new(),
                true
            )
            .is_err()
        );
    }

    #[test]
    fn column_privileges_are_written_and_read_back_as_text() {
        let mut e = editor(EngineKind::Postgres, Vec::new());
        e.set_column_text("alice: select (id, total)\nbob: UPDATE (total)")
            .unwrap();
        assert_eq!(
            sql(&e),
            [
                r#"GRANT SELECT ("id") ON TABLE "app"."orders" TO "alice""#,
                r#"GRANT SELECT ("total") ON TABLE "app"."orders" TO "alice""#,
                r#"GRANT UPDATE ("total") ON TABLE "app"."orders" TO "bob""#,
            ]
        );
        assert_eq!(
            e.column_text(),
            "alice: SELECT (id, total)\nbob: UPDATE (total)"
        );
        assert!(e.set_column_text("nobody: SELECT (id)").is_err());
        assert!(e.set_column_text("alice: DELETE (id)").is_err());
        assert!(e.set_column_text("alice SELECT").is_err());
        assert!(
            editor(EngineKind::Cockroach, Vec::new())
                .set_column_text("alice: SELECT (id)")
                .is_err()
        );
        // A hostile column name is quoted, not written raw.
        let mut h = editor(EngineKind::Postgres, Vec::new());
        h.set_column_text(r#"alice: SELECT (a"b)"#).unwrap();
        assert!(sql(&h)[0].contains(r#""a""b""#), "{:?}", sql(&h));
    }

    #[test]
    fn a_mysql_account_is_quoted_as_user_at_host() {
        let d = dialect_for(EngineKind::MySql);
        let sql = |n: &str| account_sql(d, n).unwrap();
        assert_eq!(sql("bob"), "'bob'@'%'");
        assert_eq!(sql("bob@localhost"), "'bob'@'localhost'");
        // The last `@` splits: a user name may hold one.
        assert_eq!(sql("a@b@10.0.0.%"), "'a@b'@'10.0.0.%'");
        assert_eq!(sql(r"o'k\x@h"), r"'o''k\\x'@'h'");
        // MariaDB's roles have no host.
        assert_eq!(sql("r@"), "'r'");
        assert_eq!(sql("@localhost"), "''@'localhost'");
        assert!(account_sql(d, "").is_err());
        assert!(account_sql(d, "@").is_err());
    }

    fn mysql(kind: GrantKind, grants: Vec<Grant>) -> GrantsEditor {
        let name = (kind == GrantKind::Relation).then_some("o`rders");
        GrantsEditor::new(
            EngineKind::MySql,
            kind,
            "app",
            name,
            grants,
            vec!["u@h".into(), "r@".into()],
            false,
        )
        .unwrap()
    }

    #[test]
    fn mysql_grants_name_accounts_and_objects_their_way() {
        let mut e = mysql(
            GrantKind::Relation,
            vec![
                grant("u@h", "SELECT", false),
                grant("u@h", "GRANT OPTION", false),
            ],
        );
        assert_eq!(
            e.privileges(),
            [
                "SELECT",
                "INSERT",
                "UPDATE",
                "DELETE",
                "CREATE",
                "DROP",
                "ALTER",
                "INDEX",
                "REFERENCES",
                "TRIGGER",
                "GRANT OPTION"
            ]
        );
        assert_eq!(e.roles(), ["r@", "u@h"], "no PUBLIC");
        assert!(!e.has_default_privileges());
        // The grant option is its own column, not a third state of each privilege.
        e.cycle("u@h", "SELECT");
        assert_eq!(e.cell("u@h", "SELECT"), Cell::None);
        e.cycle("u@h", "GRANT OPTION");
        e.cycle("r@", "INSERT");
        assert_eq!(e.cell("r@", "INSERT"), Cell::Granted);
        assert_eq!(
            sql(&e),
            [
                "REVOKE GRANT OPTION ON `app`.`o``rders` FROM 'u'@'h'",
                "REVOKE SELECT ON `app`.`o``rders` FROM 'u'@'h'",
                "GRANT INSERT ON `app`.`o``rders` TO 'r'",
            ]
        );
        let mut s = mysql(GrantKind::Schema, Vec::new());
        assert!(s.privileges().contains(&"CREATE VIEW") && s.privileges().contains(&"EXECUTE"));
        s.cycle("u@h", "CREATE VIEW");
        s.cycle("u@h", "GRANT OPTION");
        assert_eq!(
            sql(&s),
            [
                "GRANT CREATE VIEW ON `app`.* TO 'u'@'h'",
                "GRANT GRANT OPTION ON `app`.* TO 'u'@'h'",
            ]
        );
        assert!(
            GrantsEditor::new(
                EngineKind::MariaDb,
                GrantKind::Sequence,
                "app",
                Some("s"),
                Vec::new(),
                Vec::new(),
                false
            )
            .is_err()
        );
    }

    #[test]
    fn a_database_grant_escapes_wildcards_unless_the_account_holds_the_plain_name() {
        let mut e = GrantsEditor::new(
            EngineKind::MySql,
            GrantKind::Schema,
            "a_b%c",
            None,
            vec![grant("old@h", "SELECT", false)],
            vec!["new@h".into()],
            false,
        )
        .unwrap()
        .with_schema_form(true, vec!["old@h".into()]);
        e.cycle("old@h", "SELECT");
        e.cycle("new@h", "SELECT");
        assert_eq!(
            sql(&e),
            [
                "REVOKE SELECT ON `a_b%c`.* FROM 'old'@'h'",
                r"GRANT SELECT ON `a\_b\%c`.* TO 'new'@'h'",
            ]
        );
    }
}
