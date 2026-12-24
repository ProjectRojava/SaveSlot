//! What the diff and the generator do with a MySQL or MariaDB table that changes: types that are
//! spelled differently are not a change, and what is one is one `ALTER TABLE`.

use saveslot_core::{EngineKind, IndexKey};
use saveslot_model::{
    Body, ConstraintKind, DatabaseModel, ForeignRef, GeneratedColumn, Index, MySqlTableOptions,
    ObjectKind, TableBody,
};

use super::super::DdlOptions;
use super::{column, key, model, object, run};

const BOTH: [EngineKind; 2] = [EngineKind::MySql, EngineKind::MariaDb];

fn index(name: &str, keys: &[&str]) -> Index {
    Index {
        name: name.into(),
        keys: keys
            .iter()
            .map(|k| IndexKey {
                expr: (*k).to_owned(),
                ..IndexKey::default()
            })
            .collect(),
        include: Vec::new(),
        unique: false,
        primary: false,
        method: "BTREE".into(),
        predicate: None,
        nulls_not_distinct: false,
        hash_buckets: None,
        definition: String::new(),
    }
}

fn options(engine: &str, collation: &str) -> Option<MySqlTableOptions> {
    Some(MySqlTableOptions {
        engine: engine.into(),
        row_format: "Dynamic".into(),
        charset: "utf8mb4".into(),
        collation: collation.into(),
        auto_increment: None,
    })
}

fn with_table(table: TableBody) -> DatabaseModel {
    model(vec![object("t", ObjectKind::Table, Body::Table(table))])
}

fn table_of(m: &mut DatabaseModel) -> &mut TableBody {
    let Body::Table(t) = &mut m.schemas[0].objects[0].body else {
        panic!("the model holds a table");
    };
    t
}

fn base() -> TableBody {
    let mut id = column("id", "int");
    id.nullable = false;
    TableBody {
        columns: vec![id, column("qty", "int"), column("name", "varchar(40)")],
        constraints: vec![key("PRIMARY", ConstraintKind::PrimaryKey, &["id"])],
        indexes: vec![{
            let mut i = index("PRIMARY", &["`id`"]);
            i.primary = true;
            i.unique = true;
            i
        }],
        mysql: options("InnoDB", "utf8mb4_bin"),
        ..TableBody::default()
    }
}

fn sql(engine: EngineKind, from: &DatabaseModel, to: &DatabaseModel) -> Vec<String> {
    run(engine, from, to, DdlOptions::default())
        .expect("a script")
        .into_iter()
        .map(|s| s.sql)
        .collect()
}

#[test]
fn int11_and_int_are_the_same_type() {
    for engine in BOTH {
        let old = with_table(base());
        let mut new = old.clone();
        table_of(&mut new).columns[1].type_name = "int(11)".into();
        assert!(sql(engine, &old, &new).is_empty(), "{engine:?}");
        table_of(&mut new).columns[1].type_name = "INTEGER".into();
        assert!(sql(engine, &old, &new).is_empty(), "{engine:?}");
        table_of(&mut new).columns[1].type_name = "bigint(20)".into();
        assert_eq!(sql(engine, &old, &new).len(), 1, "{engine:?}");
    }
}

#[test]
fn tinyint1_is_kept() {
    for engine in BOTH {
        let mut old = with_table(base());
        table_of(&mut old).columns[1].type_name = "tinyint(1)".into();
        let mut new = old.clone();
        table_of(&mut new).columns[1].type_name = "bool".into();
        assert!(sql(engine, &old, &new).is_empty(), "bool is tinyint(1)");
        table_of(&mut new).columns[1].type_name = "tinyint".into();
        let script = sql(engine, &old, &new);
        assert_eq!(script.len(), 1, "{script:?}");
        assert!(
            script[0].contains("MODIFY COLUMN `qty` tinyint"),
            "{script:?}"
        );
    }
}

#[test]
fn an_unsigned_flag_and_an_unsigned_type_are_the_same() {
    let mut old = with_table(base());
    table_of(&mut old).columns[1].type_name = "int unsigned".into();
    table_of(&mut old).columns[1].unsigned = true;
    let mut new = old.clone();
    table_of(&mut new).columns[1].type_name = "int".into();
    assert!(sql(EngineKind::MySql, &old, &new).is_empty());
    table_of(&mut new).columns[1].unsigned = false;
    assert_eq!(sql(EngineKind::MySql, &old, &new).len(), 1);
}

