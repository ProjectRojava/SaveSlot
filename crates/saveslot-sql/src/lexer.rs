//! The SQL lexer. It never fails and never panics: unterminated constructs run to the end of the
//! input and are flagged on the token, and every byte belongs to exactly one token, so the tokens
//! always concatenate back to the input.
//!
//! It is exact about what decides where a statement ends (comments, strings, quoted identifiers,
//! dollar-quoted bodies) and about the tokens the parser and editor need (operators, parameters,
//! psql meta-commands). Keywords are not distinguished from identifiers here: both are [`Word`].
//!
//! [`Word`]: TokenKind::Word

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Whitespace,
    /// `-- …` up to (not including) the newline.
    LineComment,
    /// `/* … */`, nestable.
    BlockComment,
    /// `'…'`, `E'…'`, `U&'…'`, `B'…'`, `X'…'`, `N'…'`.
    String,
    /// `"…"`, `U&"…"`, and where the dialect allows it `` `…` `` and `[…]`.
    QuotedIdent,
    /// `$tag$ … $tag$` (including `$$`).
    DollarString,
    /// `$1`, and the patterns enabled by [`LexConfig`] (`:name`, `?`, `?1`, `${var}`).
    Param,
    /// Integer, decimal, exponent, `1_000`, `0x…`, `0o…`, `0b…`.
    Number,
    /// Keyword or unquoted identifier.
    Word,
    Semicolon,
    /// A run of operator characters (`+`, `<=`, `->>`, `@>`, …), split by the PostgreSQL rules.
    Operator,
    /// A psql meta-command (`\set x 1`, `\gexec`) up to the end of the line.
    MetaCommand,
    /// Any other single character, `::` or `:=`.
    Punct,
}

impl TokenKind {
    /// Whitespace and comments: skipped when looking for the first keyword.
    pub fn is_trivia(self) -> bool {
        matches!(
            self,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub range: Range<usize>,
    /// A string, quoted identifier, dollar-quoted body or block comment that runs to the end of the
    /// input without its closing delimiter.
    pub unterminated: bool,
}

/// Parameter patterns beyond `$n`. They are off by default because `:`, `?` and `${` mean other
/// things in PostgreSQL; the editor turns them on per file (ED-7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LexConfig {
    /// `:name`
    pub colon_named: bool,
    /// `?` and `?1`
    pub question: bool,
    /// `${var}`
    pub dollar_brace: bool,
    /// `` `name` `` is a quoted identifier (SQLite, MySQL).
    pub backtick_quote: bool,
    /// `[name]` is a quoted identifier (SQLite).
    pub bracket_quote: bool,
}

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || !c.is_ascii()
}

fn is_op_char(b: u8) -> bool {
    matches!(
        b,
        b'+' | b'-'
            | b'*'
            | b'/'
            | b'<'
            | b'>'
            | b'='
            | b'~'
            | b'!'
            | b'@'
            | b'#'
            | b'%'
            | b'^'
            | b'&'
            | b'|'
            | b'`'
            | b'?'
    )
}

/// Tokenize `s` with the default configuration. The returned ranges are contiguous and cover the
/// whole input.
pub fn tokenize(s: &str) -> Vec<Token> {
    tokenize_with(s, LexConfig::default())
}

