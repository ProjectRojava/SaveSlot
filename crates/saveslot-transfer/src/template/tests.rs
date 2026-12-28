use super::*;
use crate::format::test_util::{pg_cols, row};

fn src() -> TemplateSource {
    TemplateSource {
        kind: "table",
        name: "public.items".into(),
        dialect: EngineKind::Postgres,
    }
}

fn render(t: &Template, columns: &[ColumnMeta], rows: &[Vec<Cell>]) -> io::Result<String> {
    let mut out = Vec::new();
    {
        let mut w = TemplateWriter::new(&mut out, t.clone(), src());
        w.begin(columns)?;
        let mid = rows.len() / 2;
        w.write_rows(&rows[..mid])?;
        w.write_rows(&rows[mid..])?;
        w.finish()?;
    }
    Ok(String::from_utf8(out).unwrap())
}

fn fixture() -> (Vec<ColumnMeta>, Vec<Vec<Cell>>) {
    (
        pg_cols(&[
            ("id", "int8"),
            ("ok", "bool"),
            ("n", "numeric"),
            ("f", "float8"),
            ("t", "text"),
            ("d", "date"),
        ]),
        vec![
            row(&[
                Some("1"),
                Some("t"),
                Some("12.50"),
                Some("1.5"),
                Some("plain"),
                Some("2026-01-31"),
            ]),
            row(&[
                Some("2"),
                Some("f"),
                Some("-0.001"),
                Some("-2.25"),
                Some("it's \"q\" | a\\b\tc\nd"),
                Some("1999-12-31"),
            ]),
            row(&[Some("3"), None, None, None, None, None]),
        ],
    )
}

fn example(name: &str) -> Template {
    let (n, s) = EXAMPLES.iter().find(|(n, _)| *n == name).unwrap();
    Template::compile(n, s).unwrap()
}

#[test]
fn shipped_examples_snapshot() {
    let (c, r) = fixture();
    let snap = |name: &str| render(&example(name), &c, &r).unwrap();
    assert_eq!(
        snap("Markdown (aligned)"),
        "| id | ok | n | f | t | d | \n| ---: | --- | ---: | ---: | --- | --- |\n\
         | 1 | true | 12.50 | 1.5 | plain | 2026-01-31 | \n\
         | 2 | false | -0.001 | -2.25 | it's \"q\" \\| a\\\\b\tc<br>d | 1999-12-31 | \n\
         | 3 |  |  |  |  |  | \n"
    );
    assert_eq!(
        snap("PHP array"),
        "<?php\nreturn [\n    \
         ['id' => 1, 'ok' => true, 'n' => '12.50', 'f' => 1.5, 't' => 'plain', 'd' => '2026-01-31'],\n    \
         ['id' => 2, 'ok' => false, 'n' => '-0.001', 'f' => -2.25, 't' => 'it\\'s \"q\" | a\\\\b\tc\nd', 'd' => '1999-12-31'],\n    \
         ['id' => 3, 'ok' => null, 'n' => null, 'f' => null, 't' => null, 'd' => null],\n];\n"
    );
    assert_eq!(
        snap("Python list of dicts"),
        "rows = [\n    \
         {\"id\": 1, \"ok\": True, \"n\": \"12.50\", \"f\": 1.5, \"t\": \"plain\", \"d\": \"2026-01-31\"},\n    \
         {\"id\": 2, \"ok\": False, \"n\": \"-0.001\", \"f\": -2.25, \"t\": \"it's \\\"q\\\" | a\\\\b\\tc\\nd\", \"d\": \"1999-12-31\"},\n    \
         {\"id\": 3, \"ok\": None, \"n\": None, \"f\": None, \"t\": None, \"d\": None},\n]\n"
    );
    assert_eq!(
        snap("COPY text format"),
        "COPY public.items (\"id\", \"ok\", \"n\", \"f\", \"t\", \"d\") FROM stdin;\n\
         1\ttrue\t12.50\t1.5\tplain\t2026-01-31\n\
         2\tfalse\t-0.001\t-2.25\tit's \"q\" | a\\\\b\\tc\\nd\t1999-12-31\n\
         3\t\\N\t\\N\t\\N\t\\N\t\\N\n\\.\n"
    );
    assert_eq!(
        snap("Confluence table"),
        "||id||ok||n||f||t||d||\n|1|true|12.50|1.5|plain|2026-01-31|\n\
         |2|false|-0.001|-2.25|it's \"q\" \\| a\\b\tc \\\\ d|1999-12-31|\n|3| | | | | |\n"
    );
    for (name, source) in EXAMPLES {
        let t = Template::compile(name, source).unwrap();
        assert!(!t.extension().is_empty(), "{name}");
    }
    assert_eq!(example("Python list of dicts").extension(), "py");
}

#[test]
fn the_row_index_and_context_are_available() {
    let t = Template::compile(
        "t",
        "{% macro header() %}{{ source.kind }} {{ source.name }} {{ source.dialect }}: \
         {% for c in columns %}{{ c.name }}/{{ c.type }}/{{ c.category }} {% endfor %}\n{% endmacro %}\
         {% macro row(row, row_index) %}{{ row_index }}={{ row[0] }}\n{% endmacro %}",
    )
    .unwrap();
    let c = pg_cols(&[("id", "int8"), ("t", "text")]);
    let rows: Vec<Vec<Cell>> = (0..12_000)
        .map(|i| row(&[Some(&i.to_string()), None]))
        .collect();
    let out = render(&t, &c, &rows).unwrap();
    assert!(
        out.starts_with("table public.items PostgreSQL: id/int8/integer t/text/text \n0=0\n1=1\n")
    );
    // Rows past one state (5,000) keep counting.
    assert!(out.ends_with("11999=11999\n"), "{}", &out[out.len() - 40..]);
}

