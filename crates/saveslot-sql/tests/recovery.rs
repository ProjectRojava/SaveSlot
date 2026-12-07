//! Recovery fixtures: every `recovery/*.sql` is parsed and its tree and errors are compared with
//! the checked-in `recovery/*.expected`. Run with `SAVESLOT_BLESS=1` to rewrite the expectations
//! after an intended change, then review the diff.

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use rowan::NodeOrToken;
use saveslot_sql::{Dialect, SyntaxNode, parse};

fn dump(node: &SyntaxNode, depth: usize, out: &mut String) {
    let r = node.text_range();
    let _ = writeln!(
        out,
        "{}{:?}@{}..{}",
        "  ".repeat(depth),
        node.kind(),
        u32::from(r.start()),
        u32::from(r.end())
    );
    for c in node.children_with_tokens() {
        match c {
            NodeOrToken::Node(n) => dump(&n, depth + 1, out),
            NodeOrToken::Token(t) => {
                let _ = writeln!(
                    out,
                    "{}{:?} {:?}",
                    "  ".repeat(depth + 1),
                    t.kind(),
                    t.text()
                );
            }
        }
    }
}

#[test]
fn recovery_fixtures_match_their_expected_trees() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/recovery");
    let bless = std::env::var_os("SAVESLOT_BLESS").is_some();
    let mut seen = 0;
    let mut entries: Vec<_> = fs::read_dir(&dir)
        .expect("recovery directory exists")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "sql"))
        .collect();
    entries.sort();
    for path in entries {
        let text = fs::read_to_string(&path).expect("fixture is UTF-8");
        let p = parse(&text, Dialect::Postgres);
        assert_eq!(p.syntax().text().to_string(), text, "{path:?} is lossless");
        let mut got = String::new();
        dump(&p.syntax(), 0, &mut got);
        for e in p.errors() {
            let _ = writeln!(
                got,
                "error {}..{}: {}",
                e.range.start, e.range.end, e.message
            );
        }
        let expected_path = path.with_extension("expected");
        if bless {
            fs::write(&expected_path, &got).expect("write expectation");
        } else {
            let want = fs::read_to_string(&expected_path).unwrap_or_else(|_| {
                panic!("{expected_path:?} is missing; run with SAVESLOT_BLESS=1")
            });
            assert_eq!(got, want, "{path:?}");
        }
        seen += 1;
    }
    assert!(seen >= 5, "fixtures were found");
}
