//! In-file refactorings (Phase 15g, ADR-074): pure functions from an analysis and a position to
//! text edits, or to the reason the refactoring is refused. Nothing here touches the editor.
//!
//! Every refactoring keeps what the statement means: the same rows with the same column names.
//! Where a rename would change an output name, an alias with the old name is added.

use std::ops::Range;

use saveslot_sql::ast::{AstNode, ColumnRef, Cte, SelectStmt, TableRef, ident_text};
use saveslot_sql::{SyntaxKind, SyntaxNode, SyntaxToken, is_name};

use crate::analysis::Analysis;
use crate::classify::node_range;
use crate::format::TextEdit;
use crate::scope::{CteDef, RefKind, Resolved, Scope, Source, SourceKind};

/// Why a refactoring was not done. Shown to the user as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl Refusal {
    pub(crate) fn new(s: impl Into<String>) -> Self {
        Refusal(s.into())
    }
}

type Done = Result<Vec<TextEdit>, Refusal>;

/// What a rename would change, for the dialog's title and its starting text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameTarget {
    /// The name at the caret, as the text spells it.
    pub range: Range<usize>,
    pub name: String,
    pub what: RenameKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameKind {
    Alias,
    Cte,
    CteColumn,
}

impl RenameKind {
    pub fn label(self) -> &'static str {
        match self {
            RenameKind::Alias => "alias",
            RenameKind::Cte => "WITH query",
            RenameKind::CteColumn => "WITH query column",
        }
    }
}

// ---- names ------------------------------------------------------------------------------------

fn is_ident_token(t: &SyntaxToken) -> bool {
    matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT)
}

fn tok_range(t: &SyntaxToken) -> Range<usize> {
    usize::from(t.text_range().start())..usize::from(t.text_range().end())
}

/// How the engines compare an identifier: unquoted names fold to lower case.
fn key(t: &SyntaxToken) -> String {
    if t.kind() == SyntaxKind::QUOTED_IDENT {
        ident_text(t)
    } else {
        t.text().to_lowercase()
    }
}

/// The qualifier of a name: everything before the column, and for `t.*` the `t`.
fn qualifier_of(cr: &ColumnRef) -> Vec<SyntaxToken> {
    if cr.is_star() {
        cr.parts()
    } else {
        cr.qualifier()
    }
}

fn key_of(name: &str) -> String {
    name.to_lowercase()
}

/// The identifier as it must be written: bare when that means the same, quoted otherwise.
pub fn render_ident(name: &str) -> String {
    let plain = !name.is_empty()
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '$')
        && is_name(name);
    if plain {
        name.to_owned()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

fn ident_at(a: &Analysis, at: usize) -> Option<SyntaxToken> {
    let root = a.syntax();
    let pick = |offset: usize| {
        let token = root.token_at_offset(u32::try_from(offset).ok()?.into());
        token.into_iter().find(is_ident_token)
    };
    pick(at).or_else(|| at.checked_sub(1).and_then(pick))
}

fn scope_of<'a>(a: &'a Analysis, source: &Source) -> Option<&'a Scope> {
    a.scopes()
        .iter()
        .find(|s| s.sources.iter().any(|x| std::ptr::eq(x, source)))
}

/// The source the qualifier token `t` of a column name stands for.
fn source_for<'a>(a: &'a Analysis, t: &SyntaxToken) -> Option<&'a Source> {
    let k = key(t);
    a.sources_at(tok_range(t).start)
        .into_iter()
        .find(|v| v.source.name.as_deref().is_some_and(|n| key_of(n) == k))
        .map(|v| v.source)
}

fn is_alias_decl(a: &Analysis, decl: &Range<usize>) -> bool {
    a.aliased_sources().iter().any(|(_, d)| d == decl)
}

fn cte_node(a: &Analysis, decl: &Range<usize>) -> Option<Cte> {
    a.syntax()
        .descendants()
        .filter_map(Cte::cast)
        .find(|c| c.name().is_some_and(|n| tok_range(&n) == *decl))
}

fn cte_def_by_name<'a>(a: &'a Analysis, name: &str, at: usize) -> Option<&'a CteDef> {
    let k = key_of(name);
    a.ctes_at(at).into_iter().find(|c| key_of(&c.name) == k)
}

// ---- rename -----------------------------------------------------------------------------------

