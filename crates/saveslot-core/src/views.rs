//! Alternative presentations of grid rows (Phase 12f): transposed rows, an aligned plain-text
//! table, and value trees for JSON, arrays and composite values. Pure: the app hands in cell texts
//! and renders the result.
//!
//! JSON is read by a small parser of its own instead of `serde_json`, so numbers keep their exact
//! text (`serde_json` turns `12345678901234567890.5` into a float) and object keys keep the order
//! the server printed (`jsonb` sorts them, `json` keeps the input order).

use crate::value::{ArrayItem, Scalar, TypeCategory, Value, parse};

/// Rows become columns: the first column names the original columns, then one column per row
/// (headed `1`, `2`, … after `first_row`, 0-based).
pub fn transpose(
    headers: &[String],
    rows: &[Vec<Option<String>>],
    first_row: usize,
) -> (Vec<String>, Vec<Vec<Option<String>>>) {
    let mut out_headers = vec!["Column".to_owned()];
    out_headers.extend((0..rows.len()).map(|i| (first_row + i + 1).to_string()));
    let out_rows = headers
        .iter()
        .enumerate()
        .map(|(c, name)| {
            std::iter::once(Some(name.clone()))
                .chain(rows.iter().map(|r| r.get(c).cloned().flatten()))
                .collect()
        })
        .collect();
    (out_headers, out_rows)
}

/// How a NULL looks in the text view; the grid also shows NULL apart from an empty string.
pub const TEXT_NULL: &str = "NULL";

/// Cell text for one line: control characters (newlines, tabs) become visible symbols, and
/// anything longer than `max_width` characters is cut with `…`.
fn cell_line(cell: Option<&str>, max_width: usize) -> String {
    let text = cell.unwrap_or(TEXT_NULL);
    let mut out = String::new();
    for (n, ch) in text.chars().enumerate() {
        if n + 1 > max_width {
            out.pop();
            out.push('…');
            break;
        }
        out.push(match ch {
            '\n' => '↵',
            '\t' => '→',
            c if c.is_control() => '·',
            c => c,
        });
    }
    out
}

