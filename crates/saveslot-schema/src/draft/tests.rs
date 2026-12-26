use saveslot_core::EngineKind;
use saveslot_model::{
    ConstraintKind, Level, MySqlTableOptions, SchemaModel, TriggerBody, ViewBody,
};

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

fn object(schema: &SchemaModel, name: &str, kind: ObjectKind, body: Body) -> Object {
    let id = ObjectId::path([schema.name.as_str(), name]);
    let mut object = Object::named(id, name, kind, Level::Sources);
    object.body = body;
    object
}

fn view(definition: &str) -> Body {
    Body::View(ViewBody {
        definition: Some(definition.into()),
        ..ViewBody::default()
    })
}

fn trigger(table: &str) -> Body {
    Body::Trigger(TriggerBody {
        table: ("s".into(), table.into()),
        definition: Some("SELECT 1".into()),
        ..TriggerBody::default()
    })
}

/// Like `with_table`, with a second table `other`, which has a foreign key to `t` if `linked`.
fn with_other(engine: EngineKind, linked: bool) -> SchemaModel {
    let mut schema = with_table(engine);
    let mut other = schema.objects[0].clone();
    other.meta.id = ObjectId::path([schema.name.as_str(), "other"]);
    other.meta.name = "other".into();
    let Body::Table(t) = &mut other.body else {
        panic!("a table");
    };
    t.indexes.clear();
    t.constraints.clear();
    if linked {
        let mut key = new_constraint(ConstraintKind::ForeignKey);
        key.name = "other_t".into();
        key.columns = vec!["id".into()];
        key.foreign = Some(ForeignRef {
            schema: schema.name.clone(),
            table: "t".into(),
            columns: vec!["id".into()],
            on_update: "NO ACTION".into(),
            on_delete: "NO ACTION".into(),
            match_full: false,
        });
        t.constraints.push(key);
    }
    schema.objects.push(other);
    schema
}

fn widen_other(schema: &mut SchemaModel) {
    let Body::Table(t) = &mut schema.objects[1].body else {
        panic!("a table");
    };
    t.columns[1].type_name = "text".into();
}

/// These engines are read as a whole schema, so the form sees every table of it.
const WHOLE_SCHEMA: [EngineKind; 3] = [EngineKind::Sqlite, EngineKind::MySql, EngineKind::MariaDb];

#[test]
fn a_change_to_something_the_table_has_nothing_to_do_with_is_not_a_change_of_the_table() {
    for engine in WHOLE_SCHEMA {
        let base = with_other(engine, false);
        let form = TableDraft::modify(engine, "db", base.clone(), "t").expect("a table");
        let mut fresh = base.clone();
        widen_other(&mut fresh);
        let more = [
            object(
                &base,
                "v_other",
                ObjectKind::View,
                view("SELECT id FROM other"),
            ),
            object(&base, "tr_other", ObjectKind::Trigger, trigger("other")),
        ];
        fresh.objects.extend(more);
        let changes = form.changed_on_server(&fresh).expect("compared");
        assert_eq!(changes, Vec::<String>::new(), "{engine:?}");
        // The other table dropped altogether.
        let changes = form
            .changed_on_server(&with_table(engine))
            .expect("compared");
        assert_eq!(changes, Vec::<String>::new(), "{engine:?}");
    }
}

