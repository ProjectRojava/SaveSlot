//! Read-side helpers over the model that the explorer shows: the quick documentation of an object,
//! its dependency tree, and the `COMMENT ON` statement that edits a comment. Pure: no I/O.

use std::collections::HashSet;

use saveslot_core::{CoreError, Dialect};

use crate::index::ModelIndex;
use crate::types::{
    Body, ConstraintKind, DatabaseModel, DependencyKind, Object, ObjectId, ObjectKind, TypeShape,
};

/// What `Ctrl+Q` shows for an object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickDoc {
    /// `schema.name`.
    pub title: String,
    /// The kind, with the signature for routines.
    pub subtitle: String,
    pub comment: Option<String>,
    /// `(label, value)` lines: columns, keys, owner, last introspected, …
    pub lines: Vec<(String, String)>,
}

fn dep_label(k: DependencyKind) -> &'static str {
    match k {
        DependencyKind::Normal => "",
        DependencyKind::Auto => "auto",
        DependencyKind::Internal => "internal",
        DependencyKind::Extension => "extension",
    }
}

/// Quick documentation of `id` from the model alone; sizes and row estimates are loaded on demand
/// by the caller and appended.
pub fn quick_doc(db: &DatabaseModel, index: &ModelIndex, id: &ObjectId) -> Option<QuickDoc> {
    let (schema, o) = index.locate(db, id)?;
    let m = &o.meta;
    let mut subtitle = m.kind.label().to_owned();
    let mut lines: Vec<(String, String)> = Vec::new();
    match &o.body {
        Body::Sequence(q) => {
            let o = &q.options;
            lines.push(("Type".into(), o.data_type.clone()));
            lines.push(("Start".into(), o.start.to_string()));
            lines.push(("Increment".into(), o.increment.to_string()));
            lines.push(("Range".into(), format!("{} to {}", o.min, o.max)));
            lines.push(("Cache".into(), o.cache.to_string()));
            if o.cycle {
                lines.push(("Cycles".into(), "yes".into()));
            }
            if let Some((s, t, c)) = &q.owned_by {
                lines.push(("Owned by".into(), format!("{s}.{t}.{c}")));
            }
        }
        Body::Table(t) => {
            lines.push(("Columns".into(), t.columns.len().to_string()));
            let pk: Vec<&str> = t
                .constraints
                .iter()
                .filter(|c| c.kind == ConstraintKind::PrimaryKey)
                .flat_map(|c| c.columns.iter().map(String::as_str))
                .collect();
            if !pk.is_empty() {
                lines.push(("Primary key".into(), pk.join(", ")));
            }
            for c in t
                .constraints
                .iter()
                .filter(|c| c.kind == ConstraintKind::ForeignKey)
            {
                if let Some(f) = &c.foreign {
                    lines.push((
                        "Foreign key".into(),
                        format!(
                            "({}) → {}.{} ({})",
                            c.columns.join(", "),
                            f.schema,
                            f.table,
                            f.columns.join(", ")
                        ),
                    ));
                }
            }
            if !t.indexes.is_empty() {
                lines.push(("Indexes".into(), t.indexes.len().to_string()));
            }
            if let Some(p) = &t.partition {
                if let (Some(s), Some(k)) = (&p.strategy, &p.key) {
                    lines.push(("Partitioned".into(), format!("{s} by {k}")));
                }
                if let Some(b) = &p.bound {
                    lines.push(("Partition bound".into(), b.clone()));
                }
            }
            if t.row_security {
                lines.push(("Row-level security".into(), "on".into()));
            }
            if t.unlogged {
                lines.push(("Unlogged".into(), "yes".into()));
            }
            if let Some(m) = &t.mysql {
                lines.push(("Engine".into(), m.engine.clone()));
                lines.push((
                    "Character set".into(),
                    format!("{} ({})", m.charset, m.collation),
                ));
                if let Some(next) = m.auto_increment {
                    lines.push(("Next auto-increment".into(), next.to_string()));
                }
            }
        }
        Body::Event(e) => {
            lines.push(("Schedule".into(), e.schedule.clone()));
            lines.push(("Status".into(), e.status.clone()));
            lines.push(("Definer".into(), e.definer.clone()));
        }
        Body::View(v) => lines.push(("Columns".into(), v.columns.len().to_string())),
        Body::Routine(r) => {
            subtitle = format!("{} {}({})", m.kind.label(), m.name, r.arguments);
            if let Some(ret) = &r.returns {
                lines.push(("Returns".into(), ret.clone()));
            }
            if let Some(l) = &r.language {
                lines.push(("Language".into(), l.clone()));
            }
        }
        Body::Trigger(t) => {
            lines.push(("Table".into(), format!("{}.{}", t.table.0, t.table.1)));
            lines.push((
                "Fires".into(),
                format!("{} {}", t.timing, t.events.join(" or ")),
            ));
        }
        Body::Generic(g) => lines.extend(g.attrs.iter().cloned()),
        Body::Type(t) => {
            lines.push(("Type".into(), t.shape.label().into()));
            match &t.shape {
                TypeShape::Enum(labels) => lines.push(("Values".into(), labels.join(", "))),
                TypeShape::Composite(attributes) => lines.extend(
                    attributes
                        .iter()
                        .map(|a| (a.name.clone(), a.type_name.clone())),
                ),
                TypeShape::Range { subtype } => lines.push(("Subtype".into(), subtype.clone())),
            }
        }
        Body::Domain(d) => {
            lines.push(("Base type".into(), d.base_type.clone()));
            if let Some(default) = &d.default {
                lines.push(("Default".into(), default.clone()));
            }
            if d.not_null {
                lines.push(("Not null".into(), "yes".into()));
            }
            lines.extend(d.checks.iter().cloned());
        }
        Body::None => {}
    }
    if let Some(owner) = &m.owner {
        lines.push(("Owner".into(), owner.clone()));
    }
    lines.push(("Level".into(), m.level.label().to_owned()));
    Some(QuickDoc {
        title: format!("{schema}.{}", m.name),
        subtitle,
        comment: m.comment.clone().filter(|c| !c.is_empty()),
        lines,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepDirection {
    /// What the object depends on.
    DependsOn,
    /// What depends on the object.
    UsedBy,
}

/// One line of the dependency tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepRow {
    pub depth: usize,
    pub id: ObjectId,
    pub label: String,
    pub kind: Option<ObjectKind>,
    /// `auto`, `internal`, `extension` or empty.
    pub edge: &'static str,
    /// The object appears above on this branch; its children are not repeated.
    pub cycle: bool,
}

/// The transitive dependency tree of `id` in one direction, at most `max_depth` levels deep.
pub fn dependency_rows(
    db: &DatabaseModel,
    index: &ModelIndex,
    id: &ObjectId,
    dir: DepDirection,
    max_depth: usize,
) -> Vec<DepRow> {
    struct Walker<'a> {
        db: &'a DatabaseModel,
        index: &'a ModelIndex,
        dir: DepDirection,
        max_depth: usize,
        path: HashSet<ObjectId>,
        out: Vec<DepRow>,
    }
    impl Walker<'_> {
        fn walk(&mut self, id: &ObjectId, depth: usize) {
            let (db, index) = (self.db, self.index);
            let mut edges: Vec<(ObjectId, DependencyKind)> = match self.dir {
                DepDirection::DependsOn => index
                    .depends_on(id)
                    .iter()
                    .map(|d| (d.to.clone(), d.kind))
                    .collect(),
                DepDirection::UsedBy => index
                    .used_by(id, None)
                    .into_iter()
                    .map(|d| (d.from.clone(), d.kind))
                    .collect(),
            };
            edges.sort_by_key(|(o, _)| {
                index
                    .locate(db, o)
                    .map(|(s, x)| (s.to_owned(), x.meta.name.clone()))
            });
            edges.dedup_by(|a, b| a.0 == b.0);
            for (to, kind) in edges {
                let located = index.locate(db, &to);
                let label = located.map_or_else(
                    || "(object outside the loaded schemas)".to_owned(),
                    |(s, o): (&str, &Object)| format!("{s}.{}", o.meta.name),
                );
                let cycle = self.path.contains(&to);
                self.out.push(DepRow {
                    depth,
                    id: to.clone(),
                    label,
                    kind: located.map(|(_, o)| o.meta.kind),
                    edge: dep_label(kind),
                    cycle,
                });
                if !cycle && depth + 1 < self.max_depth {
                    self.path.insert(to.clone());
                    self.walk(&to, depth + 1);
                    self.path.remove(&to);
                }
            }
        }
    }
    let mut w = Walker {
        db,
        index,
        dir,
        max_depth,
        path: HashSet::from([id.clone()]),
        out: Vec::new(),
    };
    w.walk(id, 0);
    w.out
}

