//! MySQL and MariaDB DDL (phase 16h): every kind against a reviewed snapshot, and the rules that
//! are not visible in one.

use saveslot_core::{EngineKind, IndexKey};
use saveslot_model::{
    Body, ConstraintKind, DatabaseModel, EventBody, ForeignRef, GeneratedColumn, Index,
    MySqlTableOptions, ObjectKind, RoutineBody, SequenceBody, SequenceOptions, TableBody,
    TriggerBody, ViewBody,
};

use super::super::DdlOptions;
use super::{assert_snapshot, column, key, model, object, render, run};

fn engines() -> [(EngineKind, &'static str); 2] {
    [
        (EngineKind::MySql, "mysql"),
        (EngineKind::MariaDb, "mariadb"),
    ]
}

fn empty() -> DatabaseModel {
    let mut m = model(Vec::new());
    m.schemas.clear();
    m
}

fn mysql_index(name: &str, keys: &[&str], method: &str) -> Index {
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
        method: method.into(),
        predicate: None,
        nulls_not_distinct: false,
        hash_buckets: None,
        definition: String::new(),
    }
}

fn options() -> Option<MySqlTableOptions> {
    Some(MySqlTableOptions {
        engine: "InnoDB".into(),
        row_format: "Dynamic".into(),
        charset: "utf8mb4".into(),
        collation: "utf8mb4_bin".into(),
        auto_increment: Some(100),
    })
}

fn parent() -> saveslot_model::Object {
    let mut id = column("id", "int unsigned");
    id.nullable = false;
    id.unsigned = true;
    id.auto_increment = true;
    let mut code = column("code", "varchar(20)");
    code.nullable = false;
    code.collation = Some("utf8mb4_bin".into());
    let mut table = object(
        "parent",
        ObjectKind::Table,
        Body::Table(TableBody {
            columns: vec![id, code],
            constraints: vec![
                key("PRIMARY", ConstraintKind::PrimaryKey, &["id"]),
                key("parent_code", ConstraintKind::Unique, &["code"]),
            ],
            indexes: vec![
                {
                    let mut i = mysql_index("PRIMARY", &["`id`"], "BTREE");
                    i.primary = true;
                    i.unique = true;
                    i
                },
                {
                    let mut i = mysql_index("parent_code", &["`code`"], "BTREE");
                    i.unique = true;
                    i
                },
            ],
            mysql: options(),
            ..TableBody::default()
        }),
    );
    table.meta.comment = Some("the parents".into());
    table
}

fn child() -> saveslot_model::Object {
    let mut id = column("id", "bigint");
    id.nullable = false;
    id.auto_increment = true;
    let mut parent_id = column("parent_id", "int unsigned");
    parent_id.nullable = false;
    parent_id.unsigned = true;
    let mut qty = column("qty", "int");
    qty.nullable = false;
    qty.default = Some("1".into());
    let mut total = column("total", "int");
    total.generated = Some(GeneratedColumn {
        expr: "`qty` * 2".into(),
        stored: true,
    });
    let mut label = column("label", "varchar(40)");
    label.generated = Some(GeneratedColumn {
        expr: "concat('c', `qty`)".into(),
        stored: false,
    });
    let mut note = column("note", "varchar(200)");
    note.comment = Some("it's free text".into());
    let mut secret = column("secret", "varchar(10)");
    secret.invisible = true;
    let mut touched = column("touched", "timestamp(3)");
    touched.default = Some("CURRENT_TIMESTAMP(3)".into());
    touched.on_update = Some("CURRENT_TIMESTAMP(3)".into());
    let mut fk = key("child_parent", ConstraintKind::ForeignKey, &["parent_id"]);
    fk.foreign = Some(ForeignRef {
        schema: "s".into(),
        table: "parent".into(),
        columns: vec!["id".into()],
        on_update: "RESTRICT".into(),
        on_delete: "CASCADE".into(),
        match_full: false,
    });
    let mut check = key("qty_positive", ConstraintKind::Check, &[]);
    check.check_expr = Some("`qty` >= 0".into());
    let mut loose = key("qty_loose", ConstraintKind::Check, &[]);
    loose.check_expr = Some("`qty` < 1000".into());
    loose.validated = false;
    object(
        "child",
        ObjectKind::Table,
        Body::Table(TableBody {
            columns: vec![id, parent_id, qty, total, label, note, secret, touched],
            constraints: vec![
                key("PRIMARY", ConstraintKind::PrimaryKey, &["id"]),
                fk,
                check,
                loose,
            ],
            indexes: vec![
                {
                    let mut i = mysql_index("PRIMARY", &["`id`"], "BTREE");
                    i.primary = true;
                    i.unique = true;
                    i
                },
                mysql_index("child_prefix", &["`note`(20)"], "BTREE"),
                {
                    let mut i = mysql_index("child_desc", &["`qty`", "`parent_id`"], "BTREE");
                    i.keys[0].descending = true;
                    i
                },
                mysql_index("child_expr", &["lower(`note`)"], "BTREE"),
                mysql_index("child_ft", &["`note`"], "FULLTEXT"),
                mysql_index("child_hash", &["`qty`"], "HASH"),
            ],
            mysql: Some(MySqlTableOptions {
                collation: "utf8mb4_general_ci".into(),
                ..options().expect("options")
            }),
            ..TableBody::default()
        }),
    )
}