/// What a rename at `at` would rename, or the reason it cannot.
pub fn rename_target(a: &Analysis, at: usize) -> Result<RenameTarget, Refusal> {
    let t = ident_at(a, at).ok_or_else(|| {
        Refusal::new("Put the caret on an alias, a WITH query or one of its columns.")
    })?;
    let range = tok_range(&t);
    let name = ident_text(&t);
    let target = |what| RenameTarget {
        range: range.clone(),
        name: name.clone(),
        what,
    };

    if is_alias_decl(a, &range) {
        return Ok(target(RenameKind::Alias));
    }
    if cte_node(a, &range).is_some() {
        return Ok(target(RenameKind::Cte));
    }
    // A qualifier of a column name, or a table name that is a WITH query.
    if let Some(cr) = t.parent().and_then(ColumnRef::cast) {
        let qualifier = qualifier_of(&cr);
        if qualifier.iter().any(|q| tok_range(q) == range) {
            return match qualifier.len() {
                1 => {
                    let s = source_for(a, &t)
                        .ok_or_else(|| Refusal::new("That name is not an alias of this query."))?;
                    match (&s.decl, &s.kind) {
                        (Some(d), _) if is_alias_decl(a, d) => Ok(target(RenameKind::Alias)),
                        (_, SourceKind::Cte(_)) => Ok(target(RenameKind::Cte)),
                        _ => Err(Refusal::new(
                            "That is a table name. Renaming a table in the database is a separate command.",
                        )),
                    }
                }
                _ => Err(Refusal::new(
                    "That is a schema or table name, not an alias.",
                )),
            };
        }
        if cr.name().is_some_and(|n| tok_range(&n) == range)
            && let Some(r) = a.reference_at(range.start)
            && matches!(r.resolved, Resolved::CteColumn { .. })
        {
            return Ok(target(RenameKind::CteColumn));
        }
    }
    if let Some(r) = a
        .references()
        .iter()
        .find(|r| r.kind == RefKind::Relation && r.range == range)
        && matches!(r.resolved, Resolved::Cte { .. })
    {
        return Ok(target(RenameKind::Cte));
    }
    if cte_column_decl(a, &t).is_some() {
        return Ok(target(RenameKind::CteColumn));
    }
    Err(Refusal::new(
        "Only aliases, WITH queries and the columns of a WITH query can be renamed here.",
    ))
}

pub fn rename(a: &Analysis, at: usize, new_name: &str) -> Done {
    let new_name = new_name.trim();
    if new_name.is_empty() {
        return Err(Refusal::new("The new name is empty."));
    }
    if new_name.contains('\0') || new_name.contains('\n') {
        return Err(Refusal::new(
            "The new name has a character a name cannot have.",
        ));
    }
    let target = rename_target(a, at)?;
    let written = render_ident(new_name);
    let new_key = key_of(new_name);
    let t = ident_at(a, at).ok_or_else(|| Refusal::new("The caret is not on a name."))?;
    let mut edits = match target.what {
        RenameKind::Alias => rename_alias(a, &t, &written, &new_key)?,
        RenameKind::Cte => rename_cte(a, &t, &written, &new_key)?,
        RenameKind::CteColumn => rename_cte_column(a, &t, new_name, &written, &new_key)?,
    };
    edits.retain(|e| a.text().get(e.range.clone()) != Some(e.text.as_str()));
    edits.sort_by_key(|e| (e.range.start, e.range.end));
    edits.dedup();
    Ok(edits)
}

fn replace(range: Range<usize>, text: &str) -> TextEdit {
    TextEdit {
        range,
        text: text.to_owned(),
    }
}

/// The alias declaration `t` stands for.
fn alias_source<'a>(a: &'a Analysis, t: &SyntaxToken) -> Option<(&'a Source, Range<usize>)> {
    let range = tok_range(t);
    if let Some((s, d)) = a.aliased_sources().into_iter().find(|(_, d)| *d == range) {
        return Some((s, d));
    }
    let s = source_for(a, t)?;
    let d = s.decl.clone().filter(|d| is_alias_decl(a, d))?;
    Some((s, d))
}

fn rename_alias(a: &Analysis, t: &SyntaxToken, written: &str, new_key: &str) -> Done {
    let (source, decl) = alias_source(a, t)
        .ok_or_else(|| Refusal::new("That alias is not defined in this query."))?;
    if let Some(scope) = scope_of(a, source)
        && let Some(other) = scope.sources.iter().find(|s| {
            !std::ptr::eq(*s, source) && s.name.as_deref().is_some_and(|n| key_of(n) == new_key)
        })
    {
        return Err(Refusal::new(format!(
            "`{}` is already used in this query.",
            other.name.clone().unwrap_or_default()
        )));
    }
    // A name of an enclosing query would be hidden, and its uses in here would silently change.
    if let Some(v) = a.sources_at(decl.start).into_iter().find(|v| {
        !std::ptr::eq(v.source, source)
            && v.source
                .name
                .as_deref()
                .is_some_and(|n| key_of(n) == new_key)
    }) {
        return Err(Refusal::new(format!(
            "`{}` is already used by an enclosing query.",
            v.source.name.clone().unwrap_or_default()
        )));
    }
    let mut edits = vec![replace(decl.clone(), written)];
    for cr in a.syntax().descendants().filter_map(ColumnRef::cast) {
        let q = qualifier_of(&cr);
        let [first] = q.as_slice() else { continue };
        if source_for(a, first).is_some_and(|s| std::ptr::eq(s, source)) {
            edits.push(replace(tok_range(first), written));
        }
    }
    Ok(edits)
}

