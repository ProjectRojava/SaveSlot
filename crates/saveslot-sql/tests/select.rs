//! Query grammar: valid constructs parse without errors, and the trees have the expected shape.

use saveslot_sql::{Dialect, MySqlSyntax, SyntaxElement, SyntaxKind, SyntaxNode, parse};

/// `KIND(child child …)` with token text for leaves, trivia skipped: stable and readable.
fn sexp(node: &SyntaxNode) -> String {
    fn go(el: SyntaxElement, out: &mut String) {
        match el {
            rowan::NodeOrToken::Node(n) => {
                out.push_str(&format!("{:?}(", n.kind()));
                let mut first = true;
                for c in n.children_with_tokens() {
                    if c.kind().is_trivia() {
                        continue;
                    }
                    if !first {
                        out.push(' ');
                    }
                    first = false;
                    go(c, out);
                }
                out.push(')');
            }
            rowan::NodeOrToken::Token(t) => out.push_str(&format!("{:?}", t.text())),
        }
    }
    let mut s = String::new();
    go(rowan::NodeOrToken::Node(node.clone()), &mut s);
    s
}

fn tree(sql: &str, dialect: Dialect) -> (String, Vec<String>) {
    let p = parse(sql, dialect);
    assert_eq!(p.syntax().text().to_string(), sql, "lossless: {sql}");
    let stmt = p.syntax().first_child().expect("a statement");
    (
        sexp(&stmt),
        p.errors().iter().map(|e| e.message.clone()).collect(),
    )
}

fn clean(sql: &str) {
    clean_in(sql, Dialect::Postgres);
}

fn clean_in(sql: &str, dialect: Dialect) {
    let p = parse(sql, dialect);
    assert_eq!(p.syntax().text().to_string(), sql);
    assert!(p.errors().is_empty(), "{sql}\n  {:?}", p.errors());
    for stmt in p.syntax().children() {
        assert_eq!(stmt.kind(), SyntaxKind::SELECT_STMT, "{sql}");
        assert!(
            !stmt.descendants().any(|n| n.kind() == SyntaxKind::ERROR),
            "{sql}"
        );
    }
}

#[test]
fn simple_select_shape() {
    let (t, e) = tree("select a, b as c from t x where a = 1", Dialect::Postgres);
    assert!(e.is_empty(), "{e:?}");
    assert_eq!(
        t,
        "SELECT_STMT(SELECT_CORE(\"select\" SELECT_CLAUSE(SELECT_ITEM(COLUMN_REF(\"a\")) \",\" \
         SELECT_ITEM(COLUMN_REF(\"b\") ALIAS(\"as\" \"c\"))) FROM_CLAUSE(\"from\" \
         TABLE_REF(\"t\" ALIAS(\"x\"))) WHERE_CLAUSE(\"where\" BIN_EXPR(COLUMN_REF(\"a\") \"=\" \
         LITERAL(\"1\")))))"
    );
}

#[test]
fn operator_precedence_follows_postgres() {
    // * binds tighter than +, and unary minus tighter than *, :: tighter than unary minus.
    let (t, _) = tree("select 1 + 2 * 3", Dialect::Postgres);
    assert!(
        t.contains("BIN_EXPR(LITERAL(\"1\") \"+\" BIN_EXPR(LITERAL(\"2\") \"*\" LITERAL(\"3\")))"),
        "{t}"
    );
    let (t, _) = tree("select -a::int", Dialect::Postgres);
    assert!(
        t.contains("PREFIX_EXPR(\"-\" TYPE_CAST(COLUMN_REF(\"a\") \"::\" TYPE_NAME(\"int\")))"),
        "{t}"
    );
    // NOT binds looser than comparison; AND tighter than OR.
    let (t, _) = tree("select not a = b or c and d", Dialect::Postgres);
    assert!(
        t.contains("BIN_EXPR(PREFIX_EXPR(\"not\" BIN_EXPR(COLUMN_REF(\"a\") \"=\" COLUMN_REF(\"b\"))) \"or\" BIN_EXPR(COLUMN_REF(\"c\") \"and\" COLUMN_REF(\"d\")))"),
        "{t}"
    );
    // Left associative.
    let (t, _) = tree("select a - b - c", Dialect::Postgres);
    assert!(
        t.contains(
            "BIN_EXPR(BIN_EXPR(COLUMN_REF(\"a\") \"-\" COLUMN_REF(\"b\")) \"-\" COLUMN_REF(\"c\"))"
        ),
        "{t}"
    );
    // BETWEEN's AND belongs to it; the outer AND is a separate operator.
    let (t, _) = tree("select a between 1 and 2 and b", Dialect::Postgres);
    assert!(
        t.contains("BIN_EXPR(BETWEEN_EXPR(") && t.ends_with("\"and\" COLUMN_REF(\"b\"))))))"),
        "{t}"
    );
    // Other operators bind looser than + but tighter than comparison.
    let (t, _) = tree("select a || b + c = d", Dialect::Postgres);
    assert!(
        t.contains("BIN_EXPR(BIN_EXPR(COLUMN_REF(\"a\") \"||\" BIN_EXPR(COLUMN_REF(\"b\") \"+\" COLUMN_REF(\"c\"))) \"=\" COLUMN_REF(\"d\"))"),
        "{t}"
    );
}