/// An aligned table in the style of `psql`: a header, a `-+-` rule and one line per row.
/// Columns are at most `max_width` characters (at least 1); `right_aligned` columns (numbers) pad
/// on the left. Widths count characters, so wide (East Asian) characters can misalign.
pub fn text_table(
    headers: &[String],
    right_aligned: &[bool],
    rows: &[Vec<Option<String>>],
    max_width: usize,
) -> String {
    let max_width = max_width.max(1);
    let header_cells: Vec<String> = headers
        .iter()
        .map(|h| cell_line(Some(h), max_width))
        .collect();
    let body: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            (0..headers.len())
                .map(|c| cell_line(r.get(c).and_then(|v| v.as_deref()), max_width))
                .collect()
        })
        .collect();
    let widths: Vec<usize> = (0..headers.len())
        .map(|c| {
            std::iter::once(&header_cells[c])
                .chain(body.iter().map(|r| &r[c]))
                .map(|s| s.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |cells: &[String], align: &dyn Fn(usize) -> bool| {
        let parts: Vec<String> = cells
            .iter()
            .zip(&widths)
            .enumerate()
            .map(|(c, (s, w))| {
                let pad = " ".repeat(w - s.chars().count());
                if align(c) {
                    format!("{pad}{s}")
                } else {
                    format!("{s}{pad}")
                }
            })
            .collect();
        format!(" {} ", parts.join(" | ")).trim_end().to_owned()
    };
    let mut out = line(&header_cells, &|_| false);
    out.push('\n');
    out.push_str(
        &widths
            .iter()
            .map(|w| "-".repeat(w + 2))
            .collect::<Vec<_>>()
            .join("+"),
    );
    for r in &body {
        out.push('\n');
        out.push_str(&line(r, &|c| {
            right_aligned.get(c).copied().unwrap_or(false)
        }));
    }
    out
}

/// What a tree node holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Row,
    Object,
    Array,
    Record,
    /// A leaf: its `value` is the text to show.
    Leaf,
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    /// Column name, object key, or 1-based position in an array or record.
    pub label: String,
    pub kind: NodeKind,
    /// The leaf's text; for containers a short summary (`{3}`, `[2]`, `(4)`).
    pub value: String,
    pub children: Vec<TreeNode>,
}

impl TreeNode {
    fn leaf(label: String, value: String) -> Self {
        Self {
            label,
            kind: NodeKind::Leaf,
            value,
            children: Vec::new(),
        }
    }

    fn null(label: String) -> Self {
        Self {
            label,
            kind: NodeKind::Null,
            value: TEXT_NULL.into(),
            children: Vec::new(),
        }
    }

    fn container(label: String, kind: NodeKind, children: Vec<TreeNode>) -> Self {
        let n = children.len();
        let value = match kind {
            NodeKind::Object => format!("{{{n}}}"),
            NodeKind::Array => format!("[{n}]"),
            _ => format!("({n})"),
        };
        Self {
            label,
            kind,
            value,
            children,
        }
    }
}

/// One row as a tree: a node per column, expanded into JSON, arrays and composite values.
pub fn row_tree(
    label: String,
    headers: &[String],
    categories: &[TypeCategory],
    row: &[Option<String>],
) -> TreeNode {
    let children = headers
        .iter()
        .enumerate()
        .map(|(c, h)| {
            let category = categories
                .get(c)
                .copied()
                .unwrap_or(TypeCategory::Scalar(Scalar::Other));
            value_tree(h.clone(), category, row.get(c).and_then(|v| v.as_deref()))
        })
        .collect();
    TreeNode::container(label, NodeKind::Row, children)
}

/// One cell as a tree node. JSON becomes objects and arrays, SQL arrays their elements (nested
/// for several dimensions), and values of unknown types written as `(…)` (composite types) their
/// fields by position. Anything else, or text that does not parse, is a leaf.
pub fn value_tree(label: String, category: TypeCategory, cell: Option<&str>) -> TreeNode {
    let Some(text) = cell else {
        return TreeNode::null(label);
    };
    match (category, parse(category, text)) {
        (_, Value::Json(j)) => {
            json_tree(label.clone(), j).unwrap_or_else(|| TreeNode::leaf(label, text.to_owned()))
        }
        (TypeCategory::Array(element), Value::Array(a)) => {
            TreeNode::container(label, NodeKind::Array, array_nodes(element, &a.items))
        }
        (TypeCategory::Scalar(Scalar::Other), _) => match record_fields(text) {
            Some(fields) => {
                let children = fields
                    .into_iter()
                    .enumerate()
                    .map(|(i, f)| match f {
                        Some(f) => TreeNode::leaf((i + 1).to_string(), f),
                        None => TreeNode::null((i + 1).to_string()),
                    })
                    .collect();
                TreeNode::container(label, NodeKind::Record, children)
            }
            None => TreeNode::leaf(label, text.to_owned()),
        },
        _ => TreeNode::leaf(label, text.to_owned()),
    }
}

fn array_nodes(element: Scalar, items: &[ArrayItem<'_>]) -> Vec<TreeNode> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let label = (i + 1).to_string();
            match item {
                ArrayItem::Null => TreeNode::null(label),
                ArrayItem::Text(t) => {
                    // Elements can themselves be JSON (`jsonb[]`).
                    value_tree(label, TypeCategory::Scalar(element), Some(t))
                }
                ArrayItem::Nested(inner) => {
                    TreeNode::container(label, NodeKind::Array, array_nodes(element, inner))
                }
            }
        })
        .collect()
}

/// The fields of a PostgreSQL record literal `(a,"b c",,"x""y")`: an empty unquoted field is
/// NULL, `""` an empty string; quoted fields double `"` and escape with `\`. `None` if `text` is
/// not one.
pub fn record_fields(text: &str) -> Option<Vec<Option<String>>> {
    let body = text.strip_prefix('(')?.strip_suffix(')')?;
    let mut fields = Vec::new();
    let mut field = String::new();
    // Quoted or non-empty: an empty unquoted field is NULL.
    let mut present = false;
    let mut quoted = false;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => {
                quoted = !quoted;
                present = true;
            }
            '\\' => {
                field.push(chars.next()?);
                present = true;
            }
            ',' if !quoted => {
                fields.push(present.then(|| std::mem::take(&mut field)));
                present = false;
            }
            c => {
                field.push(c);
                present = true;
            }
        }
    }
    if quoted {
        return None;
    }
    fields.push(present.then_some(field));
    Some(fields)
}

/// `text` as a JSON tree, or `None` if it is not valid JSON.
pub fn json_tree(label: String, text: &str) -> Option<TreeNode> {
    let mut p = JsonParser {
        s: text.as_bytes(),
        text,
        at: 0,
        depth: 0,
    };
    let node = p.value(label)?;
    p.ws();
    (p.at == p.s.len()).then_some(node)
}

/// Nesting deeper than this is shown as text rather than recursed into.
const MAX_DEPTH: usize = 128;

struct JsonParser<'a> {
    s: &'a [u8],
    text: &'a str,
    at: usize,
    depth: usize,
}