fn rename_cte(a: &Analysis, t: &SyntaxToken, written: &str, new_key: &str) -> Done {
    let range = tok_range(t);
    // The definition this name leads to.
    let decl = if cte_node(a, &range).is_some() {
        range.clone()
    } else if let Some(cr) = t.parent().and_then(ColumnRef::cast) {
        let _ = cr;
        let s = source_for(a, t)
            .ok_or_else(|| Refusal::new("That name is not defined in this query."))?;
        let SourceKind::Cte(name) = &s.kind else {
            return Err(Refusal::new("That name is not a WITH query."));
        };
        cte_def_by_name(a, name, range.start)
            .map(|c| c.decl.clone())
            .ok_or_else(|| Refusal::new("The WITH query is not visible here."))?
    } else {
        cte_def_by_name(a, &ident_text(t), range.start)
            .map(|c| c.decl.clone())
            .ok_or_else(|| Refusal::new("The WITH query is not visible here."))?
    };
    let def_node =
        cte_node(a, &decl).ok_or_else(|| Refusal::new("The WITH query was not found."))?;
    // Another WITH query with that name where this one is visible.
    for other in a.ctes_at(decl.start).into_iter().chain(a.ctes_at(decl.end)) {
        if other.decl != decl && key_of(&other.name) == new_key {
            return Err(Refusal::new(format!(
                "`{}` is already a WITH query here.",
                other.name
            )));
        }
    }
    let statement = def_node
        .syntax()
        .ancestors()
        .last()
        .map(|n| node_range(&n))
        .unwrap_or(0..a.text().len());
    // The name would hide a table of the same name that the statement reads.
    if a.references().iter().any(|r| {
        r.kind == RefKind::Relation
            && statement.contains(&r.range.start)
            && matches!(r.resolved, Resolved::Object(_))
            && a.text().get(r.range.clone()).is_some_and(|w| {
                key_of(w.rsplit('.').next().unwrap_or(w).trim_matches('"')) == new_key
            })
    }) {
        return Err(Refusal::new(format!(
            "`{new_key}` is a table this statement reads; the WITH query would hide it."
        )));
    }
    let mut edits = vec![replace(decl.clone(), written)];
    let mut uses = Vec::new();
    for r in a
        .references()
        .iter()
        .filter(|r| r.kind == RefKind::Relation && matches!(r.resolved, Resolved::Cte { .. }))
    {
        let Some(w) = a.text().get(r.range.clone()) else {
            continue;
        };
        if cte_def_by_name(a, w, r.range.start).is_some_and(|c| c.decl == decl) {
            uses.push(r.range.clone());
        }
    }
    for u in &uses {
        edits.push(replace(u.clone(), written));
    }
    // `w.col` when the WITH query is read without an alias.
    for cr in a.syntax().descendants().filter_map(ColumnRef::cast) {
        let q = qualifier_of(&cr);
        let [first] = q.as_slice() else { continue };
        if let Some(s) = source_for(a, first)
            && matches!(s.kind, SourceKind::Cte(_))
            && s.decl.as_ref().is_some_and(|d| uses.contains(d))
        {
            edits.push(replace(tok_range(first), written));
        }
    }
    Ok(edits)
}

/// Where the column named by `t` is declared in a WITH query.
struct ColumnDecl {
    cte: Range<usize>,
    index: usize,
}

fn cte_column_decl(a: &Analysis, t: &SyntaxToken) -> Option<ColumnDecl> {
    let range = tok_range(t);
    for cte in a.syntax().descendants().filter_map(Cte::cast) {
        let name = cte.name()?;
        if let Some(list) = cte.columns()
            && let Some(i) = list.names().position(|n| tok_range(&n) == range)
        {
            return Some(ColumnDecl {
                cte: tok_range(&name),
                index: i,
            });
        }
        if cte.columns().is_none()
            && let Some(alias) = t.parent().filter(|p| p.kind() == SyntaxKind::ALIAS)
            && let Some(query) = cte.query()
            && let Some(item) = first_core_items(&query).iter().position(|it| {
                it.children()
                    .any(|c| c.kind() == SyntaxKind::ALIAS && node_range(&c) == node_range(&alias))
            })
        {
            return Some(ColumnDecl {
                cte: tok_range(&name),
                index: item,
            });
        }
    }
    // An unaliased item of a WITH query without a column list: `SELECT id FROM …`.
    let item = t
        .parent()?
        .ancestors()
        .find(|n| n.kind() == SyntaxKind::SELECT_ITEM)?;
    if item.children().count() != 1
        || ColumnRef::cast(item.children().next()?)?
            .name()
            .is_none_or(|n| tok_range(&n) != range)
    {
        return None;
    }
    for cte in a.syntax().descendants().filter_map(Cte::cast) {
        let (Some(name), None, Some(query)) = (cte.name(), cte.columns(), cte.query()) else {
            continue;
        };
        if let Some(index) = first_core_items(&query)
            .iter()
            .position(|it| node_range(it) == node_range(&item))
        {
            return Some(ColumnDecl {
                cte: tok_range(&name),
                index,
            });
        }
    }
    None
}

