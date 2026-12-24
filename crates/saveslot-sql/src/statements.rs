//! Statement ranges for running SQL: the statements of a script and the one at the caret. They
//! come from the parse tree, so they agree with what the editor highlights and folds.

use std::ops::Range;

use crate::syntax_kind::SyntaxKind;
use crate::{Dialect, SyntaxNode, parse_from};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementSpan {
    /// The statement text without its terminating `;` and without surrounding whitespace/comments.
    pub byte_range: Range<usize>,
    /// Upper-cased first keyword (`SELECT`, `CREATE`, …); empty for statements that start otherwise.
    pub first_keyword: String,
    /// Where the region owned by this statement ends: just past its `;` (or the end of the input).
    /// Used by [`statement_at`] to decide which statement a cursor belongs to.
    pub region_end: usize,
    /// A psql meta-command line (`\set x 1`) rather than SQL. It stays in the list, so what was
    /// sent to the server before is still sent; the editor can treat it specially later.
    pub is_meta: bool,
    /// For a MySQL `DELIMITER x` line: the terminator it sets (`;` for the default). Such a line
    /// is a client command, never sent to the server.
    pub delimiter: Option<String>,
}

impl StatementSpan {
    pub fn text<'a>(&self, sql: &'a str) -> &'a str {
        &sql[self.byte_range.clone()]
    }
}

/// Split a script into statements (PostgreSQL lexing). Empty statements and comment-only chunks are
/// dropped.
///
/// Handles `$$` bodies, strings and comments (via the lexer) and SQL-standard function bodies
/// (`CREATE FUNCTION … BEGIN ATOMIC …; …; END`), whose inner semicolons do not end the statement.
pub fn split(sql: &str) -> Vec<StatementSpan> {
    split_dialect(sql, Dialect::Postgres)
}

pub fn split_dialect(sql: &str, dialect: Dialect) -> Vec<StatementSpan> {
    split_dialect_from(sql, dialect, None)
}

/// As [`split_dialect`], for text that starts inside a MySQL `DELIMITER x` of an earlier chunk.
pub fn split_dialect_from(
    sql: &str,
    dialect: Dialect,
    delimiter: Option<&str>,
) -> Vec<StatementSpan> {
    spans(&parse_from(sql, dialect, delimiter).syntax(), sql.len())
}

fn spans(root: &SyntaxNode, text_len: usize) -> Vec<StatementSpan> {
    let mut out = Vec::new();
    let mut elements = root.children_with_tokens().peekable();
    while let Some(el) = elements.next() {
        let Some(node) = el.into_node() else { continue };
        let is_delimiter = node.kind() == SyntaxKind::DELIMITER_STMT;
        let is_meta = is_delimiter || node.kind() == SyntaxKind::META_STMT;
        let range = node.text_range();
        let byte_range = usize::from(range.start())..usize::from(range.end());
        // The region runs to the `;` that ends the statement, else to the end of the input when
        // nothing follows, else it is just the statement (a meta-command or another statement
        // follows).
        let mut region_end = byte_range.end;
        let mut rest = elements.clone();
        let mut ended = true;
        for next in rest.by_ref() {
            match next.kind() {
                SyntaxKind::SEMICOLON => {
                    region_end = usize::from(next.text_range().end());
                    ended = false;
                    break;
                }
                k if k.is_trivia() => {}
                _ => {
                    ended = false;
                    break;
                }
            }
        }
        if ended {
            region_end = text_len;
        }
        let first_keyword = node
            .first_token()
            .filter(|t| t.kind() == SyntaxKind::WORD && !is_meta)
            .map(|t| t.text().to_uppercase())
            .unwrap_or_default();
        let delimiter = is_delimiter.then(|| {
            node.text()
                .to_string()
                .split_whitespace()
                .nth(1)
                .unwrap_or(";")
                .to_owned()
        });
        out.push(StatementSpan {
            byte_range,
            first_keyword,
            region_end,
            is_meta,
            delimiter,
        });
    }
    out
}

