use saveslot_core::{EngineKind, dialect_for};

use crate::*;

fn table(schema: &str, name: &str, oid: u32) -> Object {
    let mut o = Object::named(
        ObjectId::Oid { class: 1259, oid },
        name,
        ObjectKind::Table,
        Level::Structure,
    );
    o.body = Body::Table(TableBody {
        columns: vec![Column {
            ordinal: 1,
            name: "id".into(),
            type_name: "integer".into(),
            nullable: false,
            default: None,
            generated: None,
            hidden: false,
            collation: None,
            comment: None,
        }],
        constraints: vec![Constraint {
            name: format!("{name}_pkey"),
            kind: ConstraintKind::PrimaryKey,
            columns: vec!["id".into()],
            definition: "PRIMARY KEY (id)".into(),
            foreign: None,
            deferrable: false,
            validated: true,
        }],
        ..Default::default()
    });
    let _ = schema;
    o
}

fn db() -> DatabaseModel {
    let mut s = SchemaModel::new("Public", Level::Structure);
    s.objects = vec![table("Public", "Orders", 10), table("Public", "items", 11)];
    let mut v = Object::named(
        ObjectId::Oid {
            class: 1259,
            oid: 12,
        },
        "big_orders",
        ObjectKind::View,
        Level::Structure,
    );
    v.body = Body::View(ViewBody {
        definition: Some("SELECT * FROM \"Orders\"".into()),
        ..Default::default()
    });
    s.objects.push(v);
    s.dependencies = vec![
        Dependency {
            from: ObjectId::Oid {
                class: 1259,
                oid: 12,
            },
            to: ObjectId::Oid {
                class: 1259,
                oid: 10,
            },
            kind: DependencyKind::Normal,
        },
        Dependency {
            from: ObjectId::Oid {
                class: 1259,
                oid: 11,
            },
            to: ObjectId::Oid {
                class: 1259,
                oid: 10,
            },
            kind: DependencyKind::Auto,
        },
    ];
    DatabaseModel {
        name: "app".into(),
        schemas: vec![s],
        shared: vec![],
    }
}

#[test]
fn lookups_fold_case_the_way_the_engine_does() {
    let db = db();
    let d = dialect_for(EngineKind::Postgres);
    let ix = ModelIndex::build(&db, d);
    assert_eq!(ix.find(&db, d, "public", "orders").len(), 1);
    assert_eq!(ix.find(&db, d, "PUBLIC", "ITEMS").len(), 1);
    assert!(ix.find(&db, d, "public", "nope").is_empty());
    let id = ObjectId::Oid {
        class: 1259,
        oid: 12,
    };
    assert_eq!(
        ix.get(&db, &id).map(|o| o.meta.name.as_str()),
        Some("big_orders")
    );
    assert_eq!(
        ix.get(&db, &id).and_then(Object::source),
        Some("SELECT * FROM \"Orders\"")
    );
}

#[test]
fn the_dependency_index_answers_both_directions() {
    let db = db();
    let ix = ModelIndex::build(&db, dialect_for(EngineKind::Postgres));
    let orders = ObjectId::Oid {
        class: 1259,
        oid: 10,
    };
    let view = ObjectId::Oid {
        class: 1259,
        oid: 12,
    };
    assert_eq!(ix.depends_on(&view).len(), 1);
    assert_eq!(ix.used_by(&orders, None).len(), 2);
    assert_eq!(ix.used_by(&orders, Some(DependencyKind::Auto)).len(), 1);
    assert!(ix.depends_on(&orders).is_empty());
}

#[test]
fn a_schema_survives_encoding_and_a_version_mismatch_is_discarded() {
    let s = db().schemas.remove(0);
    let blob = encode_schema(&s).unwrap();
    assert_eq!(decode_schema(&blob).unwrap().as_ref(), Some(&s));
    let mut other = blob.clone();
    other[..4].copy_from_slice(&(MODEL_VERSION + 1).to_le_bytes());
    assert!(decode_schema(&other).unwrap().is_none(), "another version");
    assert!(decode_schema(&[1, 2]).unwrap().is_none(), "too short");
    assert!(
        decode_schema(&blob[..blob.len() / 2]).is_err(),
        "a truncated blob is an error, not a panic"
    );
}

#[test]
fn replacing_one_schema_keeps_the_others() {
    let mut d = db();
    d.upsert_schema(SchemaModel::new("audit", Level::Names));
    let mut again = SchemaModel::new("audit", Level::Structure);
    again.fingerprint = Some("f2".into());
    d.upsert_schema(again);
    assert_eq!(d.schemas.len(), 2);
    assert_eq!(d.schema("audit").unwrap().level, Level::Structure);
    assert_eq!(d.schema("Public").unwrap().objects.len(), 3);
}

mod roundtrip {
    use proptest::prelude::*;

    use super::*;

    fn text() -> impl Strategy<Value = String> {
        // Includes multi-byte characters and quotes: names and sources are arbitrary text.
        "[a-zA-Z0-9_ é表😀'\"\\\\]{0,12}"
    }

