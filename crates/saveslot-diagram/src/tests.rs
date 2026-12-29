use std::collections::BTreeSet;
use std::time::Instant;

use proptest::prelude::*;
use saveslot_core::VirtualForeignKey;
use saveslot_model::synthetic::{Shape, large_model};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, ForeignRef, Level, Object, ObjectId, ObjectKind,
    ObjectMeta, SchemaModel, TableBody,
};

use crate::*;

fn column(name: &str, type_name: &str, nullable: bool) -> Column {
    Column {
        auto_increment: false,
        on_update: None,
        invisible: false,
        unsigned: false,
        ordinal: 0,
        name: name.into(),
        type_name: type_name.into(),
        nullable,
        default: None,
        identity: None,
        generated: None,
        hidden: false,
        collation: None,
        comment: None,
    }
}

fn constraint(kind: ConstraintKind, columns: &[&str], to: Option<(&str, &str)>) -> Constraint {
    Constraint {
        name: "c".into(),
        kind,
        columns: columns.iter().map(|c| (*c).into()).collect(),
        definition: String::new(),
        foreign: to.map(|(table, column)| ForeignRef {
            schema: "s".into(),
            table: table.into(),
            columns: vec![column.into()],
            on_update: String::new(),
            on_delete: String::new(),
            match_full: false,
        }),
        deferrable: false,
        initially_deferred: false,
        validated: true,
        check_expr: None,
    }
}

fn table(name: &str, columns: Vec<Column>, constraints: Vec<Constraint>) -> Object {
    Object {
        meta: ObjectMeta {
            id: ObjectId::path(["s", name]),
            name: name.into(),
            kind: ObjectKind::Table,
            owner: None,
            grants: Vec::new(),
            comment: None,
            introspected_at: 0,
            level: Level::Structure,
        },
        body: Body::Table(TableBody {
            columns,
            constraints,
            ..TableBody::default()
        }),
    }
}

/// customers ← orders ← lines, a self-reference, and two keys from orders to customers.
fn shop() -> SchemaModel {
    let pk = |c: &[&str]| constraint(ConstraintKind::PrimaryKey, c, None);
    let fk = |c: &str, t: &str| constraint(ConstraintKind::ForeignKey, &[c], Some((t, "id")));
    let mut schema = SchemaModel::new("s", Level::Structure);
    schema.objects = vec![
        table(
            "customers",
            vec![
                column("id", "integer", false),
                column("referrer", "integer", true),
                column("e-mail address", "character varying(20)", false),
            ],
            vec![
                pk(&["id"]),
                constraint(ConstraintKind::Unique, &["e-mail address"], None),
                fk("referrer", "customers"),
            ],
        ),
        table(
            "lines",
            vec![
                column("order_id", "integer", false),
                column("total", "numeric(10,2)", false),
            ],
            vec![fk("order_id", "orders"), pk(&["order_id"])],
        ),
        table(
            "orders",
            vec![
                column("id", "integer", false),
                column("buyer", "integer", false),
                column("payer", "integer", true),
                column("placed \"at\"", "timestamp with time zone", false),
            ],
            vec![
                pk(&["id"]),
                fk("buyer", "customers"),
                fk("payer", "customers"),
                fk("id", "nowhere"),
            ],
        ),
        table(
            "lonely.ünïcode",
            vec![
                column("a<b>&", "text", true),
                column("prénom", "text", true),
            ],
            vec![],
        ),
    ];
    schema
}

fn all(catalog: &Catalog) -> BTreeSet<TableId> {
    catalog.tables.keys().cloned().collect()
}

fn placed(scene: &Scene) -> Vec<(String, i32, i32)> {
    scene
        .boxes
        .iter()
        .zip(layout(scene))
        .map(|(b, p)| (b.id.name.clone(), p.x.round() as i32, p.y.round() as i32))
        .collect()
}

fn overlapping(rects: &[Rect]) -> usize {
    let hit = |a: &Rect, b: &Rect| {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    };
    rects
        .iter()
        .enumerate()
        .map(|(i, a)| rects[i + 1..].iter().filter(|b| hit(a, b)).count())
        .sum()
}