fn view() -> saveslot_model::Object {
    object(
        "v",
        ObjectKind::View,
        Body::View(ViewBody {
            columns: vec![column("id", "bigint")],
            definition: Some(
                "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select `child`.`id` AS `id` from `child`".into(),
            ),
            ..ViewBody::default()
        }),
    )
}

fn everything(engine: EngineKind) -> DatabaseModel {
    let mut child = child();
    if engine == EngineKind::MariaDb {
        // MariaDB cannot leave a check unenforced.
        if let Body::Table(t) = &mut child.body {
            t.constraints.retain(|c| c.name != "qty_loose");
        }
    }
    let mut objects = vec![parent(), child, view()];
    objects.push(object(
        "bump",
        ObjectKind::Trigger,
        Body::Trigger(TriggerBody {
            table: ("s".into(), "child".into()),
            timing: "BEFORE".into(),
            events: vec!["INSERT".into()],
            enabled: true,
            definition: Some(
                "CREATE DEFINER=`root`@`%` TRIGGER `bump` BEFORE INSERT ON `child` FOR EACH ROW SET NEW.qty = NEW.qty + 1".into(),
            ),
        }),
    ));
    objects.push(object(
        "twice",
        ObjectKind::Function,
        Body::Routine(RoutineBody {
            arguments: "n int".into(),
            argument_types: String::new(),
            returns: Some("int".into()),
            language: None,
            source: Some(
                "CREATE DEFINER=`root`@`%` FUNCTION `twice`(n int) RETURNS int DETERMINISTIC\nBEGIN\n  DECLARE r int;\n  SET r = n * 2;\n  RETURN r;\nEND".into(),
            ),
        }),
    ));
    objects.push(object(
        "purge",
        ObjectKind::Event,
        Body::Event(EventBody {
            schedule: "EVERY 1 DAY".into(),
            status: "ENABLED".into(),
            definer: "root@%".into(),
            source: Some(
                "CREATE DEFINER=`root`@`%` EVENT `purge` ON SCHEDULE EVERY 1 DAY STARTS '2030-01-01 00:00:00' ON COMPLETION NOT PRESERVE ENABLE DO DELETE FROM child WHERE qty = 0".into(),
            ),
        }),
    ));
    if engine == EngineKind::MariaDb {
        objects.push(object(
            "ids",
            ObjectKind::Sequence,
            Body::Sequence(SequenceBody {
                options: SequenceOptions {
                    data_type: "bigint".into(),
                    start: 10,
                    increment: 5,
                    min: 1,
                    max: 1000,
                    cache: 20,
                    cycle: true,
                },
                owned_by: None,
            }),
        ));
    }
    model(objects)
}

#[test]
fn mysql_and_mariadb_ddl_of_every_kind_is_as_reviewed() {
    for (engine, name) in engines() {
        let full = everything(engine);
        let create = run(engine, &empty(), &full, DdlOptions::default()).expect("create");
        assert_snapshot(&format!("create_{name}"), &render(&create));
        let drop = run(
            engine,
            &full,
            &empty(),
            DdlOptions {
                if_exists: true,
                ..DdlOptions::default()
            },
        )
        .expect("drop");
        assert_snapshot(&format!("drop_{name}"), &render(&drop));
    }
}

fn sql_of(engine: EngineKind, to: &DatabaseModel) -> Vec<String> {
    let schema_only = model(Vec::new());
    run(engine, &schema_only, to, DdlOptions::default())
        .expect("script")
        .into_iter()
        .map(|s| s.sql)
        .collect()
}

