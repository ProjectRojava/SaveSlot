//! Fill the object model from a SQLite schema (phase 10.5/10.6). One call per schema: the
//! pipeline above steps through schemas one at a time.

use saveslot_core::definitions::{parse_index_definition, parse_sqlite_table, unquote};
use saveslot_core::{CoreError, RelationKind};
use saveslot_model::{
    Body, Constraint, ConstraintKind, GeneratedColumn, GenericBody, Level, Object, ObjectId,
    ObjectKind, RelationStats, SchemaModel, TriggerBody, ViewBody, body_from_description, kind_of,
};

use crate::Engine;

impl Engine {
    /// The change detector of one schema: SQLite bumps `schema_version` on every schema change.
    /// The prefix is bumped when a model of the same schema gets another meaning, so that one an
    /// older version cached is read again: since `2:` a key column is `NOT NULL` only if declared.
    pub fn schema_fingerprint(&self, schema: &str) -> Result<String, CoreError> {
        // A statement, not `pragma_schema_version(…)`: that function takes no schema argument.
        let quoted = self.check_schema(schema)?;
        let rows = self.rows(&format!("PRAGMA {quoted}.schema_version"), &[])?;
        rows.first()
            .and_then(|r| r.first().cloned().flatten())
            .map(|version| format!("2:{version}"))
            .ok_or_else(|| CoreError::Invalid(format!("no schema named {schema}")))
    }

    /// Pages used by a table and by its indexes, from the `dbstat` virtual table. A SQLite built
    /// without it reports nothing rather than failing.
    pub fn relation_stats(&self, schema: &str, name: &str) -> Result<RelationStats, CoreError> {
        let quoted = self.check_schema(schema)?;
        let sum = |sql: String| -> Option<u64> {
            let rows = self.rows(&sql, &[schema, name]).ok()?;
            rows.first()?.first()?.as_deref()?.parse().ok()
        };
        let table = sum(
            "SELECT coalesce(sum(pgsize), 0) FROM dbstat WHERE schema = $1 AND name = $2"
                .to_owned(),
        );
        let total = sum(format!(
            "SELECT coalesce(sum(pgsize), 0) FROM dbstat WHERE schema = $1 AND name IN \
             (SELECT name FROM {quoted}.sqlite_schema WHERE tbl_name = $2)"
        ));
        Ok(RelationStats {
            total_bytes: total,
            table_bytes: table,
            index_bytes: total.zip(table).map(|(t, b)| t.saturating_sub(b)),
            ranges: None,
        })
    }

    /// Introspect `schema` up to `level`. `now` (unix seconds) stamps the objects.
    pub fn introspect_schema(
        &self,
        schema: &str,
        level: Level,
        now: u64,
    ) -> Result<SchemaModel, CoreError> {
        let mut out = SchemaModel::new(schema, level);
        out.introspected_at = now;
        out.fingerprint = Some(self.schema_fingerprint(schema)?);
        for rel in self.list_relations(schema)? {
            let mut o = Object::named(
                ObjectId::path([schema, rel.name.as_str()]),
                &rel.name,
                kind_of(rel.kind),
                level,
            );
            o.meta.introspected_at = now;
            if level >= Level::Structure {
                // SQLite lets a table be dropped under a view; describing that view fails. It is
                // still listed (with no columns) so the rest of the schema can be browsed.
                o.body = match self.describe(schema, &rel.name) {
                    Ok(d) => body_from_description(&d, level >= Level::Sources),
                    Err(_) if rel.kind == RelationKind::View => Body::View(ViewBody::default()),
                    Err(e) => return Err(e),
                };
                if rel.kind != RelationKind::VirtualTable {
                    self.add_create_details(schema, &rel.name, level, &mut o.body)?;
                }
                if let Body::Table(t) = &mut o.body
                    && rel.kind == RelationKind::VirtualTable
                {
                    // Shown, never edited: it has no constraints or identity of its own.
                    t.constraints.clear();
                }
            }
            out.objects.push(o);
        }
        for (name, table, sql) in self.triggers(schema)? {
            let mut o = Object::named(
                ObjectId::path([schema, name.as_str()]),
                &name,
                ObjectKind::Trigger,
                level,
            );
            o.meta.introspected_at = now;
            if level >= Level::Structure {
                let (timing, events) = trigger_parts(&sql);
                o.body = Body::Trigger(TriggerBody {
                    table: (schema.to_owned(), table),
                    timing,
                    events,
                    enabled: true,
                    definition: (level >= Level::Sources).then_some(sql),
                });
            }
            out.objects.push(o);
        }
        // SQLite keeps no catalog of dependencies; foreign keys and triggers become edges in the
        // model index, and parser-derived view edges arrive with Phase 11.
        for o in &mut out.objects {
            if let (Level::Sources, Body::None) = (level, &o.body) {
                o.body = Body::Generic(GenericBody::default());
            }
        }
        Ok(out)
    }

