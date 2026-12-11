//! PostgreSQL array and range literals. Elements and bounds are kept as text (unescaped) and parsed
//! with the element's scalar parser on demand.
//!
//! All delimiters are ASCII, so every slice taken here starts and ends on a char boundary.

use std::borrow::Cow;

use super::{Scalar, TypeCategory, Value, parse};

/// One array element: `NULL`, a value's text, or a sub-array (multi-dimensional arrays).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArrayItem<'a> {
    Null,
    Text(Cow<'a, str>),
    Nested(Vec<ArrayItem<'a>>),
}

impl ArrayItem<'_> {
    /// The element's typed view (`None` for `NULL` and sub-arrays).
    pub fn value(&self, element: Scalar) -> Option<Value<'_>> {
        match self {
            ArrayItem::Text(t) => Some(parse(TypeCategory::Scalar(element), t)),
            ArrayItem::Null | ArrayItem::Nested(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrayView<'a> {
    pub element: Scalar,
    /// The dimension decoration before `=` when the lower bounds are not 1, e.g. `[0:1]=`.
    pub dimensions: Option<&'a str>,
    pub items: Vec<ArrayItem<'a>>,
}

/// A range value. `None` bounds are infinite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeView<'a> {
    pub element: Scalar,
    pub empty: bool,
    pub lower: Option<Cow<'a, str>>,
    pub upper: Option<Cow<'a, str>>,
    pub lower_inclusive: bool,
    pub upper_inclusive: bool,
}

pub(super) fn parse_array(element: Scalar, text: &str) -> Option<ArrayView<'_>> {
    let (dimensions, body) = if text.starts_with('[') {
        let eq = text.find('=')?;
        (Some(text.get(..=eq)?), text.get(eq + 1..)?)
    } else {
        (None, text)
    };
    let mut p = Parser { s: body, at: 0 };
    let items = p.list()?;
    (p.at == body.len()).then_some(ArrayView {
        element,
        dimensions,
        items,
    })
}

pub(super) fn parse_range(element: Scalar, text: &str) -> Option<RangeView<'_>> {
    if text == "empty" {
        return Some(RangeView {
            element,
            empty: true,
            lower: None,
            upper: None,
            lower_inclusive: false,
            upper_inclusive: false,
        });
    }
    let mut p = Parser { s: text, at: 0 };
    let lower_inclusive = match p.next()? {
        b'[' => true,
        b'(' => false,
        _ => return None,
    };
    let lower = p.bound(false)?;
    p.expect(b',')?;
    let upper = p.bound(true)?;
    let upper_inclusive = match p.next()? {
        b']' => true,
        b')' => false,
        _ => return None,
    };
    (p.at == text.len()).then_some(RangeView {
        element,
        empty: false,
        lower,
        upper,
        lower_inclusive,
        upper_inclusive,
    })
}

