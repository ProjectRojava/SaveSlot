//! Dropping an object (Phase 14b, SC-3): the statement, and what else goes or changes with it.
//! Pure; the caller passes a model read just before (ADR-059 §5), with every schema of the
//! database in it.

use std::collections::HashSet;

use saveslot_core::{Capabilities, CoreError, Dialect, SchemaStatement, split_top_level};

use crate::index::ModelIndex;
use crate::types::{Body, Column, DatabaseModel, DependencyKind, Object, ObjectId, ObjectKind};

/// What happens to something that depends on the dropped object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Belongs to it and goes with it, with or without `CASCADE` (triggers, owned sequences,
    /// partitions).
    GoesWithIt,
    /// Only `CASCADE` allows the drop, and it drops this too.
    Dropped,
    /// A table that stays; `CASCADE` removes the constraint, default or column that uses the
    /// object.
    TableChanged,
    /// A table that stays; `CASCADE` removes its columns of the dropped type, with their data.
    LosesColumns,
    /// The engine records nothing: it names the object and may stop working.
    MayBreak,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependent {
    pub schema: String,
    pub name: String,
    pub kind: ObjectKind,
    pub effect: Effect,
}

fn is_table(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Table | ObjectKind::PartitionedTable | ObjectKind::ForeignTable
    )
}

