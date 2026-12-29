//! Formatter fixtures, style matrix and invariants.

use crate::invariants::check_format;
use proptest::prelude::*;
use saveslot_sql::{Dialect, parse};

use crate::format::format_statement_checked;
use crate::*;

fn fmt(sql: &str) -> String {
    format_text(sql, Dialect::Postgres, &FormatStyle::default())
}

fn with(sql: &str, style: &FormatStyle) -> String {
    format_text(sql, Dialect::Postgres, style)
}

/// Statements the formatter must handle without falling back to the text as written.
const FIXTURES: &[&str] = &[
    "select a, b from t where x = 1",
    "select * from t",
    "select distinct on (a) a, b from t order by a, b desc nulls last",
    "select t.*, count(*) filter (where x > 1) as n from t group by t.a having count(*) > 1",
    "with c as (select 1 as n), d as materialized (select n from c) select * from d",
    "with recursive r(n) as (select 1 union all select n + 1 from r where n < 5) select * from r",
    "select u.id, u.email from users u join orders o on o.user_id = u.id and o.total > 10 left join items i using (id) where u.active order by 1 limit 10 offset 5",
    "select a from t where a in (select b from u where u.c = t.c) and not exists (select 1 from v)",
    "select a from (select a from t) s where s.a between 1 and 2",
    "select case when a > 1 then 'x' when a < 0 then 'y' else 'z' end as c, coalesce(a, 0), cast(a as text), a::int[] from t",
    "select sum(x) over (partition by a order by b rows between unbounded preceding and current row) from t",
    "select a, b from t1 cross join t2, t3 natural join t4",
    "select 1 union select 2 intersect select 3 except select 4",
    "select * from t for update skip locked",
    "select -a, - -1, a - -1, not b, a || b, a -> 'k' ->> 'j', a @> b from t",
    "select $1, :name, ?, ?1 from t where a = $2",
    "select 'it''s', e'\\n', x'1F', 1_000, 0xff, 1.5e3 from t",
    "select \"Quoted Name\", \"a\"\"b\" from \"Some Table\" as \"T\"",
    "select array[1, 2, 3], row(1, 2), a[1], a[1:2], (a).b from t",
    "select * from generate_series(1, 10) as g(n) where g.n % 2 = 0",
    "insert into t (a, b) values (1, 'x'), (2, 'y') returning *",
    "insert into t select * from u on conflict do nothing",
    "insert into t values (1) on conflict (a) do select for update where t.b > 1 returning *",
    "select lag(a) ignore nulls over (order by b) from t",
    "insert into t default values",
    "update t set a = a + 1, b = default where id = 1 returning id",
    "update t set (a, b) = (1, 2) from u where t.id = u.id",
    "delete from t where id in (1, 2, 3)",
    "delete from t using u where t.id = u.id and u.gone",
    "create table t (id bigint primary key, name text not null default 'x', ref int references u (id), unique (name), check (id > 0))",
    "create unique index concurrently if not exists i on t (a, lower(b)) where a > 0",
    "alter table t add column c int, drop column d",
    "drop table if exists t cascade",
    "truncate t, u",
    "create view v as select a from t",
    "comment on table t is 'x'",
    "grant select on t to bob",
    "begin",
    "commit",
    "set search_path to a, b",
    "show all",
    "select 1 -- trailing\n",
    "-- leading\nselect 1",
    "select /* inline */ 1",
    "select a, -- one\n b, -- two\n c from t",
    "select a from t where -- why\n a = 1 and -- more\n b = 2",
    "select a from t /* block\nspanning lines */ where a = 1",
    "select 1;\n\n\n-- note\nselect 2;",
    "select 1; select 2",
    "create function f() returns int language sql as $$ select 1 $$",
    "select $q$ text\nwith newline $q$",
    "select 'multi\nline'",
    "do $$ begin null; end $$",
    "\\set x 1\nselect :x",
    "select from",
    "select a from t where",
    "select a, from t",
    "select ) from",
    "frobnicate the database",
    "select a from t; frobnicate; select b from u",
    "select * from a join b on a.x = b.x join c on c.y = b.y join d on d.z = c.z where a.v > 1 and (b.w < 2 or c.w > 3) and d.name like 'abc%' order by a.v, b.w desc",
    "select very_long_function_name(first_argument_value, second_argument_value, third_argument_value, fourth_argument_value) as result from some_table",
];

