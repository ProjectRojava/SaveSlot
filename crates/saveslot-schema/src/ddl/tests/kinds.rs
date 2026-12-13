//! Types, domains, extensions, partitions and materialized views (Phase 14h): their DDL against
//! reviewed snapshots, and what each engine refuses.

use saveslot_core::EngineKind;
use saveslot_model::{
    Attribute, Body, DatabaseModel, DomainBody, GenericBody, ObjectKind, Partition, TableBody,
    TypeBody, TypeShape, ViewBody,
};

use super::super::{DdlError, DdlOptions};
use super::{assert_snapshot, column, index, model, object, render, run};

fn types(name: &str, shape: TypeShape) -> saveslot_model::Object {
    object(
        name,
        ObjectKind::Type,
        Body::Type(TypeBody {
            shape,
            source: None,
        }),
    )
}

fn labels(list: &[&str]) -> TypeShape {
    TypeShape::Enum(list.iter().map(|l| (*l).to_owned()).collect())
}

fn composite(list: &[(&str, &str)]) -> TypeShape {
    TypeShape::Composite(
        list.iter()
            .map(|(n, t)| Attribute {
                name: (*n).to_owned(),
                type_name: (*t).to_owned(),
            })
            .collect(),
    )
}

fn domain(base: &str, default: &str, not_null: bool, check: &str) -> saveslot_model::Object {
    object(
        "amount",
        ObjectKind::Domain,
        Body::Domain(DomainBody {
            base_type: base.into(),
            default: Some(default.into()),
            not_null,
            checks: vec![("amount_range".into(), format!("CHECK ({check})"))],
            source: None,
        }),
    )
}

fn extension(version: &str) -> saveslot_model::Object {
    object(
        "citext",
        ObjectKind::Extension,
        Body::Generic(GenericBody {
            attrs: vec![("version".into(), version.into())],
            source: None,
        }),
    )
}

/// `log`, partitioned by list, and `log_1`, which is a partition of it when `attached`.
fn partitioned(attached: bool) -> Vec<saveslot_model::Object> {
    let mut k = column("k", "integer");
    k.nullable = false;
    let parent = object(
        "log",
        ObjectKind::PartitionedTable,
        Body::Table(TableBody {
            columns: vec![k.clone()],
            partition: Some(Partition {
                strategy: Some("list".into()),
                key: Some("(k)".into()),
                ..Partition::default()
            }),
            ..TableBody::default()
        }),
    );
    let child = object(
        "log_1",
        ObjectKind::Table,
        Body::Table(TableBody {
            columns: vec![k],
            partition: attached.then(|| Partition {
                parent: Some(("s".into(), "log".into())),
                bound: Some("FOR VALUES IN (1)".into()),
                ..Partition::default()
            }),
            indexes: vec![index("log_1_own", &["k"])],
            unlogged: !attached,
            storage: vec!["fillfactor=70".into()],
            tablespace: Some("fast".into()),
            ..TableBody::default()
        }),
    );
    vec![parent, child]
}

/// A column holding `mood`, so replacing the type has something to convert.
fn holder() -> saveslot_model::Object {
    let mut m = column("m", "mood");
    m.default = Some("'sad'::mood".into());
    object(
        "diary",
        ObjectKind::Table,
        Body::Table(TableBody {
            columns: vec![m],
            ..TableBody::default()
        }),
    )
}

fn matview(storage: &[&str]) -> saveslot_model::Object {
    object(
        "totals",
        ObjectKind::MaterializedView,
        Body::View(ViewBody {
            columns: vec![column("m", "mood")],
            indexes: vec![index("totals_m", &["m"])],
            definition: Some("SELECT m FROM diary".into()),
            storage: storage.iter().map(|s| (*s).to_owned()).collect(),
            ..ViewBody::default()
        }),
    )
}

fn kinds(engine: EngineKind) -> DatabaseModel {
    let mut objects = vec![
        types("mood", labels(&["sad", "happy"])),
        types("pair", composite(&[("x", "integer"), ("y", "text")])),
        domain("integer", "1", false, "VALUE > 0"),
        holder(),
        matview(&[]),
    ];
    if engine == EngineKind::Postgres {
        objects.push(types(
            "span",
            TypeShape::Range {
                subtype: "integer".into(),
            },
        ));
        objects.push(extension("1.6"));
        objects.extend(partitioned(true));
    }
    model(objects)
}