/// Every name in `docs/user/extractors.md`, with its result. Templates people wrote for v0.10
/// rely on them (ADR-107): more may come, but what this test expects does not change.
#[test]
fn what_the_documentation_promises_keeps_its_result() {
    let t = Template::compile("promised", include_str!("promised.jinja")).unwrap();
    assert_eq!(t.extension(), "promise");
    let columns = pg_cols(&[
        ("id", "int8"),
        ("ok", "bool"),
        ("price", "numeric"),
        ("half", "float8"),
        ("note", "text"),
        ("day", "date"),
    ]);
    let rows = [
        row(&[
            Some("1"),
            Some("t"),
            Some("1234.50"),
            Some("0.5"),
            Some("a|b, <c> it's"),
            Some("2026-01-31"),
        ]),
        row(&[Some("2"), None, None, None, None, None]),
    ];
    let mut out = Vec::new();
    let mut w = TemplateWriter::new(&mut out, t, src());
    w.begin(&columns).unwrap();
    w.write_rows(&rows).unwrap();
    w.finish().unwrap();
    assert_eq!(
        String::from_utf8(out).unwrap(),
        include_str!("promised.txt")
    );
}

/// The document and the test above name the same helpers.
#[test]
fn every_documented_helper_is_promised() {
    let doc = include_str!("../../../../docs/user/extractors.md");
    let helpers: Vec<&str> = doc
        .lines()
        .skip_while(|l| !l.starts_with("## Helpers"))
        .filter_map(|l| l.strip_prefix("| `")?.split('(').next())
        .collect();
    assert_eq!(helpers.len(), 8, "{helpers:?}");
    for helper in helpers {
        assert!(
            include_str!("promised.jinja").contains(helper),
            "{helper} is documented and not in promised.jinja"
        );
    }
}

#[test]
fn a_template_without_a_row_macro_says_what_it_needs() {
    let e = Template::compile("t", "hello").unwrap_err();
    assert!(e.message.contains("needs a row macro"), "{e}");
}

#[test]
fn syntax_and_runtime_errors_name_the_line() {
    let e =
        Template::compile("mine", "{% macro row(row) %}\n{{ row[ }}\n{% endmacro %}").unwrap_err();
    assert_eq!(e.line, Some(2), "{e}");
    assert!(e.to_string().starts_with("template mine, line 2:"), "{e}");

    let t = Template::compile(
        "mine",
        "{% macro row(row) %}\n\n{{ row.nope.deeper }}{% endmacro %}",
    )
    .unwrap();
    let e = render(&t, &pg_cols(&[("a", "text")]), &[row(&[Some("x")])]).unwrap_err();
    assert!(e.to_string().starts_with("template mine, line 3:"), "{e}");
}

#[test]
fn the_sandbox_refuses_files_endless_loops_and_floods() {
    let c = pg_cols(&[("a", "text")]);
    let r = [row(&[Some("x")])];
    let fails = |src: &str| {
        let t = Template::compile("t", src);
        match t {
            Err(e) => e.to_string(),
            Ok(t) => render(&t, &c, &r).unwrap_err().to_string(),
        }
    };
    let e = fails("{% macro row(row) %}{% include '/etc/passwd' %}{% endmacro %}");
    assert!(e.contains("cannot include, import or extend"), "{e}");
    let e = fails("{% import 'other.jinja' as o %}{% macro row(row) %}{% endmacro %}");
    assert!(e.contains("cannot include, import or extend"), "{e}");
    let e = fails(
        "{% macro row(row) %}{% for i in range(100000) %}{% for j in range(100000) %}{% endfor %}{% endfor %}{% endmacro %}",
    );
    assert!(e.contains("did too much work"), "{e}");
    let e = fails(
        "{% macro row(row) %}{% for i in range(100) %}{{ 'x' * 1000000 }}{% endfor %}{% endmacro %}",
    );
    assert!(e.contains("more than 16 MB"), "{e}");
    let e = fails(
        "{% macro f(n) %}{{ f(n + 1) }}{% endmacro %}{% macro row(row) %}{{ f(0) }}{% endmacro %}",
    );
    assert!(e.contains("line 1"), "{e}");
    // Helpers and globals give no way out: there is no env, no file and no exec function.
    for f in ["env", "open", "read_file", "exec", "system"] {
        let e = fails(&format!(
            "{{% macro row(row) %}}{{{{ {f}() }}}}{{% endmacro %}}"
        ));
        assert!(
            e.contains("unknown function") || e.contains("undefined"),
            "{f}: {e}"
        );
    }
}

#[test]
fn a_writer_limit_stops_the_output() {
    let t = Template::compile("t", "{% macro row(row) %}{{ row[0] }}\n{% endmacro %}").unwrap();
    let mut out = Vec::new();
    let mut w = TemplateWriter::new(&mut out, t, src()).with_limit(10);
    w.begin(&pg_cols(&[("a", "text")])).unwrap();
    let rows: Vec<Vec<Cell>> = (0..20).map(|_| row(&[Some("abcd")])).collect();
    let e = w.write_rows(&rows).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
}
