//! Name resolution under MySQL's rules (phase 16g): the case rule for tables and databases comes
//! from `lower_case_table_names`, columns and aliases never care, `USE` moves the default
//! database, and `@x`/`@@x` are never names to resolve.

use std::sync::Arc;

use saveslot_core::{EngineKind, NameRules};
use saveslot_sql::{Dialect, MySqlSyntax};

use crate::fixtures::ModelBuilder;
use crate::*;

fn model() -> Arc<ModelSnapshot> {
    ModelBuilder::new(EngineKind::MySql)
        .table(
            "shop",
            "Orders",
            &[("Id", "int"), ("Total", "decimal(10,2)")],
        )
        .table("shop", "users", &[("id", "int"), ("email", "varchar(40)")])
        .table("other", "audit", &[("id", "int"), ("note", "text")])
        .build()
}

fn analyse(sql: &str, lower_case_table_names: u8) -> Analysis {
    Analysis::new(
        sql,
        Dialect::MySql(MySqlSyntax::default()),
        model(),
        FileContext {
            name_rules: Some(NameRules {
                lower_case_table_names,
                default_schema: Some("shop".into()),
            }),
            ..FileContext::default()
        },
    )
}

fn resolved(a: &Analysis, sql: &str) -> Vec<String> {
    let db = a.snapshot().database();
    let ix = a.snapshot().index();
    a.references()
        .iter()
        .map(|r| {
            let what = match &r.resolved {
                Resolved::Object(id) => ix
                    .locate(db, id)
                    .map_or("?".into(), |(s, o)| format!("{s}.{}", o.meta.name)),
                Resolved::Column { name, .. } => format!("column {name}"),
                Resolved::NotFound => "!".into(),
                Resolved::Unknown => "?".into(),
                other => format!("{other:?}"),
            };
            format!("{} => {what}", &sql[r.range.clone()])
        })
        .collect()
}

#[test]
fn table_names_are_case_sensitive_when_lower_case_table_names_is_zero() {
    let sql = "select * from Orders; select * from orders; select * from shop.ORDERS";
    assert_eq!(
        resolved(&analyse(sql, 0), sql),
        ["Orders => shop.Orders", "orders => !", "shop.ORDERS => !"]
    );
    // The database name is exact too: no database called SHOP, so nothing can be said.
    let sql = "select * from SHOP.Orders";
    assert_eq!(resolved(&analyse(sql, 0), sql), ["SHOP.Orders => ?"]);
}

#[test]
fn table_names_ignore_case_when_lower_case_table_names_is_one_or_two() {
    let sql = "select * from ORDERS; select * from Shop.orders; select * from USERS";
    for rule in [1, 2] {
        assert_eq!(
            resolved(&analyse(sql, rule), sql),
            [
                "ORDERS => shop.Orders",
                "Shop.orders => shop.Orders",
                "USERS => shop.users"
            ],
            "lower_case_table_names = {rule}"
        );
    }
}

#[test]
fn columns_stay_case_insensitive_whatever_the_table_rule() {
    let sql = "select U.EMAIL, u.Id from users u";
    for rule in [0, 1, 2] {
        let got = resolved(&analyse(sql, rule), sql);
        assert!(
            got.contains(&"U.EMAIL => column email".to_string())
                && got.contains(&"u.Id => column id".to_string()),
            "lower_case_table_names = {rule}: {got:?}"
        );
    }
}

#[test]
fn use_changes_the_default_schema_for_following_statements() {
    let sql =
        "select * from audit; use other; select * from audit; use `shop`; select * from users";
    let a = analyse(sql, 0);
    assert_eq!(
        resolved(&a, sql),
        ["audit => !", "audit => other.audit", "users => shop.users"]
    );
    let paths: Vec<_> = a
        .statements()
        .iter()
        .map(|s| s.search_path.clone())
        .collect();
    assert_eq!(paths[0], ["shop"]);
    assert_eq!(paths[2], ["other"]);
    assert_eq!(paths[4], ["shop"]);
}

#[test]
fn schema_qualified_names_resolve() {
    let sql = "select a.note from other.audit a join shop.users u on u.id = a.id";
    let got = resolved(&analyse(sql, 0), sql);
    assert!(
        got.contains(&"other.audit => other.audit".to_string()),
        "{got:?}"
    );
    assert!(
        got.contains(&"shop.users => shop.users".to_string()),
        "{got:?}"
    );
    assert!(got.iter().all(|g| !g.ends_with("=> !")), "{got:?}");
}

#[test]
fn variables_are_not_reported_unresolved() {
    let sql = "set @n := 3; select @n, @@session.sql_mode, @@global.max_connections, @@autocommit, id from users where id > @n";
    let a = analyse(sql, 0);
    let got = resolved(&a, sql);
    assert!(got.iter().all(|g| !g.ends_with("=> !")), "{got:?}");
    assert!(
        diagnostics(&a)
            .iter()
            .all(|d| !d.message.to_lowercase().contains("unknown")),
        "{:?}",
        diagnostics(&a)
    );
}

#[test]
fn without_name_rules_nothing_is_reported_missing() {
    // A session that has not told us its rules: stay lenient rather than flag a name wrongly.
    let sql = "select * from ORDERS";
    let a = Analysis::new(
        sql,
        Dialect::MySql(MySqlSyntax::default()),
        model(),
        FileContext::default(),
    );
    assert!(resolved(&a, sql).iter().all(|g| !g.ends_with("=> !")));
}
