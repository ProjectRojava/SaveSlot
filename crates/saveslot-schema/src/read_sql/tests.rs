use proptest::test_runner::{Config, TestRunner};
use saveslot_core::EngineKind;
use saveslot_model::{Body, DatabaseModel, Object};

use super::*;
use crate::{DataStyle, DiffOptions, GenerateOptions, Side, diff, generate_script};

fn file(text: &str) -> DdlFile {
    DdlFile {
        name: "schema.sql".into(),
        text: text.to_owned(),
    }
}

fn differences(engine: EngineKind, a: &DatabaseModel, b: &DatabaseModel) -> Vec<String> {
    let options = DiffOptions::default();
    let side = |model| Side { model, engine };
    diff(side(a), side(b), &options)
        .expect("comparable")
        .into_iter()
        .map(|c| format!("{:?} {:?}", c.kind, c.object))
        .collect()
}

fn script_of(engine: EngineKind, model: &DatabaseModel, data: DataStyle) -> String {
    let options = GenerateOptions {
        owners: true,
        grants: true,
        comments: true,
        data,
        ..GenerateOptions::default()
    };
    model
        .schemas
        .iter()
        .map(|s| {
            let out = generate_script(engine, &model.name, s, None, &options).expect("a script");
            out.before
                .iter()
                .chain(&out.after)
                .map(|s| format!("{};\n", s.sql))
                .collect::<String>()
        })
        .collect()
}

/// A MySQL or MariaDB schema is a database: the generated schema, named like one.
fn in_database(mut model: DatabaseModel, name: &str) -> DatabaseModel {
    model.name = name.to_owned();
    for s in &mut model.schemas {
        s.name = name.to_owned();
        for o in &mut s.objects {
            if let Body::Table(t) = &mut o.body {
                for f in t.constraints.iter_mut().filter_map(|c| c.foreign.as_mut()) {
                    f.schema = name.to_owned();
                }
            }
        }
    }
    model
}

