//! The data of the object model. Serialized with postcard, which is not self-describing: no
//! `skip_serializing_if`, `flatten` or untagged enums here, and new fields change `MODEL_VERSION`.

use saveslot_core::{EngineKind, IndexKey};
use serde::{Deserialize, Serialize};

/// Bump on every change to a serialized type. Stored models of version 6 are still read (ADR-098,
/// `codec.rs`), and those of any other version are discarded.
pub const MODEL_VERSION: u32 = 7;

/// Stable identity of an object: the catalog and OID where the engine has them (a `pg_class` and
/// a `pg_proc` row may share an OID number, so the catalog is part of the id), else the qualified
/// name path.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ObjectId {
    Oid { class: u32, oid: u32 },
    Path(Vec<String>),
}

impl ObjectId {
    /// An id from a path such as `["main", "orders"]`.
    pub fn path<I, S>(parts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        ObjectId::Path(parts.into_iter().map(Into::into).collect())
    }
}

/// What names an object when object ids mean nothing, across two servers (ADR-058): kind,
/// schema, name, and what tells same-named objects apart.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectKey {
    pub kind: ObjectKind,
    pub schema: String,
    pub name: String,
    /// Argument types of a routine; the table of a trigger, rule or policy; else empty.
    pub qualifier: String,
}

impl ObjectKey {
    pub fn of(schema: &str, object: &Object) -> Self {
        let qualifier = match &object.body {
            Body::Routine(r) => r.argument_types.clone(),
            Body::Trigger(t) => t.table.1.clone(),
            Body::Generic(g) => g
                .attrs
                .iter()
                .find(|(k, _)| k == "table")
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        Self {
            kind: object.meta.kind,
            schema: schema.to_owned(),
            name: object.meta.name.clone(),
            qualifier,
        }
    }
}

/// How much of an object was loaded. `Names < Structure < Sources`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    /// Object names and kinds.
    Names,
    /// Plus columns, keys, indexes, constraints, comments and routine signatures.
    Structure,
    /// Plus bodies and definitions and grants.
    Sources,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Names, Level::Structure, Level::Sources];

    pub fn number(self) -> u8 {
        match self {
            Level::Names => 1,
            Level::Structure => 2,
            Level::Sources => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Level::Names => "Names",
            Level::Structure => "Structure",
            Level::Sources => "Sources",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ObjectKind {
    Table,
    PartitionedTable,
    View,
    MaterializedView,
    ForeignTable,
    /// SQLite virtual table: shown, read-only.
    VirtualTable,
    Sequence,
    Function,
    Procedure,
    Aggregate,
    Type,
    Domain,
    Collation,
    Operator,
    Trigger,
    Rule,
    Policy,
    Extension,
    // Database-level objects (see `DatabaseModel::shared`).
    EventTrigger,
    ForeignDataWrapper,
    ForeignServer,
    Publication,
    Subscription,
    /// MySQL and MariaDB: a scheduled statement of a database.
    Event,
    /// MySQL and MariaDB accounts and roles: database-level, listed when the session may read them.
    User,
    Role,
    /// CockroachDB.
    Region,
    Job,
    Changefeed,
}

impl ObjectKind {
    pub fn label(self) -> &'static str {
        match self {
            ObjectKind::Table => "table",
            ObjectKind::PartitionedTable => "partitioned table",
            ObjectKind::View => "view",
            ObjectKind::MaterializedView => "materialized view",
            ObjectKind::ForeignTable => "foreign table",
            ObjectKind::VirtualTable => "virtual table",
            ObjectKind::Sequence => "sequence",
            ObjectKind::Function => "function",
            ObjectKind::Procedure => "procedure",
            ObjectKind::Aggregate => "aggregate",
            ObjectKind::Type => "type",
            ObjectKind::Domain => "domain",
            ObjectKind::Collation => "collation",
            ObjectKind::Operator => "operator",
            ObjectKind::Trigger => "trigger",
            ObjectKind::Rule => "rule",
            ObjectKind::Policy => "policy",
            ObjectKind::Extension => "extension",
            ObjectKind::EventTrigger => "event trigger",
            ObjectKind::ForeignDataWrapper => "foreign data wrapper",
            ObjectKind::ForeignServer => "foreign server",
            ObjectKind::Publication => "publication",
            ObjectKind::Subscription => "subscription",
            ObjectKind::Event => "event",
            ObjectKind::User => "user",
            ObjectKind::Role => "role",
            ObjectKind::Region => "region",
            ObjectKind::Job => "job",
            ObjectKind::Changefeed => "changefeed",
        }
    }

    /// Objects that hold rows (the explorer opens them as data).
    pub fn is_relation(self) -> bool {
        matches!(
            self,
            ObjectKind::Table
                | ObjectKind::PartitionedTable
                | ObjectKind::View
                | ObjectKind::MaterializedView
                | ObjectKind::ForeignTable
                | ObjectKind::VirtualTable
        )
    }

    /// Database-level kinds live in [`DatabaseModel::shared`], not in a schema.
    pub fn is_database_level(self) -> bool {
        matches!(
            self,
            ObjectKind::EventTrigger
                | ObjectKind::ForeignDataWrapper
                | ObjectKind::ForeignServer
                | ObjectKind::Publication
                | ObjectKind::Subscription
                | ObjectKind::Region
                | ObjectKind::User
                | ObjectKind::Role
                | ObjectKind::Job
                | ObjectKind::Changefeed
        )
    }
}

/// What every object has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectMeta {
    pub id: ObjectId,
    pub name: String,
    pub kind: ObjectKind,
    pub owner: Option<String>,
    /// At `Sources`: privileges given to others than the owner. A routine or type without an
    /// access list of its own carries the built-in ones (`PUBLIC` may execute, or use).
    pub grants: Vec<Grant>,
    /// Loaded at [`Level::Structure`] and above.
    pub comment: Option<String>,
    /// Unix seconds of the introspection that produced this object.
    pub introspected_at: u64,
    pub level: Level,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Object {
    pub meta: ObjectMeta,
    pub body: Body,
}

/// Per-kind details. Kinds without structured fields yet carry `Generic`: attributes and source
/// text are enough to browse them (a later phase adds fields when it needs them).
// Most objects of a schema are tables, so boxing them would cost an allocation each and save
// nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Body {
    /// Level `Names`: nothing beyond the metadata.
    None,
    Table(TableBody),
    View(ViewBody),
    Routine(RoutineBody),
    Trigger(TriggerBody),
    Generic(GenericBody),
    Sequence(SequenceBody),
    /// Enum, composite and range types.
    Type(TypeBody),
    Domain(DomainBody),
    Event(EventBody),
}

