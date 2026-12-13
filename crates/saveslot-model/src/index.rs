//! Lookups over a [`DatabaseModel`]: by id, by qualified name (folded like the engine folds
//! unquoted identifiers), and the dependency graph in both directions.

use std::collections::HashMap;

use saveslot_core::Dialect;

use crate::types::{
    Body, ConstraintKind, DatabaseModel, Dependency, DependencyKind, Object, ObjectId, ObjectKey,
    ObjectKind,
};

/// Built once per loaded database; rebuilt after a schema is replaced.
#[derive(Debug, Default)]
pub struct ModelIndex {
    by_id: HashMap<ObjectId, (usize, usize)>,
    /// `(folded schema, folded name)` -> every object of that name (kinds can share one).
    by_name: HashMap<(String, String), Vec<(usize, usize)>>,
    uses: HashMap<ObjectId, Vec<Dependency>>,
    used_by: HashMap<ObjectId, Vec<Dependency>>,
    by_key: HashMap<ObjectKey, (usize, usize)>,
}

impl ModelIndex {
    pub fn build(db: &DatabaseModel, dialect: &dyn Dialect) -> Self {
        let mut ix = ModelIndex::default();
        for (si, schema) in db.schemas.iter().enumerate() {
            let fs = dialect.fold_case(&schema.name);
            for (oi, o) in schema.objects.iter().enumerate() {
                ix.by_id.insert(o.meta.id.clone(), (si, oi));
                ix.by_key.insert(ObjectKey::of(&schema.name, o), (si, oi));
                ix.by_name
                    .entry((fs.clone(), dialect.fold_case(&o.meta.name)))
                    .or_default()
                    .push((si, oi));
            }
            for d in &schema.dependencies {
                ix.uses.entry(d.from.clone()).or_default().push(d.clone());
                ix.used_by.entry(d.to.clone()).or_default().push(d.clone());
            }
        }
        ix.add_derived_edges(db, dialect);
        ix
    }

    /// Edges the catalogs do not list as dependencies but the model knows: a table with a foreign
    /// key depends on the referenced table, a trigger on its table. Resolved by name, so they work
    /// across schemas and need no stored copy.
    fn add_derived_edges(&mut self, db: &DatabaseModel, dialect: &dyn Dialect) {
        let mut derived = vec![];
        for schema in &db.schemas {
            for o in &schema.objects {
                match &o.body {
                    Body::Table(t) => {
                        for c in t
                            .constraints
                            .iter()
                            .filter(|c| c.kind == ConstraintKind::ForeignKey)
                        {
                            if let Some(f) = &c.foreign
                                && let Some(to) =
                                    self.resolve_relation(db, dialect, &f.schema, &f.table)
                            {
                                derived.push(Dependency {
                                    from: o.meta.id.clone(),
                                    to,
                                    kind: DependencyKind::Normal,
                                });
                            }
                        }
                    }
                    Body::Trigger(t) => {
                        if let Some(to) = self.resolve_relation(db, dialect, &t.table.0, &t.table.1)
                        {
                            derived.push(Dependency {
                                from: o.meta.id.clone(),
                                to,
                                kind: DependencyKind::Auto,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        for d in derived {
            let known = self
                .uses
                .get(&d.from)
                .is_some_and(|v| v.iter().any(|e| e.to == d.to));
            if !known && d.from != d.to {
                self.uses.entry(d.from.clone()).or_default().push(d.clone());
                self.used_by.entry(d.to.clone()).or_default().push(d);
            }
        }
    }

    fn resolve_relation(
        &self,
        db: &DatabaseModel,
        dialect: &dyn Dialect,
        schema: &str,
        name: &str,
    ) -> Option<ObjectId> {
        self.find(db, dialect, schema, name)
            .into_iter()
            .find(|o| o.meta.kind.is_relation())
            .map(|o| o.meta.id.clone())
    }

    pub fn get<'a>(&self, db: &'a DatabaseModel, id: &ObjectId) -> Option<&'a Object> {
        let (si, oi) = *self.by_id.get(id)?;
        db.schemas.get(si)?.objects.get(oi)
    }

    /// The object an OID-independent key names.
    pub fn by_key<'a>(&self, db: &'a DatabaseModel, key: &ObjectKey) -> Option<&'a Object> {
        let (si, oi) = *self.by_key.get(key)?;
        db.schemas.get(si)?.objects.get(oi)
    }

    /// The schema name and object of `id`.
    pub fn locate<'a>(
        &self,
        db: &'a DatabaseModel,
        id: &ObjectId,
    ) -> Option<(&'a str, &'a Object)> {
        let (si, oi) = *self.by_id.get(id)?;
        let schema = db.schemas.get(si)?;
        Some((schema.name.as_str(), schema.objects.get(oi)?))
    }

    /// Objects named `name` in `schema`, matched the way the engine matches unquoted names.
    pub fn find<'a>(
        &self,
        db: &'a DatabaseModel,
        dialect: &dyn Dialect,
        schema: &str,
        name: &str,
    ) -> Vec<&'a Object> {
        self.by_name
            .get(&(dialect.fold_case(schema), dialect.fold_case(name)))
            .into_iter()
            .flatten()
            .filter_map(|&(si, oi)| db.schemas.get(si)?.objects.get(oi))
            .collect()
    }

    /// Objects the server creates on behalf of another and the explorer hides by default: members
    /// of an extension, and helpers such as a range type's constructors (an `Internal` dependency
    /// on their type). Sequences owned by a column are shown: they are objects users query.
    pub fn is_member(&self, db: &DatabaseModel, id: &ObjectId) -> bool {
        let kind = self.get(db, id).map(|o| o.meta.kind);
        self.uses.get(id).is_some_and(|edges| {
            edges.iter().any(|d| match d.kind {
                DependencyKind::Extension => true,
                DependencyKind::Internal => kind != Some(ObjectKind::Sequence),
                _ => false,
            })
        })
    }

    /// What `id` depends on ("Depends on").
    pub fn depends_on(&self, id: &ObjectId) -> &[Dependency] {
        self.uses.get(id).map_or(&[], Vec::as_slice)
    }

    /// What depends on `id` ("Used by"), optionally only edges of one kind.
    pub fn used_by(&self, id: &ObjectId, kind: Option<DependencyKind>) -> Vec<&Dependency> {
        self.used_by
            .get(id)
            .into_iter()
            .flatten()
            .filter(|d| kind.is_none_or(|k| d.kind == k))
            .collect()
    }
}