#[test]
fn a_change_to_what_depends_on_the_table_is_still_a_change() {
    for engine in WHOLE_SCHEMA {
        let mut base = with_other(engine, true);
        let views = [
            object(&base, "v1", ObjectKind::View, view("SELECT id FROM t")),
            object(&base, "v2", ObjectKind::View, view("SELECT id FROM v1")),
        ];
        base.objects.extend(views);
        let form = TableDraft::modify(engine, "db", base.clone(), "t").expect("a table");
        let changed = |edit: &dyn Fn(&mut SchemaModel)| {
            let mut fresh = base.clone();
            edit(&mut fresh);
            !form.changed_on_server(&fresh).expect("compared").is_empty()
        };
        assert!(!changed(&|_| {}), "{engine:?}: nothing changed");
        assert!(changed(&widen_other), "{engine:?}: its foreign key");
        let over = |s: &mut SchemaModel| s.objects[3].body = view("SELECT id + 1 AS id FROM v1");
        assert!(changed(&over), "{engine:?}: a view over a view of it");
        let fires = |s: &mut SchemaModel| {
            let new = object(s, "tr", ObjectKind::Trigger, trigger("t"));
            s.objects.push(new);
        };
        assert!(changed(&fires), "{engine:?}: a trigger on it");
        let unlinked = |s: &mut SchemaModel| *s = with_other(engine, false);
        assert!(changed(&unlinked), "{engine:?}: the foreign key is gone");
    }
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
        renamed_in(
            "qty > 0 AND note <> 'qty' AND qty(x)",
            "qty",
            "n",
            EngineKind::Postgres
        ),
        "\"n\" > 0 AND note <> 'qty' AND qty(x)"
    );
}

/// A MySQL or MariaDB table `db.t (id, qty)`: its schema is the database.
fn mysql_schema(engine: EngineKind) -> SchemaModel {
    let blank = SchemaModel::new("db", Level::Sources);
    let mut draft = TableDraft::create(engine, "db", blank);
    draft.name = "t".into();
    draft.add_column();
    draft.rename_column(1, "qty");
    draft.columns[1].column.type_name = "int".into();
    draft.set_mysql_options(MySqlTableOptions {
        engine: "InnoDB".into(),
        charset: "utf8mb4".into(),
        collation: "utf8mb4_bin".into(),
        row_format: String::new(),
        auto_increment: None,
    });
    let body = draft.edited().expect("valid");
    let mut schema = SchemaModel::new("db", Level::Sources);
    let mut table = Object::named(
        ObjectId::path(["db", "t"]),
        "t",
        ObjectKind::Table,
        Level::Sources,
    );
    table.body = Body::Table(body);
    schema.objects.push(table);
    schema
}

const MYSQL_FAMILY: [EngineKind; 2] = [EngineKind::MySql, EngineKind::MariaDb];

#[test]
fn rename_column_uses_rename_column_on_both_servers() {
    for engine in MYSQL_FAMILY {
        let mut draft = TableDraft::modify(engine, "db", mysql_schema(engine), "t").expect("table");
        draft.rename_column(1, "amount");
        assert_eq!(
            sql(&draft),
            ["ALTER TABLE `db`.`t` RENAME COLUMN `qty` TO `amount`"],
            "{engine:?}"
        );
    }
}

#[test]
fn a_server_without_rename_column_renames_with_change() {
    for engine in MYSQL_FAMILY {
        let mut draft = TableDraft::modify(engine, "db", mysql_schema(engine), "t").expect("table");
        draft.set_capabilities(engine.capabilities().without(Capabilities::RENAME_COLUMN));
        draft.rename_column(1, "amount");
        let statements = sql(&draft);
        assert_eq!(statements.len(), 1, "{statements:?}");
        assert!(
            statements[0].starts_with("ALTER TABLE `db`.`t` CHANGE COLUMN `qty` `amount` int"),
            "{statements:?}"
        );
    }
}

#[test]
fn the_form_says_when_the_server_cannot_change_an_indexed_column() {
    let engine = EngineKind::Cockroach;
    let mut draft = modify(engine);
    draft
        .constraints
        .retain(|c| c.kind != ConstraintKind::Check);
    draft.columns[1].column.type_name = "text".into();
    assert!(draft.statements().is_ok(), "a newer server");
    let older = engine
        .capabilities()
        .without(Capabilities::RETYPE_INDEXED_COLUMN);
    draft.set_capabilities(older);
    let error = draft.statements().expect_err("an older one").to_string();
    assert!(error.contains("qty"), "{error}");
}