#[test]
fn mysql_create_table_with_options() {
    let m = model(vec![parent()]);
    let sql = sql_of(EngineKind::MySql, &m).join(";\n");
    assert!(
        sql.contains("ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin ROW_FORMAT=DYNAMIC AUTO_INCREMENT=100 COMMENT='the parents'"),
        "{sql}"
    );
    assert!(
        sql.contains("`id` int unsigned NOT NULL AUTO_INCREMENT"),
        "{sql}"
    );
    // The column has the table's collation, so it says nothing.
    assert!(!sql.contains("`code` varchar(20) COLLATE"), "{sql}");
}

#[test]
fn a_column_with_another_collation_than_its_table_names_it() {
    let mut p = parent();
    if let Body::Table(t) = &mut p.body {
        t.columns[1].collation = Some("utf8mb4_unicode_ci".into());
    }
    let sql = sql_of(EngineKind::MySql, &model(vec![p])).join(";\n");
    assert!(sql.contains("COLLATE utf8mb4_unicode_ci"), "{sql}");
}

#[test]
fn mysql_generated_and_invisible_columns() {
    let sql = sql_of(EngineKind::MySql, &model(vec![parent(), child()])).join(";\n");
    assert!(
        sql.contains("GENERATED ALWAYS AS (`qty` * 2) STORED"),
        "{sql}"
    );
    assert!(
        sql.contains("GENERATED ALWAYS AS (concat('c', `qty`)) VIRTUAL"),
        "{sql}"
    );
    assert!(sql.contains("`secret` varchar(10) INVISIBLE"), "{sql}");
    assert!(
        sql.contains("DEFAULT CURRENT_TIMESTAMP(3) ON UPDATE CURRENT_TIMESTAMP(3)"),
        "{sql}"
    );
    assert!(
        sql.contains("COMMENT 'it''s free text'") || sql.contains("COMMENT 'it\\'s free text'"),
        "{sql}"
    );
}

#[test]
fn mysql_fk_with_actions() {
    let sql = sql_of(EngineKind::MySql, &model(vec![parent(), child()]));
    let fk = sql
        .iter()
        .find(|s| s.contains("FOREIGN KEY"))
        .expect("a foreign key statement");
    assert!(
        fk.starts_with("ALTER TABLE `s`.`child` ADD CONSTRAINT `child_parent` FOREIGN KEY"),
        "{fk}"
    );
    assert!(
        fk.contains("ON DELETE CASCADE") && fk.contains("ON UPDATE RESTRICT"),
        "{fk}"
    );
    // It comes after both tables.
    let at = |needle: &str| sql.iter().position(|s| s.contains(needle)).expect(needle);
    assert!(at("CREATE TABLE `s`.`child`") < at("FOREIGN KEY"));
}

#[test]
fn a_check_can_be_unenforced_on_mysql_but_not_on_mariadb() {
    let mysql = sql_of(EngineKind::MySql, &model(vec![parent(), child()])).join(";\n");
    assert!(
        mysql.contains("CHECK (`qty` < 1000) NOT ENFORCED"),
        "{mysql}"
    );
    let error = super::run(
        EngineKind::MariaDb,
        &model(Vec::new()),
        &model(vec![parent(), child()]),
        DdlOptions::default(),
    )
    .expect_err("MariaDB has no NOT ENFORCED");
    assert!(error.to_string().contains("unenforced"), "{error}");
}

#[test]
fn indexes_keep_prefix_direction_expression_and_kind() {
    let sql = sql_of(EngineKind::MySql, &model(vec![parent(), child()])).join(";\n");
    assert!(sql.contains("KEY `child_prefix` (`note`(20))"), "{sql}");
    assert!(
        sql.contains("KEY `child_desc` (`qty` DESC, `parent_id`)"),
        "{sql}"
    );
    assert!(sql.contains("KEY `child_expr` ((lower(`note`)))"), "{sql}");
    assert!(sql.contains("FULLTEXT KEY `child_ft` (`note`)"), "{sql}");
    assert!(sql.contains("KEY `child_hash` (`qty`) USING HASH"), "{sql}");
}

#[test]
fn mariadb_create_sequence() {
    let sql = sql_of(EngineKind::MariaDb, &everything(EngineKind::MariaDb)).join(";\n");
    assert!(
        sql.contains("CREATE SEQUENCE `s`.`ids` START WITH 10 INCREMENT BY 5 MINVALUE 1 MAXVALUE 1000 CACHE 20 CYCLE"),
        "{sql}"
    );
}

