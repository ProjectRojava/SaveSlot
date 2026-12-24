//! The object model of a MySQL or MariaDB database (phase 16d): one MySQL "database" is a schema
//! of the model. The fixture lives in the profile's own database, in tables named
//! `phase16_<test>_…`, because the test user may not create databases; each test has its own
//! prefix so the tests can run side by side.

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::{EngineKind, enum_labels};
use saveslot_model::{
    Body, Column, ConstraintKind, Level, MySqlTableOptions, Object, ObjectKind, SchemaModel,
    TableBody,
};
use saveslot_pg::SessionHandle;

fn mysql_targets() -> Vec<Target> {
    targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
        .collect()
}

fn run(t: &Target, s: &SessionHandle, sql: &str) {
    ok(t, &exec(s, sql), sql);
}

fn drop_all(t: &Target, s: &SessionHandle, prefix: &str, tables: &[&str]) {
    for table in tables {
        run(t, s, &format!("DROP TABLE IF EXISTS {prefix}_{table}"));
    }
}

/// The parent/child fixture: keys of every kind, generated columns, an enum, a comment, an
/// auto-increment counter that does not start at 1.
fn create_fixture(t: &Target, s: &SessionHandle, p: &str) {
    drop_all(t, s, p, &["child", "parent"]);
    run(
        t,
        s,
        &format!(
            "CREATE TABLE {p}_parent (
                id INT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY,
                code VARCHAR(20) NOT NULL,
                UNIQUE KEY {p}_code (code)
             ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_bin AUTO_INCREMENT=100
               COMMENT='the parents'"
        ),
    );
    run(
        t,
        s,
        &format!(
            "CREATE TABLE {p}_child (
                id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY,
                parent_id INT UNSIGNED NOT NULL,
                qty INT NOT NULL,
                price DECIMAL(10,2) NOT NULL DEFAULT 0.00,
                total DECIMAL(12,2) AS (qty * price) STORED,
                label VARCHAR(40) GENERATED ALWAYS AS (CONCAT('c', qty)) VIRTUAL,
                state ENUM('new','paid','void') NOT NULL DEFAULT 'new',
                body TEXT,
                note VARCHAR(200) COMMENT 'free text',
                geo POINT NOT NULL,
                CONSTRAINT {p}_fk FOREIGN KEY (parent_id) REFERENCES {p}_parent (id)
                    ON DELETE CASCADE ON UPDATE RESTRICT,
                CONSTRAINT {p}_qty CHECK (qty >= 0),
                KEY {p}_prefix (note(20)),
                FULLTEXT KEY {p}_ft (body),
                SPATIAL KEY {p}_sp (geo)
             ) ENGINE=InnoDB"
        ),
    );
}

fn load(s: &SessionHandle, level: Level) -> SchemaModel {
    let schema = s.info().current_database.clone();
    block_on(s.introspect_schema(&schema, level, 1_700_000_000)).expect("the schema is read")
}

fn table<'a>(m: &'a SchemaModel, name: &str) -> (&'a Object, &'a TableBody) {
    let o = m
        .objects
        .iter()
        .find(|o| o.meta.name == name)
        .unwrap_or_else(|| panic!("{name} is in the model"));
    let Body::Table(t) = &o.body else {
        panic!("{name} has a table body, got {:?}", o.body)
    };
    (o, t)
}

fn column<'a>(t: &'a TableBody, name: &str) -> &'a Column {
    t.columns
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("column {name}"))
}

#[test]
fn tables_carry_engine_charset_and_auto_increment() {
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_opts";
        create_fixture(&t, &s, p);
        let m = load(&s, Level::Structure);
        let (parent, body) = table(&m, &format!("{p}_parent"));
        assert_eq!(parent.meta.kind, ObjectKind::Table);
        assert_eq!(
            parent.meta.comment.as_deref(),
            Some("the parents"),
            "{}",
            t.name()
        );
        let opts: &MySqlTableOptions = body.mysql.as_ref().expect("MySQL options");
        assert_eq!(opts.engine, "InnoDB", "{}", t.name());
        assert_eq!(opts.charset, "utf8mb4", "{}", t.name());
        assert_eq!(opts.collation, "utf8mb4_bin", "{}", t.name());
        assert!(!opts.row_format.is_empty(), "{}", t.name());
        // The counter the table was created with, not a cached 1: the read asks the server for
        // fresh statistics.
        assert_eq!(opts.auto_increment, Some(100), "{}", t.name());
        // Rows added after the first read move the counters. MySQL keeps `information_schema`
        // statistics for a day unless the session asks for the current ones.
        run(
            &t,
            &s,
            &format!("INSERT INTO {p}_parent (code) VALUES ('a')"),
        );
        run(
            &t,
            &s,
            &format!(
                "INSERT INTO {p}_child (parent_id, qty, geo) VALUES (100, 1, ST_GeomFromText('POINT(1 1)'))"
            ),
        );
        let again = load(&s, Level::Structure);
        let counter = |name: &str| {
            table(&again, name)
                .1
                .mysql
                .as_ref()
                .and_then(|o| o.auto_increment)
        };
        assert_eq!(counter(&format!("{p}_parent")), Some(101), "{}", t.name());
        assert_eq!(counter(&format!("{p}_child")), Some(2), "{}", t.name());
        drop_all(&t, &s, p, &["child", "parent"]);
    }
}