impl JsonParser<'_> {
    fn ws(&mut self) {
        while self
            .s
            .get(self.at)
            .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.at += 1;
        }
    }

    fn eat(&mut self, b: u8) -> bool {
        self.ws();
        if self.s.get(self.at) == Some(&b) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn value(&mut self, label: String) -> Option<TreeNode> {
        self.ws();
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return None;
        }
        let node =
            match self.s.get(self.at)? {
                b'{' => {
                    self.at += 1;
                    let mut children = Vec::new();
                    if !self.eat(b'}') {
                        loop {
                            self.ws();
                            let key = self.string()?;
                            if !self.eat(b':') {
                                return None;
                            }
                            children.push(self.value(key)?);
                            if self.eat(b'}') {
                                break;
                            }
                            if !self.eat(b',') {
                                return None;
                            }
                        }
                    }
                    TreeNode::container(label, NodeKind::Object, children)
                }
                b'[' => {
                    self.at += 1;
                    let mut children = Vec::new();
                    if !self.eat(b']') {
                        loop {
                            children.push(self.value((children.len() + 1).to_string())?);
                            if self.eat(b']') {
                                break;
                            }
                            if !self.eat(b',') {
                                return None;
                            }
                        }
                    }
                    TreeNode::container(label, NodeKind::Array, children)
                }
                b'"' => {
                    let s = self.string()?;
                    TreeNode::leaf(label, format!("\"{s}\""))
                }
                _ => {
                    // A number, true, false or null: kept as written.
                    let start = self.at;
                    while self.s.get(self.at).is_some_and(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'.')
                    }) {
                        self.at += 1;
                    }
                    let word = self.text.get(start..self.at)?;
                    match word {
                        "null" => TreeNode::null(label),
                        "true" | "false" => TreeNode::leaf(label, word.to_owned()),
                        w if is_json_number(w) => TreeNode::leaf(label, w.to_owned()),
                        _ => return None,
                    }
                }
            };
        self.depth -= 1;
        Some(node)
    }

    /// A string at the cursor, unescaped.
    fn string(&mut self) -> Option<String> {
        if self.s.get(self.at) != Some(&b'"') {
            return None;
        }
        self.at += 1;
        let mut out = String::new();
        loop {
            let rest = self.text.get(self.at..)?;
            let ch = rest.chars().next()?;
            self.at += ch.len_utf8();
            match ch {
                '"' => return Some(out),
                '\\' => {
                    let esc = *self.s.get(self.at)?;
                    self.at += 1;
                    out.push(match esc {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.unicode_escape()?,
                        _ => return None,
                    });
                }
                c => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let h = self.text.get(self.at..self.at + 4)?;
        self.at += 4;
        u32::from_str_radix(h, 16).ok()
    }

    /// After `\u`: one code point, joining a surrogate pair. A lone surrogate becomes U+FFFD.
    fn unicode_escape(&mut self) -> Option<char> {
        let hi = self.hex4()?;
        if (0xD800..0xDC00).contains(&hi) && self.text.get(self.at..self.at + 2) == Some("\\u") {
            let save = self.at;
            self.at += 2;
            let lo = self.hex4()?;
            if (0xDC00..0xE000).contains(&lo) {
                return char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00));
            }
            self.at = save;
        }
        Some(char::from_u32(hi).unwrap_or('\u{FFFD}'))
    }
}