fn styles() -> Vec<FormatStyle> {
    let d = FormatStyle::default;
    vec![
        d(),
        FormatStyle {
            keyword_case: Case::Lower,
            identifier_case: Case::Upper,
            function_case: Case::Upper,
            ..d()
        },
        FormatStyle {
            keyword_case: Case::Preserve,
            identifier_case: Case::Lower,
            function_case: Case::Preserve,
            ..d()
        },
        FormatStyle {
            indent_size: 2,
            comma_position: CommaPosition::Leading,
            ..d()
        },
        FormatStyle {
            boolean_operator_position: OperatorPosition::Trailing,
            max_line_width: 40,
            ..d()
        },
        FormatStyle {
            align_aliases: true,
            align_set_equals: true,
            blank_lines_between_statements: 0,
            ..d()
        },
        FormatStyle {
            select_list: Wrap::Always,
            where_clause: Wrap::Always,
            join: Wrap::Always,
            values: Wrap::Always,
            blank_lines_between_statements: 3,
            ..d()
        },
        FormatStyle {
            select_list: Wrap::Never,
            where_clause: Wrap::Never,
            join: Wrap::Never,
            values: Wrap::Never,
            max_line_width: 400,
            ..d()
        },
    ]
}

fn dialects() -> [Dialect; 3] {
    [Dialect::Postgres, Dialect::Sqlite, Dialect::CockroachDb]
}

#[test]
fn cockroachdb_syntax_formats_too() {
    let sql = "select * from t as of system time '-1s' where a = 1";
    assert_eq!(
        format_text(sql, Dialect::CockroachDb, &FormatStyle::default()),
        "SELECT *\nFROM t AS OF SYSTEM TIME '-1s'\nWHERE a = 1"
    );
    let out = fmt(sql);
    assert_eq!(comments(&out), comments(sql));
}

#[test]
fn the_formatter_keeps_every_token_and_never_falls_back_on_fixtures() {
    for style in styles() {
        for sql in FIXTURES {
            for dialect in dialects() {
                let root = parse(sql, dialect).syntax();
                for n in root.children() {
                    // Only statements the formatter should handle are checked for fallback.
                    if matches!(n.kind(), saveslot_sql::SyntaxKind::ERROR) {
                        continue;
                    }
                    if let Err(bad) = format_statement_checked(&n, dialect, &style) {
                        panic!("{dialect:?} {style:?}\n{sql}\n--- became ---\n{bad}");
                    }
                }
            }
        }
    }
}

#[test]
fn formatting_twice_changes_nothing() {
    for style in styles() {
        for sql in FIXTURES {
            for dialect in dialects() {
                let once = format_text(sql, dialect, &style);
                let twice = format_text(&once, dialect, &style);
                assert_eq!(once, twice, "{dialect:?} {style:?}\n{sql}");
            }
        }
    }
}

fn comments(text: &str) -> Vec<String> {
    saveslot_sql::tokenize(text)
        .into_iter()
        .filter(|t| {
            matches!(
                t.kind,
                saveslot_sql::TokenKind::LineComment | saveslot_sql::TokenKind::BlockComment
            )
        })
        .map(|t| text[t.range].to_owned())
        .collect()
}

#[test]
fn every_comment_survives_in_order() {
    for style in styles() {
        for sql in FIXTURES {
            let out = with(sql, &style);
            assert_eq!(
                comments(sql),
                comments(&out),
                "{sql}\n--- became ---\n{out}"
            );
        }
    }
}

#[test]
fn trailing_comments_stay_trailing_and_own_line_comments_stay_on_their_line() {
    let out = fmt("select a, -- one\n b /* two */ from t; -- three\n\n-- four\nselect 1");
    assert_eq!(
        out,
        "SELECT\n    a, -- one\n    b /* two */\nFROM t; -- three\n\n-- four\nSELECT 1"
    );
    let out = fmt("select a from t where\n -- own line\n a = 1");
    assert!(out.contains("\n    -- own line\n"), "{out}");
}

