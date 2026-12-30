//! Completion fixtures: `$0` marks the caret.

use std::sync::Arc;
use std::time::Instant;

use proptest::prelude::*;
use saveslot_core::EngineKind;
use saveslot_sql::Dialect;

use crate::fixtures::{ModelBuilder, shop};
use crate::*;

fn crm() -> Arc<ModelSnapshot> {
    ModelBuilder::new(EngineKind::Postgres)
        .table("public", "customers", &[("id", "bigint"), ("name", "text")])
        .table(
            "public",
            "orders",
            &[
                ("id", "bigint"),
                ("customer_id", "bigint"),
                ("total", "numeric(10,2)"),
                ("placed_at", "timestamp with time zone"),
            ],
        )
        .table(
            "public",
            "order_items",
            &[("order_id", "bigint"), ("sku", "text")],
        )
        .table("audit", "log", &[("id", "bigint"), ("message", "text")])
        .table("public", "Mixed", &[("Id", "bigint")])
        .foreign_key("public", "orders", &["customer_id"], "customers", &["id"])
        .foreign_key("public", "order_items", &["order_id"], "orders", &["id"])
        .function("public", "total_of", "bigint", "numeric")
        .build()
}

fn analyse(sql: &str, model: Arc<ModelSnapshot>, dialect: Dialect) -> (Analysis, usize) {
    let offset = sql.find("$0").expect("fixture has a $0 caret");
    let text = sql.replacen("$0", "", 1);
    (
        Analysis::new(&text, dialect, model, FileContext::default()),
        offset,
    )
}

fn complete_in(sql: &str, model: Arc<ModelSnapshot>) -> Vec<CompletionItem> {
    let (a, at) = analyse(sql, model, Dialect::Postgres);
    completions(&a, at)
}

fn complete(sql: &str) -> Vec<CompletionItem> {
    complete_in(sql, crm())
}

fn labels(items: &[CompletionItem], n: usize) -> Vec<String> {
    items.iter().take(n).map(|i| i.label.clone()).collect()
}

fn has(items: &[CompletionItem], label: &str) -> bool {
    items.iter().any(|i| i.label == label)
}

fn position(items: &[CompletionItem], label: &str) -> usize {
    items
        .iter()
        .position(|i| i.label == label)
        .unwrap_or_else(|| panic!("{label} not offered in {:?}", labels(items, 30)))
}

#[test]
fn the_select_list_offers_expansions_and_qualified_ambiguous_columns() {
    let items = complete("SELECT $0 FROM orders o JOIN customers c ON c.id = o.customer_id");
    let top = labels(&items, 10);
    for want in ["*", "o.*", "c.*", "c.id", "o.id", "total", "name"] {
        assert!(top.iter().any(|l| l == want), "{want} not in {top:?}");
    }
    let star = &items[position(&items, "o.*")];
    assert_eq!(
        star.insert_text,
        "o.id, o.customer_id, o.total, o.placed_at"
    );
    assert_eq!(star.kind, CompletionKind::Snippet);
}