#[test]
fn an_inherited_charset_is_no_difference() {
    for engine in BOTH {
        let old = with_table(base());
        // A table made in a form says nothing about its charset: it takes the database's.
        let mut new = old.clone();
        table_of(&mut new).mysql = None;
        assert!(sql(engine, &old, &new).is_empty(), "{engine:?}");
        assert!(sql(engine, &new, &old).is_empty(), "{engine:?}");
        // A column that follows the table's collation is the same as one that names it.
        let mut named = old.clone();
        table_of(&mut named).columns[2].collation = Some("utf8mb4_bin".into());
        assert!(sql(engine, &old, &named).is_empty(), "{engine:?}");
        // A different collation is a change.
        table_of(&mut named).columns[2].collation = Some("utf8mb4_unicode_ci".into());
        assert_eq!(sql(engine, &old, &named).len(), 1, "{engine:?}");
    }
}

#[test]
fn the_auto_increment_counter_is_not_compared() {
    let mut old = with_table(base());
    table_of(&mut old)
        .mysql
        .as_mut()
        .expect("options")
        .auto_increment = Some(5);
    let mut new = old.clone();
    table_of(&mut new)
        .mysql
        .as_mut()
        .expect("options")
        .auto_increment = Some(900);
    assert!(sql(EngineKind::MySql, &old, &new).is_empty());
}

#[test]
fn a_changed_engine_alters_only_what_changed() {
    let mut old = with_table(base());
    table_of(&mut old)
        .mysql
        .as_mut()
        .expect("options")
        .auto_increment = Some(50);
    let mut new = old.clone();
    table_of(&mut new).mysql.as_mut().expect("options").engine = "MyISAM".into();
    let script = sql(EngineKind::MySql, &old, &new);
    assert_eq!(script, ["ALTER TABLE `s`.`t` ENGINE=MyISAM"]);
}

#[test]
fn current_timestamp_has_one_spelling() {
    for (a, b) in [
        ("CURRENT_TIMESTAMP", "current_timestamp()"),
        ("current_timestamp(0)", "now()"),
        ("CURRENT_TIMESTAMP(3)", "now(3)"),
    ] {
        let mut old = with_table(base());
        table_of(&mut old).columns[1].type_name = "timestamp".into();
        table_of(&mut old).columns[1].default = Some(a.into());
        let mut new = old.clone();
        table_of(&mut new).columns[1].default = Some(b.into());
        assert!(sql(EngineKind::MySql, &old, &new).is_empty(), "{a} / {b}");
    }
    let mut old = with_table(base());
    table_of(&mut old).columns[1].default = Some("CURRENT_TIMESTAMP(3)".into());
    let mut new = old.clone();
    table_of(&mut new).columns[1].default = Some("CURRENT_TIMESTAMP(6)".into());
    assert_eq!(sql(EngineKind::MySql, &old, &new).len(), 1);
}

#[test]
fn a_default_of_the_word_null_is_no_default() {
    let old = with_table(base());
    let mut new = old.clone();
    table_of(&mut new).columns[1].default = Some("NULL".into());
    assert!(sql(EngineKind::MariaDb, &old, &new).is_empty());
}

#[test]
fn auto_increment_on_update_and_invisible_are_changes() {
    let old = with_table(base());
    for change in 0..3 {
        let mut new = old.clone();
        let c = &mut table_of(&mut new).columns[1];
        match change {
            0 => c.auto_increment = true,
            1 => c.on_update = Some("CURRENT_TIMESTAMP".into()),
            _ => c.invisible = true,
        }
        let script = sql(EngineKind::MySql, &old, &new);
        assert_eq!(script.len(), 1, "{change}: {script:?}");
        assert!(script[0].contains("MODIFY COLUMN `qty` int"), "{script:?}");
    }
}

#[test]
fn a_new_default_alone_is_set_default() {
    let old = with_table(base());
    let mut new = old.clone();
    table_of(&mut new).columns[1].default = Some("7".into());
    assert_eq!(
        sql(EngineKind::MySql, &old, &new),
        ["ALTER TABLE `s`.`t` ALTER COLUMN `qty` SET DEFAULT 7"]
    );
    assert_eq!(
        sql(EngineKind::MySql, &new, &old),
        ["ALTER TABLE `s`.`t` ALTER COLUMN `qty` DROP DEFAULT"]
    );
}

