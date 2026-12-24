//! Small models for tests (here and in other crates): a builder, a shop schema everything else
//! can lean on, and the 10k-table synthetic model.

use std::sync::Arc;

use saveslot_core::EngineKind;
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, DatabaseModel, ForeignRef, Level, Object, ObjectId,
    ObjectKind, RoutineBody, SchemaModel, TableBody, TypeBody, TypeShape, ViewBody,
};

use crate::ModelSnapshot;

pub struct ModelBuilder {
    engine: EngineKind,
    db: DatabaseModel,
    next_oid: u32,
}

fn columns(spec: &[(&str, &str)]) -> Vec<Column> {
    spec.iter()
        .enumerate()
        .map(|(i, (name, ty))| Column {
            auto_increment: false,
            on_update: None,
            invisible: false,
            unsigned: false,
            ordinal: i as u32 + 1,
            name: (*name).into(),
            type_name: (*ty).into(),
            nullable: true,
            default: None,
            identity: None,
            generated: None,
            hidden: false,
            collation: None,
            comment: None,
        })
        .collect()
}

impl ModelBuilder {
    pub fn new(engine: EngineKind) -> Self {
        Self {
            engine,
            db: DatabaseModel {
                name: "app".into(),
                schemas: Vec::new(),
                shared: Vec::new(),
            },
            next_oid: 16_384,
        }
    }

    fn add(mut self, schema: &str, name: &str, kind: ObjectKind, level: Level, body: Body) -> Self {
        self.next_oid += 1;
        let mut object = Object::named(
            ObjectId::Oid {
                class: 1259,
                oid: self.next_oid,
            },
            name,
            kind,
            level,
        );
        object.body = body;
        match self.db.schemas.iter_mut().find(|s| s.name == schema) {
            Some(s) => s.objects.push(object),
            None => {
                let mut s = SchemaModel::new(schema, Level::Structure);
                s.objects.push(object);
                self.db.schemas.push(s);
            }
        }
        self
    }

    pub fn table(self, schema: &str, name: &str, spec: &[(&str, &str)]) -> Self {
        let body = Body::Table(TableBody {
            columns: columns(spec),
            ..TableBody::default()
        });
        self.add(schema, name, ObjectKind::Table, Level::Structure, body)
    }

    /// An enum type with its labels in sort order.
    pub fn enum_type(self, schema: &str, name: &str, labels: &[&str]) -> Self {
        let body = Body::Type(TypeBody {
            shape: TypeShape::Enum(labels.iter().map(|l| (*l).to_owned()).collect()),
            source: None,
        });
        self.add(schema, name, ObjectKind::Type, Level::Structure, body)
    }

    /// A check constraint on `table` (in `schema`), as the engine would give its expression.
    pub fn check(mut self, schema: &str, table: &str, expr: &str) -> Self {
        for object in self
            .db
            .schemas
            .iter_mut()
            .filter(|s| s.name == schema)
            .flat_map(|s| s.objects.iter_mut())
            .filter(|o| o.meta.name == table)
        {
            if let Body::Table(t) = &mut object.body {
                t.constraints.push(Constraint {
                    name: format!("{table}_check{}", t.constraints.len() + 1),
                    kind: ConstraintKind::Check,
                    columns: Vec::new(),
                    definition: format!("CHECK ({expr})"),
                    foreign: None,
                    deferrable: false,
                    initially_deferred: false,
                    validated: true,
                    check_expr: Some(expr.to_owned()),
                });
            }
        }
        self
    }

    /// A table the model knows by name only: its columns are not loaded.
    pub fn unloaded_table(self, schema: &str, name: &str) -> Self {
        self.add(schema, name, ObjectKind::Table, Level::Names, Body::None)
    }

    pub fn view(self, schema: &str, name: &str, spec: &[(&str, &str)]) -> Self {
        let body = Body::View(ViewBody {
            columns: columns(spec),
            ..ViewBody::default()
        });
        self.add(schema, name, ObjectKind::View, Level::Structure, body)
    }