#[test]
fn defaults_lay_queries_out_clause_by_clause() {
    assert_eq!(
        fmt(
            "select u.id, u.email from users u join orders o on o.user_id = u.id where u.active and o.total > 10 order by u.id limit 5"
        ),
        "SELECT u.id, u.email\nFROM users u JOIN orders o ON o.user_id = u.id\nWHERE u.active AND o.total > 10\nORDER BY u.id\nLIMIT 5"
    );
    assert_eq!(
        fmt("with c as (select 1) select a, count(*) over (partition by x) from t"),
        "WITH c AS (\n    SELECT 1\n)\nSELECT a, count(*) OVER (PARTITION BY x)\nFROM t"
    );
    assert_eq!(
        fmt(
            "insert into t (a, b) values (1, 2), (3, 4) on conflict (a) do update set b = 1 returning a"
        ),
        "INSERT INTO t (a, b)\nVALUES (1, 2), (3, 4)\nON CONFLICT (a) DO UPDATE SET b = 1\nRETURNING a"
    );
    assert_eq!(
        fmt("create table t (a int not null, primary key (a))"),
        "CREATE TABLE t (\n    a int NOT NULL,\n    PRIMARY KEY (a)\n)"
    );
}

#[test]
fn long_clauses_break_one_item_per_line() {
    let out = fmt(
        "select aaaaaaaaaaaa, bbbbbbbbbbbbbb, cccccccccccccc, dddddddddddddd, eeeeeeeeeeeeee, ffffffffffffff, gggggggggggggg from t where aaaaaaaaaaaa = 1 and bbbbbbbbbbbbbb = 2 and cccccccccccccc = 3 and dddddddddddddd = 4 and eeeeeeeeeeeeee = 5",
    );
    assert_eq!(
        out,
        "SELECT\n    aaaaaaaaaaaa,\n    bbbbbbbbbbbbbb,\n    cccccccccccccc,\n    dddddddddddddd,\n    eeeeeeeeeeeeee,\n    ffffffffffffff,\n    gggggggggggggg\nFROM t\nWHERE\n    aaaaaaaaaaaa = 1\n    AND bbbbbbbbbbbbbb = 2\n    AND cccccccccccccc = 3\n    AND dddddddddddddd = 4\n    AND eeeeeeeeeeeeee = 5"
    );
}

#[test]
fn subqueries_stay_inline_when_short_and_break_when_not() {
    assert_eq!(
        fmt("select a from t where a in (select b from u)"),
        "SELECT a\nFROM t\nWHERE a IN (SELECT b FROM u)"
    );
    let out = fmt(
        "select a from t where a in (select bbbbbbbbbbbbbbbbbbbbbbbb, cccccccccccccccccccccccccc from uuuuuuuuuuuuuuuuuuuuuuuuuuuuu where dddddddddddddddddddd = 1 and eeeeeeeeeeeeeeeeeeeee = 2)",
    );
    assert!(out.contains("IN (\n        SELECT"), "{out}");
}

#[test]
fn the_style_keys_change_the_output() {
    let sql = "select a, f(b) as x, c from t join u on t.i = u.i where p = 1 and q = 2";
    let d = FormatStyle::default();
    assert_eq!(
        with(
            sql,
            &FormatStyle {
                keyword_case: Case::Lower,
                ..d.clone()
            }
        ),
        "select a, f(b) as x, c\nfrom t join u on t.i = u.i\nwhere p = 1 and q = 2"
    );
    assert_eq!(
        with(
            sql,
            &FormatStyle {
                function_case: Case::Upper,
                identifier_case: Case::Upper,
                ..d.clone()
            }
        ),
        "SELECT A, F(B) AS X, C\nFROM T JOIN U ON T.I = U.I\nWHERE P = 1 AND Q = 2"
    );
    assert_eq!(
        with(
            sql,
            &FormatStyle {
                select_list: Wrap::Always,
                comma_position: CommaPosition::Leading,
                indent_size: 2,
                ..d.clone()
            }
        ),
        "SELECT\n  a\n  , f(b) AS x\n  , c\nFROM t JOIN u ON t.i = u.i\nWHERE p = 1 AND q = 2"
    );
    assert_eq!(
        with(
            sql,
            &FormatStyle {
                where_clause: Wrap::Always,
                boolean_operator_position: OperatorPosition::Trailing,
                ..d.clone()
            }
        ),
        "SELECT a, f(b) AS x, c\nFROM t JOIN u ON t.i = u.i\nWHERE\n    p = 1 AND\n    q = 2"
    );
    assert_eq!(
        with(
            sql,
            &FormatStyle {
                join: Wrap::Always,
                ..d.clone()
            }
        ),
        "SELECT a, f(b) AS x, c\nFROM t\nJOIN u ON t.i = u.i\nWHERE p = 1 AND q = 2"
    );
    assert_eq!(
        with(
            "select 1; select 2",
            &FormatStyle {
                blank_lines_between_statements: 0,
                ..d.clone()
            }
        ),
        "SELECT 1;\nSELECT 2"
    );
    assert_eq!(
        with(
            "select 1; select 2",
            &FormatStyle {
                blank_lines_between_statements: 2,
                ..d.clone()
            }
        ),
        "SELECT 1;\n\n\nSELECT 2"
    );
    assert_eq!(
        with(
            "select aaaaaaaaaaaaaaaaaaaa, bbbbbbbbbbbbbbbbbbbbb from t",
            &FormatStyle {
                max_line_width: 40,
                ..d
            }
        ),
        "SELECT\n    aaaaaaaaaaaaaaaaaaaa,\n    bbbbbbbbbbbbbbbbbbbbb\nFROM t"
    );
}

