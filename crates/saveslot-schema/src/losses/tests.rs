//! The net by itself: changes are taken from a comparison by their words, without what they need
//! or belong with, as if every dependency were missing.

use super::*;
use crate::{DdlFile, DiffOptions, diff, read_ddl};

const POSTGRES: EngineKind = EngineKind::Postgres;

fn model(engine: EngineKind, sql: &str) -> DatabaseModel {
    let file = DdlFile {
        name: "t.sql".into(),
        text: sql.to_owned(),
    };
    let schema = engine.is_mysql_family().then_some("db");
    let read = read_ddl(engine, "db", schema, &[file]);
    assert_eq!(read.reports, [], "{sql}");
    read.model
}

fn says_of(
    engine: EngineKind,
    (left, right): (&DatabaseModel, &DatabaseModel),
    ticks: &[&str],
    options: &DdlOptions,
) -> String {
    let side = |model| Side { model, engine };
    let mut rows = diff(side(left), side(right), &DiffOptions::default()).expect("comparable");
    for row in &mut rows {
        row.depends_on.clear();
        row.together.clear();
    }
    let words: Vec<String> = rows.iter().map(describe).collect();
    for tick in ticks {
        assert!(words.iter().any(|w| w == tick), "{tick} in {words:#?}");
    }
    let mut ticked = rows.clone();
    ticked.retain(|c| ticks.contains(&describe(c).as_str()));
    match check(&rows, &ticked, side(left), side(right), options) {
        Ok(()) => String::new(),
        Err(e) => e.to_string(),
    }
}

/// What the net says when just `ticks` are ticked; empty when nothing is lost.
fn says(engine: EngineKind, from: &str, to: &str, ticks: &[&str]) -> String {
    let (left, right) = (model(engine, from), model(engine, to));
    says_of(engine, (&left, &right), ticks, &DdlOptions::default())
}

const MOVED: [&str; 2] = [
    "CREATE TABLE p1 (a int) PARTITION BY LIST (a); CREATE TABLE x PARTITION OF p1 FOR VALUES IN (1);",
    "CREATE TABLE p2 (a int) PARTITION BY LIST (a); CREATE TABLE x PARTITION OF p2 FOR VALUES IN (1);",
];

#[test]
fn a_dropped_table_does_not_take_a_partition_that_stays() {
    let [from, to] = MOVED;
    let drop = "Drop partitioned table p1";
    let text = "public.x: \"Drop partitioned table p1\" would also delete table x and all its \
                rows. Also tick \"Change table x: detach from its parent\", or untick \"Drop \
                partitioned table p1\".";
    assert_eq!(says(POSTGRES, from, to, &[drop]), text);
    let plain = "CREATE TABLE x (a int);";
    assert_eq!(says(POSTGRES, from, plain, &[drop]), text);
    let detach = "Change table x: detach from its parent";
    assert_eq!(says(POSTGRES, from, to, &[detach, drop]), "");
    assert_eq!(says(POSTGRES, from, plain, &[detach, drop]), "");
}

#[test]
fn a_partition_that_is_not_ticked_is_named_and_one_that_is_goes_with_its_parent() {
    let from = MOVED[0];
    let to = "CREATE TABLE other (a int);";
    let drop = "Drop partitioned table p1";
    assert_eq!(
        says(POSTGRES, from, to, &[drop]),
        "public.x: \"Drop partitioned table p1\" would also delete table x and all its rows. \
         Also tick \"Drop table x\", or untick \"Drop partitioned table p1\"."
    );
    assert_eq!(says(POSTGRES, from, to, &["Drop table x", drop]), "");
}

#[test]
fn a_partition_of_a_partition_goes_along_too() {
    let from = "CREATE TABLE p1 (a int) PARTITION BY LIST (a);
                CREATE TABLE m PARTITION OF p1 FOR VALUES IN (1) PARTITION BY LIST (a);
                CREATE TABLE x PARTITION OF m FOR VALUES IN (1);";
    let to = "CREATE TABLE x (a int);";
    let ticks = ["Drop partitioned table p1", "Drop partitioned table m"];
    let text = says(POSTGRES, from, to, &ticks);
    assert!(
        text.contains("would also delete table x and all its rows"),
        "{text}"
    );
}

#[test]
fn a_column_of_the_old_parent_is_not_taken_from_a_partition_that_moves() {
    let from = "CREATE TABLE p1 (a int, b int) PARTITION BY LIST (a);
                CREATE TABLE x PARTITION OF p1 FOR VALUES IN (1);";
    let drop = "Change partitioned table p1: drop column b";
    let p1 = "CREATE TABLE p1 (a int) PARTITION BY LIST (a);";
    let to = format!("{p1} CREATE TABLE x (a int, b int);");
    assert_eq!(
        says(POSTGRES, from, &to, &[drop]),
        "public.x: \"Change partitioned table p1: drop column b\" would also delete column b and \
         its data. Also tick \"Change table x: detach from its parent\", or untick \"Change \
         partitioned table p1: drop column b\"."
    );
    let stays = format!("{p1} CREATE TABLE x PARTITION OF p1 FOR VALUES IN (1);");
    assert_eq!(says(POSTGRES, from, &stays, &[drop]), "");
}

