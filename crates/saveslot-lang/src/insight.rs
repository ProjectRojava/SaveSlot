//! What the editor shows about names (Phase 11h): diagnostics, semantic tokens, go to declaration
//! and hover, as plain data computed from an [`Analysis`]. Rendering is the host's job.
//!
//! Only [`Resolved::NotFound`] and [`Resolved::Ambiguous`] are reported: a name the model could
//! not decide (`Unknown`: unloaded columns, schemas not read yet, tables the script creates) is
//! never a diagnostic.

use std::ops::Range;

use saveslot_model::{Body, ObjectId, ObjectKind};
use saveslot_sql::{TokenKind, is_name};

use crate::analysis::Analysis;
use crate::cursor::{Tok, significant_tokens};
use crate::names::{Folding, Name};
use crate::scope::{ColumnOwner, RefKind, Reference, Resolved, Source};
use crate::ty::Ty;
use crate::walk::column_resolved;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    /// Style and redundancy: shown as a hint, never as a problem that blocks anything.
    WeakWarning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub range: Range<usize>,
    pub severity: Severity,
    /// Stable id: `syntax`, `unknown-relation`, `unknown-column`, `ambiguous-column`.
    pub code: &'static str,
    pub message: String,
}

/// Syntax errors, then unresolved and ambiguous names, each once, in text order within its group.
/// A name next to a syntax error is not reported: the text is still being typed.
pub fn diagnostics(a: &Analysis) -> Vec<Diagnostic> {
    let mut out: Vec<Diagnostic> = a
        .syntax_errors()
        .iter()
        .map(|e| Diagnostic {
            range: visible(a.text(), e.range.clone()),
            severity: Severity::Error,
            code: "syntax",
            message: sentence(&e.message),
        })
        .collect();
    let syntax: Vec<Range<usize>> = a.syntax_errors().iter().map(|e| e.range.clone()).collect();
    for r in a.references() {
        // Text with a syntax error is still being typed: the names after it may simply not be
        // written yet, so the statement's names are left alone until it parses.
        let statement = a.statement_at(r.range.start).map(|s| s.range.clone());
        if syntax.iter().any(|e| {
            let touches = |x: &Range<usize>| e.start <= x.end && e.end >= x.start;
            touches(&r.range) || statement.as_ref().is_some_and(touches)
        }) {
            continue;
        }
        // `SELECT u.email` before the `FROM` is typed: nothing to look in yet.
        if r.kind == RefKind::Column && a.sources_at(r.range.start).is_empty() {
            continue;
        }
        let written = a.text().get(r.range.clone()).unwrap_or("");
        let (code, message) = match (&r.resolved, r.kind) {
            (Resolved::NotFound, RefKind::Relation) => {
                ("unknown-relation", unknown_relation(a, r, written))
            }
            (Resolved::NotFound, RefKind::Column) => {
                ("unknown-column", unknown_column(a, r, written))
            }
            (Resolved::Ambiguous(c), _) => ("ambiguous-column", ambiguous(a, r, c, written)),
            _ => continue,
        };
        out.push(Diagnostic {
            range: r.range.clone(),
            severity: Severity::Error,
            code,
            message,
        });
    }
    out
}

fn sentence(message: &str) -> String {
    let mut chars = message.chars();
    match chars.next() {
        Some(c) => {
            let text = format!("{}{}", c.to_uppercase(), chars.as_str());
            if text.ends_with('.') {
                text
            } else {
                format!("{text}.")
            }
        }
        None => String::new(),
    }
}

/// An empty range (the text ended too soon) is widened to the character before it.
fn visible(text: &str, range: Range<usize>) -> Range<usize> {
    if !range.is_empty() {
        return range;
    }
    let start = (0..range.start)
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    start..range.start
}

fn unknown_relation(a: &Analysis, r: &Reference, written: &str) -> String {
    if written.contains('.') {
        return format!("Table or view {written} does not exist.");
    }
    let path = a
        .statement_at(r.range.start)
        .map(|s| s.search_path.join(", "))
        .filter(|p| !p.is_empty());
    match path {
        Some(p) => format!("Table or view {written} does not exist in the search path ({p})."),
        None => format!("Table or view {written} does not exist."),
    }
}

fn unknown_column(a: &Analysis, r: &Reference, written: &str) -> String {
    let mut names: Vec<String> = a
        .sources_at(r.range.start)
        .iter()
        .filter_map(|v| v.source.name.clone())
        .collect();
    names.dedup();
    if names.is_empty() {
        format!("Column {written} does not exist.")
    } else {
        format!("Column {written} does not exist in {}.", names.join(", "))
    }
}

