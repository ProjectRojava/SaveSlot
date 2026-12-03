//! Statement splitting, cursor lookup, position mapping and statement classification.

use std::ops::Range;

use super::lexer::{Token, TokenKind, tokenize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementSpan {
    /// The statement text without its terminating `;` and without surrounding whitespace/comments.
    pub byte_range: Range<usize>,
    /// Upper-cased first keyword (`SELECT`, `CREATE`, …); empty for statements that start otherwise.
    pub first_keyword: String,
    /// Where the region owned by this statement ends: just past its `;` (or the end of the input).
    /// Used by [`statement_at`] to decide which statement a cursor belongs to.
    pub region_end: usize,
}

impl StatementSpan {
    pub fn text<'a>(&self, sql: &'a str) -> &'a str {
        &sql[self.byte_range.clone()]
    }
}

fn upper_word(sql: &str, t: &Token) -> String {
    sql[t.range.clone()].to_uppercase()
}

/// Split a script into statements. Empty statements and comment-only chunks are dropped.
///
/// Handles `$$` bodies, strings and comments (via the lexer) and SQL-standard function bodies
/// (`CREATE FUNCTION … BEGIN ATOMIC …; …; END`), whose inner semicolons do not end the statement.
pub fn split(sql: &str) -> Vec<StatementSpan> {
    let tokens = tokenize(sql);
    let mut spans = Vec::new();
    let mut cur: Vec<&Token> = Vec::new(); // significant tokens of the current statement
    let (mut atomic_depth, mut prev_word): (usize, Option<String>) = (0, None);

    let finish = |cur: &mut Vec<&Token>, end_of_region: usize, spans: &mut Vec<StatementSpan>| {
        if let (Some(first), Some(last)) = (cur.first(), cur.last()) {
            let kw = if first.kind == TokenKind::Word {
                upper_word(sql, first)
            } else {
                String::new()
            };
            spans.push(StatementSpan {
                byte_range: first.range.start..last.range.end,
                first_keyword: kw,
                region_end: end_of_region,
            });
        }
        cur.clear();
    };

    for t in &tokens {
        match t.kind {
            k if k.is_trivia() => {}
            TokenKind::Semicolon if atomic_depth == 0 => {
                finish(&mut cur, t.range.end, &mut spans);
                prev_word = None;
            }
            k => {
                if k == TokenKind::Word {
                    let w = upper_word(sql, t);
                    if atomic_depth > 0 {
                        match w.as_str() {
                            "CASE" => atomic_depth += 1,
                            "END" => atomic_depth -= 1,
                            _ => {}
                        }
                    } else if w == "ATOMIC" && prev_word.as_deref() == Some("BEGIN") {
                        atomic_depth = 1;
                    }
                    prev_word = Some(w);
                } else {
                    prev_word = None;
                }
                cur.push(t);
            }
        }
    }
    finish(&mut cur, sql.len(), &mut spans);
    spans
}

/// The statement a cursor (a byte offset) is in.
///
/// A cursor directly after a statement's `;` (or on the same line after it) belongs to that
/// statement; a cursor in leading whitespace/comments belongs to the statement that follows; a
/// cursor after the last statement picks the last one.
pub fn statement_at(sql: &str, cursor: usize) -> Option<StatementSpan> {
    let spans = split(sql);
    let cursor = cursor.min(sql.len());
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
    // In whitespace/comments between statements: the next statement, else the last one.
    spans
        .iter()
        .find(|s| cursor < s.byte_range.start)
        .cloned()
        .or_else(|| spans.last().cloned())
}

// ---- positions -------------------------------------------------------------------------------

/// 0-based `(line, column)` of a byte offset; the column counts characters.
pub fn byte_to_line_col(sql: &str, byte: usize) -> (usize, usize) {
    let byte = byte.min(sql.len());
    let before = &sql[..floor_boundary(sql, byte)];
    let line = before.matches('\n').count();
    let line_start = before.rfind('\n').map_or(0, |p| p + 1);
    (line, before[line_start..].chars().count())
}

