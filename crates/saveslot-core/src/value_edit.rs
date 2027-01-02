//! Logic behind the value editors (Phase 12g): the JSON path at the caret, XML well-formedness and
//! pretty-printing, binary values as bytes (with image detection), and one-dimensional array
//! literals as element lists. Every editor works on the cell's text and writes text back; the
//! server validates it through its cast when the change is applied (design §10).

use std::fmt::Write as _;

use thiserror::Error;

use crate::value::{ArrayItem, Scalar, TypeCategory, Value, parse};
use crate::{CellInput, EngineKind, TypeClass};

// ---- Choosing the editor ------------------------------------------------------------------------

/// Which editor a value opens in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorKind {
    /// Plain or long text, with wrapping and a line count.
    Text,
    Json,
    Xml,
    Binary,
    /// One-dimensional arrays of this element type, edited as a list.
    Array(Scalar),
    /// `date`, `timestamp` or `timestamptz`: a calendar plus the text.
    Date {
        with_time: bool,
    },
    /// The enum's labels, in declared order.
    Enum(Vec<String>),
    /// MySQL `SET`: any subset of the labels, written as `a,b` in declared order.
    Set(Vec<String>),
    /// MySQL `BIT(width)`: typed as a decimal or `b'101'`, written as a decimal.
    Bit {
        width: u32,
    },
    Bool,
    /// A DuckDB list, struct or map: its text, checked by the engine before it is stored.
    Nested,
}

/// The stored value in place of `input` when both spell the same truth value, so that putting a
/// `BOOLEAN` back is not a change: PostgreSQL sends `t`/`f` and DuckDB `true`/`false`, while the
/// editor's buttons and the Space toggle each write one of the two.
pub fn keep_stored_bool(class: TypeClass, original: Option<&str>, input: CellInput) -> CellInput {
    let truth = |v: &str| match v {
        "t" | "true" => Some(true),
        "f" | "false" => Some(false),
        _ => None,
    };
    match (&input, original) {
        (CellInput::Value(new), Some(old))
            if class == TypeClass::Bool && truth(new).is_some() && truth(new) == truth(old) =>
        {
            CellInput::Value(old.to_owned())
        }
        _ => input,
    }
}

/// The editor for a column's value: by its type, with `enum_labels` when the type is an enum.
/// Arrays the list cannot represent (several dimensions, explicit bounds) fall back to text.
pub fn editor_kind(
    engine: EngineKind,
    class: TypeClass,
    category: TypeCategory,
    type_name: &str,
    enum_labels: &[String],
    value: Option<&str>,
) -> EditorKind {
    if !enum_labels.is_empty() {
        return EditorKind::Enum(enum_labels.to_vec());
    }
    // DuckDB, MySQL and MariaDB keep the labels in the column's type, not in a catalog. DuckDB
    // must not get MySQL's reading: its `BIT` is a string of bits, and a backslash in a label is
    // a backslash.
    if crate::dialect_for(engine)
        .cast_check_sql(type_name)
        .is_some()
    {
        return EditorKind::Nested;
    }
    if engine == EngineKind::DuckDb {
        let labels = crate::duckdb::enum_labels(type_name);
        if !labels.is_empty() {
            return EditorKind::Enum(labels);
        }
    } else if let Some(kind) = mysql_choice_kind(type_name) {
        return kind;
    }
    match (class, category) {
        (TypeClass::Bool, _) => EditorKind::Bool,
        (TypeClass::Json, _) => EditorKind::Json,
        // SQLite's BLOB is classed by affinity, not by name.
        (TypeClass::Bytea, _) | (_, TypeCategory::Scalar(Scalar::Bytes))
            if value.is_none_or(|v| bytes_of(v).is_some()) =>
        {
            EditorKind::Binary
        }
        (_, TypeCategory::Array(element))
            if value.is_none_or(|v| array_elements(element, v).is_some()) =>
        {
            EditorKind::Array(element)
        }
        (_, TypeCategory::Scalar(Scalar::Date)) => EditorKind::Date { with_time: false },
        (_, TypeCategory::Scalar(Scalar::Timestamp | Scalar::TimestampTz)) => {
            EditorKind::Date { with_time: true }
        }
        _ if type_name.eq_ignore_ascii_case("xml") => EditorKind::Xml,
        _ => EditorKind::Text,
    }
}

