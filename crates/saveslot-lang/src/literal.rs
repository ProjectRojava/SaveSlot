//! The text of a string literal as the server sees it, with a way back to the file (Phase 15f).
//!
//! JSON and JSONPath inside `'…'`, `E'…'` and `$$…$$` are checked on the unescaped text; an error
//! at byte `n` of that text has to point at the right character of the file, through `''` and
//! backslash escapes.

use std::ops::Range;

/// The value of a literal and where each of its bytes came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unescaped {
    pub text: String,
    /// `map[i]` is the file offset where byte `i` of `text` was written; the last entry is the
    /// end of the literal's content, so `map.len() == text.len() + 1`.
    map: Vec<usize>,
}

impl Unescaped {
    /// The file offset of byte `at` of the value.
    pub fn offset(&self, at: usize) -> usize {
        self.map
            .get(at)
            .copied()
            .unwrap_or_else(|| self.map.last().copied().unwrap_or(0))
    }

    /// The file range of `r`, a range of the value. Never empty, so a finding at the end of the
    /// text still has a character to underline.
    pub fn range(&self, r: Range<usize>) -> Range<usize> {
        let start = self.offset(r.start);
        let end = if r.end > r.start {
            self.offset(r.end)
        } else {
            start
        };
        // The end of an escaped character is the start of the next one; keep it inside the literal.
        if end > start {
            start..end
        } else {
            start..start + 1
        }
    }

    fn push(&mut self, c: char, at: usize) {
        let mut buf = [0u8; 4];
        for _ in 0..c.encode_utf8(&mut buf).len() {
            self.map.push(at);
        }
        self.text.push(c);
    }
}

/// Unescapes the literal token `raw`, which starts at file offset `base`. `None` when it is not a
/// plain string literal (a bit string, a national string, a malformed one).
pub fn unescape(raw: &str, base: usize) -> Option<Unescaped> {
    let mut out = Unescaped {
        text: String::new(),
        map: Vec::new(),
    };
    if let Some(rest) = raw.strip_prefix('$') {
        // `$tag$ … $tag$`
        let tag_end = rest.find('$')?;
        let tag = &raw[..tag_end + 2];
        let body_start = tag.len();
        let body = raw.get(body_start..)?.strip_suffix(tag)?;
        for (i, c) in body.char_indices() {
            out.push(c, base + body_start + i);
        }
        out.map.push(base + body_start + body.len());
        return Some(out);
    }
    let (escapes, quoted_at) = match raw.as_bytes().first()? {
        b'E' | b'e' => (true, 1),
        b'\'' => (false, 0),
        _ => return None,
    };
    let inner_start = quoted_at + 1;
    let inner = raw.get(inner_start..)?.strip_suffix('\'')?;
    let mut chars = inner.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let at = base + inner_start + i;
        match c {
            '\'' => {
                // `''` is one quote; a lone one cannot be in a well-formed literal.
                if chars.peek().is_some_and(|(_, n)| *n == '\'') {
                    chars.next();
                    out.push('\'', at);
                } else {
                    return None;
                }
            }
            '\\' if escapes => {
                let (_, e) = chars.next()?;
                let decoded = match e {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'x' | 'u' | 'U' => {
                        let want = match e {
                            'x' => 2,
                            'u' => 4,
                            _ => 8,
                        };
                        let mut v = 0u32;
                        let mut n = 0;
                        while n < want {
                            let Some(d) = chars.peek().and_then(|(_, h)| h.to_digit(16)) else {
                                break;
                            };
                            chars.next();
                            v = v.saturating_mul(16).saturating_add(d);
                            n += 1;
                        }
                        char::from_u32(v).unwrap_or('\u{fffd}')
                    }
                    '0'..='7' => {
                        let mut v = e.to_digit(8).unwrap_or(0);
                        for _ in 0..2 {
                            let Some(d) = chars.peek().and_then(|(_, h)| h.to_digit(8)) else {
                                break;
                            };
                            chars.next();
                            v = v * 8 + d;
                        }
                        char::from_u32(v).unwrap_or('\u{fffd}')
                    }
                    other => other,
                };
                out.push(decoded, at);
            }
            c => out.push(c, at),
        }
    }
    out.map.push(base + inner_start + inner.len());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubled_quotes_and_escapes_map_back_to_where_they_were_written() {
        let u = unescape("'a''b'", 10).unwrap();
        assert_eq!(u.text, "a'b");
        assert_eq!(
            [u.offset(0), u.offset(1), u.offset(2), u.offset(3)],
            [11, 12, 14, 15]
        );
        let e = unescape(r"E'x\nyéz'", 0).unwrap();
        assert_eq!(e.text, "x\ny\u{e9}z");
        // The two bytes of é both point at the escape that wrote them.
        let at = e.text.find('\u{e9}').unwrap();
        assert_eq!(e.offset(at), e.offset(at + 1));
        assert_eq!(e.offset(e.text.len()), r"E'x\nyéz'".len() - 1);
    }

    #[test]
    fn dollar_quoted_bodies_are_taken_as_written() {
        let u = unescape("$j${\"a\": 1}$j$", 5).unwrap();
        assert_eq!(u.text, "{\"a\": 1}");
        assert_eq!(u.offset(0), 5 + 3);
        assert!(unescape("$$$$", 0).is_some_and(|u| u.text.is_empty()));
    }

    #[test]
    fn what_is_not_a_plain_string_is_refused() {
        for raw in ["B'101'", "N'x'", "'unterminated", "'a'b'", "x", ""] {
            assert!(unescape(raw, 0).is_none(), "{raw}");
        }
    }

    #[test]
    fn offsets_stay_on_character_boundaries_of_the_file() {
        for raw in ["'héllo ✓ wörld'", "E'\\\\é✓'", "$$é✓$$", "'''é'''"] {
            let u = unescape(raw, 0).unwrap();
            for i in 0..=u.text.len() {
                let o = u.offset(i);
                assert!(raw.is_char_boundary(o), "{raw}: byte {i} maps to {o}");
            }
        }
    }
}