/// A MySQL or MariaDB event.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventBody {
    /// `EVERY 1 DAY` or `AT 2030-01-01 00:00:00`, as the server states it.
    pub schedule: String,
    /// `ENABLED`, `DISABLED` or `SLAVESIDE_DISABLED`.
    pub status: String,
    pub definer: String,
    /// At `Sources`: its `CREATE EVENT` text.
    pub source: Option<String>,
}

/// A user-defined type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeBody {
    pub shape: TypeShape,
    /// At `Sources`: its `CREATE TYPE` text.
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TypeShape {
    /// Labels in their sort order.
    Enum(Vec<String>),
    Composite(Vec<Attribute>),
    /// Only the subtype: operator classes and support functions are not read.
    Range {
        subtype: String,
    },
}

impl TypeShape {
    pub fn label(&self) -> &'static str {
        match self {
            TypeShape::Enum(_) => "enum",
            TypeShape::Composite(_) => "composite",
            TypeShape::Range { .. } => "range",
        }
    }
}

/// An attribute of a composite type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribute {
    pub name: String,
    pub type_name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainBody {
    pub base_type: String,
    pub default: Option<String>,
    pub not_null: bool,
    /// `(name, CHECK (…))`.
    pub checks: Vec<(String, String)>,
    /// At `Sources`: its `CREATE DOMAIN` text.
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SequenceOptions {
    pub data_type: String,
    pub start: i64,
    pub increment: i64,
    pub min: i64,
    pub max: i64,
    pub cache: i64,
    pub cycle: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SequenceBody {
    pub options: SequenceOptions,
    /// `(schema, table, column)`: dropped with that column.
    pub owned_by: Option<(String, String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    /// `GENERATED ALWAYS`, else `BY DEFAULT`.
    pub always: bool,
    /// The options of the sequence behind it, where the engine says.
    pub sequence: Option<SequenceOptions>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedColumn {
    pub expr: String,
    /// Stored, else computed when read.
    pub stored: bool,
}

/// CockroachDB column family.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnFamily {
    pub name: String,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableBody {
    pub columns: Vec<Column>,
    pub constraints: Vec<Constraint>,
    pub indexes: Vec<Index>,
    pub partition: Option<Partition>,
    /// Badges: row-level security on, unlogged.
    pub row_security: bool,
    /// Row-level security applies to the owner too.
    pub force_row_security: bool,
    pub unlogged: bool,
    /// Storage parameters as `name=value`.
    pub storage: Vec<String>,
    /// `None` = the database's default.
    pub tablespace: Option<String>,
    /// Names of the constraints and indexes a partition has from its parent.
    pub inherited: Vec<String>,
    /// The row identity SaveSlot edits by when there is no primary key (SQLite/CockroachDB `rowid`).
    pub hidden_row_id: Option<String>,
    /// CockroachDB, at `Sources`: families, when there is more than the default one.
    pub families: Vec<ColumnFamily>,
    /// SQLite table options.
    pub strict: bool,
    pub without_rowid: bool,
    pub autoincrement: bool,
    /// SQLite, at `Sources`: the `CREATE TABLE` text as stored.
    pub create_sql: Option<String>,
    /// MySQL and MariaDB table options.
    pub mysql: Option<MySqlTableOptions>,
}

impl TableBody {
    /// The primary key's columns, in key order.
    fn key_columns(&self) -> &[String] {
        self.constraints
            .iter()
            .find(|c| c.kind == ConstraintKind::PrimaryKey)
            .map_or(&[], |c| &c.columns)
    }

    /// SQLite: the column that is the rowid under another name, which is an only key column
    /// declared `INTEGER`. One declared `INTEGER PRIMARY KEY DESC` is not (a quirk SQLite keeps
    /// for old files): the model has a descending index for such a key.
    pub fn rowid_column(&self) -> Option<&str> {
        let [only] = self.key_columns() else {
            return None;
        };
        let integer = self.columns.iter().any(|c| {
            c.name.eq_ignore_ascii_case(only) && c.type_name.eq_ignore_ascii_case("integer")
        });
        let descending = self
            .indexes
            .iter()
            .any(|i| i.primary && i.keys.iter().any(|k| k.descending));
        (integer && !descending && !self.without_rowid).then_some(only)
    }

    /// Whether `column` can hold NULL. `Column::nullable` is what the table declares, and in
    /// SQLite a key column without `NOT NULL` holds NULLs, unless the table is `STRICT` or
    /// `WITHOUT ROWID` or the column is the rowid. Other servers report every key as `NOT NULL`.
    pub fn takes_null(&self, column: &Column) -> bool {
        let is = |name: &str| name.eq_ignore_ascii_case(&column.name);
        let forbidden = (self.strict || self.without_rowid)
            && self.key_columns().iter().any(|n| is(n))
            || self.rowid_column().is_some_and(is);
        column.nullable && !forbidden
    }
}

/// What `information_schema.tables` says about a MySQL or MariaDB table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MySqlTableOptions {
    pub engine: String,
    pub row_format: String,
    pub charset: String,
    pub collation: String,
    /// The next `AUTO_INCREMENT` value, when the table has such a column.
    pub auto_increment: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewBody {
    pub columns: Vec<Column>,
    /// Materialized views have indexes.
    pub indexes: Vec<Index>,
    /// Loaded at `Sources`.
    pub definition: Option<String>,
    /// `local` or `cascaded`.
    pub check_option: Option<String>,
    pub security_barrier: bool,
    /// Materialized views: storage parameters as `name=value`, and the tablespace.
    pub storage: Vec<String>,
    pub tablespace: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub ordinal: u32,
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub identity: Option<Identity>,
    pub generated: Option<GeneratedColumn>,
    pub hidden: bool,
    /// MySQL 8 and MariaDB `INVISIBLE`: left out of `SELECT *`, so a read of the table does not
    /// show it unless named.
    pub invisible: bool,
    /// MySQL and MariaDB integer types written `UNSIGNED` (also part of `type_name`).
    pub unsigned: bool,
    /// MySQL and MariaDB `AUTO_INCREMENT`: the server fills the column when it is left out.
    pub auto_increment: bool,
    /// MySQL and MariaDB `ON UPDATE CURRENT_TIMESTAMP`: what the server stores on every update of
    /// the row, as the expression after `ON UPDATE`.
    pub on_update: Option<String>,
    pub collation: Option<String>,
    pub comment: Option<String>,
}

impl Column {
    /// The identity or generation clause, for display.
    pub fn generation_text(&self) -> Option<String> {
        match (&self.identity, &self.generated) {
            (Some(i), _) if i.always => Some("GENERATED ALWAYS AS IDENTITY".into()),
            (Some(_), _) => Some("GENERATED BY DEFAULT AS IDENTITY".into()),
            (None, Some(g)) => Some(format!(
                "GENERATED ALWAYS AS ({}) {}",
                g.expr,
                if g.stored { "STORED" } else { "VIRTUAL" }
            )),
            (None, None) if self.auto_increment => Some("AUTO_INCREMENT".into()),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConstraintKind {
    PrimaryKey,
    Unique,
    ForeignKey,
    Check,
    Exclusion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignRef {
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
    /// `MATCH FULL`, else `MATCH SIMPLE`.
    pub match_full: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Constraint {
    pub name: String,
    pub kind: ConstraintKind,
    pub columns: Vec<String>,
    /// The engine's own definition text, e.g. `CHECK ((qty > 0))`.
    pub definition: String,
    pub foreign: Option<ForeignRef>,
    pub deferrable: bool,
    pub initially_deferred: bool,
    /// `false` = `NOT VALID`.
    pub validated: bool,
    /// The expression of a check constraint.
    pub check_expr: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Index {
    pub name: String,
    pub keys: Vec<IndexKey>,
    /// `INCLUDE` (CockroachDB `STORING`) columns.
    pub include: Vec<String>,
    pub unique: bool,
    pub primary: bool,
    pub method: String,
    pub predicate: Option<String>,
    pub nulls_not_distinct: bool,
    /// CockroachDB hash-sharded index.
    pub hash_buckets: Option<u32>,
    /// `CREATE INDEX …` as the engine reports it.
    pub definition: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Partition {
    /// `range`, `list`, `hash` of a partitioned table, if it is one.
    pub strategy: Option<String>,
    pub key: Option<String>,
    /// If this table is a partition: its parent and bound (`FOR VALUES …`).
    pub parent: Option<(String, String)>,
    pub bound: Option<String>,
    /// `(schema, table)` of the direct partitions.
    pub children: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub grantee: String,
    pub privilege: String,
    pub grantable: bool,
    /// Set for a privilege on one column only.
    pub column: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineBody {
    /// `(integer, text)` argument list as the engine shows it.
    pub arguments: String,
    /// The input argument types only: what tells overloads apart (ADR-058).
    pub argument_types: String,
    pub returns: Option<String>,
    pub language: Option<String>,
    /// Full `CREATE OR REPLACE` text at `Sources`.
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerBody {
    /// `(schema, table)` the trigger fires on.
    pub table: (String, String),
    pub timing: String,
    pub events: Vec<String>,
    pub enabled: bool,
    pub definition: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenericBody {
    pub attrs: Vec<(String, String)>,
    pub source: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DependencyKind {
    Normal,
    Auto,
    Internal,
    Extension,
}

/// `from` depends on `to` (a view on its base table).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Dependency {
    pub from: ObjectId,
    pub to: ObjectId,
    pub kind: DependencyKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaModel {
    pub name: String,
    pub owner: Option<String>,
    /// At `Sources`: privileges on the schema given to others than its owner.
    pub grants: Vec<Grant>,
    /// The level the schema was introspected at (all its objects have at least this).
    pub level: Level,
    pub introspected_at: u64,
    /// Cheap change detector (ADR-019); `None` when the engine has none.
    pub fingerprint: Option<String>,
    pub objects: Vec<Object>,
    /// Edges whose `from` is an object of this schema.
    pub dependencies: Vec<Dependency>,
    /// PostgreSQL: every table below one of this schema, at any depth and in any schema: its
    /// partitions, and the tables that inherit from it (ADR-098). `None` when nobody looked: a
    /// model of version 6, files, or below `Structure`. Last, so that version 6 is what comes
    /// before it.
    pub below: Option<Vec<TableLink>>,
}

/// `child` is a partition of `parent` or inherits from it. Both are `(schema, table)`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TableLink {
    pub parent: (String, String),
    pub child: (String, String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseModel {
    pub name: String,
    pub schemas: Vec<SchemaModel>,
    /// Database-level objects (foreign data wrappers, publications, regions, …).
    pub shared: Vec<Object>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSourceModel {
    pub model_version: u32,
    pub engine: EngineKind,
    pub databases: Vec<DatabaseModel>,
}

impl DataSourceModel {
    pub fn new(engine: EngineKind) -> Self {
        Self {
            model_version: MODEL_VERSION,
            engine,
            databases: Vec::new(),
        }
    }

    pub fn database(&self, name: &str) -> Option<&DatabaseModel> {
        self.databases.iter().find(|d| d.name == name)
    }

    pub fn database_mut(&mut self, name: &str) -> &mut DatabaseModel {
        match self.databases.iter().position(|d| d.name == name) {
            Some(i) => &mut self.databases[i],
            None => {
                self.databases.push(DatabaseModel {
                    name: name.to_owned(),
                    schemas: Vec::new(),
                    shared: Vec::new(),
                });
                self.databases.last_mut().expect("just pushed")
            }
        }
    }
}

impl DatabaseModel {
    pub fn schema(&self, name: &str) -> Option<&SchemaModel> {
        self.schemas.iter().find(|s| s.name == name)
    }

    /// Replace the schema of the same name (or add it), keeping the others: the incremental update
    /// after a refresh.
    pub fn upsert_schema(&mut self, schema: SchemaModel) {
        match self.schemas.iter().position(|s| s.name == schema.name) {
            Some(i) => self.schemas[i] = schema,
            None => self.schemas.push(schema),
        }
    }
}

impl SchemaModel {
    pub fn new(name: impl Into<String>, level: Level) -> Self {
        Self {
            name: name.into(),
            owner: None,
            grants: Vec::new(),
            level,
            introspected_at: 0,
            fingerprint: None,
            objects: Vec::new(),
            dependencies: Vec::new(),
            below: None,
        }
    }
}

impl Object {
    /// The comment of the column called `name` (tables and views).
    pub fn column_comment(&self, name: &str) -> Option<String> {
        let columns = match &self.body {
            Body::Table(t) => &t.columns,
            Body::View(v) => &v.columns,
            _ => return None,
        };
        columns
            .iter()
            .find(|c| c.name == name)
            .and_then(|c| c.comment.clone())
    }

    pub fn named(id: ObjectId, name: &str, kind: ObjectKind, level: Level) -> Self {
        Object {
            meta: ObjectMeta {
                id,
                name: name.to_owned(),
                kind,
                owner: None,
                grants: Vec::new(),
                comment: None,
                introspected_at: 0,
                level,
            },
            body: Body::None,
        }
    }

    /// The source text the object has, if any (view definition, routine or trigger body).
    pub fn source(&self) -> Option<&str> {
        match &self.body {
            Body::View(v) => v.definition.as_deref(),
            Body::Routine(r) => r.source.as_deref(),
            Body::Trigger(t) => t.definition.as_deref(),
            Body::Generic(g) => g.source.as_deref(),
            Body::Type(t) => t.source.as_deref(),
            Body::Domain(d) => d.source.as_deref(),
            Body::Event(e) => e.source.as_deref(),
            Body::None | Body::Table(_) | Body::Sequence(_) => None,
        }
    }
}

/// Sizes of one relation, loaded on demand (never cached: they change with every write).
/// `None` = the engine cannot tell cheaply.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelationStats {
    /// Table, indexes and TOAST.
    pub total_bytes: Option<u64>,
    pub table_bytes: Option<u64>,
    pub index_bytes: Option<u64>,
    /// CockroachDB: ranges holding the relation.
    pub ranges: Option<u64>,
}

/// One row of the server's job list (CockroachDB `SHOW JOBS`). Live data, never cached.
#[derive(Debug, Clone, PartialEq)]
pub struct JobInfo {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub description: String,
    /// 0.0..=1.0 while the job reports progress.
    pub progress: Option<f64>,
    pub created: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobAction {
    Pause,
    Resume,
    Cancel,
}

impl JobAction {
    pub fn verb(self) -> &'static str {
        match self {
            JobAction::Pause => "Pause",
            JobAction::Resume => "Resume",
            JobAction::Cancel => "Cancel",
        }
    }

    /// Which actions make sense for a job in `status`.
    pub fn available(status: &str) -> &'static [JobAction] {
        match status {
            "running" | "pending" | "retrying" => &[JobAction::Pause, JobAction::Cancel],
            "paused" => &[JobAction::Resume, JobAction::Cancel],
            _ => &[],
        }
    }
}
