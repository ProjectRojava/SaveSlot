//! Resolution, typing and script-state tests. A reference is shown as `source text => meaning`.

use std::sync::Arc;

use saveslot_core::EngineKind;
use saveslot_sql::Dialect;

use crate::fixtures::{ModelBuilder, shop};
use crate::*;

fn run(sql: &str, dialect: Dialect, model: Arc<ModelSnapshot>) -> Analysis {
    Analysis::new(sql, dialect, model, FileContext::default())
}

fn pg(sql: &str) -> Analysis {
    run(sql, Dialect::Postgres, shop(EngineKind::Postgres))
}

fn lite(sql: &str) -> Analysis {
    run(sql, Dialect::Sqlite, shop(EngineKind::Sqlite))
}

fn describe(a: &Analysis, r: &Resolved) -> String {
    let db = a.snapshot().database();
    let ix = a.snapshot().index();
    let owner = |o: &ColumnOwner| match o {
        ColumnOwner::Object(id) => ix.get(db, id).map_or("?".into(), |o| o.meta.name.clone()),
        ColumnOwner::Local(n) => format!("local:{n}"),
        ColumnOwner::Derived(Some(n)) => format!("derived:{n}"),
        ColumnOwner::Derived(None) => "derived".into(),
    };
    match r {
        Resolved::Object(id) => ix
            .locate(db, id)
            .map_or("?".into(), |(s, o)| format!("{s}.{}", o.meta.name)),
        Resolved::Column { owner: o, name, ty } => format!("{}.{name}:{ty:?}", owner(o)),
        Resolved::CteColumn { cte, name, ty } => format!("cte:{cte}.{name}:{ty:?}"),
        Resolved::Alias { name, .. } => format!("alias:{name}"),
        Resolved::Local { name } => format!("local:{name}"),
        Resolved::Cte { name } => format!("cte:{name}"),
        Resolved::Unknown => "?".into(),
        Resolved::NotFound => "!".into(),
        Resolved::Ambiguous(v) => format!(
            "ambiguous[{}]",
            v.iter()
                .map(|r| describe(a, r))
                .collect::<Vec<_>>()
                .join("|")
        ),
    }
}

fn shown(a: &Analysis, sql: &str) -> Vec<String> {
    a.references()
        .iter()
        .map(|r| format!("{} => {}", &sql[r.range.clone()], describe(a, &r.resolved)))
        .collect()
}

fn refs_pg(sql: &str) -> Vec<String> {
    shown(&pg(sql), sql)
}

fn eq(got: Vec<String>, want: &[&str]) {
    assert_eq!(got, want.iter().map(|s| s.to_string()).collect::<Vec<_>>());
}

#[test]
fn qualified_and_aliased_names_resolve_to_model_columns() {
    eq(
        refs_pg(
            "select u.email, o.total from users u join orders o on o.user_id = u.id where o.status = 'x'",
        ),
        &[
            "u.email => users.email:Text",
            "o.total => orders.total:Numeric",
            "users => public.users",
            "orders => public.orders",
            "o.user_id => orders.user_id:Int",
            "u.id => users.id:Int",
            "o.status => orders.status:Text",
        ],
    );
}

#[test]
fn bare_names_are_unique_ambiguous_or_missing() {
    eq(
        refs_pg("select email from users"),
        &["email => users.email:Text", "users => public.users"],
    );
    let ambiguous = refs_pg("select id from users u, orders o");
    assert!(
        ambiguous[0].starts_with("id => ambiguous[users.id:Int|orders.id:Int]"),
        "{ambiguous:?}"
    );
    eq(
        refs_pg("select nope from users"),
        &["nope => !", "users => public.users"],
    );
    eq(
        refs_pg("select u.nope from users u"),
        &["u.nope => !", "users => public.users"],
    );
    eq(refs_pg("select * from nothing"), &["nothing => !"]);
    eq(refs_pg("select * from other.users"), &["other.users => ?"]);
}

#[test]
fn an_empty_model_never_reports_not_found() {
    let sql = "select a.b, c from t a join u on u.x = a.y";
    let a = run(
        sql,
        Dialect::Postgres,
        Arc::new(ModelSnapshot::empty(EngineKind::Postgres)),
    );
    assert!(
        a.references()
            .iter()
            .all(|r| r.resolved == Resolved::Unknown),
        "{:?}",
        shown(&a, sql)
    );
}