#[test]
fn columns_report_generated_invisible_unsigned_and_enum_labels() {
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_cols";
        create_fixture(&t, &s, p);
        let m = load(&s, Level::Structure);
        let (_, parent) = table(&m, &format!("{p}_parent"));
        let id = column(parent, "id");
        assert!(
            id.unsigned && id.auto_increment && !id.nullable,
            "{}",
            t.name()
        );
        assert_eq!(id.type_name, "int unsigned", "{}", t.name());
        assert_eq!(id.ordinal, 1);

        let (_, child) = table(&m, &format!("{p}_child"));
        let total = column(child, "total").generated.as_ref().expect("stored");
        assert!(total.stored, "{}", t.name());
        assert!(
            total.expr.contains("qty") && total.expr.contains("price"),
            "{}",
            total.expr
        );
        let label = column(child, "label").generated.as_ref().expect("virtual");
        assert!(!label.stored, "{}", t.name());
        assert!(column(child, "qty").generated.is_none());

        let state = column(child, "state");
        assert_eq!(
            enum_labels(&state.type_name),
            ["new", "paid", "void"],
            "{}",
            t.name()
        );
        assert_eq!(
            state.default.as_deref().map(|d| d.trim_matches('\'')),
            Some("new")
        );
        assert_eq!(
            column(child, "price")
                .default
                .as_deref()
                .map(|d| d.trim_matches('\'')),
            Some("0.00")
        );
        assert_eq!(column(child, "note").comment.as_deref(), Some("free text"));
        assert!(column(child, "body").nullable);
        assert!(
            column(child, "body").default.is_none(),
            "{}: NULL is no default",
            t.name()
        );
        drop_all(&t, &s, p, &["child", "parent"]);
    }
}

#[test]
fn a_json_column_is_typed_json_on_both_flavours() {
    for t in mysql_targets() {
        let s = t.connect();
        let name = "phase16_json_doc";
        run(&t, &s, &format!("DROP TABLE IF EXISTS {name}"));
        run(
            &t,
            &s,
            &format!("CREATE TABLE {name} (id INT PRIMARY KEY, doc JSON, plain LONGTEXT)"),
        );
        let m = load(&s, Level::Structure);
        let (_, body) = table(&m, name);
        // MariaDB stores JSON as LONGTEXT with a `json_valid` check: the catalog says longtext.
        assert_eq!(column(body, "doc").type_name, "json", "{}", t.name());
        assert_eq!(column(body, "plain").type_name, "longtext", "{}", t.name());
        run(&t, &s, &format!("DROP TABLE {name}"));
    }
}

#[test]
fn indexes_include_fulltext_spatial_functional_and_prefix_lengths() {
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_idx";
        create_fixture(&t, &s, p);
        let functional = s.info().engine == EngineKind::MySql;
        if functional {
            run(
                &t,
                &s,
                &format!("ALTER TABLE {p}_child ADD KEY {p}_fn ((qty * 2) DESC)"),
            );
        }
        let m = load(&s, Level::Structure);
        let (_, parent) = table(&m, &format!("{p}_parent"));
        let primary = parent.indexes.iter().find(|i| i.primary).expect("PRIMARY");
        assert!(primary.unique, "{}", t.name());
        assert_eq!(
            primary
                .keys
                .iter()
                .map(|k| k.expr.as_str())
                .collect::<Vec<_>>(),
            ["`id`"]
        );
        assert_eq!(primary.method, "BTREE");
        let code = parent
            .indexes
            .iter()
            .find(|i| i.name == format!("{p}_code"))
            .expect("unique key");
        assert!(code.unique && !code.primary);

        let (_, child) = table(&m, &format!("{p}_child"));
        let find = |n: &str| {
            child
                .indexes
                .iter()
                .find(|i| i.name == format!("{p}_{n}"))
                .unwrap_or_else(|| panic!("index {n}"))
        };
        assert_eq!(find("prefix").keys[0].expr, "`note`(20)", "{}", t.name());
        assert_eq!(find("ft").method, "FULLTEXT", "{}", t.name());
        assert_eq!(find("sp").method, "SPATIAL", "{}", t.name());
        assert!(
            find("ft").definition.starts_with("CREATE FULLTEXT INDEX"),
            "{}",
            find("ft").definition
        );
        if functional {
            let f = find("fn");
            assert!(
                f.keys[0].expr.contains("qty"),
                "an expression key: {:?}",
                f.keys[0]
            );
            assert!(f.keys[0].descending, "{}", t.name());
        }
        drop_all(&t, &s, p, &["child", "parent"]);
    }
}

#[test]
fn foreign_keys_and_check_constraints_are_read() {
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_keys";
        create_fixture(&t, &s, p);
        let m = load(&s, Level::Structure);
        let (_, parent) = table(&m, &format!("{p}_parent"));
        let pk = parent
            .constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::PrimaryKey)
            .expect("pk");
        assert_eq!(pk.columns, ["id"], "{}", t.name());
        let uq = parent
            .constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::Unique)
            .expect("unique");
        assert_eq!(
            (uq.name.as_str(), uq.columns.as_slice()),
            (format!("{p}_code").as_str(), ["code".to_owned()].as_slice())
        );

        let (_, child) = table(&m, &format!("{p}_child"));
        let fk = child
            .constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::ForeignKey)
            .expect("fk");
        assert_eq!(fk.name, format!("{p}_fk"));
        assert_eq!(fk.columns, ["parent_id"]);
        let r = fk.foreign.as_ref().expect("the referenced side");
        assert_eq!(r.table, format!("{p}_parent"), "{}", t.name());
        assert_eq!(r.schema, s.info().current_database);
        assert_eq!(r.columns, ["id"]);
        assert_eq!(
            (r.on_delete.as_str(), r.on_update.as_str()),
            ("CASCADE", "RESTRICT"),
            "{}",
            t.name()
        );

        let check = child
            .constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::Check)
            .expect("check");
        assert_eq!(check.name, format!("{p}_qty"), "{}", t.name());
        let expr = check.check_expr.as_deref().expect("the expression");
        assert!(expr.contains("qty") && expr.contains(">="), "{expr}");
        assert!(
            check.definition.starts_with("CHECK"),
            "{}",
            check.definition
        );
        assert!(check.validated, "an enforced check");
        drop_all(&t, &s, p, &["child", "parent"]);
    }
}