#[test]
fn expressions_parse_without_errors() {
    for sql in [
        "select 1",
        "select 1.5e3, 0x1F, 'a', E'a\\n', $$x$$, $1, null, true",
        "select a::int, cast(a as numeric(10, 2)), a::text[], b::timestamp(3) with time zone",
        "select x::character varying(10), y::double precision, z::interval year to month",
        "select case when a > 1 then 'x' when a < 0 then 'y' else 'z' end",
        "select case a when 1 then 2 end",
        "select array[1, 2, 3], array[[1, 2], [3, 4]], array(select 1), row(1, 2), (1, 2)",
        "select a[1], a[1:2], a[:2], a[1:], (r).f, (r).*, t.*, s.t.c",
        "select a is null, a is not null, a is distinct from b, a is not distinct from b, a is true",
        "select a isnull, a notnull",
        "select a between symmetric 1 and 2, a not between 1 and 2",
        "select a in (1, 2), a not in (select 1), a = any (array[1]), a = all (select 1), a < some (select 1)",
        "select a like 'x%' escape '!', a not ilike 'x', a similar to 'x', a not similar to 'y'",
        "select exists (select 1), not exists (select 1)",
        "select a collate \"C\", a at time zone 'utc', a collate pg_catalog.\"default\"",
        "select count(*), count(distinct a), sum(a) filter (where a > 1), max(a order by b)",
        "select f(a => 1, b := 2), f(variadic arr), percentile_cont(0.5) within group (order by a)",
        "select sum(a) over (partition by b order by c rows between unbounded preceding and current row)",
        "select sum(a) over w, rank() over (w range between 1 preceding and 2 following exclude ties)",
        "select extract(year from d), substring(s from 1 for 2), position('a' in s), trim(both ' ' from s)",
        "select overlay(s placing 'x' from 2 for 1), current_timestamp, current_date, localtime(3)",
        "select date '2024-01-01', interval '1 day', int '5'",
        "select a operator(pg_catalog.+) b, -a, +a, ~a, @ a, a !~ b, a -> 'k' ->> 'j', a @> b",
        "select (select 1), (select max(a) from t) + 1",
        "select left(s, 2), right(s, 2)",
        "select a.b.c.d",
        "select \"Quoted\".\"Col\", u&\"d\\0061t\"",
        "select 1 where 2 > 1 and not false or true",
    ] {
        clean(sql);
    }
}

#[test]
fn select_statement_forms_parse_without_errors() {
    for sql in [
        "select distinct a from t",
        "select distinct on (a, b) a, b from t order by a, b desc nulls last",
        "select all a from t",
        "select from t",
        "select",
        "select * from t",
        "select a into new_t from t",
        "select a into temp table new_t from t",
        "with c as (select 1) select * from c",
        "with recursive c(n) as (select 1 union all select n + 1 from c where n < 10) select n from c",
        "with a as materialized (select 1), b as not materialized (select 2) select * from a, b",
        "select 1 union select 2 intersect select 3 except all select 4",
        "(select 1) union (select 2) order by 1 limit 1",
        "((select 1))",
        "values (1, 'a'), (2, 'b')",
        "select * from (values (1, 2)) as v(a, b)",
        "table t",
        "select a from t group by a having count(*) > 1",
        "select a from t group by rollup (a, b), cube (c), grouping sets ((a), (b, c), ())",
        "select a from t group by all a",
        "select a from t order by a using <, b asc nulls first",
        "select a from t limit 10 offset 5",
        "select a from t limit all",
        "select a from t offset 5 rows fetch first 5 rows only",
        "select a from t fetch next row with ties",
        "select a from t for update",
        "select a from t for no key update of t skip locked",
        "select a from t for share of t, u nowait for key share",
        "select a from t window w as (partition by a), v as (w order by b)",
        "select * from a, b, c",
        "select * from a join b on a.id = b.id",
        "select * from a inner join b using (id)",
        "select * from a left join b on true",
        "select * from a left outer join b on true right join c on true full outer join d on true",
        "select * from a cross join b",
        "select * from a natural join b natural left join c",
        "select * from a join b using (id) as j",
        "select * from a join (b join c on true) on true",
        "select * from (select 1) s",
        "select * from (select 1) as s (x)",
        "select * from a, lateral (select * from b where b.id = a.id) l",
        "select * from a cross join lateral f(a.x) as f(y int)",
        "select * from generate_series(1, 3) with ordinality as g(n, i)",
        "select * from rows from (f(1), g(2)) as r(a, b)",
        "select * from only t, s.t as x, \"A\".\"B\"",
        "select * from t tablesample bernoulli (10) repeatable (1)",
        "select * from t as x(a, b)",
        "select * from (a cross join b)",
        "select a from t where a in (select b from u where u.c = t.c)",
        "select (select 1) as x, y from (select 2 y) z",
    ] {
        clean(sql);
    }
}