#[test]
fn a_new_mysql_table_is_created_with_its_options() {
    for engine in MYSQL_FAMILY {
        let mut draft = TableDraft::create(engine, "db", SchemaModel::new("db", Level::Sources));
        draft.name = "orders".into();
        draft.set_mysql_options(MySqlTableOptions {
            engine: "InnoDB".into(),
            charset: "utf8mb4".into(),
            collation: "utf8mb4_unicode_ci".into(),
            row_format: "DYNAMIC".into(),
            auto_increment: Some(1000),
        });
        let statements = sql(&draft);
        assert_eq!(statements.len(), 1, "{statements:?}");
        for want in [
            "ENGINE=InnoDB",
            "DEFAULT CHARSET=utf8mb4",
            "COLLATE=utf8mb4_unicode_ci",
            "ROW_FORMAT=DYNAMIC",
            "AUTO_INCREMENT=1000",
        ] {
            assert!(
                statements[0].contains(want),
                "{engine:?}: {want} in {statements:?}"
            );
        }
    }
}

#[test]
fn a_changed_engine_is_alone_in_the_alter() {
    for engine in MYSQL_FAMILY {
        let mut draft = TableDraft::modify(engine, "db", mysql_schema(engine), "t").expect("table");
        let mut options = draft.mysql_options();
        options.engine = "MyISAM".into();
        draft.set_mysql_options(options);
        assert_eq!(
            sql(&draft),
            ["ALTER TABLE `db`.`t` ENGINE=MyISAM"],
            "{engine:?}"
        );
    }
}

#[test]
fn algorithm_and_lock_choices_reach_the_alter() {
    for engine in MYSQL_FAMILY {
        let mut draft = TableDraft::modify(engine, "db", mysql_schema(engine), "t").expect("table");
        draft.add_column();
        draft.columns[2].column.name = "note".into();
        draft.columns[2].column.type_name = "text".into();
        draft.algorithm = Some(OnlineAlgorithm::Instant);
        draft.lock = Some(OnlineLock::None);
        let statements = sql(&draft);
        assert_eq!(statements.len(), 1, "{statements:?}");
        assert!(
            statements[0].ends_with(", ALGORITHM=INSTANT, LOCK=NONE"),
            "{statements:?}"
        );
    }
}

#[test]
fn an_unchanged_mysql_table_needs_no_statements() {
    for engine in MYSQL_FAMILY {
        let draft = TableDraft::modify(engine, "db", mysql_schema(engine), "t").expect("table");
        assert_eq!(sql(&draft), Vec::<String>::new(), "{engine:?}");
    }
}

#[test]
fn a_rename_is_refused_while_a_view_reads_the_table_on_mysql() {
    for engine in MYSQL_FAMILY {
        let mut schema = mysql_schema(engine);
        let mut view = Object::named(
            ObjectId::path(["db", "busy"]),
            "busy",
            ObjectKind::View,
            Level::Sources,
        );
        view.body = Body::View(saveslot_model::ViewBody {
            definition: Some("select `t`.`id` AS `id` from `t`".into()),
            ..saveslot_model::ViewBody::default()
        });
        schema.objects.push(view);
        let mut draft = TableDraft::modify(engine, "db", schema, "t").expect("table");
        draft.rename_column(1, "amount");
        let refused = draft.statements().expect_err("a view uses the table");
        assert!(
            refused.to_string().contains("view"),
            "{engine:?}: {refused}"
        );
    }
}

fn with_check(engine: EngineKind) -> SchemaModel {
    let mut schema = mysql_schema(engine);
    for o in &mut schema.objects {
        if let Body::Table(t) = &mut o.body {
            let mut check = new_constraint(ConstraintKind::Check);
            check.name = "t_pos".into();
            check.check_expr = Some("(`qty` > 0)".into());
            t.constraints.push(check);
        }
    }
    schema
}