/// `enum(...)`, `set(...)` and `bit(n)` column types, read from the type's own text.
fn mysql_choice_kind(type_name: &str) -> Option<EditorKind> {
    let lower = type_name.trim().to_ascii_lowercase();
    if lower.starts_with("enum(") || lower.starts_with("set(") {
        let labels = crate::mysql::enum_labels(type_name);
        if labels.is_empty() {
            return None;
        }
        return Some(if lower.starts_with("set(") {
            EditorKind::Set(labels)
        } else {
            EditorKind::Enum(labels)
        });
    }
    let rest = lower.strip_prefix("bit")?;
    let width = match rest.trim() {
        "" => 1,
        r => r
            .strip_prefix('(')?
            .strip_suffix(')')?
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|w| (1..=64).contains(w))?,
    };
    Some(EditorKind::Bit { width })
}

/// The members of a `SET` value (`a,b`), in the order given.
pub fn set_members(value: &str) -> Vec<String> {
    value
        .split(',')
        .filter(|m| !m.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The `SET` text for the labels in `picked`, in declared order (the order the server prints) and
/// without any that are not labels. Empty when none is picked: the empty set, not NULL.
pub fn set_text(labels: &[String], picked: &[String]) -> String {
    labels
        .iter()
        .filter(|l| picked.contains(l))
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(",")
}

/// The decimal value of a `BIT` input: digits, or a bit string (`b'101'`, `0b101`). `None` when
/// the text is neither or the value does not fit in `width` bits, so a typo is refused instead of
/// being stored as another number.
pub fn bit_decimal(input: &str, width: u32) -> Option<String> {
    let t = input.trim();
    let bits = t
        .strip_prefix("b'")
        .or_else(|| t.strip_prefix("B'"))
        .and_then(|r| r.strip_suffix('\''))
        .or_else(|| t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")));
    let value = match bits {
        Some(b) if !b.is_empty() && b.bytes().all(|c| c == b'0' || c == b'1') => {
            u64::from_str_radix(b, 2).ok()?
        }
        Some(_) => return None,
        None if !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit()) => t.parse::<u64>().ok()?,
        None => return None,
    };
    (width >= 64 || value >> width == 0).then(|| value.to_string())
}

/// `text` with its leading `YYYY-MM-DD` replaced by `date`, keeping a time and zone after it. Text
/// without a date becomes `date` (and midnight, `with_time`).
pub fn with_date(text: &str, date: &str, with_time: bool) -> String {
    let has_date = text.len() >= 10
        && text.is_char_boundary(10)
        && text[..10].bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    match (has_date, with_time) {
        (true, _) => format!("{date}{}", &text[10..]),
        (false, true) => format!("{date} 00:00:00"),
        (false, false) => date.to_owned(),
    }
}

// ---- JSON ---------------------------------------------------------------------------------------

/// The path to the JSON value at byte `offset` of `text`, as `$.a[2].b` (keys that are not plain
/// identifiers are quoted: `$["two words"]`). Best effort on invalid text: it follows the
/// brackets and keys seen before the offset.
pub fn json_path_at(text: &str, offset: usize) -> String {
    enum Frame {
        Object(Option<String>),
        Array(usize),
    }
    let mut stack: Vec<Frame> = Vec::new();
    let bytes = text.as_bytes();
    let end = offset.min(bytes.len());
    let mut i = 0;
    // The last string read in an object, which becomes the key at the next `:`.
    let mut last_string: Option<String> = None;
    while i < end {
        match bytes[i] {
            b'"' => {
                let start = i + 1;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                if i >= end {
                    // The caret is inside this string.
                    break;
                }
                last_string = text.get(start..i).map(str::to_owned);
            }
            b'{' => stack.push(Frame::Object(None)),
            b'[' => stack.push(Frame::Array(0)),
            b'}' | b']' => {
                stack.pop();
            }
            b':' => {
                if let Some(Frame::Object(key)) = stack.last_mut() {
                    *key = last_string.take();
                }
            }
            b',' => match stack.last_mut() {
                Some(Frame::Array(n)) => *n += 1,
                Some(Frame::Object(key)) => *key = None,
                None => {}
            },
            _ => {}
        }
        i += 1;
    }
    let mut out = String::from("$");
    for f in &stack {
        match f {
            Frame::Array(n) => {
                let _ = write!(out, "[{n}]");
            }
            Frame::Object(Some(k)) if is_identifier(k) => {
                let _ = write!(out, ".{k}");
            }
            Frame::Object(Some(k)) => {
                let _ = write!(out, "[\"{k}\"]");
            }
            Frame::Object(None) => {}
        }
    }
    out
}

fn is_identifier(k: &str) -> bool {
    let mut chars = k.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

// ---- XML ----------------------------------------------------------------------------------------

/// Where XML stops being well formed (1-based line and column, in characters).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("line {line}, column {column}: {message}")]
pub struct XmlError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

#[derive(Debug, PartialEq, Eq)]
enum XmlToken<'a> {
    /// `<?…?>`, `<!--…-->`, `<![CDATA[…]]>`, `<!DOCTYPE …>`: kept as written.
    Verbatim(&'a str),
    Open {
        name: &'a str,
        raw: &'a str,
    },
    Close {
        name: &'a str,
    },
    SelfClosing(&'a str),
    Text(&'a str),
}

fn xml_error(text: &str, at: usize, message: impl Into<String>) -> XmlError {
    let before = text.get(..at).unwrap_or(text);
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    XmlError {
        line,
        column,
        message: message.into(),
    }
}

/// Splits XML into tokens and checks that tags nest. It checks what an editor can point at
/// (unclosed and mismatched tags, a stray `<`, more than one root), not DTDs or entities; the
/// server's `xml` input function has the last word.
fn xml_tokens(text: &str) -> Result<Vec<XmlToken<'_>>, XmlError> {
    let mut out = Vec::new();
    let mut open: Vec<(&str, usize)> = Vec::new();
    let mut roots = 0;
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if !rest.starts_with('<') {
            let len = rest.find('<').unwrap_or(rest.len());
            out.push(XmlToken::Text(&rest[..len]));
            if open.is_empty() && !rest[..len].trim().is_empty() {
                return Err(xml_error(text, i, "text outside the root element"));
            }
            i += len;
            continue;
        }
        let verbatim = [
            ("<?", "?>"),
            ("<!--", "-->"),
            ("<![CDATA[", "]]>"),
            ("<!", ">"),
        ]
        .into_iter()
        .find(|(start, _)| rest.starts_with(start));
        if let Some((start, end)) = verbatim {
            let close = rest[start.len()..]
                .find(end)
                .ok_or_else(|| xml_error(text, i, format!("`{start}` is never closed")))?;
            let len = start.len() + close + end.len();
            out.push(XmlToken::Verbatim(&rest[..len]));
            i += len;
            continue;
        }
        let close = tag_end(rest).ok_or_else(|| xml_error(text, i, "a tag is never closed"))?;
        let raw = &rest[..=close];
        let inner = &raw[1..raw.len() - 1];
        if let Some(name) = inner.strip_prefix('/') {
            let name = name.trim();
            match open.pop() {
                Some((o, _)) if o == name => {}
                Some((o, _)) => {
                    return Err(xml_error(text, i, format!("`</{name}>` closes `<{o}>`")));
                }
                None => {
                    return Err(xml_error(
                        text,
                        i,
                        format!("`</{name}>` has no opening tag"),
                    ));
                }
            }
            out.push(XmlToken::Close { name });
        } else {
            let self_closing = inner.ends_with('/');
            let name = inner
                .trim_end_matches('/')
                .split(|c: char| c.is_whitespace())
                .next()
                .unwrap_or("");
            if name.is_empty() {
                return Err(xml_error(text, i, "a tag has no name"));
            }
            if open.is_empty() {
                roots += 1;
                if roots > 1 {
                    return Err(xml_error(text, i, "more than one root element"));
                }
            }
            if self_closing {
                out.push(XmlToken::SelfClosing(raw));
            } else {
                open.push((name, i));
                out.push(XmlToken::Open { name, raw });
            }
        }
        i += close + 1;
    }
    if let Some((name, at)) = open.pop() {
        return Err(xml_error(text, at, format!("`<{name}>` is never closed")));
    }
    if roots == 0 {
        return Err(xml_error(text, text.len(), "no root element"));
    }
    Ok(out)
}

/// The `>` ending the tag at the start of `rest`, skipping quoted attribute values.
fn tag_end(rest: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in rest.char_indices().skip(1) {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return Some(i),
            (None, '<') => return None,
            _ => {}
        }
    }
    None
}

/// `Ok` when tags nest and there is one root element.
pub fn xml_check(text: &str) -> Result<(), XmlError> {
    xml_tokens(text).map(|_| ())
}

/// XML indented two spaces per level. Text-only elements stay on one line; whitespace between
/// tags is replaced, other text is kept as written.
pub fn xml_pretty(text: &str) -> Result<String, XmlError> {
    let tokens = xml_tokens(text)?;
    let mut out = String::new();
    let mut depth = 0usize;
    let line = |out: &mut String, depth: usize, s: &str| {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&"  ".repeat(depth));
        out.push_str(s);
    };
    let mut i = 0;
    while let Some(t) = tokens.get(i) {
        match t {
            XmlToken::Verbatim(s) | XmlToken::SelfClosing(s) => line(&mut out, depth, s),
            XmlToken::Text(s) if s.trim().is_empty() => {}
            XmlToken::Text(s) => line(&mut out, depth, s.trim()),
            XmlToken::Open { name, raw } => {
                // `<a>text</a>` stays on one line.
                if let (Some(XmlToken::Text(s)), Some(XmlToken::Close { name: c })) =
                    (tokens.get(i + 1), tokens.get(i + 2))
                    && c == name
                {
                    line(&mut out, depth, &format!("{raw}{s}</{name}>"));
                    i += 3;
                    continue;
                }
                if let Some(XmlToken::Close { name: c }) = tokens.get(i + 1)
                    && c == name
                {
                    line(&mut out, depth, &format!("{raw}</{name}>"));
                    i += 2;
                    continue;
                }
                line(&mut out, depth, raw);
                depth += 1;
            }
            XmlToken::Close { name } => {
                depth = depth.saturating_sub(1);
                line(&mut out, depth, &format!("</{name}>"));
            }
        }
        i += 1;
    }
    Ok(out)
}

// ---- Binary -------------------------------------------------------------------------------------

/// The bytes of a binary cell's text (`\x` followed by hex digits, as every engine prints them).
pub fn bytes_of(text: &str) -> Option<Vec<u8>> {
    match parse(TypeCategory::Scalar(Scalar::Bytes), text) {
        Value::Bytes(b) => Some(b.into_owned()),
        _ => None,
    }
}

/// `bytes` as cell text: `\x` and lowercase hex, which bytea and SQLite BLOB inputs accept.
pub fn bytes_text(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(2 + bytes.len() * 2);
    s.push_str("\\x");
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Gif,
    Webp,
}

impl ImageKind {
    pub fn extension(self) -> &'static str {
        match self {
            ImageKind::Png => "png",
            ImageKind::Jpeg => "jpg",
            ImageKind::Gif => "gif",
            ImageKind::Webp => "webp",
        }
    }
}

