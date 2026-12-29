//! The edits of the object dialogs (Phase 14k): a form per kind of object, turned into an
//! edited copy of the schema that was read. The statements come from the same diff and
//! generators as everything else, so what is shown is what runs. Roles are not part of the
//! object model and are written here directly. Pure: no I/O, no UI.

use std::collections::BTreeSet;

use saveslot_core::{EngineKind, IndexKey, SchemaStatement, dialect_for, split_top_level, sql};
use saveslot_model::{
    Attribute, Body, DatabaseModel, DomainBody, GenericBody, Level, Object, ObjectId, ObjectKind,
    SchemaModel, SequenceBody, SequenceOptions, TypeBody, TypeShape, ViewBody,
};

mod mysql_user;
pub use mysql_user::MYSQL_PASSWORD_MASK;

use crate::diff::{DiffOptions, Side, diff};
use crate::draft::DraftError;
use crate::{DdlError, DdlOptions, new_index, script};

fn invalid(message: impl Into<String>) -> DraftError {
    DraftError::Invalid(message.into())
}

/// Which object the dialog makes or changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftKind {
    View,
    MaterializedView,
    /// An index of this table.
    Index {
        table: String,
    },
    Sequence,
    Schema,
    Extension,
    Enum,
    Composite,
    Domain,
}