#[test]
fn tables_with_unloaded_columns_prove_nothing() {
    eq(
        refs_pg("select anything from legacy_blob"),
        &["anything => ?", "legacy_blob => public.legacy_blob"],
    );
    // A `*` over them leaves the CTE's columns open.
    let sql = "with c as (select * from legacy_blob) select whatever from c";
    assert!(shown(&pg(sql), sql).contains(&"whatever => ?".to_string()));
}

#[test]
fn case_folding_follows_the_engine() {
    eq(
        refs_pg("select EMAIL, \"Email\" from USERS"),
        &[
            "EMAIL => users.email:Text",
            "\"Email\" => !",
            "USERS => public.users",
        ],
    );
    let sql = "select EMAIL, \"Email\" from USERS";
    eq(
        shown(&lite(sql), sql),
        &[
            "EMAIL => users.email:Text",
            "\"Email\" => users.email:Text",
            "USERS => main.users",
        ],
    );
}

#[test]
fn ctes_expose_their_columns() {
    eq(
        refs_pg("with c as (select id, email from users) select c.email, id from c"),
        &[
            "id => users.id:Int",
            "email => users.email:Text",
            "users => public.users",
            "c.email => cte:c.email:Text",
            "id => cte:c.id:Int",
            "c => cte:c",
        ],
    );
    eq(
        refs_pg("with c(x, y) as (select id, email from users) select x, y from c"),
        &[
            "id => users.id:Int",
            "email => users.email:Text",
            "users => public.users",
            "x => cte:c.x:Int",
            "y => cte:c.y:Text",
            "c => cte:c",
        ],
    );
    // A later CTE sees an earlier one; an earlier one does not see a later one.
    let sql = "with a as (select id from users), b as (select id from a) select id from b";
    assert!(shown(&pg(sql), sql).contains(&"a => cte:a".to_string()));
    let sql = "with a as (select * from b), b as (select 1 as n) select * from a";
    assert!(
        shown(&pg(sql), sql).contains(&"b => !".to_string()),
        "{:?}",
        shown(&pg(sql), sql)
    );
}

#[test]
fn recursive_ctes_see_themselves() {
    let sql = "with recursive t(n) as (select 1 union all select n + 1 from t where n < 5) select n from t";
    let got = shown(&pg(sql), sql);
    assert!(got.contains(&"n => cte:t.n:Int".to_string()), "{got:?}");
    assert!(got.iter().all(|r| !r.ends_with("=> !")), "{got:?}");
    // Each name is recorded once, not once per analysis pass.
    assert_eq!(
        got.iter().filter(|r| r.starts_with("t =>")).count(),
        2,
        "{got:?}"
    );
    // Without RECURSIVE the CTE does not exist inside its own body.
    let sql = "with t as (select 1 as n union all select n from t) select n from t";
    assert!(shown(&pg(sql), sql).iter().any(|r| r == "t => !"));
}

#[test]
fn derived_tables_and_column_aliases() {
    eq(
        refs_pg("select d.sum from (select sum(total) from orders) d"),
        &[
            "d.sum => derived:d.sum:Numeric",
            "sum => ?",
            "total => orders.total:Numeric",
            "orders => public.orders",
        ],
    );
    let sql = "select x, d.y from (select id, email from users) d (x, y)";
    let got = shown(&pg(sql), sql);
    assert_eq!(
        &got[..2],
        ["x => derived:d.x:Int", "d.y => derived:d.y:Text"]
    );
    // The inner names are hidden behind the alias.
    let sql = "select id from (select id from users) d(x)";
    assert_eq!(shown(&pg(sql), sql)[0], "id => !");
}

#[test]
fn lateral_sees_earlier_items_and_plain_subqueries_do_not() {
    let sql =
        "select * from users u, lateral (select count(*) from orders o where o.user_id = u.id) c";
    let got = shown(&pg(sql), sql);
    assert!(got.contains(&"u.id => users.id:Int".to_string()), "{got:?}");
    let sql = "select * from users u, (select count(*) from orders o where o.user_id = u.id) c";
    let got = shown(&pg(sql), sql);
    assert!(got.contains(&"u.id => !".to_string()), "{got:?}");
}