#[test]
fn aliases_and_assignments_can_be_aligned() {
    let style = FormatStyle {
        align_aliases: true,
        align_set_equals: true,
        ..FormatStyle::default()
    };
    assert_eq!(
        with("select a as x, bbbbbb as y, cc from t", &style),
        "SELECT\n    a      AS x,\n    bbbbbb AS y,\n    cc\nFROM t"
    );
    assert_eq!(
        with("update t set a = 1, bbbb = 2", &style),
        "UPDATE t\nSET\n    a    = 1,\n    bbbb = 2"
    );
}

#[test]
fn unquoted_identifiers_change_case_and_quoted_ones_never_do() {
    let style = FormatStyle {
        identifier_case: Case::Upper,
        keyword_case: Case::Lower,
        ..FormatStyle::default()
    };
    assert_eq!(
        with("SELECT \"MixedCase\", plain FROM \"Tab\" t", &style),
        "select \"MixedCase\", PLAIN\nfrom \"Tab\" T"
    );
}

#[test]
fn verbatim_regions_are_copied_as_written() {
    let sql = "create function f() returns int language sql as $$\n  select   1  ;\n$$;\nfrobnicate  the   db;\nselect  'a\n   b'  ,  2";
    let out = fmt(sql);
    assert!(out.contains("$$\n  select   1  ;\n$$"), "{out}");
    assert!(out.contains("frobnicate  the   db"), "{out}");
    assert!(out.contains("'a\n   b'"), "{out}");
}

#[test]
fn parameters_keep_their_shape() {
    let out = fmt("select :name, ?1, $1, ${x} from t");
    for shape in [":name", "?1", "$1", "${x}"] {
        assert!(out.contains(shape), "{out}");
    }
    assert_eq!(
        fmt("select a - -1, - -b from t"),
        "SELECT a - -1, - -b\nFROM t"
    );
}

#[test]
fn a_file_with_errors_formats_what_parses() {
    let out = fmt("select a from t where; select  b  from  u");
    assert!(out.ends_with("SELECT b\nFROM u"), "{out}");
}

#[test]
fn the_end_of_the_file_is_kept() {
    assert_eq!(fmt("select 1\n"), "SELECT 1\n");
    assert_eq!(fmt("select 1"), "SELECT 1");
    assert_eq!(fmt(""), "");
    assert_eq!(fmt("   \n"), "");
}

#[test]
fn a_selection_snaps_to_whole_statements_and_leaves_the_rest() {
    let sql = "select 1;\nselect   a  from t;\n\n-- keep\nselect   2;";
    let at = sql.find("a  from").unwrap();
    let edit = format_range(sql, Dialect::Postgres, &FormatStyle::default(), at..at + 1).unwrap();
    assert_eq!(&sql[edit.range.clone()], "select   a  from t;");
    assert_eq!(edit.text, "SELECT a\nFROM t;");
    let edit = format_range(
        sql,
        Dialect::Postgres,
        &FormatStyle::default(),
        0..sql.len(),
    )
    .unwrap();
    assert!(edit.text.contains("-- keep"));
    assert!(format_range("  ", Dialect::Postgres, &FormatStyle::default(), 0..1).is_none());
}