impl DraftKind {
    pub fn label(&self) -> &'static str {
        match self {
            DraftKind::View => "view",
            DraftKind::MaterializedView => "materialized view",
            DraftKind::Index { .. } => "index",
            DraftKind::Sequence => "sequence",
            DraftKind::Schema => "schema",
            DraftKind::Extension => "extension",
            DraftKind::Enum => "enum type",
            DraftKind::Composite => "composite type",
            DraftKind::Domain => "domain",
        }
    }

    fn object_kind(&self) -> ObjectKind {
        match self {
            DraftKind::View => ObjectKind::View,
            DraftKind::MaterializedView => ObjectKind::MaterializedView,
            DraftKind::Index { .. } => ObjectKind::Table,
            DraftKind::Sequence => ObjectKind::Sequence,
            DraftKind::Schema => ObjectKind::Table,
            DraftKind::Extension => ObjectKind::Extension,
            DraftKind::Enum | DraftKind::Composite => ObjectKind::Type,
            DraftKind::Domain => ObjectKind::Domain,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldValue {
    Line(String),
    /// Several lines.
    Text(String),
    Flag(bool),
    /// Typed but never shown, logged or kept: a password (ADR-076).
    Secret(String),
    Choice {
        value: String,
        options: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormField {
    pub label: &'static str,
    pub value: FieldValue,
    /// Shown, but not changeable on an object that exists.
    pub locked: bool,
    pub hint: &'static str,
}

fn line(label: &'static str, value: impl Into<String>, hint: &'static str) -> FormField {
    FormField {
        label,
        value: FieldValue::Line(value.into()),
        locked: false,
        hint,
    }
}

fn text(label: &'static str, value: impl Into<String>, hint: &'static str) -> FormField {
    FormField {
        value: FieldValue::Text(value.into()),
        ..line(label, "", hint)
    }
}

fn flag(label: &'static str, value: bool) -> FormField {
    FormField {
        value: FieldValue::Flag(value),
        ..line(label, "", "")
    }
}

const NAME: &str = "Name";
const COMMENT: &str = "Comment";
const DEFINITION: &str = "Query";
const KEYS: &str = "Columns or expressions";
const METHOD: &str = "Method";
const UNIQUE: &str = "Unique";
const WHERE: &str = "Where";
const CONCURRENTLY: &str = "Build without locking (CONCURRENTLY)";
const DATA_TYPE: &str = "Type";
const START: &str = "Start";
const INCREMENT: &str = "Increment";
const MINIMUM: &str = "Minimum";
const MAXIMUM: &str = "Maximum";
const CACHE: &str = "Cache";
const CYCLE: &str = "Start again at the end";
const OWNER: &str = "Owner";
const VERSION: &str = "Version";
const LABELS: &str = "Values";
const ATTRIBUTES: &str = "Attributes";
const BASE_TYPE: &str = "Base type";
const DEFAULT: &str = "Default";
const NOT_NULL: &str = "Not null";
const CHECKS: &str = "Checks";

/// What the server offers that the form depends on.
#[derive(Debug, Clone, Default)]
pub struct DraftContext {
    /// `(name, versions)` of the extensions that can be installed.
    pub extensions: Vec<(String, Vec<String>)>,
    /// Whether an index can be built `CONCURRENTLY`.
    pub concurrent_index: bool,
    /// See [`DdlOptions::fixed_indexed_types`].
    pub fixed_indexed_types: bool,
}

#[derive(Debug, Clone)]
pub struct ObjectDraft {
    engine: EngineKind,
    database: String,
    base: SchemaModel,
    kind: DraftKind,
    /// The name of the object being changed; `None` makes a new one.
    origin: Option<String>,
    context: DraftContext,
    fields: Vec<FormField>,
}

fn find<'a>(schema: &'a SchemaModel, kind: &DraftKind, name: &str) -> Option<&'a Object> {
    let (kind, name) = match kind {
        DraftKind::Index { table } => (None, table.as_str()),
        other => (Some(other.object_kind()), name),
    };
    schema.objects.iter().find(|o| {
        o.meta.name == name
            && match kind {
                Some(k) => o.meta.kind == k,
                None => o.meta.kind.is_relation(),
            }
    })
}

/// `column, lower(name) desc` as index keys.
fn keys_of(text: &str) -> Vec<IndexKey> {
    split_top_level(text)
        .into_iter()
        .filter(|k| !k.trim().is_empty())
        .map(|k| {
            let k = k.trim();
            let lower = k.to_ascii_lowercase();
            let descending = lower.ends_with(" desc");
            let cut = if descending {
                k.len() - " desc".len()
            } else if lower.ends_with(" asc") {
                k.len() - " asc".len()
            } else {
                k.len()
            };
            IndexKey {
                expr: k[..cut].trim().to_owned(),
                descending,
                ..IndexKey::default()
            }
        })
        .collect()
}

fn keys_text(keys: &[IndexKey]) -> String {
    keys.iter()
        .map(|k| {
            let direction = if k.descending { " DESC" } else { "" };
            format!("{}{direction}", k.expr)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty())
}

impl ObjectDraft {
    /// A new object in `schema`; for [`DraftKind::Schema`], `schema` is an empty one without a
    /// name.
    pub fn create(
        engine: EngineKind,
        database: &str,
        schema: SchemaModel,
        kind: DraftKind,
        context: DraftContext,
    ) -> Self {
        let mut draft = Self {
            engine,
            database: database.to_owned(),
            base: schema,
            kind,
            origin: None,
            context,
            fields: Vec::new(),
        };
        draft.fields = draft.form(None);
        draft
    }

    /// The object `name` of `schema`, read at [`Level::Sources`].
    pub fn modify(
        engine: EngineKind,
        database: &str,
        schema: SchemaModel,
        kind: DraftKind,
        name: &str,
        context: DraftContext,
    ) -> Result<Self, DraftError> {
        let gone = || {
            invalid(format!(
                "There is no {} named {name} any more.",
                kind.label()
            ))
        };
        if kind != DraftKind::Schema {
            let object = find(&schema, &kind, name).ok_or_else(gone)?;
            if let DraftKind::Index { table } = &kind {
                let has = matches!(&object.body, Body::Table(t)
                    if t.indexes.iter().any(|i| i.name == name));
                if !has {
                    return Err(invalid(format!("{table} has no index {name} any more.")));
                }
            }
        }
        let mut draft = Self {
            engine,
            database: database.to_owned(),
            base: schema,
            kind,
            origin: Some(name.to_owned()),
            context,
            fields: Vec::new(),
        };
        draft.fields = draft.form(Some(name));
        Ok(draft)
    }

    /// The fields, filled from the object `origin`.
    fn form(&self, origin: Option<&str>) -> Vec<FormField> {
        let object = origin.and_then(|n| find(&self.base, &self.kind, n));
        let body = object.map(|o| &o.body);
        let mut name = line(NAME, origin.unwrap_or_default(), "");
        name.locked = origin.is_some();
        let comment = object
            .filter(|_| !matches!(self.kind, DraftKind::Index { .. }))
            .and_then(|o| o.meta.comment.clone())
            .unwrap_or_default();
        let comment = line(COMMENT, comment, "");
        let server = self.engine != EngineKind::Sqlite;
        let mut out = vec![name];
        match &self.kind {
            DraftKind::View | DraftKind::MaterializedView => {
                let definition = match body {
                    Some(Body::View(v)) => v.definition.clone().unwrap_or_default(),
                    _ => String::new(),
                };
                out.push(text(DEFINITION, definition, "SELECT …"));
            }
            DraftKind::Index { .. } => {
                let index = match body {
                    Some(Body::Table(t)) => t.indexes.iter().find(|i| Some(&*i.name) == origin),
                    _ => None,
                };
                let keys = index.map(|i| keys_text(&i.keys)).unwrap_or_default();
                out.push(line(KEYS, keys, "name, lower(email) desc"));
                if server {
                    let method = index.map_or("btree", |i| &i.method);
                    let mut options = vec!["btree", "hash", "gin", "gist"];
                    if self.engine == EngineKind::Postgres {
                        options.extend(["spgist", "brin"]);
                    }
                    out.push(FormField {
                        value: FieldValue::Choice {
                            value: method.to_owned(),
                            options: options.into_iter().map(str::to_owned).collect(),
                        },
                        ..line(METHOD, "", "")
                    });
                }
                out.push(flag(UNIQUE, index.is_some_and(|i| i.unique)));
                let predicate = index.and_then(|i| i.predicate.clone()).unwrap_or_default();
                out.push(line(WHERE, predicate, "deleted_at IS NULL"));
                if self.context.concurrent_index {
                    out.push(flag(CONCURRENTLY, false));
                }
                return out;
            }
            DraftKind::Sequence => {
                let q = match body {
                    Some(Body::Sequence(q)) => q.options.clone(),
                    _ => SequenceOptions {
                        data_type: "bigint".into(),
                        start: 1,
                        increment: 1,
                        min: 1,
                        max: i64::MAX,
                        cache: 1,
                        cycle: false,
                    },
                };
                out.push(line(DATA_TYPE, q.data_type, "smallint, integer or bigint"));
                out.push(line(START, q.start.to_string(), ""));
                out.push(line(INCREMENT, q.increment.to_string(), ""));
                out.push(line(MINIMUM, q.min.to_string(), ""));
                out.push(line(MAXIMUM, q.max.to_string(), ""));
                out.push(line(CACHE, q.cache.to_string(), ""));
                out.push(flag(CYCLE, q.cycle));
            }
            DraftKind::Schema => {
                let owner = origin.and(self.base.owner.clone()).unwrap_or_default();
                out.push(line(OWNER, owner, "role name"));
                return out;
            }
            DraftKind::Extension => {
                let installed = match body {
                    Some(Body::Generic(g)) => g
                        .attrs
                        .iter()
                        .find(|(k, _)| k == "version")
                        .map(|(_, v)| v.clone()),
                    _ => None,
                };
                let chosen = origin
                    .map(str::to_owned)
                    .or_else(|| self.context.extensions.first().map(|(n, _)| n.clone()))
                    .unwrap_or_default();
                let versions = self
                    .context
                    .extensions
                    .iter()
                    .find(|(n, _)| *n == chosen)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default();
                if origin.is_none() {
                    out[0].value = FieldValue::Choice {
                        value: chosen,
                        options: self
                            .context
                            .extensions
                            .iter()
                            .map(|(n, _)| n.clone())
                            .collect(),
                    };
                }
                let version = installed
                    .or_else(|| versions.last().cloned())
                    .unwrap_or_default();
                out.push(FormField {
                    value: FieldValue::Choice {
                        value: version,
                        options: versions,
                    },
                    ..line(VERSION, "", "")
                });
                return out;
            }
            DraftKind::Enum => {
                let labels = match body {
                    Some(Body::Type(TypeBody {
                        shape: TypeShape::Enum(labels),
                        ..
                    })) => labels.join("\n"),
                    _ => String::new(),
                };
                out.push(text(LABELS, labels, "one value on each line"));
            }
            DraftKind::Composite => {
                let attributes = match body {
                    Some(Body::Type(TypeBody {
                        shape: TypeShape::Composite(a),
                        ..
                    })) => a
                        .iter()
                        .map(|a| format!("{} {}", a.name, a.type_name))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                };
                out.push(text(ATTRIBUTES, attributes, "name type, one on each line"));
            }
            DraftKind::Domain => {
                let d = match body {
                    Some(Body::Domain(d)) => d.clone(),
                    _ => DomainBody::default(),
                };
                let mut base = line(BASE_TYPE, d.base_type, "text");
                base.locked = origin.is_some();
                out.push(base);
                out.push(line(DEFAULT, d.default.unwrap_or_default(), ""));
                out.push(flag(NOT_NULL, d.not_null));
                let checks = d
                    .checks
                    .iter()
                    .map(|(name, check)| format!("{name} {check}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                out.push(text(
                    CHECKS,
                    checks,
                    "name CHECK (VALUE > 0), one on each line",
                ));
            }
        }
        out.push(comment);
        out
    }

    pub fn kind(&self) -> &DraftKind {
        &self.kind
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    pub fn schema_name(&self) -> &str {
        &self.base.name
    }

    pub fn is_new(&self) -> bool {
        self.origin.is_none()
    }

    pub fn fields(&self) -> &[FormField] {
        &self.fields
    }

    /// Change the field at `at`. A locked field stays as it was.
    pub fn set(&mut self, at: usize, value: &str) {
        let Some(field) = self.fields.get_mut(at).filter(|f| !f.locked) else {
            return;
        };
        match &mut field.value {
            FieldValue::Line(v) | FieldValue::Text(v) | FieldValue::Secret(v) => {
                *v = value.to_owned()
            }
            FieldValue::Flag(v) => *v = value == "true",
            FieldValue::Choice { value: v, .. } => *v = value.to_owned(),
        }
        // Another extension has other versions.
        if self.kind == DraftKind::Extension && at == 0 {
            let versions = self
                .context
                .extensions
                .iter()
                .find(|(n, _)| n == value)
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            for f in &mut self.fields {
                if f.label == VERSION {
                    f.value = FieldValue::Choice {
                        value: versions.last().cloned().unwrap_or_default(),
                        options: versions.clone(),
                    };
                }
            }
        }
    }

    fn value(&self, label: &str) -> &str {
        match self
            .fields
            .iter()
            .find(|f| f.label == label)
            .map(|f| &f.value)
        {
            Some(FieldValue::Line(v) | FieldValue::Text(v)) => v.trim(),
            Some(FieldValue::Choice { value, .. }) => value,
            _ => "",
        }
    }

    fn flagged(&self, label: &str) -> bool {
        self.fields
            .iter()
            .any(|f| f.label == label && f.value == FieldValue::Flag(true))
    }

    fn number(&self, label: &str) -> Result<i64, DraftError> {
        self.value(label)
            .parse()
            .map_err(|_| invalid(format!("{label} has to be a whole number.")))
    }

    /// The body of the object as the form has it; `old` supplies what the form does not show.
    fn body(&self, old: Option<&Body>) -> Result<Body, DraftError> {
        Ok(match &self.kind {
            DraftKind::View | DraftKind::MaterializedView => {
                let definition = self.value(DEFINITION).trim_end_matches(';').trim_end();
                check_query(self.engine, definition)?;
                let mut v = match old {
                    Some(Body::View(v)) => v.clone(),
                    _ => ViewBody::default(),
                };
                if v.definition.as_deref() != Some(definition) {
                    // The columns are the server's to say.
                    v.columns.clear();
                    v.definition = Some(definition.to_owned());
                }
                Body::View(v)
            }
            DraftKind::Sequence => {
                let mut q = match old {
                    Some(Body::Sequence(q)) => q.clone(),
                    _ => SequenceBody::default(),
                };
                q.options = SequenceOptions {
                    data_type: self.value(DATA_TYPE).to_owned(),
                    start: self.number(START)?,
                    increment: self.number(INCREMENT)?,
                    min: self.number(MINIMUM)?,
                    max: self.number(MAXIMUM)?,
                    cache: self.number(CACHE)?,
                    cycle: self.flagged(CYCLE),
                };
                Body::Sequence(q)
            }
            DraftKind::Extension => {
                let version = self.value(VERSION);
                let mut g = match old {
                    Some(Body::Generic(g)) => g.clone(),
                    _ => GenericBody::default(),
                };
                g.attrs.retain(|(k, _)| k != "version");
                if !version.is_empty() {
                    g.attrs.push(("version".into(), version.to_owned()));
                }
                Body::Generic(g)
            }
            DraftKind::Enum => {
                let labels: Vec<String> = lines(self.value(LABELS)).map(str::to_owned).collect();
                if labels.iter().collect::<BTreeSet<_>>().len() != labels.len() {
                    return Err(invalid("A value is listed twice."));
                }
                Body::Type(TypeBody {
                    shape: TypeShape::Enum(labels),
                    source: None,
                })
            }
            DraftKind::Composite => {
                let attributes = lines(self.value(ATTRIBUTES))
                    .map(|l| {
                        l.trim_end_matches(',')
                            .split_once(char::is_whitespace)
                            .map(|(name, type_name)| Attribute {
                                name: name.to_owned(),
                                type_name: type_name.trim().to_owned(),
                            })
                            .ok_or_else(|| invalid(format!("{l} needs a name and a type.")))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if attributes.is_empty() {
                    return Err(invalid("A composite type needs at least one attribute."));
                }
                Body::Type(TypeBody {
                    shape: TypeShape::Composite(attributes),
                    source: None,
                })
            }
            DraftKind::Domain => {
                let base_type = self.value(BASE_TYPE);
                if base_type.is_empty() {
                    return Err(invalid("A domain needs a base type."));
                }
                let mut d = match old {
                    Some(Body::Domain(d)) => d.clone(),
                    _ => DomainBody::default(),
                };
                d.base_type = base_type.to_owned();
                d.default = Some(self.value(DEFAULT).to_owned()).filter(|v| !v.is_empty());
                d.not_null = self.flagged(NOT_NULL);
                d.checks = lines(self.value(CHECKS))
                    .map(|l| {
                        l.split_once(char::is_whitespace)
                            .filter(|(name, _)| !name.eq_ignore_ascii_case("check"))
                            .map(|(name, check)| (name.to_owned(), check.trim().to_owned()))
                            .ok_or_else(|| invalid(format!("Write a check as name CHECK (…): {l}")))
                    })
                    .collect::<Result<_, _>>()?;
                d.source = None;
                Body::Domain(d)
            }
            DraftKind::Index { .. } | DraftKind::Schema => Body::None,
        })
    }

    /// The schema as the form leaves it.
    fn edited(&self) -> Result<SchemaModel, DraftError> {
        let mut right = self.base.clone();
        let name = self.value(NAME);
        if name.is_empty() && !matches!(self.kind, DraftKind::Index { .. }) {
            return Err(invalid(format!("The {} needs a name.", self.kind.label())));
        }
        match &self.kind {
            DraftKind::Schema => {
                right.name = name.to_owned();
                right.owner = Some(self.value(OWNER).to_owned()).filter(|o| !o.is_empty());
            }
            DraftKind::Index { table } => {
                let keys = keys_of(self.value(KEYS));
                if keys.is_empty() {
                    return Err(invalid("An index needs at least one column or expression."));
                }
                let chosen = if name.is_empty() {
                    let words: String = keys
                        .iter()
                        .map(|k| {
                            let word: String = k
                                .expr
                                .chars()
                                .filter(|c| c.is_alphanumeric() || *c == '_')
                                .collect();
                            word + "_"
                        })
                        .collect();
                    format!("{table}_{words}idx")
                } else {
                    name.to_owned()
                };
                let object = right
                    .objects
                    .iter_mut()
                    .find(|o| o.meta.name == *table && o.meta.kind.is_relation())
                    .ok_or_else(|| invalid(format!("There is no table named {table} any more.")))?;
                let indexes = match &mut object.body {
                    Body::Table(t) => &mut t.indexes,
                    Body::View(v) => &mut v.indexes,
                    _ => return Err(invalid(format!("{table} cannot have indexes."))),
                };
                if self.origin.is_none() && indexes.iter().any(|i| i.name == chosen) {
                    return Err(invalid(format!("{table} already has an index {chosen}.")));
                }
                let at = indexes
                    .iter()
                    .position(|i| Some(&i.name) == self.origin.as_ref());
                let mut index = at.map_or_else(new_index, |at| indexes[at].clone());
                let old = index.clone();
                index.name = chosen;
                // A key that did not change keeps its collation and operator class.
                index.keys = keys
                    .into_iter()
                    .map(|k| {
                        old.keys
                            .iter()
                            .find(|o| o.expr == k.expr && o.descending == k.descending)
                            .cloned()
                            .unwrap_or(k)
                    })
                    .collect();
                index.method = self.value(METHOD).to_owned();
                index.unique = self.flagged(UNIQUE);
                index.predicate = Some(self.value(WHERE).to_owned()).filter(|w| !w.is_empty());
                if index != old {
                    index.definition = String::new();
                }
                match at {
                    Some(at) => indexes[at] = index,
                    None => indexes.push(index),
                }
            }
            kind => {
                let exists = self.origin.is_none()
                    && right.objects.iter().any(|o| {
                        o.meta.name == name
                            && (o.meta.kind == kind.object_kind()
                                || kind.object_kind() != ObjectKind::Extension
                                    && o.meta.kind.is_relation())
                    });
                if exists {
                    return Err(invalid(format!("{}.{name} already exists.", right.name)));
                }
                let comment = Some(self.value(COMMENT).to_owned()).filter(|c| !c.is_empty());
                let at = right.objects.iter().position(|o| {
                    Some(&o.meta.name) == self.origin.as_ref() && o.meta.kind == kind.object_kind()
                });
                let body = self.body(at.map(|at| &right.objects[at].body))?;
                match at {
                    Some(at) => {
                        let o = &mut right.objects[at];
                        o.body = body;
                        if kind != &DraftKind::Extension {
                            o.meta.comment = comment;
                        }
                    }
                    None => {
                        let mut o = Object::named(
                            ObjectId::path([right.name.as_str(), name]),
                            name,
                            kind.object_kind(),
                            Level::Sources,
                        );
                        o.body = body;
                        o.meta.comment = comment;
                        right.objects.push(o);
                    }
                }
            }
        }
        Ok(right)
    }

    /// The statements that make the server match the form. Empty when nothing changed.
    pub fn statements(&self) -> Result<Vec<SchemaStatement>, DraftError> {
        let right = self.edited()?;
        let model = |schemas| DatabaseModel {
            name: self.database.clone(),
            schemas,
            shared: Vec::new(),
        };
        let new_schema = self.kind == DraftKind::Schema && self.origin.is_none();
        let left = model(if new_schema {
            Vec::new()
        } else {
            vec![self.base.clone()]
        });
        let right = model(vec![right]);
        let side = |model| Side {
            model,
            engine: self.engine,
        };
        let changes =
            diff(side(&left), side(&right), &DiffOptions::default()).map_err(DdlError::Diff)?;
        // What has to be dropped and created again keeps its owner and privileges.
        let options = DdlOptions {
            owners: true,
            grants: true,
            concurrently: self.flagged(CONCURRENTLY),
            fixed_indexed_types: self.context.fixed_indexed_types,
            ..DdlOptions::default()
        };
        Ok(script(&changes, side(&left), side(&right), &options)?)
    }

    /// Whether the object the form was filled from is different in `fresh`.
    pub fn changed_on_server(&self, fresh: &SchemaModel) -> bool {
        match (&self.origin, &self.kind) {
            (None, _) => false,
            (Some(_), DraftKind::Schema) => fresh.owner != self.base.owner,
            (Some(name), kind) => {
                let shape =
                    |s| find(s, kind, name).map(|o| (o.body.clone(), o.meta.comment.clone()));
                shape(fresh) != shape(&self.base)
            }
        }
    }
}

/// `definition` has to be one query and nothing else: it goes inside other statements.
fn check_query(engine: EngineKind, definition: &str) -> Result<(), DraftError> {
    let statements = sql::split_dialect(definition, saveslot_core::script::sql_dialect(engine));
    let [one] = statements.as_slice() else {
        return Err(invalid("Write one query."));
    };
    let query = ["SELECT", "WITH", "VALUES", "TABLE"];
    if definition[..one.region_end].ends_with(';') || !query.contains(&one.first_keyword.as_str()) {
        return Err(invalid("Write one query, starting with SELECT or WITH."));
    }
    Ok(())
}

/// The statement that returns no rows but all the columns of `definition`.
pub fn columns_probe(engine: EngineKind, definition: &str) -> Result<String, DraftError> {
    let definition = definition.trim().trim_end_matches(';').trim_end();
    check_query(engine, definition)?;
    Ok(format!(
        "SELECT * FROM (\n{definition}\n) AS saveslot_t LIMIT 0"
    ))
}

/// The text a password has in every statement that leaves the draft: the dialog swaps in the
/// verifier only at the moment of running (ADR-076).
pub const PASSWORD_MASK: &str = "PASSWORD '***'";

/// A role's name and attributes. The password is not part of it: `set_password` only says that
/// one is being set, and statements carry [`PASSWORD_MASK`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Role {
    pub name: String,
    pub login: bool,
    pub superuser: bool,
    pub create_database: bool,
    pub create_role: bool,
    pub replication: bool,
    pub bypass_rls: bool,
    /// PostgreSQL only; `None` is no limit.
    pub connection_limit: Option<i64>,
    pub valid_until: Option<String>,
    /// The roles this one is a member of.
    pub member_of: Vec<String>,
    pub set_password: bool,
}

/// `CREATE ROLE`, or `ALTER ROLE` with only what differs from `old`, then `GRANT`/`REVOKE` for the
/// memberships that changed.
pub fn role_statements(
    engine: EngineKind,
    old: Option<&Role>,
    new: &Role,
) -> Result<Vec<SchemaStatement>, DraftError> {
    let name = new.name.trim();
    if name.is_empty() {
        return Err(invalid("The role needs a name."));
    }
    if matches!(engine, EngineKind::MySql | EngineKind::MariaDb) {
        return mysql_user::statements(engine, old, new);
    }
    if new.connection_limit.is_some() && engine != EngineKind::Postgres {
        return Err(invalid("This server has no connection limit for roles."));
    }
    let dialect = dialect_for(engine);
    let quote = |n: &str| dialect.quote_ident(n).map_err(|e| invalid(e.to_string()));
    let attributes = |role: &Role| {
        [
            (role.login, "LOGIN"),
            (role.superuser, "SUPERUSER"),
            (role.create_database, "CREATEDB"),
            (role.create_role, "CREATEROLE"),
            (role.replication, "REPLICATION"),
            (role.bypass_rls, "BYPASSRLS"),
        ]
    };
    let was = old.map(attributes);
    let mut words: Vec<String> = attributes(new)
        .into_iter()
        .enumerate()
        .filter(|(i, (set, _))| match &was {
            Some(was) => was[*i].0 != *set,
            None => *set,
        })
        .map(|(_, (set, word))| {
            let no = if set { "" } else { "NO" };
            format!("{no}{word}")
        })
        .collect();
    if new.connection_limit != old.and_then(|o| o.connection_limit)
        && (old.is_some() || new.connection_limit.is_some())
    {
        words.push(format!(
            "CONNECTION LIMIT {}",
            new.connection_limit.unwrap_or(-1)
        ));
    }
    let until = new
        .valid_until
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let old_until = old.and_then(|o| o.valid_until.as_deref());
    if until != old_until && (old.is_some() || until.is_some()) {
        words.push(format!(
            "VALID UNTIL {}",
            saveslot_core::quote_literal(until.unwrap_or("infinity"))
        ));
    }
    if new.set_password {
        words.push(PASSWORD_MASK.to_owned());
    }
    let mut out = Vec::new();
    let quoted = quote(name)?;
    if old.is_none() || !words.is_empty() {
        let verb = if old.is_some() { "ALTER" } else { "CREATE" };
        let with = if words.is_empty() {
            String::new()
        } else {
            format!(" WITH {}", words.join(" "))
        };
        out.push(SchemaStatement::new(
            format!("{verb} ROLE {quoted}{with}"),
            name,
        ));
    }
    let before: BTreeSet<&str> = old
        .map(|o| o.member_of.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let after: BTreeSet<&str> = new.member_of.iter().map(String::as_str).collect();
    for r in after.difference(&before) {
        out.push(SchemaStatement::new(
            format!("GRANT {} TO {quoted}", quote(r)?),
            name,
        ));
    }
    for r in before.difference(&after) {
        out.push(SchemaStatement::new(
            format!("REVOKE {} FROM {quoted}", quote(r)?),
            name,
        ));
    }
    Ok(out)
}

/// The role dialog's form: a new role, or the attributes of one that exists.
#[derive(Debug, Clone)]
pub struct RoleDraft {
    engine: EngineKind,
    existing: Vec<Role>,
    fields: Vec<FormField>,
}

/// The entry of the role list that makes a new one.
const NEW_ROLE: &str = "(new role)";

impl RoleDraft {
    pub fn new(engine: EngineKind, existing: Vec<Role>) -> Self {
        let options = std::iter::once(NEW_ROLE.to_owned())
            .chain(existing.iter().map(|r| r.name.clone()))
            .collect();
        let mut draft = Self {
            engine,
            existing,
            fields: Vec::new(),
        };
        let picker = FormField {
            value: FieldValue::Choice {
                value: NEW_ROLE.to_owned(),
                options,
            },
            ..line("Role", "", "")
        };
        draft.fields = std::iter::once(picker)
            .chain(Self::attribute_fields(engine, None))
            .collect();
        draft
    }

    fn attribute_fields(engine: EngineKind, role: Option<&Role>) -> Vec<FormField> {
        if matches!(engine, EngineKind::MySql | EngineKind::MariaDb) {
            return mysql_user::attribute_fields(role);
        }
        let mut name = line(NAME, role.map(|r| r.name.clone()).unwrap_or_default(), "");
        name.locked = role.is_some();
        let role = role.cloned().unwrap_or_default();
        vec![
            name,
            flag("Can log in", role.login),
            flag("Superuser", role.superuser),
            flag("Can create databases", role.create_database),
            flag("Can create roles", role.create_role),
            flag("Can replicate", role.replication),
            flag("Bypasses row security", role.bypass_rls),
            line(
                "Connection limit",
                role.connection_limit
                    .map(|n| n.to_string())
                    .unwrap_or_default(),
                if engine == EngineKind::Postgres {
                    "Blank for no limit"
                } else {
                    "Not available on this server"
                },
            ),
            line(
                "Valid until",
                role.valid_until.clone().unwrap_or_default(),
                "Blank for ever, e.g. 2030-01-01",
            ),
            line(
                "Member of",
                role.member_of.join(", "),
                "Roles, comma-separated",
            ),
            FormField {
                value: FieldValue::Secret(String::new()),
                ..line("Password", "", "Blank keeps it; never shown or saved")
            },
        ]
    }

    fn chosen(&self) -> Option<&Role> {
        match self.fields.first().map(|f| &f.value) {
            Some(FieldValue::Choice { value, .. }) => {
                self.existing.iter().find(|r| r.name == *value)
            }
            _ => None,
        }
    }

    pub fn is_new(&self) -> bool {
        self.chosen().is_none()
    }

    pub fn fields(&self) -> &[FormField] {
        &self.fields
    }

    pub fn set(&mut self, at: usize, value: &str) {
        let Some(field) = self.fields.get_mut(at).filter(|f| !f.locked) else {
            return;
        };
        match &mut field.value {
            FieldValue::Line(v) | FieldValue::Text(v) | FieldValue::Secret(v) => {
                *v = value.to_owned()
            }
            FieldValue::Flag(v) => *v = value == "true",
            FieldValue::Choice { value: v, .. } => *v = value.to_owned(),
        }
        if at == 0 {
            let attributes = Self::attribute_fields(self.engine, self.chosen());
            self.fields.truncate(1);
            self.fields.extend(attributes);
        }
    }

    pub fn statements(&self) -> Result<Vec<SchemaStatement>, DraftError> {
        let by = |label: &str| {
            self.fields
                .iter()
                .find(|f| f.label == label)
                .map(|f| &f.value)
        };
        let flagged = |label: &str| by(label) == Some(&FieldValue::Flag(true));
        let line = |label: &str| match by(label) {
            Some(FieldValue::Line(v) | FieldValue::Secret(v)) => v.trim().to_owned(),
            _ => String::new(),
        };
        let limit = line("Connection limit");
        let connection_limit = if limit.is_empty() {
            None
        } else {
            Some(
                limit
                    .parse::<i64>()
                    .map_err(|_| invalid("The connection limit must be a whole number."))?,
            )
        };
        let new = Role {
            name: line(NAME),
            login: flagged("Can log in"),
            superuser: flagged("Superuser"),
            create_database: flagged("Can create databases"),
            create_role: flagged("Can create roles"),
            replication: flagged("Can replicate"),
            bypass_rls: flagged("Bypasses row security"),
            connection_limit,
            valid_until: Some(line("Valid until")).filter(|v| !v.is_empty()),
            member_of: line("Member of")
                .split(',')
                .map(|r| r.trim().to_owned())
                .filter(|r| !r.is_empty())
                .collect(),
            set_password: !line("Password").is_empty(),
        };
        role_statements(self.engine, self.chosen(), &new)
    }

    /// The password typed, for the moment of running. It is never part of a statement, a preview
    /// or history.
    pub fn password(&self) -> Option<&str> {
        match self
            .fields
            .iter()
            .find(|f| f.label == "Password")
            .map(|f| &f.value)
        {
            Some(FieldValue::Secret(v)) if !v.is_empty() => Some(v),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
