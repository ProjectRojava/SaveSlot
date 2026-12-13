use proptest::test_runner::{Config, TestRunner};
use saveslot_core::EngineKind;
use saveslot_model::DatabaseModel;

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
            // The same script read twice must agree too: the reader is deterministic.
            for data in [DataStyle::None, DataStyle::Insert] {
                let script = script_of(engine, &model, data);
                let read = read_ddl(engine, &model.name, None, &[file(&script)]);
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