#[test]
fn a_check_on_a_renamed_column_is_dropped_before_and_added_after_on_mysql() {
    // The servers refuse to rename a column a check reads (error 3959 / 4025 in their words).
    for engine in MYSQL_FAMILY {
        let mut draft = TableDraft::modify(engine, "db", with_check(engine), "t").expect("table");
        draft.rename_column(1, "amount");
        let statements = sql(&draft);
        let drop = if engine == EngineKind::MariaDb {
            "DROP CONSTRAINT"
        } else {
            "DROP CHECK"
        };
        assert_eq!(
            statements,
            [
                format!("ALTER TABLE `db`.`t` {drop} `t_pos`"),
                "ALTER TABLE `db`.`t` RENAME COLUMN `qty` TO `amount`".to_owned(),
                "ALTER TABLE `db`.`t` ADD CONSTRAINT `t_pos` CHECK ((`amount` > 0))".to_owned(),
            ],
            "{engine:?}"
        );
    }
}

#[test]
fn a_check_that_is_removed_in_the_same_change_as_a_rename_is_not_added_again() {
    for engine in MYSQL_FAMILY {
        let mut draft = TableDraft::modify(engine, "db", with_check(engine), "t").expect("table");
        draft.rename_column(1, "amount");
        draft
            .constraints
            .retain(|c| c.kind != ConstraintKind::Check);
        let statements = sql(&draft);
        assert_eq!(statements.len(), 2, "{engine:?}: {statements:?}");
        assert!(statements[0].contains("`t_pos`") && statements[1].contains("RENAME COLUMN"));
    }
}

/// The form of the SQLite table `t` that `sql` creates.
fn sqlite_form(sql: &str) -> TableDraft {
    let file = crate::DdlFile {
        name: "t.sql".into(),
        text: sql.to_owned(),
    };
    let read = crate::read_ddl(EngineKind::Sqlite, "db", None, &[file]);
    assert_eq!(read.reports, []);
    let schema = read.model.schemas.into_iter().next().expect("a schema");
    TableDraft::modify(EngineKind::Sqlite, "db", schema, "t").expect("a table")
}

#[test]
fn a_sqlite_key_without_not_null_stays_so_until_it_is_asked_for() {
    for key in ["TEXT", "INTEGER", "INT"] {
        let form = sqlite_form(&format!("CREATE TABLE t (a {key} PRIMARY KEY, b TEXT);"));
        assert_eq!(sql(&form), Vec::<String>::new(), "{key}");
        // The rowid is never NULL.
        assert_eq!(form.key_takes_null(&form.columns[0]), key != "INTEGER");
        assert!(!form.key_takes_null(&form.columns[1]));
    }
    let mut form = sqlite_form("CREATE TABLE t (a TEXT PRIMARY KEY, b TEXT);");
    form.columns[1].column.default = Some("'x'".into());
    assert!(
        !sql(&form).concat().contains("NOT NULL"),
        "{:?}",
        sql(&form)
    );
    form.columns[0].column.nullable = false;
    let statements = form.statements().expect("valid");
    assert!(statements.iter().any(|s| s.sql.contains("NOT NULL")));
    assert!(statements.iter().any(|s| {
        let why = s.destructive.as_deref().unwrap_or_default();
        why.contains("fails if it holds NULLs")
    }));
}

#[test]
fn a_sqlite_key_that_stops_being_the_rowid_is_given_not_null() {
    let mut form = sqlite_form("CREATE TABLE t (a INTEGER PRIMARY KEY, b TEXT);");
    form.columns[0].column.type_name = "TEXT".into();
    let changed = form.edited().expect("valid");
    assert!(!changed.takes_null(&changed.columns[0]));
    // So is a column that joins the key, as before.
    let mut form = sqlite_form("CREATE TABLE t (a INTEGER PRIMARY KEY, b TEXT);");
    form.toggle_primary_key("b");
    let changed = form.edited().expect("valid");
    assert!(changed.columns.iter().all(|c| !changed.takes_null(c)));
}