pub fn tokenize_with(s: &str, cfg: LexConfig) -> Vec<Token> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let mut unterminated = false;
        let c = s[i..].chars().next().expect("i is on a char boundary");
        let kind = match c {
            c if c.is_whitespace() => {
                i += c.len_utf8();
                while let Some(n) = s[i..].chars().next().filter(|n| n.is_whitespace()) {
                    i += n.len_utf8();
                }
                TokenKind::Whitespace
            }
            '-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                TokenKind::LineComment
            }
            '/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                let mut depth = 1;
                while i < b.len() && depth > 0 {
                    if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                unterminated = depth > 0;
                TokenKind::BlockComment
            }
            '\'' => {
                (i, unterminated) = scan_quoted(s, i, b'\'', false);
                TokenKind::String
            }
            '"' => {
                (i, unterminated) = scan_quoted(s, i, b'"', false);
                TokenKind::QuotedIdent
            }
            '`' if cfg.backtick_quote => {
                (i, unterminated) = scan_quoted(s, i, b'`', false);
                TokenKind::QuotedIdent
            }
            '[' if cfg.bracket_quote && s[i..].contains(']') => {
                // No escapes inside; without a closing `]` this is a plain bracket.
                i += s[i..].find(']').map_or(1, |p| p + 1);
                TokenKind::QuotedIdent
            }
            ';' => {
                i += 1;
                TokenKind::Semicolon
            }
            '$' => match dollar_tag_end(s, i) {
                Some(open_end) => {
                    (i, unterminated) = scan_dollar_body(s, i, open_end);
                    TokenKind::DollarString
                }
                None if b.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    TokenKind::Param
                }
                None if cfg.dollar_brace
                    && b.get(i + 1) == Some(&b'{')
                    && let Some(close) = s[i..].find('}') =>
                {
                    i += close + 1;
                    TokenKind::Param
                }
                None => {
                    i += 1;
                    TokenKind::Punct
                }
            },
            // CockroachDB's type annotation `:::` is one token, or `1:::INT` would end in a stray colon.
            ':' if b[i..].starts_with(b":::") => {
                i += 3;
                TokenKind::Punct
            }
            ':' if matches!(b.get(i + 1), Some(b':' | b'=')) => {
                i += 2;
                TokenKind::Punct
            }
            ':' if cfg.colon_named
                && s[i + 1..]
                    .chars()
                    .next()
                    .is_some_and(|n| is_word_start(n) && n != '$') =>
            {
                i += 1;
                while let Some(n) = s[i..]
                    .chars()
                    .next()
                    .filter(|n| is_word_char(*n) && *n != '$')
                {
                    i += n.len_utf8();
                }
                TokenKind::Param
            }
            '?' if cfg.question => {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
                TokenKind::Param
            }
            '\\' if s[i + 1..]
                .chars()
                .next()
                .is_some_and(|n| n.is_alphabetic() || n == '\\') =>
            {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                TokenKind::MetaCommand
            }
            c if c.is_ascii_digit()
                || (c == '.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) =>
            {
                i += 1;
                while i < b.len() {
                    let d = b[i];
                    if d.is_ascii_alphanumeric()
                        || d == b'_'
                        || (d == b'.' && b.get(i + 1) != Some(&b'.'))
                        || ((d == b'+' || d == b'-')
                            && matches!(b[i - 1], b'e' | b'E')
                            && !is_radix_number(&b[start..i]))
                    {
                        i += 1;
                    } else {
                        break;
                    }
                }
                TokenKind::Number
            }
            c if c.is_ascii() && is_op_char(c as u8) => {
                i = scan_operator(b, i);
                TokenKind::Operator
            }
            c if is_word_start(c) => {
                i += c.len_utf8();
                while let Some(n) = s[i..].chars().next().filter(|n| is_word_char(*n)) {
                    i += n.len_utf8();
                }
                // String prefixes: E'…' (backslash escapes), U&'…', B/X/N'…'.
                let word = &s[start..i];
                if b.get(i) == Some(&b'\'') && matches!(word, "E" | "e") {
                    (i, unterminated) = scan_quoted(s, i, b'\'', true);
                    TokenKind::String
                } else if b.get(i) == Some(&b'\'')
                    && matches!(word, "B" | "b" | "X" | "x" | "N" | "n")
                {
                    (i, unterminated) = scan_quoted(s, i, b'\'', false);
                    TokenKind::String
                } else if matches!(word, "U" | "u")
                    && b.get(i) == Some(&b'&')
                    && matches!(b.get(i + 1), Some(b'\'') | Some(b'"'))
                {
                    let q = b[i + 1];
                    (i, unterminated) = scan_quoted(s, i + 1, q, false);
                    if q == b'\'' {
                        TokenKind::String
                    } else {
                        TokenKind::QuotedIdent
                    }
                } else {
                    TokenKind::Word
                }
            }
            c => {
                i += c.len_utf8();
                TokenKind::Punct
            }
        };
        debug_assert!(i > start && s.is_char_boundary(i));
        out.push(Token {
            kind,
            range: start..i,
            unterminated,
        });
    }
    out
}