#[test]
fn correlated_subqueries_see_the_outer_query() {
    let sql = "select * from users u where exists (select 1 from orders o where o.user_id = u.id) and u.id in (select user_id from orders)";
    let got = shown(&pg(sql), sql);
    assert!(got.contains(&"u.id => users.id:Int".to_string()), "{got:?}");
    assert!(got.iter().all(|r| !r.ends_with("=> !")), "{got:?}");
    // An inner name shadows the outer one.
    let sql = "select (select max(id) from orders) from users";
    assert!(shown(&pg(sql), sql).contains(&"id => orders.id:Int".to_string()));
}

#[test]
fn using_and_natural_merge_columns() {
    let sql = "select id from users join orders using (id)";
    let got = shown(&pg(sql), sql);
    assert_eq!(got[0], "id => users.id:Int", "{got:?}");
    let sql = "select id from users natural join orders";
    assert_eq!(shown(&pg(sql), sql)[0], "id => users.id:Int");
    // Qualified use of a merged column still works; the other columns stay ambiguous-free.
    let sql = "select orders.id, total from users join orders using (id)";
    let got = shown(&pg(sql), sql);
    assert_eq!(
        &got[..2],
        [
            "orders.id => orders.id:Int",
            "total => orders.total:Numeric"
        ]
    );
    let sql = "select id from users join orders on users.id = orders.user_id";
    assert!(shown(&pg(sql), sql)[0].starts_with("id => ambiguous"));
}

#[test]
fn select_aliases_are_visible_in_order_by_and_group_by() {
    let sql = "select email as e, count(*) as n from users group by e order by n desc, 1";
    let got = shown(&pg(sql), sql);
    assert!(got.contains(&"e => alias:e".to_string()), "{got:?}");
    assert!(got.contains(&"n => alias:n".to_string()), "{got:?}");
    // An input column wins over an output name of the same text in GROUP BY.
    let sql = "select id + 1 as id from users group by id";
    assert!(shown(&pg(sql), sql).contains(&"id => users.id:Int".to_string()));
    // Set operations order by the output names of the first branch.
    let sql = "select id as k from users union select user_id from orders order by k";
    assert!(
        shown(&pg(sql), sql)
            .iter()
            .any(|r| r.starts_with("k =>") && !r.ends_with("!"))
    );
}

#[test]
fn dml_resolves_against_its_target() {
    let sql = "update users set email = 'a' where id = 1 returning name";
    let got = shown(&pg(sql), sql);
    assert!(
        got.contains(&"email => users.email:Text".to_string()),
        "{got:?}"
    );
    assert!(
        got.contains(&"name => users.name:Text".to_string()),
        "{got:?}"
    );
    let sql = "update users u set email = o.status from orders o where o.user_id = u.id";
    assert!(shown(&pg(sql), sql).iter().all(|r| !r.ends_with("=> !")));
    let sql = "update users set nope = 1";
    assert!(shown(&pg(sql), sql).contains(&"nope => !".to_string()));
    let sql =
        "delete from orders using users where orders.user_id = users.id and users.email = 'x'";
    assert!(shown(&pg(sql), sql).iter().all(|r| !r.ends_with("=> !")));
    let sql = "insert into users (id, email) select id, status from orders on conflict (id) do update set email = excluded.email";
    let got = shown(&pg(sql), sql);
    assert!(
        got.contains(&"excluded.email => users.email:Text".to_string()),
        "{got:?}"
    );
    assert!(got.iter().all(|r| !r.ends_with("=> !")), "{got:?}");
    let sql = "insert into users (id, bogus) values (1, 2)";
    assert!(shown(&pg(sql), sql).contains(&"bogus => !".to_string()));
}

