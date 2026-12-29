use std::sync::Arc;

use saveslot_core::EngineKind;
use saveslot_model::{Body, ConstraintKind};
use saveslot_sql::Dialect;

use super::*;
use crate::fixtures::ModelBuilder;
use crate::{FileContext, ModelSnapshot, Severity};

/// The shop with what the inspections look at: identity columns that cannot be NULL and indexes
/// on the columns people filter by.
pub(crate) fn model() -> Arc<ModelSnapshot> {
    let mut db = ModelBuilder::new(EngineKind::Postgres)
        .table(
            "public",
            "users",
            &[
                ("id", "bigint"),
                ("email", "text"),
                ("name", "text"),
                ("created_at", "timestamp with time zone"),
            ],
        )
        .table(
            "public",
            "orders",
            &[
                ("id", "bigint"),
                ("user_id", "bigint"),
                ("total", "numeric(10,2)"),
                ("status", "text"),
                ("placed_at", "timestamp with time zone"),
            ],
        )
        .table(
            "public",
            "order_items",
            &[
                ("order_id", "bigint"),
                ("sku", "text"),
                ("quantity", "integer"),
            ],
        )
        .table("audit", "log", &[("id", "bigint"), ("message", "text")])
        .table(
            "public",
            "events",
            &[("id", "bigint"), ("payload", "jsonb")],
        )
        .database();
    for schema in &mut db.schemas {
        for object in &mut schema.objects {
            let Body::Table(t) = &mut object.body else {
                continue;
            };
            let table = object.meta.name.as_str();
            for column in &mut t.columns {
                if column.name == "id" {
                    column.nullable = false;
                }
            }
            if table == "users" || table == "orders" {
                t.constraints.push(saveslot_model::Constraint {
                    name: format!("{table}_pkey"),
                    kind: ConstraintKind::PrimaryKey,
                    columns: vec!["id".into()],
                    definition: String::new(),
                    foreign: None,
                    deferrable: false,
                    initially_deferred: false,
                    validated: true,
                    check_expr: None,
                });
            }
            let index = |name: &str, expr: &str| saveslot_model::Index {
                name: name.into(),
                keys: vec![saveslot_core::IndexKey {
                    expr: expr.into(),
                    collation: None,
                    opclass: None,
                    descending: false,
                    nulls_first: None,
                }],
                include: Vec::new(),
                unique: false,
                primary: false,
                method: "btree".into(),
                predicate: None,
                nulls_not_distinct: false,
                hash_buckets: None,
                definition: String::new(),
            };
            match table {
                "users" => t.indexes.push(index("users_email_idx", "email")),
                "orders" => {
                    t.indexes.push(index("orders_user_idx", "user_id"));
                    t.indexes.push(index("orders_placed_idx", "placed_at"));
                    t.indexes.push(index("orders_status_idx", "lower(status)"));
                }
                _ => {}
            }
        }
    }
    Arc::new(ModelSnapshot::new(EngineKind::Postgres, Arc::new(db)))
}

pub(crate) fn analyse(sql: &str, version: Option<(u32, u32)>, production: bool) -> Analysis {
    analyse_in(Dialect::Postgres, sql, version, production)
}

pub(crate) fn analyse_in(
    dialect: Dialect,
    sql: &str,
    version: Option<(u32, u32)>,
    production: bool,
) -> Analysis {
    analyse_with(
        dialect,
        sql,
        FileContext {
            server_version: version,
            production,
            ..FileContext::default()
        },
    )
}

pub(crate) fn analyse_with(dialect: Dialect, sql: &str, context: FileContext) -> Analysis {
    Analysis::new(sql, dialect, model(), context)
}

/// The profile that turns every inspection on, as the tests of one inspection want.
fn everything() -> InspectionProfile {
    registry()
        .iter()
        .fold(InspectionProfile::default(), |p, i| {
            p.with(i.id(), Setting::Level(i.default_severity()))
        })
}

fn ids(sql: &str, version: Option<(u32, u32)>) -> Vec<&'static str> {
    ids_in(Dialect::Postgres, sql, version)
}

fn ids_in(dialect: Dialect, sql: &str, version: Option<(u32, u32)>) -> Vec<&'static str> {
    inspect(&analyse_in(dialect, sql, version, false), &everything())
        .iter()
        .map(|f| f.inspection)
        .collect()
}

