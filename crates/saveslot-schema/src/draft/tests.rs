use saveslot_core::EngineKind;
use saveslot_model::{ConstraintKind, Level, SchemaModel};

use super::*;

fn sql(draft: &TableDraft) -> Vec<String> {
    draft
        .statements()
        .expect("writable")
        .into_iter()
        .map(|s| s.sql)
        .collect()
}

fn empty(engine: EngineKind) -> SchemaModel {
    SchemaModel::new(dialect_for(engine).default_schema(), Level::Sources)
}

/// The schema after a table `t (id, qty)` with a check and an index on `qty` was created.
fn with_table(engine: EngineKind) -> SchemaModel {
    let mut draft = TableDraft::create(engine, "db", empty(engine));
    draft.name = "t".into();
    draft.add_column();
    draft.rename_column(1, "qty");
    draft.columns[1].column.type_name = "integer".into();
    let mut check = new_constraint(ConstraintKind::Check);
    check.check_expr = Some("qty > 0".into());
    draft.constraints.push(check);
    let mut index = new_index();
    index.keys = vec![IndexKey {
        expr: "qty".into(),
        ..IndexKey::default()
    }];
    draft.indexes.push(index);
    let body = draft.edited().expect("valid");
    let mut schema = empty(engine);
    let mut table = Object::named(
        ObjectId::path([schema.name.as_str(), "t"]),
        "t",
        ObjectKind::Table,
        Level::Sources,
    );
    table.body = Body::Table(body);
    schema.objects.push(table);
    schema
}

fn modify(engine: EngineKind) -> TableDraft {
    TableDraft::modify(engine, "db", with_table(engine), "t").expect("a table")
}

#[test]
fn an_unchanged_table_needs_no_statements_on_any_engine() {
    for engine in [
        EngineKind::Postgres,
        EngineKind::Cockroach,
        EngineKind::Sqlite,
    ] {
        assert_eq!(sql(&modify(engine)), Vec::<String>::new(), "{engine:?}");
    }
}

#[test]
fn a_new_table_is_created_with_its_keys_and_indexes() {
    let mut draft = TableDraft::create(EngineKind::Postgres, "db", empty(EngineKind::Postgres));
    assert!(matches!(draft.statements(), Err(DraftError::Invalid(_))));
    draft.name = "orders".into();
    let statements = sql(&draft);
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert!(
        statements[0].starts_with("CREATE TABLE \"public\".\"orders\""),
        "{statements:?}"
    );
    assert!(statements[0].contains("\"orders_pkey\" PRIMARY KEY (\"id\")"));
}

#[test]
fn a_rename_is_a_rename_and_never_a_drop_and_add() {
    for engine in [
        EngineKind::Postgres,
        EngineKind::Cockroach,
        EngineKind::Sqlite,
    ] {
        let mut draft = modify(engine);
        draft.name = "u".into();
        draft.rename_column(1, "amount");
        let statements = sql(&draft);
        assert_eq!(statements.len(), 2, "{engine:?}: {statements:?}");
        assert!(statements[0].contains("RENAME TO \"u\""));
        assert!(statements[1].contains("RENAME COLUMN \"qty\" TO \"amount\""));
    }
}

#[test]
fn keys_checks_and_indexes_go_with_their_column() {
    let mut draft = modify(EngineKind::Postgres);
    draft.remove_column(1);
    assert!(draft.indexes.is_empty());
    let statements = sql(&draft);
    assert!(
        statements.iter().any(|s| s.contains("DROP INDEX")),
        "{statements:?}"
    );
    assert!(
        statements.iter().any(|s| s.contains("DROP COLUMN \"qty\"")),
        "{statements:?}"
    );
}

#[test]
fn a_unique_key_added_in_the_form_is_created_on_every_server() {
    for engine in [EngineKind::Postgres, EngineKind::Cockroach] {
        let mut draft = modify(engine);
        let mut unique = new_constraint(ConstraintKind::Unique);
        unique.columns = vec!["qty".into()];
        draft.constraints.push(unique);
        let statements = sql(&draft);
        assert_eq!(statements.len(), 1, "{engine:?}: {statements:?}");
        assert!(statements[0].contains("t_qty_key"), "{statements:?}");
    }
}

#[test]
fn moving_a_column_rebuilds_only_where_the_engine_can() {
    let mut pg = modify(EngineKind::Postgres);
    pg.move_column(1, true);
    assert!(sql(&pg).is_empty());
    let mut lite = modify(EngineKind::Sqlite);
    lite.move_column(1, true);
    assert!(sql(&lite).iter().any(|s| s.contains("Rebuild")));
}

#[test]
fn what_changed_on_the_server_is_kept_when_the_edits_move_over() {
    let engine = EngineKind::Postgres;
    let mut mine = modify(engine);
    mine.columns[1].column.nullable = false;
    let mut fresh = with_table(engine);
    let Some(Body::Table(t)) = fresh.objects.first_mut().map(|o| &mut o.body) else {
        panic!("the table");
    };
    let mut theirs = t.columns[1].clone();
    theirs.name = "theirs".into();
    theirs.ordinal = 3;
    t.columns.push(theirs);
    t.columns[1].default = Some("7".into());
    assert!(!mine.changed_on_server(&fresh).expect("compared").is_empty());
    assert!(mine.changed_on_server(&mine.base).expect("same").is_empty());
    let rebased = mine.rebase(fresh).expect("moves over");
    let statements = sql(&rebased);
    // Only my change: their column is not dropped and their default not undone.
    assert_eq!(statements.len(), 1, "{statements:?}");
    assert!(statements[0].contains("SET NOT NULL"), "{statements:?}");
}

#[test]
fn names_that_are_still_taken_are_refused() {
    let mut draft = modify(EngineKind::Postgres);
    draft.rename_column(1, "id");
    assert!(matches!(draft.statements(), Err(DraftError::Invalid(_))));
}

#[test]
fn renaming_inside_an_expression_leaves_strings_and_functions_alone() {
    assert_eq!(
        renamed_in("qty > 0 AND note <> 'qty' AND qty(x)", "qty", "n"),
        "\"n\" > 0 AND note <> 'qty' AND qty(x)"
    );
}
