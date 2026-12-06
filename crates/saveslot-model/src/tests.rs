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

mod explorer {
    use std::collections::HashSet;

    use saveslot_core::{EngineKind, dialect_for};

    use crate::*;

    fn obj(oid: u32, name: &str, kind: ObjectKind, body: Body) -> Object {
        let class = if matches!(kind, ObjectKind::Function | ObjectKind::Procedure) {
            1255
        } else {
            1259
        };
        let mut o = Object::named(ObjectId::Oid { class, oid }, name, kind, Level::Sources);
        o.body = body;
        o
    }

    fn col(name: &str, hidden: bool) -> Column {
        Column {
            ordinal: 1,
            name: name.into(),
            type_name: "integer".into(),
            nullable: true,
            default: None,
            generated: None,
            hidden,
            collation: None,
            comment: None,
        }
    }

    fn model() -> DatabaseModel {
        let orders = obj(
            1,
            "orders",
            ObjectKind::Table,
            Body::Table(TableBody {
                columns: vec![
                    col("id", false),
                    col("customer_id", false),
                    col("rowid", true),
                ],
                constraints: vec![
                    Constraint {
                        name: "orders_pkey".into(),
                        kind: ConstraintKind::PrimaryKey,
                        columns: vec!["id".into()],
                        definition: "PRIMARY KEY (id)".into(),
                        foreign: None,
                        deferrable: false,
                        validated: true,
                    },
                    Constraint {
                        name: "orders_cust".into(),
                        kind: ConstraintKind::ForeignKey,
                        columns: vec!["customer_id".into()],
                        definition: "FOREIGN KEY (customer_id) REFERENCES customers(id)".into(),
                        foreign: None,
                        deferrable: false,
                        validated: true,
                    },
                ],
                row_security: true,
                ..TableBody::default()
            }),
        );
        let event = obj(
            2,
            "event",
            ObjectKind::PartitionedTable,
            Body::Table(TableBody {
                partition: Some(Partition {
                    strategy: Some("range".into()),
                    children: vec![("public".into(), "event_2024".into())],
                    ..Partition::default()
                }),
                ..TableBody::default()
            }),
        );
        let part = obj(
            3,
            "event_2024",
            ObjectKind::Table,
            Body::Table(TableBody {
                partition: Some(Partition {
                    parent: Some(("public".into(), "event".into())),
                    bound: Some("FOR VALUES FROM (1) TO (2)".into()),
                    ..Partition::default()
                }),
                ..TableBody::default()
            }),
        );
        let view = obj(
            4,
            "big_orders",
            ObjectKind::View,
            Body::View(ViewBody::default()),
        );
        let mut trigger = obj(
            5,
            "orders_touch",
            ObjectKind::Trigger,
            Body::Trigger(TriggerBody {
                table: ("public".into(), "orders".into()),
                timing: "BEFORE".into(),
                events: vec!["INSERT".into()],
                enabled: true,
                definition: None,
            }),
        );
        trigger.meta.id = ObjectId::Oid {
            class: 2620,
            oid: 5,
        };
        let func = obj(
            6,
            "touch",
            ObjectKind::Function,
            Body::Routine(RoutineBody {
                arguments: "(a integer)".into(),
                ..RoutineBody::default()
            }),
        );
        let mut public = SchemaModel::new("public", Level::Sources);
        public.objects = vec![orders, event, part, view, trigger, func];
        let mut sys = SchemaModel::new("pg_catalog", Level::Sources);
        sys.objects = vec![obj(9, "pg_class", ObjectKind::Table, Body::None)];
        DatabaseModel {
            name: "app".into(),
            schemas: vec![public, sys],
            shared: vec![Object::named(
                ObjectId::Oid {
                    class: 2328,
                    oid: 1,
                },
                "model_fdw",
                ObjectKind::ForeignDataWrapper,
                Level::Structure,
            )],
        }
    }