#[test]
fn an_insert_sees_its_table_once_and_excluded_only_in_do_update() {
    // The column list, the conflict target, a `SET` target and `RETURNING` name the table's own
    // columns.
    let sql = "insert into users (id, email) values (1, 'x') on conflict (id) where id > 0 do update set email = excluded.email where users.id > 0 returning id, email";
    for dialect in [Dialect::Postgres, Dialect::CockroachDb, Dialect::Sqlite] {
        let got = shown(&run(sql, dialect, shop(EngineKind::Postgres)), sql);
        assert!(
            got.iter()
                .all(|r| !r.contains("ambiguous") && !r.ends_with("=> !")),
            "{dialect:?}: {got:?}"
        );
    }
    // PostgreSQL and CockroachDB refuse a bare name in the new value or the condition; SQLite
    // takes it as the table's column.
    let sql =
        "insert into users (id) values (1) on conflict (id) do update set id = id + 1 where id > 0";
    for (dialect, wanted) in [
        (Dialect::Postgres, 2),
        (Dialect::CockroachDb, 2),
        (Dialect::Sqlite, 0),
    ] {
        let got = shown(&run(sql, dialect, shop(EngineKind::Postgres)), sql);
        let ambiguous = got.iter().filter(|r| r.contains("ambiguous")).count();
        assert_eq!(ambiguous, wanted, "{dialect:?}: {got:?}");
    }
    // `excluded` means nothing outside `DO UPDATE`.
    let sql = "insert into users (id) values (1) returning excluded.id";
    let got = shown(&pg(sql), sql);
    assert!(
        !got.contains(&"excluded.id => users.id:Int".to_string()),
        "{got:?}"
    );
}

#[test]
fn search_path_changes_what_unqualified_names_mean() {
    let sql = "select * from log; set search_path = audit, public; select * from log; reset search_path; select * from log";
    let got = shown(&pg(sql), sql);
    assert_eq!(got, ["log => !", "log => audit.log", "log => !"]);
    let a = pg(sql);
    assert_eq!(a.statements()[0].search_path, ["public"]);
    assert_eq!(a.statements()[2].search_path, ["audit", "public"]);
    // The host's starting path counts.
    let a = Analysis::new(
        "select * from log",
        Dialect::Postgres,
        shop(EngineKind::Postgres),
        FileContext {
            search_path: vec!["audit".into()],
            default_database: None,
            version: 0,
            ..FileContext::default()
        },
    );
    assert_eq!(describe(&a, &a.references()[0].resolved), "audit.log");
    let sql = "set search_path to 'audit, public'; select * from log";
    assert_eq!(shown(&pg(sql), sql), ["log => audit.log"]);
}

#[test]
fn tables_the_script_creates_are_visible_to_later_statements() {
    let sql = "create temp table scratch (a int, B text); select b, a from scratch; drop table scratch; select * from scratch";
    let got = shown(&pg(sql), sql);
    assert!(
        got.contains(&"b => local:scratch.b:Text".to_string()),
        "{got:?}"
    );
    assert!(
        got.contains(&"a => local:scratch.a:Int".to_string()),
        "{got:?}"
    );
    assert_eq!(got.last().unwrap(), "scratch => !");
    let sql = "create table t2 as select email, id from users; select email from t2";
    let got = shown(&pg(sql), sql);
    assert!(
        got.contains(&"email => local:t2.email:Text".to_string()),
        "{got:?}"
    );
    // Used before it is created: not there yet.
    let sql = "select * from later; create table later (a int)";
    assert_eq!(shown(&pg(sql), sql)[0], "later => !");
    // An ALTER makes the column list unreliable.
    let sql = "create table t3 (a int); alter table t3 add column b int; select b from t3";
    assert!(shown(&pg(sql), sql).contains(&"b => ?".to_string()));
}

#[test]
fn psql_variables_are_collected() {
    let a = pg("\\set limit 5\n\\set name 'x'\n\\unset name\nselect 1");
    assert_eq!(a.variables().iter().cloned().collect::<Vec<_>>(), ["limit"]);
}

#[test]
fn functions_resolve_by_arity_and_type() {
    let sql = "select total_of(1), fmt(1), fmt(null), fmt(email), total_of(), nosuch(1) from users";
    let a = pg(sql);
    let got: Vec<String> = a
        .references()
        .iter()
        .filter(|r| r.kind == RefKind::Function)
        .map(|r| format!("{} => {}", &sql[r.range.clone()], describe(&a, &r.resolved)))
        .collect();
    assert_eq!(got[0], "total_of => public.total_of");
    assert_eq!(got[1], "fmt => public.fmt");
    assert_eq!(
        got[2], "fmt => ?",
        "an untyped argument fits both: unknown, not an error"
    );
    assert_eq!(got[3], "fmt => public.fmt");
    assert_eq!(got[4], "total_of => ?");
    assert_eq!(got[5], "nosuch => ?");
    let a = pg(sql);
    let ty = |text: &str| {
        let i = sql.find(text).unwrap();
        a.type_of(i..i + text.len())
    };
    assert_eq!(ty("total_of(1)"), Ty::Numeric);
    assert_eq!(ty("fmt(1)"), Ty::Text);
}