/// The image format announced by `bytes`' magic number, if it is one the preview shows.
pub fn image_kind(bytes: &[u8]) -> Option<ImageKind> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageKind::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageKind::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(ImageKind::Gif)
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some(ImageKind::Webp)
    } else {
        None
    }
}

// ---- Arrays -------------------------------------------------------------------------------------

/// The elements of a one-dimensional array literal (`{a,"b c",NULL}`); `None` for other text,
/// nested arrays, or arrays with explicit bounds (`[0:1]={…}`), which only the text editor edits.
pub fn array_elements(element: Scalar, text: &str) -> Option<Vec<Option<String>>> {
    let Value::Array(a) = parse(TypeCategory::Array(element), text) else {
        return None;
    };
    if a.dimensions.is_some() {
        return None;
    }
    a.items
        .iter()
        .map(|i| match i {
            ArrayItem::Null => Some(None),
            ArrayItem::Text(t) => Some(Some(t.to_string())),
            ArrayItem::Nested(_) => None,
        })
        .collect()
}

/// A one-dimensional array literal of `items`. Elements are quoted when they would otherwise be
/// read differently: empty, `NULL` in any case, or containing `{},"\` or whitespace.
pub fn array_literal(items: &[Option<String>]) -> String {
    let mut s = String::from("{");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        match item {
            None => s.push_str("NULL"),
            Some(v) => {
                let needs_quotes = v.is_empty()
                    || v.eq_ignore_ascii_case("null")
                    || v.chars()
                        .any(|c| matches!(c, '{' | '}' | ',' | '"' | '\\') || c.is_whitespace());
                if needs_quotes {
                    s.push('"');
                    for c in v.chars() {
                        if matches!(c, '"' | '\\') {
                            s.push('\\');
                        }
                        s.push(c);
                    }
                    s.push('"');
                } else {
                    s.push_str(v);
                }
            }
        }
    }
    s.push('}');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_boolean_put_back_in_another_spelling_is_the_stored_value() {
        let v = |x: &str| CellInput::Value(x.to_owned());
        let keep = |class, original: Option<&str>, input: &str| {
            keep_stored_bool(class, original, v(input))
        };
        assert_eq!(keep(TypeClass::Bool, Some("true"), "t"), v("true"));
        assert_eq!(keep(TypeClass::Bool, Some("f"), "false"), v("f"));
        // A real change, a stored NULL and a column that is not boolean stay as typed.
        assert_eq!(keep(TypeClass::Bool, Some("true"), "f"), v("f"));
        assert_eq!(keep(TypeClass::Bool, None, "t"), v("t"));
        assert_eq!(keep(TypeClass::Text, Some("t"), "true"), v("true"));
        assert_eq!(
            keep_stored_bool(TypeClass::Bool, Some("t"), CellInput::Null),
            CellInput::Null
        );
    }

    fn kind_of(ty: &str, value: Option<&str>) -> EditorKind {
        editor_kind(
            EngineKind::MySql,
            TypeClass::Other,
            TypeCategory::Scalar(Scalar::Other),
            ty,
            &[],
            value,
        )
    }

    #[test]
    fn enum_labels_are_read_from_the_column_type_with_quotes_and_commas() {
        assert_eq!(
            kind_of(r"enum('it''s','a,b','')", Some("a,b")),
            EditorKind::Enum(vec!["it's".into(), "a,b".into(), String::new()])
        );
        assert_eq!(
            kind_of("ENUM('x','y')", None),
            EditorKind::Enum(vec!["x".into(), "y".into()])
        );
        // Labels the server sent for a PostgreSQL type win over the type name.
        let given = vec!["sad".to_owned()];
        assert_eq!(
            editor_kind(
                EngineKind::MySql,
                TypeClass::Other,
                TypeCategory::Scalar(Scalar::Other),
                "enum('a')",
                &given,
                None
            ),
            EditorKind::Enum(given)
        );
        assert_eq!(kind_of("varchar(20)", None), EditorKind::Text);
    }

    #[test]
    fn set_values_round_trip_through_the_picker() {
        let EditorKind::Set(labels) = kind_of("set('a','b c','d')", Some("d,a")) else {
            panic!("a SET column opens the picker");
        };
        assert_eq!(labels, ["a", "b c", "d"]);
        assert_eq!(set_members("d,a"), ["d", "a"]);
        assert!(set_members("").is_empty());
        // Picked in any order, written in the declared order the server prints.
        assert_eq!(set_text(&labels, &["d".into(), "a".into()]), "a,d");
        assert_eq!(set_text(&labels, &[]), "");
        assert_eq!(set_text(&labels, &["zzz".into(), "b c".into()]), "b c");
        for v in ["", "a", "a,d", "a,b c,d"] {
            assert_eq!(set_text(&labels, &set_members(v)), v);
        }
    }

    #[test]
    fn a_bit_value_is_typed_as_decimal_or_a_bit_string_and_must_fit() {
        assert_eq!(kind_of("bit(8)", Some("5")), EditorKind::Bit { width: 8 });
        assert_eq!(kind_of("BIT", None), EditorKind::Bit { width: 1 });
        assert_eq!(bit_decimal("5", 8).as_deref(), Some("5"));
        assert_eq!(bit_decimal(" 255 ", 8).as_deref(), Some("255"));
        assert_eq!(bit_decimal("b'101'", 8).as_deref(), Some("5"));
        assert_eq!(bit_decimal("B'1111'", 8).as_deref(), Some("15"));
        assert_eq!(bit_decimal("0b11", 8).as_deref(), Some("3"));
        assert_eq!(bit_decimal("256", 8), None, "does not fit eight bits");
        assert_eq!(bit_decimal("b'100000000'", 8), None);
        assert_eq!(
            bit_decimal("18446744073709551615", 64).as_deref(),
            Some("18446744073709551615")
        );
        for bad in ["", "x", "-1", "1.5", "b'2'", "b''", "b'101", "0b"] {
            assert_eq!(bit_decimal(bad, 8), None, "{bad}");
        }
    }

    #[test]
    fn editors_are_chosen_by_type() {
        use TypeCategory as C;
        let k = |class, cat, ty: &str, labels: &[&str], v: Option<&str>| {
            let labels: Vec<String> = labels.iter().map(|s| s.to_string()).collect();
            editor_kind(EngineKind::Postgres, class, cat, ty, &labels, v)
        };
        assert_eq!(
            k(
                TypeClass::Other,
                C::Scalar(Scalar::Other),
                "mood",
                &["sad", "ok"],
                Some("ok")
            ),
            EditorKind::Enum(vec!["sad".into(), "ok".into()])
        );
        assert_eq!(
            k(TypeClass::Json, C::Scalar(Scalar::Json), "jsonb", &[], None),
            EditorKind::Json
        );
        assert_eq!(
            k(
                TypeClass::Bytea,
                C::Scalar(Scalar::Bytes),
                "bytea",
                &[],
                None
            ),
            EditorKind::Binary
        );
        assert_eq!(
            k(
                TypeClass::Other,
                C::Scalar(Scalar::Bytes),
                "BLOB",
                &[],
                Some("\\x00")
            ),
            EditorKind::Binary,
            "SQLite BLOB by affinity"
        );
        assert_eq!(
            k(
                TypeClass::Bytea,
                C::Scalar(Scalar::Bytes),
                "bytea",
                &[],
                Some("junk")
            ),
            EditorKind::Text,
            "text that is not hex stays editable as text"
        );
        assert_eq!(
            k(
                TypeClass::Bool,
                C::Scalar(Scalar::Bool),
                "boolean",
                &[],
                None
            ),
            EditorKind::Bool
        );
        assert_eq!(
            k(TypeClass::Other, C::Scalar(Scalar::Other), "xml", &[], None),
            EditorKind::Xml
        );
        assert_eq!(
            k(
                TypeClass::Array,
                C::Array(Scalar::Int),
                "integer[]",
                &[],
                Some("{1,2}")
            ),
            EditorKind::Array(Scalar::Int)
        );
        assert_eq!(
            k(
                TypeClass::Array,
                C::Array(Scalar::Int),
                "integer[]",
                &[],
                Some("{{1},{2}}")
            ),
            EditorKind::Text,
            "the list edits one dimension"
        );
        assert_eq!(
            k(
                TypeClass::Timestamp,
                C::Scalar(Scalar::TimestampTz),
                "timestamptz",
                &[],
                None
            ),
            EditorKind::Date { with_time: true }
        );
        assert_eq!(
            k(TypeClass::Text, C::Scalar(Scalar::Text), "text", &[], None),
            EditorKind::Text
        );
    }

    #[test]
    fn picking_a_date_keeps_the_time_and_zone() {
        assert_eq!(
            with_date("2024-01-05 10:30:00+02", "2025-12-31", true),
            "2025-12-31 10:30:00+02"
        );
        assert_eq!(with_date("", "2025-12-31", true), "2025-12-31 00:00:00");
        assert_eq!(with_date("2024-01-05", "2025-12-31", false), "2025-12-31");
        assert_eq!(with_date("garbage", "2025-12-31", false), "2025-12-31");
        assert_eq!(with_date("2024-01-0é", "2025-12-31", false), "2025-12-31");
    }

    #[test]
    fn the_json_path_follows_keys_indexes_and_quotes_odd_keys() {
        let t = r#"{"a": [1, {"b": true, "two words": 3}], "c": null}"#;
        let at = |needle: &str| json_path_at(t, t.find(needle).unwrap());
        assert_eq!(at("1,"), "$.a[0]");
        assert_eq!(at("true"), "$.a[1].b");
        assert_eq!(at("3}"), "$.a[1][\"two words\"]");
        assert_eq!(at("null"), "$.c");
        assert_eq!(json_path_at(t, 0), "$");
        assert_eq!(
            json_path_at("[[1,[2", 6),
            "$[0][1][0]",
            "invalid text still gets a path"
        );
    }

    #[test]
    fn xml_is_checked_and_pretty_printed() {
        let x = r#"<?xml version="1.0"?><a x="1>2"><b>hi</b><c/><d><!-- note --><e></e></d></a>"#;
        assert_eq!(xml_check(x), Ok(()));
        assert_eq!(
            xml_pretty(x).unwrap(),
            "<?xml version=\"1.0\"?>\n<a x=\"1>2\">\n  <b>hi</b>\n  <c/>\n  <d>\n    <!-- note -->\n    <e></e>\n  </d>\n</a>"
        );
        let err = xml_check("<a>\n  <b></c>\n</a>").unwrap_err();
        assert_eq!((err.line, err.column), (2, 6));
        assert!(err.message.contains("closes"), "{err}");
        assert!(xml_check("<a>").is_err());
        assert!(xml_check("<a/><b/>").unwrap_err().message.contains("root"));
        assert!(xml_check("text").is_err());
        assert!(xml_check("<a><!-- open").is_err());
    }

    #[test]
    fn binary_text_round_trips_and_images_are_recognised() {
        let png = b"\x89PNG\r\n\x1a\n\0\0";
        let text = bytes_text(png);
        assert_eq!(text, "\\x89504e470d0a1a0a0000");
        assert_eq!(bytes_of(&text).as_deref(), Some(&png[..]));
        assert_eq!(image_kind(png), Some(ImageKind::Png));
        assert_eq!(image_kind(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(ImageKind::Jpeg));
        assert_eq!(image_kind(b"GIF89a.."), Some(ImageKind::Gif));
        assert_eq!(image_kind(b"RIFF\0\0\0\0WEBPVP8 "), Some(ImageKind::Webp));
        assert_eq!(image_kind(b"RIFF\0\0\0\0WAVE"), None);
        assert_eq!(bytes_of("not hex"), None);
    }

    #[test]
    fn array_literals_quote_what_needs_it() {
        let items = vec![
            Some("plain".to_owned()),
            Some("two words".to_owned()),
            None,
            Some("NULL".to_owned()),
            Some(String::new()),
            Some(r#"q"b\s{,}"#.to_owned()),
        ];
        let lit = array_literal(&items);
        assert_eq!(lit, r#"{plain,"two words",NULL,"NULL","","q\"b\\s{,}"}"#);
        assert_eq!(array_elements(Scalar::Text, &lit), Some(items));
        assert_eq!(array_elements(Scalar::Int, "{{1,2},{3,4}}"), None, "nested");
        assert_eq!(
            array_elements(Scalar::Int, "[0:1]={1,2}"),
            None,
            "explicit bounds"
        );
        assert_eq!(array_literal(&[]), "{}");
    }

    mod props {
        use proptest::prelude::*;

        use super::*;

        proptest! {
            /// Any list of elements survives literal → parse.
            #[test]
            fn array_literals_round_trip(items in proptest::collection::vec(proptest::option::of(".*"), 0..8)) {
                let lit = array_literal(&items);
                prop_assert_eq!(array_elements(Scalar::Text, &lit), Some(items));
            }

            /// Bytes survive text → bytes.
            #[test]
            fn binary_text_round_trips(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
                prop_assert_eq!(bytes_of(&bytes_text(&bytes)), Some(bytes));
            }

            /// Arbitrary text and offsets never panic the JSON path or XML code.
            #[test]
            fn arbitrary_text_never_panics(text in ".*", offset in 0usize..64) {
                let _ = json_path_at(&text, offset);
                let _ = xml_pretty(&text);
            }
        }
    }

    #[test]
    fn duckdb_types_named_like_mysqls_are_not_edited_as_mysqls() {
        let kind = |engine, ty: &str| {
            let other = TypeCategory::Scalar(Scalar::Other);
            editor_kind(engine, TypeClass::Other, other, ty, &[], Some("0101"))
        };
        // MySQL's BIT editor writes a decimal, which would drop DuckDB's leading zeros.
        assert_eq!(kind(EngineKind::DuckDb, "BIT"), EditorKind::Text);
        assert_eq!(
            kind(EngineKind::MySql, "bit(4)"),
            EditorKind::Bit { width: 4 }
        );
        assert_eq!(
            kind(EngineKind::DuckDb, r"ENUM('b\c', 'x')"),
            EditorKind::Enum(vec![r"b\c".into(), "x".into()])
        );
    }

    #[test]
    fn a_nested_duckdb_type_has_an_editor_of_its_own() {
        let kind = |engine, ty: &str| {
            let other = TypeCategory::Scalar(Scalar::Other);
            editor_kind(engine, TypeClass::Other, other, ty, &[], None)
        };
        for t in ["INTEGER[]", "STRUCT(a INTEGER)", "MAP(VARCHAR, INTEGER)"] {
            assert_eq!(kind(EngineKind::DuckDb, t), EditorKind::Nested, "{t}");
        }
        assert_eq!(kind(EngineKind::DuckDb, "VARCHAR"), EditorKind::Text);
    }
}