#[test]
fn invisible_columns_skipped_on_versions_without_them() {
    for t in mysql_targets() {
        let s = t.connect();
        let name = "phase16_inv_t";
        run(&t, &s, &format!("DROP TABLE IF EXISTS {name}"));
        let created = exec(
            &s,
            &format!("CREATE TABLE {name} (id INT PRIMARY KEY, secret INT INVISIBLE)"),
        );
        if matches!(created.outcome, saveslot_core::StatementOutcome::Error(_)) {
            eprintln!(
                "SKIP {}: this server version has no invisible columns",
                t.name()
            );
            continue;
        }
        let m = load(&s, Level::Structure);
        let (_, body) = table(&m, name);
        assert!(column(body, "secret").invisible, "{}", t.name());
        assert!(!column(body, "id").invisible, "{}", t.name());
        run(&t, &s, &format!("DROP TABLE {name}"));
    }
}

#[test]
fn the_names_level_lists_objects_and_leaves_their_structure_out() {
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_names";
        create_fixture(&t, &s, p);
        run(
            &t,
            &s,
            &format!("CREATE VIEW {p}_v AS SELECT id FROM {p}_parent"),
        );
        let m = load(&s, Level::Names);
        let o = m
            .objects
            .iter()
            .find(|o| o.meta.name == format!("{p}_parent"))
            .expect("listed");
        assert_eq!(
            (o.meta.kind, o.meta.level),
            (ObjectKind::Table, Level::Names)
        );
        assert!(matches!(o.body, Body::None), "{}", t.name());
        let v = m
            .objects
            .iter()
            .find(|o| o.meta.name == format!("{p}_v"))
            .expect("the view is listed");
        assert_eq!(v.meta.kind, ObjectKind::View);
        run(&t, &s, &format!("DROP VIEW {p}_v"));
        drop_all(&t, &s, p, &["child", "parent"]);
    }
}

#[test]
fn the_server_is_one_database_whose_schemas_are_its_mysql_databases() {
    for t in mysql_targets() {
        let s = t.connect();
        let databases = block_on(s.list_databases()).expect("databases");
        assert_eq!(databases.len(), 1, "{}: one node for the server", t.name());
        let schemas = block_on(s.list_schemas()).expect("schemas");
        let own = &s.info().current_database;
        assert!(
            schemas.iter().any(|x| &x.name == own && !x.is_system),
            "{}",
            t.name()
        );
        let info = schemas
            .iter()
            .find(|x| x.name == "information_schema")
            .expect("information_schema is listed");
        assert!(info.is_system, "{}", t.name());
    }
}

#[test]
fn a_table_dropped_during_the_read_is_left_out_not_an_error() {
    // Other tests create and drop tables in the same database while this one reads it, so a
    // key or column row can name a table the first query did not see.
    for t in mysql_targets() {
        let s = t.connect();
        let other = t.connect();
        let name = "phase16_race_t";
        run(&t, &s, &format!("DROP TABLE IF EXISTS {name}"));
        run(&t, &s, &format!("CREATE TABLE {name} (id INT PRIMARY KEY)"));
        let reader = std::thread::scope(|scope| {
            let churn = scope.spawn(|| {
                for _ in 0..15 {
                    run(
                        &t,
                        &other,
                        &format!("CREATE TABLE IF NOT EXISTS {name}_x (id INT PRIMARY KEY)"),
                    );
                    run(&t, &other, &format!("DROP TABLE IF EXISTS {name}_x"));
                }
            });
            let mut reads = 0;
            while !churn.is_finished() {
                let schema = s.info().current_database.clone();
                block_on(s.introspect_schema(&schema, Level::Structure, 1))
                    .expect("a read during DDL");
                reads += 1;
            }
            churn.join().expect("the churn thread");
            reads
        });
        assert!(reader > 0);
        run(&t, &s, &format!("DROP TABLE {name}"));
    }
}

fn find_kind<'a>(m: &'a SchemaModel, name: &str, kind: ObjectKind) -> &'a Object {
    m.objects
        .iter()
        .find(|o| o.meta.name == name && o.meta.kind == kind)
        .unwrap_or_else(|| panic!("{kind:?} {name} is in the model"))
}

fn drop_code(t: &Target, s: &SessionHandle, p: &str) {
    for sql in [
        format!("DROP EVENT IF EXISTS {p}_ev"),
        format!("DROP TRIGGER IF EXISTS {p}_trg"),
        format!("DROP PROCEDURE IF EXISTS {p}_proc"),
        format!("DROP FUNCTION IF EXISTS {p}_fn"),
        format!("DROP VIEW IF EXISTS {p}_v"),
        format!("DROP VIEW IF EXISTS {p}_vc"),
        format!("DROP TABLE IF EXISTS {p}_t"),
    ] {
        run(t, s, &sql);
    }
}

