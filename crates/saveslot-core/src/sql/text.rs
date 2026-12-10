//! Position mapping and statement-text helpers (classification, command tags, error positions).
//! Statement framing and the lexer live in `saveslot-sql`.

use saveslot_sql::{TokenKind, tokenize};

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

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(512))]

        #[test]
        fn position_mapping_round_trips(s in any::<String>(), b in 0usize..400) {
            let b = b.min(s.len());
            let b = (0..=b).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0);
            let (l, c) = byte_to_line_col(&s, b);
            prop_assert_eq!(line_col_to_byte(&s, l, c), b);
        }
    }
}