/// `COMMENT ON …` for an object (or one of its columns) with `comment` (empty removes it).
/// `None` for kinds the statement does not cover.
pub fn comment_on_sql(
    dialect: &dyn Dialect,
    schema: &str,
    object: &Object,
    column: Option<&str>,
    comment: &str,
) -> Result<Option<String>, CoreError> {
    let qualified = format!(
        "{}.{}",
        dialect.quote_ident(schema)?,
        dialect.quote_ident(&object.meta.name)?
    );
    let noun = match (object.meta.kind, column) {
        (ObjectKind::Table | ObjectKind::PartitionedTable | ObjectKind::ForeignTable, None) => {
            "TABLE"
        }
        (ObjectKind::View, None) => "VIEW",
        (ObjectKind::MaterializedView, None) => "MATERIALIZED VIEW",
        (ObjectKind::Sequence, None) => "SEQUENCE",
        (ObjectKind::Type | ObjectKind::Domain, None) => "TYPE",
        (
            ObjectKind::Table
            | ObjectKind::PartitionedTable
            | ObjectKind::ForeignTable
            | ObjectKind::View
            | ObjectKind::MaterializedView,
            Some(_),
        ) => "COLUMN",
        _ => return Ok(None),
    };
    let target = match column {
        Some(c) => format!("{qualified}.{}", dialect.quote_ident(c)?),
        None => qualified,
    };
    let value = if comment.is_empty() {
        "NULL".to_owned()
    } else {
        dialect.literal(comment)
    };
    Ok(Some(format!("COMMENT ON {noun} {target} IS {value}")))
}