#[test]
fn mysql_has_no_sequences() {
    let mut m = everything(EngineKind::MariaDb);
    m.schemas[0]
        .objects
        .retain(|o| o.meta.kind == ObjectKind::Sequence);
    let error = super::run(EngineKind::MySql, &empty(), &m, DdlOptions::default())
        .expect_err("MySQL has no sequences");
    assert!(error.to_string().contains("sequence"), "{error}");
}

#[test]
fn mysql_event() {
    let sql = sql_of(EngineKind::MySql, &everything(EngineKind::MySql));
    let event = sql.iter().find(|s| s.contains("EVENT")).expect("an event");
    assert!(
        event.contains("EVENT `s`.`purge` ON SCHEDULE EVERY 1 DAY"),
        "{event}"
    );
}

#[test]
fn mysql_view_from_a_full_statement_source() {
    let sql = sql_of(EngineKind::MySql, &everything(EngineKind::MySql));
    let view = sql.iter().find(|s| s.contains("VIEW")).expect("a view");
    // Definer and security are the server's; the name now says which schema it is in.
    assert!(
        view.starts_with(
            "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `s`.`v` AS"
        ),
        "{view}"
    );
}

#[test]
fn a_view_that_is_only_a_query_is_wrapped() {
    let mut m = everything(EngineKind::MySql);
    for o in &mut m.schemas[0].objects {
        if let Body::View(v) = &mut o.body {
            v.definition = Some("SELECT id FROM child".into());
        }
    }
    let sql = sql_of(EngineKind::MySql, &m);
    assert!(
        sql.iter()
            .any(|s| s == "CREATE VIEW `s`.`v` AS SELECT id FROM child"),
        "{sql:?}"
    );
}

#[test]
fn a_definer_named_view_is_not_taken_for_the_noun() {
    let mut m = everything(EngineKind::MySql);
    for o in &mut m.schemas[0].objects {
        if let Body::View(v) = &mut o.body {
            v.definition = Some("CREATE DEFINER=view@localhost VIEW `v` AS select 1 AS `x`".into());
        }
    }
    let sql = sql_of(EngineKind::MySql, &m);
    let view = sql.iter().find(|s| s.contains("select 1")).expect("a view");
    assert_eq!(
        view,
        "CREATE DEFINER=view@localhost VIEW `s`.`v` AS select 1 AS `x`"
    );
}

#[test]
fn a_trigger_and_its_table_are_both_named_by_schema() {
    let sql = sql_of(EngineKind::MySql, &everything(EngineKind::MySql));
    let trigger = sql
        .iter()
        .find(|s| s.contains("TRIGGER"))
        .expect("a trigger");
    assert!(
        trigger.contains("TRIGGER `s`.`bump` BEFORE INSERT ON `s`.`child` FOR EACH ROW"),
        "{trigger}"
    );
}

#[test]
fn a_routine_body_is_written_as_the_server_gave_it() {
    let sql = sql_of(EngineKind::MySql, &everything(EngineKind::MySql));
    let function = sql
        .iter()
        .find(|s| s.contains("FUNCTION"))
        .expect("a function");
    assert!(
        function.contains(
            "FUNCTION `s`.`twice`(n int) RETURNS int DETERMINISTIC\nBEGIN\n  DECLARE r int;"
        ),
        "{function}"
    );
    assert!(function.ends_with("END"), "{function}");
}

#[test]
fn an_already_qualified_name_stays() {
    let mut m = everything(EngineKind::MySql);
    for o in &mut m.schemas[0].objects {
        if let Body::Routine(r) = &mut o.body {
            r.source = Some("CREATE FUNCTION `other`.`twice`() RETURNS int RETURN 1".into());
        }
    }
    let sql = sql_of(EngineKind::MySql, &m);
    let function = sql
        .iter()
        .find(|s| s.contains("FUNCTION"))
        .expect("a function");
    assert_eq!(
        function,
        "CREATE FUNCTION `other`.`twice`() RETURNS int RETURN 1"
    );
}

#[test]
fn a_view_replaced_is_one_create_or_replace() {
    let old = everything(EngineKind::MySql);
    let mut new = old.clone();
    for o in &mut new.schemas[0].objects {
        if let Body::View(v) = &mut o.body {
            v.definition = Some(
                "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW `v` AS select `child`.`id` AS `id`,`child`.`qty` AS `qty` from `child`".into(),
            );
            v.columns.push(column("qty", "int"));
        }
    }
    let script = run(EngineKind::MySql, &old, &new, DdlOptions::default()).expect("replace");
    assert_eq!(script.len(), 1, "{script:?}");
    assert!(
        script[0]
            .sql
            .starts_with("CREATE OR REPLACE ALGORITHM=UNDEFINED"),
        "{}",
        script[0].sql
    );
}