#[test]
fn on_offers_the_foreign_key_condition_first() {
    let items = complete("SELECT * FROM orders o JOIN customers c ON $0");
    assert_eq!(items[0].label, "c.id = o.customer_id");
    assert_eq!(items[0].kind, CompletionKind::Snippet);
    assert!(
        items[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("orders_customer_id_fkey")
    );
}

#[test]
fn join_offers_whole_clauses_in_both_directions() {
    let items = complete("SELECT * FROM orders o JOIN $0");
    let top = labels(&items, 4);
    assert!(
        top.contains(&"customers c ON c.id = o.customer_id".to_owned()),
        "{top:?}"
    );
    assert!(
        top.contains(&"order_items oi ON oi.order_id = o.id".to_owned()),
        "{top:?}"
    );
    // Plain tables follow the clauses.
    assert!(
        position(&items, "customers") > position(&items, "customers c ON c.id = o.customer_id")
    );
}

#[test]
fn a_dot_after_an_alias_completes_its_columns() {
    let items = complete("SELECT u.$0 FROM users u");
    let (a, at) = analyse(
        "SELECT u.$0 FROM users u",
        shop(EngineKind::Postgres),
        Dialect::Postgres,
    );
    let items_shop = completions(&a, at);
    assert_eq!(
        labels(&items_shop, 10),
        ["*", "created_at", "email", "id", "name"].map(String::from)
    );
    assert!(items.is_empty(), "users is not in the crm model");
    assert_eq!(items_shop[2].detail.as_deref(), Some("text"));
}

#[test]
fn qualified_stars_replace_the_qualifier_too() {
    let sql = "SELECT u.$0 FROM users u";
    let (a, at) = analyse(sql, shop(EngineKind::Postgres), Dialect::Postgres);
    let items = completions(&a, at);
    let star = &items[position(&items, "*")];
    assert_eq!(star.insert_text, "u.id, u.email, u.name, u.created_at");
    assert_eq!(&a.text()[star.replace.clone()], "u.");
}

#[test]
fn tables_come_from_the_search_path_and_other_schemas_by_prefix() {
    let items = complete("SELECT * FROM $0");
    let top = labels(&items, 6);
    assert_eq!(
        top[..3],
        ["customers", "Mixed", "order_items"].map(String::from)[..3]
    );
    assert!(!has(&items, "audit.log"), "other schemas wait for a prefix");
    let items = complete("SELECT * FROM lo$0");
    assert_eq!(items[0].label, "audit.log");
    assert_eq!(items[0].insert_text, "audit.log");
    let items = complete("SELECT * FROM audit.$0");
    assert_eq!(labels(&items, 3), ["log"]);
}

#[test]
fn names_that_need_quotes_are_quoted() {
    let items = complete("SELECT * FROM mi$0");
    assert_eq!(items[0].label, "Mixed");
    assert_eq!(items[0].insert_text, "\"Mixed\"");
    let items = complete("SELECT * FROM \"Mixed\" m WHERE m.$0");
    assert_eq!(items[0].insert_text, "\"Id\"");
}

#[test]
fn insert_column_lists_skip_what_is_written() {
    let items = complete("INSERT INTO orders ($0");
    assert_eq!(labels(&items, 5)[0], "id, customer_id, total, placed_at");
    assert_eq!(
        labels(&items, 5)[1..],
        ["id", "customer_id", "total", "placed_at"].map(String::from)
    );
    let items = complete("INSERT INTO orders (id, $0");
    assert!(!has(&items, "id"));
    assert_eq!(items[0].label, "customer_id, total, placed_at");
}

#[test]
fn values_offer_a_placeholder_row_and_the_column_default() {
    let items = complete("INSERT INTO orders (id, total) VALUES ($0");
    assert_eq!(items[0].label, "values for id, total");
    assert_eq!(items[0].insert_text, "NULL, NULL");
    let items = complete("INSERT INTO orders (id, total) VALUES (1, $0");
    assert_eq!(items[0].label, "DEFAULT");
    assert_eq!(items[0].detail.as_deref(), Some("total numeric(10,2)"));
}

#[test]
fn update_set_offers_the_targets_columns_then_expressions() {
    let items = complete("UPDATE orders SET $0");
    assert_eq!(
        labels(&items, 4),
        ["id", "customer_id", "total", "placed_at"].map(String::from)
    );
    let items = complete("UPDATE orders SET total = $0");
    assert!(has(&items, "customer_id"), "{:?}", labels(&items, 10));
    let items = complete("UPDATE orders SET total = 1, $0");
    assert_eq!(items[0].label, "id");
}

#[test]
fn group_by_offers_the_selected_expressions_that_are_not_aggregates() {
    let items =
        complete("SELECT c.name, count(*) AS n, upper(c.name) shout FROM customers c GROUP BY $0");
    let top = labels(&items, 8);
    for want in ["c.name", "upper(c.name)", "c.name, upper(c.name)"] {
        assert!(top.iter().any(|l| l == want), "{want} not in {top:?}");
    }
    assert!(!has(&items, "count(*)"));
    let items = complete("SELECT c.name FROM customers c GROUP BY c.name, $0");
    assert!(
        !items
            .iter()
            .any(|i| i.kind == CompletionKind::Snippet && i.label == "c.name")
    );
}

#[test]
fn order_by_offers_select_aliases() {
    let items = complete("SELECT total * 2 AS doubled FROM orders ORDER BY $0");
    assert_eq!(items[0].label, "doubled");
    assert_eq!(items[0].kind, CompletionKind::Alias);
}

#[test]
fn keywords_follow_the_position() {
    let items = complete("SELECT * FROM orders o $0");
    let top = labels(&items, 40);
    for want in ["AS", "JOIN", "LEFT JOIN", "WHERE", "GROUP BY", "ORDER BY"] {
        assert!(top.iter().any(|l| l == want), "{want} not in {top:?}");
    }
    assert!(items.iter().all(|i| i.kind == CompletionKind::Keyword));
    let items = complete("SELECT * FROM orders WHERE total > 1 AND $0");
    assert!(has(&items, "total"));
    assert!(has(&items, "NOT"));
    let items = complete("select * from orders o wh$0");
    assert_eq!(items[0].label, "where", "the case follows what was typed");
}

#[test]
fn a_statement_start_offers_statement_keywords() {
    let items = complete("$0");
    assert_eq!(items[0].label, "SELECT");
    assert!(has(&items, "BEGIN"));
    let items = complete("SELECT 1; sel$0");
    assert_eq!(items[0].label, "select");
    let items = complete("SELECT 1;\n$0");
    assert!(has(&items, "INSERT INTO"));
}

#[test]
fn nothing_pops_up_in_strings_comments_or_after_as() {
    assert!(complete("SELECT 'abc$0'").is_empty());
    assert!(complete("SELECT 1 -- note $0").is_empty());
    assert!(complete("SELECT /* x $0 */ 1").is_empty());
    assert!(complete("SELECT 1 AS $0").is_empty());
    assert!(complete("SELECT 12$0").is_empty());
}

#[test]
fn the_type_that_fits_ranks_first() {
    let (a, at) = analyse(
        "SELECT total_of($0) FROM users",
        shop(EngineKind::Postgres),
        Dialect::Postgres,
    );
    let items = completions(&a, at);
    assert!(position(&items, "id") < position(&items, "created_at"));
    let (a, at) = analyse(
        "SELECT * FROM users WHERE id = $0",
        shop(EngineKind::Postgres),
        Dialect::Postgres,
    );
    let items = completions(&a, at);
    assert!(position(&items, "id") < position(&items, "created_at"));
}

#[test]
fn functions_insert_a_call_with_the_caret_inside() {
    let (a, at) = analyse("SELECT fm$0", shop(EngineKind::Postgres), Dialect::Postgres);
    let items = completions(&a, at);
    let f = &items[position(&items, "fmt")];
    assert_eq!(f.kind, CompletionKind::Function);
    assert_eq!(f.insert_text, "fmt()");
    assert_eq!(f.caret, Some(4));
    assert!(f.detail.as_deref().unwrap().contains("(+1 more)"));
    let items = complete("SELECT no$0");
    let now = &items[position(&items, "now")];
    assert_eq!(now.insert_text, "now()");
    assert_eq!(now.caret, None);
}

#[test]
fn with_queries_are_tables_and_have_columns() {
    let items = complete("WITH t AS (SELECT 1 AS a) SELECT * FROM $0");
    assert_eq!(items[0].label, "t");
    assert_eq!(items[0].kind, CompletionKind::Cte);
    let items = complete("WITH t AS (SELECT id AS a FROM orders) SELECT t.$0 FROM t");
    assert_eq!(labels(&items, 3), ["*", "a"]);
}

#[test]
fn outer_columns_come_after_the_inner_query_s() {
    let items = complete(
        "SELECT * FROM customers c WHERE EXISTS (SELECT 1 FROM orders o WHERE o.customer_id = c.id AND $0)",
    );
    let top = labels(&items, 12);
    assert!(
        position(&items, "total") < position(&items, "name"),
        "{top:?}"
    );
}

#[test]
fn usage_breaks_ties() {
    let (a, at) = analyse("SELECT $0 FROM customers", crm(), Dialect::Postgres);
    let usage = std::collections::HashMap::from([("name".to_owned(), 7u32)]);
    let items = completions_with(
        &a,
        at,
        &CompletionOptions {
            limit: 50,
            usage: Some(&usage),
        },
    );
    let cols: Vec<_> = items
        .iter()
        .filter(|i| i.kind == CompletionKind::Column)
        .collect();
    assert_eq!(cols[0].label, "name");
}

#[test]
fn parameter_info_follows_the_argument() {
    let (a, at) = analyse(
        "SELECT make_user('a@b', $0",
        shop(EngineKind::Postgres),
        Dialect::Postgres,
    );
    let help = signature_help(&a, at).unwrap();
    assert_eq!(
        help.signatures[0].label,
        "make_user(p_email text, p_name text DEFAULT 'x') → users"
    );
    assert_eq!(help.active_parameter, 1);
    let label = &help.signatures[0].label;
    let range = help.signatures[0].parameters[1].clone();
    assert_eq!(&label[range], "p_name text DEFAULT 'x'");
    let (a, at) = analyse(
        "SELECT fmt($0",
        shop(EngineKind::Postgres),
        Dialect::Postgres,
    );
    let help = signature_help(&a, at).unwrap();
    assert_eq!(help.signatures.len(), 2);
    let (a, at) = analyse("SELECT coalesce(1, $0", crm(), Dialect::Postgres);
    assert!(
        signature_help(&a, at).unwrap().signatures[0]
            .label
            .starts_with("coalesce(")
    );
    let (a, at) = analyse("SELECT 1 + $0", crm(), Dialect::Postgres);
    assert!(signature_help(&a, at).is_none());
}

#[test]
fn values_rows_get_a_hint_per_value() {
    let sql = "INSERT INTO orders (id, total) VALUES (1, 2.5), (2, 3)";
    let a = Analysis::new(sql, Dialect::Postgres, crm(), FileContext::default());
    let hints = value_hints(&a, 0..sql.len());
    let shown: Vec<_> = hints
        .iter()
        .map(|h| (&sql[h.offset..h.offset + 1], h.column.as_str()))
        .collect();
    assert_eq!(
        shown,
        [("1", "id"), ("2", "total"), ("2", "id"), ("3", "total")]
    );
    let sql = "INSERT INTO customers VALUES (1, 'a')";
    let a = Analysis::new(sql, Dialect::Postgres, crm(), FileContext::default());
    let cols: Vec<_> = value_hints(&a, 0..sql.len())
        .into_iter()
        .map(|h| h.column)
        .collect();
    assert_eq!(cols, ["id", "name"]);
}

#[test]
fn sqlite_completes_with_its_own_folding_and_quoting() {
    let model = shop(EngineKind::Sqlite);
    let (a, at) = analyse("SELECT * FROM US$0", model, Dialect::Sqlite);
    assert_eq!(completions(&a, at)[0].label, "users");
    let (a, at) = analyse(
        "SELECT [u].$0 FROM users [u]",
        shop(EngineKind::Sqlite),
        Dialect::Sqlite,
    );
    assert!(has(&completions(&a, at), "email"));
}

#[test]
fn completion_never_panics_at_any_offset() {
    let samples = [
        "SELECT u. FROM users u JOIN orders o ON ",
        "INSERT INTO t (a, b) VALUES (1, 'é'), (",
        "WITH x AS (SELECT 1) UPDATE orders SET total = (SELECT max(",
        "SELECT 'unterminated",
        "SELECT \"quo",
        "select ;; from where )))((( group by order by",
        "CREATE TABLE t (id int, name text",
        "SELECT $1, :x, ?, ${y} FROM \u{1F600} AS \u{e9}",
        "DELETE FROM orders USING customers WHERE ",
    ];
    for sql in samples {
        for dialect in [Dialect::Postgres, Dialect::Sqlite] {
            let a = Analysis::new(sql, dialect, crm(), FileContext::default());
            for at in 0..=sql.len() + 1 {
                let _ = completions(&a, at);
                let _ = signature_help(&a, at);
            }
            let _ = value_hints(&a, 0..sql.len());
        }
    }
}

proptest! {
    #[test]
    fn random_text_never_panics_completion(sql in "[ -~\\n\u{e9}]{0,60}", at in 0usize..70) {
        let a = Analysis::new(&sql, Dialect::Postgres, crm(), FileContext::default());
        let at = at.min(sql.len());
        let _ = completions(&a, at);
        let _ = signature_help(&a, at);
    }
}

#[test]
fn completion_is_fast_on_the_large_model() {
    let model = crate::fixtures::large(EngineKind::Postgres);
    let schemas = &model.database().schemas;
    let table = schemas
        .iter()
        .flat_map(|s| {
            s.objects
                .iter()
                .map(move |o| (s.name.clone(), o.meta.name.clone()))
        })
        .next()
        .expect("the large model has objects");
    let sql = format!(
        "SELECT x FROM {}.{} t JOIN {}.{} u ON t.id = u.id WHERE ",
        table.0, table.1, table.0, table.1
    );
    let a = Analysis::new(&sql, Dialect::Postgres, model, FileContext::default());
    let carets = [
        sql.find('x').unwrap(),
        sql.len(),
        sql.find(" ON").unwrap() + 4,
    ];
    let mut timings = Vec::new();
    // Names are matched against every table and function of the model.
    for text in [
        "SELECT * FROM t$0",
        "SELECT * FROM $0",
        "SELECT co$0",
        "SELECT * FROM a JOIN $0",
    ] {
        let (wide, at) = analyse(text, Arc::clone(a.snapshot()), Dialect::Postgres);
        for _ in 0..8 {
            let start = Instant::now();
            assert!(!completions(&wide, at).is_empty(), "{text}");
            timings.push(start.elapsed());
        }
    }
    for _ in 0..8 {
        for &at in &carets {
            let start = Instant::now();
            let items = completions(&a, at);
            timings.push(start.elapsed());
            assert!(!items.is_empty());
        }
    }
    timings.sort();
    let p95 = timings[timings.len() * 95 / 100];
    eprintln!("completion p95 on the large model: {p95:?}");
    // The 50 ms budget is gated on release builds in 11m; this catches an accidental O(n²). The
    // limit is wide because this is a debug build sharing a CI runner with every other test: the
    // Intel Mac runner has measured 525 ms with nothing changed.
    assert!(p95.as_millis() < 1500, "p95 {p95:?}");
}

#[test]
fn virtual_keys_join_tables_that_have_no_real_key() {
    let key = |table: &str, column: &str| saveslot_core::VirtualForeignKey {
        database: "app".into(),
        schema: "public".into(),
        table: table.into(),
        columns: vec![column.into()],
        ref_schema: "public".into(),
        ref_table: "customers".into(),
        ref_columns: vec!["id".into()],
    };
    let snapshot = ModelBuilder::new(EngineKind::Postgres)
        .table("public", "customers", &[("id", "bigint")])
        .table("public", "notes", &[("about", "bigint")])
        .build();
    let snapshot = Arc::into_inner(snapshot)
        .expect("not shared yet")
        .with_virtual_keys(&[key("notes", "about"), key("missing", "x")]);
    let snapshot = Arc::new(snapshot);
    let clause = "customers c ON c.id = n.about";
    let items = complete_in("SELECT * FROM notes n JOIN $0", snapshot.clone());
    let offered = &items[position(&items, clause)];
    assert!(
        offered
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("virtual")),
        "{offered:?}"
    );
    let items = complete_in("SELECT * FROM notes n JOIN customers c ON $0", snapshot);
    assert!(has(&items, "c.id = n.about"), "{:?}", labels(&items, 10));
}