/// The generator's script of a random schema reads back as that schema (the diff of the two is
/// empty), with nothing reported but what defines nothing.
fn round_trips(engine: EngineKind, cases: u32) {
    let mut runner = TestRunner::new(Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    });
    let strategy = crate::generate::database(engine);
    runner
        .run(&strategy, |model| {
            let mysql = engine.is_mysql_family();
            let model = if mysql {
                in_database(model, "shop")
            } else {
                model
            };
            let default = mysql.then_some("shop");
            // The same script read twice must agree too: the reader is deterministic.
            for data in [DataStyle::None, DataStyle::Insert] {
                let script = script_of(engine, &model, data);
                let read = read_ddl(engine, &model.name, default, &[file(&script)]);
                let unread: Vec<_> = read
                    .reports
                    .iter()
                    .filter(|r| r.kind == ReportKind::Unsupported)
                    .collect();
                proptest::prop_assert!(unread.is_empty(), "{unread:#?}\n{script}");
                let found = differences(engine, &read.model, &model);
                proptest::prop_assert!(found.is_empty(), "{found:#?}\n{script}");
                let back = differences(engine, &model, &read.model);
                proptest::prop_assert!(back.is_empty(), "{back:#?}\n{script}");
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{engine:?}: {e}"));
}

#[test]
fn postgres_scripts_read_back() {
    round_trips(EngineKind::Postgres, 200);
}

#[test]
fn cockroach_scripts_read_back() {
    round_trips(EngineKind::Cockroach, 200);
}

#[test]
fn sqlite_scripts_read_back() {
    round_trips(EngineKind::Sqlite, 200);
}

#[test]
fn mysql_scripts_read_back() {
    round_trips(EngineKind::MySql, 100);
}

#[test]
fn mariadb_scripts_read_back() {
    round_trips(EngineKind::MariaDb, 100);
}

#[test]
fn cockroachdbs_integer_has_eight_bytes() {
    let text =
        "CREATE TABLE t (a INT, b integer NOT NULL, c int4, d int[], e INTEGER [], f serial4,
          g int8, h INT DEFAULT 1, i INTEGER ARRAY, j integer[3] NOT NULL, k INT ARRAY[4],
          l int4[5], m text[2]);
        CREATE TYPE pair AS (x int, y int4);
        CREATE DOMAIN amount AS integer;";
    let types = |engine| -> Vec<String> {
        let read = read_ddl(engine, "db", None, &[file(text)]);
        assert_eq!(read.reports, []);
        let of = |o: &Object| match &o.body {
            Body::Table(t) => t.columns.iter().map(|c| c.type_name.clone()).collect(),
            Body::Type(t) => match &t.shape {
                saveslot_model::TypeShape::Composite(a) => {
                    a.iter().map(|a| a.type_name.clone()).collect()
                }
                _ => Vec::new(),
            },
            Body::Domain(d) => vec![d.base_type.clone()],
            _ => Vec::new(),
        };
        read.model.schemas[0].objects.iter().flat_map(of).collect()
    };
    let mut cockroach = types(EngineKind::Cockroach);
    cockroach.sort();
    let mut wanted = [
        ["bigint"; 6].as_slice(),
        &["bigint[]"; 5],
        &["int4", "int4", "int4[5]", "int8", "text[2]"],
    ]
    .concat();
    wanted.sort_unstable();
    assert_eq!(cockroach, wanted);
    // PostgreSQL's has four.
    let postgres = types(EngineKind::Postgres);
    assert!(
        !postgres.iter().any(|t| t.contains("bigint")),
        "{postgres:?}"
    );
}

#[test]
fn mysql_ddl_with_delimiter_wrapped_routines_reads_into_a_model() {
    let text = "CREATE TABLE `order` (
          `id` int unsigned NOT NULL AUTO_INCREMENT,
          `qty` int NOT NULL DEFAULT '1' COMMENT 'how many',
          `stamp` timestamp NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
          `total` int GENERATED ALWAYS AS (`qty` * 2) STORED,
          PRIMARY KEY (`id`),
          UNIQUE KEY `order_qty` (`qty`),
          KEY `order_stamp` (`stamp`) USING BTREE,
          CONSTRAINT `order_pos` CHECK ((`qty` > 0))
        ) ENGINE=InnoDB AUTO_INCREMENT=7 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;
        CREATE VIEW big AS SELECT id FROM `order` WHERE qty > 5;
        DELIMITER //
        CREATE PROCEDURE bump(IN n INT)
        BEGIN
          UPDATE `order` SET qty = qty + n;
          SELECT 1;
        END//
        CREATE TRIGGER order_ins BEFORE INSERT ON `order` FOR EACH ROW
        BEGIN
          SET NEW.qty = IFNULL(NEW.qty, 1);
        END//
        DELIMITER ;
        CREATE FUNCTION twice(n INT) RETURNS INT DETERMINISTIC RETURN n * 2;";
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        let read = read_ddl(engine, "shop", Some("shop"), &[file(text)]);
        let unread: Vec<_> = read
            .reports
            .iter()
            .filter(|r| r.kind == ReportKind::Unsupported)
            .collect();
        assert!(unread.is_empty(), "{engine:?}: {unread:#?}");
        let schema = read.model.schema("shop").expect("shop");
        let names: Vec<_> = schema
            .objects
            .iter()
            .map(|o| (o.meta.kind, o.meta.name.as_str()))
            .collect();
        for expected in [
            (ObjectKind::Table, "order"),
            (ObjectKind::View, "big"),
            (ObjectKind::Procedure, "bump"),
            (ObjectKind::Trigger, "order_ins"),
            (ObjectKind::Function, "twice"),
        ] {
            assert!(names.contains(&expected), "{engine:?}: {names:?}");
        }
        let Some(Body::Table(t)) = schema
            .objects
            .iter()
            .find(|o| o.meta.name == "order")
            .map(|o| &o.body)
        else {
            panic!("a table");
        };
        let id = &t.columns[0];
        assert!(id.auto_increment && id.unsigned && !id.nullable, "{id:?}");
        assert_eq!(t.columns[1].comment.as_deref(), Some("how many"));
        assert_eq!(
            t.columns[2].on_update.as_deref(),
            Some("CURRENT_TIMESTAMP"),
            "{engine:?}"
        );
        assert!(t.columns[3].generated.as_ref().is_some_and(|g| g.stored));
        assert!(
            t.constraints
                .iter()
                .any(|c| c.kind == ConstraintKind::PrimaryKey && c.columns == ["id"])
        );
        assert!(t.indexes.iter().any(|i| i.name == "order_stamp"), "{t:#?}");
        assert!(t.indexes.iter().any(|i| i.name == "order_qty" && i.unique));
    }
}