/// Every kind changed in a way that can be done in place.
fn altered(engine: EngineKind) -> DatabaseModel {
    let mut m = kinds(engine);
    for o in &mut m.schemas[0].objects {
        let replacement = match o.meta.name.as_str() {
            "mood" => types("mood", labels(&["sad", "calm", "happy", "wild"])),
            "pair" if engine == EngineKind::Postgres => {
                types("pair", composite(&[("x", "bigint"), ("z", "text")]))
            }
            "amount" => domain("integer", "2", true, "VALUE > 1"),
            "totals" => matview(&["fillfactor=70"]),
            "citext" => extension("1.8"),
            _ => continue,
        };
        *o = replacement;
    }
    if engine == EngineKind::Postgres {
        m.schemas[0]
            .objects
            .retain(|o| !o.meta.name.starts_with("log"));
        m.schemas[0].objects.extend(partitioned(false));
    }
    m
}

/// `mood` loses a value, which only a new type can do.
fn replaced(engine: EngineKind) -> DatabaseModel {
    let mut m = kinds(engine);
    for o in &mut m.schemas[0].objects {
        if o.meta.name == "mood" {
            *o = types("mood", labels(&["sad"]));
        }
    }
    m
}

#[test]
fn the_ddl_of_every_structured_kind_is_as_reviewed() {
    for (engine, name) in [
        (EngineKind::Postgres, "postgres"),
        (EngineKind::Cockroach, "cockroach"),
    ] {
        let full = kinds(engine);
        let mut empty = model(Vec::new());
        empty.schemas.clear();
        let script = |from: &DatabaseModel, to: &DatabaseModel, options| {
            render(&run(engine, from, to, options).expect("script"))
        };
        let default = DdlOptions::default();
        assert_snapshot(
            &format!("kinds_create_{name}"),
            &script(&empty, &full, default),
        );
        assert_snapshot(
            &format!("kinds_drop_{name}"),
            &script(&full, &empty, default),
        );
        assert_snapshot(
            &format!("kinds_alter_{name}"),
            &script(&full, &altered(engine), default),
        );
        assert_snapshot(
            &format!("kinds_replace_{name}"),
            &script(&full, &replaced(engine), default),
        );
    }
}

#[test]
fn a_materialized_view_can_be_created_without_data() {
    let without_index = {
        let mut view = matview(&[]);
        if let Body::View(v) = &mut view.body {
            v.indexes.clear();
        }
        model(vec![view])
    };
    let options = DdlOptions {
        no_data: true,
        ..DdlOptions::default()
    };
    for engine in [EngineKind::Postgres, EngineKind::Cockroach] {
        let script = run(engine, &model(Vec::new()), &without_index, options).expect("script");
        assert!(
            script.iter().any(|s| s.sql.ends_with("WITH NO DATA")),
            "{script:?}"
        );
    }
    let indexed = model(vec![matview(&[])]);
    let error = run(EngineKind::Cockroach, &model(Vec::new()), &indexed, options)
        .expect_err("CockroachDB cannot index an empty materialized view");
    assert!(matches!(error, DdlError::Unsupported { .. }), "{error}");
}

#[test]
fn what_cannot_be_replaced_safely_is_refused_before_anything_runs() {
    // CockroachDB cannot alter a composite type, and values do not survive a new shape.
    let mut column_of_pair = column("p", "pair");
    column_of_pair.nullable = true;
    let holding = |shape| {
        model(vec![
            types("pair", shape),
            object(
                "t",
                ObjectKind::Table,
                Body::Table(TableBody {
                    columns: vec![column_of_pair.clone()],
                    ..TableBody::default()
                }),
            ),
        ])
    };
    let old = holding(composite(&[("x", "integer")]));
    let new = holding(composite(&[("x", "text")]));
    let error = run(EngineKind::Cockroach, &old, &new, DdlOptions::default())
        .expect_err("values cannot be converted");
    assert!(
        matches!(&error, DdlError::Unsupported { object, .. } if object == "s.pair"),
        "{error}"
    );
    // A range type is not a thing on CockroachDB.
    let range = model(vec![types(
        "span",
        TypeShape::Range {
            subtype: "integer".into(),
        },
    )]);
    assert!(
        run(
            EngineKind::Cockroach,
            &model(Vec::new()),
            &range,
            DdlOptions::default()
        )
        .is_err()
    );
}