/// The statement a cursor (a byte offset) is in.
///
/// A cursor directly after a statement's `;` (or on the same line after it) belongs to that
/// statement; a cursor in indentation or a comment directly above a statement belongs to it; a
/// cursor after the last statement picks the last one. On a blank line or a comment set apart by
/// one, between statements, it picks the statement before; before the first statement, the first.
pub fn statement_at(sql: &str, cursor: usize) -> Option<StatementSpan> {
    statement_at_dialect(sql, cursor, Dialect::Postgres)
}

/// As [`statement_at`], with the statements framed the way `dialect` reads them.
pub fn statement_at_dialect(sql: &str, cursor: usize, dialect: Dialect) -> Option<StatementSpan> {
    let spans = split_dialect(sql, dialect);
    // A cursor inside a multi-byte character would panic the slicing below; snap it back to the
    // start of that character.
    let cursor = sql.floor_char_boundary(cursor);
    for s in &spans {
        // A terminated statement also owns blanks after its `;` on the same line.
        let owned_end = if s.region_end > s.byte_range.end {
            let rest = &sql[s.region_end..];
            s.region_end
                + rest
                    .find(|c: char| c != ' ' && c != '\t')
                    .unwrap_or(rest.len())
        } else {
            s.byte_range.end
        };
        if cursor >= s.byte_range.start && cursor <= owned_end {
            return Some(s.clone());
        }
    }
    // In whitespace/comments between statements.
    let next = spans.iter().position(|s| cursor < s.byte_range.start);
    match next {
        // Before the first statement: that one.
        Some(0) => spans.first().cloned(),
        // A comment or indentation directly above the next statement belongs to it; a blank line
        // in between sets it apart, and the cursor then belongs to the statement before.
        Some(i) if touches_next(sql, cursor, spans[i].byte_range.start) => Some(spans[i].clone()),
        Some(i) => spans.get(i - 1).cloned(),
        None => spans.last().cloned(),
    }
}