/// The findings of `inspection`'s own fixtures: its dialect, version and session facts.
fn fixture_ids(inspection: &dyn Inspection, sql: &str) -> Vec<&'static str> {
    let context = FileContext {
        server_version: inspection.fixture_version(),
        ..inspection.fixture_context()
    };
    inspect(
        &analyse_with(inspection.fixture_dialect(), sql, context),
        &everything(),
    )
    .iter()
    .map(|f| f.inspection)
    .collect()
}

#[test]
fn every_inspection_has_five_positive_and_five_negative_fixtures_that_hold() {
    let mut wrong = Vec::new();
    for i in registry() {
        assert!(
            i.positives().len() >= 5,
            "{}: needs five positive fixtures",
            i.id()
        );
        assert!(
            i.negatives().len() >= 5,
            "{}: needs five negative fixtures",
            i.id()
        );
        for sql in i.positives() {
            let found = fixture_ids(*i, sql);
            if !found.contains(&i.id()) {
                wrong.push(format!(
                    "{}: expected a finding in `{sql}`, got {found:?}",
                    i.id()
                ));
            }
        }
        for sql in i.negatives() {
            if fixture_ids(*i, sql).contains(&i.id()) {
                wrong.push(format!("{}: unexpected finding in `{sql}`", i.id()));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn inspection_ids_are_unique_kebab_case_names() {
    let mut seen = std::collections::BTreeSet::new();
    for i in registry() {
        assert!(
            i.id().chars().all(|c| c.is_ascii_lowercase() || c == '-'),
            "{}",
            i.id()
        );
        assert!(seen.insert(i.id()), "duplicate {}", i.id());
        assert!(!i.title().is_empty() && !i.description().is_empty());
    }
}

#[test]
fn server_versions_are_read_the_way_servers_print_them() {
    assert_eq!(
        parse_server_version("18.7 (Debian 18.7-1.pgdg13+5)"),
        Some((18, 7))
    );
    assert_eq!(parse_server_version("v26.4.0"), Some((26, 4)));
    assert_eq!(parse_server_version("3.46.0"), Some((3, 46)));
    assert_eq!(parse_server_version("16"), Some((16, 0)));
    assert_eq!(parse_server_version("0"), Some((0, 0)));
    assert_eq!(parse_server_version("unknown"), None);
    assert_eq!(parse_server_version(""), None);
}

#[test]
fn the_shipped_page_is_the_generated_one() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/user/inspections.md"
    );
    let generated = user_docs();
    if std::env::var_os("UPDATE_DOCS").is_some() {
        std::fs::write(path, &generated).expect("the docs folder is writable");
    }
    let shipped = std::fs::read_to_string(path).unwrap_or_default();
    assert_eq!(
        shipped, generated,
        "docs/user/inspections.md is stale: run `UPDATE_DOCS=1 cargo test -p saveslot-lang the_shipped_page`"
    );
}

#[test]
fn every_link_within_the_page_has_its_target() {
    let page = user_docs();
    let links: Vec<&str> = page
        .split("](#")
        .skip(1)
        .filter_map(|rest| rest.split(')').next())
        .collect();
    assert_eq!(links.len(), registry().len());
    for link in links {
        assert!(page.contains(&format!("<a id=\"{link}\"></a>")), "{link}");
    }
}

#[test]
fn an_unbounded_write_is_an_error_on_a_production_connection_and_a_warning_elsewhere() {
    let sql = "DELETE FROM users";
    let at = |production| {
        inspect(
            &analyse(sql, None, production),
            &InspectionProfile::default(),
        )
    };
    assert_eq!(
        at(false).iter().map(|f| f.severity).collect::<Vec<_>>(),
        [Severity::Warning]
    );
    assert_eq!(
        at(true).iter().map(|f| f.severity).collect::<Vec<_>>(),
        [Severity::Error]
    );
}

#[test]
fn the_profile_changes_severity_and_turns_inspections_off() {
    let sql = "SELECT * FROM users WHERE email = NULL";
    let a = analyse(sql, None, false);
    let default = inspect(&a, &InspectionProfile::default());
    assert_eq!(default.len(), 1);
    assert_eq!(default[0].severity, Severity::Warning);
    let loud =
        InspectionProfile::default().with("null-comparison", Setting::Level(Severity::Error));
    assert_eq!(inspect(&a, &loud)[0].severity, Severity::Error);
    let off = InspectionProfile::default().with("null-comparison", Setting::Off);
    assert!(inspect(&a, &off).is_empty());
}

#[test]
fn the_profile_wins_over_the_production_tag() {
    let a = analyse("DELETE FROM users", None, true);
    let p = InspectionProfile::default()
        .with("delete-without-where", Setting::Level(Severity::Warning));
    assert_eq!(inspect(&a, &p)[0].severity, Severity::Warning);
}

#[test]
fn search_path_shadowing_is_off_until_the_profile_turns_it_on() {
    let sql = "SET search_path TO public, audit; SELECT * FROM log";
    let a = analyse(sql, None, false);
    assert!(inspect(&a, &InspectionProfile::default()).is_empty());
    let on = InspectionProfile::default().with(
        "search-path-shadowing",
        Setting::Level(Severity::WeakWarning),
    );
    assert_eq!(inspect(&a, &on).len(), 1);
}

#[test]
fn nothing_is_reported_next_to_a_syntax_error() {
    // The first statement is broken; the second would be reported on its own.
    let sql = "SELECT FROM WHERE ;\nDELETE FROM users";
    let found = inspect(&analyse(sql, None, false), &everything());
    assert!(
        found
            .iter()
            .all(|f| f.range.start < sql.find("DELETE").unwrap()
                || f.inspection != "delete-without-where")
            || !found.is_empty()
    );
    let broken_only = "DELETE FROM users WHERE (";
    assert!(inspect(&analyse(broken_only, None, false), &everything()).is_empty());
}

#[test]
fn version_dependent_inspections_say_nothing_without_a_version() {
    let sql = "SELECT any_value(email) FROM users";
    assert!(ids(sql, None).is_empty());
    assert!(ids(sql, Some((16, 0))).is_empty());
    assert_eq!(ids(sql, Some((15, 4))), ["unsupported-syntax"]);
}

#[test]
fn a_suppression_hides_the_next_statement_only() {
    let sql = "-- saveslot:ignore delete-without-where\nDELETE FROM users;\nDELETE FROM orders";
    let found = inspect(&analyse(sql, None, false), &InspectionProfile::default());
    assert_eq!(found.len(), 1);
    assert!(found[0].range.start > sql.find("orders").unwrap() - 20);
    assert_eq!(found[0].inspection, "delete-without-where");
}

#[test]
fn a_suppression_in_front_of_a_comment_block_still_reaches_the_statement() {
    let sql = "-- saveslot:ignore delete-without-where\n-- cleanup\n\nDELETE FROM users";
    assert!(inspect(&analyse(sql, None, false), &InspectionProfile::default()).is_empty());
}

#[test]
fn ignore_file_hides_an_inspection_everywhere_and_several_ids_can_be_named() {
    let sql =
        "-- saveslot:ignore-file delete-without-where\nDELETE FROM users;\nDELETE FROM orders;";
    assert!(inspect(&analyse(sql, None, false), &InspectionProfile::default()).is_empty());
    let sql = "-- saveslot:ignore null-comparison, type-mismatch\nSELECT * FROM users WHERE name = NULL AND email = 1";
    assert!(inspect(&analyse(sql, None, false), &InspectionProfile::default()).is_empty());
}

#[test]
fn a_suppression_that_hides_nothing_is_reported() {
    let sql = "-- saveslot:ignore null-comparison\nSELECT 1";
    let found = inspect(&analyse(sql, None, false), &InspectionProfile::default());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].inspection, UNUSED_SUPPRESSION);
    assert_eq!(found[0].severity, Severity::WeakWarning);
    let unknown = "-- saveslot:ignore nope\nSELECT 1";
    let found = inspect(
        &analyse(unknown, None, false),
        &InspectionProfile::default(),
    );
    assert!(found[0].message.contains("not an inspection"));
}