#[test]
fn renaming_a_descending_integer_key_only_renames_it() {
    let text = "CREATE TABLE t (a INTEGER PRIMARY KEY DESC, b TEXT);";
    let mut form = sqlite_form(text);
    form.rename_column(0, "z");
    assert_eq!(
        sql(&form),
        ["ALTER TABLE \"main\".\"t\" RENAME COLUMN \"a\" TO \"z\""]
    );
    // With another change the rebuild still writes the key as it is.
    form.columns[1].column.default = Some("'x'".into());
    let statements = sql(&form).join(";\n");
    assert!(
        statements.contains("\"z\" INTEGER PRIMARY KEY DESC"),
        "{statements}"
    );
}

#[test]
fn renaming_a_key_column_keeps_the_index_behind_the_key() {
    let shape = |i: &mut Index| {
        i.keys[0].descending = true;
        i.include = vec!["id".into()];
        i.hash_buckets = Some(4);
    };
    for engine in [
        EngineKind::Postgres,
        EngineKind::Cockroach,
        EngineKind::MySql,
        EngineKind::MariaDb,
    ] {
        let mut schema = if engine.is_mysql_family() {
            mysql_schema(engine)
        } else {
            with_table(engine)
        };
        for o in &mut schema.objects {
            if let Body::Table(t) = &mut o.body {
                let mut unique = new_constraint(ConstraintKind::Unique);
                unique.name = "t_qty_key".into();
                unique.columns = vec!["qty".into()];
                t.constraints.push(unique);
                let mut index = new_index();
                index.name = "t_qty_key".into();
                index.unique = true;
                index.keys = vec![IndexKey {
                    expr: "qty".into(),
                    ..IndexKey::default()
                }];
                t.indexes.push(index);
                t.indexes.iter_mut().filter(|i| i.unique).for_each(shape);
            }
        }
        let mut form = TableDraft::modify(engine, "db", schema, "t").expect("a table");
        form.rename_column(0, "key");
        form.rename_column(1, "amount");
        let body = form.edited().expect("valid");
        for (name, column) in [("t_qty_key", "amount"), ("", "key")] {
            let index = body
                .indexes
                .iter()
                .find(|i| i.unique && (i.name == name || name.is_empty() && i.primary))
                .expect("the index of the key");
            assert_eq!(index.keys[0].expr, column, "{engine:?}");
            assert!(index.keys[0].descending, "{engine:?}");
            assert_eq!(index.include, ["key"], "{engine:?}");
            assert_eq!(index.hash_buckets, Some(4), "{engine:?}");
        }
        let statements = sql(&form);
        assert!(
            statements.iter().all(|s| s.contains(" RENAME COLUMN ")) && statements.len() == 2,
            "{engine:?}: {statements:?}"
        );
    }
}

#[test]
fn a_sqlite_table_built_again_keeps_a_trigger_that_writes_its_name_in_another_case() {
    let engine = EngineKind::Sqlite;
    let mut base = with_table(engine);
    let mut body = trigger("T");
    if let Body::Trigger(t) = &mut body {
        t.table.0 = base.name.clone();
        t.definition = Some("CREATE TRIGGER tr AFTER INSERT ON T BEGIN SELECT 1; END".into());
    }
    let new = object(&base, "tr", ObjectKind::Trigger, body);
    base.objects.push(new);
    let mut form = TableDraft::modify(engine, "db", base, "t").expect("a table");
    assert_eq!(sql(&form), Vec::<String>::new());
    form.columns[1].column.nullable = false;
    let script = sql(&form);
    assert!(
        script.iter().any(|s| s.starts_with("CREATE TRIGGER tr")),
        "{script:#?}"
    );
}