fn create_code(t: &Target, s: &SessionHandle, p: &str) {
    drop_code(t, s, p);
    for sql in [
        format!("CREATE TABLE {p}_t (id INT PRIMARY KEY, label VARCHAR(20))"),
        format!("CREATE VIEW {p}_v AS SELECT id, label FROM {p}_t WHERE id > 0"),
        format!(
            "CREATE VIEW {p}_vc AS SELECT id FROM {p}_t WHERE id > 0 WITH CASCADED CHECK OPTION"
        ),
        format!(
            "CREATE FUNCTION {p}_fn(x INT, y VARCHAR(5)) RETURNS INT DETERMINISTIC RETURN x * 2"
        ),
        format!("CREATE PROCEDURE {p}_proc(IN a INT, OUT b VARCHAR(10)) SET b = CONCAT('n', a)"),
        format!("CREATE TRIGGER {p}_trg BEFORE INSERT ON {p}_t FOR EACH ROW SET NEW.label = 'x'"),
        format!(
            "CREATE EVENT {p}_ev ON SCHEDULE EVERY 1 DAY DISABLE DO DELETE FROM {p}_t WHERE id < 0"
        ),
    ] {
        run(t, s, &sql);
    }
}

#[test]
fn view_source_comes_from_show_create_view() {
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_view";
        create_code(&t, &s, p);
        let structure = load(&s, Level::Structure);
        let v = find_kind(&structure, &format!("{p}_v"), ObjectKind::View);
        assert_eq!(v.source(), None, "{}: no text below Sources", t.name());
        let Body::View(body) = &v.body else {
            panic!("a view body")
        };
        assert_eq!(
            body.columns
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            ["id", "label"],
            "{}",
            t.name()
        );
        assert_eq!(body.check_option, None, "{}", t.name());

        let sources = load(&s, Level::Sources);
        let v = find_kind(&sources, &format!("{p}_v"), ObjectKind::View);
        let text = v.source().expect("the view's source");
        assert!(
            text.starts_with("CREATE") && text.contains("VIEW") && text.contains(&format!("{p}_v")),
            "{}: {text}",
            t.name()
        );
        let vc = find_kind(&sources, &format!("{p}_vc"), ObjectKind::View);
        let Body::View(body) = &vc.body else {
            panic!("a view body")
        };
        assert_eq!(
            body.check_option.as_deref(),
            Some("cascaded"),
            "{}",
            t.name()
        );
        drop_code(&t, &s, p);
    }
}

#[test]
fn routine_triggers_and_events_are_listed_with_sources() {
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_code";
        create_code(&t, &s, p);
        let schema = s.info().current_database.clone();
        let structure = load(&s, Level::Structure);
        let sources = load(&s, Level::Sources);

        let f = find_kind(&sources, &format!("{p}_fn"), ObjectKind::Function);
        let Body::Routine(r) = &f.body else {
            panic!("a routine body")
        };
        assert_eq!(r.arguments, "(x int, y varchar(5))", "{}", t.name());
        assert_eq!(r.argument_types, "int, varchar(5)", "{}", t.name());
        assert_eq!(r.returns.as_deref(), Some("int"), "{}", t.name());
        assert!(
            f.source()
                .is_some_and(|s| s.contains("FUNCTION") && s.contains(&format!("{p}_fn"))),
            "{}",
            t.name()
        );
        assert_eq!(
            find_kind(&structure, &format!("{p}_fn"), ObjectKind::Function).source(),
            None
        );

        let pr = find_kind(&sources, &format!("{p}_proc"), ObjectKind::Procedure);
        let Body::Routine(r) = &pr.body else {
            panic!("a routine body")
        };
        assert_eq!(r.arguments, "(IN a int, OUT b varchar(10))", "{}", t.name());
        assert_eq!(r.returns, None);
        assert!(
            pr.source().is_some_and(|s| s.contains("PROCEDURE")),
            "{}",
            t.name()
        );

        let tr = find_kind(&sources, &format!("{p}_trg"), ObjectKind::Trigger);
        let Body::Trigger(b) = &tr.body else {
            panic!("a trigger body")
        };
        assert_eq!(b.table, (schema.clone(), format!("{p}_t")));
        assert_eq!(
            (b.timing.as_str(), b.events.as_slice()),
            ("BEFORE", ["INSERT".to_owned()].as_slice())
        );
        assert!(b.enabled);
        assert!(
            tr.source().is_some_and(|s| s.contains("TRIGGER")),
            "{}",
            t.name()
        );

        let ev = find_kind(&sources, &format!("{p}_ev"), ObjectKind::Event);
        let Body::Event(e) = &ev.body else {
            panic!("an event body")
        };
        assert!(
            e.schedule.starts_with("EVERY 1 DAY"),
            "{}: {}",
            t.name(),
            e.schedule
        );
        assert_eq!(e.status, "DISABLED", "{}", t.name());
        assert!(
            ev.source().is_some_and(|s| s.contains("EVENT")),
            "{}",
            t.name()
        );

        // Ids tell a function from a table of the same name, and each kind's text is the one an
        // on-demand read finds.
        for (name, kind) in [
            (format!("{p}_fn"), ObjectKind::Function),
            (format!("{p}_proc"), ObjectKind::Procedure),
            (format!("{p}_trg"), ObjectKind::Trigger),
            (format!("{p}_ev"), ObjectKind::Event),
            (format!("{p}_v"), ObjectKind::View),
            (format!("{p}_t"), ObjectKind::Table),
        ] {
            let o = find_kind(&structure, &name, kind);
            let text = block_on(s.object_source(&schema, &o.meta.id)).expect("the source read");
            assert!(
                text.as_deref().is_some_and(|x| x.starts_with("CREATE")),
                "{}: {name}: {text:?}",
                t.name()
            );
        }
        let gone =
            saveslot_model::ObjectId::path([schema.as_str(), "function", "phase16_code_gone"]);
        assert_eq!(
            block_on(s.object_source(&schema, &gone)).expect("not an error"),
            None
        );
        drop_code(&t, &s, p);
    }
}