    fn rows(
        db: &DatabaseModel,
        expanded: &[&str],
        filter: &str,
        tweak: impl FnOnce(&mut ExplorerOptions<'_>),
    ) -> Vec<ExplorerRow> {
        let exp: HashSet<String> = expanded.iter().map(|s| (*s).to_owned()).collect();
        let fav = HashSet::new();
        let d = dialect_for(EngineKind::Postgres);
        let ix = ModelIndex::build(db, d);
        let mut o = ExplorerOptions {
            expanded: &exp,
            filter,
            show_system: false,
            hide_empty_groups: true,
            sort: SortBy::Name,
            favorites: &fav,
        };
        tweak(&mut o);
        build_explorer(db, &ix, d, &o)
    }

    fn labels(rows: &[ExplorerRow]) -> Vec<String> {
        rows.iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.label))
            .collect()
    }

    #[test]
    fn a_collapsed_tree_shows_the_database_only_and_expanding_reveals_groups_with_counts() {
        let db = model();
        assert_eq!(labels(&rows(&db, &[], "", |_| {})), ["app"]);
        let r = rows(&db, &["db:app", "db:app/schema:public"], "", |_| {});
        assert_eq!(
            labels(&r),
            [
                "app",
                "  public",
                "    Tables",
                "    Views",
                "    Functions",
                "  Database objects"
            ]
        );
        let tables = r.iter().find(|x| x.label == "Tables").unwrap();
        // `event_2024` is listed under `event`, so the group holds orders and event.
        assert_eq!(tables.detail.as_deref(), Some("2"));
        assert!(
            r.iter().all(|x| x.label != "pg_catalog"),
            "system schemas are hidden"
        );
    }

    #[test]
    fn objects_expand_to_sections_with_badges_and_partitions_nest_under_their_parent() {
        let db = model();
        let orders = object_node_id(
            "app",
            &ObjectId::Oid {
                class: 1259,
                oid: 1,
            },
        );
        let event = object_node_id(
            "app",
            &ObjectId::Oid {
                class: 1259,
                oid: 2,
            },
        );
        let cols = format!("{orders}/columns");
        let parts = format!("{event}/partitions");
        let r = rows(
            &db,
            &[
                "db:app",
                "db:app/schema:public",
                "db:app/schema:public/group:tables",
                &orders,
                &cols,
                &event,
                &parts,
            ],
            "",
            |_| {},
        );
        let l = labels(&r);
        assert!(l.contains(&"          id".to_owned()), "{l:?}");
        assert!(
            !l.iter().any(|x| x.trim() == "rowid"),
            "hidden columns are not listed: {l:?}"
        );
        let id = r.iter().find(|x| x.label == "id").unwrap();
        assert_eq!(id.badges, [Badge::PrimaryKey]);
        let cust = r.iter().find(|x| x.label == "customer_id").unwrap();
        assert_eq!(cust.badges, [Badge::ForeignKey]);
        let orders_row = r.iter().find(|x| x.label == "orders").unwrap();
        assert_eq!(orders_row.badges, [Badge::RowSecurity]);
        assert!(
            r.iter()
                .any(|x| x.label == "Triggers" && x.detail.as_deref() == Some("1"))
        );
        let event_row = r.iter().find(|x| x.label == "event").unwrap();
        assert_eq!(event_row.badges, [Badge::Partitioned]);
        let part = r.iter().find(|x| x.kind == NodeKind::Partition).unwrap();
        assert_eq!(part.label, "event_2024");
        assert_eq!(part.detail.as_deref(), Some("FOR VALUES FROM (1) TO (2)"));
        assert!(
            !r.iter().any(|x| x.depth == 3 && x.label == "event_2024"),
            "the partition is not also a top-level table"
        );
    }

    #[test]
    fn the_filter_matches_names_and_kind_words_and_opens_the_path_to_them() {
        let db = model();
        let r = rows(&db, &[], "ord", |_| {});
        let l = labels(&r);
        assert!(
            l.contains(&"app".to_owned()) && l.contains(&"      orders".to_owned()),
            "{l:?}"
        );
        assert!(!l.iter().any(|x| x.trim() == "touch"));
        let hl = r.iter().find(|x| x.label == "orders").unwrap();
        assert_eq!(hl.highlight, vec![0..3]);

        let views = rows(&db, &[], "kind:view", |_| {});
        assert!(views.iter().any(|x| x.label == "big_orders"));
        assert!(!views.iter().any(|x| x.label == "orders"));
        let both = rows(&db, &[], "kind:view big", |_| {});
        assert!(both.iter().any(|x| x.label == "big_orders"));
        assert!(rows(&db, &[], "kind:view zzz", |_| {}).is_empty());
        assert_eq!(
            ParsedFilter::parse("kind:tab  ord "),
            ParsedFilter {
                kind_word: Some("tab".into()),
                text: "ord".into()
            }
        );
    }

    #[test]
    fn system_objects_empty_groups_and_sorting_follow_the_options() {
        let db = model();
        let shown = rows(&db, &["db:app"], "", |o| o.show_system = true);
        assert!(shown.iter().any(|x| x.label == "pg_catalog"));
        let with_empty = rows(&db, &["db:app", "db:app/schema:public"], "", |o| {
            o.hide_empty_groups = false
        });
        assert!(
            with_empty.iter().any(|x| x.label == "Sequences"),
            "empty groups show when asked"
        );

        let by_name = rows(
            &db,
            &[
                "db:app",
                "db:app/schema:public",
                "db:app/schema:public/group:tables",
            ],
            "",
            |_| {},
        );
        let tables: Vec<_> = by_name
            .iter()
            .filter(|x| x.depth == 3)
            .map(|x| x.label.as_str())
            .collect();
        assert_eq!(tables, ["event", "orders"]);
    }

    #[test]
    fn favorites_get_a_group_at_the_top_and_database_objects_are_listed() {
        let db = model();
        let orders = ObjectId::Oid {
            class: 1259,
            oid: 1,
        };
        let exp: HashSet<String> = [
            "db:app".into(),
            "db:app/favorites".into(),
            "db:app/shared".into(),
        ]
        .into();
        let fav: HashSet<ObjectId> = [orders].into();
        let d = dialect_for(EngineKind::Postgres);
        let ix = ModelIndex::build(&db, d);
        let r = build_explorer(
            &db,
            &ix,
            d,
            &ExplorerOptions {
                expanded: &exp,
                filter: "",
                show_system: false,
                hide_empty_groups: true,
                sort: SortBy::Name,
                favorites: &fav,
            },
        );
        let l = labels(&r);
        assert_eq!(l[1], "  Favorites");
        assert_eq!(l[2], "    public.orders");
        assert!(r[2].favorite);
        assert!(l.contains(&"    model_fdw".to_owned()), "{l:?}");
        let ids: HashSet<_> = r.iter().map(|x| &x.id).collect();
        assert_eq!(ids.len(), r.len(), "row ids are unique");
    }

    fn db_info(name: &str, system: bool) -> saveslot_core::DatabaseInfo {
        saveslot_core::DatabaseInfo {
            name: name.into(),
            is_system: system,
            owner: None,
            comment: None,
        }
    }

    #[test]
    fn the_data_source_lists_databases_with_their_state_and_a_system_folder() {
        use std::collections::HashMap;
        let model = model();
        let d = dialect_for(EngineKind::Postgres);
        let ix = ModelIndex::build(&model, d);
        let exp: HashSet<String> = ["db:other".to_owned(), "db:broken".to_owned()].into();
        let fav = HashSet::new();
        let opts = ExplorerOptions {
            expanded: &exp,
            filter: "",
            show_system: false,
            hide_empty_groups: true,
            sort: SortBy::Name,
            favorites: &fav,
        };
        let dbs = saveslot_core::Load::loaded(vec![
            db_info("app", false),
            db_info("other", false),
            db_info("broken", false),
            db_info("template1", true),
        ]);
        let mut states = HashMap::new();
        states.insert(
            "app".to_owned(),
            DbState::Ready {
                model: &model,
                index: &ix,
            },
        );
        states.insert(
            "other".to_owned(),
            DbState::Loading(Some("schema 2/4".into())),
        );
        states.insert("broken".to_owned(), DbState::Failed("no route".into()));
        let r = build_data_source(&dbs, &states, d, &opts, None);
        let l = labels(&r);
        assert_eq!(l[0], "app");
        assert!(
            l.contains(&"other".to_owned()) && l.contains(&"  schema 2/4".to_owned()),
            "{l:?}"
        );
        assert!(l.contains(&"  no route".to_owned()));
        assert_eq!(l.last().unwrap(), "System");
        assert!(
            r.iter()
                .all(|x| x.database.is_some() || x.depth > 0 || x.kind == NodeKind::SystemFolder)
        );

        // Searching only looks inside loaded databases, and says so.
        let filtered = ExplorerOptions {
            filter: "orders",
            ..opts
        };
        let r = build_data_source(&dbs, &states, d, &filtered, None);
        assert!(r.iter().any(|x| x.label == "orders"));
        assert!(r.iter().any(|x| x.kind == NodeKind::Hint));
        assert!(!r.iter().any(|x| x.label == "other"));
    }

    #[test]
    fn tables_without_a_usable_key_and_views_are_locked() {
        let db = model();
        let r = rows(
            &db,
            &[
                "db:app",
                "db:app/schema:public",
                "db:app/schema:public/group:tables",
                "db:app/schema:public/group:views",
            ],
            "",
            |_| {},
        );
        let lock = |name: &str| r.iter().find(|x| x.label == name).unwrap().lock;
        assert!(!lock("orders"), "a primary key makes rows editable");
        assert!(lock("event"), "no key");
        assert!(lock("big_orders"), "a view");
    }
}