// ---- MySQL and MariaDB (phase 16g) --------------------------------------------------------------

fn mysql_shop() -> Arc<ModelSnapshot> {
    let mut db = ModelBuilder::new(EngineKind::MySql)
        .table(
            "shop",
            "orders",
            &[
                ("id", "int"),
                ("customer_id", "int"),
                ("total", "decimal(10,2)"),
                ("order note", "text"),
            ],
        )
        .table("shop", "events", &[("id", "int"), ("doc", "json")])
        .table("shop", "Mixed", &[("Id", "int")])
        .database();
    for object in db.schemas.iter_mut().flat_map(|s| s.objects.iter_mut()) {
        if let saveslot_model::Body::Table(t) = &mut object.body
            && object.meta.name == "orders"
        {
            for (name, column, primary) in [
                ("PRIMARY", "id", true),
                ("orders_customer", "customer_id", false),
            ] {
                t.indexes.push(saveslot_model::Index {
                    name: name.into(),
                    keys: vec![saveslot_core::IndexKey {
                        expr: column.into(),
                        collation: None,
                        opclass: None,
                        descending: false,
                        nulls_first: None,
                    }],
                    include: Vec::new(),
                    unique: primary,
                    primary,
                    method: "btree".into(),
                    predicate: None,
                    nulls_not_distinct: false,
                    hash_buckets: None,
                    definition: String::new(),
                });
            }
        }
    }
    Arc::new(ModelSnapshot::new(EngineKind::MySql, Arc::new(db)))
}