/// No blank line between the line of `cursor` and the statement starting at `next_start`.
fn touches_next(sql: &str, cursor: usize, next_start: usize) -> bool {
    let line_start = sql[..cursor].rfind('\n').map_or(0, |i| i + 1);
    sql[line_start..next_start]
        .split('\n')
        .all(|line| !line.trim().is_empty())
        // The statement's own line: what precedes it there is indentation, which is not blank
        // text, but the last piece is empty when the statement starts a line.
        || sql[line_start..next_start]
            .rsplit_once('\n')
            .is_some_and(|(above, last)| {
                last.trim().is_empty() && above.split('\n').all(|l| !l.trim().is_empty())
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(sql: &str) -> Vec<String> {
        split(sql).iter().map(|s| s.text(sql).to_owned()).collect()
    }

    #[test]
    fn splits_on_semicolons_and_drops_empties_and_comment_only_chunks() {
        assert_eq!(
            texts("select 1; select 2;; ;\n-- only a comment\n;/* x */; select 3"),
            ["select 1", "select 2", "select 3"]
        );
        assert!(split("").is_empty() && split("  \n-- c\n").is_empty() && split(";;;").is_empty());
        let s = split("  select 1 ;  ");
        assert_eq!(s[0].byte_range, 2..10);
        assert_eq!(s[0].first_keyword, "SELECT");
    }

    #[test]
    fn dollar_quoted_function_bodies_stay_whole() {
        let sql = "create function f() returns int language plpgsql as $$ begin perform 1; return 2; end $$; select f();";
        let t = texts(sql);
        assert_eq!(t.len(), 2);
        assert!(t[0].ends_with("end $$") && t[0].contains("perform 1; return 2;"));
        let tagged = "do $body$ begin raise notice 'a;b'; end $body$; select 1";
        assert_eq!(texts(tagged).len(), 2);
    }

    #[test]
    fn strings_comments_and_quoted_identifiers_hide_semicolons() {
        assert_eq!(
            texts("select 'a;b', \"c;d\", E'e\\';f' -- g;h\n; select /* ; */ 2").len(),
            2
        );
        assert_eq!(texts("select 1 /* never closed ; select 2").len(), 1);
    }

    #[test]
    fn sql_standard_function_bodies() {
        let sql = "create function add(a int, b int) returns int language sql begin atomic select a + b; select case when a > 1 then 1 else 2 end; end; select 9";
        let t = texts(sql);
        assert_eq!(t.len(), 2, "{t:?}");
        assert!(t[0].ends_with("end") && t[0].contains("select a + b;"));
        assert_eq!(t[1], "select 9");
        // `begin;` / `begin transaction` are ordinary statements.
        assert_eq!(texts("begin; select 1; commit").len(), 3);
    }

    #[test]
    fn cockroach_and_other_dialect_statements() {
        for (sql, kw) in [
            ("SHOW RANGES FROM TABLE t", "SHOW"),
            ("SELECT * FROM t AS OF SYSTEM TIME '-10s'", "SELECT"),
            ("UPSERT INTO t VALUES (1)", "UPSERT"),
            ("with x as (select 1) select * from x", "WITH"),
        ] {
            let s = split(sql);
            assert_eq!((s.len(), s[0].first_keyword.as_str()), (1, kw), "{sql}");
        }
    }

    #[test]
    fn first_keyword_skips_comments_and_handles_non_words() {
        assert_eq!(
            split("/* c */ -- d\n  Create table x()")[0].first_keyword,
            "CREATE"
        );
        assert_eq!(split("(select 1)")[0].first_keyword, "");
        assert_eq!(split("é = 1")[0].first_keyword, "É");
    }

    // ---- cursor lookup ----

    fn at(sql: &str, marker: &str) -> String {
        // The cursor sits where `|` is in `marker`-annotated text.
        let _ = marker;
        let cur = sql.find('|').unwrap();
        let clean = sql.replace('|', "");
        statement_at(&clean, cur)
            .map(|s| s.text(&clean).to_owned())
            .unwrap_or_default()
    }

    #[test]
    fn cursor_in_the_second_of_three_statements() {
        let s = "select 1;\nselect 2|;\nselect 3;";
        assert_eq!(at(s, ""), "select 2");
        assert_eq!(at("select 1;\nsel|ect 2;\nselect 3;", ""), "select 2");
        assert_eq!(at("|select 1;\nselect 2;", ""), "select 1");
        assert_eq!(at("select 1;\nselect 2;\nselect |3", ""), "select 3");
    }

    #[test]
    fn cursor_right_after_a_semicolon_picks_the_preceding_statement() {
        assert_eq!(at("select 1;|\nselect 2;", ""), "select 1");
        assert_eq!(at("select 1;|select 2;", ""), "select 1");
        assert_eq!(at("select 1;  |\nselect 2;", ""), "select 1");
        // On the next line (leading whitespace of the next statement): the next statement.
        assert_eq!(at("select 1;\n|select 2;", ""), "select 2");
        assert_eq!(at("select 1;\n  |select 2;", ""), "select 2");
    }

    #[test]
    fn a_blank_line_between_statements_belongs_to_the_previous_one() {
        assert_eq!(at("select 1;\n|\nselect 2;", ""), "select 1");
        assert_eq!(at("select 1;\n\n|\nselect 2;", ""), "select 1");
        assert_eq!(at("select 1;\n\n  |  \nselect 2;", ""), "select 1");
        // A comment right above a statement is part of it; one set apart by a blank line is not.
        assert_eq!(at("select 1;\n-- next|\nselect 2;", ""), "select 2");
        assert_eq!(at("select 1;\n-- n|ote\n\nselect 2;", ""), "select 1");
        assert_eq!(at("select 1;\n\n-- ab|ove\nselect 2;", ""), "select 2");
        // Before the first statement, and after the last one.
        assert_eq!(at("\n|\nselect 1;\nselect 2;", ""), "select 1");
        assert_eq!(at("select 1;\nselect 2;\n\n|", ""), "select 2");
        assert_eq!(at("select 1;\nselect 2;\n-- t|ail", ""), "select 2");
    }

    #[test]
    fn a_cursor_inside_a_multi_byte_character_does_not_panic() {
        // Found by the property test on CI: offset 24 falls inside the first emoji.
        let sql = "'E';----😀 😀 é --😀\n'";
        for cursor in 0..=sql.len() {
            assert!(statement_at(sql, cursor).is_some());
        }
    }

    #[test]
    fn cursor_edge_cases() {
        assert_eq!(
            at("select 1;\n\n\n|", ""),
            "select 1",
            "after the last statement"
        );
        assert_eq!(at("-- c|\nselect 1", ""), "select 1", "in leading comments");
        assert_eq!(at("|", ""), "");
        assert_eq!(
            statement_at("select 1", 999).map(|s| s.byte_range),
            Some(0..8)
        );
        // Inside a dollar-quoted body the whole statement is chosen.
        assert_eq!(
            at("do $$ begin per|form 1; end $$; select 2", ""),
            "do $$ begin perform 1; end $$"
        );
    }

    #[test]
    fn meta_commands_stay_in_the_list_but_are_marked() {
        let sql = "\\set x 1\nselect 1 \\gexec";
        let s = split(sql);
        let got: Vec<_> = s
            .iter()
            .map(|s| (s.text(sql), s.is_meta, s.first_keyword.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("\\set x 1", true, ""),
                ("select 1", false, "SELECT"),
                ("\\gexec", true, "")
            ]
        );
    }

    #[test]
    fn an_unclosed_function_body_runs_to_the_end() {
        let sql = "create function f() returns int begin atomic select 1; select 2";
        assert_eq!(split(sql).len(), 1);
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use crate::{TokenKind, tokenize};
    use proptest::prelude::*;

    fn soup() -> impl Strategy<Value = String> {
        // Weighted towards the characters that make lexing hard.
        proptest::collection::vec(
            prop_oneof![
                Just("'".to_owned()),
                Just("\"".to_owned()),
                Just("$$".to_owned()),
                Just("$a$".to_owned()),
                Just(";".to_owned()),
                Just("--".to_owned()),
                Just("/*".to_owned()),
                Just("*/".to_owned()),
                Just("\n".to_owned()),
                Just(" ".to_owned()),
                Just("E'".to_owned()),
                Just("\\".to_owned()),
                Just("é".to_owned()),
                Just("😀".to_owned()),
                Just("begin atomic".to_owned()),
                Just("end".to_owned()),
                "[a-z0-9 ]{0,6}",
                any::<char>().prop_map(|c| c.to_string()),
            ],
            0..40,
        )
        .prop_map(|v| v.concat())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn lexer_never_panics_and_partitions_the_input(s in soup()) {
            let toks = tokenize(&s);
            let mut pos = 0;
            for t in &toks {
                prop_assert_eq!(t.range.start, pos);
                prop_assert!(t.range.end > t.range.start);
                prop_assert!(s.is_char_boundary(t.range.end));
                pos = t.range.end;
            }
            prop_assert_eq!(pos, s.len());
        }

        #[test]
        fn lexer_never_panics_on_arbitrary_text(s in any::<String>()) {
            let _ = tokenize(&s);
            let _ = split(&s);
        }

        #[test]
        fn splitting_then_joining_preserves_the_input(s in soup()) {
            let spans = split(&s);
            // Spans are ordered, disjoint and on char boundaries.
            let mut pos = 0;
            let mut rebuilt = String::new();
            for sp in &spans {
                prop_assert!(sp.byte_range.start >= pos && sp.byte_range.end > sp.byte_range.start);
                prop_assert!(s.is_char_boundary(sp.byte_range.start) && s.is_char_boundary(sp.byte_range.end));
                // Everything between statements is trivia and semicolons only.
                let gap = &s[pos..sp.byte_range.start];
                prop_assert!(tokenize(gap).iter().all(|t| t.kind.is_trivia() || t.kind == TokenKind::Semicolon), "gap {:?}", gap);
                rebuilt.push_str(gap);
                rebuilt.push_str(&s[sp.byte_range.clone()]);
                pos = sp.byte_range.end;
            }
            let tail = &s[pos..];
            prop_assert!(tokenize(tail).iter().all(|t| t.kind.is_trivia() || t.kind == TokenKind::Semicolon), "tail {:?}", tail);
            rebuilt.push_str(tail);
            prop_assert_eq!(rebuilt, s);
        }

        #[test]
        fn statement_at_always_returns_one_of_the_spans(s in soup(), cur in 0usize..400) {
            let spans = split(&s);
            match statement_at(&s, cur) {
                Some(sp) => prop_assert!(spans.contains(&sp)),
                None => prop_assert!(spans.is_empty()),
            }
        }
    }
}
