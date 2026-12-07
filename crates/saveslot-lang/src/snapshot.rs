//! The model as the analysis sees it: one database, its lookup index and the engine's rules.

use std::sync::Arc;

use saveslot_core::{Dialect as CoreDialect, EngineKind, dialect_for};
use saveslot_model::{Body, DatabaseModel, ModelIndex, Object, ObjectKind};

use crate::names::{Folding, Name};
use crate::ty::Ty;

/// A column as the analysis knows it, wherever it came from (a table, a CTE, a derived table).
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnInfo {
    pub name: String,
    pub ty: Ty,
    /// Hidden from `*` (CockroachDB's `rowid`) but still addressable.
    pub hidden: bool,
}

impl ColumnInfo {
    pub fn new(name: impl Into<String>, ty: Ty) -> Self {
        Self {
            name: name.into(),
            ty,
            hidden: false,
        }
    }
}

/// An immutable view of one database's model plus the index that makes lookups cheap. Cheap to
/// share: the analysis of every open file holds the same `Arc`.
pub struct ModelSnapshot {
    engine: EngineKind,
    dialect: &'static dyn CoreDialect,
    db: Arc<DatabaseModel>,
    index: ModelIndex,
}

impl std::fmt::Debug for ModelSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelSnapshot")
            .field("engine", &self.engine)
            .field("database", &self.db.name)
            .field("schemas", &self.db.schemas.len())
            .finish()
    }
}

impl ModelSnapshot {
    pub fn new(engine: EngineKind, db: Arc<DatabaseModel>) -> Self {
        let dialect = dialect_for(engine);
        let index = ModelIndex::build(&db, dialect);
        Self {
            engine,
            dialect,
            db,
            index,
        }
    }

    /// A snapshot with nothing in it: every name resolves to "unknown", never to "not found".
    pub fn empty(engine: EngineKind) -> Self {
        Self::new(
            engine,
            Arc::new(DatabaseModel {
                name: String::new(),
                schemas: Vec::new(),
                shared: Vec::new(),
            }),
        )
    }

    pub fn engine(&self) -> EngineKind {
        self.engine
    }

    pub fn dialect(&self) -> &'static dyn CoreDialect {
        self.dialect
    }

    pub fn database(&self) -> &DatabaseModel {
        &self.db
    }

    pub fn index(&self) -> &ModelIndex {
        &self.index
    }

    pub fn is_empty(&self) -> bool {
        self.db.schemas.is_empty()
    }

    pub(crate) fn schema_name(&self, folding: &Folding, name: &Name) -> Option<&str> {
        self.db
            .schemas
            .iter()
            .find(|s| folding.matches(&s.name, name))
            .map(|s| s.name.as_str())
    }

    /// Objects called `name` in `schema` for which `keep` holds, matched exactly as the engine
    /// would (the index folds both sides, so its hits are filtered again).
    pub(crate) fn find(
        &self,
        folding: &Folding,
        schema: &str,
        name: &Name,
        keep: impl Fn(ObjectKind) -> bool,
    ) -> Vec<&Object> {
        self.index
            .find(&self.db, self.dialect, schema, &name.text)
            .into_iter()
            .filter(|o| keep(o.meta.kind) && folding.matches(&o.meta.name, name))
            .collect()
    }
}

/// The columns of a table or view, or `None` when the model has not loaded them.
pub(crate) fn columns_of(object: &Object) -> Option<Vec<ColumnInfo>> {
    let columns = match &object.body {
        Body::Table(t) => &t.columns,
        Body::View(v) => &v.columns,
        _ => return None,
    };
    Some(
        columns
            .iter()
            .map(|c| ColumnInfo {
                name: c.name.clone(),
                ty: Ty::from_type_name(&c.type_name),
                hidden: c.hidden,
            })
            .collect(),
    )
}
