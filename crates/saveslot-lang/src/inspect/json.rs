//! JSON and JSONPath written inside string literals (Phase 15f).
//!
//! A literal is only checked when the analysis knows what it is: a cast to `json`/`jsonb`/
//! `jsonpath`, a value for a `json` column, an operand of a JSON operator, or an argument of a
//! JSON function. The text alone never decides, so an ordinary string that happens to start with
//! `{` is left alone.

use std::ops::Range;

use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode};

use super::util::{is_string_literal, range};
use super::{Check, Finding, Inspection};
use crate::classify::operator_of;
use crate::json::{self, JsonSpan};
use crate::jsonpath::{self, PathSpan};
use crate::literal::{Unescaped, unescape};
use crate::scope::Resolved;
use crate::ty::Ty;
use crate::{Analysis, Severity};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Json,
    Path,
}

/// Functions whose argument at the given index is a JSON document.
const JSON_ARGS: &[(&str, usize)] = &[
    ("json_array_elements", 0),
    ("jsonb_array_elements", 0),
    ("json_array_elements_text", 0),
    ("jsonb_array_elements_text", 0),
    ("json_array_length", 0),
    ("jsonb_array_length", 0),
    ("json_each", 0),
    ("jsonb_each", 0),
    ("json_each_text", 0),
    ("jsonb_each_text", 0),
    ("json_object_keys", 0),
    ("jsonb_object_keys", 0),
    ("json_typeof", 0),
    ("jsonb_typeof", 0),
    ("json_strip_nulls", 0),
    ("jsonb_strip_nulls", 0),
    ("jsonb_pretty", 0),
    ("json_extract_path", 0),
    ("jsonb_extract_path", 0),
    ("json_extract_path_text", 0),
    ("jsonb_extract_path_text", 0),
    ("jsonb_set", 0),
    ("jsonb_set_lax", 0),
    ("jsonb_insert", 0),
    ("jsonb_populate_record", 1),
    ("jsonb_populate_recordset", 1),
    ("json_populate_record", 1),
    ("json_populate_recordset", 1),
    ("jsonb_to_record", 0),
    ("json_to_record", 0),
    ("jsonb_to_recordset", 0),
    ("json_to_recordset", 0),
];

/// `jsonb_path_*`: the document is argument 0 and the path argument 1.
fn is_path_function(name: &str) -> bool {
    name.strip_prefix("jsonb_path_").is_some_and(|rest| {
        matches!(
            rest,
            "exists"
                | "match"
                | "query"
                | "query_array"
                | "query_first"
                | "exists_tz"
                | "match_tz"
                | "query_tz"
                | "query_array_tz"
                | "query_first_tz"
        )
    })
}

fn type_name_kind(n: &SyntaxNode) -> Option<Kind> {
    let name = n
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == SyntaxKind::WORD)?
        .text()
        .to_ascii_lowercase();
    match name.as_str() {
        "json" | "jsonb" => Some(Kind::Json),
        "jsonpath" => Some(Kind::Path),
        _ => None,
    }
}

fn function_name(call: &SyntaxNode) -> Option<String> {
    let name = call
        .children()
        .find(|c| c.kind() == SyntaxKind::COLUMN_REF)?;
    name.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == SyntaxKind::WORD)
        .last()
        .map(|t| t.text().to_ascii_lowercase())
}

