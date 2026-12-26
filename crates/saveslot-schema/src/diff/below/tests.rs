use saveslot_core::EngineKind;
use saveslot_model::{DatabaseModel, TableLink};

use crate::{DdlFile, DdlOptions, DiffOptions, Migration, Side, describe_change, diff, read_ddl};

const LIST: &str = "PARTITION BY LIST (a)";

/// `public` of `sql`, as a comparison holds it, with `links` between `schema.table` names.
fn public(sql: &str, links: Option<&[(&str, &str)]>) -> DatabaseModel {
    let file = DdlFile {
        name: "t.sql".into(),
        text: sql.to_owned(),
    };
    let read = read_ddl(EngineKind::Postgres, "db", None, &[file]);
    assert_eq!(read.reports, [], "{sql}");
    let mut model = read.model;
    model.schemas.retain(|s| s.name == "public");
    let name = |text: &str| {
        let (schema, table) = text.split_once('.').expect("a schema and a table");
        (schema.to_owned(), table.to_owned())
    };
    let link = |(parent, child): &(&str, &str)| TableLink {
        parent: name(parent),
        child: name(child),
    };
    for schema in &mut model.schemas {
        schema.below = links.map(|links| links.iter().map(link).collect());
    }
    model
}

fn side(model: &DatabaseModel) -> Side<'_> {
    Side {
        model,
        engine: EngineKind::Postgres,
    }
}

/// The warning of the change called `words`.
fn warning(left: &DatabaseModel, right: &DatabaseModel, words: &str) -> String {
    let changes = diff(side(left), side(right), &DiffOptions::default()).expect("comparable");
    let found = changes.iter().find(|c| describe_change(c) == words);
    let all: Vec<String> = changes.iter().map(describe_change).collect();
    let found = found.unwrap_or_else(|| panic!("{words} in {all:#?}"));
    found.destructive.clone().unwrap_or_default()
}

/// The statements of all changes.
fn script(left: &DatabaseModel, right: &DatabaseModel) -> Vec<String> {
    let changes = diff(side(left), side(right), &DiffOptions::default()).expect("comparable");
    let mut all = Migration::new(changes);
    (0..all.changes().len()).for_each(|i| all.set(i, true));
    let made = all.script(side(left), side(right), &DdlOptions::default());
    let made = made.expect("a script");
    made.into_iter().map(|s| s.sql).collect()
}

const DROP_P: &str = "Drop partitioned table p";
const DROP_B: &str = "Change partitioned table p: drop column b";

#[test]
fn a_dropped_table_names_every_partition_in_another_schema() {
    let sql = format!("CREATE TABLE p (a int, b int) {LIST}; CREATE TABLE t (a int);");
    let right = public("CREATE TABLE t (a int);", Some(&[]));
    let says = |links| warning(&public(&sql, links), &right, DROP_P);
    let all = "the table and all its rows are deleted";
    assert_eq!(says(Some(&[])), all);
    assert_eq!(
        says(Some(&[("public.p", "archive.x")])),
        format!("{all}, with its partition archive.x")
    );
    // At any depth, and only what is below this one.
    let deep = [
        ("public.p", "archive.x"),
        ("archive.x", "old.z"),
        ("public.p", "archive.y"),
        ("public.q", "archive.other"),
    ];
    assert_eq!(
        says(Some(&deep)),
        format!("{all}, with its partitions archive.x, archive.y and old.z")
    );
    assert_eq!(
        says(None),
        format!("{all}; partitions in other schemas were not checked")
    );
}

#[test]
fn a_partition_with_a_change_of_its_own_names_what_is_below_it() {
    let sql = format!(
        "CREATE TABLE p (a int) {LIST}; CREATE TABLE t (a int);
         CREATE TABLE m PARTITION OF p FOR VALUES IN (1) {LIST};"
    );
    let links = [("public.p", "public.m"), ("public.m", "archive.x")];
    let left = public(&sql, Some(&links));
    let right = public("CREATE TABLE t (a int);", Some(&[]));
    let all = "the table and all its rows are deleted";
    assert_eq!(warning(&left, &right, DROP_P), all);
    assert_eq!(
        warning(&left, &right, "Drop partitioned table m"),
        format!("{all}, with its partition archive.x")
    );
}

