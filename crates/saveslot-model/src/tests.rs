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
            auto_increment: false,
            on_update: None,
            invisible: false,
            unsigned: false,
            ordinal: 1,
            name: "id".into(),
            type_name: "integer".into(),
            nullable: false,
            default: None,
            identity: None,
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
            initially_deferred: false,
            validated: true,
            check_expr: None,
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
    other[..4].copy_from_slice(&1u32.to_le_bytes());
    assert!(decode_schema(&other).unwrap().is_none(), "an older version");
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
                        argument_types: String::new(),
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
                match_full: false,
            }),
            deferrable: false,
            initially_deferred: false,
            validated: true,
            check_expr: None,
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
            auto_increment: false,
            on_update: None,
            invisible: false,
            unsigned: false,
            ordinal: 1,
            name: name.into(),
            type_name: "integer".into(),
            nullable: true,
            default: None,
            identity: None,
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
                        initially_deferred: false,
                        validated: true,
                        check_expr: None,
                    },
                    Constraint {
                        name: "orders_cust".into(),
                        kind: ConstraintKind::ForeignKey,
                        columns: vec!["customer_id".into()],
                        definition: "FOREIGN KEY (customer_id) REFERENCES customers(id)".into(),
                        foreign: None,
                        deferrable: false,
                        initially_deferred: false,
                        validated: true,
                        check_expr: None,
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
                argument_types: String::new(),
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
            all_databases: true,
            renamed: None,
            jobs: false,
            admin: Vec::new(),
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
    fn regions_changefeeds_and_jobs_are_database_level_nodes_the_filter_can_select() {
        let mut db = model();
        db.shared = ["us-east1", "eu-west1"]
            .iter()
            .map(|r| {
                Object::named(
                    ObjectId::path(["region", r]),
                    r,
                    ObjectKind::Region,
                    Level::Structure,
                )
            })
            .chain([Object::named(
                ObjectId::path(["changefeed", "7"]),
                "orders feed",
                ObjectKind::Changefeed,
                Level::Structure,
            )])
            .collect();
        let all = rows(&db, &["db:app", "db:app/shared"], "", |o| o.jobs = true);
        let l = labels(&all);
        let at = l.iter().position(|x| x == "  Database objects").unwrap();
        assert_eq!(
            &l[at..],
            [
                "  Database objects",
                "    Jobs",
                "    eu-west1",
                "    us-east1",
                "    orders feed"
            ]
        );
        let regions = rows(&db, &["db:app"], "kind:region", |o| o.jobs = true);
        let l = labels(&regions);
        assert!(l.contains(&"    us-east1".to_owned()), "{l:?}");
        assert!(
            !l.iter()
                .any(|x| x.trim() == "orders feed" || x.trim() == "Jobs")
        );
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
                all_databases: true,
                renamed: None,
                jobs: false,
                admin: Vec::new(),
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
            all_databases: true,
            renamed: None,
            jobs: false,
            admin: Vec::new(),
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

mod docs {
    use saveslot_core::EngineKind;
    use saveslot_core::dialect_for;

    use crate::*;

    fn model() -> (DatabaseModel, ModelIndex) {
        let mut db = DatabaseModel {
            name: "d".into(),
            schemas: vec![],
            shared: vec![],
        };
        let mut s = SchemaModel::new("public", Level::Structure);
        let ids: Vec<ObjectId> = (1..=3)
            .map(|i| ObjectId::Oid {
                class: 1259,
                oid: i,
            })
            .collect();
        for (id, (n, k)) in ids.iter().zip([
            ("base", ObjectKind::Table),
            ("v1", ObjectKind::View),
            ("v2", ObjectKind::View),
        ]) {
            s.objects
                .push(Object::named(id.clone(), n, k, Level::Structure));
        }
        let dep = |a: usize, b: usize| Dependency {
            from: ids[a].clone(),
            to: ids[b].clone(),
            kind: DependencyKind::Normal,
        };
        s.dependencies = vec![dep(1, 0), dep(2, 1), dep(0, 2)];
        db.schemas.push(s);
        let ix = ModelIndex::build(&db, dialect_for(EngineKind::Postgres));
        (db, ix)
    }

    #[test]
    fn dependency_trees_walk_both_directions_and_stop_at_cycles() {
        let (db, ix) = model();
        let base = ObjectId::Oid {
            class: 1259,
            oid: 1,
        };
        let used = dependency_rows(&db, &ix, &base, DepDirection::UsedBy, 10);
        let labels: Vec<(usize, &str, bool)> = used
            .iter()
            .map(|r| (r.depth, r.label.as_str(), r.cycle))
            .collect();
        assert_eq!(
            labels,
            vec![
                (0, "public.v1", false),
                (1, "public.v2", false),
                (2, "public.base", true)
            ]
        );
        let deps = dependency_rows(&db, &ix, &base, DepDirection::DependsOn, 1);
        assert_eq!(deps.len(), 1, "depth limit");
    }

    #[test]
    fn comment_statements_quote_names_and_remove_with_null() {
        let (db, ix) = model();
        let d = dialect_for(EngineKind::Postgres);
        let (schema, t) = ix
            .locate(
                &db,
                &ObjectId::Oid {
                    class: 1259,
                    oid: 1,
                },
            )
            .unwrap();
        assert_eq!(
            comment_on_sql(d, schema, t, None, "it's").unwrap().unwrap(),
            "COMMENT ON TABLE \"public\".\"base\" IS 'it''s'"
        );
        assert_eq!(
            comment_on_sql(d, schema, t, Some("a\"b"), "")
                .unwrap()
                .unwrap(),
            "COMMENT ON COLUMN \"public\".\"base\".\"a\"\"b\" IS NULL"
        );
        let (s2, f) = (
            "public",
            Object::named(
                ObjectId::path(["x"]),
                "f",
                ObjectKind::Trigger,
                Level::Names,
            ),
        );
        assert_eq!(comment_on_sql(d, s2, &f, None, "c").unwrap(), None);
    }

    #[test]
    fn quick_docs_name_the_object_and_its_keys() {
        let (db, ix) = model();
        let q = quick_doc(
            &db,
            &ix,
            &ObjectId::Oid {
                class: 1259,
                oid: 2,
            },
        )
        .unwrap();
        assert_eq!(q.title, "public.v1");
        assert_eq!(q.subtitle, "view");
    }
}

mod search {
    use std::collections::HashSet;

    use crate::synthetic::{Shape, large_model};
    use crate::*;

    fn names(ix: &SearchIndex, hits: &[Hit]) -> Vec<String> {
        hits.iter()
            .map(|h| ix.entries()[h.entry].name.clone())
            .collect()
    }

    fn index_of(names: &[(&str, ObjectKind, Option<&str>)]) -> SearchIndex {
        let mut s = SchemaModel::new("public", Level::Sources);
        for (i, (n, k, src)) in names.iter().enumerate() {
            let mut o = Object::named(
                ObjectId::Oid {
                    class: 1259,
                    oid: i as u32,
                },
                n,
                *k,
                Level::Sources,
            );
            if let Some(t) = src {
                o.body = Body::View(ViewBody {
                    definition: Some((*t).to_owned()),
                    ..ViewBody::default()
                });
            }
            s.objects.push(o);
        }
        let db = DatabaseModel {
            name: "d".into(),
            schemas: vec![s],
            shared: vec![],
        };
        SearchIndex::build([&db])
    }

    #[test]
    fn underscore_and_camel_hump_queries_find_the_object() {
        for (name, query) in [
            ("order_items", "ord_it"),
            ("order_items", "oi"),
            ("OrderItemLine", "oil"),
            ("OrderItemLine", "OrIt"),
            ("order_items", "ordit"),
            ("order_items", "ORDER_ITEMS"),
        ] {
            assert!(fuzzy_match(name, query).is_some(), "{query} vs {name}");
        }
        assert!(fuzzy_match("order_items", "xyz").is_none());
        assert!(fuzzy_match("ab", "abc").is_none());
    }

    /// Letters that are only scattered over a name do not find it: each word they are in is one
    /// they begin.
    #[test]
    fn letters_in_order_have_to_begin_the_words_they_are_in() {
        for (name, query) in [
            ("Filter is not null", "lint"),
            ("Toggle breakpoint", "lint"),
            ("Line height", "lint"),
            ("MySQL and MariaDB client tools folder", "lint"),
        ] {
            assert_eq!(fuzzy_match(name, query), None, "{query} vs {name}");
        }
        for (name, query) in [
            ("users", "usr"),
            ("customer_name", "custnm"),
            ("Format SQL", "frmt sql"),
            ("reports/daily.sql", "repdaily"),
            // The first word that begins with it is not the one that goes on.
            ("old_order_items", "ordit"),
        ] {
            assert!(fuzzy_match(name, query).is_some(), "{query} vs {name}");
        }
    }

    #[test]
    fn exact_beats_prefix_beats_segments_beats_fuzzy() {
        let ix = index_of(&[
            ("xx_orders_yy", ObjectKind::Table, None),
            ("o_r_d_e_r_s", ObjectKind::Table, None),
            ("orders_archive", ObjectKind::Table, None),
            ("orders", ObjectKind::Table, None),
            ("ord_ers_zz", ObjectKind::Table, None),
        ]);
        let hits = ix.search("orders", Boosts::default(), 10);
        let got = names(&ix, &hits);
        assert_eq!(&got[..3], ["orders", "orders_archive", "xx_orders_yy"]);
        assert!(got.contains(&"o_r_d_e_r_s".to_owned()));
    }

    #[test]
    fn highlights_are_valid_byte_ranges_for_multibyte_names() {
        let (_, hl) = fuzzy_match("straße_größe", "gr").unwrap();
        let name = "straße_größe";
        for r in hl {
            assert!(name.is_char_boundary(r.start) && name.is_char_boundary(r.end));
        }
    }

    #[test]
    fn favorites_and_recents_lift_an_object_within_its_tier() {
        let ix = index_of(&[
            ("order_a", ObjectKind::Table, None),
            ("order_b", ObjectKind::Table, None),
        ]);
        let b = ObjectId::Oid {
            class: 1259,
            oid: 1,
        };
        let fav: HashSet<ObjectId> = [b.clone()].into();
        let hits = ix.search(
            "order",
            Boosts {
                favorites: Some(&fav),
                recent: &[],
            },
            10,
        );
        assert_eq!(names(&ix, &hits)[0], "order_b");
        let recent = [ObjectId::Oid {
            class: 1259,
            oid: 0,
        }];
        let hits = ix.search(
            "order",
            Boosts {
                favorites: None,
                recent: &recent,
            },
            10,
        );
        assert_eq!(names(&ix, &hits)[0], "order_a");
    }

    #[test]
    fn kind_and_schema_qualifiers_narrow_the_search() {
        let ix = index_of(&[
            ("orders", ObjectKind::Table, None),
            ("orders_v", ObjectKind::View, Some("select 1")),
        ]);
        let hits = ix.search("kind:view orders", Boosts::default(), 10);
        assert_eq!(names(&ix, &hits), ["orders_v"]);
        let hits = ix.search("pub.ord", Boosts::default(), 10);
        assert_eq!(hits.len(), 2);
        assert!(ix.search("nope.ord", Boosts::default(), 10).is_empty());
    }

    #[test]
    fn source_search_reports_the_line_and_the_match() {
        let ix = index_of(&[
            (
                "v1",
                ObjectKind::View,
                Some("select a,\n  Total_Amount\nfrom t"),
            ),
            ("v2", ObjectKind::View, Some("select 1")),
            ("t", ObjectKind::Table, None),
        ]);
        assert_eq!(ix.searchable_sources(), 2);
        let hits = ix.search_sources("total_amount", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].line, hits[0].range.clone()), (2, 2..14));
        assert_eq!(&hits[0].text[hits[0].range.clone()], "Total_Amount");
        assert!(ix.search_sources("", 10).is_empty());
    }

    #[test]
    fn searching_the_large_model_stays_interactive() {
        let db = large_model(Shape::LARGE);
        let t = std::time::Instant::now();
        let ix = SearchIndex::build([&db]);
        let built = t.elapsed();
        let t = std::time::Instant::now();
        let hits = ix.search("t_05_0", Boosts::default(), 50);
        let objects = t.elapsed();
        let t = std::time::Instant::now();
        let _ = ix.search_sources("select", 50);
        let sources = t.elapsed();
        let t = std::time::Instant::now();
        let _ = ix.search_sources("zzz_not_there", 50);
        let miss = t.elapsed();
        eprintln!(
            "{} entries: build {built:?}, object search {objects:?}, source hit {sources:?}, source miss {miss:?}",
            ix.len()
        );
        assert!(!hits.is_empty());
        let budget = if cfg!(debug_assertions) { 1500 } else { 150 };
        for d in [objects, miss] {
            assert!(d.as_millis() < budget, "{d:?}");
        }
    }
}

