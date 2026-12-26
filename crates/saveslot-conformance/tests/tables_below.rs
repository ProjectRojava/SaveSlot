//! Tables below a PostgreSQL table that a comparison of one schema does not hold (ADR-098):
//! partitions in another schema, which go with their parent and are named, and tables that inherit
//! (`INHERITS`), which keep a column the parent loses.

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::{EngineKind, ExecOptions, StatementOutcome};
use saveslot_model::{DatabaseModel, Level, SchemaModel, TableLink};
use saveslot_pg::SessionHandle;
use saveslot_schema::{DdlOptions, DiffOptions, Migration, Side, describe_change, diff};

/// Two schemas of one test, dropped with it.
struct Schemas {
    target: Target,
    session: SessionHandle,
    main: String,
    other: String,
}

impl Drop for Schemas {
    fn drop(&mut self) {
        let sql = self.drop_sql();
        let _ = exec(&self.session, &sql);
    }
}

impl Schemas {
    /// `None` when there is no PostgreSQL server.
    fn new(name: &str) -> Option<Self> {
        let target = { targets().into_iter() }.find(|t| t.engine == EngineKind::Postgres)?;
        let main = format!("phase17_below_{name}_{}", std::process::id());
        Some(Self {
            session: target.connect(),
            other: format!("{main}_other"),
            target,
            main,
        })
    }

    fn drop_sql(&self) -> String {
        let Self { main, other, .. } = self;
        format!("DROP SCHEMA IF EXISTS {main}, {other} CASCADE")
    }

    /// Runs `sql`, where `@` is the other schema, in the first one.
    fn run(&self, sql: &str) {
        let sql = sql.replace('@', &self.other);
        ok(&self.target, &exec(&self.session, &sql), &sql);
    }

    /// Both schemas made anew, with `side` in them.
    fn make(&self, side: &[&str]) -> DatabaseModel {
        self.run(&self.drop_sql());
        self.run(&format!("CREATE SCHEMA {}", self.main));
        self.run("CREATE SCHEMA @");
        self.run(&format!("SET search_path TO {}", self.main));
        side.iter().for_each(|sql| self.run(sql));
        self.read()
    }

    fn schema(&self) -> SchemaModel {
        let read = self
            .session
            .introspect_schema(&self.main, Level::Sources, 1);
        block_on(read).expect("introspect")
    }

    /// The first schema only, as the compare tab reads it.
    fn read(&self) -> DatabaseModel {
        DatabaseModel {
            name: self.target.database().to_owned(),
            schemas: vec![self.schema()],
            shared: Vec::new(),
        }
    }

    /// Runs the script of the changes called `ticks`, with what they need, and gives their
    /// warnings.
    fn migrate(
        &self,
        (left, right): (&DatabaseModel, &DatabaseModel),
        ticks: &[&str],
    ) -> Vec<String> {
        let engine = EngineKind::Postgres;
        let (left, right) = (
            Side {
                model: left,
                engine,
            },
            Side {
                model: right,
                engine,
            },
        );
        let changes = diff(left, right, &DiffOptions::default()).expect("comparable");
        let mut m = Migration::new(changes);
        (0..m.changes().len()).for_each(|i| m.set(i, false));
        let mut warnings = Vec::new();
        for tick in ticks {
            let at = m.changes().iter().position(|c| describe_change(c) == *tick);
            let at = at.unwrap_or_else(|| panic!("no row {tick}"));
            m.set(at, true);
            let warning = m.changes()[at].destructive.clone().unwrap_or_default();
            warnings.push(warning.replace(&self.other, "@"));
        }
        let script = m.script(left, right, &DdlOptions::default());
        block_on(self.session.run_schema(script.expect("a script"))).expect("it runs");
        warnings
    }

    /// The first value of a query.
    fn value(&self, sql: &str) -> Option<String> {
        let sql = sql.replace('@', &self.other);
        let ran = block_on(self.session.execute(&sql, ExecOptions::default()));
        match ran.expect("open").outcome {
            StatementOutcome::Rows(r) => r.rows.first()?.first()?.as_str().map(str::to_owned),
            other => panic!("{sql}: {other:?}"),
        }
    }

    /// The links with the names of the schemas as `main` and `other`.
    fn links(&self) -> Vec<(String, String)> {
        let of = |(schema, table): &(String, String)| {
            let schema = if *schema == self.main {
                "main"
            } else {
                "other"
            };
            format!("{schema}.{table}")
        };
        let below = self.schema().below.expect("read from the catalog");
        below
            .iter()
            .map(|TableLink { parent, child }| (of(parent), of(child)))
            .collect()
    }
}

const PARTITIONED: [&str; 5] = [
    "CREATE TABLE p (a int, b text) PARTITION BY LIST (a)",
    "CREATE TABLE @.x PARTITION OF p FOR VALUES IN (1)",
    "CREATE TABLE @.m PARTITION OF p FOR VALUES IN (2) PARTITION BY LIST (a)",
    "CREATE TABLE @.y PARTITION OF @.m FOR VALUES IN (2)",
    "INSERT INTO p VALUES (1, 'one'), (2, 'two')",
];

