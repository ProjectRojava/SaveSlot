//! A JSON checker that says where the first mistake is (Phase 15f), and the spans to colour.
//!
//! It follows what PostgreSQL's `jsonb` input accepts (RFC 8259, one value, no trailing text);
//! the server's own message is "invalid input syntax for type json" with a position, and this one
//! points at the character itself.

use std::ops::Range;

/// Deep enough for any real document, shallow enough that recursion cannot overflow the stack.
const MAX_DEPTH: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    /// Byte range in the text that was checked; never empty.
    pub range: Range<usize>,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonSpan {
    Key,
    String,
    Number,
    /// `true`, `false`, `null`
    Literal,
}

/// The spans of the document up to the first mistake, and the mistake if there is one.
pub fn parse(text: &str) -> (Vec<(Range<usize>, JsonSpan)>, Option<JsonError>) {
    let mut p = P {
        s: text.as_bytes(),
        text,
        i: 0,
        spans: Vec::new(),
    };
    let error = p.document().err();
    (p.spans, error)
}

pub fn validate(text: &str) -> Result<(), JsonError> {
    match parse(text).1 {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

struct P<'a> {
    s: &'a [u8],
    text: &'a str,
    i: usize,
    spans: Vec<(Range<usize>, JsonSpan)>,
}

type R<T> = Result<T, JsonError>;

impl P<'_> {
    fn err<T>(&self, message: &str) -> R<T> {
        // Point at the character here, or at the end of the text for an unexpected end.
        let start = self.i.min(self.s.len());
        let mut end = start + 1;
        while end < self.s.len() && !self.text.is_char_boundary(end) {
            end += 1;
        }
        if start >= self.s.len() {
            return Err(JsonError {
                range: start.saturating_sub(1)..start.max(1).min(self.s.len().max(1)),
                message: message.to_owned(),
            });
        }
        Err(JsonError {
            range: start..end,
            message: message.to_owned(),
        })
    }

    fn ws(&mut self) {
        while self
            .s
            .get(self.i)
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.i += 1;
        }
    }

    fn document(&mut self) -> R<()> {
        self.ws();
        if self.i >= self.s.len() {
            return Err(JsonError {
                range: 0..self.s.len().max(1),
                message: "A JSON value is expected, the text is empty.".into(),
            });
        }
        self.value(0)?;
        self.ws();
        if self.i < self.s.len() {
            return self.err("Unexpected text after the JSON value.");
        }
        Ok(())
    }

    fn value(&mut self, depth: usize) -> R<()> {
        if depth > MAX_DEPTH {
            return self.err("The document is nested too deeply.");
        }
        match self.s.get(self.i) {
            None => self.err("The value is not finished: the text ends here."),
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string(JsonSpan::String),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b't') => self.word("true"),
            Some(b'f') => self.word("false"),
            Some(b'n') => self.word("null"),
            Some(b'}' | b']') => self.err("A value is expected here, not a closing bracket."),
            Some(b',') => self.err("A value is expected before the comma."),
            Some(b':') => self.err("A value is expected before the colon."),
            Some(_) => self.err("A JSON value is expected here."),
        }
    }

    fn word(&mut self, w: &str) -> R<()> {
        let start = self.i;
        if self.s[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            // `nullx` is not `null`.
            if self
                .s
                .get(self.i)
                .is_some_and(|b| b.is_ascii_alphanumeric())
            {
                return self.err("This is not a JSON literal.");
            }
            self.spans.push((start..self.i, JsonSpan::Literal));
            Ok(())
        } else {
            self.err(&format!("Expected `{w}`."))
        }
    }

    fn number(&mut self) -> R<()> {
        let start = self.i;
        if self.s.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        match self.s.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                while self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
                    self.i += 1;
                }
            }
            _ => return self.err("A digit is expected here."),
        }
        if self.s.get(self.i) == Some(&b'.') {
            self.i += 1;
            if !self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
                return self.err("A digit is expected after the decimal point.");
            }
            while self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
                self.i += 1;
            }
        }
        if matches!(self.s.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.s.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
                return self.err("A digit is expected in the exponent.");
            }
            while self.s.get(self.i).is_some_and(u8::is_ascii_digit) {
                self.i += 1;
            }
        }
        self.spans.push((start..self.i, JsonSpan::Number));
        Ok(())
    }

    fn string(&mut self, kind: JsonSpan) -> R<()> {
        let start = self.i;
        self.i += 1;
        loop {
            match self.s.get(self.i) {
                None => {
                    self.i = start;
                    return self.err("This string is never closed.");
                }
                Some(b'"') => {
                    self.i += 1;
                    self.spans.push((start..self.i, kind));
                    return Ok(());
                }
                Some(b'\\') => match self.s.get(self.i + 1) {
                    Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => self.i += 2,
                    Some(b'u') => {
                        let ok = (2..6)
                            .all(|k| self.s.get(self.i + k).is_some_and(u8::is_ascii_hexdigit));
                        if !ok {
                            self.i += 2;
                            return self.err("`\\u` needs four hexadecimal digits.");
                        }
                        self.i += 6;
                    }
                    _ => {
                        self.i += 1;
                        return self.err("This escape is not valid in JSON.");
                    }
                },
                Some(b) if *b < 0x20 => {
                    return self.err("A control character must be escaped inside a string.");
                }
                Some(_) => self.i += 1,
            }
        }
    }

    fn array(&mut self, depth: usize) -> R<()> {
        self.i += 1;
        self.ws();
        if self.s.get(self.i) == Some(&b']') {
            self.i += 1;
            return Ok(());
        }
        loop {
            self.ws();
            self.value(depth + 1)?;
            self.ws();
            match self.s.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(());
                }
                None => return self.err("The array is not closed: `]` is missing."),
                Some(_) => return self.err("A comma or `]` is expected here."),
            }
        }
    }

    fn object(&mut self, depth: usize) -> R<()> {
        self.i += 1;
        self.ws();
        if self.s.get(self.i) == Some(&b'}') {
            self.i += 1;
            return Ok(());
        }
        loop {
            self.ws();
            if self.s.get(self.i) != Some(&b'"') {
                return match self.s.get(self.i) {
                    None => self.err("The object is not closed: `}` is missing."),
                    Some(b'}') => self.err("A key is expected after the comma."),
                    Some(_) => self.err("A key in double quotes is expected here."),
                };
            }
            self.string(JsonSpan::Key)?;
            self.ws();
            if self.s.get(self.i) != Some(&b':') {
                return self.err("A colon is expected after the key.");
            }
            self.i += 1;
            self.ws();
            self.value(depth + 1)?;
            self.ws();
            match self.s.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(());
                }
                None => return self.err("The object is not closed: `}` is missing."),
                Some(_) => return self.err("A comma or `}` is expected here."),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Option<usize> {
        validate(text).err().map(|e| e.range.start)
    }

    #[test]
    fn valid_documents_pass() {
        for ok in [
            "{}",
            "[]",
            "null",
            "true",
            "-0.5e+10",
            "\"x\"",
            " {\"a\": [1, 2.5, {\"b\": null}], \"c\": \"\\u00e9\\n\"} ",
            "[[[[]]]]",
            "0",
            "\"\u{e9}\u{2713}\"",
        ] {
            assert!(validate(ok).is_ok(), "{ok}: {:?}", validate(ok));
        }
    }

    #[test]
    fn the_error_points_at_the_character_that_breaks_the_document() {
        assert_eq!(at("{\"a\": }"), Some(6));
        assert_eq!(at("[1,]"), Some(3));
        assert_eq!(at("{\"a\" 1}"), Some(5));
        assert_eq!(at("{'a': 1}"), Some(1));
        assert_eq!(at("[1 2]"), Some(3));
        assert_eq!(at("01"), Some(1));
        assert_eq!(at("1."), Some(1));
        assert_eq!(at("{\"a\": 1} x"), Some(9));
        assert_eq!(at("nul"), Some(0));
        assert_eq!(at("\"abc"), Some(0));
        assert_eq!(at("\"a\\qb\""), Some(3));
        assert_eq!(at("[1"), Some(1));
        assert!(validate("").is_err());
        assert!(validate("   ").is_err());
    }

    #[test]
    fn errors_are_never_empty_and_sit_on_character_boundaries() {
        for text in [
            "{\u{e9}",
            "[\u{2713}]",
            "\"\u{e9}",
            "{\"\u{e9}\" \u{2713}}",
            "\u{1f600}",
            "[1,\u{1f600}",
        ] {
            let e = validate(text).unwrap_err();
            assert!(e.range.start < e.range.end, "{text}: {e:?}");
            assert!(
                text.is_char_boundary(e.range.start) && text.is_char_boundary(e.range.end),
                "{text}: {e:?}"
            );
        }
    }

    #[test]
    fn deep_nesting_is_refused_without_overflowing() {
        let deep = "[".repeat(100_000);
        assert!(validate(&deep).is_err());
    }

    #[test]
    fn spans_classify_keys_strings_numbers_and_literals() {
        let (spans, e) = parse("{\"a\": [1, \"x\", true]}");
        assert!(e.is_none());
        let kinds: Vec<_> = spans.iter().map(|s| s.1).collect();
        assert_eq!(
            kinds,
            [
                JsonSpan::Key,
                JsonSpan::Number,
                JsonSpan::String,
                JsonSpan::Literal
            ]
        );
    }
}
