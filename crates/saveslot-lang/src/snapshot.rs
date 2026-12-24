//! The model as the analysis sees it: one database, its lookup index and the engine's rules.

use std::collections::HashMap;
use std::sync::Arc;

use saveslot_core::{Dialect as CoreDialect, EngineKind, VirtualForeignKey, dialect_for};
use saveslot_model::{
    Body, Constraint, ConstraintKind, DatabaseModel, ForeignRef, ModelIndex, Object, ObjectId,
    ObjectKind,
};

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
    /// The virtual foreign keys, as constraints of the table that has them. Kept beside the
    /// model, which is shared with features that must not see them.
    virtual_keys: HashMap<ObjectId, Vec<Constraint>>,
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
            virtual_keys: HashMap::new(),
        }
    }

    /// Completion offers joins along these too. Keys of a table the model has not are dropped.
    #[must_use]
    pub fn with_virtual_keys(mut self, keys: &[VirtualForeignKey]) -> Self {
        for key in keys.iter().filter(|k| k.database == self.db.name) {
            let found = self
                .index
                .find(&self.db, self.dialect, &key.schema, &key.table);
            let Some(table) = found.first() else {
                continue;
            };
            let id = table.meta.id.clone();
            self.virtual_keys.entry(id).or_default().push(Constraint {
                name: key.name(),
                kind: ConstraintKind::ForeignKey,
                columns: key.columns.clone(),
                definition: String::new(),
                foreign: Some(ForeignRef {
                    schema: key.ref_schema.clone(),
                    table: key.ref_table.clone(),
                    columns: key.ref_columns.clone(),
                    on_update: String::new(),
                    on_delete: String::new(),
                    match_full: false,
                }),
                deferrable: false,
                initially_deferred: false,
                validated: true,
                check_expr: None,
            });
        }
        self
    }

    pub(crate) fn virtual_keys(&self, id: &ObjectId) -> &[Constraint] {
        self.virtual_keys.get(id).map_or(&[], Vec::as_slice)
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
            .find(|s| folding.matches_table(&s.name, name))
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
            .filter(|o| {
                keep(o.meta.kind)
                    && if o.meta.kind.is_relation() {
                        folding.matches_table(&o.meta.name, name)
                    } else {
                        folding.matches(&o.meta.name, name)
                    }
            })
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
