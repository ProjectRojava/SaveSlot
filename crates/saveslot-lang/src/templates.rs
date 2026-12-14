//! Live templates and postfix completion (Phase 15i, ED-12, ED-13).
//!
//! A template is an abbreviation that expands to a statement or expression with placeholders.
//! Expansion is pure: it returns the text and where the first placeholder is; the host inserts it
//! and moves the caret (the kit has no tab stops, spike S30, so there is one stop, not a chain).
//!
//! File format (`templates/*.toml` in the config folder):
//!
//! ```toml
//! [[template]]
//! abbreviation = "sel"
//! description = "SELECT … FROM"
//! context = ["statement"]          # statement, expression, ddl (default: statement)
//! body = "SELECT $COLUMNS$ FROM $TABLE$$END$"
//!
//! [template.variables.COLUMNS]
//! default = "*"                    # inserted as it is
//! [template.variables.TABLE]
//! placeholder = "table_name"       # inserted and selected as the stop
//! ```
//!
//! `expression` may be `date()`, `tableName()` (the first table the statement names) or
//! `columnsOf(VARIABLE)` (the columns of the table another variable names).

use std::collections::BTreeMap;
use std::ops::Range;

use crate::analysis::Analysis;
use crate::completion::{CompletionItem, CompletionKind};
use crate::layers::Layer;
use crate::scope::Resolved;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TemplateContext {
    /// Where a statement can start.
    Statement,
    /// Inside a statement, where an expression or clause can go.
    Expression,
    /// After `CREATE`, `ALTER` or `DROP`.
    Ddl,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Variable {
    pub expression: Option<String>,
    pub default: Option<String>,
    pub placeholder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    pub abbreviation: String,
    pub description: String,
    pub contexts: Vec<TemplateContext>,
    pub body: String,
    pub variables: BTreeMap<String, Variable>,
}

/// The templates of one or more layers, and what was wrong with their files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TemplateSet {
    templates: BTreeMap<String, Template>,
    pub problems: Vec<String>,
}

impl TemplateSet {
    pub fn iter(&self) -> impl Iterator<Item = &Template> {
        self.templates.values()
    }

    pub fn get(&self, abbreviation: &str) -> Option<&Template> {
        self.templates.get(abbreviation)
    }

    /// The shipped templates with the files of each layer laid over them, lowest first. What
    /// could not be read is in `problems`.
    pub fn from_layers(texts: &[&str]) -> TemplateSet {
        let (user, problems): (TemplateSet, _) = crate::layers::load_layers(texts);
        let mut set = TemplateSet::shipped();
        set.overlay(user);
        set.problems.extend(problems);
        set
    }

    /// The templates SaveSlot ships; the user's layer is laid over them by abbreviation.
    pub fn shipped() -> TemplateSet {
        TemplateSet::parse(SHIPPED).unwrap_or_default()
    }
}

impl Layer for TemplateSet {
    /// A template with a missing abbreviation or body is reported and left out; the rest load.
    fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table = text
            .parse()
            .map_err(|e| format!("templates were not used: {e}"))?;
        let mut set = TemplateSet::default();
        let Some(list) = table.get("template").and_then(|v| v.as_array()) else {
            return Ok(set);
        };
        for (n, item) in list.iter().enumerate() {
            match template(item) {
                Ok(t) => {
                    set.templates.insert(t.abbreviation.clone(), t);
                }
                Err(why) => set.problems.push(format!("template {}: {why}", n + 1)),
            }
        }
        Ok(set)
    }

    fn overlay(&mut self, upper: Self) {
        self.templates.extend(upper.templates);
        self.problems.extend(upper.problems);
    }
}