#[test]
fn a_dropped_column_names_the_partitions_that_lose_it_too() {
    let with = |b: &str, rest: &str| format!("CREATE TABLE p (a int{b}) {LIST};{rest}");
    let m = format!("CREATE TABLE m PARTITION OF p FOR VALUES IN (1) {LIST};");
    let links = [("public.p", "public.m"), ("public.m", "archive.x")];
    let left = public(&with(", b int", &m), Some(&links));
    let gone = "column b and its data are deleted";
    let stays = public(&with("", &m), Some(&links));
    assert_eq!(
        warning(&left, &stays, DROP_B),
        format!("{gone}, also in archive.x")
    );
    // Taken out first, with what is below it.
    let leaves = format!("CREATE TABLE m (a int, b int) {LIST};");
    let leaves = public(&with("", &leaves), Some(&[]));
    assert_eq!(warning(&left, &leaves, DROP_B), gone);
    let unknown = public(&with(", b int", ""), None);
    assert_eq!(
        warning(&unknown, &public(&with("", ""), None), DROP_B),
        format!("{gone}; partitions in other schemas were not checked")
    );
}

#[test]
fn a_dropped_column_stays_in_the_tables_that_inherit_it() {
    let drop = "Change table t: drop column b";
    let gone = "column b and its data are deleted";
    let right = public("CREATE TABLE t (a int);", Some(&[]));
    let left = |links| public("CREATE TABLE t (a int, b int);", links);

    let none = left(Some(&[]));
    assert_eq!(warning(&none, &right, drop), gone);
    assert_eq!(
        script(&none, &right),
        [r#"ALTER TABLE "public"."t" DROP COLUMN "b""#]
    );

    let only = [r#"ALTER TABLE ONLY "public"."t" DROP COLUMN "b""#];
    let one = left(Some(&[("public.t", "archive.c")]));
    assert_eq!(
        warning(&one, &right, drop),
        format!("{gone}; archive.c keeps its own")
    );
    assert_eq!(script(&one, &right), only);
    let two = left(Some(&[("public.t", "archive.c"), ("archive.c", "old.d")]));
    assert_eq!(
        warning(&two, &right, drop),
        format!("{gone}; archive.c and old.d keep their own")
    );
    // Nobody looked, as in a snapshot of version 6.
    let unknown = left(None);
    assert_eq!(warning(&unknown, &right, drop), gone);
    assert_eq!(script(&unknown, &right), only);
}

#[test]
fn an_inherited_column_is_dropped_after_the_one_it_comes_from() {
    let sql = |b: &str| format!("CREATE TABLE a_child (a int{b}); CREATE TABLE t (a int{b});");
    let links = [("public.t", "public.a_child")];
    let left = public(&sql(", b int"), Some(&links));
    let right = public(&sql(""), Some(&links));
    assert_eq!(
        script(&left, &right),
        [
            r#"ALTER TABLE ONLY "public"."t" DROP COLUMN "b""#,
            r#"ALTER TABLE "public"."a_child" DROP COLUMN "b""#,
        ]
    );
    // The server refuses the child's by itself, so it brings the parent's; not the reverse.
    let changes = diff(side(&left), side(&right), &DiffOptions::default()).expect("comparable");
    for (tick, count) in [("a_child", 2), ("t", 1)] {
        let mut ticks = Migration::new(changes.clone());
        let words = format!("Change table {tick}: drop column b");
        let at = changes.iter().position(|c| describe_change(c) == words);
        ticks.set(at.expect("a change"), true);
        assert_eq!(ticks.count(), count, "{tick}");
    }
}

#[test]
fn values_that_change_with_the_parents_are_named_where_they_are() {
    let change = "Change table t: column b (type)";
    let left = |links| public("CREATE TABLE t (a int, b text);", links);
    let right = public("CREATE TABLE t (a int, b int);", Some(&[]));
    let risk = "changing b from text to int can fail or lose data";
    let links = [("public.t", "public.c"), ("public.t", "archive.c")];
    assert_eq!(
        warning(&left(Some(&links)), &right, change),
        format!("{risk}, also in archive.c and public.c")
    );
    assert_eq!(warning(&left(Some(&[])), &right, change), risk);
    assert_eq!(
        warning(&left(None), &right, change),
        format!("{risk}; tables that inherit from it were not checked")
    );
}
