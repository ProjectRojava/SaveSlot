//! SQL lexer, resilient parser and lossless syntax tree (ADR-022).
//!
//! The tree is a pure function of the text and the [`Dialect`]: it never fails, every byte of the
//! input is in it, and a statement the grammar does not cover is an `OPAQUE_STMT` instead of an
//! error. The crate has no I/O, no UI and no workspace dependencies.
//!
//! Statement ranges for running SQL come from here ([`split`], [`statement_at`]).

pub mod ast;
mod build;
mod dialect;
mod grammar;
mod keywords;
pub mod lexer;
pub mod parser;
mod statements;
mod syntax_kind;

use std::ops::Range;

use rowan::GreenNode;

pub use dialect::{Dialect, MySqlSyntax};
pub use keywords::{is_name, is_reserved};
pub use lexer::{
    Delimiter, LexConfig, Token, TokenKind, VersionedComments, tokenize, tokenize_dialect,
    tokenize_with,
};
pub use statements::{
    StatementSpan, split, split_dialect, split_dialect_from, statement_at, statement_at_dialect,
};
pub use syntax_kind::{SqlLanguage, SyntaxElement, SyntaxKind, SyntaxNode, SyntaxToken};

/// Something wrong with the text, positioned at the token where it was noticed (an empty range at
/// the end of the input when the text ended too soon).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    pub message: String,
    pub range: Range<usize>,
}

/// The result of parsing: a tree that always exists, plus the errors found while building it.
#[derive(Debug, Clone)]
pub struct Parse {
    green: GreenNode,
    errors: Vec<SyntaxError>,
}

impl Parse {
    /// The `ROOT` node.
    pub fn syntax(&self) -> SyntaxNode {
        SyntaxNode::new_root(self.green.clone())
    }

    pub fn errors(&self) -> &[SyntaxError] {
        &self.errors
    }
}

pub fn parse(text: &str, dialect: Dialect) -> Parse {
    parse_from(text, dialect, None)
}