fn template(item: &toml::Value) -> Result<Template, String> {
    let t = item.as_table().ok_or("is not a table")?;
    let text = |k: &str| t.get(k).and_then(|v| v.as_str()).map(str::to_owned);
    let abbreviation = text("abbreviation")
        .filter(|a| !a.is_empty() && !a.contains(char::is_whitespace))
        .ok_or("needs an `abbreviation` without spaces")?;
    let body = text("body")
        .filter(|b| !b.is_empty())
        .ok_or_else(|| format!("`{abbreviation}` needs a `body`"))?;
    let mut contexts = Vec::new();
    match t.get("context") {
        None => contexts.push(TemplateContext::Statement),
        Some(v) => {
            for c in v.as_array().ok_or("`context` must be a list")? {
                contexts.push(match c.as_str() {
                    Some("statement") => TemplateContext::Statement,
                    Some("expression") => TemplateContext::Expression,
                    Some("ddl") => TemplateContext::Ddl,
                    _ => {
                        return Err(format!(
                            "`{abbreviation}`: context must be statement, expression or ddl"
                        ));
                    }
                });
            }
        }
    }
    let mut variables = BTreeMap::new();
    if let Some(vars) = t.get("variables").and_then(|v| v.as_table()) {
        for (name, spec) in vars {
            let s = spec
                .as_table()
                .ok_or_else(|| format!("`{abbreviation}`: variable {name} must be a table"))?;
            let get = |k: &str| s.get(k).and_then(|v| v.as_str()).map(str::to_owned);
            variables.insert(
                name.clone(),
                Variable {
                    expression: get("expression"),
                    default: get("default"),
                    placeholder: get("placeholder"),
                },
            );
        }
    }
    Ok(Template {
        abbreviation,
        description: text("description").unwrap_or_default(),
        contexts,
        body,
        variables,
    })
}

const SHIPPED: &str = r#"
[[template]]
abbreviation = "sel"
description = "SELECT … FROM table"
body = "SELECT $COLUMNS$ FROM $TABLE$"
[template.variables.COLUMNS]
default = "*"
[template.variables.TABLE]
placeholder = "table_name"

[[template]]
abbreviation = "selw"
description = "SELECT … FROM table WHERE …"
body = "SELECT $COLUMNS$ FROM $TABLE$ WHERE $CONDITION$"
[template.variables.COLUMNS]
default = "*"
[template.variables.TABLE]
placeholder = "table_name"
[template.variables.CONDITION]
placeholder = "condition"

[[template]]
abbreviation = "ins"
description = "INSERT INTO table (columns) VALUES (…)"
body = "INSERT INTO $TABLE$ ($COLUMNS$) VALUES ($VALUES$)"
[template.variables.TABLE]
placeholder = "table_name"
[template.variables.COLUMNS]
placeholder = "columns"
[template.variables.VALUES]
placeholder = "values"

[[template]]
abbreviation = "upd"
description = "UPDATE table SET … WHERE …"
body = "UPDATE $TABLE$ SET $ASSIGNMENT$ WHERE $CONDITION$"
[template.variables.TABLE]
placeholder = "table_name"
[template.variables.ASSIGNMENT]
placeholder = "column = value"
[template.variables.CONDITION]
placeholder = "condition"

[[template]]
abbreviation = "del"
description = "DELETE FROM table WHERE …"
body = "DELETE FROM $TABLE$ WHERE $CONDITION$"
[template.variables.TABLE]
placeholder = "table_name"
[template.variables.CONDITION]
placeholder = "condition"

[[template]]
abbreviation = "cte"
description = "WITH name AS (…) SELECT …"
body = "WITH $NAME$ AS (\n    $QUERY$\n)\nSELECT * FROM $NAME$"
[template.variables.NAME]
placeholder = "name"
[template.variables.QUERY]
placeholder = "SELECT 1"

[[template]]
abbreviation = "exists"
description = "EXISTS (SELECT 1 FROM … WHERE …)"
context = ["expression"]
body = "EXISTS (SELECT 1 FROM $TABLE$ WHERE $CONDITION$)"
[template.variables.TABLE]
placeholder = "table_name"
[template.variables.CONDITION]
placeholder = "condition"

[[template]]
abbreviation = "case"
description = "CASE WHEN … THEN … ELSE … END"
context = ["expression"]
body = "CASE WHEN $CONDITION$ THEN $THEN$ ELSE $ELSE$ END"
[template.variables.CONDITION]
placeholder = "condition"
[template.variables.THEN]
placeholder = "value"
[template.variables.ELSE]
default = "NULL"

[[template]]
abbreviation = "tx"
description = "BEGIN … ROLLBACK, to try something safely"
body = "BEGIN;\n$STATEMENT$;\nROLLBACK"
[template.variables.STATEMENT]
placeholder = "statement"
"#;

/// What to insert and where the caret goes (the first placeholder, else `$END$`, else the end).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expansion {
    pub text: String,
    /// The placeholders in order of appearance (first use of each), as ranges of `text`.
    pub placeholders: Vec<Range<usize>>,
    pub end: Option<usize>,
}

impl Expansion {
    pub fn caret(&self) -> usize {
        self.placeholders
            .first()
            .map(|p| p.start)
            .or(self.end)
            .unwrap_or(self.text.len())
    }
}

