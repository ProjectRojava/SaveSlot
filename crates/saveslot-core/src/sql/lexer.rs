//! A small PostgreSQL / CockroachDB lexer. It only has to be exact about the things that decide
//! where a statement ends: comments, strings (standard, `E''`, `U&''`), quoted identifiers and
//! dollar-quoted bodies. It never fails and never panics: unterminated constructs run to the end
//! of the input, and every byte belongs to exactly one token.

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
    /// `"…"`.
    QuotedIdent,
    /// `$tag$ … $tag$` (including `$$`).
    DollarString,
    /// `$1` style parameter.
    Param,
    Number,
    /// Keyword or unquoted identifier.
    Word,
    Semicolon,
    /// Any other single character or `::`.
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
}

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || !c.is_ascii()
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$' || !c.is_ascii()
}

/// Tokenize `s`. The returned ranges are contiguous and cover the whole input.
pub fn tokenize(s: &str) -> Vec<Token> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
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
                TokenKind::BlockComment
            }
            '\'' => {
                i = scan_quoted(s, i, b'\'', false);
                TokenKind::String
            }
            '"' => {
                i = scan_quoted(s, i, b'"', false);
                TokenKind::QuotedIdent
            }
            ';' => {
                i += 1;
                TokenKind::Semicolon
            }
            '$' => match dollar_tag_end(s, i) {
                Some(open_end) => {
                    i = scan_dollar_body(s, i, open_end);
                    TokenKind::DollarString
                }
                None if b.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    TokenKind::Param
                }
                None => {
                    i += 1;
                    TokenKind::Punct
                }
            },
            ':' if b.get(i + 1) == Some(&b':') => {
                i += 2;
                TokenKind::Punct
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
                        || ((d == b'+' || d == b'-') && matches!(b[i - 1], b'e' | b'E'))
                    {
                        i += 1;
                    } else {
                        break;
                    }
                }
                TokenKind::Number
            }
            c if is_word_start(c) => {
                i += c.len_utf8();
                while let Some(n) = s[i..].chars().next().filter(|n| is_word_char(*n)) {
                    i += n.len_utf8();
                }
                // String prefixes: E'…' (backslash escapes), U&'…', B/X/N'…'.
                let word = &s[start..i];
                if b.get(i) == Some(&b'\'') && matches!(word, "E" | "e") {
                    i = scan_quoted(s, i, b'\'', true);
                    TokenKind::String
                } else if b.get(i) == Some(&b'\'')
                    && matches!(word, "B" | "b" | "X" | "x" | "N" | "n")
                {
                    i = scan_quoted(s, i, b'\'', false);
                    TokenKind::String
                } else if matches!(word, "U" | "u")
                    && b.get(i) == Some(&b'&')
                    && matches!(b.get(i + 1), Some(b'\'') | Some(b'"'))
                {
                    let q = b[i + 1];
                    i = scan_quoted(s, i + 1, q, false);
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
        });
    }
    out
}

/// Scan a quoted run starting at `start` (on the opening quote). A doubled quote is an escape; with
/// `backslash` a backslash escapes the next byte too. Unterminated: runs to the end.
fn scan_quoted(s: &str, start: usize, quote: u8, backslash: bool) -> usize {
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
                return i + 1;
            }
        } else {
            i += 1;
        }
    }
    b.len()
}

/// If `s[i..]` starts a dollar-quote opener (`$$` or `$tag$`), the index just past it.
fn dollar_tag_end(s: &str, i: usize) -> Option<usize> {
    let rest = &s[i + 1..];
    let mut end = 0;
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
        end = n + c.len_utf8();
    }
    let _ = end;
    None
}

/// Past the closing delimiter of a dollar-quoted body (or the end of input).
fn scan_dollar_body(s: &str, start: usize, open_end: usize) -> usize {
    let delim = &s[start..open_end];
    match s[open_end..].find(delim) {
        Some(p) => open_end + p + delim.len(),
        None => s.len(),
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
            [(Param, "$1"), (Punct, "+"), (Param, "$2")]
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
}
