//! A synthetic large model for tests and spikes (phase 10.10): the shape of a big production
//! database without a server. Deterministic, so measurements compare across runs.

use saveslot_core::EngineKind;

use crate::types::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, Dependency, DependencyKind,
    ForeignRef, Index, Level, Object, ObjectId, ObjectKind, RoutineBody, SchemaModel, TableBody,
    ViewBody,
};

/// Sizes of the generated model.
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    pub schemas: usize,
    pub tables: usize,
    pub columns_per_table: usize,
    pub views: usize,
    pub functions: usize,
}

impl Shape {
    /// The roadmap's large fixture: 10k tables, 200k columns, 5k views, 2k functions, 40 schemas.
    pub const LARGE: Shape = Shape {
        schemas: 40,
        tables: 10_000,
        columns_per_table: 20,
        views: 5_000,
        functions: 2_000,
    };
}

fn oid(class: u32, n: usize) -> ObjectId {
    ObjectId::Oid {
        class,
        oid: 16_384 + n as u32,
    }
}

fn object(id: ObjectId, name: String, kind: ObjectKind, body: Body) -> Object {
    let mut o = Object::named(id, &name, kind, Level::Sources);
    o.meta.owner = Some("app".into());
    o.meta.introspected_at = 1_700_000_000;
    o.body = body;
    o
}

fn column(i: usize) -> Column {
    Column {
        auto_increment: false,
        on_update: None,
        invisible: false,
        unsigned: false,
        ordinal: i as u32 + 1,
        name: if i == 0 {
            "id".into()
        } else {
            format!("col_{i}")
        },
        type_name: if i == 0 {
            "bigint".into()
        } else if i.is_multiple_of(3) {
            "text".into()
        } else {
            "integer".into()
        },
        nullable: i != 0,
        default: i.is_multiple_of(5).then(|| "0".to_owned()),
        identity: None,
        generated: None,
        hidden: false,
        collation: None,
        comment: i
            .is_multiple_of(7)
            .then(|| format!("column {i} holds a value")),
    }
}