/// Splits a body into literal text and `$NAME$` markers.
fn pieces(body: &str) -> Vec<(bool, &str)> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes[j] == b'$' {
                if start < i {
                    out.push((false, &body[start..i]));
                }
                out.push((true, &body[i + 1..j]));
                i = j + 1;
                start = i;
                continue;
            }
        }
        i += 1;
    }
    if start < body.len() {
        out.push((false, &body[start..]));
    }
    out
}

/// The text of `template` for the caret at `offset` of `a`. `today` is `YYYY-MM-DD`.
pub fn expand(t: &Template, a: &Analysis, offset: usize, today: &str) -> Expansion {
    let mut values: BTreeMap<String, (String, bool)> = BTreeMap::new();
    // First pass: values that need no other variable.
    for (name, v) in &t.variables {
        if let Some(e) = &v.expression
            && let Some(val) = evaluate(e, a, offset, today, &BTreeMap::new())
        {
            values.insert(name.clone(), (val, false));
        } else if let Some(d) = &v.default {
            values.insert(name.clone(), (d.clone(), false));
        }
    }
    // Second: `columnsOf(X)` sees the first pass.
    for (name, v) in &t.variables {
        if let Some(e) = &v.expression
            && e.starts_with("columnsOf")
            && let Some(val) = evaluate(e, a, offset, today, &values)
        {
            values.insert(name.clone(), (val, false));
        }
    }
    let mut out = Expansion {
        text: String::new(),
        placeholders: Vec::new(),
        end: None,
    };
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for (is_var, s) in pieces(&t.body) {
        if !is_var {
            out.text.push_str(s);
        } else if s == "END" {
            out.end = Some(out.text.len());
        } else if let Some((v, _)) = values.get(s) {
            out.text.push_str(v);
        } else {
            let first = !seen.contains_key(s);
            let word = seen
                .entry(s.to_owned())
                .or_insert_with(|| {
                    t.variables
                        .get(s)
                        .and_then(|v| v.placeholder.clone())
                        .unwrap_or_else(|| s.to_lowercase())
                })
                .clone();
            // Only the first use of a placeholder is a stop; later uses repeat its text.
            if first {
                out.placeholders
                    .push(out.text.len()..out.text.len() + word.len());
            }
            out.text.push_str(&word);
        }
    }
    out
}

fn evaluate(
    e: &str,
    a: &Analysis,
    offset: usize,
    today: &str,
    values: &BTreeMap<String, (String, bool)>,
) -> Option<String> {
    let e = e.trim();
    match e {
        "date()" => return Some(today.to_owned()),
        "tableName()" => {
            let stmt = a.statement_at(offset)?;
            return a
                .references()
                .iter()
                .filter(|r| stmt.range.contains(&r.range.start))
                .find_map(|r| match &r.resolved {
                    Resolved::Object(id) => a
                        .snapshot()
                        .index()
                        .get(a.snapshot().database(), id)
                        .map(|o| o.meta.name.clone()),
                    _ => None,
                });
        }
        _ => {}
    }
    let arg = e.strip_prefix("columnsOf(")?.strip_suffix(')')?.trim();
    let table = values.get(arg)?.0.clone();
    let cols = relation_columns(a, &table)?;
    Some(cols.join(", "))
}

fn relation_columns(a: &Analysis, name: &str) -> Option<Vec<String>> {
    let snap = a.snapshot();
    let (schema, table) = match name.rsplit_once('.') {
        Some((s, t)) => (Some(s), t),
        None => (None, name),
    };
    let object = snap
        .database()
        .schemas
        .iter()
        .filter(|s| schema.is_none_or(|w| s.name.eq_ignore_ascii_case(w)))
        .flat_map(|s| s.objects.iter())
        .find(|o| o.meta.kind.is_relation() && o.meta.name.eq_ignore_ascii_case(table))?;
    let cols = crate::snapshot::columns_of(object)?;
    Some(
        cols.into_iter()
            .filter(|c| !c.hidden)
            .map(|c| c.name)
            .collect(),
    )
}

/// The kind of place `offset` is in, from the text of its statement before the word being typed.
pub fn context_at(a: &Analysis, offset: usize) -> (TemplateContext, Range<usize>) {
    let text = a.text();
    let offset = offset.min(text.len());
    let word_start = text[..offset]
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map_or(0, |i| {
            i + text[i..].chars().next().map_or(1, char::len_utf8)
        });
    let stmt_start = text[..word_start].rfind(';').map_or(0, |i| i + 1);
    let before = text[stmt_start..word_start].trim().to_ascii_lowercase();
    let ctx = if before.is_empty() {
        TemplateContext::Statement
    } else if ["create", "alter", "drop"]
        .iter()
        .any(|k| before.starts_with(k))
    {
        TemplateContext::Ddl
    } else {
        TemplateContext::Expression
    };
    (ctx, word_start..offset)
}