#[test]
fn a_dropped_column_takes_the_constraints_and_indexes_on_it() {
    let from =
        "CREATE TABLE t (a int, c int, CONSTRAINT k CHECK (a < c)); CREATE INDEX i ON t (c);";
    let to = "CREATE TABLE t (a int, d int, CONSTRAINT k CHECK (a < d));";
    let drop = "Change table t: drop column c";
    for (engine, name) in [
        (EngineKind::Sqlite, "main.t"),
        (POSTGRES, "public.t"),
        (EngineKind::Cockroach, "public.t"),
        (EngineKind::MySql, "db.t"),
        (EngineKind::MariaDb, "db.t"),
    ] {
        assert_eq!(
            says(engine, from, to, &[drop]),
            format!(
                "{name}: \"{drop}\" would also delete constraint k. Also tick \"Change table t: \
                 add constraint k\", or untick \"{drop}\"."
            )
        );
        let both = [
            "Change table t: drop constraint k",
            "Change table t: add constraint k",
            drop,
        ];
        assert_eq!(
            says(engine, from, to, &both),
            format!(
                "{name}: \"{drop}\" would also delete index i. Also tick \"Change table t: drop \
                 index i\", or untick \"{drop}\"."
            )
        );
        let index = "Change table t: drop index i";
        assert_eq!(says(engine, from, to, &[both[0], both[1], index, drop]), "");
    }
}

#[test]
fn a_sequence_that_stays_is_released_before_its_column_or_table_goes() {
    let from = "CREATE TABLE t (a int, c int); CREATE SEQUENCE q OWNED BY t.c;";
    let release = "Change sequence q: release from its column";
    for (to, drop) in [
        (
            "CREATE TABLE t (a int); CREATE SEQUENCE q;",
            "Change table t: drop column c",
        ),
        ("CREATE SEQUENCE q;", "Drop table t"),
    ] {
        for engine in [POSTGRES, EngineKind::Cockroach] {
            assert_eq!(
                says(engine, from, to, &[drop]),
                format!(
                    "public.q: \"{drop}\" would also delete sequence q and its current value. \
                     Also tick \"{release}\", or untick \"{drop}\"."
                )
            );
            assert_eq!(says(engine, from, to, &[release, drop]), "");
        }
    }
    // With nothing of it on the other side it goes with its column, as that says.
    let to = "CREATE TABLE t (a int);";
    assert_eq!(
        says(POSTGRES, from, to, &["Change table t: drop column c"]),
        ""
    );
}

#[test]
fn what_was_on_a_table_that_is_made_again_comes_back() {
    let rest =
        "CREATE FUNCTION f() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN new; END $$;
                CREATE TRIGGER r AFTER INSERT ON t FOR EACH ROW EXECUTE FUNCTION f();";
    let side = |scheme: &str| {
        format!(
            "CREATE TABLE p (id int PRIMARY KEY);
             CREATE TABLE t (a int, CONSTRAINT k FOREIGN KEY (a) REFERENCES p (id)) {scheme}; {rest}"
        )
    };
    let (from, to) = (side(""), side("PARTITION BY LIST (a)"));
    let drop = "Drop table t";
    let made = [drop, "Create partitioned table t"];
    let trigger = ["Drop trigger r", "Create trigger r"];
    let key = "Change partitioned table t: add constraint k";
    assert_eq!(
        says(POSTGRES, &from, &to, &[drop, trigger[0], trigger[1]]),
        "public.t: \"Drop table t\" would also delete table t and all its rows. Also tick \"Create \
         partitioned table t\", or untick \"Drop table t\"."
    );
    assert_eq!(
        says(POSTGRES, &from, &to, &[made[0], made[1], key]),
        "public.r: \"Drop table t\" would also delete trigger r. Also tick \"Create trigger r\", or \
         untick \"Drop table t\"."
    );
    assert_eq!(
        says(
            POSTGRES,
            &from,
            &to,
            &[made[0], made[1], trigger[0], trigger[1]]
        ),
        format!(
            "public.t: \"Drop table t\" would also delete constraint k. Also tick \"{key}\", or \
             untick \"Drop table t\"."
        )
    );
    let all = [made[0], made[1], trigger[0], trigger[1], key];
    assert_eq!(says(POSTGRES, &from, &to, &all), "");
}