/// As [`parse`], for text that starts inside a `DELIMITER x` of an earlier chunk (MySQL).
pub fn parse_from(text: &str, dialect: Dialect, delimiter: Option<&str>) -> Parse {
    let all = tokenize_dialect(text, dialect, delimiter);
    let significant: Vec<Token> = all
        .iter()
        .filter(|t| !t.kind.is_trivia())
        .cloned()
        .collect();
    let mut p = parser::Parser::new(text, &significant, dialect);
    grammar::root(&mut p);
    let (green, errors) = build::build(text, &all, p.finish());
    Parse { green, errors }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A compact tree dump: `NODE@start..end` per node, tokens with their text.
    fn dump(node: &SyntaxNode) -> String {
        fn go(el: SyntaxElement, depth: usize, out: &mut String) {
            let pad = "  ".repeat(depth);
            match el {
                rowan::NodeOrToken::Node(n) => {
                    let r = n.text_range();
                    out.push_str(&format!(
                        "{pad}{:?}@{}..{}\n",
                        n.kind(),
                        u32::from(r.start()),
                        u32::from(r.end())
                    ));
                    for c in n.children_with_tokens() {
                        go(c, depth + 1, out);
                    }
                }
                rowan::NodeOrToken::Token(t) => {
                    out.push_str(&format!("{pad}{:?} {:?}\n", t.kind(), t.text()));
                }
            }
        }
        let mut s = String::new();
        go(rowan::NodeOrToken::Node(node.clone()), 0, &mut s);
        s
    }

    #[test]
    fn the_tree_is_lossless_and_statements_are_tight() {
        let text = "  select 1 ; -- c\n\nselect (2)";
        let p = parse(text, Dialect::Postgres);
        assert_eq!(p.syntax().text().to_string(), text);
        assert!(p.errors().is_empty());
        let stmts: Vec<_> = p
            .syntax()
            .children()
            .map(|n| (n.kind(), n.text().to_string()))
            .collect();
        assert_eq!(
            stmts,
            [
                (SyntaxKind::SELECT_STMT, "select 1".to_owned()),
                (SyntaxKind::SELECT_STMT, "select (2)".to_owned())
            ]
        );
    }

    #[test]
    fn precede_makes_a_completed_node_the_child_of_a_new_one() {
        // `a + b + c` shape: BIN(BIN(a + b) + c), built left-associatively.
        let text = "a+b+c";
        let all = tokenize(text);
        let sig: Vec<Token> = all.clone();
        let mut p = parser::Parser::new(text, &sig, Dialect::Postgres);
        let root = p.start();
        let m = p.start();
        p.bump();
        let mut lhs = m.complete(&mut p, SyntaxKind::OPAQUE_STMT);
        while !p.eof() {
            let m = lhs.precede(&mut p);
            p.bump(); // operator
            p.bump(); // operand
            lhs = m.complete(&mut p, SyntaxKind::ERROR);
        }
        root.complete(&mut p, SyntaxKind::ROOT);
        let (green, errors) = build::build(text, &all, p.finish());
        assert!(errors.is_empty());
        let tree = dump(&SyntaxNode::new_root(green));
        assert_eq!(
            tree,
            "ROOT@0..5\n  ERROR@0..5\n    ERROR@0..3\n      OPAQUE_STMT@0..1\n        WORD \"a\"\n      OPERATOR \"+\"\n      WORD \"b\"\n    OPERATOR \"+\"\n    WORD \"c\"\n"
        );
    }

    #[test]
    fn errors_point_at_the_token_or_the_end() {
        let p = parse("select (1; select 2)", Dialect::Postgres);
        let e: Vec<_> = p
            .errors()
            .iter()
            .map(|e| (e.message.as_str(), e.range.clone()))
            .collect();
        assert_eq!(
            e,
            [
                ("expected `)`, found `;`", 9..10),
                ("unexpected `)`; expected the end of the statement", 19..20)
            ]
        );
        let p = parse("select (1", Dialect::Postgres);
        assert_eq!(p.errors()[0].range, 9..9);
    }

    #[test]
    fn an_error_node_never_swallows_the_next_statement() {
        let text = ") ; select 1";
        let p = parse(text, Dialect::Postgres);
        let kinds: Vec<_> = p.syntax().children().map(|n| n.kind()).collect();
        assert_eq!(kinds, [SyntaxKind::OPAQUE_STMT, SyntaxKind::SELECT_STMT]);
        let first = p.syntax().first_child().expect("first statement");
        assert_eq!(first.text(), ")");
        assert_eq!(
            first.first_child().map(|c| c.kind()),
            Some(SyntaxKind::ERROR)
        );
    }

    #[test]
    fn unterminated_literals_are_reported_and_keep_the_tree_lossless() {
        for (text, msg) in [
            ("select 'abc", "unterminated string literal"),
            ("select \"abc", "unterminated quoted identifier"),
            ("select $$abc", "unterminated dollar-quoted string"),
            ("select 1 /* abc", "unterminated comment"),
        ] {
            let p = parse(text, Dialect::Postgres);
            assert_eq!(p.syntax().text().to_string(), text);
            assert_eq!(p.errors().len(), 1, "{text}");
            assert_eq!(p.errors()[0].message, msg);
        }
    }

    #[test]
    fn meta_commands_are_their_own_statements() {
        let text = "\\set x 1\nselect 1 \\gexec\nselect 2;";
        let p = parse(text, Dialect::Postgres);
        let kinds: Vec<_> = p
            .syntax()
            .children()
            .map(|n| (n.kind(), n.text().to_string()))
            .collect();
        assert_eq!(
            kinds,
            [
                (SyntaxKind::META_STMT, "\\set x 1".to_owned()),
                (SyntaxKind::SELECT_STMT, "select 1".to_owned()),
                (SyntaxKind::META_STMT, "\\gexec".to_owned()),
                (SyntaxKind::SELECT_STMT, "select 2".to_owned()),
            ]
        );
    }

    #[test]
    fn sqlite_binds_question_marks_and_colon_names() {
        let p = parse("select ?1, :x", Dialect::Sqlite);
        let params = p
            .syntax()
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| t.kind() == SyntaxKind::PARAM)
            .count();
        assert_eq!(params, 2);
    }

    mod properties {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(512))]

            #[test]
            fn the_tree_always_contains_every_byte_and_errors_are_in_range(
                s in any::<String>(),
                d in prop_oneof![Just(Dialect::Postgres), Just(Dialect::CockroachDb), Just(Dialect::Sqlite)],
            ) {
                let p = parse(&s, d);
                prop_assert_eq!(p.syntax().text().to_string(), s.clone());
                for e in p.errors() {
                    prop_assert!(e.range.start <= e.range.end && e.range.end <= s.len());
                    prop_assert!(s.is_char_boundary(e.range.start) && s.is_char_boundary(e.range.end));
                }
            }

            #[test]
            fn a_statement_node_never_contains_a_semicolon_outside_a_function_body(s in "[a-z0-9 ;()'\\\\\n]{0,60}") {
                let p = parse(&s, Dialect::Postgres);
                prop_assert_eq!(p.syntax().text().to_string(), s.clone());
                for stmt in p.syntax().children() {
                    let has_atomic = stmt.text().to_string().to_ascii_lowercase().contains("atomic");
                    let semis = stmt
                        .descendants_with_tokens()
                        .filter_map(|e| e.into_token())
                        .any(|t| t.kind() == SyntaxKind::SEMICOLON);
                    prop_assert!(!semis || has_atomic);
                }
            }
        }
    }

    #[test]
    fn hostile_nesting_neither_overflows_the_stack_nor_loses_bytes() {
        for text in [
            "(".repeat(20_000),
            "select (".repeat(5_000),
            format!("select {}1", "- ".repeat(20_000)),
            format!("select {}1{}", "(".repeat(5_000), ")".repeat(5_000)),
            "select * from (".repeat(3_000),
            "select case ".repeat(3_000),
            "select a ".to_owned() + &"union (select 1 ".repeat(3_000),
            "select ".to_owned() + &"not ".repeat(20_000) + "a",
            "select * from a ".to_owned() + &"join b on true ".repeat(20_000),
            "select a".to_owned() + &" + a".repeat(50_000),
            "select 1".to_owned() + &" union select 1".repeat(50_000),
            "select a".to_owned() + &"::int::int".repeat(30_000),
        ] {
            let p = parse(&text, Dialect::Postgres);
            assert_eq!(p.syntax().text().to_string(), text);
            assert!(
                !p.errors().is_empty() || text.contains("join"),
                "{}",
                &text[..text.len().min(40)]
            );
        }
    }

    mod grammar_properties {
        use super::*;
        use proptest::prelude::*;

        /// Words and punctuation that steer the grammar into every branch.
        fn sql_soup() -> impl Strategy<Value = String> {
            let pieces = [
                "select",
                "from",
                "where",
                "group",
                "by",
                "having",
                "order",
                "limit",
                "offset",
                "with",
                "recursive",
                "as",
                "union",
                "all",
                "intersect",
                "except",
                "values",
                "table",
                "join",
                "left",
                "on",
                "using",
                "natural",
                "cross",
                "lateral",
                "case",
                "when",
                "then",
                "else",
                "end",
                "cast",
                "array",
                "row",
                "exists",
                "in",
                "between",
                "and",
                "or",
                "not",
                "is",
                "null",
                "like",
                "over",
                "partition",
                "window",
                "rows",
                "range",
                "filter",
                "within",
                "distinct",
                "for",
                "update",
                "fetch",
                "first",
                "(",
                ")",
                "[",
                "]",
                ",",
                ".",
                "*",
                "::",
                "=",
                "+",
                "-",
                "||",
                ":",
                ";",
                "a",
                "b",
                "t",
                "1",
                "'s'",
                "\"q\"",
                "$1",
                " ",
                "\n",
                "\\gexec",
                "/*",
                "'",
            ];
            proptest::collection::vec(proptest::sample::select(pieces.to_vec()), 0..60)
                .prop_map(|v| v.join(" "))
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(2000))]

            #[test]
            fn the_grammar_never_panics_and_keeps_every_byte(s in sql_soup()) {
                for d in [Dialect::Postgres, Dialect::CockroachDb, Dialect::Sqlite] {
                    let p = parse(&s, d);
                    prop_assert_eq!(p.syntax().text().to_string(), s.clone());
                    // Statements are disjoint and a statement never contains a top-level `;`.
                    for stmt in p.syntax().children() {
                        prop_assert!(ast::Statement::cast(stmt.clone()).is_some(), "{:?}", stmt.kind());
                    }
                }
            }
        }
    }
}