fn mysql_schema() -> SchemaModel {
    let mut s = SchemaModel::new("shop", Level::Sources);
    let mut t = Object::named(
        ObjectId::path(["shop", "orders"]),
        "orders",
        ObjectKind::Table,
        Level::Sources,
    );
    t.body = Body::Table(TableBody {
        columns: vec![Column {
            auto_increment: false,
            on_update: None,
            ordinal: 1,
            name: "qty".into(),
            type_name: "int unsigned".into(),
            nullable: false,
            default: None,
            identity: None,
            generated: Some(GeneratedColumn {
                expr: "`a` + 1".into(),
                stored: false,
            }),
            hidden: false,
            invisible: true,
            unsigned: true,
            collation: None,
            comment: None,
        }],
        mysql: Some(MySqlTableOptions {
            engine: "InnoDB".into(),
            row_format: "Dynamic".into(),
            charset: "utf8mb4".into(),
            collation: "utf8mb4_0900_ai_ci".into(),
            auto_increment: Some(1042),
        }),
        ..Default::default()
    });
    let mut e = Object::named(
        ObjectId::path(["shop", "nightly_cleanup"]),
        "nightly_cleanup",
        ObjectKind::Event,
        Level::Sources,
    );
    e.body = Body::Event(EventBody {
        schedule: "EVERY 1 DAY".into(),
        status: "ENABLED".into(),
        definer: "root@localhost".into(),
        source: Some(
            "CREATE EVENT `nightly_cleanup` ON SCHEDULE EVERY 1 DAY DO DELETE FROM t".into(),
        ),
    });
    s.objects = vec![t, e];
    s
}