fn mysql_table(read: &ReadModel, schema: &str, name: &str) -> saveslot_model::TableBody {
    let found = read.model.schema(schema).and_then(|s| {
        s.objects.iter().find_map(|o| match &o.body {
            Body::Table(t) if o.meta.name == name => Some(t.clone()),
            _ => None,
        })
    });
    found.unwrap_or_else(|| panic!("{schema}.{name} in {:?}", read.reports))
}

#[test]
fn a_dump_with_use_alter_and_drop_statements_reads_in_order() {
    let text = "SET NAMES utf8mb4;
        CREATE DATABASE IF NOT EXISTS `shop` /*!40100 DEFAULT CHARACTER SET utf8mb4 */;
        USE `shop`;
        DROP TABLE IF EXISTS `old`;
        CREATE TABLE `t` (`id` int NOT NULL, `note` varchar(20) DEFAULT 'it\\'s') COMMENT='a \\'b\\'';
        ALTER TABLE `t` ADD COLUMN `n` int NOT NULL AFTER `id`, ADD KEY `t_n` (`n`),
          ADD CONSTRAINT `t_pk` PRIMARY KEY (`id`);
        CREATE TABLE `u` (`id` int, `t` int, FOREIGN KEY (`t`) REFERENCES `t` (`id`) ON DELETE CASCADE);
        CREATE TRIGGER trg BEFORE INSERT ON t FOR EACH ROW SET NEW.n = 1;
        CREATE INDEX u_t USING HASH ON u (t);
        CREATE EVENT ev ON SCHEDULE EVERY 1 DAY DO DELETE FROM t;
        DROP TRIGGER trg;
        DROP EVENT ev;
        DROP INDEX u_t ON u;
        LOCK TABLES `t` WRITE;
        INSERT INTO t VALUES (1, 1, 'x');
        UNLOCK TABLES;";
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        let read = read_ddl(engine, "db", None, &[file(text)]);
        let unread: Vec<_> = read
            .reports
            .iter()
            .filter(|r| r.kind == ReportKind::Unsupported)
            .collect();
        assert!(unread.is_empty(), "{engine:?}: {unread:#?}");
        let t = mysql_table(&read, "shop", "t");
        let names: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "n", "note"], "{engine:?}");
        assert_eq!(t.columns[2].default.as_deref(), Some("'it\\'s'"));
        assert!(t.indexes.iter().any(|i| i.name == "t_n"));
        assert!(t.constraints.iter().any(|c| c.name == "t_pk"));
        let u = mysql_table(&read, "shop", "u");
        assert!(u.indexes.is_empty(), "{engine:?}: dropped");
        let fk = u.constraints.first().expect("a foreign key");
        assert_eq!(fk.name, "u_ibfk_1");
        assert_eq!(
            fk.foreign.as_ref().map(|f| f.on_delete.as_str()),
            Some("CASCADE")
        );
        let schema = read.model.schema("shop").expect("shop");
        assert!(
            schema
                .objects
                .iter()
                .all(|o| !matches!(o.meta.kind, ObjectKind::Trigger | ObjectKind::Event)),
            "{engine:?}: dropped"
        );
    }
}

#[test]
fn what_a_mysql_server_would_ignore_or_refuse_is_reported_not_guessed() {
    let read = read_ddl(
        EngineKind::MySql,
        "db",
        Some("db"),
        &[file(
            "CREATE TABLE p (id int PRIMARY KEY);
             CREATE TABLE c (p int REFERENCES p (id));
             CREATE TABLE d (a int, INDEX i (a) INVISIBLE);
             CREATE TABLE e (a int) PARTITION BY HASH (a) PARTITIONS 2;",
        )],
    );
    let lines: Vec<u64> = read
        .reports
        .iter()
        .filter(|r| r.kind == ReportKind::Unsupported)
        .map(|r| r.line)
        .collect();
    assert_eq!(lines, [2, 3, 4], "{:#?}", read.reports);
    assert!(read.reports[0].message.contains("FOREIGN KEY"));
}