/// `0x1F`, `0o7`, `0b1`: a sign after `e` is part of the digits there, not an exponent sign.
fn is_radix_number(so_far: &[u8]) -> bool {
    matches!(so_far, [b'0', b'x' | b'X' | b'o' | b'O' | b'b' | b'B', ..])
}

/// The end of the operator run starting at `start`, by PostgreSQL's rules: a run stops before `--`
/// or `/*`, and a multi-character run ends in `+` or `-` only if it contains one of `~!@#%^&|`?`
/// (so `a=-1` is `=` then `-`, but `@-` stays whole).
fn scan_operator(b: &[u8], start: usize) -> usize {
    let mut j = start;
    while j < b.len() && is_op_char(b[j]) {
        let comment_start = j > start
            && ((b[j] == b'-' && b.get(j + 1) == Some(&b'-'))
                || (b[j] == b'/' && b.get(j + 1) == Some(&b'*')));
        if comment_start {
            break;
        }
        j += 1;
    }
    let special = b[start..j].iter().any(|c| {
        matches!(
            c,
            b'~' | b'!' | b'@' | b'#' | b'%' | b'^' | b'&' | b'|' | b'`' | b'?'
        )
    });
    while !special && j - start > 1 && matches!(b[j - 1], b'+' | b'-') {
        j -= 1;
    }
    j
}

/// Scan a quoted run starting at `start` (on the opening quote). A doubled quote is an escape; with
/// `backslash` a backslash escapes the next byte too. Returns the end and whether the run was
/// unterminated (then it ends at the end of the input).
fn scan_quoted(s: &str, start: usize, quote: u8, backslash: bool) -> (usize, bool) {
    let b = s.as_bytes();
    let mut i = start + 1;
    while i < b.len() {
        if backslash && b[i] == b'\\' {
            // Skip the escaped character as a whole (it may be multi-byte).
            i += 1;
            if i < b.len() {
                i += s[i..].chars().next().map_or(1, char::len_utf8);
            }
        } else if b[i] == quote {
            if b.get(i + 1) == Some(&quote) {
                i += 2;
            } else {
                return (i + 1, false);
            }
        } else {
            i += 1;
        }
    }
    (b.len(), true)
}

/// If `s[i..]` starts a dollar-quote opener (`$$` or `$tag$`), the index just past it.
fn dollar_tag_end(s: &str, i: usize) -> Option<usize> {
    let rest = &s[i + 1..];
    for (n, c) in rest.char_indices() {
        if c == '$' {
            return Some(i + 1 + n + 1);
        }
        let ok = if n == 0 {
            is_word_start(c) && c != '$'
        } else {
            c.is_alphanumeric() || c == '_' || !c.is_ascii()
        };
        if !ok {
            return None;
        }
    }
    None
}