/// Templates whose abbreviation starts with what is being typed, in the right context.
pub fn template_completions(
    a: &Analysis,
    offset: usize,
    set: &TemplateSet,
    today: &str,
) -> Vec<CompletionItem> {
    let (ctx, word) = context_at(a, offset);
    let typed = a
        .text()
        .get(word.clone())
        .unwrap_or("")
        .to_ascii_lowercase();
    if typed.is_empty() {
        return Vec::new();
    }
    set.iter()
        .filter(|t| {
            t.contexts.contains(&ctx) && t.abbreviation.to_ascii_lowercase().starts_with(&typed)
        })
        .map(|t| {
            let e = expand(t, a, offset, today);
            CompletionItem {
                kind: CompletionKind::Snippet,
                label: t.abbreviation.clone(),
                detail: Some(t.description.clone()),
                documentation: Some(format!("```sql\n{}\n```", e.text)),
                caret: Some(e.caret()),
                insert_text: e.text,
                replace: word.clone(),
            }
        })
        .collect()
}

/// `receiver.sel`: items that rewrite what is before the dot. Offered only where the receiver
/// resolves: a relation for `sel` and `count`, a column of a visible source for `isnull` and
/// `cast`, a parenthesised query for `exists`.
pub fn postfix_completions(a: &Analysis, offset: usize) -> Vec<CompletionItem> {
    let text = a.text();
    let offset = offset.min(text.len());
    let word_start = text[..offset]
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map_or(0, |i| {
            i + text[i..].chars().next().map_or(1, char::len_utf8)
        });
    let typed = text[word_start..offset].to_ascii_lowercase();
    if !text[..word_start].ends_with('.') {
        return Vec::new();
    }
    let dot = word_start - 1;
    let receiver_start = receiver_start(&text[..dot]);
    let receiver = &text[receiver_start..dot];
    if receiver.is_empty() {
        return Vec::new();
    }
    let replace = receiver_start..offset;
    let mut out = Vec::new();
    let mut offer = |label: &str, detail: &str, insert: String, caret: Option<usize>| {
        if label.starts_with(&typed) {
            out.push(CompletionItem {
                kind: CompletionKind::Snippet,
                label: label.to_owned(),
                detail: Some(detail.to_owned()),
                documentation: None,
                insert_text: insert,
                replace: replace.clone(),
                caret,
            });
        }
    };
    let lower = receiver.to_ascii_lowercase();
    if lower.starts_with("(select") || lower.starts_with("(with") {
        offer(
            "exists",
            "wrap the query in EXISTS",
            format!("EXISTS {receiver}"),
            None,
        );
        return out;
    }
    if receiver.starts_with('(') {
        return out;
    }
    if relation_columns(a, receiver).is_some() {
        offer(
            "sel",
            "SELECT * FROM the table",
            format!("SELECT * FROM {receiver}"),
            None,
        );
        offer(
            "count",
            "count the rows of the table",
            format!("SELECT count(*) FROM {receiver}"),
            None,
        );
    }
    if is_column_of_visible_source(a, receiver, offset) {
        offer("isnull", "IS NULL", format!("{receiver} IS NULL"), None);
        let cast = format!("CAST({receiver} AS )");
        let caret = cast.len() - 1;
        offer("cast", "CAST(… AS type)", cast, Some(caret));
    }
    out
}

/// The start of the dotted name or parenthesised expression that ends `before`.
fn receiver_start(before: &str) -> usize {
    if before.ends_with(')') {
        let mut depth = 0i32;
        for (i, c) in before.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' => {
                    depth -= 1;
                    if depth == 0 {
                        return i;
                    }
                }
                _ => {}
            }
        }
        return before.len();
    }
    before
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '"'))
        .map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        })
}

fn is_column_of_visible_source(a: &Analysis, receiver: &str, offset: usize) -> bool {
    let parts: Vec<&str> = receiver.split('.').map(|p| p.trim_matches('"')).collect();
    let (qualifier, column) = match parts.as_slice() {
        [c] => (None, *c),
        [q, c] => (Some(*q), *c),
        _ => return false,
    };
    a.sources_at(offset).iter().any(|v| {
        qualifier.is_none_or(|q| {
            v.source
                .name
                .as_deref()
                .is_some_and(|n| n.eq_ignore_ascii_case(q))
        }) && v
            .source
            .columns
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(column))
    })
}