#[test]
fn several_column_changes_are_one_alter_statement() {
    let old = with_table(base());
    let mut new = old.clone();
    {
        let t = table_of(&mut new);
        t.columns[1].type_name = "bigint".into();
        t.columns.remove(2);
        t.columns.push(column("note", "text"));
        t.indexes.push(index("t_qty", &["`qty`"]));
    }
    let script = sql(EngineKind::MySql, &old, &new);
    assert_eq!(script.len(), 1, "{script:?}");
    assert_eq!(
        script[0],
        "ALTER TABLE `s`.`t` DROP COLUMN `name`, MODIFY COLUMN `qty` bigint, ADD COLUMN `note` text, ADD KEY `t_qty` (`qty`)"
    );
}

#[test]
fn a_column_added_in_the_middle_is_placed_there() {
    let old = with_table(base());
    let mut new = old.clone();
    table_of(&mut new).columns.insert(1, column("mid", "int"));
    table_of(&mut new).columns.insert(0, column("first", "int"));
    let script = sql(EngineKind::MySql, &old, &new);
    assert_eq!(script.len(), 1, "{script:?}");
    assert!(
        script[0].contains("ADD COLUMN `first` int FIRST"),
        "{script:?}"
    );
    assert!(
        script[0].contains("ADD COLUMN `mid` int AFTER `id`"),
        "{script:?}"
    );
}

#[test]
fn a_replaced_index_is_dropped_before_it_is_added_under_its_name() {
    let mut old = with_table(base());
    table_of(&mut old).indexes.push(index("t_qty", &["`qty`"]));
    let mut new = old.clone();
    table_of(&mut new).indexes[1] = index("t_qty", &["`qty`", "`name`"]);
    let script = sql(EngineKind::MySql, &old, &new);
    assert_eq!(
        script,
        ["ALTER TABLE `s`.`t` DROP INDEX `t_qty`, ADD KEY `t_qty` (`qty`, `name`)"]
    );
}

#[test]
fn a_replaced_primary_key_is_one_statement() {
    let old = with_table(base());
    let mut new = old.clone();
    {
        let t = table_of(&mut new);
        t.constraints = vec![key("PRIMARY", ConstraintKind::PrimaryKey, &["id", "qty"])];
        t.indexes[0].keys.push(IndexKey {
            expr: "`qty`".into(),
            ..IndexKey::default()
        });
    }
    let script = sql(EngineKind::MySql, &old, &new);
    assert_eq!(
        script,
        ["ALTER TABLE `s`.`t` DROP PRIMARY KEY, ADD PRIMARY KEY (`id`, `qty`)"]
    );
}

#[test]
fn an_index_the_server_made_for_a_foreign_key_is_no_difference() {
    let mut child = base();
    let mut fk = key("t_parent", ConstraintKind::ForeignKey, &["qty"]);
    fk.foreign = Some(ForeignRef {
        schema: "s".into(),
        table: "t".into(),
        columns: vec!["id".into()],
        on_update: "RESTRICT".into(),
        on_delete: "RESTRICT".into(),
        match_full: false,
    });
    child.constraints.push(fk);
    let without = with_table(child.clone());
    child.indexes.push(index("t_parent", &["`qty`"]));
    let with = with_table(child);
    assert!(sql(EngineKind::MySql, &without, &with).is_empty());
    assert!(sql(EngineKind::MySql, &with, &without).is_empty());
}

#[test]
fn a_foreign_key_that_says_no_action_is_the_default_restrict() {
    let mut a = base();
    let mut fk = key("t_parent", ConstraintKind::ForeignKey, &["qty"]);
    fk.foreign = Some(ForeignRef {
        schema: "s".into(),
        table: "t".into(),
        columns: vec!["id".into()],
        on_update: "NO ACTION".into(),
        on_delete: "NO ACTION".into(),
        match_full: false,
    });
    a.constraints.push(fk.clone());
    let mut b = base();
    if let Some(f) = &mut fk.foreign {
        f.on_update = "RESTRICT".into();
        f.on_delete = "RESTRICT".into();
    }
    b.constraints.push(fk);
    assert!(sql(EngineKind::MySql, &with_table(a), &with_table(b)).is_empty());
}