#[test]
fn event_roundtrips_through_the_codec() {
    let s = mysql_schema();
    let back = decode_schema(&encode_schema(&s).unwrap()).unwrap().unwrap();
    assert_eq!(back, s);
    let event = back
        .objects
        .iter()
        .find(|o| o.meta.kind == ObjectKind::Event)
        .expect("the event is kept");
    assert_eq!(event.meta.kind.label(), "event");
    assert!(
        event
            .source()
            .is_some_and(|t| t.starts_with("CREATE EVENT"))
    );
    assert!(!ObjectKind::Event.is_relation());
    assert!(!ObjectKind::Event.is_database_level());
    assert_eq!(Group::of(ObjectKind::Event), Some(Group::Events));
}

#[test]
fn mysql_table_options_and_column_flags_roundtrip() {
    let back = decode_schema(&encode_schema(&mysql_schema()).unwrap())
        .unwrap()
        .unwrap();
    let Body::Table(t) = &back.objects[0].body else {
        panic!("a table")
    };
    let opts = t.mysql.as_ref().expect("the MySQL options are kept");
    assert_eq!(
        (
            opts.engine.as_str(),
            opts.charset.as_str(),
            opts.auto_increment
        ),
        ("InnoDB", "utf8mb4", Some(1042))
    );
    let c = &t.columns[0];
    assert!(c.invisible && c.unsigned);
    assert_eq!(
        c.generation_text().as_deref(),
        Some("GENERATED ALWAYS AS (`a` + 1) VIRTUAL")
    );
}