#[test]
fn sources_with_delimiter_text_roundtrip() {
    for t in mysql_targets() {
        let s = t.connect();
        let name = "phase16_delim_proc";
        run(&t, &s, &format!("DROP PROCEDURE IF EXISTS {name}"));
        // `;` and the text `DELIMITER $$` inside a compound body belong to the statement: the
        // server returns it whole, and running that text recreates the same procedure.
        run(
            &t,
            &s,
            &format!(
                "CREATE PROCEDURE {name}() BEGIN SELECT ';' AS a; /* DELIMITER $$ ; */ SELECT 'DELIMITER $$' AS b; END"
            ),
        );
        let first = load(&s, Level::Sources);
        let before = find_kind(&first, name, ObjectKind::Procedure)
            .source()
            .expect("a source")
            .to_owned();
        assert!(
            before.contains("DELIMITER $$") && before.matches(';').count() >= 3,
            "{}: {before}",
            t.name()
        );
        run(&t, &s, &format!("DROP PROCEDURE {name}"));
        run(&t, &s, &before);
        let second = load(&s, Level::Sources);
        let after = find_kind(&second, name, ObjectKind::Procedure)
            .source()
            .expect("a source");
        assert_eq!(after, before, "{}", t.name());
        run(&t, &s, &format!("DROP PROCEDURE {name}"));
    }
}

#[test]
fn an_unprivileged_session_lists_no_accounts_and_the_model_still_loads() {
    for t in mysql_targets() {
        let s = t.connect();
        // The test user cannot read `mysql.user`: the account list is left out with a note
        // (see the driver's `accounts` tests), not turned into an error.
        let shared = block_on(s.introspect_shared(1)).expect("shared objects");
        assert!(shared.is_empty(), "{}: {shared:?}", t.name());
    }
}

fn fingerprint(s: &SessionHandle) -> String {
    let schema = s.info().current_database.clone();
    block_on(s.schema_fingerprint(&schema)).expect("the fingerprint is read")
}

fn run_all(t: &Target, s: &SessionHandle, statements: &[&str]) {
    for sql in statements {
        run(t, s, sql);
    }
}

/// A private database with a table, a view, a procedure, a trigger and an event in it.
fn fingerprint_fixture(t: &Target, db: &str) -> SessionHandle {
    let s = t.create_private_database(db);
    run_all(
        t,
        &s,
        &[
            "CREATE TABLE t1 (id INT PRIMARY KEY, a VARCHAR(20), KEY ia (a))",
            "CREATE TABLE t3 (id INT PRIMARY KEY)",
            "CREATE VIEW v AS SELECT id FROM t1",
            "CREATE PROCEDURE p() SELECT 1",
            "CREATE TRIGGER trg BEFORE INSERT ON t1 FOR EACH ROW SET NEW.a = 'x'",
            "CREATE EVENT e ON SCHEDULE EVERY 1 DAY DISABLE DO DELETE FROM t1 WHERE id < 0",
        ],
    );
    s
}

#[test]
fn every_kind_of_change_moves_the_fingerprint() {
    for t in mysql_targets() {
        let db = "phase16_fp_changes";
        let s = fingerprint_fixture(&t, db);
        let mutations: &[(&str, &[&str])] = &[
            ("add a column", &["ALTER TABLE t1 ADD COLUMN b INT"]),
            ("drop an index", &["DROP INDEX ia ON t1"]),
            ("rename a table", &["RENAME TABLE t3 TO t4"]),
            (
                "change a view",
                &["CREATE OR REPLACE VIEW v AS SELECT id, a FROM t1"],
            ),
            (
                "change a routine",
                &["DROP PROCEDURE p", "CREATE PROCEDURE p() SELECT 2"],
            ),
            (
                "change a trigger",
                &[
                    "DROP TRIGGER trg",
                    "CREATE TRIGGER trg BEFORE INSERT ON t1 FOR EACH ROW SET NEW.a = 'y'",
                ],
            ),
            (
                "change an event",
                &["ALTER EVENT e ON SCHEDULE EVERY 2 DAY"],
            ),
            (
                "change a table comment",
                &["ALTER TABLE t1 COMMENT = 'noted'"],
            ),
            (
                "change a column comment",
                &["ALTER TABLE t1 MODIFY a VARCHAR(20) COMMENT 'the a'"],
            ),
            (
                "change a default",
                &["ALTER TABLE t1 ALTER COLUMN a SET DEFAULT 'd'"],
            ),
            ("change a column type", &["ALTER TABLE t1 MODIFY b BIGINT"]),
            (
                "add a check",
                &["ALTER TABLE t1 ADD CONSTRAINT k CHECK (id > 0)"],
            ),
            (
                "add a foreign key",
                &["ALTER TABLE t1 ADD CONSTRAINT fk FOREIGN KEY (id) REFERENCES t4 (id)"],
            ),
            ("add an index", &["CREATE INDEX ib ON t1 (b)"]),
            (
                "make an index unique",
                &["DROP INDEX ib ON t1", "CREATE UNIQUE INDEX ib ON t1 (b)"],
            ),
            ("drop a view", &["DROP VIEW v"]),
            ("drop an event", &["DROP EVENT e"]),
            ("drop a column", &["ALTER TABLE t1 DROP COLUMN b"]),
        ];
        let mut before = fingerprint(&s);
        for (what, statements) in mutations {
            run_all(&t, &s, statements);
            let after = fingerprint(&s);
            assert_ne!(
                after,
                before,
                "{}: {what} left the fingerprint as it was",
                t.name()
            );
            before = after;
        }
        t.drop_private_database(db);
    }
}