/// Inverse of [`byte_to_line_col`]; clamps to the end of the line / input.
pub fn line_col_to_byte(sql: &str, line: usize, col: usize) -> usize {
    let mut start = 0;
    for _ in 0..line {
        match sql[start..].find('\n') {
            Some(p) => start += p + 1,
            None => return sql.len(),
        }
    }
    let rest = &sql[start..];
    let line_len = rest.find('\n').unwrap_or(rest.len());
    let line_text = &rest[..line_len];
    start
        + line_text
            .char_indices()
            .nth(col)
            .map_or(line_len, |(i, _)| i)
}

fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The server reports errors as a 1-based **character** offset into the statement it was sent.
/// Map that to a byte offset in the document, where the statement starts at `stmt_start`.
pub fn error_offset_in_document(sql: &str, stmt_start: usize, position_1based_chars: u32) -> usize {
    let stmt = &sql[stmt_start.min(sql.len())..];
    let chars = (position_1based_chars as usize).saturating_sub(1);
    stmt_start
        + stmt
            .char_indices()
            .nth(chars)
            .map_or(stmt.len(), |(i, _)| i)
}

// ---- classification ----------------------------------------------------------------------------

/// CockroachDB reports syntax errors without a protocol position; the `DETAIL` carries the offending
/// line and a caret line instead (`source SQL:\n<line>\n   ^`). The caret column is a **byte** offset
/// into that line. Returns the 1-based character offset into `stmt`.
pub fn position_from_crdb_detail(detail: &str, stmt: &str) -> Option<u32> {
    let mut lines = detail.lines();
    lines.find(|l| l.trim() == "source SQL:")?;
    // CockroachDB prints the statement up to and including the failing line, then the caret line.
    let mut shown: Vec<&str> = Vec::new();
    let mut caret = None;
    for l in lines {
        if l.trim_end().chars().all(|c| c == ' ') && l.is_empty() {
            continue;
        }
        if l.trim_start_matches(' ').starts_with('^') && l.trim().chars().all(|c| c == '^') {
            caret = Some(l);
            break;
        }
        shown.push(l);
    }
    let (caret, last) = (caret?, *shown.last()?);
    let caret_bytes = caret.find('^')?;
    let col_chars = last
        .char_indices()
        .take_while(|(i, _)| *i < caret_bytes)
        .count();
    let stmt_lines: Vec<&str> = stmt.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    if shown.len() > stmt_lines.len() || shown.iter().zip(&stmt_lines).any(|(a, b)| a != b) {
        return None;
    }
    let before: usize = shown[..shown.len() - 1]
        .iter()
        .map(|l| l.chars().count() + 1)
        .sum();
    Some((before + col_chars + 1) as u32)
}

/// DDL statements invalidate the schema cache.
pub fn is_ddl_keyword(first_keyword: &str) -> bool {
    matches!(
        first_keyword,
        "CREATE"
            | "ALTER"
            | "DROP"
            | "COMMENT"
            | "GRANT"
            | "REVOKE"
            | "TRUNCATE"
            | "RENAME"
            | "REINDEX"
            | "CLUSTER"
            | "REFRESH"
            | "SECURITY"
    )
}

/// Statements SaveSlot 0.1 cannot run from the editor, with the reason to show.
pub fn unsupported_reason(statement: &str) -> Option<&'static str> {
    let toks: Vec<String> = tokenize(statement)
        .into_iter()
        .filter(|t| t.kind == TokenKind::Word)
        .map(|t| statement[t.range].to_uppercase())
        .collect();
    match toks.first().map(String::as_str) {
        Some("LISTEN") | Some("UNLISTEN") => Some(
            "LISTEN/UNLISTEN are not supported in the SQL editor (notifications are not delivered).",
        ),
        Some("COPY") if toks.iter().any(|w| w == "STDIN" || w == "STDOUT") => Some(
            "COPY … FROM STDIN / TO STDOUT is not supported in the SQL editor. Use COPY with a server file, or the export feature.",
        ),
        _ => None,
    }
}

/// Can this statement be wrapped in `DECLARE … CURSOR` for a bounded fetch?
pub fn is_cursorable(first_keyword: &str) -> bool {
    matches!(first_keyword, "SELECT" | "WITH" | "VALUES" | "TABLE")
}