/// The select items of the first `SELECT` of a query (the one that names the columns of a union).
fn first_core_items(q: &SelectStmt) -> Vec<SyntaxNode> {
    q.syntax()
        .descendants()
        .find(|n| n.kind() == SyntaxKind::SELECT_CORE)
        .and_then(|core| {
            core.children()
                .find(|c| c.kind() == SyntaxKind::SELECT_CLAUSE)
        })
        .map(|clause| {
            clause
                .children()
                .filter(|c| c.kind() == SyntaxKind::SELECT_ITEM)
                .collect()
        })
        .unwrap_or_default()
}

fn rename_cte_column(
    a: &Analysis,
    t: &SyntaxToken,
    new_name: &str,
    written: &str,
    new_key: &str,
) -> Done {
    let range = tok_range(t);
    // Which WITH query and which column.
    let (decl, column) = if let Some(d) = cte_column_decl(a, t) {
        let def = a
            .ctes_at(d.cte.start)
            .into_iter()
            .find(|c| c.decl == d.cte)
            .ok_or_else(|| Refusal::new("The WITH query was not found."))?;
        let col = def
            .columns
            .get(d.index)
            .map(|c| c.name.clone())
            .ok_or_else(|| Refusal::new("The column was not found."))?;
        (d.cte, col)
    } else {
        let r = a
            .reference_at(range.start)
            .ok_or_else(|| Refusal::new("That name is not a column of a WITH query."))?;
        let Resolved::CteColumn { cte, name, .. } = &r.resolved else {
            return Err(Refusal::new("That name is not a column of a WITH query."));
        };
        let def = cte_def_by_name(a, cte, range.start)
            .ok_or_else(|| Refusal::new("The WITH query is not visible here."))?;
        (def.decl.clone(), name.clone())
    };
    let def = a
        .ctes_at(decl.start)
        .into_iter()
        .find(|c| c.decl == decl)
        .ok_or_else(|| Refusal::new("The WITH query was not found."))?;
    if !def.complete {
        return Err(Refusal::new(
            "The columns of this WITH query are not known yet.",
        ));
    }
    let old_key = key_of(&column);
    let index = def
        .columns
        .iter()
        .position(|c| key_of(&c.name) == old_key)
        .ok_or_else(|| Refusal::new("The column was not found."))?;
    if def
        .columns
        .iter()
        .enumerate()
        .any(|(i, c)| i != index && key_of(&c.name) == new_key)
    {
        return Err(Refusal::new(format!(
            "The WITH query already has a column `{new_name}`."
        )));
    }
    let node = cte_node(a, &decl).ok_or_else(|| Refusal::new("The WITH query was not found."))?;
    // Reading the WITH query with `*` would show the new name in the result: say so, do nothing.
    if reads_with_star(a, &decl) {
        return Err(Refusal::new(
            "The WITH query is read with `*`, so the new name would show in the result. Expand the `*` first.",
        ));
    }
    let mut edits = Vec::new();
    // The declaration.
    if let Some(list) = node.columns() {
        let name = list
            .names()
            .nth(index)
            .ok_or_else(|| Refusal::new("The column list is shorter than the query."))?;
        edits.push(replace(tok_range(&name), written));
    } else {
        let query = node
            .query()
            .ok_or_else(|| Refusal::new("The WITH query has no body yet."))?;
        let items = first_core_items(&query);
        let item = items
            .get(index)
            .ok_or_else(|| Refusal::new("The column is not in the select list."))?;
        match item.children().find(|c| c.kind() == SyntaxKind::ALIAS) {
            Some(alias) => {
                let name = alias
                    .children_with_tokens()
                    .filter_map(|e| e.into_token())
                    .filter(is_ident_token)
                    .last()
                    .ok_or_else(|| Refusal::new("The alias has no name."))?;
                edits.push(replace(tok_range(&name), written));
            }
            None => {
                let end = node_range(item).end;
                edits.push(replace(end..end, &format!(" AS {written}")));
            }
        }
    }
    // The uses; a bare `col` in a select list keeps its output name.
    for r in a.references().iter().filter(|r| r.kind == RefKind::Column) {
        let Resolved::CteColumn { cte, name, .. } = &r.resolved else {
            continue;
        };
        if key_of(name) != old_key
            || !cte_def_by_name(a, cte, r.range.start).is_some_and(|c| c.decl == decl)
        {
            continue;
        }
        let parts = crate::insight::name_parts(a, &r.range);
        let Some(last) = parts.last() else { continue };
        edits.push(replace(last.range.clone(), written));
        if let Some(item) = a
            .syntax()
            .descendants()
            .find(|n| n.kind() == SyntaxKind::SELECT_ITEM && node_range(n).contains(&r.range.start))
        {
            let bare = item.children().count() == 1
                && node_range(&item.children().next().unwrap_or(item.clone())) == r.range;
            if bare && let Some(old) = a.text().get(last.range.clone()) {
                edits.push(replace(
                    node_range(&item).end..node_range(&item).end,
                    &format!(" AS {}", render_ident(&ident_of_text(old))),
                ));
            }
        }
    }
    Ok(edits)
}

