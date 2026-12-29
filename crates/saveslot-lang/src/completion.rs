//! Completion, parameter info and `VALUES` hints (Phase 11g): pure functions of an [`Analysis`] and
//! a caret offset.
//!
//! The position comes from [`crate::cursor`] (tokens, so it survives half-typed statements); the
//! names that are visible there come from the analysis's scopes; the candidates come from the
//! model. Candidates are filtered by the word under the caret and ordered by: how well the name
//! matches (prefix before fuzzy), how close the scope is (the innermost query's columns before
//! outer ones, before functions and keywords), whether the type fits where the caret is, how often
//! the user's own history used the name, and finally the name.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use saveslot_model::{Body, Column, Constraint, ConstraintKind, Object, ObjectKind, fuzzy_match};
use saveslot_sql::{Dialect, TokenKind, is_name};

use crate::analysis::{Analysis, VisibleSource};
use crate::cursor::{Clause, Cursor, Tok, chain_from};
use crate::data::{
    BUILTINS, aggregate_names, clause_keywords, mysql_table_options, statement_keywords,
};
use crate::names::{Folding, Name};
use crate::routines::{Returns, parse_arguments, parse_returns, split_top_level};
use crate::scope::{Source, SourceKind};
use crate::ty::{Ty, builtin_function};

/// What a menu entry stands for; the host maps it to an icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Keyword,
    Schema,
    Table,
    View,
    Column,
    Function,
    Cte,
    /// A source's alias or name, to be followed by `.`.
    Alias,
    /// A larger piece of text: a join clause, a column list, an expanded `*`.
    Snippet,
    /// A value the column can hold (an enum label).
    Value,
    /// A comparison that suits the column before the caret (the filter bar).
    Operator,
}

impl CompletionKind {
    pub fn label(self) -> &'static str {
        match self {
            CompletionKind::Keyword => "keyword",
            CompletionKind::Schema => "schema",
            CompletionKind::Table => "table",
            CompletionKind::View => "view",
            CompletionKind::Column => "column",
            CompletionKind::Function => "function",
            CompletionKind::Cte => "with query",
            CompletionKind::Alias => "alias",
            CompletionKind::Snippet => "snippet",
            CompletionKind::Value => "value",
            CompletionKind::Operator => "operator",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompletionItem {
    pub kind: CompletionKind,
    pub label: String,
    /// The type, signature or owner, shown beside the label.
    pub detail: Option<String>,
    pub documentation: Option<String>,
    /// The text that replaces `replace`.
    pub insert_text: String,
    pub replace: Range<usize>,
    /// Where the caret goes inside `insert_text` (`now(|)`); the end when `None`.
    pub caret: Option<usize>,
}

pub struct CompletionOptions<'a> {
    pub limit: usize,
    /// How often each name (lower-cased: tables, columns, functions) appears in the user's own
    /// history. Local data, used only to break ties.
    pub usage: Option<&'a HashMap<String, u32>>,
}

impl Default for CompletionOptions<'_> {
    fn default() -> Self {
        Self {
            limit: 100,
            usage: None,
        }
    }
}

/// Parameter info for the call around the caret.
#[derive(Debug, Clone, PartialEq)]
pub struct SignatureHelp {
    pub signatures: Vec<Signature>,
    pub active_signature: usize,
    pub active_parameter: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Signature {
    pub label: String,
    /// Byte ranges of the parameters inside `label`.
    pub parameters: Vec<Range<usize>>,
}

/// A column-name hint for one value of an `INSERT … VALUES` row.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueHint {
    /// Where the value starts.
    pub offset: usize,
    pub column: String,
}

pub fn completions(analysis: &Analysis, offset: usize) -> Vec<CompletionItem> {
    completions_with(analysis, offset, &CompletionOptions::default())
}

pub fn completions_with(
    analysis: &Analysis,
    offset: usize,
    options: &CompletionOptions<'_>,
) -> Vec<CompletionItem> {
    if let Some(in_body) = crate::plpgsql::complete(analysis, offset, options) {
        return in_body;
    }
    let Some(cursor) = build_cursor(analysis, offset) else {
        return Vec::new();
    };
    Engine::new(analysis, cursor, offset, options).run()
}

pub fn signature_help(analysis: &Analysis, offset: usize) -> Option<SignatureHelp> {
    let cursor = build_cursor(analysis, offset)?;
    let call = cursor.call.clone()?;
    let engine = Engine::new(analysis, cursor, offset, &CompletionOptions::default());
    engine.signature(&call.name, call.arg)
}

/// Hints for the values of every `INSERT … VALUES` row that starts inside `range`.
pub fn value_hints(analysis: &Analysis, range: Range<usize>) -> Vec<ValueHint> {
    let mut out = Vec::new();
    for stmt in analysis.statements() {
        if stmt.range.end < range.start || stmt.range.start > range.end {
            continue;
        }
        let Some(text) = analysis.text().get(stmt.range.clone()) else {
            continue;
        };
        let toks = crate::cursor::significant_tokens(text, stmt.range.start, analysis.dialect());
        let first = toks.first().map_or("", |t| t.lower.as_str());
        if !matches!(first, "insert" | "upsert" | "replace") {
            continue;
        }
        let path = search_path(analysis, &stmt.search_path);
        let folding = analysis.folding();
        let Some(into) = toks.iter().position(|t| t.is_word("into")) else {
            continue;
        };
        let Some((target, mut at)) = chain_from(&toks, into + 1) else {
            continue;
        };
        let mut listed = None;
        if toks.get(at).is_some_and(|t| t.is("(")) {
            let mut names = Vec::new();
            at += 1;
            while let Some(t) = toks.get(at) {
                at += 1;
                if t.is(")") {
                    break;
                }
                names.extend(t.name());
            }
            listed = Some(names.into_iter().map(|n| n.text).collect::<Vec<_>>());
        }
        let Some(values) = toks[at.min(toks.len())..]
            .iter()
            .position(|t| t.is_word("values"))
            .map(|i| i + at)
        else {
            continue;
        };
        let columns: Vec<String> = match listed {
            Some(names) => names,
            None => match find_relation(analysis, &folding, &path, &target).and_then(table_columns)
            {
                Some(cols) => cols
                    .iter()
                    .filter(|c| !c.hidden)
                    .map(|c| c.name.clone())
                    .collect(),
                None => continue,
            },
        };
        let (mut depth, mut element) = (0usize, 0usize);
        let mut expect_value = false;
        for t in &toks[values + 1..] {
            if t.is("(") {
                depth += 1;
                if depth == 1 {
                    element = 0;
                    expect_value = true;
                    continue;
                }
            } else if t.is(")") {
                depth = depth.saturating_sub(1);
                continue;
            } else if depth == 0 {
                if t.is(",") {
                    continue;
                }
                break;
            } else if depth == 1 && t.is(",") {
                element += 1;
                expect_value = true;
                continue;
            }
            if expect_value && depth >= 1 {
                expect_value = false;
                if let Some(column) = columns.get(element) {
                    out.push(ValueHint {
                        offset: t.range.start,
                        column: column.clone(),
                    });
                }
            }
        }
    }
    out.retain(|h| range.contains(&h.offset) || h.offset == range.start);
    out
}