#[test]
fn a_blob_of_version_6_is_read_and_older_ones_are_discarded() {
    // Written by SaveSlot at version 6, before a schema said what is below its tables (ADR-098).
    let blob = include_bytes!("fixtures/schema_v6.bin");
    let schema = decode_schema(blob).unwrap().expect("version 6 is read");
    assert_eq!(schema.name, "Public");
    assert_eq!(schema.fingerprint.as_deref(), Some("f6"));
    let names: Vec<&str> = schema
        .objects
        .iter()
        .map(|o| o.meta.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Orders",
            "items",
            "big_orders",
            "orders",
            "nightly_cleanup",
            "event"
        ]
    );
    let Body::Table(event) = &schema.objects[5].body else {
        panic!("a table")
    };
    let children = event.partition.as_ref().map(|p| p.children.as_slice());
    assert_eq!(
        children,
        Some(&[("public".into(), "event_1".into())][..]),
        "the last object is whole"
    );
    assert!(!schema.dependencies.is_empty());
    assert_eq!(schema.below, None, "nobody looked");

    let shared = decode_shared(include_bytes!("fixtures/shared_v6.bin")).unwrap();
    assert_eq!(shared, Some(schema.objects));

    // Version 5 had no `on_update`, so reading its bytes as a later version would be wrong.
    let mut older = blob.to_vec();
    older[..4].copy_from_slice(&5u32.to_le_bytes());
    assert!(decode_schema(&older).unwrap().is_none());
    assert!(is_readable(6) && is_readable(MODEL_VERSION));
    assert!(!is_readable(5) && !is_readable(MODEL_VERSION + 1));
}

