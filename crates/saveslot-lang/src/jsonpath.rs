//! A parser for PostgreSQL's JSONPath (Phase 15f): it finds the first mistake and the spans to
//! colour. It accepts what `jsonpath` input accepts: `lax`/`strict`, `$` and `@`, accessors,
//! `[…]`, `?( … )` filters, `like_regex`, `starts with`, `exists`, `is unknown`, methods and
//! `$variables`.

use std::ops::Range;

const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathError {
    pub range: Range<usize>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathSpan {
    /// `lax`, `strict`, `like_regex`, `starts with`, `exists`, `is unknown`, `true`, `false`, `null`
    Keyword,
    /// `$`, `@`, `$name`
    Variable,
    /// `.key` and `."key"`
    Key,
    /// `.size()`, `.type()`
    Method,
    String,
    Number,
}

pub fn parse(text: &str) -> (Vec<(Range<usize>, PathSpan)>, Option<PathError>) {
    let mut p = P {
        text,
        s: text.as_bytes(),
        i: 0,
        spans: Vec::new(),
        depth: 0,
    };
    let error = p.document().err();
    (p.spans, error)
}

pub fn validate(text: &str) -> Result<(), PathError> {
    match parse(text).1 {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Methods that take no arguments, and `datetime`/`decimal`-style ones that may take some.
const METHODS: &[&str] = &[
    "type",
    "size",
    "double",
    "ceiling",
    "floor",
    "abs",
    "keyvalue",
    "bigint",
    "boolean",
    "date",
    "decimal",
    "integer",
    "number",
    "string",
    "time",
    "time_tz",
    "timestamp",
    "timestamp_tz",
    "datetime",
    "len",
];

struct P<'a> {
    text: &'a str,
    s: &'a [u8],
    i: usize,
    spans: Vec<(Range<usize>, PathSpan)>,
    depth: usize,
}

type R<T> = Result<T, PathError>;

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_ident(b: u8) -> bool {
    is_ident_start(b) || b.is_ascii_digit()
}

impl P<'_> {
    fn err<T>(&self, message: &str) -> R<T> {
        let len = self.s.len();
        if self.i >= len {
            let start = len.saturating_sub(1);
            return Err(PathError {
                range: start..len.max(1),
                message: message.to_owned(),
            });
        }
        let mut end = self.i + 1;
        while end < len && !self.text.is_char_boundary(end) {
            end += 1;
        }
        Err(PathError {
            range: self.i..end,
            message: message.to_owned(),
        })
    }

    fn ws(&mut self) {
        while self.s.get(self.i).is_some_and(|b| b.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn ident(&mut self) -> Option<(Range<usize>, String)> {
        let start = self.i;
        if !self.peek().is_some_and(is_ident_start) {
            return None;
        }
        while self.peek().is_some_and(is_ident) {
            self.i += 1;
        }
        Some((start..self.i, self.text[start..self.i].to_owned()))
    }

    /// A keyword at the cursor, only when a whole word.
    fn keyword(&mut self, w: &str) -> bool {
        let rest = &self.text[self.i..];
        if rest.len() >= w.len()
            && rest.is_char_boundary(w.len())
            && rest[..w.len()].eq_ignore_ascii_case(w)
            && !rest.as_bytes().get(w.len()).copied().is_some_and(is_ident)
        {
            self.spans
                .push((self.i..self.i + w.len(), PathSpan::Keyword));
            self.i += w.len();
            true
        } else {
            false
        }
    }

    fn document(&mut self) -> R<()> {
        self.ws();
        if self.i >= self.s.len() {
            return Err(PathError {
                range: 0..self.s.len().max(1),
                message: "A path is expected, the text is empty.".into(),
            });
        }
        // `lax` or `strict` before the path.
        if !self.keyword("lax") {
            self.keyword("strict");
        }
        self.ws();
        self.expr(0)?;
        self.ws();
        if self.i < self.s.len() {
            return self.err("Unexpected text after the path.");
        }
        Ok(())
    }

    // Precedence: || < && < comparison < + - < * / % < unary < postfix.
    fn expr(&mut self, min: u8) -> R<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.err("The path is nested too deeply.");
        }
        self.unary()?;
        loop {
            self.ws();
            let Some((level, len)) = self.binary_operator() else {
                break;
            };
            if level < min {
                break;
            }
            self.i += len;
            self.ws();
            self.expr(level + 1)?;
        }
        // Predicate suffixes belong to a filter's operand.
        self.ws();
        if self.keyword("is") {
            self.ws();
            if !self.keyword("unknown") {
                return self.err("`unknown` is expected after `is`.");
            }
        } else if self.keyword("starts") {
            self.ws();
            if !self.keyword("with") {
                return self.err("`with` is expected after `starts`.");
            }
            self.ws();
            self.operand()?;
        } else if self.keyword("like_regex") {
            self.ws();
            if self.peek() != Some(b'"') {
                return self.err("A pattern in double quotes is expected after `like_regex`.");
            }
            self.string(PathSpan::String)?;
            self.ws();
            if self.keyword("flag") {
                self.ws();
                if self.peek() != Some(b'"') {
                    return self.err("Flags in double quotes are expected after `flag`.");
                }
                self.string(PathSpan::String)?;
            }
        }
        self.depth -= 1;
        Ok(())
    }

    /// `(level, length)` of the operator at the cursor.
    fn binary_operator(&self) -> Option<(u8, usize)> {
        let rest = &self.s[self.i..];
        match rest {
            [b'|', b'|', ..] => Some((1, 2)),
            [b'&', b'&', ..] => Some((2, 2)),
            [b'=', b'=', ..]
            | [b'!', b'=', ..]
            | [b'<', b'>', ..]
            | [b'<', b'=', ..]
            | [b'>', b'=', ..] => Some((3, 2)),
            [b'<', ..] | [b'>', ..] => Some((3, 1)),
            [b'+', ..] | [b'-', ..] => Some((4, 1)),
            [b'*', ..] | [b'/', ..] | [b'%', ..] => Some((5, 1)),
            _ => None,
        }
    }

    fn unary(&mut self) -> R<()> {
        self.ws();
        match self.peek() {
            Some(b'!') => {
                self.i += 1;
                self.unary()
            }
            Some(b'+' | b'-') => {
                self.i += 1;
                self.unary()
            }
            _ => self.operand(),
        }
    }

    fn operand(&mut self) -> R<()> {
        self.ws();
        match self.peek() {
            None => self.err("The path is not finished: the text ends here."),
            Some(b'(') => {
                self.i += 1;
                self.expr(0)?;
                self.ws();
                if !self.eat(b')') {
                    return self.err("`)` is expected here.");
                }
                self.postfix()
            }
            Some(b'$') => {
                let start = self.i;
                self.i += 1;
                if self.peek() == Some(b'"') {
                    self.string(PathSpan::Variable)?;
                } else {
                    while self.peek().is_some_and(is_ident) {
                        self.i += 1;
                    }
                }
                self.spans.push((start..self.i, PathSpan::Variable));
                self.postfix()
            }
            Some(b'@') => {
                self.spans.push((self.i..self.i + 1, PathSpan::Variable));
                self.i += 1;
                self.postfix()
            }
            Some(b'"') => {
                self.string(PathSpan::String)?;
                self.postfix()
            }
            Some(b'0'..=b'9' | b'.') => {
                self.number()?;
                self.postfix()
            }
            Some(b) if is_ident_start(b) => {
                if self.keyword("true") || self.keyword("false") || self.keyword("null") {
                    return Ok(());
                }
                if self.keyword("last") {
                    return Ok(());
                }
                if self.keyword("exists") {
                    self.ws();
                    if !self.eat(b'(') {
                        return self.err("`(` is expected after `exists`.");
                    }
                    self.expr(0)?;
                    self.ws();
                    if !self.eat(b')') {
                        return self.err("`)` is expected here.");
                    }
                    return Ok(());
                }
                self.err("A path starts with `$`; a name needs `.` or quotes.")
            }
            Some(b')') => self.err("An expression is expected before `)`."),
            Some(b']') => self.err("An expression is expected before `]`."),
            Some(_) => self.err("An expression is expected here."),
        }
    }

    fn number(&mut self) -> R<()> {
        let start = self.i;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.i += 1;
        }
        if self.eat(b'.') {
            let d = self.i;
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.i += 1;
            }
            if d == start + 1 && self.i == d {
                return self.err("A digit is expected after the decimal point.");
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return self.err("A digit is expected in the exponent.");
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.i += 1;
            }
        }
        if self.peek().is_some_and(is_ident_start) {
            return self.err("A number cannot be followed by letters.");
        }
        self.spans.push((start..self.i, PathSpan::Number));
        Ok(())
    }

    fn string(&mut self, kind: PathSpan) -> R<()> {
        let start = self.i;
        self.i += 1;
        loop {
            match self.peek() {
                None => {
                    self.i = start;
                    return self.err("This string is never closed.");
                }
                Some(b'"') => {
                    self.i += 1;
                    self.spans.push((start..self.i, kind));
                    return Ok(());
                }
                Some(b'\\') => self.i += 2.min(self.s.len() - self.i),
                Some(_) => self.i += 1,
            }
        }
    }

    /// Accessors, subscripts, filters and methods after an operand.
    fn postfix(&mut self) -> R<()> {
        loop {
            self.ws();
            match self.peek() {
                Some(b'.') => {
                    self.i += 1;
                    self.ws();
                    match self.peek() {
                        Some(b'*') => {
                            self.i += 1;
                            // `.**` and `.**{2 to last}`
                            if self.eat(b'*') {
                                self.ws();
                                if self.eat(b'{') {
                                    self.levels()?;
                                }
                            }
                        }
                        Some(b'"') => self.string(PathSpan::Key)?,
                        Some(b) if is_ident_start(b) => {
                            let (range, name) = self.ident().ok_or_else(|| PathError {
                                range: self.i..self.i + 1,
                                message: "A name is expected.".into(),
                            })?;
                            self.ws();
                            if self.peek() == Some(b'(') {
                                if !METHODS.contains(&name.to_ascii_lowercase().as_str()) {
                                    self.i = range.start;
                                    return self
                                        .err(&format!("`{name}` is not a JSONPath method."));
                                }
                                self.spans.push((range, PathSpan::Method));
                                self.i += 1;
                                self.ws();
                                if !self.eat(b')') {
                                    // `.datetime("template")`, `.decimal(10, 2)`
                                    self.expr(0)?;
                                    self.ws();
                                    while self.eat(b',') {
                                        self.expr(0)?;
                                        self.ws();
                                    }
                                    if !self.eat(b')') {
                                        return self.err("`)` is expected here.");
                                    }
                                }
                            } else {
                                self.spans.push((range, PathSpan::Key));
                            }
                        }
                        Some(b'0'..=b'9') => {
                            // `.1` after an operand is a key in PostgreSQL's grammar.
                            let start = self.i;
                            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                                self.i += 1;
                            }
                            self.spans.push((start..self.i, PathSpan::Key));
                        }
                        _ => return self.err("A key, `*` or a method is expected after the dot."),
                    }
                }
                Some(b'[') => {
                    self.i += 1;
                    self.ws();
                    if !self.eat(b'*') {
                        loop {
                            self.expr(0)?;
                            self.ws();
                            if self.keyword("to") {
                                self.expr(0)?;
                                self.ws();
                            }
                            if !self.eat(b',') {
                                break;
                            }
                        }
                        self.ws();
                    }
                    if !self.eat(b']') {
                        return self.err("`]` is expected here: the subscript is not closed.");
                    }
                }
                Some(b'?') => {
                    self.i += 1;
                    self.ws();
                    if !self.eat(b'(') {
                        return self.err("`(` is expected after `?`.");
                    }
                    self.expr(0)?;
                    self.ws();
                    if !self.eat(b')') {
                        return self.err("`)` is expected here: the filter is not closed.");
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn levels(&mut self) -> R<()> {
        loop {
            self.ws();
            if !self.keyword("last") {
                let start = self.i;
                while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                    self.i += 1;
                }
                if self.i == start {
                    return self.err("A level or `last` is expected.");
                }
            }
            self.ws();
            if self.keyword("to") {
                continue;
            }
            if self.eat(b'}') {
                return Ok(());
            }
            return self.err("`}` is expected here.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_paths_pass() {
        for ok in [
            "$",
            "$.a",
            "$.a.b[0]",
            "lax $.a[*]",
            "strict $.\"a b\".c",
            "$.a[0 to last]",
            "$.a[1, 3 to 5]",
            "$.items[*] ? (@.price > 10 && @.qty <= 2)",
            "$ ? (@.name like_regex \"^a\" flag \"i\")",
            "$ ? (@.s starts with \"ab\")",
            "$ ? (exists(@.a))",
            "$ ? ((@.a > 1) is unknown)",
            "$.a.size()",
            "$.a.datetime(\"YYYY\")",
            "$.**",
            "$.**{2 to last}",
            "$var",
            "$.a ? (@ == $x || @ == null)",
            "-$.a + 1 * 2",
            "$.a.\u{e9}",
            "$ ? (!(@.a == 1))",
        ] {
            assert!(validate(ok).is_ok(), "{ok}: {:?}", validate(ok));
        }
    }

    #[test]
    fn the_error_points_at_the_mistake() {
        let at = |t: &str| validate(t).err().map(|e| e.range.start);
        assert_eq!(at("$.a["), Some(3));
        assert_eq!(at("$.a[0"), Some(4));
        assert_eq!(at("$."), Some(1));
        assert_eq!(at("$ ? (@.a > )"), Some(11));
        assert_eq!(at("$ ? (@.a > 1"), Some(11));
        assert_eq!(at("$.a.foo()"), Some(4));
        assert_eq!(at("a.b"), Some(0));
        assert_eq!(at("$.a b"), Some(4));
        assert_eq!(at("$ ? (@.a like_regex x)"), Some(20));
        assert!(validate("").is_err());
        assert_eq!(at("$.\"a"), Some(2));
    }

    #[test]
    fn errors_are_never_empty_and_sit_on_character_boundaries() {
        for text in ["$.\u{e9}[", "$ ? (\u{2713})", "\u{1f600}", "$.a[\u{1f600}"] {
            if let Err(e) = validate(text) {
                assert!(e.range.start < e.range.end, "{text}: {e:?}");
                assert!(
                    text.is_char_boundary(e.range.start) && text.is_char_boundary(e.range.end),
                    "{text}: {e:?}"
                );
            }
        }
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        assert!(validate(&"(".repeat(100_000)).is_err());
        assert!(validate(&format!("{}1{}", "(".repeat(50_000), ")".repeat(50_000))).is_err());
    }

    #[test]
    fn spans_name_variables_keys_and_methods() {
        let (spans, e) = parse("$.a.size() ? (@ == \"x\")");
        assert!(e.is_none(), "{e:?}");
        let kinds: Vec<_> = spans.iter().map(|s| s.1).collect();
        assert!(kinds.contains(&PathSpan::Variable));
        assert!(kinds.contains(&PathSpan::Key));
        assert!(kinds.contains(&PathSpan::Method));
        assert!(kinds.contains(&PathSpan::String));
    }
}
