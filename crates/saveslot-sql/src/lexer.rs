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
    /// MySQL `@x`, `@'x y'`, `@@sql_mode`, `@@global.x`: one token, quoting included.
    UserVariable,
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

/// A `/*!NNNNN … */` (or MariaDB's `/*M!NNNNN … */`) comment: code to the server whose version is
/// at least `NNNNN`, a comment to every other. Its inside is lexed as code when it applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VersionedComments {
    /// MariaDB: `/*M!…*/` applies too (it is a comment to MySQL).
    pub mariadb: bool,
    /// The server's version, `major * 10000 + minor * 100 + patch`; 0 means unknown, taken as the
    /// newest so that everything applies.
    pub version: u32,
}

/// A MySQL client delimiter (`$$`, `//`, `;;`): short, so a [`LexConfig`] stays `Copy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Delimiter {
    len: u8,
    bytes: [u8; Delimiter::MAX],
}

impl Delimiter {
    const MAX: usize = 16;

    /// `text` as a delimiter. `None` for `;` (the default), an empty or overlong text, or one the
    /// client refuses: whitespace, a backslash or a quote inside.
    pub fn new(text: &str) -> Option<Delimiter> {
        let b = text.as_bytes();
        let bad = |c: u8| {
            c.is_ascii_whitespace()
                || c.is_ascii_control()
                || matches!(c, b'\\' | b'\'' | b'"' | b'`')
        };
        if text == ";" || b.is_empty() || b.len() > Self::MAX || b.iter().any(|c| bad(*c)) {
            return None;
        }
        let mut bytes = [0; Self::MAX];
        bytes[..b.len()].copy_from_slice(b);
        Some(Delimiter {
            len: b.len() as u8,
            bytes,
        })
    }

    pub fn as_str(&self) -> &str {
        // Built from a `&str` and never sliced, so it is whole characters.
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or(";")
    }

    fn at(self, s: &str, i: usize) -> bool {
        s[i..].starts_with(self.as_str())
    }
}

/// Lexing options beyond the PostgreSQL default. Parameter patterns are off by default because
/// `:`, `?` and `${` mean other things in PostgreSQL; the editor turns them on per file (ED-7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// `# …` is a line comment (MySQL).
    pub hash_comment: bool,
    /// `--` starts a comment only before a space, a control character or the end of the input
    /// (MySQL): `1--1` is `1 - -1`.
    pub dash_dash_needs_space: bool,
    /// `"…"` is a quoted identifier (the default, and MySQL with `ANSI_QUOTES`); otherwise it is a
    /// string.
    pub ansi_quotes: bool,
    /// A backslash escapes the next character in `'…'` and `"…"` strings (MySQL, unless
    /// `NO_BACKSLASH_ESCAPES`). `E'…'` always has them.
    pub backslash_escapes: bool,
    /// `@x`, `@'x'`, `@@a.b` are one [`TokenKind::UserVariable`] (MySQL).
    pub user_variables: bool,
    /// `_utf8mb4'…'` is one string (MySQL).
    pub charset_introducer: bool,
    /// `/*!NNNNN … */` is code where the version applies (MySQL).
    pub versioned_comments: Option<VersionedComments>,
    /// `/* … */` nest (PostgreSQL, SQLite); MySQL's end at the first `*/`.
    pub nested_comments: bool,
    /// `$$ … $$` and `$tag$ … $tag$` are strings (PostgreSQL). Off, `$` is an identifier character
    /// and only `$n` stays a parameter.
    pub dollar_quotes: bool,
    /// `E'…'` and `U&'…'` are strings with their own rules (PostgreSQL).
    pub pg_string_prefixes: bool,
    /// Operators are a fixed list (`<=>`, `->>`, `<<`, …), not PostgreSQL's runs of operator
    /// characters (MySQL).
    pub fixed_operators: bool,
    /// `DELIMITER x` on a line of its own, between statements, is a client command that changes
    /// the statement terminator (MySQL); the command is one [`TokenKind::MetaCommand`].
    pub delimiter_command: bool,
    /// `\set x 1` is a psql meta-command to the end of the line (PostgreSQL, CockroachDB, SQLite).
    pub meta_commands: bool,
    /// The statement terminator in force: this text is the [`TokenKind::Semicolon`] and `;` is
    /// ordinary punctuation. `None` is `;`.
    pub delimiter: Option<Delimiter>,
}