#[test]
fn what_is_not_read_is_reported_with_its_file_and_line() {
    let read = read_ddl(
        EngineKind::Postgres,
        "db",
        None,
        &[
            DdlFile {
                name: "a.sql".into(),
                text: "-- tables\nCREATE TABLE t (n int REFERENCES u (id));".into(),
            },
            DdlFile {
                name: "b.sql".into(),
                text:
                    "ALTER TABLE t ADD CONSTRAINT t_n CHECK (n > 0);\n\nCREATE AGGREGATE a (int) \
                       (sfunc = f, stype = int);\nINSERT INTO t VALUES (1);"
                        .into(),
            },
        ],
    );
    let found: Vec<(ReportKind, &str, u64)> = read
        .reports
        .iter()
        .map(|r| (r.kind, r.file.as_str(), r.line))
        .collect();
    assert_eq!(
        found,
        [
            (ReportKind::Unsupported, "b.sql", 3),
            (ReportKind::Skipped, "b.sql", 4),
            (ReportKind::Unsupported, "", 0),
        ]
    );
    assert!(read.reports[0].statement.starts_with("CREATE AGGREGATE"));
    assert!(
        read.reports[2].message.contains("public.u"),
        "{:?}",
        read.reports[2]
    );
}

#[test]
fn hand_written_forms_equal_their_long_spelling() {
    let short = "CREATE TABLE p (id serial PRIMARY KEY, name varchar(10) NOT NULL UNIQUE);
                 CREATE TABLE c (p int REFERENCES p ON DELETE CASCADE, n int DEFAULT 0 CHECK (n >= 0));
                 CREATE INDEX ON c (p);";
    let long = "CREATE SEQUENCE public.p_id_seq AS integer;
                CREATE TABLE public.p (
                    id integer NOT NULL DEFAULT nextval('public.p_id_seq'::regclass),
                    name character varying(10) NOT NULL,
                    CONSTRAINT p_pkey PRIMARY KEY (id), CONSTRAINT p_name_key UNIQUE (name));
                ALTER SEQUENCE public.p_id_seq OWNED BY public.p.id;
                CREATE TABLE public.c (p integer, n integer DEFAULT 0, CONSTRAINT c_check CHECK (n >= 0));
                ALTER TABLE public.c ADD CONSTRAINT c_p_fkey FOREIGN KEY (p)
                    REFERENCES public.p (id) ON DELETE CASCADE;
                CREATE INDEX c_p_idx ON public.c USING btree (p);";
    let read = |text| read_ddl(EngineKind::Postgres, "db", None, &[file(text)]);
    let (a, b) = (read(short), read(long));
    assert!(
        a.reports.is_empty() && b.reports.is_empty(),
        "{:?} {:?}",
        a.reports,
        b.reports
    );
    assert_eq!(
        differences(EngineKind::Postgres, &a.model, &b.model),
        Vec::<String>::new()
    );
    assert_eq!(
        differences(EngineKind::Postgres, &b.model, &a.model),
        Vec::<String>::new()
    );
}

#[test]
fn comments_grants_and_row_security_are_applied() {
    let read = read_ddl(
        EngineKind::Postgres,
        "db",
        None,
        &[file(
            "CREATE TABLE t (n int);
             COMMENT ON TABLE t IS 'it''s';
             COMMENT ON COLUMN t.n IS 'count';
             ALTER TABLE t ENABLE ROW LEVEL SECURITY, FORCE ROW LEVEL SECURITY;
             GRANT SELECT, UPDATE (n) ON t TO app WITH GRANT OPTION;
             CREATE FUNCTION f(a int, OUT b text) RETURNS text LANGUAGE sql AS $$ select 'x' $$;
             REVOKE ALL ON FUNCTION f(int) FROM PUBLIC;
             COPY t (n) FROM stdin;
1
\\.
             CREATE VIEW v AS SELECT n FROM t;",
        )],
    );
    let unread: Vec<_> = read
        .reports
        .iter()
        .filter(|r| r.kind == ReportKind::Unsupported)
        .collect();
    assert!(unread.is_empty(), "{unread:?}");
    let schema = read.model.schema("public").expect("public");
    let of = |name: &str| {
        schema
            .objects
            .iter()
            .find(|o| o.meta.name == name)
            .expect("defined")
    };
    let Body::Table(t) = &of("t").body else {
        panic!("a table");
    };
    assert_eq!(of("t").meta.comment.as_deref(), Some("it's"));
    assert_eq!(t.columns[0].comment.as_deref(), Some("count"));
    assert!(t.row_security && t.force_row_security);
    assert_eq!(of("t").meta.grants.len(), 2);
    assert!(of("f").meta.grants.is_empty());
    assert_eq!(schema.dependencies.len(), 1);
}