#[test]
fn a_stored_to_virtual_change_recreates_the_column_and_the_keys_on_it() {
    let mut old = with_table(base());
    {
        let t = table_of(&mut old);
        t.columns[1].generated = Some(GeneratedColumn {
            expr: "`id` * 2".into(),
            stored: true,
        });
        t.indexes.push(index("t_qty", &["`qty`", "`name`"]));
    }
    let mut new = old.clone();
    table_of(&mut new).columns[1].generated = Some(GeneratedColumn {
        expr: "`id` * 2".into(),
        stored: false,
    });
    let script = run(EngineKind::MySql, &old, &new, DdlOptions::default()).expect("a script");
    assert_eq!(script.len(), 1, "{script:?}");
    assert_eq!(
        script[0].sql,
        "ALTER TABLE `s`.`t` DROP INDEX `t_qty`, DROP COLUMN `qty`, ADD COLUMN `qty` int GENERATED ALWAYS AS (`id` * 2) VIRTUAL AFTER `id`, ADD KEY `t_qty` (`qty`, `name`)"
    );
    assert!(script[0].destructive.is_some(), "the values are replaced");
}

#[test]
fn a_stored_expression_change_is_modified_in_place_on_mysql() {
    let mut old = with_table(base());
    table_of(&mut old).columns[1].generated = Some(GeneratedColumn {
        expr: "`id` * 2".into(),
        stored: true,
    });
    let mut new = old.clone();
    table_of(&mut new).columns[1].generated = Some(GeneratedColumn {
        expr: "`id` * 3".into(),
        stored: true,
    });
    let script = sql(EngineKind::MySql, &old, &new);
    assert_eq!(
        script,
        ["ALTER TABLE `s`.`t` MODIFY COLUMN `qty` int GENERATED ALWAYS AS (`id` * 3) STORED"]
    );
    // MariaDB does not take a new expression for a stored column in place.
    let script = sql(EngineKind::MariaDb, &old, &new);
    assert!(
        script[0].contains("DROP COLUMN `qty`, ADD COLUMN `qty`"),
        "{script:?}"
    );
}

#[test]
fn a_check_that_reads_a_recreated_column_is_recreated_with_it() {
    let mut old = with_table(base());
    {
        let t = table_of(&mut old);
        t.columns[1].generated = Some(GeneratedColumn {
            expr: "`id` * 2".into(),
            stored: true,
        });
        let mut check = key("t_qty_ok", ConstraintKind::Check, &[]);
        check.check_expr = Some("`qty` > 0".into());
        t.constraints.push(check);
    }
    let mut new = old.clone();
    table_of(&mut new).columns[1].generated = Some(GeneratedColumn {
        expr: "`id` * 2".into(),
        stored: false,
    });
    let script = sql(EngineKind::MySql, &old, &new);
    assert_eq!(script.len(), 1, "{script:?}");
    assert!(
        script[0].contains("DROP CHECK `t_qty_ok`, DROP COLUMN `qty`, ADD COLUMN `qty`"),
        "{script:?}"
    );
    assert!(
        script[0].ends_with("ADD CONSTRAINT `t_qty_ok` CHECK (`qty` > 0)"),
        "{script:?}"
    );
}

#[test]
fn backticks_around_plain_names_are_no_difference() {
    let mut old = with_table(base());
    {
        let t = table_of(&mut old);
        let mut check = key("t_qty_ok", ConstraintKind::Check, &[]);
        check.check_expr = Some("`qty` >= 0".into());
        t.constraints.push(check);
        t.indexes.push(index("t_qty", &["`qty`"]));
        t.columns[2].generated = Some(GeneratedColumn {
            expr: "concat(`id`, '`x`')".into(),
            stored: false,
        });
    }
    let mut new = old.clone();
    {
        let t = table_of(&mut new);
        t.constraints[1].check_expr = Some("qty >= 0".into());
        t.indexes[1] = index("t_qty", &["qty"]);
        t.columns[2].generated = Some(GeneratedColumn {
            expr: "concat(id, '`x`')".into(),
            stored: false,
        });
    }
    assert!(sql(EngineKind::MySql, &old, &new).is_empty());
    // What is inside a string is not an identifier.
    table_of(&mut new).columns[2].generated = Some(GeneratedColumn {
        expr: "concat(id, 'x')".into(),
        stored: false,
    });
    assert!(!sql(EngineKind::MySql, &old, &new).is_empty());
}

#[test]
fn an_index_method_is_compared_without_regard_to_case() {
    let mut old = with_table(base());
    table_of(&mut old).indexes.push(index("t_qty", &["`qty`"]));
    let mut new = old.clone();
    table_of(&mut new).indexes[1].method = "btree".into();
    assert!(sql(EngineKind::MySql, &old, &new).is_empty());
    table_of(&mut new).indexes[1].method = "HASH".into();
    assert_eq!(sql(EngineKind::MySql, &old, &new).len(), 1);
}