fn complete_mysql(sql: &str) -> Vec<CompletionItem> {
    let offset = sql.find("$0").expect("fixture has a $0 caret");
    let text = sql.replacen("$0", "", 1);
    let a = Analysis::new(
        &text,
        Dialect::MySql(saveslot_sql::MySqlSyntax::default()),
        mysql_shop(),
        FileContext {
            name_rules: Some(saveslot_core::NameRules {
                lower_case_table_names: 0,
                default_schema: Some("shop".into()),
            }),
            ..FileContext::default()
        },
    );
    completions(&a, offset)
}

#[test]
fn table_options_are_offered_after_the_column_list_of_create_table() {
    let items = complete_mysql("CREATE TABLE t (a int) $0");
    for want in [
        "ENGINE",
        "AUTO_INCREMENT",
        "DEFAULT CHARSET",
        "COMMENT",
        "ROW_FORMAT",
    ] {
        assert!(has(&items, want), "{want} not in {:?}", labels(&items, 30));
    }
    let typed = complete_mysql("CREATE TABLE t (a int) EN$0");
    assert_eq!(labels(&typed, 1), ["ENGINE"]);
    // Not inside the column list, not after `=`, and not on PostgreSQL.
    assert!(!has(
        &complete_mysql("CREATE TABLE t (a int, $0)"),
        "ENGINE"
    ));
    let after_equals = complete_mysql("CREATE TABLE t (a int) ENGINE = $0");
    assert!(
        !has(&after_equals, "ENGINE"),
        "{:?}",
        labels(&after_equals, 30)
    );
    assert!(!has(&complete("CREATE TABLE t (a int) $0"), "ENGINE"));
}