impl Default for LexConfig {
    /// PostgreSQL's lexing, with no extra parameter patterns.
    fn default() -> Self {
        LexConfig {
            colon_named: false,
            question: false,
            dollar_brace: false,
            backtick_quote: false,
            bracket_quote: false,
            hash_comment: false,
            dash_dash_needs_space: false,
            ansi_quotes: true,
            backslash_escapes: false,
            user_variables: false,
            charset_introducer: false,
            versioned_comments: None,
            nested_comments: true,
            dollar_quotes: true,
            pg_string_prefixes: true,
            fixed_operators: false,
            delimiter_command: false,
            meta_commands: true,
            delimiter: None,
        }
    }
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
    let mut out = Vec::new();
    let (mut from, mut cfg) = (0, cfg);
    // A `DELIMITER x` command ends one run; the rest is read with the new terminator.
    while let Some(change) = lex(s, from, cfg, &mut out) {
        from = change.resume;
        cfg.delimiter = change.delimiter;
    }
    out
}

/// Tokenize `s` as `dialect` reads it, starting inside a `DELIMITER` (`delimiter`) of an earlier
/// chunk when it is given. Only MySQL has client delimiters.
pub fn tokenize_dialect(s: &str, dialect: crate::Dialect, delimiter: Option<&str>) -> Vec<Token> {
    let mut cfg = dialect.lex_config();
    cfg.delimiter = delimiter
        .and_then(Delimiter::new)
        .filter(|_| cfg.delimiter_command);
    tokenize_with(s, cfg)
}

/// A `DELIMITER` command seen: lexing resumes at `resume` with `delimiter` in force.
struct DelimiterChange {
    resume: usize,
    delimiter: Option<Delimiter>,
}