fn ident_of_text(written: &str) -> String {
    written.trim_matches('"').replace("\"\"", "\"")
}

fn reads_with_star(a: &Analysis, decl: &Range<usize>) -> bool {
    a.syntax()
        .descendants()
        .filter_map(ColumnRef::cast)
        .filter(ColumnRef::is_star)
        .any(|cr| {
            let at = node_range(cr.syntax()).start;
            match qualifier_of(&cr).first() {
                Some(q) => source_for(a, q).is_some_and(|s| source_is_cte(a, s, decl, at)),
                None => a
                    .sources_at(at)
                    .into_iter()
                    .filter(|v| v.depth == 0)
                    .any(|v| source_is_cte(a, v.source, decl, at)),
            }
        })
        || a.syntax()
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::STAR_EXPR)
            .any(|n| {
                let at = node_range(&n).start;
                a.sources_at(at)
                    .into_iter()
                    .filter(|v| v.depth == 0)
                    .any(|v| source_is_cte(a, v.source, decl, at))
            })
}

fn source_is_cte(a: &Analysis, s: &Source, decl: &Range<usize>, at: usize) -> bool {
    matches!(&s.kind, SourceKind::Cte(name) if cte_def_by_name(a, name, at).is_some_and(|c| c.decl == *decl))
}

// ---- introduce alias --------------------------------------------------------------------------

/// Gives the table at `at` a short alias and writes it in front of the columns that name the
/// table.
pub fn introduce_alias(a: &Analysis, at: usize) -> Done {
    let range = at..at;
    let action = crate::inspect::code_actions(a, &[], range)
        .into_iter()
        .find(|c| c.title.starts_with("Add alias"))
        .ok_or_else(|| Refusal::new("Put the caret on a table in FROM that has no alias."))?;
    Ok(action.edits)
}

// ---- expand and collapse `*` ------------------------------------------------------------------

fn star_item(a: &Analysis, at: usize) -> Option<SyntaxNode> {
    a.syntax()
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::SELECT_ITEM)
        .filter(|n| {
            let r = node_range(n);
            r.start <= at && at <= r.end
        })
        .min_by_key(|n| node_range(n).len())
        .filter(|n| {
            n.children().next().is_some_and(|c| {
                c.kind() == SyntaxKind::STAR_EXPR
                    || ColumnRef::cast(c).is_some_and(|cr| cr.is_star())
            })
        })
}

/// `*` or `t.*` at `at`, replaced by the columns the model says they stand for.
pub fn expand_star(a: &Analysis, at: usize) -> Done {
    let item =
        star_item(a, at).ok_or_else(|| Refusal::new("Put the caret on a `*` in a select list."))?;
    let expr = item
        .children()
        .next()
        .ok_or_else(|| Refusal::new("The select item is empty."))?;
    let qualifier = ColumnRef::cast(expr.clone()).and_then(|cr| qualifier_of(&cr).first().cloned());
    let start = node_range(&item).start;
    let visible: Vec<_> = a
        .sources_at(start)
        .into_iter()
        .filter(|v| v.depth == 0)
        .collect();
    let chosen: Vec<&Source> = match &qualifier {
        Some(q) => {
            let s = source_for(a, q)
                .ok_or_else(|| Refusal::new("That name is not a table of this query."))?;
            vec![s]
        }
        None => visible.iter().map(|v| v.source).collect(),
    };
    if chosen.is_empty() {
        return Err(Refusal::new(
            "This query has no FROM clause: there are no columns to expand.",
        ));
    }
    let multiple = qualifier.is_some() || chosen.len() > 1;
    let mut parts = Vec::new();
    for s in chosen {
        if !s.complete || matches!(s.kind, SourceKind::Unknown) {
            return Err(Refusal::new(
                "The columns of a table here are not loaded yet.",
            ));
        }
        if !s.merged.is_empty() {
            return Err(Refusal::new(
                "A USING or NATURAL join shows its shared columns once; list the columns by hand.",
            ));
        }
        let prefix = s
            .name
            .as_deref()
            .map(render_ident_written)
            .unwrap_or_default();
        for c in s.columns.iter().filter(|c| !c.hidden) {
            let col = render_ident(&c.name);
            parts.push(if multiple && !prefix.is_empty() {
                format!("{prefix}.{col}")
            } else {
                col
            });
        }
    }
    if parts.is_empty() {
        return Err(Refusal::new("There are no columns to expand."));
    }
    Ok(vec![replace(node_range(&item), &parts.join(", "))])
}

/// A name the way the text already spells it when it is a plain word.
fn render_ident_written(name: &str) -> String {
    render_ident(name)
}

