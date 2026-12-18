//! The grants editor's model (Phase 15p, AD-2): roles × privileges for one table, view, sequence
//! or schema, with grant option and column privileges. Edits change a copy; `statements` writes
//! the `GRANT`/`REVOKE` for the difference, which the dialog previews and runs unchanged.

use std::collections::BTreeSet;

use saveslot_core::{EngineKind, SchemaStatement, dialect_for};
use saveslot_model::Grant;

use crate::DraftError;

fn invalid(m: impl Into<String>) -> DraftError {
    DraftError::Invalid(m.into())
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
}

/// The privilege columns of a kind. CockroachDB has no `TRUNCATE`, `REFERENCES` or `TRIGGER` to
/// grant; PostgreSQL has them all.
pub fn privileges_for(engine: EngineKind, kind: GrantKind) -> &'static [&'static str] {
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
        let d = dialect_for(engine);
        let q = |n: &str| d.quote_ident(n).map_err(|e| invalid(e.to_string()));
        let (target, object) = match (kind, name) {
            (GrantKind::Schema, _) => (q(schema)?, schema.to_owned()),
            (_, Some(n)) => (format!("{}.{}", q(schema)?, q(n)?), format!("{schema}.{n}")),
            (_, None) => return Err(invalid("Grants need an object.")),
        };
        let mut all: BTreeSet<String> = roles.into_iter().collect();
        all.extend(grants.iter().map(|g| g.grantee.clone()));
        all.remove("PUBLIC");
        let roles = std::iter::once("PUBLIC".to_owned()).chain(all).collect();
        Ok(Self {
            engine,
            kind,
            target,
            object,
            original: grants.clone(),
            current: grants,
            roles,
            column_privileges: column_privileges && kind == GrantKind::Relation,
        })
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
                grantable: cell == Cell::WithGrantOption,
                column: None,
            });
        }
    }

    /// None → granted → granted with grant option → none (what a click does).
    pub fn cycle(&mut self, role: &str, privilege: &str) {
        let next = match self.cell(role, privilege) {
            Cell::None => Cell::Granted,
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
        let d = dialect_for(self.engine);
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
                let who = if *grantee == "PUBLIC" {
                    "PUBLIC".to_owned()
                } else {
                    quote(grantee)?
                };
                let noun = self.kind.noun();
                let sql = if verb == "GRANT" {
                    let option = if *grantable { " WITH GRANT OPTION" } else { "" };
                    format!("GRANT {what} ON {noun} {} TO {who}{option}", self.target)
                } else {
                    format!("REVOKE {what} ON {noun} {} FROM {who}", self.target)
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
}
