use proptest::test_runner::{Config, TestRunner};
use saveslot_core::EngineKind;
use saveslot_model::{Body, DatabaseModel};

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
                name: "b.sql".into(),
                text:
                    "ALTER TABLE t ADD CONSTRAINT t_n CHECK (n > 0);\n\nCREATE AGGREGATE a (int) \
                       (sfunc = f, stype = int);\nINSERT INTO t VALUES (1);"
                        .into(),
            },
            DdlFile {
                name: "a.sql".into(),
                text: "-- tables\nCREATE TABLE t (n int REFERENCES u (id));".into(),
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
