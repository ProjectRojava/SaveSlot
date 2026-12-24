//! MySQL and MariaDB grammar (16f): every case in `tests/fixtures/mysql/*.sql` is one statement
//! that parses with no error; a case marked `-- error` must not. `mysql_syntax_is_an_error_in_postgres`
//! keeps the new forms out of the PostgreSQL grammar.

use std::fs;
use std::path::Path;

use saveslot_sql::{Dialect, MySqlSyntax, SyntaxKind, parse, split_dialect};

struct Case {
    sql: String,
    must_error: bool,
    file: String,
    line: usize,
}

fn cases(file: &Path) -> Vec<Case> {
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    let text = fs::read_to_string(file).unwrap();
    let mut out = Vec::new();
    let mut line = 1;
    for chunk in text.split("\n----\n") {
        let first_line = line;
        line += chunk.matches('\n').count() + 2;
        // Leading comment lines are notes for the reader, except `-- error`.
        let mut body = chunk;
        let mut must_error = false;
        while let Some(rest) = body.strip_prefix("--") {
            let (head, tail) = rest.split_once('\n').unwrap_or((rest, ""));
            must_error |= head.trim() == "error";
            body = tail;
        }
        let sql = body.trim();
        if !sql.is_empty() {
            out.push(Case {
                sql: sql.to_owned(),
                must_error,
                file: name.clone(),
                line: first_line,
            });
        }
    }
    out
}

fn fixtures() -> Vec<std::path::PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mysql");
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "sql"))
        .collect();
    files.sort();
    files
}

fn dialect_for(file: &str) -> Dialect {
    Dialect::MySql(MySqlSyntax {
        mariadb: file.starts_with("mariadb"),
        ..Default::default()
    })
}

fn problems(c: &Case) -> Vec<String> {
    let dialect = dialect_for(&c.file);
    let p = parse(&c.sql, dialect);
    let mut out: Vec<String> = p.errors().iter().map(|e| e.message.clone()).collect();
    if p.syntax()
        .descendants()
        .any(|n| n.kind() == SyntaxKind::ERROR)
    {
        out.push("an ERROR node".into());
    }
    let n = split_dialect(&c.sql, dialect).len();
    if n != 1 {
        out.push(format!("{n} statements, expected 1"));
    }
    out
}

#[test]
fn every_fixture_statement_parses_and_every_error_case_fails() {
    let mut failures = Vec::new();
    let mut total = 0;
    for file in fixtures() {
        for c in cases(&file) {
            total += 1;
            let found = problems(&c);
            let tag = format!("{}:{}  {}", c.file, c.line, c.sql.replace('\n', " "));
            if c.must_error && found.is_empty() {
                failures.push(format!("{tag}\n    should be an error"));
            } else if !c.must_error && !found.is_empty() {
                failures.push(format!("{tag}\n    {found:?}"));
            }
        }
    }
    assert!(total > 200, "the fixtures were found ({total})");
    assert!(
        failures.is_empty(),
        "{} of {total} cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn every_fixture_group_has_five_or_more_cases() {
    for file in fixtures() {
        let n = cases(&file).iter().filter(|c| !c.must_error).count();
        assert!(n >= 5, "{} has {n} cases", file.display());
    }
}

#[test]
fn mysql_syntax_is_an_error_in_postgres() {
    for sql in [
        "select a from t limit 1, 2",
        "replace into t (a) values (1)",
        "insert into t (a) values (1) on duplicate key update a = 2",
        "insert ignore into t (a) values (1)",
        "select a from t use index (i)",
        "update t1 join t2 on t1.id = t2.id set t1.a = 1",
    ] {
        let p = parse(sql, Dialect::Postgres);
        assert!(
            !p.errors().is_empty(),
            "{sql} should not parse as PostgreSQL"
        );
        // The same text is fine as MySQL.
        let m = parse(sql, Dialect::MySql(MySqlSyntax::default()));
        assert!(m.errors().is_empty(), "{sql}: {:?}", m.errors());
    }
}
