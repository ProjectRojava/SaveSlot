use proptest::prelude::*;
use saveslot_core::IndexKey;
use saveslot_model::{ForeignRef, ObjectId};

use super::*;
use crate::generate::database;

const PG: EngineKind = EngineKind::Postgres;

fn column(name: &str, type_name: &str) -> Column {
    Column {
        auto_increment: false,
        on_update: None,
        invisible: false,
        unsigned: false,
        ordinal: 0,
        name: name.into(),
        type_name: type_name.into(),
        nullable: true,
        default: None,
        identity: None,
        generated: None,
        hidden: false,
        collation: None,
        comment: None,
    }
}

fn constraint(name: &str, kind: ConstraintKind, columns: &[&str]) -> Constraint {
    Constraint {
        name: name.into(),
        kind,
        columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        definition: String::new(),
        foreign: None,
        deferrable: false,
        initially_deferred: false,
        validated: true,
        check_expr: None,
    }
}

fn foreign_key(name: &str, column: &str, table: &str) -> Constraint {
    let mut c = constraint(name, ConstraintKind::ForeignKey, &[column]);
    c.foreign = Some(ForeignRef {
        schema: "public".into(),
        table: table.into(),
        columns: vec!["id".into()],
        on_update: "NO ACTION".into(),
        on_delete: "NO ACTION".into(),
        match_full: false,
    });
    c
}

fn index(name: &str, column: &str, unique: bool) -> Index {
    Index {
        name: name.into(),
        keys: vec![IndexKey {
            expr: column.into(),
            ..IndexKey::default()
        }],
        include: vec![],
        unique,
        primary: false,
        method: "btree".into(),
        predicate: None,
        nulls_not_distinct: false,
        hash_buckets: None,
        definition: String::new(),
    }
}

fn object(name: &str, kind: ObjectKind, body: Body) -> Object {
    let mut o = Object::named(ObjectId::path(["public", name]), name, kind, Level::Sources);
    o.body = body;
    o
}

fn table(name: &str, columns: Vec<Column>, constraints: Vec<Constraint>) -> Object {
    object(
        name,
        ObjectKind::Table,
        Body::Table(TableBody {
            columns,
            constraints,
            ..TableBody::default()
        }),
    )
}

fn view(name: &str, sql: &str) -> Object {
    object(
        name,
        ObjectKind::View,
        Body::View(ViewBody {
            definition: Some(sql.into()),
            ..ViewBody::default()
        }),
    )
}

fn db(objects: Vec<Object>) -> DatabaseModel {
    let mut schema = SchemaModel::new("public", Level::Sources);
    schema.objects = objects;
    DatabaseModel {
        name: "d".into(),
        schemas: vec![schema],
        shared: vec![],
    }
}

fn run(left: &DatabaseModel, right: &DatabaseModel) -> Vec<Change> {
    diff(
        Side {
            model: left,
            engine: PG,
        },
        Side {
            model: right,
            engine: PG,
        },
        &DiffOptions::default(),
    )
    .expect("comparable")
}

/// `"create t"`, `"alter t AddColumn"`, … in order.
fn summary(changes: &[Change]) -> Vec<String> {
    changes
        .iter()
        .map(|c| {
            let name = match &c.object {
                Subject::Schema(s) => s.clone(),
                Subject::Object(k) => k.name.clone(),
            };
            match &c.kind {
                ChangeKind::Create => format!("create {name}"),
                ChangeKind::Drop => format!("drop {name}"),
                ChangeKind::Alter(ops) => {
                    let op = format!("{:?}", ops[0]);
                    let op = op.split(['(', ' ']).next().unwrap_or_default().to_owned();
                    format!("alter {name} {op}")
                }
            }
        })
        .collect()
}

#[test]
fn tables_that_reference_each_other_get_their_foreign_keys_last() {
    let pair = db(vec![
        table(
            "a",
            vec![column("id", "integer"), column("b", "integer")],
            vec![foreign_key("a_b", "b", "b")],
        ),
        table(
            "b",
            vec![column("id", "integer"), column("a", "integer")],
            vec![foreign_key("b_a", "a", "a")],
        ),
    ]);
    let empty = db(vec![]);
    assert_eq!(
        summary(&run(&empty, &pair)),
        [
            "create a",
            "create b",
            "alter a AddConstraint",
            "alter b AddConstraint"
        ]
    );
    assert_eq!(
        summary(&run(&pair, &empty)),
        [
            "alter a DropConstraint",
            "alter b DropConstraint",
            "drop a",
            "drop b"
        ]
    );
    let changes = run(&empty, &pair);
    assert_eq!(changes[2].depends_on, [0, 1]);
}