fn named(name: &str, text: &str) -> DdlFile {
    DdlFile {
        name: name.to_owned(),
        text: text.to_owned(),
    }
}

fn object<'a>(read: &'a ReadModel, name: &str) -> &'a Object {
    read.model
        .schemas
        .iter()
        .flat_map(|s| &s.objects)
        .find(|o| o.meta.name == name)
        .unwrap_or_else(|| panic!("{name} in {:?}", read.reports))
}

fn part<'a>(read: &'a ReadModel, table: &str, name: &str) -> (&'a str, u64) {
    let found = read
        .places
        .get(&object(read, table).meta.id, Some(name))
        .unwrap_or_else(|| panic!("a place for {table}.{name}"));
    (&found.file, found.line)
}

fn place<'a>(read: &'a ReadModel, name: &str) -> (&'a str, u64) {
    let found = read
        .places
        .get(&object(read, name).meta.id, None)
        .unwrap_or_else(|| panic!("a place for {name}"));
    (&found.file, found.line)
}

#[test]
fn every_object_knows_the_file_and_line_that_created_it() {
    let read = read_ddl(
        EngineKind::Postgres,
        "db",
        None,
        &[
            named("b.sql", "CREATE TABLE t (id int);\n"),
            named(
                "a.sql",
                "-- views\n\nCREATE VIEW v AS\n  SELECT id FROM t;\nALTER TABLE t ADD COLUMN n int;\nCREATE INDEX t_n ON t (n);\n",
            ),
        ],
    );
    assert_eq!(read.reports, []);
    // Read first though "a" sorts first; ALTER does not move it.
    assert_eq!(place(&read, "t"), ("b.sql", 1));
    // The CREATE, not the comment above it.
    assert_eq!(place(&read, "v"), ("a.sql", 3));
    assert_eq!(part(&read, "t", "t_n"), ("a.sql", 6));
    // No statement of its own: the table's.
    assert_eq!(part(&read, "t", "id"), ("b.sql", 1));
}

#[test]
fn a_second_definition_is_reported_and_the_first_stays() {
    let read = read_ddl(
        EngineKind::Postgres,
        "db",
        None,
        &[
            named("a.sql", "CREATE TABLE t (id int);"),
            named("b.sql", "\nCREATE TABLE t (other text);"),
        ],
    );
    let [report] = read.reports.as_slice() else {
        panic!("one report: {:?}", read.reports);
    };
    assert_eq!(report.kind, ReportKind::Unsupported);
    assert_eq!((report.file.as_str(), report.line), ("b.sql", 2));
    assert!(report.message.contains("defined twice"), "{report:?}");
    assert_eq!(place(&read, "t"), ("a.sql", 1));
    let Body::Table(t) = &object(&read, "t").body else {
        panic!("a table");
    };
    let columns: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["id"]);
}

#[test]
fn reading_again_after_an_edit_changes_only_what_the_edit_changed() {
    for engine in EngineKind::ALL {
        let default = engine.is_mysql_family().then_some("s");
        let read = |second: &str| {
            let files = [
                named("a.sql", "CREATE TABLE a (id int);\n"),
                named("b.sql", second),
            ];
            read_ddl(engine, "db", default, &files)
        };
        let before = read("CREATE TABLE b (id int);\n");
        let after = read("CREATE TABLE b (id int, n int);\n");
        assert_eq!(object(&before, "a"), object(&after, "a"), "{engine:?}");
        let (old, mut new) = (object(&before, "b"), object(&after, "b").clone());
        assert_ne!(*old, new, "{engine:?}");
        match (&old.body, &mut new.body) {
            (Body::Table(old), Body::Table(new)) => new.columns = old.columns.clone(),
            _ => panic!("{engine:?}: two tables"),
        }
        assert_eq!(*old, new, "{engine:?}");
        assert_eq!(before.places, after.places, "{engine:?}");
    }
}