#[test]
fn functions_in_from_expose_their_columns() {
    eq(
        refs_pg("select label, g.i from labels(1), generate_series(1, 3) as g(i)"),
        &[
            "label => derived:labels.label:Text",
            "g.i => derived:g.i:Int",
            "labels => public.labels",
            "generate_series => ?",
        ],
    );
    let sql = "select email from make_user('a')";
    assert_eq!(
        shown(&pg(sql), sql)[0],
        "email => derived:make_user.email:Text"
    );
}

#[test]
fn expression_types() {
    let sql = "select id + 1, email || 'x', count(*), sum(total), now(), cast(id as text), id::numeric, total > 5, 'a', 1.5, true, case when id > 1 then email else null end, array[1,2], (select max(total) from orders), coalesce(name, 'x'), created_at - created_at, created_at::date, exists (select 1) from users, (select total from orders) o";
    let a = pg(sql);
    let ty = |text: &str| {
        let i = sql.find(text).unwrap_or_else(|| panic!("{text}"));
        a.type_of(i..i + text.len())
    };
    assert_eq!(ty("id + 1"), Ty::Int);
    assert_eq!(ty("email || 'x'"), Ty::Text);
    assert_eq!(ty("count(*)"), Ty::Int);
    assert_eq!(ty("sum(total)"), Ty::Numeric);
    assert_eq!(ty("now()"), Ty::TimestampTz);
    assert_eq!(ty("cast(id as text)"), Ty::Text);
    assert_eq!(ty("id::numeric"), Ty::Numeric);
    assert_eq!(ty("total > 5"), Ty::Bool);
    assert_eq!(ty("'a'"), Ty::Text);
    assert_eq!(ty("1.5"), Ty::Numeric);
    assert_eq!(ty("true"), Ty::Bool);
    assert_eq!(ty("case when id > 1 then email else null end"), Ty::Text);
    assert_eq!(ty("array[1,2]"), Ty::Array(Box::new(Ty::Int)));
    assert_eq!(ty("(select max(total) from orders)"), Ty::Numeric);
    assert_eq!(ty("coalesce(name, 'x')"), Ty::Text);
    assert_eq!(ty("created_at - created_at"), Ty::Interval);
    assert_eq!(ty("created_at::date"), Ty::Date);
    assert_eq!(ty("exists (select 1)"), Ty::Bool);
}

#[test]
fn system_columns_and_niladic_keywords_are_not_errors() {
    let sql = "select ctid, current_user, current_date from users";
    assert!(shown(&pg(sql), sql).iter().all(|r| !r.ends_with("=> !")));
    let sql = "select rowid, _rowid_ from users";
    assert!(shown(&lite(sql), sql).iter().all(|r| !r.ends_with("=> !")));
    let sql = "select rowid from users";
    assert!(shown(&pg(sql), sql)[0].ends_with("=> !"));
}

#[test]
fn composite_fields_and_unloaded_qualifiers_are_unknown() {
    let sql = "select (u).email, u.email.x from users u";
    // `u.email.x` selects a field of a text column: the engine decides; we do not complain.
    let got = shown(&pg(sql), sql);
    assert!(got.iter().all(|r| !r.contains("=> !")), "{got:?}");
}