/// What the literal `lit` is, when the analysis can tell.
fn kind_of(a: &Analysis, lit: &SyntaxNode) -> Option<Kind> {
    let parent = lit.parent()?;
    match parent.kind() {
        SyntaxKind::TYPE_CAST => parent
            .children()
            .find(|c| c.kind() == SyntaxKind::TYPE_NAME)
            .and_then(|t| type_name_kind(&t)),
        SyntaxKind::CAST_EXPR => parent
            .children()
            .find(|c| c.kind() == SyntaxKind::TYPE_NAME)
            .and_then(|t| type_name_kind(&t)),
        SyntaxKind::BIN_EXPR => {
            let mut sides = parent.children();
            let (left, right) = (sides.next()?, sides.next()?);
            let op = operator_of(&parent)?;
            let literal_is_right = range(&right) == range(lit);
            let other = if literal_is_right { &left } else { &right };
            let json_other = a.type_of(range(other)) == Ty::Json;
            match op.as_str() {
                "@?" | "@@" if literal_is_right && json_other => Some(Kind::Path),
                // A document compared with, or contained in, a literal.
                "=" | "<>" | "!=" | "@>" | "<@" | "?" | "||" if json_other => Some(Kind::Json),
                _ => None,
            }
        }
        SyntaxKind::ARG => {
            let call = parent
                .ancestors()
                .find(|n| n.kind() == SyntaxKind::FUNC_CALL)?;
            let name = function_name(&call)?;
            let list = parent.parent()?;
            let index = list.children().position(|c| range(&c) == range(&parent))?;
            if is_path_function(&name) {
                return match index {
                    0 => Some(Kind::Json),
                    1 => Some(Kind::Path),
                    _ => None,
                };
            }
            JSON_ARGS
                .iter()
                .any(|(f, i)| *f == name && *i == index)
                .then_some(Kind::Json)
        }
        SyntaxKind::SET_ITEM => {
            let column = parent.children().next()?;
            (range(&column) != range(lit) && a.type_of(range(&column)) == Ty::Json)
                .then_some(Kind::Json)
        }
        SyntaxKind::VALUES_ROW => values_kind(a, &parent, lit),
        _ => None,
    }
}

/// `INSERT INTO t (a, doc) VALUES (…, '{…}')`: the column at the literal's position.
fn values_kind(a: &Analysis, row: &SyntaxNode, lit: &SyntaxNode) -> Option<Kind> {
    let position = row.children().position(|c| range(&c) == range(lit))?;
    let insert = row
        .ancestors()
        .find(|n| n.kind() == SyntaxKind::INSERT_STMT)?;
    let list = insert
        .children()
        .find(|c| c.kind() == SyntaxKind::COLUMN_LIST)?;
    let word = list
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
        .nth(position)?;
    let at = usize::from(word.text_range().start())..usize::from(word.text_range().end());
    let resolved = &a.references().iter().find(|r| r.range == at)?.resolved;
    // The target of an INSERT is in scope twice, so its columns read as ambiguous with themselves.
    let all_json = |c: &Resolved| matches!(c, Resolved::Column { ty: Ty::Json, .. });
    match resolved {
        Resolved::Ambiguous(candidates) => candidates.iter().all(all_json).then_some(Kind::Json),
        one => all_json(one).then_some(Kind::Json),
    }
}

/// One literal that is JSON or a path, with its text and the way back to the file.
pub(crate) struct Found {
    pub kind: Kind,
    pub value: Unescaped,
}

/// Every JSON and JSONPath literal of `node`, in the order they were written.
pub(crate) fn literals(a: &Analysis, node: &SyntaxNode) -> Vec<Found> {
    let mut out = Vec::new();
    for lit in node
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::LITERAL && is_string_literal(n))
    {
        let Some(kind) = kind_of(a, &lit) else {
            continue;
        };
        // JSONPath exists on PostgreSQL only; elsewhere the text is just a string.
        if kind == Kind::Path && a.dialect() != Dialect::Postgres {
            continue;
        }
        let r = range(&lit);
        let Some(raw) = a.text().get(r.clone()) else {
            continue;
        };
        let Some(value) = unescape(raw, r.start) else {
            continue;
        };
        out.push(Found { kind, value });
    }
    out
}

pub(crate) fn file_range(found: &Found, r: Range<usize>) -> Range<usize> {
    found.value.range(r)
}

pub(crate) struct JsonSyntax;

impl Inspection for JsonSyntax {
    fn id(&self) -> &'static str {
        "json-syntax"
    }
    fn title(&self) -> &'static str {
        "Malformed JSON in a string"
    }
    fn description(&self) -> &'static str {
        "A string that is cast to json or jsonb, stored in a json column or passed to a JSON function is not valid JSON, so the server will reject it. The underline is where the text stops being JSON."
    }
    fn default_severity(&self) -> Severity {
        Severity::Error
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        for f in literals(c.analysis, &c.node)
            .iter()
            .filter(|f| f.kind == Kind::Json)
        {
            if let Err(e) = json::validate(&f.value.text) {
                out.push(Finding::new(
                    self.id(),
                    file_range(f, e.range),
                    e.message,
                    self.default_severity(),
                ));
            }
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            r#"SELECT '{"a": }'::jsonb"#,
            "SELECT CAST('[1,' AS json)",
            "UPDATE events SET payload = '{a: 1}' WHERE id = 1",
            "INSERT INTO events (id, payload) VALUES (1, '{\"a\" 1}')",
            "SELECT jsonb_array_length('[1 2]')",
            "SELECT * FROM events WHERE payload = '{\"a\":'",
            r#"SELECT E'{\"a\": }'::jsonb"#,
            "SELECT $j${\"a\": 1,}$j$::jsonb",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            r#"SELECT '{"a": 1}'::jsonb"#,
            "SELECT '{not json' || 'x'",
            "SELECT * FROM users WHERE name = '{'",
            "UPDATE events SET payload = '[1, 2]' WHERE id = 1",
            "INSERT INTO events (id, payload) VALUES (1, '{}')",
            "SELECT jsonb_array_length('[]')",
            "INSERT INTO users (id, name) VALUES (1, '{broken')",
            r#"SELECT E'{\"a\": 1}'::jsonb"#,
            "SELECT '{\"a\": }'::text",
        ]
    }
}