    fn object() -> impl Strategy<Value = Object> {
        (
            any::<u32>(),
            text(),
            text(),
            proptest::option::of(text()),
            0u8..3,
        )
            .prop_map(|(oid, name, owner, source, kind)| {
                let mut o = Object::named(
                    ObjectId::Oid { class: 1255, oid },
                    &name,
                    ObjectKind::Function,
                    Level::Sources,
                );
                o.meta.owner = Some(owner);
                o.body = match kind {
                    0 => Body::None,
                    1 => Body::Routine(RoutineBody {
                        arguments: "(integer)".into(),
                        returns: Some("text".into()),
                        language: Some("sql".into()),
                        source,
                    }),
                    _ => Body::Generic(GenericBody {
                        attrs: vec![("k".into(), "v".into())],
                        source,
                    }),
                };
                o
            })
    }

    proptest! {
        #[test]
        fn any_schema_round_trips_through_the_codec(
            objects in proptest::collection::vec(object(), 0..20),
            fingerprint in proptest::option::of(text()),
        ) {
            let mut s = SchemaModel::new("s", Level::Sources);
            s.objects = objects;
            s.fingerprint = fingerprint;
            let blob = encode_schema(&s).unwrap();
            prop_assert_eq!(decode_schema(&blob).unwrap(), Some(s));
        }

        #[test]
        fn decoding_garbage_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
            let mut blob = MODEL_VERSION.to_le_bytes().to_vec();
            blob.extend(bytes);
            let _ = decode_schema(&blob);
        }
    }
}

#[test]
fn foreign_keys_and_triggers_become_edges_across_schemas() {
    let mut a = SchemaModel::new("a", Level::Structure);
    let parent = table("a", "parent", 1);
    let mut child = table("b", "child", 2);
    if let Body::Table(t) = &mut child.body {
        t.constraints.push(Constraint {
            name: "fk".into(),
            kind: ConstraintKind::ForeignKey,
            columns: vec!["id".into()],
            definition: String::new(),
            foreign: Some(ForeignRef {
                schema: "a".into(),
                table: "PARENT".into(),
                columns: vec!["id".into()],
                on_update: "NO ACTION".into(),
                on_delete: "CASCADE".into(),
            }),
            deferrable: false,
            validated: true,
        });
    }
    a.objects.push(parent.clone());
    let mut b = SchemaModel::new("b", Level::Structure);
    b.objects.push(child.clone());
    let mut trg = Object::named(
        ObjectId::Oid {
            class: 2620,
            oid: 3,
        },
        "audit",
        ObjectKind::Trigger,
        Level::Structure,
    );
    trg.body = Body::Trigger(TriggerBody {
        table: ("a".into(), "parent".into()),
        ..Default::default()
    });
    b.objects.push(trg);
    let db = DatabaseModel {
        name: "d".into(),
        schemas: vec![a, b],
        shared: vec![],
    };
    let ix = ModelIndex::build(&db, dialect_for(EngineKind::Postgres));
    let used: Vec<_> = ix
        .used_by(&parent.meta.id, None)
        .iter()
        .map(|d| d.from.clone())
        .collect();
    assert!(
        used.contains(&child.meta.id),
        "the foreign key points at the parent"
    );
    assert!(
        used.contains(&ObjectId::Oid {
            class: 2620,
            oid: 3
        }),
        "and so does the trigger"
    );
}

#[test]
fn extension_members_and_internal_helpers_are_members_but_owned_sequences_are_not() {
    let id = |oid| ObjectId::Oid { class: 1255, oid };
    let mut schema = SchemaModel::new("public", Level::Names);
    for (oid, name, kind) in [
        (1, "ext", ObjectKind::Extension),
        (2, "from_ext", ObjectKind::Function),
        (3, "range_ctor", ObjectKind::Function),
        (4, "owned_seq", ObjectKind::Sequence),
        (5, "plain", ObjectKind::Function),
    ] {
        schema
            .objects
            .push(Object::named(id(oid), name, kind, Level::Names));
    }
    for (from, to, kind) in [
        (2, 1, DependencyKind::Extension),
        (3, 5, DependencyKind::Internal),
        (4, 5, DependencyKind::Internal),
    ] {
        schema.dependencies.push(Dependency {
            from: id(from),
            to: id(to),
            kind,
        });
    }
    let mut db = DatabaseModel {
        name: "d".into(),
        schemas: vec![],
        shared: vec![],
    };
    db.upsert_schema(schema);
    let ix = ModelIndex::build(&db, dialect_for(EngineKind::Postgres));
    assert!(ix.is_member(&db, &id(2)), "an extension member");
    assert!(ix.is_member(&db, &id(3)), "an internal helper");
    assert!(!ix.is_member(&db, &id(4)), "a sequence stays visible");
    assert!(!ix.is_member(&db, &id(5)), "a plain function");
}