    /// What the pragmas do not report, read from the stored `CREATE` statements.
    fn add_create_details(
        &self,
        schema: &str,
        name: &str,
        level: Level,
        body: &mut Body,
    ) -> Result<(), CoreError> {
        let Body::Table(t) = body else {
            return Ok(());
        };
        let quoted = self.check_schema(schema)?;
        // `describe` calls every key column NOT NULL, because the grid never offers NULL for one.
        // The model has what the table says.
        for raw in self.raw_columns(schema, name)?.iter().filter(|c| c.pk > 0) {
            if let Some(column) = t.columns.iter_mut().find(|c| c.name == raw.name) {
                column.nullable = !raw.not_null;
            }
        }
        let stored = |kind: &str, name: &str| -> Result<Option<String>, CoreError> {
            let rows = self.rows(
                &format!("SELECT sql FROM {quoted}.sqlite_schema WHERE type = $1 AND name = $2"),
                &[kind, name],
            )?;
            Ok(rows
                .into_iter()
                .next()
                .and_then(|r| r.into_iter().next().flatten()))
        };
        for index in &mut t.indexes {
            // Automatic indexes of constraints have no statement.
            if let Some(sql) = stored("index", &index.name)? {
                let parsed = parse_index_definition(&sql);
                if !parsed.keys.is_empty() {
                    index.keys = parsed.keys;
                    for key in &mut index.keys {
                        key.expr = unquote(&key.expr);
                    }
                }
                index.predicate = parsed.predicate;
            }
        }
        let Some(sql) = stored("table", name)? else {
            return Ok(());
        };
        let parsed = parse_sqlite_table(&sql);
        t.strict = parsed.strict;
        t.without_rowid = parsed.without_rowid;
        t.autoincrement = parsed.autoincrement;
        // A lone INTEGER key is the rowid and has no index, unless it was declared
        // `INTEGER PRIMARY KEY DESC`.
        let integer = |name: &str| {
            t.columns
                .iter()
                .any(|c| c.name == name && c.type_name.eq_ignore_ascii_case("integer"))
        };
        for index in t.indexes.iter_mut().filter(|i| i.primary) {
            if let [key] = index.keys.as_mut_slice()
                && !t.without_rowid
                && integer(&key.expr)
            {
                key.descending = true;
            }
        }
        for column in &mut t.columns {
            let Some(found) = parsed
                .columns
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(&column.name))
            else {
                continue;
            };
            column.collation = found.collation.clone();
            if let Some((expr, stored)) = &found.generated {
                column.generated = Some(GeneratedColumn {
                    expr: expr.clone(),
                    stored: *stored,
                });
            }
        }
        for c in &mut t.constraints {
            if c.kind == ConstraintKind::ForeignKey
                && let Some(f) = parsed.foreign_keys.iter().find(|f| {
                    f.columns.len() == c.columns.len()
                        && f.columns
                            .iter()
                            .zip(&c.columns)
                            .all(|(a, b)| a.eq_ignore_ascii_case(b))
                })
            {
                if let Some(written) = &f.name {
                    c.name = written.clone();
                }
                c.deferrable = f.deferrable;
                c.initially_deferred = f.initially_deferred;
                if let Some(foreign) = &mut c.foreign {
                    foreign.match_full = f.match_full;
                }
            }
        }
        // Checks come only from the statement.
        t.constraints.retain(|c| c.kind != ConstraintKind::Check);
        for (i, (constraint, expr)) in parsed.checks.into_iter().enumerate() {
            t.constraints.push(Constraint {
                name: constraint.unwrap_or_else(|| format!("{name}_check{}", i + 1)),
                kind: ConstraintKind::Check,
                columns: vec![],
                definition: format!("CHECK ({expr})"),
                foreign: None,
                deferrable: false,
                initially_deferred: false,
                validated: true,
                check_expr: Some(expr),
            });
        }
        if level >= Level::Sources {
            t.create_sql = Some(sql);
        }
        Ok(())
    }

    /// `(name, table, create statement)` of the schema's triggers.
    fn triggers(&self, schema: &str) -> Result<Vec<(String, String, String)>, CoreError> {
        let quoted = self.check_schema(schema)?;
        let rows = self.rows(
            &format!(
                "SELECT name, tbl_name, sql FROM {quoted}.sqlite_schema WHERE type = 'trigger' ORDER BY name"
            ),
            &[],
        )?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let get = |i: usize| r.get(i).cloned().flatten();
                Some((get(0)?, get(1)?, get(2).unwrap_or_default()))
            })
            .collect())
    }
}

/// Timing and events from the head of a `CREATE TRIGGER` statement (`… AFTER INSERT OR UPDATE ON t`).
fn trigger_parts(sql: &str) -> (String, Vec<String>) {
    let upper = sql.to_ascii_uppercase();
    let head = upper.split(" ON ").next().unwrap_or("");
    let words: Vec<&str> = head.split_whitespace().collect();
    let timing = if words.windows(2).any(|w| w == ["INSTEAD", "OF"]) {
        "INSTEAD OF"
    } else if words.contains(&"BEFORE") {
        "BEFORE"
    } else {
        "AFTER"
    };
    let events = ["INSERT", "UPDATE", "DELETE"]
        .into_iter()
        .filter(|e| words.contains(e))
        .map(str::to_owned)
        .collect();
    (timing.to_owned(), events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_timing_and_events_are_read_from_the_statement_head() {
        let (t, e) = trigger_parts("CREATE TRIGGER x AFTER INSERT ON orders BEGIN SELECT 1; END");
        assert_eq!((t.as_str(), e), ("AFTER", vec!["INSERT".to_owned()]));
        let (t, e) = trigger_parts("create trigger y instead of delete on v begin select 1; end");
        assert_eq!((t.as_str(), e), ("INSTEAD OF", vec!["DELETE".to_owned()]));
        let (t, _) = trigger_parts("CREATE TRIGGER z BEFORE UPDATE OF a ON t BEGIN SELECT 1; END");
        assert_eq!(t, "BEFORE");
    }
}