#[test]
fn statements_carry_class_targets_and_ranges() {
    let sql = "select 1; update users set name = 'x'; delete from orders where id = 3; drop table old; begin";
    let a = pg(sql);
    let classes: Vec<_> = a.statements().iter().map(|s| s.class).collect();
    assert_eq!(
        classes,
        [
            StatementClass::Read,
            StatementClass::Write { bounded: false },
            StatementClass::Write { bounded: true },
            StatementClass::Ddl,
            StatementClass::Transaction,
        ]
    );
    assert_eq!(a.statements()[1].targets[0].name.text, "users");
    assert_eq!(
        &sql[a.statements()[2].range.clone()],
        "delete from orders where id = 3"
    );
    assert_eq!(
        a.statement_at(sql.find("name").unwrap()).unwrap().class,
        StatementClass::Write { bounded: false }
    );
    // Between statements, the previous one.
    assert_eq!(
        a.statement_at(sql.find("; drop").unwrap() + 1)
            .unwrap()
            .class,
        StatementClass::Write { bounded: true }
    );
    assert_eq!(a.statements().len(), 5);
}

#[test]
fn scope_at_lists_what_a_name_at_the_caret_can_mean() {
    let sql = "select  from users u join orders o on true where exists (select 1 from order_items i where i.order_id = o.id)";
    let a = pg(sql);
    let names = |off: usize| {
        a.sources_at(off)
            .iter()
            .map(|v| format!("{}@{}", v.source.name.clone().unwrap_or_default(), v.depth))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(7),
        ["users@0", "orders@0"].map(|s| s.replace("users", "u").replace("orders", "o"))
    );
    let inner = sql.find("i.order_id").unwrap();
    assert_eq!(names(inner), ["i@0", "u@1", "o@1"]);
    let sql = "with c as (select 1 as n) select  from c";
    let a = pg(sql);
    assert_eq!(a.ctes_at(sql.find("  from").unwrap() + 1)[0].name, "c");
}

#[test]
fn the_reference_at_the_caret() {
    let sql = "select u.email from users u";
    let a = pg(sql);
    let r = a.reference_at(sql.find("email").unwrap() + 2).unwrap();
    assert_eq!(&sql[r.range.clone()], "u.email");
    // The end of a name counts, where the caret sits after typing it.
    assert!(a.reference_at(sql.find(" from").unwrap()).is_some());
    assert!(a.reference_at(0).is_none());
}

#[test]
fn half_typed_text_still_resolves_what_is_there() {
    let sql = "select u. from users u where u.id = ";
    let a = pg(sql);
    assert!(!a.syntax_errors().is_empty());
    let got = shown(&a, sql);
    assert!(got.contains(&"u.id => users.id:Int".to_string()), "{got:?}");
    assert!(
        got.contains(&"users => public.users".to_string()),
        "{got:?}"
    );
    assert_eq!(
        a.sources_at(sql.find("u.").unwrap() + 2)[0]
            .source
            .name
            .as_deref(),
        Some("u")
    );
}

#[test]
fn engines_without_search_paths_use_main() {
    let sql = "select email from users; attach 'x.db' as other; select * from other.t";
    let got = shown(&lite(sql), sql);
    assert_eq!(got[0], "email => users.email:Text");
    assert_eq!(got.last().unwrap(), "other.t => ?");
}

#[test]
fn unknown_statements_are_opaque_and_unanalysed() {
    let a = pg("frobnicate users; select 1");
    assert_eq!(a.statements()[0].class, StatementClass::Unknown);
    assert!(a.references().is_empty());
}

#[test]
fn a_model_of_ten_thousand_tables_resolves_names() {
    let model = crate::fixtures::large(EngineKind::Postgres);
    let mut sql = String::from("select ");
    let mut from = String::new();
    for i in 0..60 {
        let (s, t) = (i % 40, i);
        if i > 0 {
            sql.push_str(", ");
            from.push_str(" join ");
        } else {
            from.push_str(" from ");
        }
        sql.push_str(&format!("t{i}.col_1"));
        from.push_str(&format!("schema_{s:02}.table_{s:02}_{:05} t{i}", t / 40));
        if i > 0 {
            from.push_str(&format!(" on t{i}.id = t{}.id", i - 1));
        }
    }
    sql.push_str(&from);
    let a = run(&sql, Dialect::Postgres, model);
    assert!(a.syntax_errors().is_empty(), "{:?}", a.syntax_errors());
    let missing: Vec<_> = a
        .references()
        .iter()
        .filter(|r| {
            r.resolved == Resolved::NotFound || matches!(r.resolved, Resolved::Ambiguous(_))
        })
        .map(|r| &sql[r.range.clone()])
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
    assert!(a.references().len() >= 180);
}