#[test]
fn what_is_below_a_table_survives_encoding() {
    let mut s = SchemaModel::new("public", Level::Structure);
    s.below = Some(vec![TableLink {
        parent: ("public".into(), "p".into()),
        child: ("archive".into(), "x".into()),
    }]);
    let blob = encode_schema(&s).unwrap();
    assert_eq!(decode_schema(&blob).unwrap(), Some(s));
}

#[test]
fn system_schemas_are_grouped_for_mysql() {
    use std::collections::HashSet;
    let mut db = DatabaseModel {
        name: "server".into(),
        schemas: Vec::new(),
        shared: Vec::new(),
    };
    for name in [
        "shop",
        "mysql",
        "sys",
        "performance_schema",
        "information_schema",
    ] {
        let mut s = SchemaModel::new(name, Level::Structure);
        s.objects = vec![table(name, "t", 1)];
        db.schemas.push(s);
    }
    let labels_for = |engine: EngineKind, show_system: bool| {
        let d = dialect_for(engine);
        let ix = ModelIndex::build(&db, d);
        let expanded: HashSet<String> = ["db:server".to_owned()].into();
        let favorites = HashSet::new();
        let o = ExplorerOptions {
            expanded: &expanded,
            filter: "",
            show_system,
            hide_empty_groups: true,
            sort: SortBy::Name,
            favorites: &favorites,
            all_databases: true,
            renamed: None,
            jobs: false,
            admin: Vec::new(),
        };
        build_explorer(&db, &ix, d, &o)
            .into_iter()
            .map(|r| r.label)
            .collect::<Vec<_>>()
    };
    let hidden = labels_for(EngineKind::MySql, false);
    assert!(hidden.contains(&"shop".to_owned()), "{hidden:?}");
    for system in ["mysql", "sys", "performance_schema", "information_schema"] {
        assert!(
            !hidden.contains(&system.to_owned()),
            "{system} in {hidden:?}"
        );
        assert!(labels_for(EngineKind::MariaDb, true).contains(&system.to_owned()));
    }
    // A PostgreSQL schema that happens to be called `mysql` or `sys` is the user's own.
    let pg = labels_for(EngineKind::Postgres, false);
    assert!(
        pg.contains(&"mysql".to_owned()) && pg.contains(&"sys".to_owned()),
        "{pg:?}"
    );
}

#[test]
fn an_auto_increment_column_says_so_and_an_ordinary_one_says_nothing() {
    let mut c = Column {
        ordinal: 1,
        name: "id".into(),
        type_name: "bigint".into(),
        nullable: false,
        default: None,
        identity: None,
        generated: None,
        hidden: false,
        invisible: false,
        unsigned: false,
        auto_increment: false,
        on_update: None,
        collation: None,
        comment: None,
    };
    assert_eq!(c.generation_text(), None);
    c.auto_increment = true;
    assert_eq!(c.generation_text().as_deref(), Some("AUTO_INCREMENT"));
}

#[test]
fn accounts_and_roles_are_database_level_kinds() {
    for (kind, label) in [(ObjectKind::User, "user"), (ObjectKind::Role, "role")] {
        assert_eq!(kind.label(), label);
        assert!(kind.is_database_level() && !kind.is_relation());
        assert_eq!(Group::of(kind), None, "they are not listed in a schema");
    }
}