/// A command tag like the server's (`UPDATE 3`, `CREATE TABLE`) built from the statement text, because
/// the protocol layer only hands us the affected row count.
pub fn command_tag(statement: &str, affected: u64) -> String {
    let words: Vec<String> = tokenize(statement)
        .into_iter()
        .filter(|t| t.kind == TokenKind::Word)
        .take(4)
        .map(|t| statement[t.range].to_uppercase())
        .collect();
    let w = |i: usize| words.get(i).map(String::as_str).unwrap_or("");
    match w(0) {
        "INSERT" => format!("INSERT 0 {affected}"),
        "UPDATE" | "DELETE" | "MERGE" | "SELECT" | "COPY" | "FETCH" | "MOVE" | "UPSERT" => {
            format!("{} {affected}", w(0))
        }
        "CREATE" | "ALTER" | "DROP" => {
            // CREATE [OR REPLACE] [UNIQUE] [TEMP|TEMPORARY] [UNLOGGED] <object>
            let skip = [
                "OR",
                "REPLACE",
                "UNIQUE",
                "TEMP",
                "TEMPORARY",
                "UNLOGGED",
                "GLOBAL",
                "LOCAL",
                "MATERIALIZED",
            ];
            let obj = words
                .iter()
                .skip(1)
                .find(|x| !skip.contains(&x.as_str()))
                .map(String::as_str)
                .unwrap_or("");
            let mat = words.iter().any(|x| x == "MATERIALIZED");
            format!("{} {}{}", w(0), if mat { "MATERIALIZED " } else { "" }, obj)
                .trim()
                .to_owned()
        }
        "BEGIN" | "START" => "BEGIN".to_owned(),
        "COMMIT" | "END" => "COMMIT".to_owned(),
        "ROLLBACK" | "ABORT" => "ROLLBACK".to_owned(),
        "" => String::new(),
        other => {
            // SET, SHOW, GRANT, TRUNCATE TABLE, DO, COMMENT ON …
            if matches!(
                other,
                "TRUNCATE"
                    | "COMMENT"
                    | "DO"
                    | "SET"
                    | "RESET"
                    | "GRANT"
                    | "REVOKE"
                    | "ANALYZE"
                    | "VACUUM"
                    | "REFRESH"
            ) {
                if other == "TRUNCATE" {
                    "TRUNCATE TABLE".to_owned()
                } else if other == "COMMENT" {
                    "COMMENT".to_owned()
                } else {
                    other.to_owned()
                }
            } else {
                other.to_owned()
            }
        }
    }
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

    #[test]
    fn unsupported_statements() {
        assert!(
            unsupported_reason("COPY t FROM STDIN")
                .unwrap()
                .contains("COPY")
        );
        assert!(unsupported_reason("copy (select 1) to stdout with csv").is_some());
        assert!(unsupported_reason("COPY t FROM '/tmp/x.csv'").is_none());
        assert!(unsupported_reason("listen chan").is_some());
        assert!(unsupported_reason("select 'stdin'").is_none());
    }

    #[test]
    fn ddl_detection() {
        for k in [
            "CREATE", "ALTER", "DROP", "COMMENT", "GRANT", "REVOKE", "TRUNCATE", "RENAME",
        ] {
            assert!(is_ddl_keyword(k), "{k}");
        }
        for k in ["SELECT", "INSERT", "UPDATE", "DELETE", "SHOW", "BEGIN"] {
            assert!(!is_ddl_keyword(k), "{k}");
        }
        assert!(
            is_cursorable("SELECT")
                && is_cursorable("WITH")
                && !is_cursorable("INSERT")
                && !is_cursorable("SHOW")
        );
    }

    #[test]
    fn command_tags() {
        assert_eq!(command_tag("update t set a=1", 3), "UPDATE 3");
        assert_eq!(command_tag("insert into t values (1)", 1), "INSERT 0 1");
        assert_eq!(command_tag("create table x()", 0), "CREATE TABLE");
        assert_eq!(
            command_tag("CREATE OR REPLACE FUNCTION f() ...", 0),
            "CREATE FUNCTION"
        );
        assert_eq!(
            command_tag("create unique index i on t(a)", 0),
            "CREATE INDEX"
        );
        assert_eq!(
            command_tag("create materialized view m as select 1", 0),
            "CREATE MATERIALIZED VIEW"
        );
        assert_eq!(command_tag("drop table if exists x", 0), "DROP TABLE");
        assert_eq!(command_tag("begin", 0), "BEGIN");
        assert_eq!(command_tag("end", 0), "COMMIT");
        assert_eq!(command_tag("abort", 0), "ROLLBACK");
        assert_eq!(command_tag("truncate t", 0), "TRUNCATE TABLE");
        assert_eq!(command_tag("set x = 1", 0), "SET");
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
        assert_eq!(at("select 1;\n|\nselect 2;", ""), "select 2");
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

    // ---- positions ----

    #[test]
    fn line_and_column_use_characters() {
        let s = "select 'é表😀', x\nfrom t";
        assert_eq!(byte_to_line_col(s, 0), (0, 0));
        let at_x = s.find(", x").unwrap() + 2;
        assert_eq!(byte_to_line_col(s, at_x), (0, 14));
        assert_eq!(byte_to_line_col(s, s.find("from").unwrap()), (1, 0));
        assert_eq!(line_col_to_byte(s, 0, 14), at_x);
        assert_eq!(line_col_to_byte(s, 1, 99), s.len());
        assert_eq!(line_col_to_byte(s, 9, 0), s.len());
        // Offsets inside a char round down instead of panicking.
        assert_eq!(byte_to_line_col(s, 9).0, 0);
    }

    #[test]
    fn cockroach_error_positions_come_from_the_detail_caret() {
        // Caret columns are byte offsets: 'é表😀' is 9 bytes but 3 characters.
        let stmt = "select 'é表😀' + from nowhere";
        let detail = format!("source SQL:\n{stmt}\n{}^", " ".repeat(21));
        let pos = position_from_crdb_detail(&detail, stmt).unwrap();
        assert_eq!(&stmt[error_offset_in_document(stmt, 0, pos)..][..4], "from");
        // Multi-line statement: the detail shows only the failing line.
        let stmt = "select 1 +\nfrom x where";
        let pos =
            position_from_crdb_detail("source SQL:\nselect 1 +\nfrom x where\n^", stmt).unwrap();
        assert_eq!(error_offset_in_document(stmt, 0, pos), 11);
        assert_eq!(position_from_crdb_detail("no caret here", stmt), None);
        assert_eq!(
            position_from_crdb_detail("source SQL:\nother line\n^", stmt),
            None
        );
    }

    #[test]
    fn server_error_positions_are_one_based_characters() {
        // Error on line 2: `selec` typo after a line with multi-byte characters.
        let doc = "select 'é表😀';\nselec 2;";
        let stmt2 = doc.find("selec 2").unwrap();
        // The server saw "selec 2" and points at char 1.
        let off = error_offset_in_document(doc, stmt2, 1);
        assert_eq!(&doc[off..off + 5], "selec");
        assert_eq!(byte_to_line_col(doc, off), (1, 0));
        // Position inside a statement with multi-byte chars before the error.
        let doc = "select 'é表😀' + x";
        let off = error_offset_in_document(doc, 0, 14); // 1-based char of the `+`
        assert_eq!(&doc[off..off + 1], "+");
        assert_eq!(byte_to_line_col(doc, off), (0, 13));
        assert_eq!(error_offset_in_document("abc", 0, 99), 3);
        assert_eq!(error_offset_in_document("abc", 0, 0), 0);
    }
}

#[cfg(test)]
mod properties {
    use super::*;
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

        #[test]
        fn position_mapping_round_trips(s in soup(), b in 0usize..400) {
            let b = b.min(s.len());
            let b = (0..=b).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0);
            let (l, c) = byte_to_line_col(&s, b);
            prop_assert_eq!(line_col_to_byte(&s, l, c), b);
        }
    }
}