#[test]
fn a_dropped_partitioned_table_names_its_partitions_in_another_schema() {
    let Some(s) = Schemas::new("drop") else {
        return;
    };
    let right = s.make(&[]);
    let left = s.make(&PARTITIONED);
    let warnings = s.migrate((&left, &right), &["Drop partitioned table p"]);
    assert_eq!(
        warnings,
        ["the table and all its rows are deleted, with its partitions @.m, @.x and @.y"]
    );
    // The warning says what the server does.
    for table in ["@.x", "@.m", "@.y"] {
        assert_eq!(
            s.value(&format!("SELECT to_regclass('{table}')::text")),
            None
        );
    }
}

#[test]
fn a_dropped_column_names_the_partitions_in_another_schema_that_lose_it() {
    let Some(s) = Schemas::new("column") else {
        return;
    };
    let right = s.make(&["CREATE TABLE p (a int) PARTITION BY LIST (a)"]);
    let left = s.make(&PARTITIONED);
    let drop = "Change partitioned table p: drop column b";
    assert_eq!(
        s.migrate((&left, &right), &[drop]),
        ["column b and its data are deleted, also in @.m, @.x and @.y"]
    );
    let columns = "SELECT count(*)::text FROM pg_attribute WHERE attname = 'b' AND attrelid IN \
                   ('@.x'::regclass, '@.m'::regclass, '@.y'::regclass)";
    assert_eq!(s.value(columns).as_deref(), Some("0"));
    assert_eq!(
        s.value("SELECT count(*)::text FROM p").as_deref(),
        Some("2")
    );
}

#[test]
fn a_column_a_parent_loses_stays_with_its_values_in_the_tables_that_inherit() {
    let Some(s) = Schemas::new("inherits") else {
        return;
    };
    // By name, the child in the same schema comes before its parent.
    let from = [
        "CREATE TABLE t (a int, b text)",
        "CREATE TABLE @.c () INHERITS (t)",
        "CREATE TABLE @.grandchild () INHERITS (@.c)",
        "CREATE TABLE child () INHERITS (t)",
        "INSERT INTO t VALUES (0, 'parent')",
        "INSERT INTO @.c VALUES (1, 'other')",
        "INSERT INTO @.grandchild VALUES (2, 'below')",
        "INSERT INTO child VALUES (3, 'same')",
    ];
    let right = s.make(&[
        "CREATE TABLE t (a int)",
        "CREATE TABLE child () INHERITS (t)",
    ]);
    let drop = "Change table t: drop column b";
    let of_child = "Change table child: drop column b";
    let warning = "column b and its data are deleted; @.c and @.grandchild keep their own";
    for ticks in [&[drop][..], &[drop, of_child], &[of_child]] {
        let left = s.make(&from);
        let warnings = s.migrate((&left, &right), ticks);
        if ticks[0] == drop {
            assert_eq!(warnings[0], warning);
        }
        let kept = |table: &str| s.value(&format!("SELECT b FROM ONLY {table}"));
        assert_eq!(kept("@.c").as_deref(), Some("other"), "{ticks:?}");
        assert_eq!(kept("@.grandchild").as_deref(), Some("below"), "{ticks:?}");
        let has = |table: &str| {
            let sql = "SELECT count(*)::text FROM pg_attribute WHERE NOT attisdropped \
                       AND attname = 'b' AND attrelid = ";
            s.value(&format!("{sql}'{table}'::regclass"))
        };
        assert_eq!(has("t").as_deref(), Some("0"), "{ticks:?}");
        if ticks == [drop] {
            assert_eq!(kept("child").as_deref(), Some("same"), "it was not ticked");
        } else {
            assert_eq!(has("child").as_deref(), Some("0"), "{ticks:?}");
        }
    }
}

#[test]
fn what_is_below_a_table_is_read_across_schemas_and_changes_the_fingerprint() {
    let Some(s) = Schemas::new("links") else {
        return;
    };
    s.make(&[
        "CREATE TABLE p (a int, b text) PARTITION BY LIST (a)",
        "CREATE TABLE here PARTITION OF p FOR VALUES IN (1)",
        "CREATE TABLE one (a int)",
        "CREATE TABLE two (a int)",
        "CREATE TABLE @.both () INHERITS (one, two)",
        "CREATE TABLE @.x (a int, b text)",
        "CREATE INDEX ON p (a)",
    ]);
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    let mut wanted = vec![
        pair("main.one", "other.both"),
        pair("main.p", "main.here"),
        pair("main.two", "other.both"),
    ];
    assert_eq!(s.links(), wanted);
    let mut before = s.schema().fingerprint;
    let mut step = |sql: &str, wanted: &[(String, String)]| {
        s.run(sql);
        assert_eq!(s.links(), wanted, "{sql}");
        let now = s.schema().fingerprint;
        assert_ne!(before, now, "{sql}");
        before = now;
    };
    wanted.insert(2, pair("main.p", "other.x"));
    step(
        "ALTER TABLE p ATTACH PARTITION @.x FOR VALUES IN (2)",
        &wanted,
    );
    wanted[2] = pair("main.p", "other.z");
    step("ALTER TABLE @.x RENAME TO z", &wanted);
    wanted.remove(2);
    step("ALTER TABLE p DETACH PARTITION @.z", &wanted);
    wanted.pop();
    step("ALTER TABLE @.both NO INHERIT two", &wanted);
}