#[test]
fn the_catalog_reads_cardinality_from_keys_and_nullability() {
    let catalog = Catalog::new(&[shop()], &[]);
    let found: Vec<(&str, &str, bool, bool)> = catalog
        .links
        .iter()
        .map(|l| {
            (
                l.from.name.as_str(),
                l.from_columns[0].as_str(),
                l.one_to_one,
                l.optional,
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("customers", "referrer", false, true),
            ("lines", "order_id", true, false),
            ("orders", "buyer", false, false),
            ("orders", "payer", false, true),
        ],
        "the reference to a table outside the schema is dropped"
    );
}

#[test]
fn related_tables_are_found_in_both_directions_to_a_depth() {
    let catalog = Catalog::new(&[shop()], &[]);
    let roots = BTreeSet::from([TableId::new("s", "customers")]);
    let names = |depth| -> Vec<String> {
        catalog
            .related(&roots, depth)
            .into_iter()
            .map(|t| t.name)
            .collect()
    };
    assert_eq!(names(0), ["customers"]);
    assert_eq!(names(1), ["customers", "orders"]);
    assert_eq!(names(5), ["customers", "lines", "orders"]);
}

#[test]
fn detail_levels_choose_the_rows() {
    let catalog = Catalog::new(&[shop()], &[]);
    let rows = |detail| -> usize {
        let scene = Scene::new(&catalog, &all(&catalog), detail);
        scene.boxes.iter().map(|b| b.rows.len()).sum()
    };
    assert_eq!(rows(Detail::All), 11);
    assert_eq!(rows(Detail::Keys), 7);
    assert_eq!(rows(Detail::Names), 0);
}

#[test]
fn a_virtual_key_is_an_edge_marked_as_virtual() {
    let key = VirtualForeignKey {
        database: "d".into(),
        schema: "s".into(),
        table: "lonely.ünïcode".into(),
        columns: vec!["a<b>&".into()],
        ref_schema: "s".into(),
        ref_table: "orders".into(),
        ref_columns: vec!["id".into()],
    };
    let catalog = Catalog::new(&[shop()], &[key]);
    let scene = Scene::new(&catalog, &all(&catalog), Detail::All);
    assert_eq!(scene.edges.iter().filter(|e| e.virtual_key).count(), 1);
    let positions = layout(&scene);
    assert!(svg(&scene, &positions).contains("stroke-dasharray"));
    assert!(mermaid(&catalog, &all(&catalog)).contains("|o..o{"));
    assert!(dbml(&catalog, &all(&catalog)).contains("// virtual"));
}

#[test]
fn small_graphs_are_laid_out_the_same_way_every_time() {
    let catalog = Catalog::new(&[shop()], &[]);
    let scene = Scene::new(&catalog, &all(&catalog), Detail::All);
    let first = placed(&scene);
    assert_eq!(first, placed(&scene));
    // Referenced tables are to the left of those that reference them.
    let x = |name: &str| first.iter().find(|p| p.0 == name).map(|p| p.1);
    assert!(
        x("customers") < x("orders") && x("orders") < x("lines"),
        "{first:?}"
    );
    assert_eq!(overlapping(&rects(&scene, &layout(&scene))), 0);
    insta_like(&first);
}

/// The positions themselves, so a change of layout is seen and agreed to.
fn insta_like(found: &[(String, i32, i32)]) {
    let text: Vec<String> = found
        .iter()
        .map(|(n, x, y)| format!("{n} {x},{y}"))
        .collect();
    assert_eq!(
        text.join("; "),
        "customers 0,9; lines 771,18; lonely.ünïcode 0,160; orders 386,0"
    );
}

#[test]
fn empty_single_and_cyclic_graphs_are_laid_out() {
    assert!(layout(&Scene::default()).is_empty());
    let mut schema = SchemaModel::new("s", Level::Structure);
    let fk = |t: &str| constraint(ConstraintKind::ForeignKey, &["r"], Some((t, "r")));
    schema.objects = vec![table("a", vec![column("r", "int", true)], vec![fk("a")])];
    let one = Catalog::new(&[schema.clone()], &[]);
    let scene = Scene::new(&one, &all(&one), Detail::All);
    assert_eq!(layout(&scene), [Point::default()]);
    // The self-reference loops out on the right and comes back.
    let path = &route(&scene, &rects(&scene, &layout(&scene)))[0];
    assert!(path[1].x > path[0].x && path[2].y != path[1].y, "{path:?}");

    schema
        .objects
        .push(table("b", vec![column("r", "int", true)], vec![fk("c")]));
    schema
        .objects
        .push(table("c", vec![column("r", "int", true)], vec![fk("a")]));
    schema.objects[0] = table("a", vec![column("r", "int", true)], vec![fk("b")]);
    let cycle = Catalog::new(&[schema], &[]);
    let scene = Scene::new(&cycle, &all(&cycle), Detail::All);
    let positions = layout(&scene);
    assert_eq!(overlapping(&rects(&scene, &positions)), 0);
    for path in route(&scene, &rects(&scene, &positions)) {
        assert!(
            path.windows(2)
                .all(|w| w[0].x == w[1].x || w[0].y == w[1].y),
            "orthogonal: {path:?}"
        );
    }
}

#[test]
fn saved_positions_stay_and_new_tables_go_beside_them() {
    let catalog = Catalog::new(&[shop()], &[]);
    let scene = Scene::new(&catalog, &all(&catalog), Detail::All);
    let auto = layout(&scene);
    assert_eq!(arranged(&scene, auto.clone(), &Default::default()), auto);
    let at = Point { x: -500.0, y: 40.0 };
    let saved = [(TableId::new("s", "orders"), at)].into();
    let merged = arranged(&scene, auto, &saved);
    let boxes = rects(&scene, &merged);
    assert_eq!(overlapping(&boxes), 0);
    for (node, rect) in scene.boxes.iter().zip(&boxes) {
        if node.id.name == "orders" {
            assert_eq!((rect.x, rect.y), (at.x, at.y));
        } else {
            assert!(rect.x > at.x + 160.0, "{}: {rect:?}", node.id.name);
        }
    }
}

/// Graphs on which `rust-sugiyama` 0.4.0 looped forever (ADR-070).
#[test]
fn references_in_cycles_are_laid_out() {
    let graphs: [&[(usize, usize)]; 2] = [
        &[
            (0, 2),
            (0, 3),
            (0, 4),
            (1, 0),
            (1, 2),
            (1, 3),
            (1, 4),
            (2, 0),
            (2, 1),
            (3, 0),
            (3, 1),
            (3, 2),
            (4, 0),
            (4, 2),
        ],
        &[
            (1, 4),
            (1, 6),
            (2, 0),
            (2, 4),
            (2, 5),
            (3, 5),
            (4, 2),
            (6, 1),
            (6, 3),
            (6, 5),
        ],
    ];
    for pairs in graphs {
        let catalog = graph(7, pairs);
        let scene = Scene::new(&catalog, &all(&catalog), Detail::All);
        assert_eq!(overlapping(&rects(&scene, &layout(&scene))), 0);
    }
}

/// `n` tables with a reference for each pair.
fn graph(n: usize, pairs: &[(usize, usize)]) -> Catalog {
    let mut schema = SchemaModel::new("s", Level::Structure);
    schema.objects = (0..n)
        .map(|i| {
            let keys = pairs
                .iter()
                .filter(|(a, _)| a % n == i)
                .map(|(_, b)| {
                    let to = format!("t{}", b % n);
                    constraint(ConstraintKind::ForeignKey, &["r"], Some((to.as_str(), "r")))
                })
                .collect();
            table(&format!("t{i}"), vec![column("r", "int", true)], keys)
        })
        .collect();
    Catalog::new(&[schema], &[])
}

#[test]
fn every_export_escapes_awkward_names() {
    let catalog = Catalog::new(&[shop()], &[]);
    let tables = all(&catalog);
    assert_eq!(
        mermaid(&catalog, &tables),
        r#"erDiagram
    "s.customers" {
        integer id PK
        integer referrer FK
        character_varying(20) e-mail_address UK "e-mail address"
    }
    "s.lines" {
        integer order_id PK, FK
        numeric(10-2) total
    }
    "s.lonely.ünïcode" {
        text a_b__ "a<b>&"
        text pr_nom "prénom"
    }
    "s.orders" {
        integer id PK
        integer buyer FK
        integer payer FK
        timestamp_with_time_zone placed__at_ "placed 'at'"
    }
    "s.customers" |o--o{ "s.customers" : "referrer"
    "s.orders" ||--o| "s.lines" : "order_id"
    "s.customers" ||--o{ "s.orders" : "buyer"
    "s.customers" |o--o{ "s.orders" : "payer"
"#
    );
    assert_eq!(
        plantuml(&catalog, &tables),
        r#"@startuml
hide circle
skinparam linetype ortho
entity "s.customers" as e0 {
  * id : integer <<PK>>
  referrer : integer <<FK>>
  * e-mail address : character varying(20) <<U>>
}
entity "s.lines" as e1 {
  * order_id : integer <<PK>> <<FK>>
  * total : numeric(10,2)
}
entity "s.lonely.ünïcode" as e2 {
  a<b>& : text
  prénom : text
}
entity "s.orders" as e3 {
  * id : integer <<PK>>
  * buyer : integer <<FK>>
  payer : integer <<FK>>
  * placed "at" : timestamp with time zone
}
e0 |o--o{ e0 : referrer
e3 ||--o| e1 : order_id
e0 ||--o{ e3 : buyer
e0 |o--o{ e3 : payer
@enduml
"#
    );
    assert_eq!(
        dbml(&catalog, &tables),
        r#"Table "s"."customers" {
  "id" "integer" [pk, not null]
  "referrer" "integer"
  "e-mail address" "character varying(20)" [unique, not null]
}

Table "s"."lines" {
  "order_id" "integer" [pk, not null]
  "total" "numeric(10,2)" [not null]
}

Table "s"."lonely.ünïcode" {
  "a<b>&" "text"
  "prénom" "text"
}

Table "s"."orders" {
  "id" "integer" [pk, not null]
  "buyer" "integer" [not null]
  "payer" "integer"
  "placed 'at'" "timestamp with time zone" [not null]
}

Ref: "s"."customers"."referrer" > "s"."customers"."id"
Ref: "s"."lines"."order_id" - "s"."orders"."id"
Ref: "s"."orders"."buyer" > "s"."customers"."id"
Ref: "s"."orders"."payer" > "s"."customers"."id"
"#
    );
    let scene = Scene::new(&catalog, &tables, Detail::All);
    let svg = svg(&scene, &layout(&scene));
    assert!(
        svg.contains("a&lt;b&gt;&amp;") && !svg.contains("a<b>"),
        "{svg}"
    );
}

#[test]
fn a_png_is_capped_and_says_so() {
    let catalog = Catalog::new(&[shop()], &[]);
    let scene = Scene::new(&catalog, &all(&catalog), Detail::All);
    let mut positions = layout(&scene);
    let small = png(&svg(&scene, &positions)).expect("drawn");
    assert!(!small.scaled_down && small.bytes.starts_with(b"\x89PNG"));
    positions[0].x += 20_000.0;
    let big = png(&svg(&scene, &positions)).expect("drawn");
    assert!(big.scaled_down);
    assert_eq!(big.width, MAX_PNG_SIDE);
}

/// 200 tables of the large fixture's shape with 400 references, as in S20.
#[test]
fn two_hundred_tables_lay_out_within_the_budget() {
    let model = large_model(Shape {
        schemas: 1,
        tables: 200,
        columns_per_table: 20,
        views: 0,
        functions: 0,
    });
    let names: Vec<String> = Catalog::new(&model.schemas, &[])
        .tables
        .keys()
        .map(|t| t.name.clone())
        .collect();
    let keys: Vec<VirtualForeignKey> = (1..names.len())
        .flat_map(|i| [(i, i / 3), (i, (i * 7 + 3) % names.len())])
        .map(|(a, b)| VirtualForeignKey {
            database: "large".into(),
            schema: "schema_00".into(),
            table: names[a].clone(),
            columns: vec!["id".into()],
            ref_schema: "schema_00".into(),
            ref_table: names[b].clone(),
            ref_columns: vec!["id".into()],
        })
        .collect();
    let catalog = Catalog::new(&model.schemas, &keys);
    assert!(catalog.links.len() >= 400);
    let started = Instant::now();
    let scene = Scene::new(&catalog, &all(&catalog), Detail::All);
    let positions = layout(&scene);
    let routes = route(&scene, &rects(&scene, &positions));
    let took = started.elapsed();
    eprintln!("200 tables, {} edges: {took:?}", routes.len());
    assert_eq!(scene.boxes.len(), 200);
    assert_eq!(overlapping(&rects(&scene, &positions)), 0);
    // Unoptimised builds are several times slower than the release budget of 2 s.
    assert!(
        took.as_secs() < if cfg!(debug_assertions) { 20 } else { 2 },
        "{took:?}"
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]
    /// Whatever shape a schema has, it is laid out without overlaps.
    #[test]
    fn any_references_can_be_laid_out(
        n in 1usize..30,
        pairs in proptest::collection::vec((0usize..30, 0usize..30), 0..90),
    ) {
        let catalog = graph(n, &pairs);
        let scene = Scene::new(&catalog, &all(&catalog), Detail::All);
        let positions = layout(&scene);
        prop_assert_eq!(overlapping(&rects(&scene, &positions)), 0);
        prop_assert_eq!(route(&scene, &rects(&scene, &positions)).len(), scene.edges.len());
    }
}

#[test]
fn a_sqlite_rowid_key_that_references_a_table_is_not_optional() {
    // `id INTEGER PRIMARY KEY REFERENCES parent (id)`: the key declares no NOT NULL.
    let key = constraint(ConstraintKind::PrimaryKey, &["id"], None);
    let link = constraint(ConstraintKind::ForeignKey, &["id"], Some(("parent", "id")));
    let mut schema = SchemaModel::new("s", Level::Structure);
    schema.objects = vec![
        table(
            "parent",
            vec![column("id", "INTEGER", true)],
            vec![key.clone()],
        ),
        table(
            "child",
            vec![column("id", "INTEGER", true)],
            vec![key, link],
        ),
    ];
    let catalog = Catalog::new(&[schema], &[]);
    assert!(!catalog.links[0].optional);
    let columns = catalog.tables.values().flat_map(|t| &t.columns);
    assert!(columns.into_iter().all(|c| !c.nullable));
}