#[test]
fn algorithm_and_lock_are_appended_to_an_alter() {
    use super::super::{OnlineAlgorithm, OnlineLock};
    let old = with_table(base());
    let mut new = old.clone();
    table_of(&mut new).columns.push(column("note", "text"));
    for engine in BOTH {
        let options = DdlOptions {
            algorithm: Some(OnlineAlgorithm::Inplace),
            lock: Some(OnlineLock::None),
            ..DdlOptions::default()
        };
        let got: Vec<String> = run(engine, &old, &new, options)
            .expect("a script")
            .into_iter()
            .map(|s| s.sql)
            .collect();
        assert_eq!(
            got,
            ["ALTER TABLE `s`.`t` ADD COLUMN `note` text, ALGORITHM=INPLACE, LOCK=NONE"],
            "{engine:?}"
        );
        // Each alone, and neither.
        let only = |a, l| DdlOptions {
            algorithm: a,
            lock: l,
            ..DdlOptions::default()
        };
        let sql_of = |o| run(engine, &old, &new, o).expect("a script")[0].sql.clone();
        assert!(
            sql_of(only(Some(OnlineAlgorithm::Instant), None))
                .ends_with("note` text, ALGORITHM=INSTANT")
        );
        assert!(sql_of(only(None, Some(OnlineLock::Shared))).ends_with("note` text, LOCK=SHARED"));
        assert!(
            sql_of(only(
                Some(OnlineAlgorithm::Default),
                Some(OnlineLock::Default)
            ))
            .ends_with("note` text, ALGORITHM=DEFAULT, LOCK=DEFAULT")
        );
        assert!(sql_of(DdlOptions::default()).ends_with("ADD COLUMN `note` text"));
    }
}

#[test]
fn algorithm_and_lock_are_not_written_into_a_create_table_or_a_foreign_key_statement() {
    use super::super::{OnlineAlgorithm, OnlineLock};
    let options = DdlOptions {
        algorithm: Some(OnlineAlgorithm::Inplace),
        lock: Some(OnlineLock::None),
        ..DdlOptions::default()
    };
    let created: Vec<String> = run(
        EngineKind::MySql,
        &model(vec![]),
        &with_table(base()),
        options,
    )
    .expect("a script")
    .into_iter()
    .map(|s| s.sql)
    .collect();
    assert!(
        created.iter().all(|s| !s.contains("ALGORITHM")),
        "{created:?}"
    );
}

#[test]
fn a_unique_index_and_a_unique_key_are_the_same_on_mysql() {
    // The server lists a `UNIQUE KEY` as an index and as a constraint; a `CREATE UNIQUE INDEX`
    // in a script is only an index. They are one thing (found by the round-trip property test).
    let mut read = with_table(base());
    {
        let t = table_of(&mut read);
        let mut unique = index("t_qty", &["`qty`"]);
        unique.unique = true;
        unique.keys[0].descending = true;
        t.indexes.push(unique);
        t.constraints
            .push(key("t_qty", ConstraintKind::Unique, &["qty"]));
    }
    let mut written = with_table(base());
    {
        let mut unique = index("t_qty", &["qty"]);
        unique.unique = true;
        unique.keys[0].descending = true;
        table_of(&mut written).indexes.push(unique);
    }
    for engine in BOTH {
        assert!(sql(engine, &read, &written).is_empty(), "{engine:?}");
        assert!(sql(engine, &written, &read).is_empty(), "{engine:?}");
    }
}

#[test]
fn an_index_these_servers_cannot_have_is_refused_not_written_differently() {
    let old = with_table(base());
    for (what, make) in [
        (
            "where",
            (|i: &mut Index| i.predicate = Some("qty > 0".into())) as fn(&mut Index),
        ),
        ("include", |i: &mut Index| i.include = vec!["name".into()]),
        ("nulls", |i: &mut Index| i.nulls_not_distinct = true),
    ] {
        let mut new = old.clone();
        let mut i = index("t_qty", &["qty"]);
        make(&mut i);
        table_of(&mut new).indexes.push(i);
        for engine in BOTH {
            let got = run(engine, &old, &new, DdlOptions::default());
            assert!(
                matches!(got, Err(super::super::DdlError::Unsupported { .. })),
                "{engine:?} {what}: {got:?}"
            );
        }
    }
}
