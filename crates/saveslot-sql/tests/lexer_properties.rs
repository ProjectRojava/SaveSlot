//! MySQL and MariaDB lexing under every combination of the flags that change it (ADR-084): the
//! tokens always cover the input and split only on character boundaries, and a `;` inside a
//! string, comment or quoted name never ends a statement while one outside always does.

use proptest::prelude::*;
use saveslot_sql::{Dialect, MySqlSyntax, TokenKind, parse, split_dialect, tokenize_with};

/// The sixteen configurations: flavour × `ANSI_QUOTES` × `NO_BACKSLASH_ESCAPES` × known version.
fn configs() -> Vec<MySqlSyntax> {
    let mut all = Vec::new();
    for bits in 0..16u32 {
        all.push(MySqlSyntax {
            mariadb: bits & 1 != 0,
            ansi_quotes: bits & 2 != 0,
            no_backslash_escapes: bits & 4 != 0,
            version: if bits & 8 != 0 { 80408 } else { 0 },
        });
    }
    all
}

fn config() -> impl Strategy<Value = MySqlSyntax> {
    prop::sample::select(configs())
}

/// Text built from the characters that decide where things end in MySQL.
fn soup() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("'"),
        Just("\""),
        Just("`"),
        Just("\\"),
        Just("/*"),
        Just("*/"),
        Just("/*!50000"),
        Just("/*!100100"),
        Just("/*M!100100"),
        Just("/*!"),
        Just("--"),
        Just("-- "),
        Just("#"),
        Just(";"),
        Just("\n"),
        Just(" "),
        Just("@"),
        Just("@@"),
        Just("_utf8mb4"),
        Just("$"),
        Just("$1"),
        Just("?"),
        Just("x'1f'"),
        Just("é"),
        Just("日本"),
        Just("select"),
        Just("1"),
        Just("<=>"),
    ];
    prop::collection::vec(piece, 0..40).prop_map(|v| v.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn tokens_cover_the_input_on_character_boundaries(s in soup(), syntax in config()) {
        let tokens = tokenize_with(&s, Dialect::MySql(syntax).lex_config());
        let mut at = 0;
        for t in &tokens {
            prop_assert_eq!(t.range.start, at);
            prop_assert!(t.range.end > t.range.start, "empty token in {:?}", s);
            prop_assert!(s.is_char_boundary(t.range.end), "{:?}", s);
            at = t.range.end;
        }
        prop_assert_eq!(at, s.len());
    }

    #[test]
    fn arbitrary_text_never_panics(s in any::<String>(), syntax in config()) {
        let tokens = tokenize_with(&s, Dialect::MySql(syntax).lex_config());
        let joined: String = tokens.iter().map(|t| &s[t.range.clone()]).collect();
        prop_assert_eq!(joined, s);
    }

    /// Items that hide a `;`, and the statement text between: the count of top-level `;` tokens is
    /// the count of `Semi` items, whatever hides in between.
    #[test]
    fn a_semicolon_hidden_by_a_quote_or_comment_is_not_a_statement_end(
        items in prop::collection::vec(0usize..12, 0..30),
        syntax in config(),
    ) {
        const HIDING: [&str; 8] = [
            "'a;b'",
            "'it''s;'",
            "`a;b`",
            "/* ; */",
            "# ; x\n",
            "-- ; x\n",
            "/*!99999999 ; */",
            "_utf8mb4'a;b'",
        ];
        let mut text = String::new();
        let mut semis = 0;
        for i in items {
            match i {
                0..=7 => text.push_str(HIDING[i]),
                8 => {
                    text.push(';');
                    semis += 1;
                }
                9 => text.push_str(" select 1 "),
                10 => text.push_str(" @a "),
                _ => text.push('\n'),
            }
        }
        let tokens = tokenize_with(&text, Dialect::MySql(syntax).lex_config());
        let found = tokens.iter().filter(|t| t.kind == TokenKind::Semicolon).count();
        // `/*!99999999 … */` hides its `;` only when the server's version is known (an unknown one
        // runs everything), so that item is counted by what the config says.
        let version_comment_runs = syntax.version == 0;
        let runs = text.matches("/*!99999999 ; */").count();
        let expected = semis + if version_comment_runs { runs } else { 0 };
        prop_assert_eq!(found, expected, "{:?}", text);
    }
}

/// Scripts with client delimiters and compound blocks, as well as the quoting characters.
fn script_soup() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        Just("DELIMITER $$\n"),
        Just("delimiter //\n"),
        Just("DELIMITER ;\n"),
        Just("DELIMITER"),
        Just("$$"),
        Just("//"),
        Just(";"),
        Just("\n"),
        Just(" "),
        Just("create procedure p() "),
        Just("create trigger t before insert on x for each row "),
        Just("begin "),
        Just("end"),
        Just("if x then "),
        Just("end if"),
        Just("case "),
        Just("loop "),
        Just("while "),
        Just("select 1"),
        Just("'"),
        Just("\""),
        Just("`"),
        Just("/*"),
        Just("*/"),
        Just("#"),
        Just("-- "),
        Just("\\"),
        Just("é"),
    ];
    prop::collection::vec(piece, 0..40).prop_map(|v| v.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// The tree keeps every byte, and the statements are ordered, disjoint and on character
    /// boundaries, whatever the delimiters and blocks do.
    #[test]
    fn the_tree_and_the_spans_cover_what_was_typed(s in script_soup(), syntax in config()) {
        let dialect = Dialect::MySql(syntax);
        prop_assert_eq!(parse(&s, dialect).syntax().text().to_string(), s.clone());
        let mut at = 0;
        for span in split_dialect(&s, dialect) {
            prop_assert!(span.byte_range.start >= at && span.byte_range.end > span.byte_range.start);
            prop_assert!(s.is_char_boundary(span.byte_range.start) && s.is_char_boundary(span.byte_range.end));
            prop_assert!(span.region_end >= span.byte_range.end && span.region_end <= s.len());
            at = span.byte_range.end;
        }
    }

    /// Restarting inside a delimiter finds what a whole-text split finds after that point.
    #[test]
    fn splitting_a_chunk_that_starts_after_a_delimiter_agrees_with_the_whole(s in script_soup()) {
        let dialect = Dialect::MySql(MySqlSyntax::default());
        let whole = split_dialect(&s, dialect);
        if let Some(i) = whole.iter().position(|sp| sp.delimiter.is_some()) {
            let sp = &whole[i];
            let rest_start = sp.byte_range.end;
            let rest = &s[rest_start..];
            let again = saveslot_sql::split_dialect_from(rest, dialect, sp.delimiter.as_deref().filter(|d| *d != ";"));
            let want: Vec<&str> = whole[i + 1..].iter().map(|x| x.text(&s)).collect();
            let got: Vec<&str> = again.iter().map(|x| x.text(rest)).collect();
            prop_assert_eq!(got, want);
        }
    }
}