#[test]
fn index_hints_follow_a_table_reference_and_name_its_indexes() {
    let items = complete_mysql("SELECT * FROM orders $0");
    for want in ["USE INDEX", "IGNORE INDEX", "FORCE INDEX"] {
        assert!(has(&items, want), "{want} not in {:?}", labels(&items, 30));
    }
    let hint = &items[position(&items, "FORCE INDEX")];
    assert_eq!(hint.insert_text, "FORCE INDEX ()");
    assert_eq!(hint.caret, Some("FORCE INDEX (".len()));
    // After a join's table too, with an alias in between.
    assert!(has(
        &complete_mysql("SELECT * FROM events e JOIN orders o $0"),
        "USE INDEX"
    ));
    // Inside the parentheses: the table's own indexes, for the table and for its alias.
    for sql in [
        "SELECT * FROM orders USE INDEX ($0)",
        "SELECT * FROM orders o FORCE KEY ($0)",
        "SELECT * FROM events e JOIN orders AS o IGNORE INDEX ($0) ON o.id = e.id",
    ] {
        let items = complete_mysql(sql);
        assert_eq!(
            labels(&items, 5),
            ["orders_customer", "PRIMARY"],
            "{sql}: {:?}",
            labels(&items, 10)
        );
    }
    // Nothing to hint on PostgreSQL.
    assert!(!has(&complete("SELECT * FROM orders $0"), "USE INDEX"));
}