/// A select list that is every column of the one table, in order, replaced by `*`.
pub fn collapse_to_star(a: &Analysis, at: usize) -> Done {
    let clause = a
        .syntax()
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::SELECT_CLAUSE)
        .filter(|n| {
            let r = node_range(n);
            r.start <= at && at <= r.end
        })
        .min_by_key(|n| node_range(n).len())
        .ok_or_else(|| Refusal::new("Put the caret in a select list."))?;
    let items: Vec<SyntaxNode> = clause
        .children()
        .filter(|c| c.kind() == SyntaxKind::SELECT_ITEM)
        .collect();
    if items.is_empty() {
        return Err(Refusal::new("The select list is empty."));
    }
    let start = node_range(&clause).start;
    let sources: Vec<_> = a
        .sources_at(start)
        .into_iter()
        .filter(|v| v.depth == 0)
        .collect();
    let [only] = sources.as_slice() else {
        return Err(Refusal::new(
            "`*` is only offered for a query over one table.",
        ));
    };
    let source = only.source;
    if !source.complete {
        return Err(Refusal::new("The columns of the table are not loaded yet."));
    }
    let mut names = Vec::new();
    for item in &items {
        // A bare column, optionally qualified with the one table, and nothing else.
        let mut kids = item.children();
        let (Some(expr), None) = (kids.next(), kids.next()) else {
            return Err(Refusal::new("Only plain columns can be collapsed to `*`."));
        };
        let Some(cr) = ColumnRef::cast(expr) else {
            return Err(Refusal::new("Only plain columns can be collapsed to `*`."));
        };
        if cr.is_star() || item.children().any(|c| c.kind() == SyntaxKind::ALIAS) {
            return Err(Refusal::new("Only plain columns can be collapsed to `*`."));
        }
        if let Some(q) = qualifier_of(&cr).first()
            && !source_for(a, q).is_some_and(|s| std::ptr::eq(s, source))
        {
            return Err(Refusal::new("A column belongs to another table."));
        }
        names.push(cr.name().map(|n| key(&n)).unwrap_or_default());
    }
    let all: Vec<String> = source
        .columns
        .iter()
        .filter(|c| !c.hidden)
        .map(|c| key_of(&c.name))
        .collect();
    if names != all {
        return Err(Refusal::new(
            "The select list is not every column of the table in the table's order.",
        ));
    }
    let (first, last) = (
        node_range(&items[0]).start,
        node_range(&items[items.len() - 1]).end,
    );
    Ok(vec![replace(first..last, "*")])
}

// ---- extract and inline -----------------------------------------------------------------------

/// The statement's own WITH clause and where a new WITH query would go.
fn statement_of(n: &SyntaxNode) -> Option<SyntaxNode> {
    n.ancestors()
        .filter(|a| {
            matches!(
                a.kind(),
                SyntaxKind::SELECT_STMT
                    | SyntaxKind::INSERT_STMT
                    | SyntaxKind::UPDATE_STMT
                    | SyntaxKind::DELETE_STMT
            )
        })
        .last()
}

fn subquery_at(a: &Analysis, at: usize) -> Option<SyntaxNode> {
    a.syntax()
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::SELECT_STMT)
        .filter(|n| {
            n.parent().is_some_and(|p| {
                matches!(
                    p.kind(),
                    SyntaxKind::SUBQUERY_REF | SyntaxKind::SUBQUERY_EXPR | SyntaxKind::EXISTS_EXPR
                )
            })
        })
        .filter(|n| {
            let r = node_range(n);
            r.start <= at && at <= r.end
        })
        .min_by_key(|n| node_range(n).len())
}

/// A name for the new WITH query that nothing in the file uses.
fn fresh_name(a: &Analysis, base: &str) -> String {
    let text = a.text().to_lowercase();
    (1..1000)
        .map(|i| format!("{base}{i}"))
        .find(|n| !text.contains(n.as_str()))
        .unwrap_or_else(|| base.to_owned())
}