#[test]
fn a_view_whose_text_was_not_read_is_refused() {
    let mut m = everything(EngineKind::MySql);
    for o in &mut m.schemas[0].objects {
        if let Body::View(v) = &mut o.body {
            v.definition = None;
        }
    }
    let error =
        super::run(EngineKind::MySql, &empty(), &m, DdlOptions::default()).expect_err("no text");
    assert!(error.to_string().contains("not read"), "{error}");
}

#[test]
fn a_changed_routine_is_dropped_and_created_again() {
    let old = everything(EngineKind::MySql);
    let mut new = old.clone();
    for o in &mut new.schemas[0].objects {
        if let Body::Routine(r) = &mut o.body {
            r.source = Some("CREATE DEFINER=`root`@`%` FUNCTION `twice`(n int) RETURNS int DETERMINISTIC RETURN n * 3".into());
        }
    }
    let script = run(EngineKind::MySql, &old, &new, DdlOptions::default()).expect("replace");
    let sql: Vec<&str> = script.iter().map(|s| s.sql.as_str()).collect();
    assert_eq!(sql.len(), 2, "{sql:?}");
    assert_eq!(sql[0], "DROP FUNCTION `s`.`twice`");
    assert!(sql[1].contains("FUNCTION `s`.`twice`(n int)"), "{sql:?}");
}

#[test]
fn a_schema_is_a_database() {
    let create = run(
        EngineKind::MySql,
        &empty(),
        &model(Vec::new()),
        DdlOptions::default(),
    )
    .expect("create");
    assert_eq!(create[0].sql, "CREATE DATABASE `s`");
    let drop = run(
        EngineKind::MySql,
        &model(Vec::new()),
        &empty(),
        DdlOptions {
            if_exists: true,
            ..DdlOptions::default()
        },
    )
    .expect("drop");
    assert_eq!(drop[0].sql, "DROP DATABASE IF EXISTS `s`");
    assert!(drop[0].destructive.is_some());
}

#[test]
fn names_with_backticks_are_doubled() {
    let mut p = parent();
    if let Body::Table(t) = &mut p.body {
        t.columns[1].name = "co`de".into();
        t.constraints.retain(|c| c.kind != ConstraintKind::Unique);
        t.indexes.retain(|i| !i.unique || i.primary);
    }
    let sql = sql_of(EngineKind::MySql, &model(vec![p])).join(";\n");
    assert!(sql.contains("`co``de` varchar(20)"), "{sql}");
}

#[test]
fn only_a_body_with_semicolons_needs_a_delimiter_in_a_script() {
    let script = run(
        EngineKind::MySql,
        &empty(),
        &everything(EngineKind::MySql),
        DdlOptions::default(),
    )
    .expect("create");
    let needs: Vec<&str> = script
        .iter()
        .filter(|s| s.needs_delimiter)
        .map(|s| s.object.as_str())
        .collect();
    // The function has `DECLARE …;` inside; the trigger and event are single statements.
    assert_eq!(needs, ["s.twice"]);
    let text = crate::migration_text(EngineKind::MySql, "a", "b", "now", &script);
    assert!(text.contains("DELIMITER $$\nCREATE DEFINER"), "{text}");
    assert!(text.contains("END$$\nDELIMITER ;"), "{text}");
}

#[test]
fn a_changed_event_is_dropped_and_created_again() {
    let old = everything(EngineKind::MySql);
    let mut new = old.clone();
    for o in &mut new.schemas[0].objects {
        if let Body::Event(e) = &mut o.body {
            e.source = Some("CREATE DEFINER=`root`@`%` EVENT `purge` ON SCHEDULE EVERY 2 DAY DO DELETE FROM child".into());
        }
    }
    let script = run(EngineKind::MySql, &old, &new, DdlOptions::default()).expect("recreate");
    let sql: Vec<&str> = script.iter().map(|s| s.sql.as_str()).collect();
    assert_eq!(sql.len(), 2, "{sql:?}");
    assert_eq!(sql[0], "DROP EVENT `s`.`purge`");
    assert!(
        sql[1].contains("EVENT `s`.`purge` ON SCHEDULE EVERY 2 DAY"),
        "{sql:?}"
    );
}

#[test]
fn an_unchanged_event_is_no_change() {
    let m = everything(EngineKind::MySql);
    let script = run(EngineKind::MySql, &m, &m.clone(), DdlOptions::default()).expect("none");
    assert!(script.is_empty(), "{script:?}");
}