#[test]
fn views_are_recreated_around_a_type_change_and_in_reading_order() {
    let left = db(vec![
        view("top", "SELECT n FROM mid"),
        view("mid", "SELECT n FROM t"),
        table("t", vec![column("n", "integer")], vec![]),
    ]);
    let right = db(vec![
        view("top", "SELECT n FROM mid"),
        view("mid", "SELECT n FROM t"),
        table("t", vec![column("n", "bigint")], vec![]),
    ]);
    let changes = run(&left, &right);
    assert_eq!(
        summary(&changes),
        [
            "drop top",
            "drop mid",
            "alter t AlterColumn",
            "create mid",
            "create top"
        ]
    );
    assert!(changes.iter().all(|c| c.destructive.is_none()));
}

#[test]
fn every_way_of_losing_data_or_failing_is_flagged() {
    let mut b_not_null = column("b", "integer");
    b_not_null.nullable = false;
    let mut required = column("r", "integer");
    required.nullable = false;
    let left = db(vec![
        table(
            "t",
            vec![
                column("narrow", "bigint"),
                column("wide", "integer"),
                column("b", "integer"),
                column("gone", "text"),
            ],
            vec![],
        ),
        table("old", vec![column("id", "integer")], vec![]),
    ]);
    let mut t = table(
        "t",
        vec![
            column("narrow", "integer"),
            column("wide", "bigint"),
            b_not_null,
            required,
        ],
        vec![constraint("u", ConstraintKind::Unique, &["b"])],
    );
    if let Body::Table(body) = &mut t.body {
        body.indexes.push(index("i", "wide", true));
    }
    let right = db(vec![t]);
    let flagged: Vec<String> = run(&left, &right)
        .iter()
        .map(|c| {
            let line = summary(std::slice::from_ref(c)).remove(0);
            format!("{line}: {}", c.destructive.is_some())
        })
        .collect();
    assert_eq!(
        flagged,
        [
            "drop old: true",
            "alter t DropColumn: true",
            "alter t AlterColumn: true",  // narrowing
            "alter t AlterColumn: false", // widening
            "alter t AlterColumn: true",  // NOT NULL
            "alter t AddColumn: true",    // NOT NULL, no default
            "alter t AddConstraint: true",
            "alter t AddIndex: true",
        ]
    );
}