pub(crate) struct JsonPathSyntax;

impl Inspection for JsonPathSyntax {
    fn id(&self) -> &'static str {
        "jsonpath-syntax"
    }
    fn title(&self) -> &'static str {
        "Malformed JSONPath in a string"
    }
    fn description(&self) -> &'static str {
        "A string used as a jsonpath (a cast to jsonpath, the right side of @? or @@, or the path argument of jsonb_path_* functions) is not valid, so the server will reject it. PostgreSQL only."
    }
    fn default_severity(&self) -> Severity {
        Severity::Error
    }
    fn applies_to(&self, dialect: Dialect) -> bool {
        dialect == Dialect::Postgres
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        for f in literals(c.analysis, &c.node)
            .iter()
            .filter(|f| f.kind == Kind::Path)
        {
            if let Err(e) = jsonpath::validate(&f.value.text) {
                out.push(Finding::new(
                    self.id(),
                    file_range(f, e.range),
                    e.message,
                    self.default_severity(),
                ));
            }
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT jsonb_path_query(payload, '$.a[') FROM events",
            "SELECT '$.a.'::jsonpath",
            "SELECT * FROM events WHERE payload @? '$.a ? (@ > )'",
            "SELECT * FROM events WHERE payload @@ '$.a >'",
            "SELECT jsonb_path_exists(payload, '$.a.foo()') FROM events",
            "SELECT jsonb_path_match('{}', 'a.b')",
            "SELECT CAST('$ ? (@.a like_regex x)' AS jsonpath)",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT jsonb_path_query(payload, '$.a[*]') FROM events",
            "SELECT '$.a'::jsonpath",
            "SELECT * FROM events WHERE payload @? '$.a ? (@ > 1)'",
            "SELECT * FROM events WHERE payload @@ '$.a > 1'",
            "SELECT '$.a[' || 'x'",
            "SELECT * FROM users WHERE name = '$.a['",
            "SELECT jsonb_path_exists(payload, '$.a.size()') FROM events",
        ]
    }
}

/// The spans of every JSON and JSONPath literal, for highlighting.
pub(crate) fn spans(a: &Analysis) -> Vec<(Range<usize>, SpanKind)> {
    let mut out = Vec::new();
    // Nothing is coloured next to a syntax error: the tree may not mean what it looks like.
    if !a.syntax_errors().is_empty() {
        return out;
    }
    for f in literals(a, &a.syntax()) {
        match f.kind {
            Kind::Json => {
                for (r, s) in json::parse(&f.value.text).0 {
                    let kind = match s {
                        JsonSpan::Key => SpanKind::Key,
                        JsonSpan::String => SpanKind::String,
                        JsonSpan::Number => SpanKind::Number,
                        JsonSpan::Literal => SpanKind::Keyword,
                    };
                    out.push((f.value.range(r), kind));
                }
            }
            Kind::Path => {
                for (r, s) in jsonpath::parse(&f.value.text).0 {
                    let kind = match s {
                        PathSpan::Keyword => SpanKind::Keyword,
                        PathSpan::Variable => SpanKind::Variable,
                        PathSpan::Key => SpanKind::Key,
                        PathSpan::Method => SpanKind::Method,
                        PathSpan::String => SpanKind::String,
                        PathSpan::Number => SpanKind::Number,
                    };
                    out.push((f.value.range(r), kind));
                }
            }
        }
    }
    out.sort_by_key(|(r, _)| (r.start, r.end));
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanKind {
    Key,
    String,
    Number,
    Keyword,
    Variable,
    Method,
}