fn build_cursor(analysis: &Analysis, offset: usize) -> Option<Cursor> {
    let text = analysis.text();
    if offset > text.len() || !text.is_char_boundary(offset) {
        return None;
    }
    let (start, end) = match analysis.statement_at(offset) {
        Some(s) => (
            s.range.start.min(offset),
            s.range.end.max(offset).min(text.len()),
        ),
        None => (0, text.len()),
    };
    // A statement range is on char boundaries; the caret was checked above.
    Cursor::detect(text.get(start..end)?, start, offset, analysis.dialect())
}

fn search_path(analysis: &Analysis, written: &[String]) -> Vec<String> {
    let snap = analysis.snapshot();
    let folding = analysis.folding();
    let default: &[&str] = match analysis.dialect() {
        Dialect::Sqlite => &["temp", "main"],
        // A MySQL session's current database is in the path the analysis records.
        Dialect::MySql(_) => &[],
        _ => &["public"],
    };
    let names: Vec<&str> = if written.is_empty() {
        default.to_vec()
    } else {
        written.iter().map(String::as_str).collect()
    };
    names
        .into_iter()
        .filter_map(|n| snap.schema_name(&folding, &Name::exact(n)))
        .map(str::to_owned)
        .collect()
}

fn is_relation(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Table
            | ObjectKind::PartitionedTable
            | ObjectKind::View
            | ObjectKind::MaterializedView
            | ObjectKind::ForeignTable
            | ObjectKind::VirtualTable
    )
}

fn is_writable(kind: ObjectKind) -> bool {
    !matches!(kind, ObjectKind::MaterializedView)
}

fn is_function(kind: ObjectKind) -> bool {
    matches!(kind, ObjectKind::Function | ObjectKind::Aggregate)
}

fn find_relation<'a>(
    analysis: &'a Analysis,
    folding: &Folding,
    path: &[String],
    names: &[Name],
) -> Option<&'a Object> {
    let snap: &'a crate::ModelSnapshot = analysis.snapshot();
    let name = names.last()?;
    let schemas: Vec<&str> = match names.len().checked_sub(2).and_then(|i| names.get(i)) {
        Some(s) => vec![snap.schema_name(folding, s)?],
        None => path.iter().map(String::as_str).collect(),
    };
    schemas
        .into_iter()
        .find_map(|s| snap.find(folding, s, name, is_relation).into_iter().next())
}

fn table_columns(object: &Object) -> Option<&[Column]> {
    match &object.body {
        Body::Table(t) => Some(&t.columns),
        Body::View(v) => Some(&v.columns),
        _ => None,
    }
}

/// The table's foreign keys, then its virtual ones.
fn foreign_keys<'a>(
    snap: &'a crate::ModelSnapshot,
    object: &'a Object,
) -> impl Iterator<Item = &'a Constraint> {
    let constraints: &[Constraint] = match &object.body {
        Body::Table(t) => &t.constraints,
        _ => &[],
    };
    constraints
        .iter()
        .filter(|c| c.kind == ConstraintKind::ForeignKey && c.foreign.is_some())
        .chain(snap.virtual_keys(&object.meta.id))
}

fn key_detail(name: &str) -> String {
    match name.strip_prefix("(virtual) ") {
        Some(columns) => format!("virtual foreign key {columns}"),
        None => format!("foreign key {name}"),
    }
}

fn system_schema(name: &str) -> bool {
    matches!(
        name,
        "pg_catalog" | "information_schema" | "pg_toast" | "pg_extension" | "crdb_internal"
    ) || name.starts_with("pg_temp")
        || name.starts_with("pg_toast")
}

fn return_ty(returns: Option<&str>) -> Ty {
    match returns.map(parse_returns) {
        Some(Returns::Scalar(t)) => t,
        Some(Returns::Set(t)) => Ty::from_type_name(&t),
        _ => Ty::Unknown,
    }
}

struct Cand {
    item: CompletionItem,
    class: u8,
    locality: u16,
    mismatch: u8,
    usage: u32,
    key: String,
}

struct Engine<'a> {
    a: &'a Analysis,
    cur: Cursor,
    folding: Folding,
    dialect: Dialect,
    path: Vec<String>,
    sources: Vec<VisibleSource<'a>>,
    anchor: usize,
    usage: Option<&'a HashMap<String, u32>>,
    limit: usize,
    lower_case: bool,
    expected: Ty,
    out: Vec<Cand>,
}