#[test]
fn code_style_files_are_read_with_typed_errors() {
    let s = FormatStyle::from_toml(
        "keyword_case = \"lower\"\nindent_size = 2\ncomma_position = \"leading\"\nalign_aliases = true\n[wrap]\nselect_list = \"always\"\njoin = \"never\"\n",
    )
    .unwrap();
    assert_eq!(s.keyword_case, Case::Lower);
    assert_eq!(s.indent_size, 2);
    assert_eq!(s.comma_position, CommaPosition::Leading);
    assert!(s.align_aliases);
    assert_eq!(s.select_list, Wrap::Always);
    assert_eq!(s.join, Wrap::Never);
    assert_eq!(s.max_line_width, 100);
    assert_eq!(FormatStyle::from_toml("").unwrap(), FormatStyle::default());
    assert_eq!(
        FormatStyle::from_toml("keyword_cas = 'upper'"),
        Err(StyleError::UnknownKey("keyword_cas".into()))
    );
    assert_eq!(
        FormatStyle::from_toml("[wrap]\nfoo = 'auto'"),
        Err(StyleError::UnknownKey("wrap.foo".into()))
    );
    assert!(matches!(
        FormatStyle::from_toml("indent_size = 40"),
        Err(StyleError::Invalid { .. })
    ));
    assert!(matches!(
        FormatStyle::from_toml("keyword_case = 'shout'"),
        Err(StyleError::Invalid { .. })
    ));
    assert!(matches!(
        FormatStyle::from_toml("max_line_width = ["),
        Err(StyleError::Syntax(_))
    ));
    let err = FormatStyle::from_toml("align_aliases = 3")
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("align_aliases") && err.contains("true or false"),
        "{err}"
    );
}

/// Pieces of statements the formatter has to lay out in any combination.
fn expr() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        Just("a".to_owned()),
        Just("t.b".to_owned()),
        Just("1".to_owned()),
        Just("'s'".to_owned()),
        Just("f(a, b)".to_owned()),
        Just("count(*)".to_owned()),
        Just("x::int".to_owned()),
        Just("$1".to_owned()),
        Just("(select 1)".to_owned()),
        Just("case when a then 1 else 2 end".to_owned()),
    ];
    leaf.prop_recursive(3, 24, 3, |inner| {
        prop_oneof![
            (
                inner.clone(),
                prop_oneof![
                    Just("+"),
                    Just("="),
                    Just("and"),
                    Just("or"),
                    Just("||"),
                    Just("<>")
                ],
                inner.clone()
            )
                .prop_map(|(l, o, r)| format!("{l} {o} {r}")),
            inner.clone().prop_map(|e| format!("({e})")),
            inner.clone().prop_map(|e| format!("not {e}")),
            (inner.clone(), inner).prop_map(|(a, b)| format!("coalesce({a}, {b})")),
        ]
    })
}

fn statement() -> impl Strategy<Value = String> {
    (
        proptest::collection::vec(expr(), 1..4),
        proptest::option::of(expr()),
        proptest::option::of(expr()),
        proptest::bool::ANY,
        proptest::bool::ANY,
    )
        .prop_map(|(items, wh, order, join, comment)| {
            let mut sql = format!("select {} from t", items.join(", "));
            if join {
                sql.push_str(" join u on t.id = u.id");
            }
            if let Some(w) = wh {
                sql.push_str(&format!(" where {w}"));
            }
            if comment {
                sql.push_str(" -- note\n");
            }
            if let Some(o) = order {
                sql.push_str(&format!(" order by {o}"));
            }
            sql
        })
}

proptest! {
    #[test]
    fn generated_queries_format_checked_and_idempotent(sql in statement(), width in 40usize..140) {
        let style = FormatStyle { max_line_width: width, ..FormatStyle::default() };
        let root = parse(&sql, Dialect::Postgres).syntax();
        for n in root.children() {
            if n.kind() == saveslot_sql::SyntaxKind::ERROR { continue; }
            prop_assert!(format_statement_checked(&n, Dialect::Postgres, &style).is_ok(), "{sql}");
        }
        let once = format_text(&sql, Dialect::Postgres, &style);
        prop_assert_eq!(&once, &format_text(&once, Dialect::Postgres, &style), "{}", sql);
        prop_assert_eq!(comments(&sql), comments(&once));
    }

    #[test]
    fn any_text_formats_without_panic_and_keeps_its_tokens(sql in "[ -~\\n\u{e9}]{0,80}") {
        let out = format_text(&sql, Dialect::Postgres, &FormatStyle::default());
        // Whitespace may differ between statements the formatter did not touch; tokens may not.
        let strip = |s: &str| crate::format::signature(s, Dialect::Postgres);
        prop_assert_eq!(strip(&sql), strip(&out));
    }
}