/// The subquery at `at` becomes a WITH query named `name` (a fresh `subquery1`, … when `None`).
pub fn extract_to_cte(a: &Analysis, at: usize, name: Option<&str>) -> Done {
    let sub = subquery_at(a, at).ok_or_else(|| Refusal::new("Put the caret inside a subquery."))?;
    let name = name
        .map(str::to_owned)
        .unwrap_or_else(|| fresh_name(a, "subquery"));
    let written = render_ident(&name);
    let inner = node_range(&sub);
    if a.ctes_at(inner.start)
        .iter()
        .any(|c| key_of(&c.name) == key_of(&name))
    {
        return Err(Refusal::new(format!(
            "`{name}` is already a WITH query here."
        )));
    }
    // Correlated: a column of the subquery that belongs to a query outside it.
    for cr in sub
        .descendants()
        .filter_map(ColumnRef::cast)
        .filter(|c| !c.is_star())
    {
        let at = node_range(cr.syntax()).start;
        let Some(colname) = cr.name().map(|n| key(&n)) else {
            continue;
        };
        let visible = a.sources_at(at);
        let owner = match cr.qualifier().first() {
            Some(q) => {
                let k = key(q);
                visible
                    .iter()
                    .find(|v| v.source.name.as_deref().is_some_and(|n| key_of(n) == k))
            }
            None => visible
                .iter()
                .find(|v| v.source.columns.iter().any(|c| key_of(&c.name) == colname)),
        };
        if let Some(v) = owner
            && let Some(scope) = scope_of(a, v.source)
            && !(inner.start <= scope.range.start && scope.range.end <= inner.end)
        {
            return Err(Refusal::new(format!(
                "The subquery uses `{}` from the query around it. A correlated subquery cannot become a WITH query.",
                cr.syntax().text()
            )));
        }
    }
    let body = a
        .text()
        .get(inner.clone())
        .ok_or_else(|| Refusal::new("The subquery cannot be read."))?
        .to_owned();
    let parent = sub
        .parent()
        .ok_or_else(|| Refusal::new("The subquery has no parent."))?;
    let outer = node_range(&parent);
    let mut edits = Vec::new();
    // What stays where the subquery was.
    match parent.kind() {
        SyntaxKind::SUBQUERY_REF => {
            // `(SELECT …) AS d` → `name AS d`; without an alias the WITH name itself.
            let alias = parent.children().find(|c| c.kind() == SyntaxKind::ALIAS);
            let end = alias.as_ref().map_or(outer.end, |al| node_range(al).start);
            edits.push(replace(outer.start..end, &format!("{written} ")));
            if alias.is_none()
                && let Some(e) = edits.last_mut()
            {
                e.text = written.clone();
            }
        }
        _ => edits.push(replace(inner.clone(), &format!("SELECT * FROM {written}"))),
    }
    // Where the WITH query goes: before the one it sits in, else at the end of the list.
    let statement =
        statement_of(&sub).ok_or_else(|| Refusal::new("The statement was not found."))?;
    let cte_text = format!("{written} AS ({body})");
    let with = statement
        .children()
        .find(|c| c.kind() == SyntaxKind::WITH_CLAUSE);
    match with {
        Some(w) => {
            let containing = w
                .children()
                .find(|c| node_range(c).start <= inner.start && inner.end <= node_range(c).end);
            match containing {
                Some(c) => edits.push(replace(
                    node_range(&c).start..node_range(&c).start,
                    &format!("{cte_text}, "),
                )),
                None => {
                    let end = w
                        .children()
                        .filter(|c| c.kind() == SyntaxKind::CTE)
                        .map(|c| node_range(&c).end)
                        .max()
                        .unwrap_or(node_range(&w).end);
                    edits.push(replace(end..end, &format!(", {cte_text}")));
                }
            }
        }
        None => {
            let s = node_range(&statement).start;
            edits.push(replace(s..s, &format!("WITH {cte_text} ")));
        }
    }
    Ok(edits)
}