/// Every `n`th table references the table before it, across schemas, so the dependency index has
/// cross-schema edges to carry.
pub fn large_model(shape: Shape) -> DatabaseModel {
    let mut db = DatabaseModel {
        name: "large".into(),
        schemas: Vec::new(),
        shared: Vec::new(),
    };
    let per =
        |total: usize, s: usize| total / shape.schemas + usize::from(s < total % shape.schemas);
    let mut n = 0;
    let mut table_ids: Vec<(ObjectId, String, String)> = Vec::new();
    for s in 0..shape.schemas {
        let schema_name = format!("schema_{s:02}");
        let mut schema = SchemaModel::new(&schema_name, Level::Sources);
        schema.owner = Some("app".into());
        schema.introspected_at = 1_700_000_000;
        schema.fingerprint = Some(format!("fp-{s}"));
        for t in 0..per(shape.tables, s) {
            n += 1;
            let name = format!("table_{s:02}_{t:05}");
            let id = oid(1259, n);
            let columns = (0..shape.columns_per_table).map(column).collect::<Vec<_>>();
            let mut constraints = vec![Constraint {
                name: format!("{name}_pkey"),
                kind: ConstraintKind::PrimaryKey,
                columns: vec!["id".into()],
                definition: "PRIMARY KEY (id)".into(),
                foreign: None,
                deferrable: false,
                initially_deferred: false,
                validated: true,
                check_expr: None,
            }];
            if let (true, Some((prev_id, prev_schema, prev_name))) = (n % 3 == 0, table_ids.last())
            {
                constraints.push(Constraint {
                    name: format!("{name}_fk"),
                    kind: ConstraintKind::ForeignKey,
                    columns: vec!["col_1".into()],
                    definition: format!(
                        "FOREIGN KEY (col_1) REFERENCES {prev_schema}.{prev_name}(id)"
                    ),
                    foreign: Some(ForeignRef {
                        schema: prev_schema.clone(),
                        table: prev_name.clone(),
                        columns: vec!["id".into()],
                        on_update: "NO ACTION".into(),
                        on_delete: "CASCADE".into(),
                        match_full: false,
                    }),
                    deferrable: false,
                    initially_deferred: false,
                    validated: true,
                    check_expr: None,
                });
                schema.dependencies.push(Dependency {
                    from: id.clone(),
                    to: prev_id.clone(),
                    kind: DependencyKind::Normal,
                });
            }
            let indexes = vec![Index {
                name: format!("{name}_pkey"),
                keys: vec![saveslot_core::IndexKey {
                    expr: "id".into(),
                    ..Default::default()
                }],
                include: vec![],
                nulls_not_distinct: false,
                hash_buckets: None,
                unique: true,
                primary: true,
                method: "btree".into(),
                predicate: None,
                definition: format!(
                    "CREATE UNIQUE INDEX {name}_pkey ON {schema_name}.{name} USING btree (id)"
                ),
            }];
            table_ids.push((id.clone(), schema_name.clone(), name.clone()));
            schema.objects.push(object(
                id,
                name,
                ObjectKind::Table,
                Body::Table(TableBody {
                    columns,
                    constraints,
                    indexes,
                    ..TableBody::default()
                }),
            ));
        }
        for v in 0..per(shape.views, s) {
            n += 1;
            let name = format!("view_{s:02}_{v:05}");
            let base = table_ids.get(n % table_ids.len().max(1));
            let id = oid(1259, n);
            if let Some((base_id, base_schema, base_name)) = base {
                schema.dependencies.push(Dependency {
                    from: id.clone(),
                    to: base_id.clone(),
                    kind: DependencyKind::Normal,
                });
                schema.objects.push(object(
                    id,
                    name.clone(),
                    ObjectKind::View,
                    Body::View(ViewBody {
                        columns: (0..4).map(column).collect(),
                        definition: Some(format!(
                            "CREATE VIEW {schema_name}.{name} AS\n SELECT id, col_1, col_2, col_3\n FROM {base_schema}.{base_name}\n WHERE col_1 > 0"
                        )),
                        ..ViewBody::default()
                    }),
                ));
            }
        }
        for f in 0..per(shape.functions, s) {
            n += 1;
            let name = format!("func_{s:02}_{f:05}");
            schema.objects.push(object(
                oid(1255, n),
                name.clone(),
                ObjectKind::Function,
                Body::Routine(RoutineBody {
                    argument_types: String::new(),
                    arguments: "(a integer, b text)".into(),
                    returns: Some("integer".into()),
                    language: Some("plpgsql".into()),
                    source: Some(format!(
                        "CREATE OR REPLACE FUNCTION {schema_name}.{name}(a integer, b text)\n RETURNS integer\n LANGUAGE plpgsql\nAS $function$\nBEGIN\n  RETURN a + length(b);\nEND;\n$function$"
                    )),
                }),
            ));
        }
        db.schemas.push(schema);
    }
    db
}

/// The roadmap's [`DataSourceModel`](crate::DataSourceModel) wrapper around a generated database.
pub fn large_data_source(shape: Shape) -> crate::DataSourceModel {
    let mut m = crate::DataSourceModel::new(EngineKind::Postgres);
    m.databases.push(large_model(shape));
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generated_model_has_the_requested_shape() {
        let shape = Shape {
            schemas: 4,
            tables: 40,
            columns_per_table: 5,
            views: 8,
            functions: 4,
        };
        let db = large_model(shape);
        assert_eq!(db.schemas.len(), 4);
        let count = |k: ObjectKind| {
            db.schemas
                .iter()
                .flat_map(|s| &s.objects)
                .filter(|o| o.meta.kind == k)
                .count()
        };
        assert_eq!(count(ObjectKind::Table), 40);
        assert_eq!(count(ObjectKind::View), 8);
        assert_eq!(count(ObjectKind::Function), 4);
        assert!(db.schemas.iter().any(|s| !s.dependencies.is_empty()));
    }
}
