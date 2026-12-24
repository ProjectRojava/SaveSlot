//! Statement boundaries against the MySQL and MariaDB test suites (16f, ADR-084).
//!
//! `scripts/mysql-corpus.sh` fetches the suites' `.test` files (GPL-2.0, never committed) and
//! writes, per engine, the statements as mysqltest delimits them. For every file, this test joins
//! those statements back into one script, splits it with `split_dialect`, and counts the statements
//! it found at exactly the same place. Under 97% for an engine fails the test.
//!
//! `SAVESLOT_MYSQL_CORPUS` names the directory the script wrote; unset, the corpus test skips.
//! The sample test below runs everywhere and proves the comparison and the gate.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use saveslot_sql::{Dialect, MySqlSyntax, split_dialect};

const GATE: f64 = 0.97;

/// One statement of the reference: the byte range mysqltest sends, in `file`.
#[derive(Debug, PartialEq)]
struct Reference {
    file: String,
    start: usize,
    end: usize,
}

/// `{"file": "t/x.test", "start": 12, "end": 40}`: the only shape the script writes.
fn parse_line(line: &str) -> Option<Reference> {
    let value = |key: &str| -> Option<&str> {
        let after = line.split_once(&format!("\"{key}\":"))?.1.trim_start();
        let end = after.find([',', '}']).unwrap_or(after.len());
        Some(after[..end].trim())
    };
    Some(Reference {
        file: value("file")?.trim_matches('"').to_owned(),
        start: value("start")?.parse().ok()?,
        end: value("end")?.parse().ok()?,
    })
}

/// The part of `sql` a statement splitter reports: from its first token to its last, without the
/// comments around it and without the `;` a script writes after a statement (the suite keeps
/// that `;` inside a statement under a custom delimiter). `None` for a comment-only text.
fn core(sql: &str, dialect: Dialect) -> Option<(usize, usize)> {
    let tokens = saveslot_sql::tokenize_dialect(sql, dialect, None);
    // The opener and closer of an executable comment (`/*!40101 … */`) belong to the statement
    // they wrap: cut off, the comment would stay open.
    let code = |t: &&saveslot_sql::Token| {
        let text = &sql[t.range.clone()];
        let wraps = t.kind == saveslot_sql::TokenKind::BlockComment
            && (text == "*/" || text.starts_with("/*!") || text.starts_with("/*M!"));
        (!t.kind.is_trivia() || wraps) && t.kind != saveslot_sql::TokenKind::Semicolon
    };
    let first = tokens.iter().find(code)?;
    let last = tokens.iter().rev().find(code)?;
    Some((first.range.start, last.range.end))
}

/// How many of `statements` (ranges into `text`, in order) the splitter finds at the same place,
/// how many were compared, and the first few it does not find, for the report. Comment-only
/// references are not compared.
fn agreement(
    text: &str,
    statements: &[(usize, usize)],
    dialect: Dialect,
) -> (usize, usize, Vec<String>) {
    // The reference statements joined by `;` and a newline: the script mysqltest would send.
    let mut joined = String::new();
    let mut wanted = Vec::new();
    for &(start, end) in statements {
        let Some(sql) = text.get(start..end) else {
            continue;
        };
        let Some((lo, hi)) = core(sql, dialect) else {
            continue;
        };
        let at = joined.len();
        joined.push_str(&sql[lo..hi]);
        wanted.push((at, joined.len()));
        joined.push_str(";\n");
    }
    let found: Vec<(usize, usize)> = split_dialect(&joined, dialect)
        .into_iter()
        .filter(|s| !s.is_meta)
        .map(|s| (s.byte_range.start, s.byte_range.end))
        .collect();
    let mut agreed = 0;
    let mut misses = Vec::new();
    for &(at, end) in &wanted {
        if found.contains(&(at, end)) {
            agreed += 1;
        } else if misses.len() < 5 {
            misses.push(joined[at..end].chars().take(120).collect());
        }
    }
    (agreed, wanted.len(), misses)
}

fn gate(agreed: usize, total: usize) -> bool {
    total > 0 && agreed as f64 / total as f64 >= GATE
}

fn dialect(engine: &str) -> Dialect {
    Dialect::MySql(MySqlSyntax {
        mariadb: engine == "mariadb",
        ..Default::default()
    })
}

/// Agreed and total statements of the corpus of one engine under `root/<engine>`.
fn measure(root: &Path, engine: &str) -> (usize, usize, Vec<String>) {
    let dir = root.join(engine);
    let jsonl = fs::read_to_string(dir.join("statements.jsonl"))
        .unwrap_or_else(|e| panic!("{}: {e}; run scripts/mysql-corpus.sh", dir.display()));
    let mut by_file: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    for line in jsonl.lines().filter(|l| !l.trim().is_empty()) {
        let r = parse_line(line).unwrap_or_else(|| panic!("bad line in statements.jsonl: {line}"));
        by_file.entry(r.file).or_default().push((r.start, r.end));
    }
    let (mut agreed, mut total, mut misses) = (0, 0, Vec::new());
    for (file, statements) in by_file {
        // Files that are not UTF-8 (a few use latin1) are left out of both counts.
        let Ok(text) = fs::read_to_string(dir.join(&file)) else {
            continue;
        };
        let (a, counted, m) = agreement(&text, &statements, dialect(engine));
        agreed += a;
        total += counted;
        for sql in m {
            if misses.len() < 40 {
                misses.push(format!("{file}: {sql}"));
            }
        }
    }
    (agreed, total, misses)
}