struct Parser<'a> {
    s: &'a str,
    at: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.as_bytes().get(self.at).copied()
    }

    fn next(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.at += 1;
        Some(b)
    }

    fn expect(&mut self, b: u8) -> Option<()> {
        (self.next()? == b).then_some(())
    }

    /// `{item,item,…}` (array_out never puts spaces around items).
    fn list(&mut self) -> Option<Vec<ArrayItem<'a>>> {
        self.expect(b'{')?;
        let mut items = Vec::new();
        if self.peek()? == b'}' {
            self.at += 1;
            return Some(items);
        }
        loop {
            items.push(match self.peek()? {
                b'{' => ArrayItem::Nested(self.list()?),
                b'"' => ArrayItem::Text(self.quoted(false)?),
                _ => {
                    let start = self.at;
                    while !matches!(self.peek()?, b',' | b'}' | b'"' | b'\\' | b'{') {
                        self.at += 1;
                    }
                    let raw = self.s.get(start..self.at)?;
                    if raw.is_empty() {
                        return None;
                    }
                    if raw.eq_ignore_ascii_case("NULL") {
                        ArrayItem::Null
                    } else {
                        ArrayItem::Text(Cow::Borrowed(raw))
                    }
                }
            });
            match self.next()? {
                b',' => {}
                b'}' => return Some(items),
                _ => return None,
            }
        }
    }

    /// A double-quoted string: `\` escapes the next character; in ranges `""` is also a quote.
    fn quoted(&mut self, doubled_quotes: bool) -> Option<Cow<'a, str>> {
        self.expect(b'"')?;
        let start = self.at;
        let mut owned: Option<String> = None;
        let mut run = start;
        loop {
            match self.peek()? {
                b'\\' => {
                    let buf = owned.get_or_insert_with(String::new);
                    buf.push_str(self.s.get(run..self.at)?);
                    self.at += 1;
                    let c = self.s.get(self.at..)?.chars().next()?;
                    buf.push(c);
                    self.at += c.len_utf8();
                    run = self.at;
                }
                b'"' if doubled_quotes && self.s.as_bytes().get(self.at + 1) == Some(&b'"') => {
                    let buf = owned.get_or_insert_with(String::new);
                    buf.push_str(self.s.get(run..self.at)?);
                    buf.push('"');
                    self.at += 2;
                    run = self.at;
                }
                b'"' => {
                    let tail = self.s.get(run..self.at)?;
                    self.at += 1;
                    return Some(match owned {
                        Some(mut buf) => {
                            buf.push_str(tail);
                            Cow::Owned(buf)
                        }
                        None => Cow::Borrowed(self.s.get(start..self.at - 1)?),
                    });
                }
                _ => self.at += 1,
            }
        }
    }

    /// A range bound, up to `,` (lower) or `)`/`]` (upper), not consumed. Empty means infinite.
    fn bound(&mut self, upper: bool) -> Option<Option<Cow<'a, str>>> {
        if self.peek()? == b'"' {
            return self.quoted(true).map(Some);
        }
        let start = self.at;
        loop {
            match self.peek()? {
                b',' if !upper => break,
                b')' | b']' if upper => break,
                b'"' | b'\\' => return None,
                _ => self.at += 1,
            }
        }
        let raw = self.s.get(start..self.at)?;
        Some((!raw.is_empty()).then_some(Cow::Borrowed(raw)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts<'a>(items: &'a [ArrayItem<'a>]) -> Vec<Option<&'a str>> {
        items
            .iter()
            .map(|i| match i {
                ArrayItem::Text(t) => Some(t.as_ref()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn arrays_unquote_and_keep_null_apart_from_the_string_null() {
        let a = parse_array(
            Scalar::Text,
            r#"{"a b","c\"d","e\\f",NULL,"","NULL","{x}",é}"#,
        )
        .unwrap();
        assert_eq!(
            texts(&a.items),
            [
                Some("a b"),
                Some("c\"d"),
                Some("e\\f"),
                None,
                Some(""),
                Some("NULL"),
                Some("{x}"),
                Some("é")
            ]
        );
        assert_eq!(a.items[3], ArrayItem::Null);
    }

    #[test]
    fn nested_and_decorated_arrays() {
        let a = parse_array(Scalar::Int, "[0:1]={{1,2},{3,4}}").unwrap();
        assert_eq!(a.dimensions, Some("[0:1]="));
        assert!(matches!(&a.items[0], ArrayItem::Nested(v) if v.len() == 2));
        assert_eq!(parse_array(Scalar::Int, "{}").unwrap().items, vec![]);
        for bad in ["{1,2", "{1,,2}", "{1}x", "1,2", "{\"a}"] {
            assert!(parse_array(Scalar::Int, bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn ranges_with_infinite_and_quoted_bounds() {
        let r = parse_range(Scalar::Numeric, "[1.5,)").unwrap();
        assert_eq!(
            (r.lower.as_deref(), r.upper.as_deref()),
            (Some("1.5"), None)
        );
        assert!(r.lower_inclusive && !r.upper_inclusive);
        let r = parse_range(
            Scalar::Timestamp,
            r#"["2026-01-01 00:00:00","2026-02-01 ""x")"#,
        )
        .unwrap();
        assert_eq!(r.upper.as_deref(), Some("2026-02-01 \"x"));
        assert!(parse_range(Scalar::Int, "empty").unwrap().empty);
        for bad in ["[1,5", "1,5)", "[1;5)", "[1,5)x"] {
            assert!(parse_range(Scalar::Int, bad).is_none(), "{bad}");
        }
    }
}
