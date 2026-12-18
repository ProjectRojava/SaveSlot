//! Quick fixes and code actions (Phase 15d, ED-10): what `Alt+Enter` offers at a position.
//!
//! Every fix is a pure function of the analysis and the finding it fixes, returning text edits
//! (ranges in the text the analysis was made from, which do not overlap) or a request for the
//! host to carry out. Applying one is one undo step: the host applies all edits together.

use std::ops::Range;

use saveslot_sql::ast::{AstNode, ColumnRef, TableRef, ident_text};
use saveslot_sql::{SyntaxKind, SyntaxNode};

use super::typing::{cast_name, mismatch, not_in_parts, subquery_column};
use super::util::{child_nodes, non_trivia_tokens, operands, range};
use super::{Finding, Inspection, registry};
use crate::classify::{StatementClass, operator_of};
use crate::scope::{ColumnOwner, RefKind, Resolved, SourceKind};
use crate::{Analysis, TextEdit, diagnostics};

/// The fixes an inspection names for its findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixId {
    AddWhereStub,
    ReplaceNullComparison,
    AddCast,
    NotInToNotExists,
    AddToGroupBy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    QuickFix,
    /// Hide an inspection with a comment.
    Suppress,
    /// Offered only when the console has no open transaction and the engine has transactions: the
    /// analysis cannot know, so the host filters it.
    WrapInTransaction,
    /// The host opens a dialog (see [`Request`]); nothing is edited.
    Create,
    /// An in-file refactoring (Phase 15g). It may carry a refusal instead of edits.
    Refactor,
}