#[test]
fn reading_and_writing_rows_leaves_the_fingerprint_alone() {
    for t in mysql_targets() {
        let db = "phase16_fp_rows";
        let s = fingerprint_fixture(&t, db);
        run(
            &t,
            &s,
            "ALTER TABLE t3 ADD COLUMN n INT AUTO_INCREMENT UNIQUE",
        );
        let before = fingerprint(&s);
        assert_eq!(fingerprint(&s), before, "{}: two reads agree", t.name());
        // Every insert moves the auto-increment counter and the table's update time; a schema
        // that did not change must not be read again for it.
        run_all(
            &t,
            &s,
            &[
                "INSERT INTO t3 (id) VALUES (1), (2), (3)",
                "UPDATE t3 SET id = id + 10",
                "INSERT INTO t1 (id, a) VALUES (1, 'q')",
                "DELETE FROM t1",
                "SELECT * FROM t3",
            ],
        );
        assert_eq!(fingerprint(&s), before, "{}", t.name());
        t.drop_private_database(db);
    }
}

#[test]
fn a_column_change_moves_the_fingerprint_though_innodb_keeps_no_update_time() {
    for t in mysql_targets() {
        let db = "phase16_fp_innodb";
        let s = fingerprint_fixture(&t, db);
        let rows = block_on(s.query(
            &format!("SELECT update_time FROM information_schema.tables WHERE table_schema = '{db}' AND table_name = 't1'"),
            1,
        ))
        .expect("the catalog is readable");
        let update_time = rows
            .rows
            .first()
            .and_then(|r| r[0].as_str().map(str::to_owned));
        eprintln!(
            "{}: InnoDB update_time of an untouched table: {update_time:?}",
            t.name()
        );
        let before = fingerprint(&s);
        run(&t, &s, "ALTER TABLE t1 ADD COLUMN z INT");
        assert_ne!(fingerprint(&s), before, "{}", t.name());
        t.drop_private_database(db);
    }
}

fn describe(s: &SessionHandle, table: &str) -> saveslot_core::TableDescription {
    let schema = s.info().current_database.clone();
    block_on(s.describe_table(&schema, &schema, table)).expect("the table is described")
}

#[test]
fn describe_prefers_primary_key_then_unique_key_then_read_only() {
    use saveslot_core::RowIdentity;
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_desc_key";
        drop_all(&t, &s, p, &["pk", "uq", "uq_null", "none"]);
        run(
            &t,
            &s,
            &format!(
                "CREATE TABLE {p}_pk (a INT NOT NULL, b INT NOT NULL, c INT, PRIMARY KEY (b, a), UNIQUE KEY (c))"
            ),
        );
        run(
            &t,
            &s,
            &format!(
                "CREATE TABLE {p}_uq (a INT NOT NULL, b INT NOT NULL, UNIQUE KEY wide (a, b), UNIQUE KEY narrow (b))"
            ),
        );
        run(
            &t,
            &s,
            &format!("CREATE TABLE {p}_uq_null (a INT, b INT NOT NULL, UNIQUE KEY (a))"),
        );
        run(
            &t,
            &s,
            &format!("CREATE TABLE {p}_none (a INT NOT NULL, KEY (a))"),
        );
        let name = |n: &str| format!("{p}_{n}");

        let d = describe(&s, &name("pk"));
        assert_eq!(
            d.row_identity,
            RowIdentity::PrimaryKey(vec!["b".into(), "a".into()]),
            "{}: the primary key in key order, not column order",
            t.name()
        );
        let d = describe(&s, &name("uq"));
        assert_eq!(
            d.row_identity,
            RowIdentity::UniqueNotNull(vec!["b".into()]),
            "{}: the narrowest NOT NULL unique key",
            t.name()
        );
        let d = describe(&s, &name("uq_null"));
        assert!(
            matches!(d.row_identity, RowIdentity::None { .. }),
            "{}: a nullable unique key cannot identify a row: {:?}",
            t.name(),
            d.row_identity
        );
        let d = describe(&s, &name("none"));
        assert!(!d.row_identity.is_editable(), "{}", t.name());
        drop_all(&t, &s, p, &["pk", "uq", "uq_null", "none"]);
    }
}