fn ambiguous(a: &Analysis, r: &Reference, candidates: &[Resolved], written: &str) -> String {
    // The candidates come in the order of the sources, so each one is looked for after the last:
    // both sides of a self-join have the same owner and differ only in their alias.
    let sources = a.sources_at(r.range.start);
    let mut sources = sources.iter().map(|v| v.source);
    let owners: Vec<String> = candidates
        .iter()
        .filter_map(|candidate| {
            sources
                .find(|s| offers(a, s, candidate))
                .and_then(|s| s.name.clone())
                // Not a column of a `FROM` item.
                .or_else(|| owner_name(a, candidate))
        })
        .collect();
    match owners.as_slice() {
        [] => format!("Column {written} is ambiguous. Qualify it with a table name."),
        [first, ..] => format!(
            "Column {written} is ambiguous: it exists in {}. Qualify it, for example {first}.{written}.",
            owners.join(" and ")
        ),
    }
}

/// Whether a bare name can mean this column of the source; one merged by `USING` cannot.
fn offers(a: &Analysis, source: &Source, column: &Resolved) -> bool {
    source.columns.iter().any(|c| {
        column_resolved(&source.kind, source.name.clone(), c) == *column
            && !source.merged.contains(&a.folding().model_key(&c.name))
    })
}

fn owner_name(a: &Analysis, resolved: &Resolved) -> Option<String> {
    match resolved {
        Resolved::Column { owner, .. } => match owner {
            ColumnOwner::Object(id) => object_name(a, id),
            ColumnOwner::Local(n) => Some(n.clone()),
            ColumnOwner::Derived(n) => n.clone(),
        },
        Resolved::CteColumn { cte, .. } => Some(cte.clone()),
        _ => None,
    }
}

fn object_name(a: &Analysis, id: &ObjectId) -> Option<String> {
    let snap = a.snapshot();
    snap.index()
        .get(snap.database(), id)
        .map(|o| o.meta.name.clone())
}

// ---- semantic tokens --------------------------------------------------------------------------

/// The token types, in the order of [`TOKEN_LEGEND`]. The numbers are stable: hosts register the
/// legend once and send indexes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SemanticKind {
    Table,
    View,
    Column,
    Alias,
    Cte,
    Function,
    Parameter,
    Keyword,
    /// A name the model proves does not exist, or an ambiguous one.
    Unresolved,
    /// A table the script itself creates.
    Local,
    /// Inside a JSON or JSONPath string (Phase 15f).
    JsonKey,
    JsonString,
    JsonNumber,
}

pub const TOKEN_LEGEND: [&str; 13] = [
    "table",
    "view",
    "column",
    "alias",
    "cte",
    "function",
    "parameter",
    "keyword",
    "unresolved",
    "local",
    "json-key",
    "json-string",
    "json-number",
];

