//! The data the analysis produces: scopes with their sources, and what each name resolved to.

use std::collections::BTreeSet;
use std::ops::Range;

use saveslot_model::ObjectId;

use crate::snapshot::ColumnInfo;
use crate::ty::Ty;

/// Where a column lives.
#[derive(Debug, Clone, PartialEq)]
pub enum ColumnOwner {
    /// A table or view of the model.
    Object(ObjectId),
    /// A table the script itself creates.
    Local(String),
    /// A derived table, function table or `VALUES` list; the alias if it has one.
    Derived(Option<String>),
}

/// What a name in the text refers to.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolved {
    /// A relation or routine of the model.
    Object(ObjectId),
    Column {
        owner: ColumnOwner,
        name: String,
        ty: Ty,
    },
    /// A column of a `WITH` query.
    CteColumn { cte: String, name: String, ty: Ty },
    /// A name of the select list, used in `ORDER BY` / `GROUP BY`.
    Alias { name: String, ty: Ty },
    /// A table the script creates earlier (`CREATE [TEMP] TABLE`).
    Local { name: String },
    /// A `WITH` query used as a table.
    Cte { name: String },
    /// Cannot be told: the model has not loaded the part that would decide. Never an error.
    Unknown,
    /// Everything that could hold the name is known, and none does. Diagnostics may report this.
    NotFound,
    /// More than one candidate; the engine would reject the name.
    Ambiguous(Vec<Resolved>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    Relation,
    Column,
    Function,
}

/// A name in the text and what it resolved to.
#[derive(Debug, Clone, PartialEq)]
pub struct Reference {
    pub range: Range<usize>,
    pub kind: RefKind,
    pub resolved: Resolved,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceKind {
    Object(ObjectId),
    Local(String),
    Cte(String),
    Derived,
    Function(String),
    /// A name that did not resolve; its columns are unknown.
    Unknown,
}

/// One entry of a `FROM` clause (or the target of a DML statement): what a qualifier can name.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// The alias, or the table's own name.
    pub name: Option<String>,
    pub kind: SourceKind,
    pub columns: Vec<ColumnInfo>,
    /// False when the model has not loaded the columns, so a missing name proves nothing.
    pub complete: bool,
    pub(crate) name_key: Option<String>,
    pub(crate) schema_key: Option<String>,
    /// Columns merged by `USING` / `NATURAL`: still addressable as `t.c`, not as bare `c`.
    pub(crate) merged: BTreeSet<String>,
    /// Where the name is introduced: the alias, or the table's own name in the `FROM` item.
    pub decl: Option<Range<usize>>,
}

/// A `WITH` query visible in a scope.
#[derive(Debug, Clone, PartialEq)]
pub struct CteDef {
    pub name: String,
    pub columns: Vec<ColumnInfo>,
    pub complete: bool,
    pub(crate) key: String,
    /// The name in `WITH name AS`.
    pub decl: Range<usize>,
}

/// The names visible inside one query block (or one DML statement).
#[derive(Debug, Clone, PartialEq)]
pub struct Scope {
    pub range: Range<usize>,
    pub parent: Option<usize>,
    pub sources: Vec<Source>,
    pub ctes: Vec<CteDef>,
}