#[test]
fn on_duplicate_key_update_offers_the_target_tables_columns() {
    for sql in [
        "INSERT INTO orders (id) VALUES (1) ON DUPLICATE KEY UPDATE $0",
        "INSERT INTO orders (id) VALUES (1) ON DUPLICATE KEY UPDATE total = VALUES(total), $0",
    ] {
        let items = complete_mysql(sql);
        for want in ["total", "customer_id"] {
            assert!(
                has(&items, want),
                "{sql}: {want} not in {:?}",
                labels(&items, 20)
            );
        }
    }
    // Another table's columns are not the target's.
    assert!(!has(
        &complete_mysql("INSERT INTO orders (id) VALUES (1) ON DUPLICATE KEY UPDATE $0"),
        "doc"
    ));
}

#[test]
fn a_json_path_is_offered_after_the_arrow_and_is_a_valid_path() {
    for arrow in ["->", "->>"] {
        let items = complete_mysql(&format!("SELECT doc{arrow}$0 FROM events"));
        let paths: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(paths, ["'$.'", "'$[0]'", "'$.*'"], "{arrow}");
        // Skeletons, completed by typing: the path inside the quotes is what the server reads.
        for item in &items {
            let inner = item.insert_text.trim_matches('\'');
            let filled = inner.replace("$.", "$.key").replace("$.key*", "$.*");
            assert!(
                crate::jsonpath::validate(&filled).is_ok(),
                "{}: {filled}",
                item.label
            );
        }
        // The caret waits inside the quotes after `$.`.
        assert_eq!(items[0].caret, Some("'$.".len()));
    }
}

#[test]
fn names_that_need_quotes_are_backticked_not_double_quoted() {
    let items = complete_mysql("SELECT $0 FROM orders");
    let note = &items[position(&items, "order note")];
    assert_eq!(note.insert_text, "`order note`");
    // MySQL names keep their case unquoted.
    let tables = complete_mysql("SELECT * FROM $0");
    assert_eq!(tables[position(&tables, "Mixed")].insert_text, "Mixed");
}