/// `-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?`
fn is_json_number(w: &str) -> bool {
    let w = w.strip_prefix('-').unwrap_or(w);
    let (mantissa, exp) = match w.find(['e', 'E']) {
        Some(i) => (&w[..i], Some(&w[i + 1..])),
        None => (w, None),
    };
    let (int, frac) = match mantissa.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (mantissa, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits(int)
        && (int == "0" || !int.starts_with('0'))
        && frac.is_none_or(digits)
        && exp.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[Option<&str>]) -> Vec<Option<String>> {
        v.iter().map(|c| c.map(str::to_owned)).collect()
    }

    #[test]
    fn transposing_turns_rows_into_numbered_columns() {
        let (h, rows) = transpose(
            &["id".into(), "name".into()],
            &[s(&[Some("1"), Some("Ada")]), s(&[Some("2"), None])],
            10,
        );
        assert_eq!(h, ["Column", "11", "12"]);
        assert_eq!(rows[0], s(&[Some("id"), Some("1"), Some("2")]));
        assert_eq!(rows[1], s(&[Some("name"), Some("Ada"), None]));
    }

    #[test]
    fn the_text_table_aligns_numbers_cuts_long_values_and_shows_nulls() {
        let t = text_table(
            &["id".into(), "note".into()],
            &[true, false],
            &[
                s(&[Some("7"), Some("line one\nline two")]),
                s(&[Some("12345"), None]),
            ],
            10,
        );
        assert_eq!(
            t,
            " id    | note\n-------+------------\n     7 | line one↵…\n 12345 | NULL"
        );
    }

    #[test]
    fn json_trees_keep_key_order_and_exact_numbers() {
        let t = json_tree(
            "doc".into(),
            r#"{"b": 12345678901234567890.5, "a": [true, null, "x\u00e9\ud83d\ude00"], "e": {}}"#,
        )
        .unwrap();
        let labels: Vec<&str> = t.children.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["b", "a", "e"]);
        assert_eq!(t.children[0].value, "12345678901234567890.5");
        assert_eq!(t.children[1].value, "[3]");
        assert_eq!(t.children[1].children[1].kind, NodeKind::Null);
        assert_eq!(t.children[1].children[2].value, "\"xé😀\"");
        assert_eq!(t.children[2].value, "{0}");
        for bad in ["{", "[1,]", "01", "{\"a\" 1}", "nul", "\"\\x\"", "1 2"] {
            assert_eq!(json_tree("x".into(), bad), None, "{bad}");
        }
        let deep = "[".repeat(1000) + &"]".repeat(1000);
        assert_eq!(json_tree("x".into(), &deep), None, "too deep is text");
    }

    #[test]
    fn arrays_records_and_json_cells_become_nodes() {
        let arr = value_tree(
            "a".into(),
            TypeCategory::Array(Scalar::Int),
            Some("{{1,2},{NULL,4}}"),
        );
        assert_eq!(arr.value, "[2]");
        assert_eq!(arr.children[1].children[0].kind, NodeKind::Null);
        assert_eq!(arr.children[1].children[1].value, "4");
        let rec = value_tree(
            "r".into(),
            TypeCategory::Scalar(Scalar::Other),
            Some(r#"(1,"a b",,"","x""y","q\\z")"#),
        );
        let fields: Vec<(NodeKind, &str)> = rec
            .children
            .iter()
            .map(|c| (c.kind, c.value.as_str()))
            .collect();
        assert_eq!(
            fields,
            [
                (NodeKind::Leaf, "1"),
                (NodeKind::Leaf, "a b"),
                (NodeKind::Null, "NULL"),
                (NodeKind::Leaf, ""),
                (NodeKind::Leaf, "x\"y"),
                (NodeKind::Leaf, "q\\z"),
            ]
        );
        assert_eq!(record_fields("(,)"), Some(vec![None, None]));
        let json = value_tree(
            "j".into(),
            TypeCategory::Scalar(Scalar::Json),
            Some(r#"{"k": 1}"#),
        );
        assert_eq!(json.children[0].label, "k");
        let text = value_tree(
            "t".into(),
            TypeCategory::Scalar(Scalar::Text),
            Some("(not a record)"),
        );
        assert_eq!(
            text.kind,
            NodeKind::Leaf,
            "only unknown types are read as records"
        );
    }

    mod props {
        use proptest::prelude::*;

        use super::*;

        fn json() -> impl Strategy<Value = serde_json::Value> {
            let leaf = prop_oneof![
                Just(serde_json::Value::Null),
                any::<bool>().prop_map(serde_json::Value::from),
                any::<i64>().prop_map(serde_json::Value::from),
                any::<f64>()
                    .prop_filter("finite", |f| f.is_finite())
                    .prop_map(serde_json::Value::from),
                ".*".prop_map(serde_json::Value::from),
            ];
            leaf.prop_recursive(4, 32, 6, |inner| {
                prop_oneof![
                    proptest::collection::vec(inner.clone(), 0..6)
                        .prop_map(serde_json::Value::from),
                    proptest::collection::btree_map(".*", inner, 0..6)
                        .prop_map(|m| serde_json::Value::Object(m.into_iter().collect())),
                ]
            })
        }

        proptest! {
            /// Every document `serde_json` writes parses, with the same top-level size; strings
            /// come back unescaped.
            #[test]
            fn json_written_by_serde_parses(v in json(), pretty in any::<bool>()) {
                let text = if pretty {
                    serde_json::to_string_pretty(&v).unwrap()
                } else {
                    serde_json::to_string(&v).unwrap()
                };
                let t = json_tree("x".into(), &text);
                prop_assert!(t.is_some(), "{}", text);
                let t = t.unwrap();
                match &v {
                    serde_json::Value::Array(a) => prop_assert_eq!(t.children.len(), a.len()),
                    serde_json::Value::Object(o) => prop_assert_eq!(t.children.len(), o.len()),
                    serde_json::Value::String(s) => prop_assert_eq!(t.value, format!("\"{s}\"")),
                    _ => {}
                }
            }

            /// Arbitrary text never panics the JSON, record or text-table code.
            #[test]
            fn arbitrary_text_never_panics(text in ".*", width in 0usize..20) {
                let _ = json_tree("x".into(), &text);
                let _ = record_fields(&text);
                let _ = text_table(std::slice::from_ref(&text), &[false], &[vec![Some(text.clone())]], width);
            }
        }
    }
}