#[test]
fn half_of_a_replacement_is_a_loss_under_any_name() {
    let table = |constraint: &str| format!("CREATE TABLE t (a int, b int, {constraint});");
    for (old, new) in [
        ("CONSTRAINT k CHECK (a > 0)", "CONSTRAINT k CHECK (a > 1)"),
        (
            "CONSTRAINT old CHECK (a > 0)",
            "CONSTRAINT new CHECK (a > 0)",
        ),
        (
            "CONSTRAINT old PRIMARY KEY (a)",
            "CONSTRAINT new PRIMARY KEY (b)",
        ),
        ("CONSTRAINT old UNIQUE (a)", "CONSTRAINT new UNIQUE (a)"),
    ] {
        let (from, to) = (table(old), table(new));
        let (left, right) = (model(POSTGRES, &from), model(POSTGRES, &to));
        let names = |sql: &str| sql.split(' ').nth(1).map(str::to_owned).unwrap_or_default();
        let drop = format!("Change table t: drop constraint {}", names(old));
        let add = format!("Change table t: add constraint {}", names(new));
        let options = DdlOptions::default();
        let text = says_of(POSTGRES, (&left, &right), &[&drop], &options);
        assert!(text.contains(&format!("Also tick \"{add}\"")), "{text}");
        assert_eq!(
            says_of(POSTGRES, (&left, &right), &[&drop, &add], &options),
            ""
        );
    }
    // Nothing on the other side does what this one did.
    let (from, to) = (
        table("CONSTRAINT old CHECK (a > 0)"),
        table("CONSTRAINT new CHECK (b > 0)"),
    );
    assert_eq!(
        says(
            POSTGRES,
            &from,
            &to,
            &["Change table t: drop constraint old"]
        ),
        ""
    );
}

#[test]
fn cockroach_takes_the_foreign_keys_that_point_at_a_dropped_unique_index() {
    let side = |columns: &str| {
        format!(
            "CREATE TABLE p (id int NOT NULL, b int); CREATE UNIQUE INDEX u ON p ({columns});
             CREATE TABLE t (a int, CONSTRAINT f FOREIGN KEY (a) REFERENCES p (id));"
        )
    };
    let (from, to) = (side("id"), side("id DESC"));
    let index = [
        "Change table p: drop index u",
        "Change table p: add index u",
    ];
    let text = says(EngineKind::Cockroach, &from, &to, &index);
    assert_eq!(
        text,
        "public.t: \"Change table p: drop index u\" would also delete constraint f. Also tick \
         \"Change table t: add constraint f\", or untick \"Change table p: drop index u\"."
    );
    // PostgreSQL refuses to drop the index instead.
    assert_eq!(says(POSTGRES, &from, &to, &index), "");
}

#[test]
fn a_dropped_mysql_database_takes_all_that_is_in_it() {
    let mut left = model(EngineKind::MySql, "CREATE TABLE t (a int);");
    let right = left.clone();
    let mut other = left.schemas[0].clone();
    other.name = "old".into();
    left.schemas.push(other);
    let says = |ticks: &[&str]| {
        says_of(
            EngineKind::MySql,
            (&left, &right),
            ticks,
            &DdlOptions::default(),
        )
    };
    let text = says(&["Drop schema old"]);
    assert!(
        text.starts_with("old.t: \"Drop schema old\" would also delete table t"),
        "{text}"
    );
    assert!(text.contains("Also tick \"Drop table t\""), "{text}");
    assert_eq!(says(&["Drop schema old", "Drop table t"]), "");
}

#[test]
fn cascade_takes_what_reads_or_points_at_what_is_dropped() {
    let from = "CREATE TYPE k AS ENUM ('a'); CREATE TABLE p (id int PRIMARY KEY);
                CREATE TABLE t (a int, e k, CONSTRAINT f FOREIGN KEY (a) REFERENCES p (id));
                CREATE VIEW v AS SELECT id FROM p; CREATE VIEW w AS SELECT id FROM v;";
    let to = "CREATE TABLE t (a int, e text);";
    let (left, right) = (model(POSTGRES, from), model(POSTGRES, to));
    let says = |ticks: &[&str], cascade: bool| {
        let options = DdlOptions {
            cascade,
            ..DdlOptions::default()
        };
        says_of(POSTGRES, (&left, &right), ticks, &options)
    };
    let text = says(&["Drop table p"], true);
    assert!(
        text.starts_with("public.v: \"Drop table p\" would also delete view v."),
        "{text}"
    );
    let views = ["Drop table p", "Drop view v", "Drop view w"];
    let text = says(&views, true);
    assert!(text.contains("would also delete constraint f."), "{text}");
    let text = says(&["Drop type k"], true);
    assert!(
        text.contains("would also delete column e and its data."),
        "{text}"
    );
    // Without it the server refuses.
    assert_eq!(says(&["Drop table p"], false), "");
    assert_eq!(says(&["Drop type k"], false), "");
}
