//! Find usages and renaming of database objects (Phase 15h, ADR-074).
//!
//! A usage is a reference the analysis *resolved* to the object or column: never a text match.
//! Names that could not be resolved (the model has not loaded the part that would decide) are
//! listed apart as possible, and a rename never touches them.

use std::ops::Range;

use saveslot_model::{ObjectId, ObjectKind};
use saveslot_sql::SyntaxKind;

use crate::analysis::Analysis;
use crate::format::TextEdit;
use crate::insight::name_parts;
use crate::refactor::{Refusal, render_ident};
use crate::scope::{ColumnOwner, RefKind, Resolved};

/// What a search or a rename is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsageTarget {
    /// A table, view, sequence or routine, by the name it has now.
    Object {
        id: ObjectId,
        name: String,
    },
    Column {
        owner: ObjectId,
        name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usage {
    /// The name itself (the last part of a qualified name).
    pub range: Range<usize>,
    pub access: Access,
    /// The reference could not be resolved but is spelled like the target.
    pub possible: bool,
}

/// What the name under `offset` stands for.
pub fn target_at(a: &Analysis, offset: usize) -> Option<UsageTarget> {
    let r = a.reference_at(offset)?;
    let parts = name_parts(a, &r.range);
    let last = parts.last()?;
    // `DO UPDATE SET c = c + 1` sees the table twice: identical candidates are one answer.
    let resolved = match &r.resolved {
        Resolved::Ambiguous(c) if !c.is_empty() && c.iter().all(|x| x == &c[0]) => &c[0],
        other => other,
    };
    match resolved {
        Resolved::Object(id) => Some(UsageTarget::Object {
            id: id.clone(),
            name: object_name(a, id)?,
        }),
        Resolved::Column {
            owner: ColumnOwner::Object(id),
            name,
            ..
        } => {
            // On the qualifier the caret is on the table.
            if parts.len() > 1 && offset < last.range.start {
                return Some(UsageTarget::Object {
                    id: id.clone(),
                    name: object_name(a, id)?,
                });
            }
            Some(UsageTarget::Column {
                owner: id.clone(),
                name: name.clone(),
            })
        }
        _ => None,
    }
}

fn object_name(a: &Analysis, id: &ObjectId) -> Option<String> {
    let snap = a.snapshot();
    snap.index()
        .get(snap.database(), id)
        .map(|o| o.meta.name.clone())
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// Whether a resolved column is the target column.
fn is_column(r: &Resolved, owner: &ObjectId, name: &str) -> bool {
    match r {
        Resolved::Column {
            owner: ColumnOwner::Object(o),
            name: n,
            ..
        } => o == owner && same(n, name),
        // `DO UPDATE SET c = c + 1` sees the table twice: all candidates are the same column.
        Resolved::Ambiguous(c) => !c.is_empty() && c.iter().all(|c| is_column(c, owner, name)),
        _ => false,
    }
}

fn access_of(a: &Analysis, range: &Range<usize>) -> Access {
    let Some(tok) = a
        .syntax()
        .token_at_offset(u32::try_from(range.start).unwrap_or(0).into())
        .right_biased()
    else {
        return Access::Read;
    };
    for n in tok.parent_ancestors() {
        match n.kind() {
            SyntaxKind::COLUMN_LIST => return Access::Write,
            SyntaxKind::SET_ITEM => {
                let first = n.children().next().map(|c| crate::classify::node_range(&c));
                return match first {
                    Some(f) if f.start <= range.start && range.end <= f.end => Access::Write,
                    _ => Access::Read,
                };
            }
            SyntaxKind::TARGET_REF => {
                // The relation of an INSERT, UPDATE, DELETE or MERGE.
                let writes = n.parent().is_some_and(|p| {
                    matches!(
                        p.kind(),
                        SyntaxKind::INSERT_STMT
                            | SyntaxKind::UPDATE_STMT
                            | SyntaxKind::DELETE_STMT
                            | SyntaxKind::MERGE_STMT
                    )
                });
                return if writes { Access::Write } else { Access::Read };
            }
            _ => {}
        }
    }
    Access::Read
}

/// Every usage of `target` in the analysed text, with the edit that renames each.
pub fn usages(a: &Analysis, target: &UsageTarget) -> Vec<Usage> {
    let mut out = Vec::new();
    for r in a.references() {
        let parts = name_parts(a, &r.range);
        let Some(last) = parts.last() else { continue };
        // `t.*` ends in a star: the last name is the qualifier.
        let starred = a
            .text()
            .get(r.range.clone())
            .is_some_and(|t| t.trim_end().ends_with('*'));
        match target {
            UsageTarget::Object { id, name } => {
                let qualifier =
                    (parts.len() > 1).then(|| &parts[parts.len() - if starred { 1 } else { 2 }]);
                match &r.resolved {
                    Resolved::Object(o) if o == id && !starred => out.push(Usage {
                        range: last.range.clone(),
                        access: access_of(a, &last.range),
                        possible: false,
                    }),
                    Resolved::Column {
                        owner: ColumnOwner::Object(o),
                        ..
                    } if o == id => {
                        if let Some(q) = qualifier.filter(|q| same(&q.name.text, name)) {
                            out.push(Usage {
                                range: q.range.clone(),
                                access: Access::Read,
                                possible: false,
                            });
                        }
                    }
                    Resolved::Object(_) | Resolved::Column { .. } => {}
                    Resolved::Unknown
                        if r.kind == RefKind::Relation && same(&last.name.text, name) =>
                    {
                        out.push(Usage {
                            range: last.range.clone(),
                            access: Access::Read,
                            possible: true,
                        });
                    }
                    _ => {}
                }
            }
            UsageTarget::Column { owner, name } => {
                if starred {
                    continue;
                }
                if is_column(&r.resolved, owner, name) && same(&last.name.text, name) {
                    out.push(Usage {
                        range: last.range.clone(),
                        access: access_of(a, &last.range),
                        possible: false,
                    });
                } else if matches!(r.resolved, Resolved::Unknown)
                    && r.kind == RefKind::Column
                    && same(&last.name.text, name)
                {
                    out.push(Usage {
                        range: last.range.clone(),
                        access: Access::Read,
                        possible: true,
                    });
                }
            }
        }
    }
    out.sort_by_key(|u| u.range.start);
    out.dedup_by(|a, b| a.range == b.range);
    out
}

/// The edits that spell `new_name` at every resolved usage. Possible usages are left alone.
pub fn rename_edits(
    a: &Analysis,
    target: &UsageTarget,
    new_name: &str,
) -> Result<Vec<TextEdit>, Refusal> {
    let new_name = new_name.trim();
    check_name(new_name)?;
    let text = render_ident(new_name);
    Ok(usages(a, target)
        .into_iter()
        .filter(|u| !u.possible)
        .map(|u| TextEdit {
            range: u.range,
            text: text.clone(),
        })
        .collect())
}

fn check_name(name: &str) -> Result<(), Refusal> {
    if name.is_empty() {
        return Err(Refusal::new("The new name is empty."));
    }
    if name.contains('\0') || name.contains('\n') || name.contains('\r') {
        return Err(Refusal::new(
            "The new name has a character a name cannot have.",
        ));
    }
    Ok(())
}

fn schema_of(a: &Analysis, id: &ObjectId) -> Option<String> {
    let snap = a.snapshot();
    snap.database()
        .schemas
        .iter()
        .find(|s| s.objects.iter().any(|o| &o.meta.id == id))
        .map(|s| s.name.clone())
}

/// The statement that renames the target in the database, checked against the model.
pub fn rename_statement(
    a: &Analysis,
    target: &UsageTarget,
    new_name: &str,
) -> Result<String, Refusal> {
    let new_name = new_name.trim();
    check_name(new_name)?;
    let snap = a.snapshot();
    let sqlite = a.dialect() == saveslot_sql::Dialect::Sqlite;
    let (id, column) = match target {
        UsageTarget::Object { id, .. } => (id, None),
        UsageTarget::Column { owner, name } => (owner, Some(name)),
    };
    let object = snap
        .index()
        .get(snap.database(), id)
        .ok_or_else(|| Refusal::new("The object is not in the loaded model; refresh it first."))?;
    let schema = schema_of(a, id)
        .ok_or_else(|| Refusal::new("The object's schema is not in the loaded model."))?;
    let q = |n: &str| render_ident(n);
    let qualified = if sqlite {
        q(&object.meta.name)
    } else {
        format!("{}.{}", q(&schema), q(&object.meta.name))
    };
    if let Some(old) = column {
        if !object.meta.kind.is_relation() {
            return Err(Refusal::new(
                "Only the columns of tables and views can be renamed.",
            ));
        }
        let table = match object.meta.kind {
            ObjectKind::View | ObjectKind::MaterializedView if !sqlite => {
                if object.meta.kind == ObjectKind::View {
                    "VIEW"
                } else {
                    "MATERIALIZED VIEW"
                }
            }
            ObjectKind::Table | ObjectKind::PartitionedTable => "TABLE",
            _ => return Err(Refusal::new("This kind of relation has no column rename.")),
        };
        return Ok(format!(
            "ALTER {table} {qualified} RENAME COLUMN {} TO {}",
            q(old),
            q(new_name)
        ));
    }
    let keyword = match object.meta.kind {
        ObjectKind::Table | ObjectKind::PartitionedTable => "TABLE",
        ObjectKind::View if !sqlite => "VIEW",
        ObjectKind::MaterializedView if !sqlite => "MATERIALIZED VIEW",
        ObjectKind::Sequence if !sqlite => "SEQUENCE",
        ObjectKind::View | ObjectKind::MaterializedView | ObjectKind::Sequence => {
            return Err(Refusal::new("SQLite cannot rename this kind of object."));
        }
        _ => {
            return Err(Refusal::new(
                "Renaming this kind of object is not supported yet.",
            ));
        }
    };
    // A rename within the same schema collides with a relation or sequence of that name.
    let schema_model = snap.database().schemas.iter().find(|s| s.name == schema);
    if schema_model.is_some_and(|s| {
        s.objects.iter().any(|o| {
            o.meta.id != *id
                && same(&o.meta.name, new_name)
                && (o.meta.kind.is_relation() || o.meta.kind == ObjectKind::Sequence)
        })
    }) {
        return Err(Refusal::new(format!(
            "{new_name} already exists in {schema}."
        )));
    }
    Ok(format!(
        "ALTER {keyword} {qualified} RENAME TO {}",
        q(new_name)
    ))
}

/// A script to search: an id the host understands (a file path, a tab) and its text.
#[derive(Debug, Clone)]
pub struct SearchSource {
    pub id: String,
    pub text: String,
    /// Where unqualified names are looked for in this script (a file mapped to a schema).
    pub context: crate::FileContext,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceHits {
    pub source: String,
    pub usages: Vec<Usage>,
}

/// Searches every source for the target. Checks `cancel` between sources and stops early; the
/// sources searched so far are returned. Sources without a hit are left out.
pub fn search(
    sources: &[SearchSource],
    snapshot: &std::sync::Arc<crate::ModelSnapshot>,
    dialect: saveslot_sql::Dialect,
    target: &UsageTarget,
    cancel: &std::sync::atomic::AtomicBool,
) -> Vec<SourceHits> {
    let mut out = Vec::new();
    for s in sources {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let a = Analysis::new(
            &s.text,
            dialect,
            std::sync::Arc::clone(snapshot),
            s.context.clone(),
        );
        let found = usages(&a, target);
        if !found.is_empty() {
            out.push(SourceHits {
                source: s.id.clone(),
                usages: found,
            });
        }
    }
    out
}

/// The edits of a rename in every source: only resolved usages, each source's edits in the
/// order of the text.
pub fn rename_plan(
    sources: &[SearchSource],
    snapshot: &std::sync::Arc<crate::ModelSnapshot>,
    dialect: saveslot_sql::Dialect,
    target: &UsageTarget,
    new_name: &str,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<Vec<(String, Vec<TextEdit>)>, Refusal> {
    check_name(new_name.trim())?;
    let mut out = Vec::new();
    for s in sources {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(Refusal::new(
                "The search was cancelled; nothing was planned.",
            ));
        }
        let a = Analysis::new(
            &s.text,
            dialect,
            std::sync::Arc::clone(snapshot),
            s.context.clone(),
        );
        let edits = rename_edits(&a, target, new_name)?;
        if !edits.is_empty() {
            out.push((s.id.clone(), edits));
        }
    }
    Ok(out)
}

/// `text` with `edits` applied. Overlapping edits are refused (nothing is applied), so a
/// confused plan never writes half a rename.
pub fn apply_edits(text: &str, edits: &[crate::TextEdit]) -> Result<String, Refusal> {
    let mut sorted: Vec<&crate::TextEdit> = edits.iter().collect();
    sorted.sort_by_key(|e| std::cmp::Reverse(e.range.start));
    for pair in sorted.windows(2) {
        if pair[1].range.end > pair[0].range.start {
            return Err(Refusal::new("Two edits overlap; nothing was changed."));
        }
    }
    let mut out = text.to_owned();
    for e in sorted {
        if e.range.end > out.len()
            || !out.is_char_boundary(e.range.start)
            || !out.is_char_boundary(e.range.end)
        {
            return Err(Refusal::new("An edit lies outside the text; search again."));
        }
        out.replace_range(e.range.clone(), &e.text);
    }
    Ok(out)
}

/// Where a usage is, for a list: the 1-based line, the column, and the whole line's text.
pub fn locate(text: &str, offset: usize) -> (usize, usize, String) {
    let offset = offset.min(text.len());
    let start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let end = text[offset..].find('\n').map_or(text.len(), |i| offset + i);
    let line = text[..start].matches('\n').count() + 1;
    let column = text[start..offset].chars().count() + 1;
    (
        line,
        column,
        text[start..end].trim_end_matches('\r').to_owned(),
    )
}