/// Argument list without `DEFAULT …`, which `DROP FUNCTION` does not accept.
fn identity_arguments(arguments: &str) -> String {
    split_top_level(arguments)
        .iter()
        .map(|a| {
            let cut = a
                .find(" DEFAULT ")
                .or_else(|| a.find(" default "))
                .unwrap_or(a.len());
            a[..cut].trim().to_owned()
        })
        .filter(|a| !a.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

/// `DROP …` for `object` in `schema`; `None` for kinds SaveSlot does not drop.
pub fn drop_statement(
    dialect: &dyn Dialect,
    schema: &str,
    object: &Object,
    cascade: bool,
) -> Result<Option<SchemaStatement>, CoreError> {
    let caps = dialect.engine().capabilities();
    let name = &object.meta.name;
    let q = |part: &str| dialect.quote_ident(part);
    let qualified = format!("{}.{}", q(schema)?, q(name)?);
    let (noun, target) = match object.meta.kind {
        ObjectKind::Table | ObjectKind::PartitionedTable | ObjectKind::VirtualTable => {
            ("TABLE", qualified)
        }
        ObjectKind::ForeignTable => ("FOREIGN TABLE", qualified),
        ObjectKind::View => ("VIEW", qualified),
        ObjectKind::MaterializedView => ("MATERIALIZED VIEW", qualified),
        ObjectKind::Sequence => ("SEQUENCE", qualified),
        ObjectKind::Type => ("TYPE", qualified),
        ObjectKind::Domain => ("DOMAIN", qualified),
        ObjectKind::Collation => ("COLLATION", qualified),
        ObjectKind::Extension => ("EXTENSION", q(name)?),
        kind @ (ObjectKind::Function | ObjectKind::Procedure | ObjectKind::Aggregate) => {
            let Body::Routine(r) = &object.body else {
                return Ok(None);
            };
            let noun = match kind {
                ObjectKind::Procedure => "PROCEDURE",
                ObjectKind::Aggregate => "AGGREGATE",
                _ => "FUNCTION",
            };
            let mut args = identity_arguments(&r.arguments);
            // An aggregate over whole rows, like count(*), is written with a star.
            if args.is_empty() && kind == ObjectKind::Aggregate {
                args.push('*');
            }
            (noun, format!("{qualified}({args})"))
        }
        ObjectKind::Trigger => {
            let Body::Trigger(t) = &object.body else {
                return Ok(None);
            };
            // PostgreSQL names triggers per table; SQLite per schema.
            if caps.contains(Capabilities::DROP_CASCADE) {
                let table = format!("{}.{}", q(&t.table.0)?, q(&t.table.1)?);
                ("TRIGGER", format!("{} ON {table}", q(name)?))
            } else {
                ("TRIGGER", qualified)
            }
        }
        _ => return Ok(None),
    };
    let cascade = cascade && caps.contains(Capabilities::DROP_CASCADE);
    let mut sql = format!("DROP {noun} {target}");
    if cascade {
        sql.push_str(" CASCADE");
    } else if caps.contains(Capabilities::DROP_CASCADE) {
        sql.push_str(" RESTRICT");
    }
    let mut st = SchemaStatement::new(sql, format!("{schema}.{name}"));
    st.destructive = Some(match object.meta.kind {
        ObjectKind::Table | ObjectKind::PartitionedTable | ObjectKind::VirtualTable => {
            "the table and all its rows are deleted".into()
        }
        kind => format!("the {} is deleted", kind.label()),
    });
    Ok(Some(st))
}

/// Whether `definition` names `name` as an identifier (not inside a string or comment).
pub fn mentions(definition: &str, name: &str) -> bool {
    saveslot_core::sql::tokenize(definition)
        .iter()
        .filter_map(|t| bare_word(&definition[t.range.clone()]))
        .any(|word| word.eq_ignore_ascii_case(name))
}

/// Every name [`mentions`] finds in `definition`, in ASCII lower case: for many names, or many
/// definitions.
pub fn mentioned(definition: &str) -> HashSet<String> {
    saveslot_core::sql::tokenize(definition)
        .iter()
        .filter_map(|t| bare_word(&definition[t.range.clone()]))
        .map(str::to_ascii_lowercase)
        .collect()
}

/// A token without the quotes of a name; `None` for a string.
pub fn bare_word(token: &str) -> Option<&str> {
    let bare = token
        .strip_prefix(['"', '`', '['])
        .and_then(|s| s.strip_suffix(['"', '`', ']']))
        .unwrap_or(token);
    (!token.starts_with('\'')).then_some(bare)
}

/// Whether a column of a table uses the sequence or type `target` by name. CockroachDB records
/// neither in `pg_depend` (spike S26), so defaults and column types are read as well.
fn column_uses(columns: &[Column], schema: &str, target: &Object) -> bool {
    let name = &target.meta.name;
    // A qualified name must name the target's schema; an unqualified one came from the search path.
    let is_target = |written: &str| {
        let bare = |part: &str| part.trim_matches('"').to_owned();
        match written.rsplit_once('.') {
            Some((s, n)) => bare(s) == schema && bare(n) == *name,
            None => bare(written) == *name,
        }
    };
    match target.meta.kind {
        ObjectKind::Sequence => columns
            .iter()
            .filter_map(|c| c.default.as_deref())
            .filter(|d| d.contains("nextval"))
            .any(|d| d.split('\'').nth(1).is_some_and(is_target)),
        ObjectKind::Type | ObjectKind::Domain => columns
            .iter()
            .any(|c| is_target(c.type_name.trim_end_matches("[]"))),
        _ => false,
    }
}

/// Everything the model knows would be removed or changed by dropping `id`, nearest first.
pub fn drop_preview(
    db: &DatabaseModel,
    index: &ModelIndex,
    dialect: &dyn Dialect,
    id: &ObjectId,
) -> Vec<Dependent> {
    let recorded = dialect
        .engine()
        .capabilities()
        .contains(Capabilities::DROP_CASCADE);
    let mut seen: HashSet<ObjectId> = HashSet::from([id.clone()]);
    let mut queue = std::collections::VecDeque::from([id.clone()]);
    let mut out = Vec::new();
    while let Some(at) = queue.pop_front() {
        let Some((_, target)) = index.locate(db, &at) else {
            continue;
        };
        let mut found: Vec<(ObjectId, Effect)> = index
            .used_by(&at, None)
            .into_iter()
            .filter_map(|d| {
                let (_, from) = index.locate(db, &d.from)?;
                let effect = match d.kind {
                    DependencyKind::Normal if is_table(from.meta.kind) => Effect::TableChanged,
                    DependencyKind::Normal => Effect::Dropped,
                    _ => Effect::GoesWithIt,
                };
                Some((d.from.clone(), effect))
            })
            .collect();
        // Without recorded dependencies, views are found by what their text names.
        if !recorded && (target.meta.kind.is_relation()) {
            for schema in &db.schemas {
                for o in &schema.objects {
                    if let Body::View(v) = &o.body
                        && v.definition
                            .as_deref()
                            .is_some_and(|d| mentions(d, &target.meta.name))
                    {
                        found.push((o.meta.id.clone(), Effect::MayBreak));
                    }
                }
            }
        }
        let is_type = matches!(target.meta.kind, ObjectKind::Type | ObjectKind::Domain);
        if is_type || target.meta.kind == ObjectKind::Sequence {
            let target_schema = index.locate(db, &at).map_or("", |(s, _)| s);
            for o in db.schemas.iter().flat_map(|s| &s.objects) {
                if let Body::Table(t) = &o.body
                    && column_uses(&t.columns, target_schema, target)
                {
                    found.push((o.meta.id.clone(), Effect::TableChanged));
                }
            }
        }
        if is_type {
            for (_, effect) in &mut found {
                if *effect == Effect::TableChanged {
                    *effect = Effect::LosesColumns;
                }
            }
        }
        for (next, effect) in found {
            if !seen.insert(next.clone()) {
                continue;
            }
            let Some((schema, o)) = index.locate(db, &next) else {
                continue;
            };
            out.push(Dependent {
                schema: schema.to_owned(),
                name: o.meta.name.clone(),
                kind: o.meta.kind,
                effect,
            });
            // A table that only loses a constraint stays, so what uses it is not affected.
            if !matches!(effect, Effect::TableChanged | Effect::LosesColumns) {
                queue.push_back(next);
            }
        }
    }
    out.sort_by(|a, b| {
        let rank = |e: Effect| match e {
            Effect::LosesColumns => 0,
            Effect::Dropped => 1,
            Effect::TableChanged => 2,
            Effect::MayBreak => 3,
            Effect::GoesWithIt => 4,
        };
        (rank(a.effect), &a.schema, &a.name).cmp(&(rank(b.effect), &b.schema, &b.name))
    });
    out
}

#[cfg(test)]
mod tests {
    use saveslot_core::{EngineKind, dialect_for};

    use super::*;
    use crate::types::{Dependency, Level, RoutineBody, SchemaModel, TriggerBody};

    fn id(name: &str) -> ObjectId {
        ObjectId::path(["public", name])
    }

    fn object(name: &str, kind: ObjectKind) -> Object {
        Object::named(id(name), name, kind, Level::Structure)
    }

    fn database(objects: Vec<Object>, edges: &[(&str, &str, DependencyKind)]) -> DatabaseModel {
        let mut schema = SchemaModel::new("public", Level::Structure);
        schema.objects = objects;
        schema.dependencies = edges
            .iter()
            .map(|(from, to, kind)| Dependency {
                from: id(from),
                to: id(to),
                kind: *kind,
            })
            .collect();
        DatabaseModel {
            name: "db".into(),
            schemas: vec![schema],
            shared: Vec::new(),
        }
    }

    fn preview(db: &DatabaseModel, engine: EngineKind, target: &str) -> Vec<(String, Effect)> {
        let d = dialect_for(engine);
        drop_preview(db, &ModelIndex::build(db, d), d, &id(target))
            .into_iter()
            .map(|x| (x.name, x.effect))
            .collect()
    }

    #[test]
    fn dependents_of_dependents_are_listed_once_even_in_a_cycle() {
        use DependencyKind::Normal;
        let db = database(
            vec![
                object("base", ObjectKind::Table),
                object("v1", ObjectKind::View),
                object("v2", ObjectKind::View),
                object("v3", ObjectKind::View),
            ],
            &[
                ("v1", "base", Normal),
                ("v2", "base", Normal),
                ("v3", "v1", Normal),
                ("v1", "v3", Normal),
            ],
        );
        let got = preview(&db, EngineKind::Postgres, "base");
        assert_eq!(
            got,
            ["v1", "v2", "v3"].map(|n| (n.to_owned(), Effect::Dropped))
        );
    }

    #[test]
    fn a_referencing_table_stays_and_what_uses_it_is_left_alone() {
        use DependencyKind::{Auto, Normal};
        let db = database(
            vec![
                object("parent", ObjectKind::Table),
                object("child", ObjectKind::Table),
                object("child_view", ObjectKind::View),
                object("parent_seq", ObjectKind::Sequence),
            ],
            &[
                ("child", "parent", Normal),
                ("child_view", "child", Normal),
                ("parent_seq", "parent", Auto),
            ],
        );
        assert_eq!(
            preview(&db, EngineKind::Postgres, "parent"),
            [
                ("child".to_owned(), Effect::TableChanged),
                ("parent_seq".to_owned(), Effect::GoesWithIt),
            ]
        );
    }

    #[test]
    fn sqlite_views_that_name_the_table_may_break() {
        let view = |name: &str, sql: &str| {
            let mut o = object(name, ObjectKind::View);
            o.body = Body::View(crate::types::ViewBody {
                definition: Some(sql.to_owned()),
                ..Default::default()
            });
            o
        };
        let db = database(
            vec![
                object("base", ObjectKind::Table),
                view("direct", "CREATE VIEW direct AS SELECT * FROM \"base\""),
                view("chained", "CREATE VIEW chained AS SELECT * FROM direct"),
                view("other", "CREATE VIEW other AS SELECT 'base' AS x -- base"),
            ],
            &[],
        );
        assert_eq!(
            preview(&db, EngineKind::Sqlite, "base"),
            ["chained", "direct"].map(|n| (n.to_owned(), Effect::MayBreak))
        );
    }

    #[test]
    fn a_trigger_goes_with_its_table() {
        let mut trigger = object("trg", ObjectKind::Trigger);
        trigger.body = Body::Trigger(TriggerBody {
            table: ("public".into(), "base".into()),
            timing: "AFTER".into(),
            events: vec!["INSERT".into()],
            enabled: true,
            definition: None,
        });
        let db = database(vec![object("base", ObjectKind::Table), trigger], &[]);
        assert_eq!(
            preview(&db, EngineKind::Sqlite, "base"),
            [("trg".to_owned(), Effect::GoesWithIt)]
        );
    }

    #[test]
    fn drop_statements_quote_names_and_follow_the_engine() {
        let sql = |engine, o: &Object, cascade| {
            drop_statement(dialect_for(engine), "public", o, cascade)
                .unwrap()
                .map(|s| s.sql)
        };
        let table = object("a\"b", ObjectKind::Table);
        assert_eq!(
            sql(EngineKind::Postgres, &table, false).unwrap(),
            r#"DROP TABLE "public"."a""b" RESTRICT"#
        );
        assert_eq!(
            sql(EngineKind::Cockroach, &table, true).unwrap(),
            r#"DROP TABLE "public"."a""b" CASCADE"#
        );
        assert_eq!(
            sql(EngineKind::Sqlite, &table, true).unwrap(),
            r#"DROP TABLE "public"."a""b""#
        );
        for (kind, noun) in [
            (ObjectKind::View, "VIEW"),
            (ObjectKind::MaterializedView, "MATERIALIZED VIEW"),
            (ObjectKind::Sequence, "SEQUENCE"),
            (ObjectKind::Type, "TYPE"),
            (ObjectKind::Domain, "DOMAIN"),
        ] {
            assert_eq!(
                sql(EngineKind::Postgres, &object("x", kind), false).unwrap(),
                format!(r#"DROP {noun} "public"."x" RESTRICT"#)
            );
        }
        let mut f = object("f", ObjectKind::Function);
        f.body = Body::Routine(RoutineBody {
            arguments: "a integer DEFAULT 1, b text DEFAULT ',x'::text".into(),
            ..Default::default()
        });
        assert_eq!(
            sql(EngineKind::Postgres, &f, false).unwrap(),
            r#"DROP FUNCTION "public"."f"(a integer, b text) RESTRICT"#
        );
        let mut t = object("trg", ObjectKind::Trigger);
        t.body = Body::Trigger(TriggerBody {
            table: ("public".into(), "base".into()),
            timing: "AFTER".into(),
            events: vec!["INSERT".into()],
            enabled: true,
            definition: None,
        });
        assert_eq!(
            sql(EngineKind::Postgres, &t, false).unwrap(),
            r#"DROP TRIGGER "trg" ON "public"."base" RESTRICT"#
        );
        assert_eq!(
            sql(EngineKind::Sqlite, &t, false).unwrap(),
            r#"DROP TRIGGER "public"."trg""#
        );
        assert_eq!(
            sql(EngineKind::Postgres, &object("r", ObjectKind::Rule), false),
            None
        );
    }
}