/// What the host should do instead of editing text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Ask for the new name, then call `rename` with it.
    Rename(crate::refactor::RenameTarget),
    /// List the usages of the object or column in the current script (Phase 15h).
    FindUsages(crate::UsageTarget),
    CreateTable {
        schema: Option<String>,
        name: String,
    },
    CreateColumn {
        schema: String,
        table: String,
        column: String,
        /// A type guessed from how the column is used, e.g. `bigint`.
        ty: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct CodeAction {
    pub title: String,
    pub kind: ActionKind,
    pub edits: Vec<TextEdit>,
    /// Where the selection goes afterwards, in the text with the edits applied.
    pub select: Option<Range<usize>>,
    pub request: Option<Request>,
    /// Why the refactoring cannot be done here; the host shows it instead of editing.
    pub refusal: Option<String>,
}

impl CodeAction {
    fn edit(title: impl Into<String>, kind: ActionKind, edits: Vec<TextEdit>) -> Self {
        CodeAction {
            title: title.into(),
            kind,
            edits,
            select: None,
            request: None,
            refusal: None,
        }
    }
}

fn touches(r: &Range<usize>, at: &Range<usize>) -> bool {
    r.start <= at.end && at.start <= r.end
}

fn node_with(a: &Analysis, kind: SyntaxKind, r: &Range<usize>) -> Option<SyntaxNode> {
    a.syntax()
        .descendants()
        .find(|n| n.kind() == kind && range(n) == *r)
}

/// Everything that can be done at `at` (the caret or the selection): the fixes of the findings
/// there, fixes for unresolved or ambiguous names, and context actions such as adding an alias.
pub fn code_actions(a: &Analysis, findings: &[Finding], at: Range<usize>) -> Vec<CodeAction> {
    let mut out = Vec::new();
    for f in findings.iter().filter(|f| touches(&f.range, &at)) {
        for fix in &f.fixes {
            if let Some(action) = apply(a, f, *fix) {
                out.push(action);
            }
        }
    }
    out.extend(name_actions(a, &at));
    out.extend(add_alias(a, &at));
    out.extend(refactorings(a, at.start));
    out.extend(find_usages_action(a, at.start));
    out.extend(wrap_in_transaction(a, &at));
    for f in findings.iter().filter(|f| touches(&f.range, &at)) {
        out.extend(suppress(a, f));
    }
    out
}

fn find_usages_action(a: &Analysis, at: usize) -> Option<CodeAction> {
    let target = crate::target_at(a, at)?;
    let what = match &target {
        crate::UsageTarget::Object { name, .. } => name.clone(),
        crate::UsageTarget::Column { name, .. } => name.clone(),
    };
    let mut c = CodeAction::edit(
        format!("Find usages of {what}"),
        ActionKind::Refactor,
        Vec::new(),
    );
    c.request = Some(Request::FindUsages(target));
    Some(c)
}

fn refactorings(a: &Analysis, at: usize) -> Vec<CodeAction> {
    use crate::refactor::{Outcome, available};
    available(a, at)
        .into_iter()
        .map(|e| {
            let mut c = CodeAction::edit(e.title, ActionKind::Refactor, Vec::new());
            match e.outcome {
                Outcome::Edits(edits) => c.edits = edits,
                Outcome::AskName(t) => c.request = Some(Request::Rename(t)),
                Outcome::Refused(why) => c.refusal = Some(why),
            }
            c
        })
        .collect()
}

fn apply(a: &Analysis, f: &Finding, fix: FixId) -> Option<CodeAction> {
    match fix {
        FixId::AddWhereStub => add_where_stub(a, f),
        FixId::ReplaceNullComparison => replace_null_comparison(a, f),
        FixId::AddCast => add_cast(a, f),
        FixId::NotInToNotExists => not_in_to_not_exists(a, f),
        FixId::AddToGroupBy => add_to_group_by(a, f),
    }
}

// ---- fixes of findings ------------------------------------------------------------------------

fn add_where_stub(a: &Analysis, f: &Finding) -> Option<CodeAction> {
    let stmt = a.syntax().descendants().find(|n| {
        matches!(n.kind(), SyntaxKind::UPDATE_STMT | SyntaxKind::DELETE_STMT)
            && range(n).start == f.range.start
    })?;
    if stmt
        .children()
        .any(|c| c.kind() == SyntaxKind::WHERE_CLAUSE)
    {
        return None;
    }
    // After the last clause, before RETURNING.
    let end = stmt
        .children()
        .filter(|c| c.kind() != SyntaxKind::RETURNING_CLAUSE)
        .map(|c| range(&c).end)
        .max()?;
    let stub = " WHERE /* condition */";
    let comment = end + " WHERE ".len()..end + stub.len();
    Some(CodeAction {
        select: Some(comment),
        ..CodeAction::edit(
            "Add a WHERE clause",
            ActionKind::QuickFix,
            vec![TextEdit {
                range: end..end,
                text: stub.into(),
            }],
        )
    })
}

fn replace_null_comparison(a: &Analysis, f: &Finding) -> Option<CodeAction> {
    let n = node_with(a, SyntaxKind::BIN_EXPR, &f.range)?;
    let equal = matches!(operator_of(&n)?.as_str(), "=" | "==");
    let (l, r) = operands(&n)?;
    let other = if super::util::is_null_literal(&r) {
        l
    } else {
        r
    };
    let text = format!(
        "{} IS {}NULL",
        other.text(),
        if equal { "" } else { "NOT " }
    );
    let title = if equal {
        "Replace = NULL with IS NULL"
    } else {
        "Replace <> NULL with IS NOT NULL"
    };
    Some(CodeAction::edit(
        title,
        ActionKind::QuickFix,
        vec![TextEdit {
            range: f.range.clone(),
            text,
        }],
    ))
}

fn add_cast(a: &Analysis, f: &Finding) -> Option<CodeAction> {
    let n = node_with(a, SyntaxKind::BIN_EXPR, &f.range)?;
    let (_, r, tl, _) = mismatch(a, &n)?;
    let ty = cast_name(&tl)?;
    let simple = matches!(
        r.kind(),
        SyntaxKind::COLUMN_REF
            | SyntaxKind::LITERAL
            | SyntaxKind::FUNC_CALL
            | SyntaxKind::PAREN_EXPR
    );
    let text = if simple {
        format!("{}::{ty}", r.text())
    } else {
        format!("({})::{ty}", r.text())
    };
    Some(CodeAction::edit(
        format!("Cast the right side to {ty}"),
        ActionKind::QuickFix,
        vec![TextEdit {
            range: range(&r),
            text,
        }],
    ))
}

fn not_in_to_not_exists(a: &Analysis, f: &Finding) -> Option<CodeAction> {
    let n = node_with(a, SyntaxKind::IN_EXPR, &f.range)?;
    let (lhs, select) = not_in_parts(&n)?;
    let col = subquery_column(&select)?;
    // Only the plain shape: one table, an optional WHERE, nothing else.
    if select
        .children()
        .any(|c| c.kind() != SyntaxKind::SELECT_CORE)
    {
        return None;
    }
    let core = select.children().next()?;
    let parts = child_nodes(&core);
    if parts.iter().any(|c| {
        !matches!(
            c.kind(),
            SyntaxKind::SELECT_CLAUSE | SyntaxKind::FROM_CLAUSE | SyntaxKind::WHERE_CLAUSE
        )
    }) {
        return None;
    }
    let from = parts.iter().find(|c| c.kind() == SyntaxKind::FROM_CLAUSE)?;
    let mut tables = from.children();
    let table = TableRef::cast(tables.next()?)?;
    if tables.next().is_some() {
        return None;
    }
    let alias = table
        .alias()
        .and_then(|al| al.name())
        .map(|t| ident_text(&t));
    let table_name = table.name_parts().last().map(ident_text)?;
    let source = alias.unwrap_or(table_name);
    // The outer expression must not mean something else once it sits next to the inner table.
    let inner_object = a.references().iter().find_map(|r| {
        (r.kind == RefKind::Relation && range(from).contains(&r.range.start)).then(|| {
            match &r.resolved {
                Resolved::Object(id) => Some(id.clone()),
                _ => None,
            }
        })
    })??;
    let snap = a.snapshot();
    let object = snap.index().get(snap.database(), &inner_object)?;
    let saveslot_model::Body::Table(t) = &object.body else {
        return None;
    };
    for c in lhs
        .descendants()
        .filter(|c| c.kind() == SyntaxKind::COLUMN_REF)
    {
        let cr = ColumnRef::cast(c)?;
        if cr.qualifier().is_empty() {
            let name = ident_text(&cr.name()?);
            if t.columns.iter().any(|k| k.name.eq_ignore_ascii_case(&name)) {
                return None;
            }
        }
    }
    let cr = ColumnRef::cast(col.clone())?;
    let column = if cr.qualifier().is_empty() {
        format!("{source}.{}", col.text())
    } else {
        col.text().to_string()
    };
    let existing = parts
        .iter()
        .find(|c| c.kind() == SyntaxKind::WHERE_CLAUSE)
        .and_then(|w| w.children().next())
        .map(|e| e.text().to_string());
    let link = format!("{column} = {}", lhs.text());
    let condition = match existing {
        Some(e) => format!("({e}) AND {link}"),
        None => link,
    };
    let text = format!("NOT EXISTS (SELECT 1 {} WHERE {condition})", from.text());
    Some(CodeAction::edit(
        "Convert NOT IN to NOT EXISTS",
        ActionKind::QuickFix,
        vec![TextEdit {
            range: f.range.clone(),
            text,
        }],
    ))
}

fn add_to_group_by(a: &Analysis, f: &Finding) -> Option<CodeAction> {
    let col = node_with(a, SyntaxKind::COLUMN_REF, &f.range)?;
    let core = col
        .ancestors()
        .find(|n| n.kind() == SyntaxKind::SELECT_CORE)?;
    let text = col.text().to_string();
    let edit = if let Some(group) = core
        .children()
        .find(|n| n.kind() == SyntaxKind::GROUP_BY_CLAUSE)
    {
        let end = group.children().map(|c| range(&c).end).max()?;
        TextEdit {
            range: end..end,
            text: format!(", {text}"),
        }
    } else {
        let end = core
            .children()
            .filter(|c| matches!(c.kind(), SyntaxKind::FROM_CLAUSE | SyntaxKind::WHERE_CLAUSE))
            .map(|c| range(&c).end)
            .max()?;
        TextEdit {
            range: end..end,
            text: format!(" GROUP BY {text}"),
        }
    };
    Some(CodeAction::edit(
        format!("Add {text} to GROUP BY"),
        ActionKind::QuickFix,
        vec![edit],
    ))
}

// ---- names ------------------------------------------------------------------------------------

/// Fixes for the Phase 11 diagnostics: ambiguous columns, unqualified tables, missing objects.
fn name_actions(a: &Analysis, at: &Range<usize>) -> Vec<CodeAction> {
    let mut out = Vec::new();
    let text = a.text();
    for d in diagnostics(a).into_iter().filter(|d| touches(&d.range, at)) {
        let Some(r) = a.references().iter().find(|r| r.range == d.range) else {
            continue;
        };
        let written = text.get(r.range.clone()).unwrap_or("");
        match (d.code, &r.resolved) {
            ("ambiguous-column", Resolved::Ambiguous(candidates)) => {
                for candidate in candidates {
                    let Resolved::Column {
                        owner: ColumnOwner::Object(id),
                        ..
                    } = candidate
                    else {
                        continue;
                    };
                    let visible = a.sources_at(r.range.start);
                    let Some(source) = visible
                        .iter()
                        .find(|v| matches!(&v.source.kind, SourceKind::Object(o) if o == id))
                    else {
                        continue;
                    };
                    let Some(name) = source.source.name.as_ref() else {
                        continue;
                    };
                    out.push(CodeAction::edit(
                        format!("Qualify {written} with {name}"),
                        ActionKind::QuickFix,
                        vec![TextEdit {
                            range: r.range.start..r.range.start,
                            text: format!("{name}."),
                        }],
                    ));
                }
            }
            ("unknown-relation", _) => {
                let mut parts = written.rsplitn(2, '.');
                let name = parts.next().unwrap_or(written).trim_matches('"').to_owned();
                let schema = parts.next().map(|s| s.trim_matches('"').to_owned());
                out.push(CodeAction {
                    title: format!("Create table {name}…"),
                    kind: ActionKind::Create,
                    edits: Vec::new(),
                    select: None,
                    refusal: None,
                    request: Some(Request::CreateTable { schema, name }),
                });
            }
            ("unknown-column", _) => out.extend(create_column(a, r.range.clone(), written)),
            _ => {}
        }
    }
    // An unqualified table can be pinned to the schema it was found in.
    for r in a
        .references()
        .iter()
        .filter(|r| r.kind == RefKind::Relation && touches(&r.range, at))
    {
        let written = text.get(r.range.clone()).unwrap_or("");
        if written.contains('.') {
            continue;
        }
        let Resolved::Object(id) = &r.resolved else {
            continue;
        };
        let snap = a.snapshot();
        let Some((schema, _)) = snap.index().locate(snap.database(), id) else {
            continue;
        };
        out.push(CodeAction::edit(
            format!("Qualify {written} with schema {schema}"),
            ActionKind::QuickFix,
            vec![TextEdit {
                range: r.range.start..r.range.start,
                text: format!("{schema}."),
            }],
        ));
    }
    out
}

fn create_column(a: &Analysis, at: Range<usize>, written: &str) -> Option<CodeAction> {
    let column = written
        .rsplit('.')
        .next()
        .unwrap_or(written)
        .trim_matches('"')
        .to_owned();
    // The table: the one named by the qualifier, or the only table visible there.
    let visible = a.sources_at(at.start);
    let qualifier = written
        .rsplit_once('.')
        .map(|(q, _)| q.trim_matches('"').to_lowercase());
    let tables: Vec<_> = visible
        .iter()
        .filter(|v| {
            matches!(v.source.kind, SourceKind::Object(_))
                && qualifier.as_ref().is_none_or(|q| {
                    v.source
                        .name
                        .as_ref()
                        .is_some_and(|n| n.to_lowercase() == *q)
                })
        })
        .collect();
    let [only] = tables.as_slice() else {
        return None;
    };
    let SourceKind::Object(id) = &only.source.kind else {
        return None;
    };
    let snap = a.snapshot();
    let (schema, object) = snap.index().locate(snap.database(), id)?;
    // A type from the other side of a comparison: `WHERE flag = true` wants a boolean.
    let ty = a
        .syntax()
        .descendants()
        .find(|n| n.kind() == SyntaxKind::COLUMN_REF && range(n) == at)
        .and_then(|n| {
            n.parent()
                .filter(|p| p.kind() == SyntaxKind::BIN_EXPR)
                .map(|p| (n, p))
        })
        .and_then(|(n, p)| {
            let (l, r) = operands(&p)?;
            let other = if range(&l) == range(&n) { r } else { l };
            cast_name(&a.type_of(range(&other))).map(str::to_owned)
        });
    Some(CodeAction {
        title: format!("Create column {column} on {}…", object.meta.name),
        kind: ActionKind::Create,
        edits: Vec::new(),
        select: None,
        refusal: None,
        request: Some(Request::CreateColumn {
            schema: schema.to_owned(),
            table: object.meta.name.clone(),
            column,
            ty,
        }),
    })
}

// ---- context actions --------------------------------------------------------------------------

fn add_alias(a: &Analysis, at: &Range<usize>) -> Option<CodeAction> {
    let table = a
        .syntax()
        .descendants()
        .filter(|n| {
            n.kind() == SyntaxKind::TABLE_REF
                && range(n).start <= at.start
                && at.end <= range(n).end
        })
        .min_by_key(|n| range(n).end - range(n).start)?;
    if !table
        .parent()
        .is_some_and(|p| matches!(p.kind(), SyntaxKind::FROM_CLAUSE | SyntaxKind::JOIN_CLAUSE))
    {
        return None;
    }
    let t = TableRef::cast(table.clone())?;
    if t.alias().is_some() {
        return None;
    }
    let name = ident_text(t.name_parts().last()?);
    let stmt = a.statement_at(range(&table).start)?.range.clone();
    let taken: Vec<String> = non_trivia_tokens(&a.syntax())
        .filter(|k| stmt.contains(&usize::from(k.text_range().start())))
        .map(|k| k.text().to_lowercase())
        .collect();
    let first: String = name.chars().next()?.to_lowercase().collect();
    let alias = std::iter::once(first.clone())
        .chain((2..100).map(|i| format!("{first}{i}")))
        .find(|c| !taken.contains(c) && saveslot_sql::is_name(c))?;
    let table_range = range(&table);
    let mut edits = vec![TextEdit {
        range: table_range.end..table_range.end,
        text: format!(" {alias}"),
    }];
    // `users.id` and `users.*` elsewhere in the statement now say the alias.
    let tokens: Vec<_> = non_trivia_tokens(&a.syntax())
        .filter(|k| stmt.contains(&usize::from(k.text_range().start())))
        .collect();
    for (i, k) in tokens.iter().enumerate() {
        let at_k = usize::from(k.text_range().start())..usize::from(k.text_range().end());
        let is_name = matches!(k.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT)
            && ident_text(k).eq_ignore_ascii_case(&name);
        let dotted = tokens
            .get(i + 1)
            .is_some_and(|d| d.kind() == SyntaxKind::PUNCT && d.text() == ".");
        let before = i
            .checked_sub(1)
            .and_then(|j| tokens.get(j))
            .is_some_and(|p| p.kind() == SyntaxKind::PUNCT && p.text() == ".");
        if is_name
            && dotted
            && !before
            && !(table_range.start <= at_k.start && at_k.end <= table_range.end)
        {
            edits.push(TextEdit {
                range: at_k,
                text: alias.clone(),
            });
        }
    }
    Some(CodeAction::edit(
        format!("Add alias {alias} to {name}"),
        ActionKind::QuickFix,
        edits,
    ))
}

fn wrap_in_transaction(a: &Analysis, at: &Range<usize>) -> Option<CodeAction> {
    let s = a.statement_at(at.start)?;
    if !touches(&s.range, at) || !matches!(s.class, StatementClass::Write { .. }) {
        return None;
    }
    let written = a.text().get(s.range.clone())?;
    let body = written.trim_end().trim_end_matches(';').trim_end();
    // The span may or may not include the semicolon; keep what the script had.
    let end = if written.trim_end().ends_with(';') {
        ";"
    } else {
        ""
    };
    Some(CodeAction::edit(
        "Try it: wrap in BEGIN … ROLLBACK",
        ActionKind::WrapInTransaction,
        vec![TextEdit {
            range: s.range.clone(),
            text: format!("BEGIN;\n{body};\nROLLBACK{end}"),
        }],
    ))
}

fn suppress(a: &Analysis, f: &Finding) -> Vec<CodeAction> {
    let Some(s) = a.statement_at(f.range.start) else {
        return Vec::new();
    };
    let text = a.text();
    let line_start = text[..s.range.start].rfind('\n').map_or(0, |i| i + 1);
    let indent = &text[line_start..s.range.start];
    let comment = format!("-- saveslot:ignore {}\n", f.inspection);
    let statement_edit = if indent.chars().all(char::is_whitespace) {
        TextEdit {
            range: line_start..line_start,
            text: format!("{indent}{comment}"),
        }
    } else {
        TextEdit {
            range: s.range.start..s.range.start,
            text: format!("\n{comment}"),
        }
    };
    let known = registry()
        .iter()
        .any(|i: &&dyn Inspection| i.id() == f.inspection);
    if !known {
        return Vec::new();
    }
    vec![
        CodeAction::edit(
            format!("Suppress {} for this statement", f.inspection),
            ActionKind::Suppress,
            vec![statement_edit],
        ),
        CodeAction::edit(
            format!("Suppress {} in this file", f.inspection),
            ActionKind::Suppress,
            vec![TextEdit {
                range: 0..0,
                text: format!("-- saveslot:ignore-file {}\n", f.inspection),
            }],
        ),
    ]
}
