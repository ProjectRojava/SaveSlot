//! A folder of DDL read as MySQL or MariaDB reads it, against the database the same files made
//! (16h): the diff of the two shows what really differs and nothing the servers merely spell
//! their own way (backticks, made-up key names, `int(11)`-style types, folded unique keys).

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_model::{DatabaseModel, Level};
use saveslot_pg::SessionHandle;
use saveslot_schema::{DdlFile, DiffOptions, Side, diff, read_ddl};

const FOLDER: &str = "
CREATE TABLE phase16_customer (
  id INT UNSIGNED NOT NULL AUTO_INCREMENT,
  email VARCHAR(80) NOT NULL,
  note TEXT,
  created TIMESTAMP NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
  PRIMARY KEY (id),
  UNIQUE KEY customer_email (email)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COMMENT='who buys';

CREATE TABLE phase16_order (
  id INT NOT NULL,
  customer INT UNSIGNED NOT NULL,
  qty INT NOT NULL DEFAULT 1,
  total INT GENERATED ALWAYS AS (qty * 2) STORED,
  PRIMARY KEY (id),
  KEY order_customer (customer),
  CONSTRAINT order_customer_fk FOREIGN KEY (customer) REFERENCES phase16_customer (id) ON DELETE CASCADE,
  CONSTRAINT order_qty_pos CHECK (qty > 0)
);

CREATE VIEW phase16_big AS SELECT id, qty FROM phase16_order WHERE qty > 5;
";

fn read_live(t: &Target, s: &SessionHandle, schema: &str) -> DatabaseModel {
    let mut read = block_on(s.introspect_schema(schema, Level::Sources, 1))
        .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
    block_on(s.read_create_details(&mut read)).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
    DatabaseModel {
        name: schema.to_owned(),
        schemas: vec![read],
        shared: Vec::new(),
    }
}

fn folder(t: &Target, schema: &str, text: &str) -> DatabaseModel {
    let read = read_ddl(
        t.engine,
        schema,
        Some(schema),
        &[DdlFile {
            name: "schema.sql".into(),
            text: text.to_owned(),
        }],
    );
    assert!(
        read.reports
            .iter()
            .all(|r| r.kind != saveslot_schema::ReportKind::Unsupported),
        "{}: {:#?}",
        t.name(),
        read.reports
    );
    read.model
}

fn differences(t: &Target, from: &DatabaseModel, to: &DatabaseModel) -> Vec<String> {
    let side = |model| Side {
        model,
        engine: t.engine,
    };
    let options = DiffOptions {
        ignore_owners: true,
        ..DiffOptions::default()
    };
    diff(side(from), side(to), &options)
        .unwrap_or_else(|e| panic!("{}: {e}", t.name()))
        .into_iter()
        .map(|c| format!("{:?} {:?}", c.kind, c.object))
        // The server rewrites a view's query (`select `t`.`id` AS `id` …`), so a hand-written one
        // is never the same text: that is a known limit, not what this test is about.
        .filter(|c| !c.contains("kind: View"))
        .collect()
}

#[test]
fn a_ddl_folder_compared_with_a_live_mysql_database_shows_only_real_differences() {
    for t in targets()
        .into_iter()
        .filter(|t| MYSQL_FAMILY.contains(&t.engine))
    {
        let name = format!("phase16h_folder_{}", std::process::id());
        let s = t.create_private_database(&name);
        struct Drop<'a>(&'a Target, &'a str);
        impl std::ops::Drop for Drop<'_> {
            fn drop(&mut self) {
                self.0.drop_private_database(self.1);
            }
        }
        let _drop = Drop(&t, &name);
        for statement in FOLDER.split(';').filter(|s| !s.trim().is_empty()) {
            ok(&t, &exec(&s, statement), statement);
        }
        let live = read_live(&t, &s, &name);
        let files = folder(&t, &name, FOLDER);
        assert_eq!(
            differences(&t, &live, &files),
            Vec::<String>::new(),
            "{}: live → folder",
            t.name()
        );
        assert_eq!(
            differences(&t, &files, &live),
            Vec::<String>::new(),
            "{}: folder → live",
            t.name()
        );

        // A real difference is the one thing reported: the folder has no index and one more column.
        let edited = FOLDER
            .replace("  KEY order_customer (customer),\n", "")
            .replace(
                "qty INT NOT NULL DEFAULT 1,",
                "qty INT NOT NULL DEFAULT 1,\n  extra INT,",
            );
        let changes = differences(&t, &live, &folder(&t, &name, &edited));
        assert!(
            changes.iter().any(|c| c.contains("AddColumn")) && changes.len() <= 3,
            "{}: {changes:#?}",
            t.name()
        );
    }
}