#[test]
fn describe_marks_generated_and_auto_increment_columns_non_editable_where_the_model_says() {
    use saveslot_core::{Generated, RelationKind, RowIdentity};
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_desc_cols";
        create_fixture(&t, &s, p);
        let d = describe(&s, &format!("{p}_child"));
        let n = t.name();
        assert_eq!(d.kind, RelationKind::Table, "{n}");
        assert_eq!(
            d.row_identity,
            RowIdentity::PrimaryKey(vec!["id".into()]),
            "{n}"
        );
        let generated = |c: &str| {
            d.column(c)
                .unwrap_or_else(|| panic!("{n}: column {c}"))
                .generated
                .clone()
        };
        assert!(
            matches!(generated("total"), Generated::Stored(e) if e.contains("qty")),
            "{n}"
        );
        assert!(matches!(generated("label"), Generated::Virtual(_)), "{n}");
        // An auto-increment key takes a value or the counter's: editable, unlike ALWAYS identity.
        assert_eq!(generated("id"), Generated::IdentityByDefault, "{n}");
        assert_eq!(generated("qty"), Generated::None, "{n}");
        assert_eq!(
            d.column("price").and_then(|c| c.default.clone()).as_deref(),
            Some("0.00"),
            "{n}"
        );
        assert_eq!(
            d.column("note").and_then(|c| c.comment.clone()).as_deref(),
            Some("free text"),
            "{n}"
        );
        assert!(!d.column("parent_id").expect("parent_id").nullable, "{n}");
        assert!(d.column("body").expect("body").nullable, "{n}");
        assert_eq!(d.comment, None, "{n}");

        // Keys, checks and indexes of the table, and the foreign keys that point at it.
        assert_eq!(d.foreign_keys.len(), 1, "{n}");
        let fk = &d.foreign_keys[0];
        assert_eq!(
            (
                fk.ref_table.as_str(),
                fk.columns.clone(),
                fk.ref_columns.clone()
            ),
            (
                format!("{p}_parent").as_str(),
                vec!["parent_id".to_owned()],
                vec!["id".to_owned()]
            ),
            "{n}"
        );
        assert_eq!(
            (fk.on_delete.as_str(), fk.on_update.as_str()),
            ("CASCADE", "RESTRICT"),
            "{n}"
        );
        assert!(
            d.checks.iter().any(|c| c.definition.contains("qty")),
            "{n}: {:?}",
            d.checks
        );
        assert!(d.indexes.iter().any(|i| i.primary), "{n}");
        assert!(
            d.indexes.iter().any(|i| i.name == format!("{p}_prefix")),
            "{n}"
        );
        let parent = describe(&s, &format!("{p}_parent"));
        assert_eq!(parent.comment.as_deref(), Some("the parents"), "{n}");
        assert_eq!(
            parent.referenced_by.len(),
            1,
            "{n}: {:?}",
            parent.referenced_by
        );
        assert_eq!(parent.referenced_by[0].table, format!("{p}_child"), "{n}");
        assert_eq!(parent.unique_keys.len(), 1, "{n}");
        assert_eq!(
            parent.unique_keys[0].columns,
            vec!["code".to_owned()],
            "{n}"
        );
        assert_eq!(
            parent.primary_key.as_ref().map(|k| k.columns.clone()),
            Some(vec!["id".to_owned()]),
            "{n}"
        );

        // A view is read-only and carries its definition.
        run(&t, &s, &format!("DROP VIEW IF EXISTS {p}_v"));
        run(
            &t,
            &s,
            &format!("CREATE VIEW {p}_v AS SELECT id, qty FROM {p}_child"),
        );
        let v = describe(&s, &format!("{p}_v"));
        assert_eq!(v.kind, RelationKind::View, "{n}");
        assert!(!v.row_identity.is_editable(), "{n}");
        assert!(
            v.view_definition
                .as_deref()
                .is_some_and(|d| d.to_lowercase().contains("select")),
            "{n}"
        );
        assert_eq!(v.columns.len(), 2, "{n}");

        // A name that is not a relation is an error, not an empty description.
        let schema = s.info().current_database.clone();
        assert!(
            block_on(s.describe_table(&schema, &schema, "phase16_nothing_here")).is_err(),
            "{n}"
        );
        run(&t, &s, &format!("DROP VIEW IF EXISTS {p}_v"));
        drop_all(&t, &s, p, &["child", "parent"]);
    }
}

/// The whole-server run: every database the user may see is a schema, the system ones are left
/// out, an unchanged one is kept by its fingerprint, a changed one is read again and a dropped
/// one is reported.
#[test]
fn the_pipeline_reads_visible_databases_keeps_unchanged_ones_and_reports_dropped_ones() {
    use saveslot_core::{PatternList, Visibility};
    use saveslot_pg::PipelineOptions;
    use std::sync::atomic::AtomicBool;

    for t in mysql_targets() {
        let n = t.name();
        let names = ["phase16_pipe_a", "phase16_pipe_b"];
        let sessions: Vec<SessionHandle> = names
            .iter()
            .map(|name| {
                let s = t.create_private_database(name);
                run(&t, &s, "CREATE TABLE t (id INT PRIMARY KEY)");
                s
            })
            .collect();
        let opts = PipelineOptions {
            visibility: Visibility {
                databases: PatternList::default(),
                schemas: PatternList {
                    include: vec!["phase16_pipe_*".into()],
                    exclude: vec![],
                },
            },
            ..PipelineOptions::default()
        };
        let go = |prior: Option<&saveslot_model::DatabaseModel>| {
            block_on(sessions[0].introspect_database(
                "server",
                prior,
                &opts,
                1_700_000_000,
                &AtomicBool::new(false),
                &mut |_| {},
            ))
            .unwrap_or_else(|e| panic!("{n}: the run failed: {e}"))
        };

        let first = go(None);
        let got: Vec<_> = first
            .database
            .schemas
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(
            got, names,
            "{n}: only the admitted databases, none of the system ones"
        );
        assert!(
            first
                .database
                .schemas
                .iter()
                .all(|s| s.level == Level::Structure),
            "{n}"
        );
        assert!(
            first
                .database
                .schemas
                .iter()
                .all(|s| s.fingerprint.is_some()),
            "{n}"
        );

        let again = go(Some(&first.database));
        assert!(again.stats.refreshed.is_empty(), "{n}: {:?}", again.stats);
        assert_eq!(again.stats.kept, names, "{n}");

        run(&t, &sessions[1], "ALTER TABLE t ADD COLUMN extra INT");
        let third = go(Some(&again.database));
        assert_eq!(
            third.stats.refreshed,
            ["phase16_pipe_b"],
            "{n}: only the changed database"
        );

        t.drop_private_database("phase16_pipe_b");
        let fourth = go(Some(&third.database));
        assert_eq!(fourth.stats.removed, ["phase16_pipe_b"], "{n}");
        assert!(fourth.database.schema("phase16_pipe_b").is_none(), "{n}");
        t.drop_private_database("phase16_pipe_a");
    }
}

