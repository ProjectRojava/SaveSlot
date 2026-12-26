//! Types, domains, extensions and partitions (Phase 14h). CockroachDB has no range types, cannot
//! alter a composite type, and runs each statement by itself, so what could fail half-way through
//! a replacement is refused before the first statement.

use saveslot_core::{Placement, SchemaStatement, sql_literal};
use saveslot_model::{Body, Column, DomainBody, Object, ObjectKey, ObjectKind, TypeShape};

use super::super::{DdlError, find, table_of};
use super::{Generator, noun_of};
use crate::diff::{columns_using, uses_type};
use crate::normalize::normalize_expression as norm;

/// What a replaced type is called until it is dropped.
fn renamed(name: &str) -> String {
    format!("{name}__old")
}

impl Generator<'_> {
    /// `CREATE TYPE`, `CREATE DOMAIN` or `CREATE EXTENSION`.
    pub(super) fn create_type(&mut self, key: &ObjectKey, object: &Object) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        match &object.body {
            Body::Type(t) => {
                let body = match &t.shape {
                    TypeShape::Enum(labels) => {
                        let labels: Vec<_> = labels.iter().map(|l| sql_literal(l)).collect();
                        format!("ENUM ({})", labels.join(", "))
                    }
                    TypeShape::Composite(attributes) => {
                        let mut list = Vec::new();
                        for a in attributes {
                            list.push(format!(
                                "{} {}",
                                self.w.quote(&a.name)?,
                                self.type_name(&a.type_name)
                            ));
                        }
                        format!("({})", list.join(", "))
                    }
                    TypeShape::Range { subtype } => {
                        if self.cockroach {
                            return Err(Self::unsupported(&name, "CockroachDB has no range types"));
                        }
                        format!("RANGE (SUBTYPE = {})", self.type_name(subtype))
                    }
                };
                self.w
                    .push(format!("CREATE TYPE {qualified} AS {body}"), &name);
            }
            Body::Domain(d) => self.create_domain(&qualified, d, &name)?,
            Body::Generic(g) if key.kind == ObjectKind::Extension => {
                if self.cockroach {
                    return Err(Self::unsupported(
                        &name,
                        "CockroachDB manages its extensions",
                    ));
                }
                let guard = if self.options.if_not_exists {
                    "IF NOT EXISTS "
                } else {
                    ""
                };
                let mut sql = format!(
                    "CREATE EXTENSION {guard}{} WITH SCHEMA {}",
                    self.w.quote(&key.name)?,
                    self.w.quote(&key.schema)?
                );
                if let Some((_, version)) = g.attrs.iter().find(|(k, _)| k == "version") {
                    sql.push_str(&format!(" VERSION {}", sql_literal(version)));
                }
                self.w.out.push(SchemaStatement::new(sql, &name));
            }
            _ => return Err(Self::unsupported(&name, "it was not read")),
        }
        Ok(())
    }

    fn create_domain(
        &mut self,
        qualified: &str,
        d: &DomainBody,
        name: &str,
    ) -> Result<(), DdlError> {
        let mut sql = format!(
            "CREATE DOMAIN {qualified} AS {}",
            self.type_name(&d.base_type)
        );
        if let Some(default) = &d.default {
            sql.push_str(&format!(" DEFAULT {default}"));
        }
        if d.not_null {
            sql.push_str(" NOT NULL");
        }
        for (constraint, definition) in &d.checks {
            sql.push_str(&format!(
                " CONSTRAINT {} {definition}",
                self.w.quote(constraint)?
            ));
        }
        self.w.push(sql, name);
        Ok(())
    }

    /// `ADD VALUE`. A value cannot be used in the transaction that adds it, so one that a later
    /// statement names runs on its own (see [`run_new_values_alone`]).
    pub(super) fn add_value(
        &mut self,
        key: &ObjectKey,
        label: &str,
        before: Option<&str>,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let mut sql = format!(
            "ALTER TYPE {} ADD VALUE {}",
            self.w.qualified(&key.schema, &key.name)?,
            sql_literal(label)
        );
        if let Some(before) = before {
            sql.push_str(&format!(" BEFORE {}", sql_literal(before)));
        }
        self.added.push((self.w.out.len(), sql_literal(label)));
        self.w.out.push(SchemaStatement::new(sql, &name));
        Ok(())
    }

    pub(super) fn alter_attributes(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let prefix = format!("ALTER TYPE {}", self.w.qualified(&key.schema, &key.name)?);
        let attributes = |side| match &find(side, key)?.body {
            Body::Type(t) => match &t.shape {
                TypeShape::Composite(a) => Ok(a.clone()),
                _ => Err(Self::unsupported(&name, "it is not a composite type")),
            },
            _ => Err(Self::unsupported(&name, "it was not read")),
        };
        let (old, new) = (attributes(self.left)?, attributes(self.right)?);
        for a in &old {
            let attribute = self.w.quote(&a.name)?;
            match new.iter().find(|n| n.name == a.name) {
                None => self
                    .w
                    .push(format!("{prefix} DROP ATTRIBUTE {attribute}"), &name),
                Some(n) if n.type_name != a.type_name => {
                    let kind = self.type_name(&n.type_name);
                    self.w.push(
                        format!("{prefix} ALTER ATTRIBUTE {attribute} SET DATA TYPE {kind}"),
                        &name,
                    );
                }
                Some(_) => {}
            }
        }
        for a in new.iter().filter(|n| old.iter().all(|o| o.name != n.name)) {
            let attribute = self.w.quote(&a.name)?;
            let kind = self.type_name(&a.type_name);
            self.w
                .push(format!("{prefix} ADD ATTRIBUTE {attribute} {kind}"), &name);
        }
        Ok(())
    }

    pub(super) fn alter_domain(
        &mut self,
        key: &ObjectKey,
        risk: &Option<String>,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let prefix = format!("ALTER DOMAIN {}", self.w.qualified(&key.schema, &key.name)?);
        let domain = |side| match &find(side, key)?.body {
            Body::Domain(d) => Ok(d.clone()),
            _ => Err(Self::unsupported(&name, "it was not read")),
        };
        let (old, new) = (domain(self.left)?, domain(self.right)?);
        if old.default.as_deref().map(norm) != new.default.as_deref().map(norm) {
            let action = match &new.default {
                Some(d) => format!("SET DEFAULT {d}"),
                None => "DROP DEFAULT".to_owned(),
            };
            self.w.push(format!("{prefix} {action}"), &name);
        }
        let same = |list: &[(String, String)], check: &(String, String)| {
            list.iter()
                .any(|(n, d)| *n == check.0 && norm(d) == norm(&check.1))
        };
        for check in old.checks.iter().filter(|c| !same(&new.checks, c)) {
            let constraint = self.w.quote(&check.0)?;
            self.w
                .push(format!("{prefix} DROP CONSTRAINT {constraint}"), &name);
        }
        if old.not_null != new.not_null {
            let action = if new.not_null { "SET" } else { "DROP" };
            self.w.push_destructive(
                format!("{prefix} {action} NOT NULL"),
                &name,
                &risk.clone().filter(|_| new.not_null),
            );
        }
        for check in new.checks.iter().filter(|c| !same(&old.checks, c)) {
            let constraint = self.w.quote(&check.0)?;
            self.w.push_destructive(
                format!("{prefix} ADD CONSTRAINT {constraint} {}", check.1),
                &name,
                risk,
            );
        }
        Ok(())
    }

    /// Put a new type where the old one is, converting the columns that keep using it.
    pub(super) fn replace_type(
        &mut self,
        key: &ObjectKey,
        risk: &Option<String>,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let qualified = self.w.qualified(&key.schema, &key.name)?;
        let noun = noun_of(key, &name)?;
        let used_by = self.left.model.schemas.iter().find_map(|s| {
            s.objects
                .iter()
                .find(|o| {
                    crate::diff::made_of(o)
                        .iter()
                        .any(|part| uses_type(part, &key.schema, &key.name))
                })
                .map(|o| format!("{}.{}", s.name, o.meta.name))
        });
        if let Some(other) = used_by {
            return Err(Self::unsupported(
                &name,
                format!("{other} is made of it, so it cannot be replaced"),
            ));
        }
        // What stays: the column is there on both sides and still of this type.
        let kept: Vec<(ObjectKey, Column, Column)> =
            columns_using(self.left.model, &key.schema, &key.name)
                .into_iter()
                .filter_map(|(schema, table, column)| {
                    let table = ObjectKey {
                        kind: ObjectKind::Table,
                        schema,
                        name: table,
                        qualifier: String::new(),
                    };
                    let column_of = |side| {
                        table_of(side, &table)
                            .or_else(|_| {
                                table_of(
                                    side,
                                    &ObjectKey {
                                        kind: ObjectKind::PartitionedTable,
                                        ..table.clone()
                                    },
                                )
                            })
                            .ok()?
                            .columns
                            .iter()
                            .find(|c| c.name == column)
                            .cloned()
                    };
                    let (old, new) = (column_of(self.left)?, column_of(self.right)?);
                    uses_type(&new.type_name, &key.schema, &key.name).then_some((table, old, new))
                })
                .collect();
        let shape = |side| match &find(side, key)?.body {
            Body::Type(t) => Ok(Some(t.shape.clone())),
            _ => Ok::<_, DdlError>(None),
        };
        let (old, new) = (shape(self.left)?, shape(self.right)?);
        // Values go over as text, which only fits a type that reads the old one's text.
        let range = matches!(old, Some(TypeShape::Range { .. }));
        let composite = matches!(old, Some(TypeShape::Composite(_)));
        if !kept.is_empty() && (range || composite || old.is_some() && new.is_none()) {
            return Err(Self::unsupported(
                &name,
                "columns use it and their values cannot be converted",
            ));
        }
        let object = find(self.right, key)?;
        if range {
            // A range type brings functions named after it, which a rename would leave behind.
            self.w
                .push_destructive(format!("DROP TYPE {qualified}"), &name, risk);
            self.replaced_types.push(key.clone());
            self.create_type(key, object)?;
            return self.describe(key, noun, qualified, object);
        }
        let old_name = self.w.quote(&renamed(&key.name))?;
        self.w.push_destructive(
            format!("ALTER {noun} {qualified} RENAME TO {old_name}"),
            &name,
            risk,
        );
        self.create_type(key, object)?;
        self.describe(key, noun, qualified.clone(), object)?;
        for (table, _, new) in &kept {
            self.check_retype(table, &new.name)?;
        }
        for (table, old, new) in kept {
            let target = format!(
                "ALTER TABLE {}",
                self.w.qualified(&table.schema, &table.name)?
            );
            let column = self.w.quote(&new.name)?;
            if old.default.is_some() {
                self.w.push(
                    format!("{target} ALTER COLUMN {column} DROP DEFAULT"),
                    &name,
                );
            }
            let array = if new.type_name.ends_with("[]") {
                "[]"
            } else {
                ""
            };
            self.w.push_destructive(
                format!(
                    "{target} ALTER COLUMN {column} TYPE {qualified}{array} \
                     USING {column}::text{array}::{qualified}{array}"
                ),
                &name,
                risk,
            );
            if let Some(default) = &new.default {
                self.w.push(
                    format!("{target} ALTER COLUMN {column} SET DEFAULT {default}"),
                    &name,
                );
            }
        }
        Ok(())
    }

    pub(super) fn drop_replaced(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        if self.replaced_types.contains(key) {
            return Ok(());
        }
        let name = format!("{}.{}", key.schema, key.name);
        let noun = noun_of(key, &name)?;
        let old = self.w.qualified(&key.schema, &renamed(&key.name))?;
        self.w.push(format!("DROP {noun} {old}"), &name);
        Ok(())
    }

    pub(super) fn update_extension(&mut self, key: &ObjectKey) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let version = match &find(self.right, key)?.body {
            Body::Generic(g) => g.attrs.iter().find(|(k, _)| k == "version"),
            _ => None,
        };
        let Some((_, version)) = version else {
            return Err(Self::unsupported(&name, "its version was not read"));
        };
        let sql = format!(
            "ALTER EXTENSION {} UPDATE TO {}",
            self.w.quote(&key.name)?,
            sql_literal(version)
        );
        self.w.out.push(SchemaStatement::new(sql, &name));
        Ok(())
    }

    /// `ATTACH PARTITION` (from the right side) or `DETACH PARTITION` (from the left).
    pub(super) fn move_partition(
        &mut self,
        key: &ObjectKey,
        attach: bool,
        risk: &Option<String>,
    ) -> Result<(), DdlError> {
        let name = format!("{}.{}", key.schema, key.name);
        let side = if attach { self.right } else { self.left };
        let partition = table_of(side, key)?.partition.clone().unwrap_or_default();
        let Some(((schema, parent), bound)) = partition.parent.zip(partition.bound) else {
            return Err(Self::unsupported(&name, "its bound was not read"));
        };
        let parent = self.w.qualified(&schema, &parent)?;
        let child = self.w.qualified(&key.schema, &key.name)?;
        let action = if attach {
            format!("ATTACH PARTITION {child} {bound}")
        } else {
            format!("DETACH PARTITION {child}")
        };
        self.w
            .push_destructive(format!("ALTER TABLE {parent} {action}"), &name, risk);
        Ok(())
    }
}

/// A new enum value is usable only once committed: the `ADD VALUE` of one that a later statement
/// names is run outside the transaction.
pub(super) fn run_new_values_alone(out: &mut [SchemaStatement], added: &[(usize, String)]) {
    for (at, literal) in added {
        let used = out
            .iter()
            .skip(at + 1)
            .any(|s| s.sql.contains(literal.as_str()));
        if let Some(statement) = out.get_mut(*at).filter(|_| used) {
            statement.placement = Placement::Alone;
        }
    }
}