/// Lex `s[from..]` into `out`, up to the end or a `DELIMITER` command.
fn lex(s: &str, from: usize, cfg: LexConfig, out: &mut Vec<Token>) -> Option<DelimiterChange> {
    let b = s.as_bytes();
    let mut i = from;
    // Inside a `/*!NNNNN` that applies: the index of its opener in `out`, until its `*/`.
    let mut in_version: Option<usize> = None;
    // No statement text since the last terminator (or the start): a `DELIMITER` line may come.
    let mut fresh = true;
    let mut change = None;
    while i < b.len() {
        let start = i;
        let mut unterminated = false;
        let c = s[i..].chars().next().expect("i is on a char boundary");
        let kind = match c {
            _ if cfg.delimiter.is_some_and(|d| d.at(s, i)) => {
                i += cfg.delimiter.map_or(1, |d| d.as_str().len());
                TokenKind::Semicolon
            }
            ';' if cfg.delimiter.is_some() => {
                i += 1;
                TokenKind::Punct
            }
            c if c.is_whitespace() => {
                i += c.len_utf8();
                while let Some(n) = s[i..].chars().next().filter(|n| n.is_whitespace()) {
                    i += n.len_utf8();
                }
                TokenKind::Whitespace
            }
            '#' if cfg.hash_comment => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                TokenKind::LineComment
            }
            '-' if b.get(i + 1) == Some(&b'-')
                && (!cfg.dash_dash_needs_space
                    || b.get(i + 2)
                        .is_none_or(|n| n.is_ascii_whitespace() || n.is_ascii_control())) =>
            {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                TokenKind::LineComment
            }
            // The close of a version comment whose inside is code.
            '*' if in_version.is_some() && b.get(i + 1) == Some(&b'/') => {
                i += 2;
                in_version = None;
                TokenKind::BlockComment
            }
            '/' if b.get(i + 1) == Some(&b'*') => {
                let opener = cfg
                    .versioned_comments
                    .filter(|_| in_version.is_none())
                    .and_then(|v| version_opener(s, i, v));
                if let Some((end, true)) = opener {
                    i = end;
                    in_version = Some(out.len());
                    TokenKind::BlockComment
                } else {
                    i += 2;
                    let mut depth = 1;
                    while i < b.len() && depth > 0 {
                        if cfg.nested_comments && b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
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
            }
            '\'' => {
                (i, unterminated) = scan_quoted(s, i, b'\'', cfg.backslash_escapes);
                TokenKind::String
            }
            '"' if cfg.ansi_quotes => {
                (i, unterminated) = scan_quoted(s, i, b'"', false);
                TokenKind::QuotedIdent
            }
            '"' => {
                (i, unterminated) = scan_quoted(s, i, b'"', cfg.backslash_escapes);
                TokenKind::String
            }
            '@' if cfg.user_variables => match scan_user_variable(s, i, cfg.backslash_escapes) {
                Some((end, open)) => {
                    i = end;
                    unterminated = open;
                    TokenKind::UserVariable
                }
                None => {
                    i += 1;
                    TokenKind::Punct
                }
            },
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
            '$' => match dollar_tag_end(s, i).filter(|_| cfg.dollar_quotes) {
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
                // MySQL: `$` is an identifier character (`$x`, `a$b`).
                None if !cfg.dollar_quotes => {
                    i = scan_word(s, i, cfg.delimiter);
                    TokenKind::Word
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
            '\\' if cfg.meta_commands
                && s[i + 1..]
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
            c if c.is_ascii() && is_op_char(c as u8) && cfg.fixed_operators => {
                i = scan_fixed_operator(b, i);
                TokenKind::Operator
            }
            c if c.is_ascii() && is_op_char(c as u8) => {
                i = scan_operator(b, i, cfg.backtick_quote);
                TokenKind::Operator
            }
            c if is_word_start(c) => {
                i = scan_word(s, i, cfg.delimiter);
                // String prefixes: E'…' (backslash escapes), U&'…', B/X/N'…'.
                let word = &s[start..i];
                let string_quote = match b.get(i) {
                    Some(b'\'') => Some(b'\''),
                    Some(b'"') if !cfg.ansi_quotes => Some(b'"'),
                    _ => None,
                };
                if cfg.delimiter_command
                    && fresh
                    && in_version.is_none()
                    && word.eq_ignore_ascii_case("delimiter")
                    && s[..start]
                        .rsplit('\n')
                        .next()
                        .is_some_and(|before| before.chars().all(char::is_whitespace))
                    && let Some((end, delimiter)) = delimiter_command(s, i)
                {
                    i = end;
                    change = Some(DelimiterChange {
                        resume: end,
                        delimiter,
                    });
                    TokenKind::MetaCommand
                } else if let Some(q) = string_quote
                    && cfg.charset_introducer
                    && word.len() > 1
                    && word.starts_with('_')
                {
                    (i, unterminated) = scan_quoted(s, i, q, cfg.backslash_escapes);
                    TokenKind::String
                } else if b.get(i) == Some(&b'\'')
                    && cfg.pg_string_prefixes
                    && matches!(word, "E" | "e")
                {
                    (i, unterminated) = scan_quoted(s, i, b'\'', true);
                    TokenKind::String
                } else if b.get(i) == Some(&b'\'')
                    && matches!(word, "B" | "b" | "X" | "x" | "N" | "n")
                {
                    (i, unterminated) = scan_quoted(s, i, b'\'', false);
                    TokenKind::String
                } else if cfg.pg_string_prefixes
                    && matches!(word, "U" | "u")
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
        if !kind.is_trivia() {
            fresh = kind == TokenKind::Semicolon;
        }
        if change.is_some() {
            break;
        }
    }
    // A version comment that never closes is one unterminated comment to the end, as the server
    // reads it: the code after its opener is not a statement of its own.
    if let Some(open) = in_version {
        let from = out[open].range.start;
        out.truncate(open);
        out.push(Token {
            kind: TokenKind::BlockComment,
            range: from..s.len(),
            unterminated: true,
        });
    }
    change
}

/// The `DELIMITER x` command whose keyword ends at `after`: where the line ends and the new
/// delimiter (`None` for `;`). `None` when no usable delimiter follows, so it is a word then.
fn delimiter_command(s: &str, after: usize) -> Option<(usize, Option<Delimiter>)> {
    let line_end = s[after..].find('\n').map_or(s.len(), |p| after + p);
    let rest = &s[after..line_end];
    if !rest.starts_with([' ', '\t']) {
        return None;
    }
    let arg = rest.split_whitespace().next()?;
    let delimiter = if arg == ";" {
        None
    } else {
        Some(Delimiter::new(arg)?)
    };
    Some((after + rest.trim_end().len(), delimiter))
}

/// The end of the word starting at `start` (letters, digits, `_`, `$` and non-ASCII).
fn scan_word(s: &str, start: usize, delimiter: Option<Delimiter>) -> usize {
    let mut i = start;
    if let Some(c) = s[i..].chars().next() {
        i += c.len_utf8();
    }
    // The client ends a word at the delimiter wherever it is: `END$$`.
    while let Some(n) = s[i..]
        .chars()
        .next()
        .filter(|n| is_word_char(*n) && !delimiter.is_some_and(|d| d.at(s, i)))
    {
        i += n.len_utf8();
    }
    i
}

/// `/*!NNNNN`, `/*!` or `/*M!NNNNN` at `at`: where the opener ends and whether the server runs the
/// comment's inside. `None` for a comment that is not a version comment for this server (`/*M!`
/// on MySQL, or no `!`). Five or six digits are a version; fewer are part of the code.
fn version_opener(s: &str, at: usize, v: VersionedComments) -> Option<(usize, bool)> {
    let b = s.as_bytes();
    let mut j = at + 2;
    if b.get(j) == Some(&b'M') {
        if !v.mariadb {
            return None;
        }
        j += 1;
    }
    if b.get(j) != Some(&b'!') {
        return None;
    }
    j += 1;
    let digits = b[j..].iter().take_while(|d| d.is_ascii_digit()).count();
    let used = match digits {
        0..=4 => 0,
        5 => 5,
        _ => 6,
    };
    let needs = s[j..j + used].parse::<u32>().unwrap_or(0);
    Some((j + used, used == 0 || v.version == 0 || needs <= v.version))
}

/// `@name`, `@@a.b`, `@'quoted'`, `` @`quoted` ``: the end, and whether a quote was left open.
/// `None` for an `@` with nothing after it.
fn scan_user_variable(s: &str, at: usize, backslash: bool) -> Option<(usize, bool)> {
    let b = s.as_bytes();
    let mut j = at + 1;
    let system = b.get(j) == Some(&b'@');
    if system {
        j += 1;
    }
    match b.get(j) {
        Some(&q @ (b'\'' | b'"' | b'`')) if !system => {
            Some(scan_quoted(s, j, q, backslash && q != b'`'))
        }
        _ => {
            let from = j;
            while let Some(n) = s[j..]
                .chars()
                .next()
                .filter(|n| is_word_char(*n) || *n == '.')
            {
                j += n.len_utf8();
            }
            (j > from).then_some((j, false))
        }
    }
}

/// MySQL's operators: the longest of a fixed list, else one character (so `a=-1` is `=`, `-`).
fn scan_fixed_operator(b: &[u8], start: usize) -> usize {
    const LONG: [&[u8]; 11] = [
        b"<=>", b"->>", b"<<", b">>", b"<=", b">=", b"<>", b"!=", b"||", b"&&", b"->",
    ];
    LONG.iter()
        .find(|op| b[start..].starts_with(op))
        .map_or(start + 1, |op| start + op.len())
}

/// `0x1F`, `0o7`, `0b1`: a sign after `e` is part of the digits there, not an exponent sign.
fn is_radix_number(so_far: &[u8]) -> bool {
    matches!(so_far, [b'0', b'x' | b'X' | b'o' | b'O' | b'b' | b'B', ..])
}

/// The end of the operator run starting at `start`, by PostgreSQL's rules: a run stops before `--`
/// or `/*`, and a multi-character run ends in `+` or `-` only if it contains one of `~!@#%^&|`?`
/// (so `a=-1` is `=` then `-`, but `@-` stays whole). Where a backtick quotes a name
/// (`backtick_quote`), the run stops before one: ``a=`b` `` is `=` and a name.
fn scan_operator(b: &[u8], start: usize, backtick_quote: bool) -> usize {
    let mut j = start;
    while j < b.len() && is_op_char(b[j]) && !(backtick_quote && b[j] == b'`') {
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

    #[test]
    fn an_operator_ends_at_a_backtick_only_where_backticks_quote() {
        let tokens = |dialect: crate::Dialect| -> Vec<&str> {
            tokenize_dialect("a=`b`", dialect, None)
                .into_iter()
                .map(|t| &"a=`b`"[t.range])
                .collect()
        };
        assert_eq!(tokens(crate::Dialect::Sqlite), ["a", "=", "`b`"]);
        assert_eq!(tokens(crate::Dialect::Postgres), ["a", "=`", "b", "`"]);
    }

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

    fn my(s: &str, syntax: crate::MySqlSyntax) -> Vec<(TokenKind, &str)> {
        tokenize_with(s, crate::Dialect::MySql(syntax).lex_config())
            .into_iter()
            .filter(|t| t.kind != TokenKind::Whitespace)
            .map(|t| (t.kind, &s[t.range]))
            .collect()
    }

    fn mysql(s: &str) -> Vec<(TokenKind, &str)> {
        my(s, crate::MySqlSyntax::default())
    }

    fn at_version(s: &str, mariadb: bool, version: u32) -> Vec<(TokenKind, &str)> {
        my(
            s,
            crate::MySqlSyntax {
                mariadb,
                version,
                ..Default::default()
            },
        )
    }

    #[test]
    fn hash_starts_a_line_comment_in_mysql_and_not_in_postgres() {
        use TokenKind::*;
        assert_eq!(
            mysql("a # x;y\nb"),
            [(Word, "a"), (LineComment, "# x;y"), (Word, "b")]
        );
        assert_eq!(plain("a # b"), [(Word, "a"), (Operator, "#"), (Word, "b")]);
        assert_eq!(
            plain("a #> b")[1],
            (Operator, "#>"),
            "PostgreSQL's JSON operator"
        );
    }

    #[test]
    fn double_dash_needs_a_space_in_mysql() {
        use TokenKind::*;
        assert_eq!(mysql("1 -- x\n2")[1], (LineComment, "-- x"));
        assert_eq!(mysql("1 --\n2")[1], (LineComment, "--"));
        assert_eq!(mysql("1 --")[1], (LineComment, "--"), "at the end");
        assert_eq!(
            mysql("1--1"),
            [
                (Number, "1"),
                (Operator, "-"),
                (Operator, "-"),
                (Number, "1")
            ]
        );
        assert_eq!(
            mysql("a --b;c"),
            [
                (Word, "a"),
                (Operator, "-"),
                (Operator, "-"),
                (Word, "b"),
                (Semicolon, ";"),
                (Word, "c")
            ],
            "no space: not a comment, so the `;` still ends the statement"
        );
        assert_eq!(
            plain("1--1")[1].0,
            LineComment,
            "PostgreSQL: always a comment"
        );
    }

    #[test]
    fn without_ansi_quotes_double_quotes_are_a_string() {
        use TokenKind::*;
        assert_eq!(mysql(r#""a;b""#), [(String, r#""a;b""#)]);
        assert_eq!(mysql(r#""it""s""#), [(String, r#""it""s""#)]);
        assert_eq!(
            mysql(r#""a\"b;c""#),
            [(String, r#""a\"b;c""#)],
            "a backslash escapes in a double-quoted string"
        );
        assert_eq!(plain(r#""a""#), [(QuotedIdent, r#""a""#)]);
    }

    #[test]
    fn ansi_quotes_make_double_quotes_an_identifier() {
        use TokenKind::*;
        let ansi = crate::MySqlSyntax {
            ansi_quotes: true,
            ..Default::default()
        };
        assert_eq!(my(r#""a;b""#, ansi), [(QuotedIdent, r#""a;b""#)]);
        assert_eq!(
            my(r#""a\" ; b"#, ansi),
            [(QuotedIdent, r#""a\""#), (Semicolon, ";"), (Word, "b")],
            "no backslash escape in an identifier"
        );
        assert_eq!(my("`a``b`", ansi), [(QuotedIdent, "`a``b`")]);
    }

    #[test]
    fn a_backslash_escapes_the_quote_unless_no_backslash_escapes() {
        use TokenKind::*;
        assert_eq!(
            mysql(r"'a\'b;c' ; d"),
            [(String, r"'a\'b;c'"), (Semicolon, ";"), (Word, "d")]
        );
        let nbe = crate::MySqlSyntax {
            no_backslash_escapes: true,
            ..Default::default()
        };
        assert_eq!(
            my(r"'a\' ; d", nbe),
            [(String, r"'a\'"), (Semicolon, ";"), (Word, "d")]
        );
        assert_eq!(mysql("'it''s'"), [(String, "'it''s'")]);
        assert_eq!(mysql(r"'\\' ; x").len(), 3);
        assert_eq!(mysql("'é\\é' x")[0], (String, "'é\\é'"));
    }

    #[test]
    fn a_version_comment_is_code_when_the_version_applies_and_a_comment_otherwise() {
        use TokenKind::*;
        // MySQL 8.0.40: `/*!50000` and `/*!80100` apply (80040 < 80100 does not).
        assert_eq!(
            at_version("/*!50000 select 1 */;", false, 80040),
            [
                (BlockComment, "/*!50000"),
                (Word, "select"),
                (Number, "1"),
                (BlockComment, "*/"),
                (Semicolon, ";")
            ]
        );
        assert_eq!(
            at_version("/*!80100 select 1; */ x", false, 80040),
            [(BlockComment, "/*!80100 select 1; */"), (Word, "x")],
            "a newer version's code is a comment, `;` included"
        );
        assert_eq!(
            at_version("/*!80100 a */", false, 80100)[0],
            (BlockComment, "/*!80100"),
            "applies from exactly that version"
        );
        // A six-digit MariaDB version, and `/*M!` for MariaDB only.
        assert_eq!(
            at_version("/*M!100100 a */", true, 110802)[0],
            (BlockComment, "/*M!100100")
        );
        assert_eq!(
            at_version("/*M!100100 a */", false, 80040),
            [(BlockComment, "/*M!100100 a */")]
        );
        assert_eq!(
            at_version("/*M!100100 a;b */", true, 100000),
            [(BlockComment, "/*M!100100 a;b */")],
            "MariaDB older than the comment"
        );
        assert_eq!(
            at_version("/*!100100 a */", false, 80040),
            [(BlockComment, "/*!100100 a */")]
        );
        // No digits: always code. Unknown version (0): newest, so everything applies.
        assert_eq!(
            at_version("/*! a */", false, 80040),
            [(BlockComment, "/*!"), (Word, "a"), (BlockComment, "*/")]
        );
        assert_eq!(
            at_version("/*!990000 a */", false, 0)[0],
            (BlockComment, "/*!990000")
        );
        // A plain comment stops at the first `*/`: MySQL's do not nest.
        assert_eq!(
            mysql("/* a /* b */ c */"),
            [
                (BlockComment, "/* a /* b */"),
                (Word, "c"),
                (Operator, "*"),
                (Operator, "/")
            ]
        );
        // A string inside a version comment hides its `*/`.
        assert_eq!(
            at_version("/*!50000 select '*/' */ x", false, 80040).len(),
            5
        );
    }

    #[test]
    fn an_unterminated_version_comment_runs_to_the_end_and_is_flagged() {
        let src = "select 1; /*!50000 select 2; select 3";
        let t = tokenize_with(src, crate::Dialect::MySql(Default::default()).lex_config());
        let last = t.last().expect("tokens");
        assert_eq!(last.kind, TokenKind::BlockComment);
        assert!(last.unterminated);
        assert_eq!(&src[last.range.clone()], "/*!50000 select 2; select 3");
        let joined: std::string::String = t.iter().map(|t| &src[t.range.clone()]).collect();
        assert_eq!(joined, src);
        // A plain unterminated comment is flagged the same way.
        let t = tokenize_with(
            "/* x",
            crate::Dialect::MySql(Default::default()).lex_config(),
        );
        assert!(t[0].unterminated);
    }

    #[test]
    fn user_and_system_variables_are_single_tokens() {
        use TokenKind::*;
        assert_eq!(
            mysql("select @a, @@sql_mode, @@global.x_y, @`odd name`, @'q;r', @\"s\""),
            [
                (Word, "select"),
                (UserVariable, "@a"),
                (Punct, ","),
                (UserVariable, "@@sql_mode"),
                (Punct, ","),
                (UserVariable, "@@global.x_y"),
                (Punct, ","),
                (UserVariable, "@`odd name`"),
                (Punct, ","),
                (UserVariable, "@'q;r'"),
                (Punct, ","),
                (UserVariable, "@\"s\"")
            ]
        );
        assert_eq!(
            mysql("set @a := 1"),
            [
                (Word, "set"),
                (UserVariable, "@a"),
                (Punct, ":="),
                (Number, "1")
            ]
        );
        assert_eq!(mysql("@")[0], (Punct, "@"), "a lone @ is not a variable");
        assert_eq!(plain("@a"), [(Operator, "@"), (Word, "a")]);
    }

    #[test]
    fn charset_introducers_and_hex_and_bit_literals() {
        use TokenKind::*;
        assert_eq!(
            mysql("_utf8mb4'a;b' _binary'x'"),
            [(String, "_utf8mb4'a;b'"), (String, "_binary'x'")]
        );
        assert_eq!(
            mysql("select _utf8mb4 'a'"),
            [(Word, "select"), (Word, "_utf8mb4"), (String, "'a'")],
            "with a space the introducer is its own word"
        );
        assert_eq!(
            mysql("X'1F' x'1f' B'101' 0x1F 0b101 N'é'"),
            [
                (String, "X'1F'"),
                (String, "x'1f'"),
                (String, "B'101'"),
                (Number, "0x1F"),
                (Number, "0b101"),
                (String, "N'é'")
            ]
        );
        assert_eq!(
            mysql("a$b $1 $x"),
            [(Word, "a$b"), (Param, "$1"), (Word, "$x")],
            "no dollar quoting; `$n` stays the planners' marker"
        );
        assert_eq!(mysql("a ? b")[1], (Param, "?"));
        assert_eq!(
            mysql("a<=>b->>c<<d!=e||f&&g"),
            [
                (Word, "a"),
                (Operator, "<=>"),
                (Word, "b"),
                (Operator, "->>"),
                (Word, "c"),
                (Operator, "<<"),
                (Word, "d"),
                (Operator, "!="),
                (Word, "e"),
                (Operator, "||"),
                (Word, "f"),
                (Operator, "&&"),
                (Word, "g")
            ]
        );
        assert_eq!(
            mysql("a=-1"),
            [(Word, "a"), (Operator, "="), (Operator, "-"), (Number, "1")]
        );
        assert_eq!(mysql("e'x'").len(), 2, "no E-strings in MySQL");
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