/// Reading the structure sets a session variable (fresh statistics); a read-only profile must
/// still be able to do that, and must still be refused every write.
#[test]
fn a_read_only_session_reads_the_model_describes_tables_and_stays_read_only() {
    for t in mysql_targets() {
        let n = t.name();
        let s = t.connect();
        let p = "phase16_ro";
        create_fixture(&t, &s, p);
        let ro = t.connect_read_only();
        let schema = ro.info().current_database.clone();
        let model = block_on(ro.introspect_schema(&schema, Level::Sources, 1_700_000_000))
            .unwrap_or_else(|e| panic!("{n}: a read-only session reads the model: {e}"));
        assert!(
            model
                .objects
                .iter()
                .any(|o| o.meta.name == format!("{p}_child")),
            "{n}"
        );
        assert!(
            model.fingerprint.is_some(),
            "{n}: the model carries its fingerprint"
        );
        let d = describe(&ro, &format!("{p}_child"));
        assert!(
            d.row_identity.is_editable(),
            "{n}: the table is editable in principle"
        );
        assert_eq!(fingerprint(&ro).len(), 16, "{n}");
        let refused = exec(&ro, &format!("INSERT INTO {p}_parent (code) VALUES ('x')"));
        assert!(
            matches!(refused.outcome, saveslot_core::StatementOutcome::Error(_)),
            "{n}: the read-only session refuses a write: {:?}",
            refused.outcome
        );
        drop_all(&t, &s, p, &["child", "parent"]);
    }
}

/// What completion and the explorer read before they have a model: the relations of a schema and
/// one table's columns, each in one round trip (phase 16g).
#[test]
fn completion_inputs_list_relations_and_columns_on_mysql() {
    for t in mysql_targets() {
        let s = t.connect();
        let p = "phase16_inputs";
        run(&t, &s, &format!("DROP VIEW IF EXISTS {p}_v"));
        run(&t, &s, &format!("DROP TABLE IF EXISTS {p}_t"));
        run(
            &t,
            &s,
            &format!(
                "CREATE TABLE {p}_t (id INT NOT NULL PRIMARY KEY, name VARCHAR(20) NULL) \
                 ENGINE=InnoDB COMMENT='inputs'"
            ),
        );
        run(
            &t,
            &s,
            &format!("INSERT INTO {p}_t VALUES (1, 'a'), (2, 'b')"),
        );
        run(
            &t,
            &s,
            &format!("CREATE VIEW {p}_v AS SELECT id FROM {p}_t"),
        );

        let relations = block_on(s.list_relations(t.schema())).expect("the relations are listed");
        let find = |name: &str| relations.iter().find(|r| r.name == name);
        let table =
            find(&format!("{p}_t")).unwrap_or_else(|| panic!("{}: {relations:?}", t.name()));
        assert_eq!(
            table.kind,
            saveslot_core::RelationKind::Table,
            "{}",
            t.name()
        );
        assert_eq!(table.comment.as_deref(), Some("inputs"), "{}", t.name());
        let view = find(&format!("{p}_v")).expect("the view is listed");
        assert_eq!(view.kind, saveslot_core::RelationKind::View, "{}", t.name());
        assert_eq!(
            view.estimated_rows,
            None,
            "{}: a view has no estimate",
            t.name()
        );
        assert_eq!(
            view.comment,
            None,
            "{}: the server's word VIEW is dropped",
            t.name()
        );
        // Other tests share the schema and the server sorts by collation, so only this test's own
        // relations are compared, which have one prefix.
        let names: Vec<&str> = relations
            .iter()
            .map(|r| r.name.as_str())
            .filter(|n| n.starts_with(&format!("{p}_")))
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "{}: in name order", t.name());

        let columns =
            block_on(s.table_columns(t.schema(), &format!("{p}_t"))).expect("the columns are read");
        let got: Vec<(&str, bool)> = columns
            .iter()
            .map(|c| (c.name.as_str(), c.not_null))
            .collect();
        assert_eq!(got, [("id", true), ("name", false)], "{}", t.name());
        assert!(
            block_on(s.estimate_rows(t.schema(), &format!("{p}_t")))
                .expect("the estimate is read")
                .is_some_and(|n| n >= 0),
            "{}",
            t.name()
        );
        // Another schema's relations are not listed.
        let other = block_on(s.list_relations("information_schema")).expect("listed");
        assert!(other.iter().all(|r| !r.name.starts_with(p)), "{}", t.name());

        run(&t, &s, &format!("DROP VIEW {p}_v"));
        run(&t, &s, &format!("DROP TABLE {p}_t"));
    }
}

#[test]
fn a_column_remembers_what_the_server_stores_on_update() {
    for t in mysql_targets() {
        let s = t.connect();
        let table = "phase16h_onupd";
        run(&t, &s, &format!("DROP TABLE IF EXISTS {table}"));
        run(
            &t,
            &s,
            &format!(
                "CREATE TABLE {table} (
                    id INT NOT NULL PRIMARY KEY,
                    seen TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                    touched TIMESTAMP(3) NOT NULL DEFAULT CURRENT_TIMESTAMP(3)
                        ON UPDATE CURRENT_TIMESTAMP(3)
                 )"
            ),
        );
        let m = load(&s, Level::Structure);
        let (_, body) = self::table(&m, table);
        let on_update = |name: &str| column(body, name).on_update.clone();
        assert_eq!(on_update("seen"), None, "{}", t.name());
        let touched = on_update("touched")
            .unwrap_or_default()
            .to_ascii_lowercase();
        assert!(
            touched.starts_with("current_timestamp") && touched.contains("(3)"),
            "{}: {touched}",
            t.name()
        );
        run(&t, &s, &format!("DROP TABLE {table}"));
    }
}