/// Past the closing delimiter of a dollar-quoted body, or the end of input if it never closes.
fn scan_dollar_body(s: &str, start: usize, open_end: usize) -> (usize, bool) {
    let delim = &s[start..open_end];
    match s[open_end..].find(delim) {
        Some(p) => (open_end + p + delim.len(), false),
        None => (s.len(), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &str) -> Vec<(TokenKind, &str)> {
        tokenize(s)
            .into_iter()
            .filter(|t| t.kind != TokenKind::Whitespace)
            .map(|t| (t.kind, &s[t.range]))
            .collect()
    }

    #[test]
    fn basic_tokens() {
        use TokenKind::*;
        assert_eq!(
            kinds("select a::int, 1.5e-3 from t;"),
            [
                (Word, "select"),
                (Word, "a"),
                (Punct, "::"),
                (Word, "int"),
                (Punct, ","),
                (Number, "1.5e-3"),
                (Word, "from"),
                (Word, "t"),
                (Semicolon, ";")
            ]
        );
    }

    #[test]
    fn comments() {
        use TokenKind::*;
        assert_eq!(
            kinds("a -- x;y\nb"),
            [(Word, "a"), (LineComment, "-- x;y"), (Word, "b")]
        );
        assert_eq!(
            kinds("/* a /* nested ; */ still */ x"),
            [(BlockComment, "/* a /* nested ; */ still */"), (Word, "x")]
        );
        assert_eq!(
            kinds("/* open ; forever"),
            [(BlockComment, "/* open ; forever")]
        );
    }

    #[test]
    fn strings_and_escapes() {
        use TokenKind::*;
        assert_eq!(kinds("'it''s ; ok'"), [(String, "'it''s ; ok'")]);
        assert_eq!(kinds(r"E'a\'b;c'"), [(String, r"E'a\'b;c'")]);
        assert_eq!(
            kinds(r"'a\' ; q'").len(),
            4,
            "standard strings have no backslash escapes"
        );
        assert_eq!(
            kinds(r"U&'d\0061t\+000061;'"),
            [(String, r"U&'d\0061t\+000061;'")]
        );
        assert_eq!(kinds("\"we\"\"ird;\""), [(QuotedIdent, "\"we\"\"ird;\"")]);
        assert_eq!(kinds("x'1F;'"), [(String, "x'1F;'")]);
        assert_eq!(kinds("'unterminated ; x"), [(String, "'unterminated ; x")]);
    }

    #[test]
    fn dollar_quoting() {
        use TokenKind::*;
        assert_eq!(
            kinds("$$a;b$$;"),
            [(DollarString, "$$a;b$$"), (Semicolon, ";")]
        );
        assert_eq!(
            kinds("$fn$ x $$ ; $$ y $fn$"),
            [(DollarString, "$fn$ x $$ ; $$ y $fn$")]
        );
        assert_eq!(
            kinds("$1 + $2"),
            [(Param, "$1"), (Operator, "+"), (Param, "$2")]
        );
        assert_eq!(kinds("$a1$ ; $a1$ ; z")[1].0, TokenKind::Semicolon);
        // `$` followed by a digit is a parameter, not a tag.
        assert_eq!(kinds("$1$")[0].0, Param);
    }

    #[test]
    fn unicode_and_multibyte_never_split_a_char() {
        for s in ["select 'é表😀'; -- ü", "\"名前\" é", "é$$😀$$", "E'\\é'"] {
            let t = tokenize(s);
            assert_eq!(t.first().map(|t| t.range.start), Some(0));
            for w in t.windows(2) {
                assert_eq!(w[0].range.end, w[1].range.start);
            }
            assert_eq!(t.last().unwrap().range.end, s.len());
            assert!(
                t.iter()
                    .all(|t| s.is_char_boundary(t.range.start) && s.is_char_boundary(t.range.end))
            );
        }
    }

    fn plain(s: &str) -> Vec<(TokenKind, &str)> {
        kinds(s)
    }

    #[test]
    fn numeric_forms() {
        use TokenKind::*;
        for n in [
            "1_000", "0x1F", "0X1f", "0o17", "0b101", "1.5", ".5", "1e10", "1.5E+3", "2e-4",
        ] {
            assert_eq!(plain(n), [(Number, n)], "{n}");
        }
        // After a radix prefix `e` is a digit, so `+` ends the number.
        assert_eq!(
            plain("0xe+1"),
            [(Number, "0xe"), (Operator, "+"), (Number, "1")]
        );
        // A range-like `1..2` does not swallow the dots into the number.
        assert_eq!(plain("1..2")[0], (Number, "1"));
    }

    #[test]
    fn bit_and_unicode_strings() {
        use TokenKind::*;
        assert_eq!(plain("B'1010'"), [(String, "B'1010'")]);
        assert_eq!(plain("U&'d\\0061t'"), [(String, "U&'d\\0061t'")]);
        assert_eq!(plain("U&\"d\\0061t\""), [(QuotedIdent, "U&\"d\\0061t\"")]);
        assert_eq!(
            plain("U&'x!0041' UESCAPE '!'"),
            [(String, "U&'x!0041'"), (Word, "UESCAPE"), (String, "'!'")]
        );
    }

    #[test]
    fn operators_follow_the_postgres_rules() {
        use TokenKind::*;
        assert_eq!(plain("a<=b"), [(Word, "a"), (Operator, "<="), (Word, "b")]);
        assert_eq!(plain("x->>'k'")[1], (Operator, "->>"));
        assert_eq!(plain("a @> b")[1], (Operator, "@>"));
        assert_eq!(
            plain("a=-1"),
            [(Word, "a"), (Operator, "="), (Operator, "-"), (Number, "1")]
        );
        assert_eq!(
            plain("a @- b")[1],
            (Operator, "@-"),
            "a special character keeps the sign"
        );
        assert_eq!(plain("a|| -- c\nb")[1], (Operator, "||"));
        assert_eq!(
            plain("a+/* c */b")[1],
            (Operator, "+"),
            "a comment ends the run"
        );
        assert_eq!(plain("select *")[1], (Operator, "*"));
        assert_eq!(plain("a::b := c")[1].0, Punct);
        assert_eq!(
            plain("a?b")[1],
            (Operator, "?"),
            "`?` is an operator unless parameters are on"
        );
    }

    #[test]
    fn parameter_patterns_are_off_by_default_and_configurable() {
        use TokenKind::*;
        let cfg = LexConfig {
            colon_named: true,
            question: true,
            dollar_brace: true,
            ..LexConfig::default()
        };
        fn toks(s: &str, cfg: LexConfig) -> Vec<(TokenKind, &str)> {
            tokenize_with(s, cfg)
                .into_iter()
                .filter(|t| t.kind != Whitespace)
                .map(|t| (t.kind, &s[t.range]))
                .collect()
        }
        assert_eq!(
            toks("id = :id and x = ? and y = ?2 and z = ${var}", cfg),
            [
                (Word, "id"),
                (Operator, "="),
                (Param, ":id"),
                (Word, "and"),
                (Word, "x"),
                (Operator, "="),
                (Param, "?"),
                (Word, "and"),
                (Word, "y"),
                (Operator, "="),
                (Param, "?2"),
                (Word, "and"),
                (Word, "z"),
                (Operator, "="),
                (Param, "${var}")
            ]
        );
        assert_eq!(
            toks("a::int", cfg)[1],
            (Punct, "::"),
            "casts are never parameters"
        );
        assert_eq!(
            toks("${open", cfg)[0],
            (Punct, "$"),
            "an unclosed ${{ is not a parameter"
        );
        assert_eq!(plain(":id"), [(Punct, ":"), (Word, "id")]);
        assert_eq!(
            plain("1:::INT"),
            [(Number, "1"), (Punct, ":::"), (Word, "INT")],
            "CockroachDB's type annotation is one token"
        );
    }

    #[test]
    fn meta_commands_run_to_the_end_of_the_line() {
        use TokenKind::*;
        assert_eq!(
            plain("\\set x 1\nselect 1 \\gexec"),
            [
                (MetaCommand, "\\set x 1"),
                (Word, "select"),
                (Number, "1"),
                (MetaCommand, "\\gexec")
            ]
        );
        assert_eq!(plain("\\\\"), [(MetaCommand, "\\\\")]);
        assert_eq!(plain("\\1")[0].0, Punct);
        assert_eq!(
            plain("'a\\b'"),
            [(String, "'a\\b'")],
            "no meta-command inside a string"
        );
    }

    #[test]
    fn unterminated_constructs_are_flagged() {
        for s in [
            "'abc",
            "\"abc",
            "/* abc",
            "$$ abc",
            "$t$ abc $$",
            "E'a\\'",
            "U&'x",
        ] {
            let t = tokenize(s);
            assert_eq!(t.len(), 1, "{s}");
            assert!(t[0].unterminated, "{s}");
        }
        for s in ["'abc'", "\"a\"", "/* a */", "$$ a $$", "-- a"] {
            assert!(tokenize(s).iter().all(|t| !t.unterminated), "{s}");
        }
    }
}
