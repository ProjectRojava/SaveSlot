//! Routines, triggers, rules, policies and privileges (Phase 14i). The server's own definition
//! is written as it is: it covers every option, and nothing is laid out again.

use crate::routine::parenthesised_when;
use std::collections::BTreeSet;

use saveslot_core::SchemaStatement;
use saveslot_model::{Body, Grant, Object, ObjectKey, ObjectKind};

use super::{DdlError, Generator};
use crate::ddl::find;
use crate::diff::{attached_to, grant_set, is_routine};

/// `CREATE FUNCTION` made to replace what is there.
fn or_replace(definition: &str) -> String {
    match definition.strip_prefix("CREATE ") {
        Some(rest) if !rest.starts_with("OR REPLACE") => format!("CREATE OR REPLACE {rest}"),
        _ => definition.to_owned(),
    }
}

/// Who may do something before any `GRANT`: the privileges a new object already has.
pub(super) fn built_in(kind: ObjectKind) -> Vec<Grant> {
    let privilege = match kind {
        ObjectKind::Function | ObjectKind::Procedure => "EXECUTE",
        ObjectKind::Type | ObjectKind::Domain => "USAGE",
        _ => return Vec::new(),
    };
    vec![Grant {
        grantee: "PUBLIC".into(),
        privilege: privilege.into(),
        grantable: false,
        column: None,
    }]
}