/// The place where an alias or `WITH` name is introduced.
pub const MODIFIER_DEFINITION: u32 = 1;
/// A column name more than one table of the query has.
pub const MODIFIER_AMBIGUOUS: u32 = 2;
pub const MODIFIER_LEGEND: [&str; 2] = ["definition", "ambiguous"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticToken {
    pub range: Range<usize>,
    pub kind: SemanticKind,
    /// Bits of the `MODIFIER_*` constants.
    pub modifiers: u32,
}

/// Names, keywords and parameters, sorted and not overlapping. Names the analysis could not decide
/// are left out so the host's syntax colours show through.
pub fn semantic_tokens(a: &Analysis) -> Vec<SemanticToken> {
    let mut out: Vec<SemanticToken> = Vec::new();
    for r in a.references() {
        reference_tokens(a, r, &mut out);
    }
    for (range, is_cte) in a.definitions() {
        out.push(SemanticToken {
            range,
            kind: if is_cte {
                SemanticKind::Cte
            } else {
                SemanticKind::Alias
            },
            modifiers: MODIFIER_DEFINITION,
        });
    }
    for (range, class) in crate::plpgsql::tokens(a) {
        let kind = match class {
            crate::plpgsql::TokenClass::Keyword => SemanticKind::Keyword,
            crate::plpgsql::TokenClass::Variable => SemanticKind::Parameter,
        };
        out.push(SemanticToken {
            range,
            kind,
            modifiers: 0,
        });
    }
    for (range, kind) in crate::inspect::json_spans(a) {
        use crate::inspect::SpanKind as S;
        let kind = match kind {
            S::Key => SemanticKind::JsonKey,
            S::String => SemanticKind::JsonString,
            S::Number => SemanticKind::JsonNumber,
            S::Keyword => SemanticKind::Keyword,
            S::Variable => SemanticKind::Parameter,
            S::Method => SemanticKind::Function,
        };
        out.push(SemanticToken {
            range,
            kind,
            modifiers: 0,
        });
    }
    let mut taken: Vec<Range<usize>> = out.iter().map(|t| t.range.clone()).collect();
    taken.sort_by_key(|r| r.start);
    let covered = |at: usize| {
        let i = taken.partition_point(|r| r.end <= at);
        taken.get(i).is_some_and(|r| r.start <= at)
    };
    for t in significant_tokens(a.text(), 0, a.dialect()) {
        let kind = match t.kind {
            TokenKind::Param => SemanticKind::Parameter,
            TokenKind::Word if !is_name(&t.text) => SemanticKind::Keyword,
            _ => continue,
        };
        if !covered(t.range.start) {
            out.push(SemanticToken {
                range: t.range,
                kind,
                modifiers: 0,
            });
        }
    }
    out.sort_by_key(|t| (t.range.start, t.range.end));
    // The first of two overlapping tokens wins.
    let mut end = 0;
    out.retain(|t| {
        let keep = t.range.start >= end;
        if keep {
            end = t.range.end;
        }
        keep
    });
    out
}

fn reference_tokens(a: &Analysis, r: &Reference, out: &mut Vec<SemanticToken>) {
    let parts = name_parts(a, &r.range);
    let Some((last, qualifiers)) = parts.split_last() else {
        return;
    };
    let push = |out: &mut Vec<SemanticToken>, range: Range<usize>, kind, modifiers| {
        out.push(SemanticToken {
            range,
            kind,
            modifiers,
        });
    };
    match (&r.resolved, r.kind) {
        (Resolved::NotFound, _) => push(out, last.range.clone(), SemanticKind::Unresolved, 0),
        (Resolved::Ambiguous(_), _) => push(
            out,
            last.range.clone(),
            SemanticKind::Unresolved,
            MODIFIER_AMBIGUOUS,
        ),
        (Resolved::Object(id), RefKind::Relation) => {
            push(out, last.range.clone(), relation_kind(a, id), 0);
        }
        (Resolved::Object(_), RefKind::Function) | (_, RefKind::Function) => {
            push(out, last.range.clone(), SemanticKind::Function, 0);
        }
        (Resolved::Cte { .. }, _) => push(out, last.range.clone(), SemanticKind::Cte, 0),
        (Resolved::Local { .. }, _) => push(out, last.range.clone(), SemanticKind::Local, 0),
        (Resolved::Column { .. } | Resolved::CteColumn { .. }, _) => {
            push(out, last.range.clone(), SemanticKind::Column, 0);
        }
        (Resolved::Alias { .. }, _) => push(out, last.range.clone(), SemanticKind::Alias, 0),
        _ => {}
    }
    // `u.` in `u.email` names a source of the query.
    if r.kind == RefKind::Column
        && !matches!(r.resolved, Resolved::NotFound | Resolved::Unknown)
        && let Some(q) = qualifiers.last()
        && qualifiers.len() == 1
    {
        let kind = a.source_named(r.range.start, &q.name).map_or(
            SemanticKind::Alias,
            |(source_kind, aliased)| match source_kind {
                crate::scope::SourceKind::Object(id) if !aliased => relation_kind(a, &id),
                crate::scope::SourceKind::Cte(_) => SemanticKind::Cte,
                crate::scope::SourceKind::Local(_) if !aliased => SemanticKind::Local,
                _ => SemanticKind::Alias,
            },
        );
        push(out, q.range.clone(), kind, 0);
    }
}

fn relation_kind(a: &Analysis, id: &ObjectId) -> SemanticKind {
    let snap = a.snapshot();
    match snap.index().get(snap.database(), id).map(|o| o.meta.kind) {
        Some(ObjectKind::View | ObjectKind::MaterializedView) => SemanticKind::View,
        _ => SemanticKind::Table,
    }
}

// ---- navigation --------------------------------------------------------------------------------

/// One dotted part of a name, with its range.
#[derive(Debug, Clone)]
pub(crate) struct Part {
    pub range: Range<usize>,
    pub name: Name,
}

pub(crate) fn name_parts(a: &Analysis, range: &Range<usize>) -> Vec<Part> {
    let Some(text) = a.text().get(range.clone()) else {
        return Vec::new();
    };
    let toks: Vec<Tok> = significant_tokens(text, range.start, a.dialect());
    toks.iter()
        .filter_map(|t| {
            t.name().map(|name| Part {
                range: t.range.clone(),
                name,
            })
        })
        .collect()
}

/// What a name stands for.
#[derive(Debug, Clone, PartialEq)]
pub enum Declaration {
    /// An alias or `WITH` name introduced in this file, by its range.
    InFile(Range<usize>),
    /// A relation or routine of the model (the explorer node or its source).
    Object(ObjectId),
    /// A column of a table or view of the model.
    Column { object: ObjectId, name: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Navigation {
    /// The part of the name under the caret.
    pub from: Range<usize>,
    pub target: Declaration,
}

/// Where the name at `offset` is declared; `None` for names the analysis could not decide.
pub fn declaration(a: &Analysis, offset: usize) -> Option<Navigation> {
    let r = a.reference_at(offset)?;
    let parts = name_parts(a, &r.range);
    let index = parts
        .iter()
        .position(|p| p.range.start <= offset && offset <= p.range.end)?;
    let part = &parts[index];
    let is_last = index + 1 == parts.len();
    let target = match (&r.resolved, r.kind) {
        (Resolved::Object(id), _) if is_last => Declaration::Object(id.clone()),
        (Resolved::Cte { name }, _) if is_last => Declaration::InFile(
            a.ctes_at(r.range.start)
                .into_iter()
                .find(|c| c.name.eq_ignore_ascii_case(name))?
                .decl
                .clone(),
        ),
        (
            Resolved::Column {
                owner: ColumnOwner::Object(id),
                name,
                ..
            },
            RefKind::Column,
        ) if is_last => Declaration::Column {
            object: id.clone(),
            name: name.clone(),
        },
        (Resolved::CteColumn { cte, .. }, RefKind::Column) if is_last => Declaration::InFile(
            a.ctes_at(r.range.start)
                .into_iter()
                .find(|c| c.name.eq_ignore_ascii_case(cte))?
                .decl
                .clone(),
        ),
        (_, RefKind::Column) if index + 2 == parts.len() => {
            let source = a.source_decl(r.range.start, &part.name)?;
            Declaration::InFile(source)
        }
        _ => return None,
    };
    Some(Navigation {
        from: part.range.clone(),
        target,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Hover {
    pub range: Range<usize>,
    pub target: Option<Declaration>,
    pub ty: Ty,
    /// A one-line description; the host adds the quick documentation of `target`.
    pub text: String,
}

pub fn hover(a: &Analysis, offset: usize) -> Option<Hover> {
    let r = a.reference_at(offset)?;
    let nav = declaration(a, offset);
    let snap = a.snapshot();
    let range = nav
        .as_ref()
        .map_or_else(|| r.range.clone(), |n| n.from.clone());
    let (text, ty) = match nav.as_ref().map(|n| &n.target) {
        Some(Declaration::Object(id)) => {
            let (schema, object) = snap.index().locate(snap.database(), id)?;
            (
                format!("{} {schema}.{}", object.meta.kind.label(), object.meta.name),
                Ty::Unknown,
            )
        }
        Some(Declaration::Column { object, name }) => {
            let (schema, o) = snap.index().locate(snap.database(), object)?;
            let ty = match &o.body {
                Body::Table(t) => t.columns.iter().find(|c| &c.name == name),
                Body::View(v) => v.columns.iter().find(|c| &c.name == name),
                _ => None,
            }
            .map(|c| c.type_name.clone())
            .unwrap_or_default();
            (
                format!("column {schema}.{}.{name}: {ty}", o.meta.name),
                Ty::from_type_name(&ty),
            )
        }
        Some(Declaration::InFile(_)) => {
            let word = a.text().get(range.clone()).unwrap_or("");
            (
                format!("{word} (defined in this file)"),
                a.type_of(r.range.clone()),
            )
        }
        None => return None,
    };
    Some(Hover {
        range,
        target: nav.map(|n| n.target),
        ty,
        text,
    })
}

impl Analysis {
    /// The source `name` stands for at `offset`: its kind, and whether it was given an alias.
    pub(crate) fn source_named(
        &self,
        offset: usize,
        name: &Name,
    ) -> Option<(crate::scope::SourceKind, bool)> {
        let key = Folding::new(self.dialect()).key(name);
        let sources = self.sources_at(offset);
        let source = sources
            .iter()
            .find(|v| v.source.name_key.as_deref() == Some(key.as_str()))?
            .source;
        let aliased = match &source.kind {
            crate::scope::SourceKind::Object(id) => self
                .snapshot()
                .index()
                .get(self.snapshot().database(), id)
                .is_some_and(|o| !o.meta.name.eq_ignore_ascii_case(&name.text)),
            _ => true,
        };
        Some((source.kind.clone(), aliased))
    }

    pub(crate) fn source_decl(&self, offset: usize, name: &Name) -> Option<Range<usize>> {
        let key = Folding::new(self.dialect()).key(name);
        self.sources_at(offset)
            .iter()
            .find(|v| v.source.name_key.as_deref() == Some(key.as_str()))
            .and_then(|v| v.source.decl.clone())
    }
}