#[test]
fn ddl_and_data_modifying_ctes_read_like_the_rest() {
    assert_eq!(
        fmt(
            "create table if not exists public.orders (id bigint generated always as identity primary key, customer_id bigint not null references customers (id) on delete cascade, placed_at timestamptz not null default now())"
        ),
        "CREATE TABLE IF NOT EXISTS public.orders (\n    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,\n    customer_id bigint NOT NULL REFERENCES customers (id) ON DELETE CASCADE,\n    placed_at timestamptz NOT NULL DEFAULT now()\n)"
    );
    assert_eq!(
        fmt(
            "with moved as (delete from a where x < 1 returning *) insert into b select * from moved"
        ),
        "WITH moved AS (\n    DELETE FROM a\n    WHERE x < 1\n    RETURNING *\n)\nINSERT INTO b\nSELECT *\nFROM moved"
    );
}

#[test]
fn long_literal_lists_fill_lines() {
    let list = (1..=30)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let out = fmt(&format!("select * from t where x in ({list})"));
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.len() <= 8, "{out}");
    assert!(lines.iter().all(|l| l.chars().count() <= 100), "{out}");
}

/// SQLite quotes names with backticks, so an operator ends where one starts. Read as part of the
/// operator, the quotes no longer paired up and the formatter put spaces inside the name.
#[test]
fn a_backtick_quoted_name_right_after_an_operator_keeps_its_quotes() {
    let style = FormatStyle::default();
    assert_eq!(
        format_text("select a=`b` from t", Dialect::Sqlite, &style),
        "SELECT a = `b`\nFROM t"
    );
}

/// Inputs the fuzzer found. The check that formatting keeps the tokens must read parameters
/// (`:name`, `?1`) as the parser does.
#[test]
fn sqlite_text_the_fuzzer_found_keeps_its_tokens_and_formats_once() {
    let found: Vec<_> = [
        "?`:`#\u{c}",
        "(;,)):Z$$?&$$?&)())(;,))(;,;",
        "%$e;mnA(:Z$$$?&$$$&)(\n;lck*t$$*",
        "set:\u{c}U]]u]\u{15}\0",
        "?5II$$));%%I?5III\0",
    ]
    .into_iter()
    .filter_map(|sql| {
        let style = FormatStyle::default();
        let e = crate::invariants::check_format(sql, Dialect::Sqlite, &style).err()?;
        Some((sql, e))
    })
    .collect();
    assert!(found.is_empty(), "{found:#?}");
}

/// Each run used to add another empty line after a `WITH` that has no statement yet.
#[test]
fn an_unfinished_statement_does_not_grow() {
    for sql in [
        "with,W",
        "with(z;",
        "with a as (select 1);",
        "with,W;1/",
        "create view as select from,;",
        "select a,;",
        "update t set a = 1,;",
    ] {
        let once = fmt(sql);
        assert_eq!(once, once.trim_end(), "{sql}");
        assert_eq!(fmt(&once), once, "{sql}");
    }
}

/// In MySQL `--` starts a comment only before a space, so these minus signs are operators until a
/// space comes after them.
#[test]
fn minus_signs_in_front_of_a_comment_do_not_become_one() {
    let dialect = Dialect::MySql(saveslot_sql::MySqlSyntax::default());
    for sql in ["select 5 ---- note\n+ 3", "select 1----", "----"] {
        check_format(sql, dialect, &FormatStyle::default()).unwrap();
    }
}

#[test]
fn a_comment_behind_a_comma_or_bracket_stays_on_its_line() {
    for (sql, want) in [
        (
            "create table t (a int, -- the id\nb int -- last\n)",
            "CREATE TABLE t (\n    a int, -- the id\n    b int -- last\n)",
        ),
        (
            "create table t ( -- things\na int, /* the id */\nb int, /* next */ c int)",
            "CREATE TABLE t ( -- things\n    a int, /* the id */\n    b int,\n    /* next */ c int\n)",
        ),
        (
            "with a as (select 1), -- one\nb as (select 2) select * from a, b",
            "WITH a AS (\n    SELECT 1\n), -- one\nb AS (\n    SELECT 2\n)\nSELECT *\nFROM a, b",
        ),
    ] {
        let once = fmt(sql);
        assert_eq!(once, want);
        assert_eq!(fmt(&once), once);
    }
}