impl<'a> Engine<'a> {
    fn new(
        a: &'a Analysis,
        cur: Cursor,
        offset: usize,
        options: &CompletionOptions<'a>,
    ) -> Engine<'a> {
        let written = a
            .statement_at(offset)
            .map(|s| s.search_path.clone())
            .unwrap_or_default();
        let last_end = cur.toks.last().map_or(offset, |t| t.range.end);
        // A scope ends where the parser gave up, so the end of the last token anchors the caret
        // better than the caret itself (`… WHERE o.x = c.id AND |)`).
        let anchor = [last_end, offset]
            .into_iter()
            .find(|&at| !a.sources_at(at).is_empty() || !a.ctes_at(at).is_empty())
            .unwrap_or(offset);
        let sources = a.sources_at(anchor);
        let lower_case = !cur.prefix.is_empty() && !cur.prefix.chars().any(char::is_uppercase);
        let mut engine = Engine {
            a,
            folding: a.folding(),
            dialect: a.dialect(),
            path: search_path(a, &written),
            sources,
            anchor,
            usage: options.usage,
            limit: options.limit,
            lower_case,
            expected: Ty::Unknown,
            out: Vec::new(),
            cur,
        };
        engine.expected = engine.expected_type();
        engine
    }

    // ---- matching and adding ----

    fn class_of(&self, name: &str) -> Option<u8> {
        let p = &self.cur.prefix;
        if p.is_empty()
            || name
                .get(..p.len())
                .is_some_and(|h| h.eq_ignore_ascii_case(p))
        {
            Some(0)
        } else if fuzzy_match(name, p).is_some() {
            Some(1)
        } else {
            None
        }
    }

    /// Add a candidate whose `matched` text is tested against the prefix.
    fn add(
        &mut self,
        kind: CompletionKind,
        matched: &str,
        label: String,
        insert_text: String,
        locality: u16,
    ) -> Option<&mut CompletionItem> {
        let class = self.class_of(matched)?;
        let usage = self
            .usage
            .and_then(|u| u.get(&matched.to_lowercase()))
            .copied()
            .unwrap_or(0);
        let key = label.to_lowercase();
        let replace = self.cur.replace.clone();
        self.out.push(Cand {
            item: CompletionItem {
                kind,
                label,
                detail: None,
                documentation: None,
                insert_text,
                replace,
                caret: None,
            },
            class,
            locality,
            mismatch: 0,
            usage,
            key,
        });
        self.out.last_mut().map(|c| &mut c.item)
    }

    fn set_mismatch(&mut self, ty: &Ty) {
        let expected = self.expected.clone();
        if let Some(c) = self.out.last_mut()
            && !ty.compatible(&expected)
        {
            c.mismatch = 1;
        }
    }

    fn ident(&self, name: &str) -> String {
        written_name(self.dialect, name, self.cur.quoted)
    }

    fn qualified_ident(&self, schema: &str, name: &str) -> String {
        format!("{}.{}", self.ident(schema), self.ident(name))
    }

    fn on_path(&self, schema: &str) -> Option<usize> {
        self.path.iter().position(|p| p == schema)
    }

    fn object_of(&self, source: &Source) -> Option<&'a Object> {
        match &source.kind {
            SourceKind::Object(id) => {
                let snap: &'a crate::ModelSnapshot = self.a.snapshot();
                snap.index().get(snap.database(), id)
            }
            _ => None,
        }
    }

    fn lookup(&self, names: &[Name]) -> Option<&'a Object> {
        find_relation(self.a, &self.folding, &self.path, names)
    }

    // ---- entry ----

    fn run(mut self) -> Vec<CompletionItem> {
        if self.cur.nothing_to_offer {
            return Vec::new();
        }
        if !self.cur.qualifier.is_empty() {
            self.qualified();
        } else if self.cur.after_operand {
            self.keywords();
        } else {
            self.unqualified();
        }
        self.finish()
    }

    fn finish(mut self) -> Vec<CompletionItem> {
        self.out.sort_by(|a, b| {
            (
                a.class,
                a.locality,
                a.mismatch,
                std::cmp::Reverse(a.usage),
                &a.key,
            )
                .cmp(&(
                    b.class,
                    b.locality,
                    b.mismatch,
                    std::cmp::Reverse(b.usage),
                    &b.key,
                ))
        });
        let mut seen = HashSet::new();
        self.out
            .into_iter()
            .map(|c| c.item)
            .filter(|i| seen.insert((i.kind as u8, i.label.clone(), i.insert_text.clone())))
            .take(self.limit)
            .collect()
    }

    fn unqualified(&mut self) {
        let clause = self.cur.clause;
        if matches!(self.dialect, Dialect::MySql(_)) && self.cur.json_arrow() {
            self.json_paths();
            return;
        }
        if self.cur.call.is_some() {
            self.expression();
            self.keywords();
            return;
        }
        match clause {
            Clause::Start | Clause::SetOp => {}
            Clause::InsertColumns => self.insert_columns(),
            Clause::Conflict => self.conflict_columns(),
            Clause::IndexHint => self.index_names(),
            Clause::Values => self.values_slot(),
            Clause::Set if self.expects_assigned_column() => self.set_columns(),
            Clause::Join => {
                self.join_clauses();
                self.relations();
            }
            c if c.wants_relation() => self.relations(),
            c if c.wants_expression() => self.expression(),
            _ => {}
        }
        if self.cur.subquery_start {
            self.keyword_list(&["SELECT", "WITH", "VALUES"], 150);
        }
        self.keywords();
    }

    // ---- keywords ----

    fn keyword_list(&mut self, words: &[&str], locality: u16) {
        for (n, w) in words.iter().enumerate() {
            let locality = locality + n as u16;
            let text = if self.lower_case {
                w.to_ascii_lowercase()
            } else {
                (*w).to_owned()
            };
            self.add(CompletionKind::Keyword, w, text.clone(), text, locality);
        }
    }

    fn keywords(&mut self) {
        if self.cur.clause == Clause::Start || self.cur.subquery_start && self.cur.toks.is_empty() {
            let words = statement_keywords(self.dialect);
            self.keyword_list(words, 200);
            return;
        }
        if let Dialect::MySql(syntax) = self.dialect {
            if self.cur.create_table_tail() {
                self.keyword_list(mysql_table_options(syntax.mariadb), 200);
                return;
            }
            self.index_hint_keywords();
        }
        let words = clause_keywords(self.cur.clause, self.cur.after_operand, self.dialect);
        self.keyword_list(&words, 200);
    }

    /// `USE INDEX ()`, `IGNORE INDEX ()`, `FORCE INDEX ()` after the table of a `FROM` or `JOIN`,
    /// with the caret between the parentheses.
    fn index_hint_keywords(&mut self) {
        let after_table = self.cur.after_operand
            && matches!(self.cur.clause, Clause::From | Clause::Join)
            && self.cur.toks.last().is_some_and(|t| {
                (t.kind == TokenKind::QuotedIdent || t.kind == TokenKind::Word)
                    && !matches!(
                        t.lower.as_str(),
                        "from"
                            | "join"
                            | "left"
                            | "right"
                            | "inner"
                            | "outer"
                            | "cross"
                            | "natural"
                            | "full"
                            | "straight_join"
                            | "on"
                            | "using"
                    )
            });
        if !after_table {
            return;
        }
        for (n, w) in ["USE INDEX", "IGNORE INDEX", "FORCE INDEX"]
            .into_iter()
            .enumerate()
        {
            let text = if self.lower_case {
                w.to_ascii_lowercase()
            } else {
                w.to_owned()
            };
            let insert = format!("{text} ()");
            let caret = text.len() + 2;
            if let Some(item) = self.add(CompletionKind::Keyword, w, text, insert, 190 + n as u16) {
                item.caret = Some(caret);
                item.detail = Some("index hint".into());
            }
        }
    }

    /// Inside `USE INDEX (`: the indexes of the table the hint is for.
    fn index_names(&mut self) {
        let Some(object) = self.cur.hint_table().and_then(|t| self.lookup(&t)) else {
            return;
        };
        let Body::Table(table) = &object.body else {
            return;
        };
        for index in &table.indexes {
            let insert = self.ident(&index.name);
            if let Some(item) = self.add(
                CompletionKind::Value,
                &index.name,
                index.name.clone(),
                insert,
                10,
            ) {
                item.detail = Some(
                    if index.primary {
                        "primary key"
                    } else {
                        "index"
                    }
                    .into(),
                );
            }
        }
    }

    /// After `->` or `->>`: where in the document to look. The model does not know what a JSON
    /// column holds, so these are the shapes of a path, completed by typing.
    fn json_paths(&mut self) {
        for (n, (text, caret, detail)) in [
            ("'$.'", Some(3), "a member of the document"),
            ("'$[0]'", Some(3), "an array element"),
            ("'$.*'", None, "every member"),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(item) = self.add(
                CompletionKind::Snippet,
                text,
                text.to_owned(),
                text.to_owned(),
                n as u16,
            ) {
                item.caret = caret;
                item.detail = Some(detail.into());
            }
        }
    }

    // ---- columns and expressions ----

    fn expression(&mut self) {
        let clause = self.cur.clause;
        let in_call = self.cur.call.is_some();
        self.columns_in_scope();
        if clause == Clause::Select && !in_call {
            self.star_items();
        }
        if clause == Clause::GroupBy && !in_call {
            self.group_by_items();
        }
        if matches!(clause, Clause::GroupBy | Clause::OrderBy) && !in_call {
            self.select_aliases();
        }
        if clause == Clause::On && !in_call {
            self.join_conditions();
        }
        self.functions();
    }

    /// Column names per depth, to qualify the ones two sources share.
    fn columns_in_scope(&mut self) {
        let sources = self.sources.clone();
        let mut counts: HashMap<(usize, String), usize> = HashMap::new();
        for vs in &sources {
            for c in vs.source.columns.iter().filter(|c| !c.hidden) {
                *counts.entry((vs.depth, c.name.to_lowercase())).or_default() += 1;
            }
        }
        let mut inner: HashSet<String> = HashSet::new();
        let mut inner_depth = 0;
        let mut pending: HashSet<String> = HashSet::new();
        for vs in &sources {
            if vs.depth != inner_depth {
                inner.extend(pending.drain());
                inner_depth = vs.depth;
            }
            let rich = self.rich_columns(vs.source);
            for col in rich {
                if col.hidden {
                    continue;
                }
                let lower = col.name.to_lowercase();
                if inner.contains(&lower) && vs.depth > 0 {
                    continue;
                }
                pending.insert(lower.clone());
                let ambiguous = counts.get(&(vs.depth, lower)).copied().unwrap_or(0) > 1;
                let qualifier = vs.source.name.as_deref().filter(|_| ambiguous);
                let (label, insert) = match qualifier {
                    Some(q) => (
                        format!("{q}.{}", col.name),
                        format!("{}.{}", self.ident(q), self.ident(&col.name)),
                    ),
                    None => (col.name.clone(), self.ident(&col.name)),
                };
                let locality = vs.depth as u16 * 10 + 1;
                if let Some(item) =
                    self.add(CompletionKind::Column, &col.name, label, insert, locality)
                {
                    item.detail = Some(match (&vs.source.name, col.ty_text.is_empty()) {
                        (Some(s), false) => format!("{} · {s}", col.ty_text),
                        (None, false) => col.ty_text.clone(),
                        (Some(s), true) => s.clone(),
                        (None, true) => String::new(),
                    })
                    .filter(|d| !d.is_empty());
                    item.documentation = col.doc.clone();
                }
                self.set_mismatch(&col.ty);
            }
            if !self.cur.prefix.is_empty()
                && let Some(name) = &vs.source.name
            {
                let ident = self.ident(name);
                let detail = match &vs.source.kind {
                    SourceKind::Object(_) | SourceKind::Local(_) => "table in this query",
                    SourceKind::Cte(_) => "with query in this query",
                    _ => "name in this query",
                };
                let locality = vs.depth as u16 * 10 + 3;
                if let Some(item) =
                    self.add(CompletionKind::Alias, name, name.clone(), ident, locality)
                {
                    item.detail = Some(detail.into());
                }
            }
        }
    }

    fn rich_columns(&self, source: &Source) -> Vec<RichColumn> {
        let model: HashMap<&str, &Column> = self
            .object_of(source)
            .and_then(table_columns)
            .map(|cols| cols.iter().map(|c| (c.name.as_str(), c)).collect())
            .unwrap_or_default();
        source
            .columns
            .iter()
            .map(|c| {
                let original = model.get(c.name.as_str());
                RichColumn {
                    name: c.name.clone(),
                    ty_text: original.map_or_else(|| c.ty.name(), |o| o.type_name.clone()),
                    ty: c.ty.clone(),
                    hidden: c.hidden,
                    doc: original.and_then(|o| o.comment.clone()),
                }
            })
            .collect()
    }

    /// `*`, and `o.*` per source: expansions into the column lists.
    fn star_items(&mut self) {
        if !self.cur.prefix.is_empty() {
            return;
        }
        let depth0: Vec<&Source> = self
            .sources
            .iter()
            .filter(|v| v.depth == 0)
            .map(|v| v.source)
            .collect();
        let qualify = depth0.len() > 1;
        let mut all = Vec::new();
        for s in &depth0 {
            let list = self.expansion(s, qualify || s.name.is_some() && qualify);
            if list.is_empty() {
                continue;
            }
            all.push(list.clone());
            if qualify && let Some(name) = &s.name {
                let label = format!("{}.*", name);
                let n = list.matches(", ").count() + 1;
                if let Some(item) = self.add(CompletionKind::Snippet, "", label, list, 0) {
                    item.detail = Some(format!("expand to {n} columns"));
                }
            }
        }
        if !all.is_empty() {
            let text = all.join(", ");
            let n = text.matches(", ").count() + 1;
            if let Some(item) = self.add(CompletionKind::Snippet, "", "*".into(), text, 0) {
                item.detail = Some(format!("expand to {n} columns"));
            }
        }
    }

    fn expansion(&self, source: &Source, qualify: bool) -> String {
        let qualifier = source
            .name
            .as_deref()
            .filter(|_| qualify)
            .map(|n| self.ident(n));
        source
            .columns
            .iter()
            .filter(|c| !c.hidden)
            .map(|c| match &qualifier {
                Some(q) => format!("{q}.{}", self.ident(&c.name)),
                None => self.ident(&c.name),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    // ---- GROUP BY / ORDER BY ----

    fn select_items(&self) -> Vec<SelItem> {
        let toks = &self.cur.toks;
        let end = self.cur.clause_at.min(toks.len());
        let mut depth = 0usize;
        let mut start = None;
        for i in (0..end).rev() {
            let t = &toks[i];
            if t.is(")") {
                depth += 1;
            } else if t.is("(") {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            } else if depth == 0 && t.is_word("select") {
                start = Some(i);
                break;
            }
        }
        let Some(start) = start else {
            return Vec::new();
        };
        let mut from = start + 1;
        if toks
            .get(from)
            .is_some_and(|t| t.is_word("distinct") || t.is_word("all"))
        {
            from += 1;
        }
        let mut items = Vec::new();
        let mut item_start = from;
        let mut depth = 0usize;
        for (i, t) in toks.iter().enumerate().take(end).skip(from) {
            if t.is("(") {
                depth += 1;
            } else if t.is(")") {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && (t.is(",") || t.is_word("from")) {
                items.extend(self.select_item(&toks[item_start..i]));
                item_start = i + 1;
                if t.is_word("from") {
                    break;
                }
            }
        }
        items
    }

    fn select_item(&self, toks: &[Tok]) -> Option<SelItem> {
        let first = toks.first()?;
        let mut expr_end = toks.len();
        let mut alias = None;
        let mut depth = 0usize;
        for (i, t) in toks.iter().enumerate() {
            if t.is("(") {
                depth += 1;
            } else if t.is(")") {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && t.is_word("as") && i > 0 {
                alias = toks.get(i + 1).and_then(Tok::name).map(|n| n.text);
                expr_end = i;
                break;
            }
        }
        if alias.is_none() && toks.len() >= 2 {
            let last = &toks[toks.len() - 1];
            let before = &toks[toks.len() - 2];
            let named = last.kind == TokenKind::QuotedIdent
                || (last.kind == TokenKind::Word && is_name(&last.text));
            let operand = match before.kind {
                TokenKind::Word => is_name(&before.text),
                TokenKind::QuotedIdent | TokenKind::Number | TokenKind::String => true,
                _ => before.is(")"),
            };
            if named && operand {
                alias = last.name().map(|n| n.text);
                expr_end = toks.len() - 1;
            }
        }
        let expr = &toks[..expr_end];
        let last = expr.last()?;
        let text = self.cur.slice(first.range.start, last.range.end).to_owned();
        let aggregates = aggregate_names();
        let aggregated = expr.iter().enumerate().any(|(i, t)| {
            t.is_word("over")
                || (t.kind == TokenKind::Word
                    && aggregates.contains(&t.lower.as_str())
                    && expr.get(i + 1).is_some_and(|n| n.is("(")))
        });
        let star = text.ends_with('*');
        Some(SelItem {
            text,
            alias,
            aggregated,
            star,
        })
    }

    fn group_by_items(&mut self) {
        let items = self.select_items();
        let normalise = |s: &str| {
            s.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_lowercase()
        };
        let mut present: HashSet<String> = HashSet::new();
        let mut piece = String::new();
        let mut depth = 0usize;
        for t in self.cur.toks.iter().skip(self.cur.clause_at + 1) {
            if t.is("(") {
                depth += 1;
            } else if t.is(")") {
                depth = depth.saturating_sub(1);
            }
            if depth == 0 && t.is(",") {
                present.insert(normalise(&piece));
                piece.clear();
            } else {
                piece.push_str(&t.text);
            }
        }
        present.insert(normalise(&piece));
        let wanted: Vec<&SelItem> = items
            .iter()
            .filter(|i| !i.aggregated && !i.star && !present.contains(&normalise(&i.text)))
            .collect();
        let texts: Vec<String> = wanted.iter().map(|i| i.text.clone()).collect();
        for item in &wanted {
            if let Some(i) = self.add(
                CompletionKind::Snippet,
                &item.text,
                item.text.clone(),
                item.text.clone(),
                0,
            ) {
                i.detail = Some("selected, not aggregated".into());
            }
        }
        if texts.len() > 1 && self.cur.prefix.is_empty() {
            let all = texts.join(", ");
            if let Some(i) = self.add(CompletionKind::Snippet, "", all.clone(), all, 0) {
                i.detail = Some("all selected, not aggregated".into());
            }
        }
    }

    fn select_aliases(&mut self) {
        for item in self.select_items() {
            let Some(alias) = item.alias else { continue };
            let insert = self.ident(&alias);
            if let Some(i) = self.add(CompletionKind::Alias, &alias, alias.clone(), insert, 0) {
                i.detail = Some(format!("select item: {}", item.text));
            }
        }
    }

    // ---- joins ----

    fn right_source(&self) -> Option<&'a Source> {
        let sources: Vec<&'a Source> = self
            .sources
            .iter()
            .filter(|v| v.depth == 0)
            .map(|v| v.source)
            .collect();
        if let Some((chain, alias)) = self.cur.join_target() {
            let want = match (&alias, chain.last()) {
                (Some(a), _) => self.folding.key(a),
                (None, Some(n)) => self.folding.key(n),
                _ => String::new(),
            };
            if let Some(s) = sources
                .iter()
                .find(|s| s.name_key.as_deref() == Some(want.as_str()))
            {
                return Some(s);
            }
        }
        sources.last().copied()
    }

    /// The condition that joins `right` to `other` through a foreign key, as `a.x = b.y` pairs.
    fn fk_conditions(&self, right: &Source, other: &Source) -> Vec<(String, String)> {
        let (Some(ro), Some(oo), Some(rq), Some(oq)) = (
            self.object_of(right),
            self.object_of(other),
            right.name.as_deref(),
            other.name.as_deref(),
        ) else {
            return Vec::new();
        };
        let (rq, oq) = (self.ident(rq), self.ident(oq));
        let mut out = Vec::new();
        let join = |pairs: Vec<(&str, &str)>| {
            pairs
                .iter()
                .map(|(r, o)| format!("{rq}.{} = {oq}.{}", self.ident(r), self.ident(o)))
                .collect::<Vec<_>>()
                .join(" AND ")
        };
        for fk in foreign_keys(self.a.snapshot(), ro) {
            let Some(f) = &fk.foreign else { continue };
            if self.targets(f.schema.as_str(), f.table.as_str(), &oo.meta.id) {
                let pairs = fk
                    .columns
                    .iter()
                    .zip(&f.columns)
                    .map(|(own, theirs)| (own.as_str(), theirs.as_str()))
                    .collect();
                out.push((join(pairs), fk.name.clone()));
            }
        }
        for fk in foreign_keys(self.a.snapshot(), oo) {
            let Some(f) = &fk.foreign else { continue };
            if self.targets(f.schema.as_str(), f.table.as_str(), &ro.meta.id) {
                let pairs = f
                    .columns
                    .iter()
                    .zip(&fk.columns)
                    .map(|(theirs, own)| (theirs.as_str(), own.as_str()))
                    .collect();
                out.push((join(pairs), fk.name.clone()));
            }
        }
        out
    }

    fn targets(&self, schema: &str, table: &str, id: &saveslot_model::ObjectId) -> bool {
        let snap = self.a.snapshot();
        snap.index()
            .find(snap.database(), snap.dialect(), schema, table)
            .iter()
            .any(|o| &o.meta.id == id)
    }

    /// After `ON`: the conditions the foreign keys between the new table and the others give.
    fn join_conditions(&mut self) {
        let Some(right) = self.right_source() else {
            return;
        };
        let others: Vec<&Source> = self
            .sources
            .iter()
            .filter(|v| v.depth == 0 && !std::ptr::eq(v.source, right))
            .map(|v| v.source)
            .collect();
        for other in others {
            for (cond, fk) in self.fk_conditions(right, other) {
                let matched = cond.clone();
                if let Some(i) = self.add(CompletionKind::Snippet, &matched, cond.clone(), cond, 0)
                {
                    i.detail = Some(key_detail(&fk));
                }
            }
        }
    }

    /// After `JOIN`: whole clauses (`customers c ON c.id = o.customer_id`) for tables the tables
    /// in the query point to or are pointed to by.
    fn join_clauses(&mut self) {
        let snap: &'a crate::ModelSnapshot = self.a.snapshot();
        let db = snap.database();
        let mut used: HashSet<String> = self
            .sources
            .iter()
            .filter_map(|v| v.source.name_key.clone())
            .collect();
        let depth0: Vec<&'a Source> = self
            .sources
            .iter()
            .filter(|v| v.depth == 0)
            .map(|v| v.source)
            .collect();
        let mut seen = HashSet::new();
        for source in depth0 {
            let (Some(obj), Some(sq)) = (self.object_of(source), source.name.as_deref()) else {
                continue;
            };
            let Some((schema, _)) = snap.index().locate(db, &obj.meta.id) else {
                continue;
            };
            let sq = self.ident(sq);
            // (table, schema, condition with `{a}` for the new alias, constraint)
            let mut found: Vec<(&'a Object, &'a str, String, &'a str)> = Vec::new();
            for fk in foreign_keys(snap, obj) {
                let Some(f) = &fk.foreign else { continue };
                let Some(target) = snap
                    .index()
                    .find(db, snap.dialect(), &f.schema, &f.table)
                    .into_iter()
                    .next()
                else {
                    continue;
                };
                let Some((target_schema, _)) = snap.index().locate(db, &target.meta.id) else {
                    continue;
                };
                let cond = f
                    .columns
                    .iter()
                    .zip(&fk.columns)
                    .map(|(theirs, own)| {
                        format!("{{a}}.{} = {sq}.{}", self.ident(theirs), self.ident(own))
                    })
                    .collect::<Vec<_>>()
                    .join(" AND ");
                found.push((target, target_schema, cond, fk.name.as_str()));
            }
            for s in &db.schemas {
                for o in s
                    .objects
                    .iter()
                    .filter(|o| matches!(o.body, Body::Table(_)))
                {
                    for fk in foreign_keys(snap, o) {
                        let Some(f) = &fk.foreign else { continue };
                        if !self
                            .folding
                            .model_key(&f.table)
                            .eq(&self.folding.model_key(&obj.meta.name))
                            || self.folding.model_key(&f.schema) != self.folding.model_key(schema)
                        {
                            continue;
                        }
                        let cond = f
                            .columns
                            .iter()
                            .zip(&fk.columns)
                            .map(|(theirs, own)| {
                                format!("{{a}}.{} = {sq}.{}", self.ident(own), self.ident(theirs))
                            })
                            .collect::<Vec<_>>()
                            .join(" AND ");
                        found.push((o, s.name.as_str(), cond, fk.name.as_str()));
                    }
                }
            }
            for (table, table_schema, cond, fk) in found {
                if self.class_of(&table.meta.name).is_none() {
                    continue;
                }
                let alias = unique_alias(&table.meta.name, &mut used);
                let alias_ident = self.ident(&alias);
                let name = if self.on_path(table_schema).is_some() {
                    self.ident(&table.meta.name)
                } else {
                    self.qualified_ident(table_schema, &table.meta.name)
                };
                let text = format!(
                    "{name} {alias_ident} ON {}",
                    cond.replace("{a}", &alias_ident)
                );
                if !seen.insert(text.clone()) {
                    continue;
                }
                if let Some(i) = self.add(
                    CompletionKind::Snippet,
                    &table.meta.name,
                    text.clone(),
                    text,
                    0,
                ) {
                    i.detail = Some(format!("join by {}", key_detail(fk)));
                }
            }
        }
    }

    // ---- relations ----

    fn wanted_kind(&self, kind: ObjectKind) -> bool {
        match self.cur.clause {
            Clause::InsertTarget | Clause::UpdateTarget | Clause::DeleteTarget => {
                is_relation(kind) && is_writable(kind)
            }
            _ => is_relation(kind),
        }
    }

    fn relations(&mut self) {
        let snap: &'a crate::ModelSnapshot = self.a.snapshot();
        let clause = self.cur.clause;
        if matches!(clause, Clause::From | Clause::Join) {
            for cte in self.a.ctes_at(self.anchor) {
                let insert = self.ident(&cte.name);
                if let Some(i) =
                    self.add(CompletionKind::Cte, &cte.name, cte.name.clone(), insert, 0)
                {
                    i.detail = Some("with query".into());
                }
            }
        }
        let has_prefix = !self.cur.prefix.is_empty();
        for schema in &snap.database().schemas {
            let position = self.on_path(&schema.name);
            if position.is_none() && !has_prefix {
                continue;
            }
            if position.is_none() && system_schema(&schema.name) && !has_prefix {
                continue;
            }
            for o in &schema.objects {
                if !self.wanted_kind(o.meta.kind) {
                    continue;
                }
                let (label, insert, locality) = match position {
                    Some(p) => (o.meta.name.clone(), self.ident(&o.meta.name), 10 + p as u16),
                    None => (
                        format!("{}.{}", schema.name, o.meta.name),
                        self.qualified_ident(&schema.name, &o.meta.name),
                        100,
                    ),
                };
                let kind = relation_kind(o.meta.kind);
                if let Some(i) = self.add(kind, &o.meta.name, label, insert, locality) {
                    i.detail = Some(match o.meta.level {
                        saveslot_model::Level::Names => {
                            format!("{} (columns not loaded)", o.meta.kind.label())
                        }
                        _ => o.meta.kind.label().to_owned(),
                    });
                    i.documentation = o.meta.comment.clone();
                }
            }
        }
        self.schema_items(None);
    }

    fn schema_items(&mut self, only: Option<&str>) {
        let snap: &'a crate::ModelSnapshot = self.a.snapshot();
        for schema in &snap.database().schemas {
            if only.is_some_and(|o| o != schema.name) {
                continue;
            }
            if system_schema(&schema.name) && self.cur.prefix.is_empty() {
                continue;
            }
            let insert = self.ident(&schema.name);
            if let Some(i) = self.add(
                CompletionKind::Schema,
                &schema.name,
                schema.name.clone(),
                insert,
                150,
            ) {
                i.detail = Some("schema".into());
            }
        }
    }

    // ---- qualified names ----

    fn qualified(&mut self) {
        let snap: &'a crate::ModelSnapshot = self.a.snapshot();
        let q = self.cur.qualifier.clone();
        let Some(last) = q.last() else { return };
        let clause = self.cur.clause;
        let expression =
            clause.wants_expression() || self.cur.call.is_some() || clause == Clause::Other;
        if expression {
            let key = self.folding.key(last);
            let schema_key = q.len().checked_sub(2).map(|i| self.folding.key(&q[i]));
            let hit = self.sources.iter().find(|v| {
                v.source.name_key.as_deref() == Some(key.as_str())
                    && schema_key
                        .as_ref()
                        .is_none_or(|k| v.source.schema_key.as_ref() == Some(k))
            });
            if let Some(vs) = hit {
                let source = vs.source;
                for col in self.rich_columns(source) {
                    if col.hidden {
                        continue;
                    }
                    let insert = self.ident(&col.name);
                    if let Some(i) = self.add(
                        CompletionKind::Column,
                        &col.name,
                        col.name.clone(),
                        insert,
                        1,
                    ) {
                        i.detail = Some(col.ty_text.clone()).filter(|d| !d.is_empty());
                        i.documentation = col.doc.clone();
                    }
                    self.set_mismatch(&col.ty);
                }
                if clause == Clause::Select && self.cur.call.is_none() && self.cur.prefix.is_empty()
                {
                    let list = self.expansion(source, true);
                    if !list.is_empty() {
                        let n = list.matches(", ").count() + 1;
                        let mut item = CompletionItem {
                            kind: CompletionKind::Snippet,
                            label: "*".into(),
                            detail: Some(format!("expand to {n} columns")),
                            documentation: None,
                            insert_text: list,
                            replace: self.cur.qualifier_start..self.cur.replace.end,
                            caret: None,
                        };
                        item.replace.end = self.cur.replace.end;
                        self.out.push(Cand {
                            item,
                            class: 0,
                            locality: 0,
                            mismatch: 0,
                            usage: 0,
                            key: "*".into(),
                        });
                    }
                }
                return;
            }
        }
        // A schema: its relations (and, in an expression, its functions); or `schema.table.`.
        if q.len() == 1
            && let Some(schema) = snap.schema_name(&self.folding, last)
        {
            if expression || clause.wants_relation() {
                self.schema_relations(schema);
            }
            if expression {
                self.schema_functions(schema);
            }
            return;
        }
        if q.len() == 2
            && expression
            && let Some(object) = self.lookup(&q)
            && let Some(cols) = table_columns(object)
        {
            for c in cols.iter().filter(|c| !c.hidden) {
                let insert = self.ident(&c.name);
                if let Some(i) =
                    self.add(CompletionKind::Column, &c.name, c.name.clone(), insert, 1)
                {
                    i.detail = Some(c.type_name.clone());
                    i.documentation = c.comment.clone();
                }
            }
        }
    }

    fn schema_relations(&mut self, schema_name: &str) {
        let snap: &'a crate::ModelSnapshot = self.a.snapshot();
        let Some(schema) = snap
            .database()
            .schemas
            .iter()
            .find(|s| s.name == schema_name)
        else {
            return;
        };
        for o in &schema.objects {
            if !self.wanted_kind(o.meta.kind) && !is_relation(o.meta.kind) {
                continue;
            }
            let insert = self.ident(&o.meta.name);
            if let Some(i) = self.add(
                relation_kind(o.meta.kind),
                &o.meta.name,
                o.meta.name.clone(),
                insert,
                10,
            ) {
                i.detail = Some(o.meta.kind.label().to_owned());
                i.documentation = o.meta.comment.clone();
            }
        }
    }

    fn schema_functions(&mut self, schema_name: &str) {
        let snap: &'a crate::ModelSnapshot = self.a.snapshot();
        let Some(schema) = snap
            .database()
            .schemas
            .iter()
            .find(|s| s.name == schema_name)
        else {
            return;
        };
        let mut groups: Vec<(&str, Vec<&Object>)> = Vec::new();
        for o in schema.objects.iter().filter(|o| is_function(o.meta.kind)) {
            match groups.iter_mut().find(|(n, _)| *n == o.meta.name) {
                Some((_, v)) => v.push(o),
                None => groups.push((&o.meta.name, vec![o])),
            }
        }
        for (name, overloads) in groups {
            self.function_item(name, name.to_owned(), &overloads, 10);
        }
    }

    // ---- functions ----

    fn functions(&mut self) {
        let snap: &'a crate::ModelSnapshot = self.a.snapshot();
        let has_prefix = !self.cur.prefix.is_empty();
        let mut seen_bare: HashSet<String> = HashSet::new();
        for schema in &snap.database().schemas {
            let position = self.on_path(&schema.name);
            if position.is_none() && !has_prefix {
                continue;
            }
            let mut groups: Vec<(&str, Vec<&Object>)> = Vec::new();
            for o in schema.objects.iter().filter(|o| is_function(o.meta.kind)) {
                if self.class_of(&o.meta.name).is_none() {
                    continue;
                }
                match groups.iter_mut().find(|(n, _)| *n == o.meta.name) {
                    Some((_, v)) => v.push(o),
                    None => groups.push((&o.meta.name, vec![o])),
                }
            }
            for (name, overloads) in groups {
                let (label, locality) = match position {
                    Some(p) => {
                        seen_bare.insert(name.to_lowercase());
                        (name.to_owned(), 100 + p as u16)
                    }
                    None => (format!("{}.{name}", schema.name), 180),
                };
                self.function_item(name, label, &overloads, locality);
            }
        }
        for (name, args, returns) in BUILTINS {
            if seen_bare.contains(*name)
                || (self.dialect != Dialect::Sqlite && is_sqlite_only(name))
            {
                continue;
            }
            let insert = format!("{name}()");
            let caret = if args.is_empty() {
                None
            } else {
                Some(name.len() + 1)
            };
            let ty = builtin_function(name, &[]).unwrap_or(Ty::Unknown);
            let (name, args, returns) = (*name, *args, *returns);
            if let Some(i) = self.add(CompletionKind::Function, name, name.to_owned(), insert, 120)
            {
                i.detail = Some(format!("({args}) → {returns}"));
                i.documentation = Some("Built in".into());
                i.caret = caret;
            }
            self.set_mismatch(&ty);
        }
    }

    fn function_item(&mut self, name: &str, label: String, overloads: &[&Object], locality: u16) {
        let first = overloads[0];
        let (arguments, returns) = match &first.body {
            Body::Routine(r) => (r.arguments.trim().to_owned(), r.returns.clone()),
            _ => (String::new(), None),
        };
        let shown = arguments
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(&arguments)
            .to_owned();
        let call = if label.contains('.') {
            let (schema, _) = label.split_once('.').unwrap_or(("", ""));
            format!("{}.{}", self.ident(schema), self.ident(name))
        } else {
            self.ident(name)
        };
        let insert = format!("{call}()");
        let caret = (!shown.is_empty()).then(|| call.len() + 1);
        let more = if overloads.len() > 1 {
            format!(" (+{} more)", overloads.len() - 1)
        } else {
            String::new()
        };
        let ret = return_ty(returns.as_deref());
        let detail = format!(
            "({shown}){}{more}",
            returns
                .as_deref()
                .map(|r| format!(" → {r}"))
                .unwrap_or_default()
        );
        let doc = first.meta.comment.clone();
        if let Some(i) = self.add(CompletionKind::Function, name, label, insert, locality) {
            i.detail = Some(detail);
            i.documentation = doc;
            i.caret = caret;
        }
        self.set_mismatch(&ret);
    }

    // ---- INSERT / UPDATE ----

    fn insert_columns(&mut self) {
        let Some((target, _)) = self.cur.insert_target() else {
            return;
        };
        let Some(object) = self.lookup(&target) else {
            return;
        };
        let used: HashSet<String> = self
            .cur
            .names_in_open_list()
            .iter()
            .map(|n| self.folding.key(n))
            .collect();
        self.column_names(object, &used, true);
    }

    fn conflict_columns(&mut self) {
        let Some((target, _)) = self.cur.insert_target() else {
            return;
        };
        if let Some(object) = self.lookup(&target) {
            let used = HashSet::new();
            self.column_names(object, &used, false);
        }
    }

    fn column_names(&mut self, object: &Object, used: &HashSet<String>, with_all: bool) {
        let Some(columns) = table_columns(object) else {
            return;
        };
        let mut free = Vec::new();
        for (n, c) in columns.iter().enumerate() {
            if c.hidden || used.contains(&self.folding.key(&Name::exact(&c.name))) {
                continue;
            }
            free.push(self.ident(&c.name));
            let insert = self.ident(&c.name);
            if let Some(i) = self.add(
                CompletionKind::Column,
                &c.name,
                c.name.clone(),
                insert,
                1 + n as u16,
            ) {
                let mut detail = c.type_name.clone();
                let takes_null = match &object.body {
                    Body::Table(t) => t.takes_null(c),
                    _ => c.nullable,
                };
                if !takes_null {
                    detail.push_str(" not null");
                }
                if c.default.is_some() || c.generated.is_some() {
                    detail.push_str(" · has default");
                }
                i.detail = Some(detail);
                i.documentation = c.comment.clone();
            }
        }
        if with_all && free.len() > 1 && self.cur.prefix.is_empty() {
            let all = free.join(", ");
            if let Some(i) = self.add(CompletionKind::Snippet, "", all.clone(), all, 0) {
                i.detail = Some("all columns".into());
            }
        }
    }

    fn expects_assigned_column(&self) -> bool {
        let toks = &self.cur.toks;
        let after_key_update = toks.len() >= 2
            && toks[toks.len() - 1].is_word("update")
            && toks[toks.len() - 2].is_word("key");
        after_key_update || toks.last().is_some_and(|t| t.is_word("set") || t.is(","))
    }

    fn set_columns(&mut self) {
        let target = if self.cur.first_word() == "update" {
            self.cur.update_target()
        } else {
            self.cur.insert_target().map(|(t, _)| t)
        };
        if let Some(object) = target.and_then(|t| self.lookup(&t)) {
            let used = HashSet::new();
            self.column_names(object, &used, false);
        }
    }

    /// Inside `VALUES (`: a placeholder per column at the start of the row, and values for the
    /// column the caret is at.
    fn values_slot(&mut self) {
        let element = self.cur.values_element.unwrap_or(0);
        let columns = self.values_columns();
        if element == 0
            && self.cur.prefix.is_empty()
            && let Some(cols) = columns.as_ref().filter(|c| c.len() > 1)
        {
            let text = cols
                .iter()
                .map(|c| {
                    if c.default.is_some() || c.generated.is_some() {
                        "DEFAULT"
                    } else {
                        "NULL"
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let names = cols
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            if let Some(i) = self.add(
                CompletionKind::Snippet,
                "",
                format!("values for {names}"),
                text,
                0,
            ) {
                i.detail = Some("one placeholder per column".into());
            }
        }
        if let Some(col) = columns.as_ref().and_then(|c| c.get(element)) {
            self.expected = Ty::from_type_name(&col.type_name);
            let note = format!("{} {}", col.name, col.type_name);
            let has_default = col.default.is_some() || col.generated.is_some();
            self.keyword_list(&["DEFAULT"], 1);
            if let Some(c) = self.out.last_mut() {
                c.item.detail = Some(if has_default {
                    format!("column default · {note}")
                } else {
                    note
                });
            }
        }
        self.functions();
        self.keyword_list(&["NULL", "TRUE", "FALSE", "CASE"], 150);
    }

    fn values_columns(&self) -> Option<Vec<Column>> {
        let (target, listed) = self.cur.insert_target()?;
        let object = self.lookup(&target)?;
        let all = table_columns(object)?;
        Some(match listed {
            Some(names) => names
                .iter()
                .filter_map(|n| {
                    all.iter()
                        .find(|c| self.folding.matches(&c.name, n))
                        .cloned()
                })
                .collect(),
            None => all.iter().filter(|c| !c.hidden).cloned().collect(),
        })
    }

    // ---- expected type ----

    fn expected_type(&self) -> Ty {
        if let Some(call) = &self.cur.call {
            return self.argument_type(&call.name, call.arg);
        }
        // `a = |`: the type of the column on the left.
        let n = self.cur.toks.len();
        if n >= 2 && self.cur.qualifier.is_empty() {
            let op = &self.cur.toks[n - 1];
            let comparison = op.kind == TokenKind::Operator
                && matches!(
                    op.text.as_str(),
                    "=" | "<>" | "!=" | "<" | "<=" | ">" | ">="
                );
            if comparison {
                let mut start = n - 2;
                if self.cur.toks[start].name().is_some() {
                    while start >= 2
                        && self.cur.toks[start - 1].is(".")
                        && self.cur.toks[start - 2].name().is_some()
                    {
                        start -= 2;
                    }
                    if let Some((chain, _)) = chain_from(&self.cur.toks, start) {
                        return self.column_type(&chain);
                    }
                }
            }
        }
        Ty::Unknown
    }

    fn column_type(&self, chain: &[Name]) -> Ty {
        let Some(name) = chain.last() else {
            return Ty::Unknown;
        };
        let qualifier = chain
            .len()
            .checked_sub(2)
            .map(|i| self.folding.key(&chain[i]));
        for vs in &self.sources {
            if qualifier
                .as_ref()
                .is_some_and(|q| vs.source.name_key.as_ref() != Some(q))
            {
                continue;
            }
            if let Some(c) = vs
                .source
                .columns
                .iter()
                .find(|c| self.folding.matches(&c.name, name))
            {
                return c.ty.clone();
            }
        }
        Ty::Unknown
    }

    fn argument_type(&self, name: &[Name], arg: usize) -> Ty {
        let mut found: Option<Ty> = None;
        for o in self.routines_named(name) {
            let Body::Routine(r) = &o.body else { continue };
            let sigs = parse_arguments(&r.arguments);
            let ty = sigs
                .get(arg)
                .or_else(|| sigs.last().filter(|s| s.variadic))
                .map(|s| s.ty.clone())
                .unwrap_or(Ty::Unknown);
            match &found {
                Some(f) if *f != ty => return Ty::Unknown,
                _ => found = Some(ty),
            }
        }
        found.unwrap_or(Ty::Unknown)
    }

    fn routines_named(&self, name: &[Name]) -> Vec<&'a Object> {
        let snap: &'a crate::ModelSnapshot = self.a.snapshot();
        let Some(last) = name.last() else {
            return Vec::new();
        };
        let schemas: Vec<&str> = match name.len().checked_sub(2).and_then(|i| name.get(i)) {
            Some(s) => snap.schema_name(&self.folding, s).into_iter().collect(),
            None => self.path.iter().map(String::as_str).collect(),
        };
        let routine = |k: ObjectKind| is_function(k) || k == ObjectKind::Procedure;
        schemas
            .into_iter()
            .flat_map(|s| snap.find(&self.folding, s, last, routine))
            .collect()
    }

    // ---- parameter info ----

    fn signature(&self, name: &[Name], arg: usize) -> Option<SignatureHelp> {
        let display = name.last()?.text.clone();
        let mut signatures = Vec::new();
        let mut arities = Vec::new();
        for o in self.routines_named(name) {
            let Body::Routine(r) = &o.body else { continue };
            let args = r
                .arguments
                .trim()
                .strip_prefix('(')
                .and_then(|s| s.strip_suffix(')'))
                .unwrap_or(r.arguments.trim());
            let (sig, variadic) = build_signature(&o.meta.name, args, r.returns.as_deref());
            arities.push((sig.parameters.len(), variadic));
            signatures.push(sig);
        }
        if signatures.is_empty() {
            let lower = display.to_ascii_lowercase();
            let (n, args, returns) = BUILTINS.iter().find(|(n, _, _)| *n == lower)?;
            let (sig, variadic) = build_signature(n, args, Some(returns));
            arities.push((sig.parameters.len(), variadic));
            signatures.push(sig);
        }
        let active_signature = arities
            .iter()
            .position(|(n, variadic)| *n > arg || *variadic)
            .unwrap_or(0);
        let count = arities[active_signature].0;
        Some(SignatureHelp {
            signatures,
            active_signature,
            active_parameter: arg.min(count.saturating_sub(1)),
        })
    }
}

/// `name(a integer, b text) → text`, and the byte range of each parameter in it.
fn build_signature(name: &str, arguments: &str, returns: Option<&str>) -> (Signature, bool) {
    let mut label = format!("{name}(");
    let mut parameters = Vec::new();
    let mut variadic = false;
    if !arguments.trim().is_empty() {
        for (i, part) in split_top_level(arguments).into_iter().enumerate() {
            if i > 0 {
                label.push_str(", ");
            }
            let part = part.trim();
            variadic |= part.to_ascii_lowercase().starts_with("variadic ");
            let start = label.len();
            label.push_str(part);
            parameters.push(start..label.len());
        }
    }
    label.push(')');
    if let Some(r) = returns {
        label.push_str(" → ");
        label.push_str(r);
    }
    (Signature { label, parameters }, variadic)
}

/// `name` as it is written in `dialect`: bare where that means the same name, else (or when
/// `quoted`) in quotes.
pub(crate) fn written_name(dialect: Dialect, name: &str, quoted: bool) -> String {
    let mysql = matches!(dialect, Dialect::MySql(_));
    let keeps_case = dialect == Dialect::Sqlite || mysql;
    let simple = !name.is_empty()
        && name.chars().enumerate().all(|(i, c)| {
            c == '_'
                || c.is_ascii_lowercase()
                || (keeps_case && c.is_ascii_uppercase())
                || (i > 0 && (c.is_ascii_digit() || c == '$'))
        });
    if simple && is_name(name) && !quoted {
        name.to_owned()
    } else if mysql {
        // A double quote is a string to MySQL unless `ANSI_QUOTES` is on; backticks always work.
        format!("`{}`", name.replace('`', "``"))
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

fn relation_kind(kind: ObjectKind) -> CompletionKind {
    match kind {
        ObjectKind::View | ObjectKind::MaterializedView => CompletionKind::View,
        _ => CompletionKind::Table,
    }
}

fn is_sqlite_only(name: &str) -> bool {
    matches!(
        name,
        "ifnull" | "iif" | "strftime" | "typeof" | "group_concat"
    )
}

/// `order_items` → `oi`; a number is added when the abbreviation is taken.
fn unique_alias(table: &str, used: &mut HashSet<String>) -> String {
    let base: String = table
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|w| w.chars().next())
        .collect::<String>()
        .to_lowercase();
    let base = if base.is_empty() {
        "t".to_owned()
    } else {
        base
    };
    let mut alias = base.clone();
    let mut n = 1;
    while used.contains(&alias) || !is_name(&alias) {
        n += 1;
        alias = format!("{base}{n}");
    }
    used.insert(alias.clone());
    alias
}

struct RichColumn {
    name: String,
    ty_text: String,
    ty: Ty,
    hidden: bool,
    doc: Option<String>,
}

struct SelItem {
    text: String,
    alias: Option<String>,
    aggregated: bool,
    star: bool,
}