    pub fn function(self, schema: &str, name: &str, arguments: &str, returns: &str) -> Self {
        let body = Body::Routine(RoutineBody {
            arguments: arguments.into(),
            returns: Some(returns.into()),
            ..RoutineBody::default()
        });
        self.add(schema, name, ObjectKind::Function, Level::Structure, body)
    }

    /// A foreign key of `table` (in `schema`) on `columns`, referencing `ref_table` (in the same
    /// schema) on `ref_columns`.
    pub fn foreign_key(
        mut self,
        schema: &str,
        table: &str,
        columns: &[&str],
        ref_table: &str,
        ref_columns: &[&str],
    ) -> Self {
        let strings = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        for object in self
            .db
            .schemas
            .iter_mut()
            .filter(|s| s.name == schema)
            .flat_map(|s| s.objects.iter_mut())
            .filter(|o| o.meta.name == table)
        {
            if let Body::Table(t) = &mut object.body {
                t.constraints.push(Constraint {
                    name: format!("{table}_{}_fkey", columns.join("_")),
                    kind: ConstraintKind::ForeignKey,
                    columns: strings(columns),
                    definition: String::new(),
                    foreign: Some(ForeignRef {
                        schema: schema.into(),
                        table: ref_table.into(),
                        columns: strings(ref_columns),
                        on_update: "NO ACTION".into(),
                        on_delete: "NO ACTION".into(),
                        match_full: false,
                    }),
                    deferrable: false,
                    initially_deferred: false,
                    validated: true,
                    check_expr: None,
                });
            }
        }
        self
    }

    pub fn database(self) -> DatabaseModel {
        self.db
    }

    pub fn build(self) -> Arc<ModelSnapshot> {
        Arc::new(ModelSnapshot::new(self.engine, Arc::new(self.db)))
    }
}

/// A small shop: `users`, `orders`, `order_items`, a view and a few functions, in `public`
/// (`main` for SQLite), plus an `audit` schema where the engine has schemas.
pub fn shop(engine: EngineKind) -> Arc<ModelSnapshot> {
    let schema = if engine == EngineKind::Sqlite {
        "main"
    } else {
        "public"
    };
    let mut b = ModelBuilder::new(engine)
        .table(
            schema,
            "users",
            &[
                ("id", "bigint"),
                ("email", "text"),
                ("name", "text"),
                ("created_at", "timestamp with time zone"),
            ],
        )
        .table(
            schema,
            "orders",
            &[
                ("id", "bigint"),
                ("user_id", "bigint"),
                ("total", "numeric(10,2)"),
                ("status", "text"),
                ("placed_at", "timestamp with time zone"),
            ],
        )
        .table(
            schema,
            "order_items",
            &[
                ("order_id", "bigint"),
                ("sku", "text"),
                ("quantity", "integer"),
            ],
        )
        .view(
            schema,
            "active_users",
            &[("id", "bigint"), ("email", "text")],
        )
        .unloaded_table(schema, "legacy_blob");
    if engine != EngineKind::Sqlite {
        b = b
            .table("audit", "log", &[("id", "bigint"), ("message", "text")])
            .function("public", "total_of", "bigint", "numeric")
            .function("public", "fmt", "integer", "text")
            .function("public", "fmt", "text", "text")
            .function(
                "public",
                "labels",
                "a integer",
                "TABLE(id bigint, label text)",
            )
            .function(
                "public",
                "make_user",
                "p_email text, p_name text DEFAULT 'x'",
                "users",
            );
    }
    b.build()
}

/// The roadmap's large model: 10k tables, 200k columns, 5k views, 2k functions in 40 schemas.
pub fn large(engine: EngineKind) -> Arc<ModelSnapshot> {
    let db = saveslot_model::synthetic::large_model(saveslot_model::synthetic::Shape::LARGE);
    Arc::new(ModelSnapshot::new(engine, Arc::new(db)))
}