#[test]
fn cockroach_specific_forms() {
    for sql in [
        "select * from t as of system time '-10s'",
        "select * from t@idx",
        "select * from t@{force_index=idx} as x",
        "select * from t as x as of system time '-1m'",
        "select * from a join b@primary on true as of system time with_max_staleness('10s')",
    ] {
        clean_in(sql, Dialect::CockroachDb);
    }
    // Elsewhere `AS OF` is not special.
    let p = parse(
        "select * from t as of system time '-10s'",
        Dialect::Postgres,
    );
    assert!(!p.errors().is_empty());
}

#[test]
fn a_with_clause_in_front_of_dml_belongs_to_that_statement() {
    for sql in [
        "with d as (delete from t returning *) select * from d",
        "with i as (insert into t values (1) returning id) update u set a = 1",
    ] {
        let p = parse(sql, Dialect::Postgres);
        assert!(p.errors().is_empty(), "{sql}: {:?}", p.errors());
    }
    let p = parse(
        "with d as (delete from t returning *) delete from u",
        Dialect::Postgres,
    );
    assert_eq!(
        p.syntax().first_child().map(|n| n.kind()),
        Some(SyntaxKind::DELETE_STMT)
    );
}

/// Typing a query character by character: every prefix has a tree that keeps every byte, and no
/// prefix reports a pile of errors for the one thing that is unfinished.
#[test]
fn every_prefix_of_a_query_recovers_with_few_errors() {
    let queries = [
        "with c as (select a, b from t where a > 1) select c.a, count(*) over (partition by c.b order by c.a), sum(x) filter (where x > 0) from c left join u on u.id = c.a and u.k in (1, 2) where c.a between 1 and 2 group by c.a, c.b having count(*) > 1 order by 1 desc nulls last limit 10 offset 5",
        "select case when a is null then 'x' else b::text end, array[1, 2][1], (r).f, extract(year from d), a at time zone 'utc' from t, lateral (select 1) l union all select 1, 2 from v for update",
    ];
    let mut worst = (0, String::new());
    for q in queries {
        for end in (0..=q.len()).filter(|i| q.is_char_boundary(*i)) {
            let prefix = &q[..end];
            let p = parse(prefix, Dialect::Postgres);
            assert_eq!(p.syntax().text().to_string(), prefix);
            if p.errors().len() > worst.0 {
                worst = (p.errors().len(), prefix.to_owned());
            }
        }
    }
    assert!(worst.0 <= 3, "{} errors for {:?}", worst.0, worst.1);
}

/// `IGNORE NULLS` came with PostgreSQL 19; MySQL has only the other one.
#[test]
fn window_functions_can_say_what_to_do_with_nulls() {
    let mysql = Dialect::MySql(MySqlSyntax::default());
    let mariadb = Dialect::MySql(MySqlSyntax {
        mariadb: true,
        ..MySqlSyntax::default()
    });
    for (how, on) in [
        ("ignore", [Dialect::Postgres].as_slice()),
        ("respect", &[Dialect::Postgres, mysql]),
    ] {
        let sql = format!("select lag(a, 2) {how} nulls over (order by b) as x from t");
        for dialect in [
            Dialect::Postgres,
            Dialect::CockroachDb,
            Dialect::Sqlite,
            mysql,
            mariadb,
        ] {
            let clean = parse(&sql, dialect).errors().is_empty();
            assert_eq!(clean, on.contains(&dialect), "{dialect:?} {sql}");
        }
    }
    // Neither is a keyword elsewhere.
    clean("select f(a) ignore, respect from t");
}