impl Generator<'_> {
    fn raw(&mut self, sql: &str, object: &str) {
        let sql = sql.trim().trim_end_matches(';').trim_end();
        self.w.out.push(SchemaStatement::new(sql, object));
    }

    /// `schema.name(types)` for routines, `name ON schema.table` for what hangs on a table, else
    /// `schema.name`: how statements name the object.
    pub(super) fn target(&self, key: &ObjectKey, o: &Object) -> Result<String, DdlError> {
        if let Body::Routine(r) = &o.body {
            let types: Vec<String> = r
                .argument_types
                .split(", ")
                .map(|t| self.type_name(t))
                .collect();
            return Ok(format!(
                "{}({})",
                self.w.qualified(&key.schema, &key.name)?,
                types.join(", ")
            ));
        }
        match attached_to(o) {
            Some(table) => Ok(format!(
                "{} ON {}",
                self.w.quote(&key.name)?,
                self.w.qualified(&key.schema, table)?
            )),
            None => self.w.qualified(&key.schema, &key.name),
        }
    }

    pub(super) fn create_code(&mut self, key: &ObjectKey, o: &Object) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let Some(definition) = o.source() else {
            return Err(Self::unsupported(&name, "its definition was not read"));
        };
        match &o.body {
            Body::Trigger(t) => {
                let definition = if self.cockroach {
                    parenthesised_when(definition)
                } else {
                    definition.to_owned()
                };
                self.raw(&definition, &name);
                if !t.enabled {
                    if self.cockroach {
                        return Err(Self::unsupported(
                            &name,
                            "CockroachDB cannot disable a trigger",
                        ));
                    }
                    let sql = format!(
                        "ALTER TABLE {} DISABLE TRIGGER {}",
                        self.w.qualified(&key.schema, &t.table.1)?,
                        self.w.quote(&key.name)?
                    );
                    self.w.push(sql, &name);
                }
            }
            _ => self.raw(definition, &name),
        }
        Ok(())
    }

    pub(super) fn replace_routine(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let o = find(self.right, key)?;
        let Some(definition) = o.source() else {
            return Err(Self::unsupported(&name, "its definition was not read"));
        };
        let sql = or_replace(definition);
        self.raw(&sql, &name);
        Ok(())
    }

    /// The statement that drops a routine, trigger, rule or policy.
    pub(super) fn drop_code(
        &mut self,
        key: &ObjectKey,
        destructive: &Option<String>,
    ) -> Result<(), DdlError> {
        if self.dropped_along.contains(key) {
            return Ok(());
        }
        let name = format!("{}.{}", key.schema, key.name);
        let target = self.target(key, find(self.left, key)?)?;
        let noun = noun(key.kind);
        let guard = if self.options.if_exists {
            "IF EXISTS "
        } else {
            ""
        };
        // CockroachDB refuses `CASCADE` on a function; its error says what depends on it.
        let cascade = if self.options.cascade && is_routine(key.kind) && !self.cockroach {
            " CASCADE"
        } else {
            ""
        };
        self.w.push_destructive(
            format!("DROP {noun} {guard}{target}{cascade}"),
            &name,
            destructive,
        );
        Ok(())
    }

    /// `GRANT` and `REVOKE` for the difference between `old` and `new`.
    pub(super) fn grants(
        &mut self,
        noun: &str,
        target: &str,
        old: &[Grant],
        new: &[Grant],
        object: &str,
    ) -> Result<(), DdlError> {
        let (old, new) = (grant_set(old), grant_set(new));
        type Key<'a> = (Option<&'a str>, &'a str, &'a str, bool);
        let difference = |a: &BTreeSet<Key<'_>>, b: &BTreeSet<Key<'_>>| {
            a.difference(b)
                .map(|g| (g.0.map(str::to_owned), g.1.to_owned(), g.2.to_owned(), g.3))
                .collect::<Vec<_>>()
        };
        for (verb, list) in [
            ("REVOKE", difference(&old, &new)),
            ("GRANT", difference(&new, &old)),
        ] {
            for (column, grantee, privilege, grantable) in list {
                let what = match &column {
                    Some(c) => format!("{privilege} ({})", self.w.quote(c)?),
                    None => privilege,
                };
                let who = if grantee == "PUBLIC" {
                    grantee
                } else {
                    self.w.quote(&grantee)?
                };
                let sql = if verb == "GRANT" {
                    let option = if grantable { " WITH GRANT OPTION" } else { "" };
                    format!("GRANT {what} ON {noun} {target} TO {who}{option}")
                } else {
                    format!("REVOKE {what} ON {noun} {target} FROM {who}")
                };
                self.w.out.push(SchemaStatement::new(sql, object));
            }
        }
        Ok(())
    }

    /// The privileges of an object that was just created and already has `had`.
    pub(super) fn new_grants(
        &mut self,
        key: &ObjectKey,
        o: &Object,
        had: &[Grant],
    ) -> Result<(), DdlError> {
        // Made again, it has only what is granted now: also who could use it before.
        let again = self.made_again.contains(key);
        if !self.options.grants && !again {
            return Ok(());
        }
        let Some(noun) = self.grant_noun(key.kind) else {
            return Ok(());
        };
        let target = self.target(key, o)?;
        let name = format!("{}.{}", key.schema, key.name);
        self.grants(noun, &target, had, &o.meta.grants, &name)
    }

    /// What `GRANT … ON` calls an object of `kind`, when it takes privileges.
    pub(super) fn grant_noun(&self, kind: ObjectKind) -> Option<&'static str> {
        Some(match kind {
            // A view is a `TABLE` to `GRANT`.
            ObjectKind::Table
            | ObjectKind::PartitionedTable
            | ObjectKind::View
            | ObjectKind::MaterializedView => "TABLE",
            ObjectKind::Sequence => "SEQUENCE",
            ObjectKind::Function => "FUNCTION",
            ObjectKind::Procedure => "PROCEDURE",
            ObjectKind::Type => "TYPE",
            ObjectKind::Domain if self.cockroach => "TYPE",
            ObjectKind::Domain => "DOMAIN",
            _ => return None,
        })
    }
}

/// What `DROP`, `COMMENT ON` and `ALTER` call the kind.
pub(super) fn noun(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Function => "FUNCTION",
        ObjectKind::Procedure => "PROCEDURE",
        ObjectKind::Trigger => "TRIGGER",
        ObjectKind::Rule => "RULE",
        ObjectKind::Policy => "POLICY",
        _ => "",
    }
}