#[test]
fn what_is_dropped_has_no_place_and_what_is_created_again_has_the_new_one() {
    let read = read_ddl(
        EngineKind::MySql,
        "db",
        Some("s"),
        &[named(
            "a.sql",
            "CREATE TABLE t (id int, KEY k (id));
             CREATE TABLE gone (id int, KEY g (id));
             CREATE TABLE IF NOT EXISTS t (other int);
             CREATE INDEX i ON t (id);
             DROP INDEX i ON t;
             CREATE VIEW v AS SELECT 1;
             DROP TABLE gone;
             DROP VIEW v;
             CREATE VIEW v AS SELECT 2;",
        )],
    );
    assert_eq!(read.reports, []);
    // IF NOT EXISTS leaves the first place.
    assert_eq!(place(&read, "t"), ("a.sql", 1));
    assert_eq!(place(&read, "v"), ("a.sql", 9));
    // The dropped index has no place of its own left.
    assert_eq!(part(&read, "t", "i"), ("a.sql", 1));

    let again = read_ddl(
        EngineKind::MySql,
        "db",
        Some("s"),
        &[named(
            "a.sql",
            "CREATE TABLE t (id int);\nCREATE INDEX k ON t (id);\nDROP TABLE t;\n\
             CREATE TABLE t (id int, KEY k (id));",
        )],
    );
    assert_eq!(part(&again, "t", "k"), ("a.sql", 4));

    let dropped = read_ddl(
        EngineKind::MySql,
        "db",
        Some("s"),
        &[named(
            "a.sql",
            "CREATE TABLE t (id int);\nCREATE INDEX k ON t (id);",
        )],
    );
    let gone = read_ddl(
        EngineKind::MySql,
        "db",
        Some("s"),
        &[named(
            "a.sql",
            "CREATE TABLE t (id int);\nCREATE INDEX k ON t (id);\nDROP TABLE t;",
        )],
    );
    assert_eq!(gone.places, Places::default());
    assert_ne!(dropped.places, gone.places);
}

#[test]
fn an_index_added_by_alter_table_has_the_alter_statements_place() {
    let read = read_ddl(
        EngineKind::MySql,
        "db",
        Some("s"),
        &[named(
            "a.sql",
            "CREATE TABLE t (id int, n int, KEY k (id));\n\nALTER TABLE t\n  ADD KEY t_n (n),\n  ADD UNIQUE KEY t_u (id);",
        )],
    );
    assert_eq!(read.reports, []);
    assert_eq!(part(&read, "t", "k"), ("a.sql", 1));
    assert_eq!(part(&read, "t", "t_n"), ("a.sql", 3));
    assert_eq!(part(&read, "t", "t_u"), ("a.sql", 3));
}

#[test]
fn windows_line_ends_and_multi_byte_text_do_not_shift_lines() {
    let text = "\u{feff}-- préambule 日本\r\nCREATE TABLE \"é\" (n text DEFAULT '日本\r\nü');\r\n\
                /* ünï\r\n*/\r\nCREATE VIEW v AS SELECT n FROM \"é\";\r\n";
    let read = read_ddl(EngineKind::Postgres, "db", None, &[named("a.sql", text)]);
    assert_eq!(read.reports, []);
    assert_eq!(place(&read, "é"), ("a.sql", 2));
    assert_eq!(place(&read, "v"), ("a.sql", 6));
}

#[test]
fn a_sqlite_table_is_found_in_any_case_and_keeps_the_spelling_of_its_create() {
    let read = |engine: EngineKind, text: &str| read_ddl(engine, "db", None, &[file(text)]);
    let sqlite = EngineKind::Sqlite;
    let made = "CREATE TABLE Orders (a INT);
                CREATE VIEW Big AS SELECT a FROM Orders;
                CREATE INDEX i ON ORDERS (a);
                ALTER TABLE orders ADD COLUMN b INT CHECK (b > 0);
                CREATE TRIGGER r AFTER INSERT ON oRDERS BEGIN SELECT 1; END;
                CREATE TRIGGER s INSTEAD OF INSERT ON [BIG] BEGIN SELECT 1; END;
                COMMENT ON TABLE ORDERS IS 'one';
                COMMENT ON COLUMN orders.a IS 'two';
                COMMENT ON TRIGGER R ON orders IS 'three';";
    let of = read(sqlite, made);
    assert_eq!(of.reports, []);
    let names: Vec<&str> = of.model.schemas[0]
        .objects
        .iter()
        .map(|o| o.meta.name.as_str())
        .collect();
    assert_eq!(names, ["Orders", "Big", "r", "s"]);
    let table = object(&of, "Orders");
    assert_eq!(table.meta.comment.as_deref(), Some("one"));
    let Body::Table(t) = &table.body else {
        panic!("a table");
    };
    assert_eq!(t.indexes[0].name, "i");
    assert_eq!(t.columns.len(), 2);
    assert_eq!(t.columns[0].comment.as_deref(), Some("two"));
    assert_eq!(object(&of, "r").meta.comment.as_deref(), Some("three"));
    for (trigger, on) in [("r", "Orders"), ("s", "Big")] {
        let Body::Trigger(t) = &object(&of, trigger).body else {
            panic!("a trigger");
        };
        assert_eq!(t.table.1, on);
    }

    let gone = read(
        sqlite,
        &format!("{made} DROP VIEW big; DROP TABLE IF EXISTS ORDERS;"),
    );
    assert_eq!(gone.reports, []);
    let relations = gone.model.schemas[0].objects.iter();
    assert_eq!(relations.filter(|o| o.meta.kind.is_relation()).count(), 0);

    // MySQL and MariaDB may tell tables apart by case.
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        let of = read(
            engine,
            "CREATE TABLE t (a INT); CREATE INDEX i ON T (a); ALTER TABLE T ADD COLUMN b INT;
             DROP TABLE T;",
        );
        assert_eq!(of.reports.len(), 3, "{engine:?}: {:#?}", of.reports);
    }
}

