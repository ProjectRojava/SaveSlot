//! The gate set (ADR-073): hundreds of realistic statements, each with the findings it must
//! produce written next to it. An inspection is not on by default until the whole set passes:
//! no finding that is not expected, and none missing.
//!
//! The set is generated from templates over the model of `tests::model`, so it grows by adding
//! a template, and a failure names the statement.

use std::collections::BTreeSet;

use super::tests::analyse;
use super::*;

/// A table of the model with the columns the templates need.
struct T {
    name: &'static str,
    int: &'static str,
    text: &'static str,
}

const TABLES: &[T] = &[
    T {
        name: "users",
        int: "id",
        text: "email",
    },
    T {
        name: "orders",
        int: "user_id",
        text: "status",
    },
    T {
        name: "order_items",
        int: "quantity",
        text: "sku",
    },
    T {
        name: "audit.log",
        int: "id",
        text: "message",
    },
];

const CLEAN: &[&str] = &[
    "SELECT {a}.{int} FROM {t} {a} WHERE {a}.{int} = {n}",
    "SELECT {a}.{text} FROM {t} {a} WHERE {a}.{text} = '{s}'",
    "SELECT count(*) FROM {t}",
    "SELECT {text}, count(*) FROM {t} GROUP BY {text}",
    "SELECT {a}.{int}, {a}.{text} FROM {t} {a} ORDER BY {a}.{int} LIMIT 10",
    "WITH w AS (SELECT {int}, {text} FROM {t}) SELECT * FROM w WHERE {int} > {n}",
    "UPDATE {t} SET {text} = '{s}' WHERE {int} = {n}",
    "DELETE FROM {t} WHERE {int} = {n}",
    "INSERT INTO {t} ({text}) VALUES ('{s}')",
    "SELECT {text} FROM {t} WHERE {int} IN (SELECT {int} FROM {t} WHERE {text} IS NOT NULL)",
    "SELECT x.{int}, y.{text} FROM {t} x JOIN {t} y ON y.{int} = x.{int}",
    "SELECT {text} FROM {t} WHERE {text} IS NULL OR {int} = {n}",
    "SELECT max({int}), min({int}) FROM {t}",
    "SELECT y.{int} FROM {t} y WHERE EXISTS (SELECT 1 FROM {t} z WHERE z.{int} = y.{int})",
    "SELECT {text} || '-' || {text} FROM {t} ORDER BY 1",
    "SELECT {int} FROM {t} UNION SELECT {int} FROM {t}",
    "SELECT coalesce({text}, 'n/a') FROM {t}",
    "CREATE VIEW v_{n} AS SELECT {int}, {text} FROM {t}",
    "SELECT count(*) FROM {t} WHERE {int} BETWEEN {n} AND 5000",
    "SELECT {a}.{int} FROM {t} {a} LEFT JOIN {t} b ON b.{int} = {a}.{int} WHERE b.{int} IS NULL",
    "SELECT * FROM {t} WHERE {int} > {n} ORDER BY {int} DESC LIMIT 5 OFFSET 10",
    "SELECT {a}.{text}, count(*) FROM {t} {a} GROUP BY {a}.{text} HAVING count(*) > {n}",
    "BEGIN; UPDATE {t} SET {text} = lower({text}) WHERE {int} = {n}; COMMIT",
    "SELECT lower({text}) FROM {t}",
    "SELECT {int} FROM {t} WHERE {text} LIKE 'a%'",
    "-- saveslot:ignore delete-without-where\nDELETE FROM {t}",
    "-- cleanup {n}\nDELETE FROM {t} WHERE {int} < {n};\nSELECT count(*) FROM {t}",
    "SELECT * FROM {t}",
    "SELECT {int}, {text} FROM {t} WHERE {int} <> {n} AND {text} <> '{s}'",
    "SELECT {int} FROM {t} ORDER BY {int} LIMIT 1",
    "SELECT * FROM (SELECT {int} FROM {t} ORDER BY {int} LIMIT 3) d",
    "EXPLAIN SELECT {int} FROM {t}",
    "SELECT {a}.{int} FROM {t} {a}, {t} b WHERE {a}.{int} = b.{int}",
    "SELECT DISTINCT {text} FROM {t} ORDER BY {text}",
    "SELECT {int} FROM {t} WHERE {int} = ANY(ARRAY[1, 2, {n}])",
    "SELECT {int}, row_number() OVER (ORDER BY {int}) FROM {t}",
    "SELECT array_agg({text} ORDER BY {text}) FROM {t}",
    "TRUNCATE {t}",
    "ANALYZE {t}",
];