#[test]
fn spellings_and_column_order_are_not_changes_and_options_silence_the_rest() {
    let mut a = column("s", "character varying(5)");
    a.default = Some("'x'::character varying".into());
    a.comment = Some("one".into());
    let mut b = column("s", "varchar(5)");
    b.default = Some("'x':::STRING".into());
    b.comment = Some("two".into());
    let left = db(vec![table("t", vec![column("n", "int4"), a], vec![])]);
    let right = db(vec![table("t", vec![b, column("n", "integer")], vec![])]);
    assert_eq!(summary(&run(&left, &right)), ["alter t AlterColumn"]);
    let quiet = DiffOptions {
        ignore_comments: true,
        ..DiffOptions::default()
    };
    let side = |model| Side { model, engine: PG };
    assert!(diff(side(&left), side(&right), &quiet).unwrap().is_empty());
    let ordered = DiffOptions {
        compare_column_order: true,
        ..quiet.clone()
    };
    assert_eq!(
        summary(&diff(side(&left), side(&right), &ordered).unwrap()),
        ["alter t ReorderColumns"]
    );
    let elsewhere = DiffOptions {
        schemas: Some(vec!["other".into()]),
        ..DiffOptions::default()
    };
    assert!(
        diff(side(&left), side(&right), &elsewhere)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn renames_are_suggested_and_the_changes_stay_a_drop_and_an_add() {
    let mut old = column("a", "text");
    old.ordinal = 1;
    let mut new = column("b", "text");
    new.ordinal = 1;
    let left = db(vec![
        table("t", vec![old], vec![]),
        table("x", vec![column("k", "integer")], vec![]),
    ]);
    let right = db(vec![
        table("t", vec![new], vec![]),
        table("y", vec![column("k", "int4")], vec![]),
    ]);
    let changes = run(&left, &right);
    assert_eq!(
        summary(&changes),
        [
            "drop x",
            "create y",
            "alter t DropColumn",
            "alter t AddColumn"
        ]
    );
    let side = |model| Side { model, engine: PG };
    let found: Vec<(bool, String, String)> = renames(&changes, side(&left), side(&right))
        .into_iter()
        .map(|r| (r.column, r.from, r.to))
        .collect();
    assert_eq!(
        found,
        [
            (false, "x".into(), "y".into()),
            (true, "a".into(), "b".into())
        ]
    );
}

#[test]
fn unreadable_sides_and_unrelated_engines_are_errors_not_equality() {
    let full = db(vec![table("t", vec![column("n", "integer")], vec![])]);
    let mut names = full.clone();
    names.schemas[0].level = Level::Names;
    let side = |model, engine| Side { model, engine };
    assert!(matches!(
        diff(side(&names, PG), side(&full, PG), &DiffOptions::default()),
        Err(DiffError::NotLoaded { .. })
    ));
    assert_eq!(
        diff(
            side(&full, PG),
            side(&full, EngineKind::Sqlite),
            &DiffOptions::default()
        ),
        Err(DiffError::Engines(PG, EngineKind::Sqlite))
    );
}

#[test]
fn a_key_column_is_compared_by_whether_it_can_hold_null() {
    let shop = |nullable, type_name: &str, options: fn(&mut TableBody)| {
        let id = Column {
            nullable,
            ..column("id", type_name)
        };
        let key = constraint("", ConstraintKind::PrimaryKey, &["id"]);
        let mut t = table("t", vec![id, column("n", "text")], vec![key]);
        let Body::Table(body) = &mut t.body else {
            panic!("a table");
        };
        options(body);
        db(vec![t])
    };
    let plain: fn(&mut TableBody) = |_| {};
    let changes = |left: &DatabaseModel, right: &DatabaseModel| {
        let side = |model| Side {
            model,
            engine: EngineKind::Sqlite,
        };
        diff(side(left), side(right), &DiffOptions::default()).expect("comparable")
    };
    // The rowid, and the keys of STRICT and WITHOUT ROWID tables, never hold one.
    for (type_name, options) in [
        ("INTEGER", plain),
        ("text", |t| t.strict = true),
        ("text", |t| t.without_rowid = true),
    ] {
        let (bare, said) = (
            shop(true, type_name, options),
            shop(false, type_name, options),
        );
        assert_eq!(changes(&bare, &said), vec![]);
        assert_eq!(changes(&said, &bare), vec![]);
    }
    // Any other key does unless it says otherwise.
    let (bare, said) = (shop(true, "text", plain), shop(false, "text", plain));
    let [loosened] = &changes(&said, &bare)[..] else {
        panic!("one change");
    };
    assert_eq!(loosened.destructive, None);
    let [tightened] = &changes(&bare, &said)[..] else {
        panic!("one change");
    };
    let why = tightened.destructive.as_deref().unwrap_or_default();
    assert!(why.contains("NOT NULL on id fails"), "{why}");
}

fn engines() -> impl Strategy<Value = EngineKind> {
    prop::sample::select(vec![
        EngineKind::Postgres,
        EngineKind::Cockroach,
        EngineKind::Sqlite,
    ])
}

fn pairs() -> impl Strategy<Value = (EngineKind, DatabaseModel, DatabaseModel)> {
    engines().prop_flat_map(|e| (Just(e), database(e), database(e)))
}

proptest! {
    #[test]
    fn a_generated_schema_resolves_and_equals_itself((engine, a, _) in pairs()) {
        let schema = &a.schemas[0];
        for o in &schema.objects {
            if let Body::Table(t) = &o.body {
                for c in &t.constraints {
                    for name in &c.columns {
                        prop_assert!(t.columns.iter().any(|x| x.name == *name));
                    }
                    if let Some(f) = &c.foreign {
                        let target = schema.objects.iter().find(|o| o.meta.name == f.table);
                        let resolves = matches!(
                            target.map(|o| &o.body),
                            Some(Body::Table(b)) if f.columns.iter().all(|n| {
                                b.columns.iter().any(|x| x.name == *n)
                            })
                        );
                        prop_assert!(resolves, "{} points nowhere", c.name);
                    }
                }
            }
        }
        let side = Side { model: &a, engine };
        prop_assert_eq!(diff(side, side, &DiffOptions::default()).unwrap(), vec![]);
    }

    #[test]
    fn every_change_comes_after_what_it_needs((engine, a, b) in pairs()) {
        let side = |model| Side { model, engine };
        let changes = diff(side(&a), side(&b), &DiffOptions::default()).unwrap();
        let at = |kind: &ChangeKind, name: &str| {
            changes.iter().position(|c| {
                c.kind == *kind && matches!(&c.object, Subject::Object(k) if k.name == name)
            })
        };
        for (i, c) in changes.iter().enumerate() {
            prop_assert!(c.depends_on.iter().all(|&d| d < i));
            let Subject::Object(key) = &c.object else { continue };
            let ChangeKind::Alter(ops) = &c.kind else { continue };
            let Some(Body::Table(t)) = b.schemas[0]
                .objects
                .iter()
                .find(|o| o.meta.name == key.name)
                .map(|o| &o.body)
            else {
                continue;
            };
            for op in ops {
                let AlterOp::AddConstraint(name) = op else { continue };
                let Some(f) = t
                    .constraints
                    .iter()
                    .find(|x| x.name == *name)
                    .and_then(|x| x.foreign.as_ref())
                else {
                    continue;
                };
                for table in [&f.table, &key.name] {
                    if let Some(created) = at(&ChangeKind::Create, table) {
                        prop_assert!(created < i);
                    }
                }
            }
        }
        // A view is dropped before its table, and created after it.
        for n in 0..6 {
            let (view, table) = (format!("v{n}"), format!("t{n}"));
            if let (Some(v), Some(t)) =
                (at(&ChangeKind::Drop, &view), at(&ChangeKind::Drop, &table))
            {
                prop_assert!(v < t);
            }
            if let (Some(v), Some(t)) =
                (at(&ChangeKind::Create, &view), at(&ChangeKind::Create, &table))
            {
                prop_assert!(t < v);
            }
        }
    }
}

#[test]
fn a_foreign_key_is_taken_off_while_the_key_it_points_at_is_replaced() {
    let schema = |key: &str| {
        db(vec![
            table(
                "p",
                vec![column("id", "integer")],
                vec![constraint(key, ConstraintKind::Unique, &["id"])],
            ),
            table(
                "c",
                vec![column("p", "integer")],
                vec![foreign_key("c_p", "p", "p")],
            ),
        ])
    };
    let changes = run(&schema("old"), &schema("new"));
    assert_eq!(
        summary(&changes),
        [
            "alter c DropConstraint",
            "alter p DropConstraint",
            "alter p AddConstraint",
            "alter c AddConstraint"
        ]
    );
}

#[test]
fn sqlites_automatic_indexes_are_part_of_their_constraint() {
    let plain = db(vec![table("t", vec![column("a", "integer")], vec![])]);
    let mut unique = table(
        "t",
        vec![column("a", "integer")],
        vec![constraint("t_a_key", ConstraintKind::Unique, &["a"])],
    );
    if let Body::Table(t) = &mut unique.body {
        t.indexes.push(index("sqlite_autoindex_t_1", "a", true));
    }
    assert_eq!(
        summary(&run(&plain, &db(vec![unique]))),
        ["alter t AddConstraint"]
    );
}

#[test]
fn a_sequence_goes_with_the_table_that_owns_it() {
    let sequence = object(
        "t_id_seq",
        ObjectKind::Sequence,
        Body::Sequence(saveslot_model::SequenceBody {
            options: saveslot_model::SequenceOptions {
                data_type: "integer".into(),
                start: 1,
                increment: 1,
                min: 1,
                max: 100,
                cache: 1,
                cycle: false,
            },
            owned_by: Some(("public".into(), "t".into(), "id".into())),
        }),
    );
    let left = db(vec![
        sequence,
        table("t", vec![column("id", "integer")], vec![]),
    ]);
    assert_eq!(summary(&run(&left, &db(vec![]))), ["drop t"]);
}