#[test]
fn corpus_statement_boundaries_agree_with_the_test_suite() {
    let Some(root) = std::env::var_os("SAVESLOT_MYSQL_CORPUS") else {
        eprintln!("skipped: SAVESLOT_MYSQL_CORPUS is not set (scripts/mysql-corpus.sh fetches it)");
        return;
    };
    let root = Path::new(&root);
    let mut failures = Vec::new();
    for engine in ["mysql", "mariadb"] {
        let (agreed, total, misses) = measure(root, engine);
        eprintln!(
            "{engine}: {agreed} of {total} statements agree ({:.2}%)",
            100.0 * agreed as f64 / total.max(1) as f64
        );
        for m in &misses {
            eprintln!("  differs: {m}");
        }
        if !gate(agreed, total) {
            failures.push(format!("{engine}: {agreed} of {total} agree, below 97%"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("; "));
}

/// An invented `.test` file: nine statements, with the mysqltest commands and comments around
/// them that the reference leaves out.
const SAMPLE: &str = "# tests; the `;` here is in a comment
--echo # create
create table t1 (a int primary key, b varchar(10));
let $x= 1;
insert into t1 values (1, 'a;b'), (2, \"c\\\"; d\");
--error ER_DUP_ENTRY
insert into t1 values (1, 'x');
select a, `b;c` from t1 where b <=> NULL;
update t1 set b = 'x' # trailing; comment
  where a = 1;
delimiter //;
create procedure p() begin select 1; select 2; end//
delimiter ;//
select group_concat(b separator ';') from t1;
delete t1 from t1 join t1 as u on t1.a = u.a;
drop table t1;
";

/// The statements of `SAMPLE` as `scripts/mysql-corpus.sh` would write them.
fn sample_references() -> Vec<(usize, usize)> {
    [
        "create table t1 (a int primary key, b varchar(10))",
        "insert into t1 values (1, 'a;b'), (2, \"c\\\"; d\")",
        "insert into t1 values (1, 'x')",
        "select a, `b;c` from t1 where b <=> NULL",
        "update t1 set b = 'x' # trailing; comment\n  where a = 1",
        "create procedure p() begin select 1; select 2; end",
        "select group_concat(b separator ';') from t1",
        "delete t1 from t1 join t1 as u on t1.a = u.a",
        "drop table t1",
        "not in the file",
    ]
    .iter()
    .map(|s| match SAMPLE.find(s) {
        Some(start) => (start, start + s.len()),
        None => (0, 0),
    })
    .collect()
}

#[test]
fn a_sample_in_the_jsonl_shape_exercises_the_comparison_and_the_gate() {
    // The last "statement" is not in the file: a reference range that cannot be read is skipped,
    // not counted as agreed.
    let references = sample_references();
    let nine: Vec<_> = references[..9].to_vec();
    let (agreed, counted, misses) = agreement(SAMPLE, &nine, dialect("mysql"));
    assert_eq!((agreed, counted, misses.len()), (9, 9, 0), "{misses:?}");
    assert!(gate(agreed, counted));
    // The same file read as MariaDB agrees too.
    assert_eq!(agreement(SAMPLE, &nine, dialect("mariadb")).0, 9);

    // A reference range that holds two statements (a `;` the suite did not see as a delimiter)
    // disagrees, and 9 of 10 is under the gate.
    let delete_start = references[7].0;
    let mut merged = nine.clone();
    merged.push((delete_start, references[8].1));
    let (agreed, counted, misses) = agreement(SAMPLE, &merged, dialect("mysql"));
    assert_eq!((agreed, counted, misses.len()), (9, 10, 1), "{misses:?}");
    assert!(!gate(agreed, counted));
    // Comments around a statement and a `;` after it are not part of what is compared, and a
    // comment-only reference is not compared at all.
    let text = "/* a */ select 1 -- b\n;  /* only */";
    let split_at = text.find(';').unwrap_or(0) + 1;
    let both = [(0, split_at), (split_at, text.len())];
    assert_eq!(agreement(text, &both, dialect("mysql")).0, 1);
    assert_eq!(agreement(text, &both, dialect("mysql")).1, 1);
    assert!(gate(97, 100) && !gate(96, 100) && !gate(0, 0));
}

#[test]
fn json_lines_read_back_as_the_script_writes_them() {
    let line = r#"{"file": "src/mysql-test/t/a.test", "start": 43, "end": 66}"#;
    assert_eq!(
        parse_line(line),
        Some(Reference {
            file: "src/mysql-test/t/a.test".into(),
            start: 43,
            end: 66
        })
    );
    assert_eq!(parse_line("not json"), None);
    assert_eq!(parse_line(r#"{"file": "x", "start": "a", "end": 1}"#), None);
}