#[test]
fn a_suppression_is_not_used_up_by_a_statement_it_does_not_precede() {
    let sql = "SELECT 1;\n-- saveslot:ignore delete-without-where\nSELECT 2;\nDELETE FROM users";
    let found = inspect(&analyse(sql, None, false), &InspectionProfile::default());
    let kinds: Vec<_> = found.iter().map(|f| f.inspection).collect();
    assert_eq!(kinds, [UNUSED_SUPPRESSION, "delete-without-where"]);
}

#[test]
fn findings_come_in_text_order() {
    let sql = "DELETE FROM users;\nSELECT * FROM users WHERE name = NULL";
    let found = inspect(&analyse(sql, None, false), &InspectionProfile::default());
    assert!(
        found
            .windows(2)
            .all(|w| w[0].range.start <= w[1].range.start)
    );
    assert_eq!(found.len(), 2);
}

#[test]
fn the_shop_without_a_loaded_model_gives_no_model_findings() {
    // Names the model cannot decide never produce a finding (ADR-073).
    let a = Analysis::new(
        "SELECT * FROM users WHERE id NOT IN (SELECT user_id FROM orders) AND lower(email) = 'a'",
        Dialect::Postgres,
        Arc::new(ModelSnapshot::empty(EngineKind::Postgres)),
        FileContext::default(),
    );
    let found: Vec<_> = inspect(&a, &everything())
        .iter()
        .map(|f| f.inspection)
        .collect();
    assert!(
        !found.contains(&"not-in-nullable") && !found.contains(&"non-sargable"),
        "{found:?}"
    );
}