/// (statement, findings it must produce)
const DEFECTS: &[(&str, &[&str])] = &[
    ("DELETE FROM {t}", &["delete-without-where"]),
    ("UPDATE {t} SET {text} = '{s}'", &["delete-without-where"]),
    ("DELETE FROM {t} WHERE 1 = 1", &["delete-without-where"]),
    (
        "SELECT * FROM {t} WHERE {text} = NULL",
        &["null-comparison"],
    ),
    (
        "SELECT * FROM {t} WHERE {text} <> NULL",
        &["null-comparison"],
    ),
    (
        "WITH w AS (SELECT 1) SELECT {int} FROM {t}",
        &["unused-cte"],
    ),
    ("SELECT {int} FROM {t} z", &["unused-alias"]),
    (
        "SELECT * FROM (SELECT {int} FROM {t} ORDER BY {int}) d",
        &["order-by-in-subquery"],
    ),
    (
        "SELECT a.{int} FROM {t} a, {t} b WHERE a.{int} = {n}",
        &["implicit-cross-join", "unused-alias"],
    ),
    (
        "SELECT {int}, {text}, count(*) FROM {t} GROUP BY {text}",
        &["group-by-missing"],
    ),
    ("SELECT * FROM {t} WHERE {text} = {n}", &["type-mismatch"]),
    (
        "CREATE VIEW v AS SELECT * FROM {t}",
        &["select-star-in-view"],
    ),
];

/// Defects that only make sense on one table.
const SPECIFIC: &[(&str, &[&str])] = &[
    (
        "SELECT * FROM users WHERE id NOT IN (SELECT user_id FROM orders)",
        &["not-in-nullable"],
    ),
    (
        "SELECT * FROM users WHERE lower(email) = 'a'",
        &["non-sargable"],
    ),
    (
        "SELECT * FROM orders WHERE user_id::text = '5'",
        &["non-sargable"],
    ),
    ("SELECT * FROM orders WHERE lower(status) = 'paid'", &[]),
    (
        "SELECT * FROM users WHERE id NOT IN (SELECT id FROM orders)",
        &[],
    ),
    (
        "SELECT u.id, u.email, count(o.id) FROM users u JOIN orders o ON o.user_id = u.id GROUP BY u.id",
        &[],
    ),
    (
        "SELECT u.id, u.email, count(o.id) FROM users u JOIN orders o ON o.user_id = u.id GROUP BY u.email",
        &["group-by-missing"],
    ),
];

fn fill(template: &str, t: &T, n: u32, s: &str) -> String {
    template
        .replace("{t}", t.name)
        .replace("{int}", t.int)
        .replace("{text}", t.text)
        .replace("{a}", "a")
        .replace("{n}", &n.to_string())
        .replace("{s}", s)
}

fn cases() -> Vec<(String, BTreeSet<&'static str>)> {
    let variants = [(1, "a"), (42, "paid"), (1000, "x y")];
    let mut out = Vec::new();
    for t in TABLES {
        for (n, s) in variants {
            for template in CLEAN {
                out.push((fill(template, t, n, s), BTreeSet::new()));
            }
            for (template, expect) in DEFECTS {
                out.push((fill(template, t, n, s), expect.iter().copied().collect()));
            }
        }
    }
    for (sql, expect) in SPECIFIC {
        out.push(((*sql).to_owned(), expect.iter().copied().collect()));
    }
    out
}

#[test]
fn the_gate_set_has_no_surprises() {
    let all = registry()
        .iter()
        .fold(InspectionProfile::default(), |p, i| {
            p.with(i.id(), Setting::Level(i.default_severity()))
        });
    let cases = cases();
    assert!(
        cases.len() >= 500,
        "the gate set shrank to {} statements",
        cases.len()
    );
    // A set that expects nothing would pass for any implementation.
    assert!(cases.iter().filter(|c| !c.1.is_empty()).count() > 100);
    let mut wrong = Vec::new();
    for (sql, expect) in &cases {
        let found: BTreeSet<&str> = inspect(&analyse(sql, Some((18, 0)), false), &all)
            .iter()
            .map(|f| f.inspection)
            .collect();
        if found != *expect {
            wrong.push(format!("{sql:?}: expected {expect:?}, found {found:?}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} statements:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}