#[test]
fn a_200_line_statement_against_the_large_model_is_analysed_quickly() {
    let model = crate::fixtures::large(EngineKind::Postgres);
    let mut sql = String::from("select\n");
    for i in 0..100 {
        sql.push_str(&format!("  t{i}.col_1,\n"));
    }
    sql.push_str("  t0.id\nfrom schema_00.table_00_00000 t0\n");
    for i in 1..100 {
        let s = i % 40;
        sql.push_str(&format!(
            "join schema_{s:02}.table_{s:02}_{:05} t{i} on t{i}.id = t0.id\n",
            i / 40
        ));
    }
    assert!(sql.lines().count() >= 200);
    let started = std::time::Instant::now();
    let a = run(&sql, Dialect::Postgres, model);
    let elapsed = started.elapsed();
    eprintln!("analysis of {} lines: {elapsed:?}", sql.lines().count());
    assert!(a.syntax_errors().is_empty());
    assert!(
        a.references()
            .iter()
            .all(|r| r.resolved != Resolved::NotFound)
    );
    // A loose bound for a debug build on a busy machine; the real gate lands in 11m.
    assert!(elapsed.as_secs() < 5, "{elapsed:?}");
}

#[test]
fn hostile_chains_do_not_overflow_the_stack() {
    let n = 5000;
    let sums = format!("select {}", vec!["id"; n].join(" + "));
    let unions = vec!["select 1"; n].join(" union ");
    let joins = format!("select * from users a{}", " join users b on true".repeat(n));
    let nested = format!("select {}1{}", "(".repeat(500), ")".repeat(500));
    for sql in [sums, unions, joins, nested] {
        let a = pg(&sql);
        assert_eq!(a.statements().len(), 1);
    }
}

mod properties {
    use proptest::prelude::*;

    use super::*;

    const POOL: &[&str] = &[
        "select",
        "from",
        "where",
        "users",
        "orders",
        "u",
        "o",
        "id",
        "email",
        "total",
        "(",
        ")",
        ",",
        ".",
        "*",
        "join",
        "on",
        "using",
        "natural",
        "left",
        "lateral",
        "with",
        "recursive",
        "as",
        "union",
        "all",
        "insert",
        "into",
        "update",
        "set",
        "delete",
        "values",
        "returning",
        "order",
        "by",
        "group",
        "having",
        "limit",
        "1",
        "'x'",
        "=",
        "+",
        "::",
        "int",
        "case",
        "when",
        "then",
        "else",
        "end",
        "exists",
        "in",
        ";",
        "create",
        "table",
        "t",
        "drop",
        "search_path",
        "\"Id\"",
        "-- c\n",
        "/*",
        "$$",
        "\u{e9}",
        "begin",
        "truncate",
    ];

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(300))]

        #[test]
        fn analysis_never_panics_and_stays_in_bounds(
            tokens in proptest::collection::vec(proptest::sample::select(POOL), 0..60),
            dialect in prop_oneof![Just(Dialect::Postgres), Just(Dialect::CockroachDb), Just(Dialect::Sqlite)],
        ) {
            let sql = tokens.join(" ");
            let engine = if dialect == Dialect::Sqlite { EngineKind::Sqlite } else { EngineKind::Postgres };
            let a = run(&sql, dialect, shop(engine));
            for r in a.references() {
                prop_assert!(r.range.start <= r.range.end && r.range.end <= sql.len());
                prop_assert!(sql.is_char_boundary(r.range.start) && sql.is_char_boundary(r.range.end));
            }
            for s in a.statements() {
                prop_assert!(s.range.end <= sql.len());
            }
            for off in 0..=sql.len().min(40) {
                let _ = a.sources_at(off);
                let _ = a.reference_at(off);
                let _ = a.statement_at(off);
            }
        }
    }
}

#[test]
fn builder_models_resolve_like_the_shop() {
    let model = ModelBuilder::new(EngineKind::Postgres)
        .table("public", "t", &[("a", "int")])
        .build();
    let sql = "select a from t";
    let a = run(sql, Dialect::Postgres, model);
    assert_eq!(shown(&a, sql), ["a => t.a:Int", "t => public.t"]);
}