/// A WITH query used once (or, with `all`, everywhere) replaced by its query.
pub fn inline_cte(a: &Analysis, at: usize, all: bool) -> Done {
    let t = ident_at(a, at)
        .ok_or_else(|| Refusal::new("Put the caret on the name of a WITH query."))?;
    let range = tok_range(&t);
    let decl = if cte_node(a, &range).is_some() {
        range.clone()
    } else if let Some(r) = a
        .references()
        .iter()
        .find(|r| r.kind == RefKind::Relation && r.range == range)
        && matches!(r.resolved, Resolved::Cte { .. })
    {
        cte_def_by_name(a, &ident_text(&t), range.start)
            .map(|c| c.decl.clone())
            .ok_or_else(|| Refusal::new("The WITH query is not visible here."))?
    } else {
        return Err(Refusal::new("Put the caret on the name of a WITH query."));
    };
    let cte = cte_node(a, &decl).ok_or_else(|| Refusal::new("The WITH query was not found."))?;
    if cte.syntax().descendants().any(|n| {
        matches!(
            n.kind(),
            SyntaxKind::INSERT_STMT | SyntaxKind::UPDATE_STMT | SyntaxKind::DELETE_STMT
        )
    }) {
        return Err(Refusal::new(
            "This WITH query changes data; it has to run exactly once, where it is.",
        ));
    }
    let query = cte
        .query()
        .ok_or_else(|| Refusal::new("The WITH query has no body yet."))?;
    let name = cte.name().map(|n| ident_text(&n)).unwrap_or_default();
    let with = cte
        .syntax()
        .parent()
        .ok_or_else(|| Refusal::new("The WITH clause was not found."))?;
    let with_ast = saveslot_sql::ast::WithClause::cast(with.clone())
        .ok_or_else(|| Refusal::new("The WITH clause was not found."))?;

    // What cannot be inlined, and why.
    if cte
        .syntax()
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .any(|t| t.text().eq_ignore_ascii_case("materialized"))
    {
        return Err(Refusal::new(
            "This WITH query is MATERIALIZED on purpose; inlining it would change how it runs.",
        ));
    }
    let body_head = query.syntax().descendants().find(|n| {
        matches!(
            n.kind(),
            SyntaxKind::INSERT_STMT | SyntaxKind::UPDATE_STMT | SyntaxKind::DELETE_STMT
        )
    });
    if body_head.is_some() {
        return Err(Refusal::new(
            "This WITH query changes data; it has to run exactly once, where it is.",
        ));
    }
    let mut uses = Vec::new();
    for r in a
        .references()
        .iter()
        .filter(|r| r.kind == RefKind::Relation && matches!(r.resolved, Resolved::Cte { .. }))
    {
        let Some(w) = a.text().get(r.range.clone()) else {
            continue;
        };
        if cte_def_by_name(a, w.trim_matches('"'), r.range.start).is_some_and(|c| c.decl == decl) {
            uses.push(r.range.clone());
        }
    }
    let inside = node_range(cte.syntax());
    if with_ast.is_recursive() && uses.iter().any(|u| inside.contains(&u.start)) {
        return Err(Refusal::new(
            "This WITH query refers to itself; a recursive query cannot be inlined.",
        ));
    }
    uses.retain(|u| !inside.contains(&u.start));
    match uses.len() {
        0 => return Err(Refusal::new("Nothing uses this WITH query.")),
        n if n > 1 && !all => {
            return Err(Refusal::new(format!(
                "This WITH query is used {n} times; inline all of them to remove it."
            )));
        }
        _ => {}
    }
    let body = a
        .text()
        .get(node_range(query.syntax()))
        .ok_or_else(|| Refusal::new("The query cannot be read."))?
        .to_owned();
    let columns = cte.columns().map(|l| {
        a.text()
            .get(node_range(l.syntax()))
            .unwrap_or("")
            .to_owned()
    });
    let mut edits = Vec::new();
    for u in &uses {
        let table = a
            .syntax()
            .descendants()
            .filter_map(TableRef::cast)
            .find(|t| t.name_parts().first().is_some_and(|p| tok_range(p) == *u))
            .ok_or_else(|| Refusal::new("A use of the WITH query is not in a FROM clause."))?;
        let alias = table.alias().and_then(|al| {
            al.syntax()
                .children_with_tokens()
                .filter_map(|e| e.into_token())
                .filter(is_ident_token)
                .last()
        });
        let node = node_range(table.syntax());
        let alias_text = alias
            .map(|t| t.text().to_owned())
            .unwrap_or_else(|| render_ident(&name));
        let cols = columns.clone().unwrap_or_default();
        edits.push(replace(node, &format!("({body}) AS {alias_text}{cols}")));
    }
    // Drop the definition.
    let ctes: Vec<SyntaxNode> = with
        .children()
        .filter(|c| c.kind() == SyntaxKind::CTE)
        .collect();
    let i = ctes
        .iter()
        .position(|c| node_range(c) == inside)
        .ok_or_else(|| Refusal::new("The WITH query was not found."))?;
    let removal = if ctes.len() == 1 {
        let end = a.text()[node_range(&with).end..]
            .find(|c: char| !c.is_whitespace())
            .map_or(node_range(&with).end, |k| node_range(&with).end + k);
        node_range(&with).start..end
    } else if i + 1 < ctes.len() {
        inside.start..node_range(&ctes[i + 1]).start
    } else {
        node_range(&ctes[i - 1]).end..inside.end
    };
    edits.push(replace(removal, ""));
    Ok(edits)
}

// ---- the menu ---------------------------------------------------------------------------------

/// What a menu entry does.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Edits(Vec<TextEdit>),
    /// The host asks for a name and calls [`rename`].
    AskName(RenameTarget),
    Refused(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub title: String,
    pub outcome: Outcome,
}

/// The refactorings that apply at `at`: those that can run, and the refusals the user is likely
/// to want explained (a correlated subquery, a recursive WITH query).
pub fn available(a: &Analysis, at: usize) -> Vec<Entry> {
    let mut out = Vec::new();
    // The syntax must be sound: a half-typed statement has no safe rewrite.
    if !a.syntax_errors().is_empty() {
        return out;
    }
    if let Ok(target) = rename_target(a, at) {
        out.push(Entry {
            title: format!("Rename {} {}…", target.what.label(), target.name),
            outcome: Outcome::AskName(target),
        });
    }
    let mut push = |title: &str, r: Done, silent_refusal: bool| match r {
        Ok(edits) => out.push(Entry {
            title: title.to_owned(),
            outcome: Outcome::Edits(edits),
        }),
        Err(Refusal(why)) if !silent_refusal => out.push(Entry {
            title: title.to_owned(),
            outcome: Outcome::Refused(why),
        }),
        Err(_) => {}
    };
    if star_item(a, at).is_some() {
        push("Expand * to columns", expand_star(a, at), false);
    } else {
        push("Collapse columns to *", collapse_to_star(a, at), true);
    }
    if subquery_at(a, at).is_some() {
        push(
            "Extract subquery to WITH query",
            extract_to_cte(a, at, None),
            false,
        );
    }
    if ident_at(a, at).is_some() {
        let on_cte = rename_target(a, at).is_ok_and(|t| t.what == RenameKind::Cte);
        if on_cte {
            push("Inline WITH query", inline_cte(a, at, false), false);
            if matches!(inline_cte(a, at, false), Err(Refusal(ref s)) if s.contains("times")) {
                push(
                    "Inline WITH query everywhere",
                    inline_cte(a, at, true),
                    false,
                );
            }
        }
    }
    out
}