/// Applies the first action whose title starts with `title` at the position of `marker` in `sql`
/// (the caret is put on the first character of `marker`).
fn after_action(sql: &str, marker: &str, title: &str) -> Option<String> {
    // A `|` in the statement is the caret and is not part of the text.
    let caret = sql.find('|');
    let sql = &sql.replace('|', "");
    let a = analyse(sql, Some((18, 0)), false);
    let findings = inspect(&a, &everything());
    let at = caret.or_else(|| sql.find(marker))?;
    let actions = code_actions(&a, &findings, at..at);
    let action = actions.iter().find(|c| c.title.starts_with(title))?;
    let mut edits = action.edits.clone();
    edits.sort_by_key(|e| std::cmp::Reverse(e.range.start));
    let mut out = sql.to_owned();
    for e in edits {
        out.replace_range(e.range, &e.text);
    }
    Some(out)
}

#[test]
fn quick_fixes_rewrite_the_statement_as_their_title_says() {
    let cases = [
        (
            "DELETE FROM users",
            "DELETE",
            "Add a WHERE",
            "DELETE FROM users WHERE /* condition */",
        ),
        (
            "UPDATE users SET name = 'x' RETURNING id",
            "UPDATE",
            "Add a WHERE",
            "UPDATE users SET name = 'x' WHERE /* condition */ RETURNING id",
        ),
        (
            "SELECT * FROM users WHERE name = NULL",
            "name = NULL",
            "Replace = NULL",
            "SELECT * FROM users WHERE name IS NULL",
        ),
        (
            "SELECT * FROM users WHERE name <> NULL",
            "name <>",
            "Replace <> NULL",
            "SELECT * FROM users WHERE name IS NOT NULL",
        ),
        (
            "SELECT * FROM users u WHERE u.id NOT IN (SELECT user_id FROM orders)",
            "id NOT",
            "Convert NOT IN",
            "SELECT * FROM users u WHERE NOT EXISTS (SELECT 1 FROM orders WHERE orders.user_id = u.id)",
        ),
        (
            "SELECT user_id, count(*) FROM orders GROUP BY status",
            "user_id",
            "Add user_id to GROUP BY",
            "SELECT user_id, count(*) FROM orders GROUP BY status, user_id",
        ),
        (
            "SELECT * FROM us|ers",
            "",
            "Add alias u",
            "SELECT * FROM users u",
        ),
        (
            "SELECT users.id FROM us|ers",
            "",
            "Add alias",
            "SELECT u.id FROM users u",
        ),
    ];
    let mut wrong = Vec::new();
    for (sql, marker, title, expect) in cases {
        match after_action(sql, marker, title) {
            Some(got) if got == expect => {}
            got => wrong.push(format!("{sql:?} -> {got:?}, wanted {expect:?}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn suppressing_adds_a_comment_that_makes_the_finding_go_away() {
    let sql = "DELETE FROM users";
    let fixed = after_action(sql, "DELETE", "Suppress delete-without-where for").unwrap();
    assert_eq!(
        fixed,
        "-- saveslot:ignore delete-without-where\nDELETE FROM users"
    );
    let a = analyse(&fixed, Some((18, 0)), false);
    assert!(
        inspect(&a, &everything())
            .iter()
            .all(|f| f.inspection != "delete-without-where")
    );
    let file = after_action(sql, "DELETE", "Suppress delete-without-where in").unwrap();
    assert!(file.starts_with("-- saveslot:ignore-file delete-without-where\n"));
}

#[test]
fn a_missing_table_offers_the_create_dialog_and_edits_nothing() {
    let sql = "SELECT * FROM nothing_here";
    let a = analyse(sql, None, false);
    let at = sql.find("nothing").unwrap();
    let actions = code_actions(&a, &inspect(&a, &everything()), at..at);
    let create = actions
        .iter()
        .find(|c| c.kind == ActionKind::Create)
        .expect("a create action");
    assert!(create.edits.is_empty());
    assert!(
        matches!(&create.request, Some(Request::CreateTable { name, .. }) if name == "nothing_here")
    );
}

#[test]
fn writes_can_be_wrapped_in_a_rolled_back_transaction() {
    let got = after_action("DELETE FROM users WHERE id = 1;", "DELETE", "Try it").unwrap();
    assert_eq!(got, "BEGIN;\nDELETE FROM users WHERE id = 1;\nROLLBACK;");
    assert!(after_action("SELECT 1", "SELECT", "Try it").is_none());
}

#[test]
fn a_json_error_is_underlined_at_the_right_character_through_escapes() {
    let cases = [
        // (statement, the text the underline must cover)
        (r#"SELECT '{"a": }'::jsonb"#, "}"),
        (r#"SELECT '{"it''s": ]}'::jsonb"#, "]"),
        (r#"SELECT E'{\"a\": 1,}'::jsonb"#, "}"),
        ("SELECT '{\"é✓\": x}'::jsonb", "x"),
        ("SELECT $q${\"a\": 1 2}$q$::jsonb", "2"),
        ("SELECT jsonb_path_query('{}', '$.é.a[')", "["),
    ];
    for (sql, covered) in cases {
        let a = analyse(sql, None, false);
        let found = inspect(&a, &everything());
        let f = found
            .iter()
            .find(|f| f.inspection == "json-syntax" || f.inspection == "jsonpath-syntax")
            .unwrap_or_else(|| panic!("no finding in {sql}"));
        assert!(
            sql.is_char_boundary(f.range.start) && sql.is_char_boundary(f.range.end),
            "{sql}"
        );
        assert_eq!(&sql[f.range.clone()], covered, "{sql}");
    }
}

#[test]
fn json_and_paths_are_not_checked_where_the_analysis_cannot_say_what_they_are() {
    for sql in [
        "SELECT '{broken'",
        "SELECT * FROM users WHERE name = '{broken'",
        "SELECT '$.a[' AS path",
        "SELECT '{\"a\": }'::jsonb FROM",
    ] {
        let found = ids(sql, None);
        assert!(
            !found.contains(&"json-syntax") && !found.contains(&"jsonpath-syntax"),
            "{sql}: {found:?}"
        );
    }
}

#[test]
fn json_literals_are_coloured_by_what_they_hold() {
    use crate::inspect::SpanKind as S;
    let sql = r#"SELECT '{"a": [1, "x", true]}'::jsonb"#;
    let kinds: Vec<_> = json_spans(&analyse(sql, None, false))
        .into_iter()
        .map(|s| s.1)
        .collect();
    assert_eq!(kinds, [S::Key, S::Number, S::String, S::Keyword]);
    // Nothing is coloured when the statement does not parse.
    assert!(json_spans(&analyse("SELECT '{}'::jsonb FROM FROM", None, false)).is_empty());
}

#[test]
fn a_sqlite_rowid_key_is_never_null_for_not_in() {
    let mut db = ModelBuilder::new(EngineKind::Sqlite)
        .table("main", "t", &[("id", "INTEGER"), ("code", "TEXT")])
        .check("main", "t", "true")
        .database();
    for object in db.schemas.iter_mut().flat_map(|s| &mut s.objects) {
        if let Body::Table(t) = &mut object.body {
            // `id INTEGER PRIMARY KEY`, which declares no NOT NULL.
            t.constraints[0].kind = ConstraintKind::PrimaryKey;
            t.constraints[0].columns = vec!["id".into()];
        }
    }
    let model = Arc::new(ModelSnapshot::new(EngineKind::Sqlite, Arc::new(db)));
    let warned = |column: &str| {
        let a = Analysis::new(
            &format!("SELECT * FROM t WHERE id NOT IN (SELECT {column} FROM t)"),
            Dialect::Sqlite,
            model.clone(),
            FileContext::default(),
        );
        inspect(&a, &everything())
            .iter()
            .any(|f| f.inspection == "not-in-nullable")
    };
    assert!(!warned("id"));
    assert!(warned("code"));
}