#[test]
fn a_sqlite_foreign_key_and_a_second_table_are_found_in_any_case() {
    let read = |engine: EngineKind, text: &str| read_ddl(engine, "db", None, &[file(text)]);
    let text = "CREATE TABLE t (id INT PRIMARY KEY);
                CREATE TABLE MAIN.c (a INT REFERENCES T);
                CREATE TABLE T (b INT);";
    let of = read(EngineKind::Sqlite, text);
    let said: Vec<&str> = of.reports.iter().map(|r| r.message.as_str()).collect();
    assert_eq!(said, ["main.T is defined twice"]);
    assert_eq!(
        of.model.schemas.len(),
        1,
        "one schema however it is written"
    );
    let Body::Table(c) = &object(&of, "c").body else {
        panic!("a table");
    };
    let f = c.constraints.iter().find_map(|c| c.foreign.as_ref());
    let f = f.expect("a foreign key");
    assert_eq!((f.schema.as_str(), f.table.as_str()), ("main", "t"));
    assert_eq!(f.columns, ["id"]);

    // Elsewhere the two are different tables.
    for (engine, q) in [
        (EngineKind::Postgres, '"'),
        (EngineKind::Cockroach, '"'),
        (EngineKind::MySql, '`'),
        (EngineKind::MariaDb, '`'),
    ] {
        let of = read(
            engine,
            &format!(
                "CREATE TABLE t (id INT PRIMARY KEY);
                 CREATE TABLE c (a INT, FOREIGN KEY (a) REFERENCES {q}T{q} (id));"
            ),
        );
        let missing = of
            .reports
            .iter()
            .filter(|r| r.message.contains("no file defines"));
        assert_eq!(missing.count(), 1, "{engine:?}: {:#?}", of.reports);
        let of = read(
            engine,
            &format!("CREATE TABLE t (a INT); CREATE TABLE {q}T{q} (b INT);"),
        );
        assert_eq!(of.reports, [], "{engine:?}");
    }
}

#[test]
fn only_a_table_or_view_lends_a_foreign_key_its_spelling() {
    let text = "CREATE TABLE a (x INT PRIMARY KEY);
                CREATE TRIGGER T AFTER INSERT ON a BEGIN SELECT 1; END;
                CREATE TABLE c (y INT REFERENCES t);";
    let of = read_ddl(EngineKind::Sqlite, "db", None, &[file(text)]);
    let said: Vec<&str> = of.reports.iter().map(|r| r.message.as_str()).collect();
    assert_eq!(said, ["main.c refers to main.t, which no file defines"]);
}

#[test]
fn a_name_in_brackets_is_read_as_it_is() {
    let text = "CREATE TABLE [a\"\"b] ([c``d] INT); CREATE INDEX [i\"\"] ON [a\"\"b] ([c``d]);";
    let of = read_ddl(EngineKind::Sqlite, "db", None, &[file(text)]);
    assert_eq!(of.reports, []);
    let Body::Table(t) = &object(&of, "a\"\"b").body else {
        panic!("a table");
    };
    assert_eq!(t.columns[0].name, "c``d");
    assert_eq!(t.indexes[0].name, "i\"\"");
}
