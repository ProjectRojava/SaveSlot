//! Schema browser model: introspection results, the per-profile cache, the flattened tree (rows)
//! shown by the sidebar, filtering, and LRU session eviction. Pure data, no UI.

use std::collections::{BTreeMap, HashSet};
use std::time::Instant;

use crate::engine::EngineKind;

// ---- introspection results -------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseInfo {
    pub name: String,
    pub owner: Option<String>,
    pub comment: Option<String>,
    pub is_system: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaInfo {
    pub name: String,
    pub owner: Option<String>,
    pub is_system: bool,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum RelationKind {
    Table,
    PartitionedTable,
    View,
    MaterializedView,
    ForeignTable,
    /// SQLite virtual table (FTS, R*Tree, …): listed, read-only.
    VirtualTable,
}

impl RelationKind {
    /// From `pg_class.relkind`.
    pub fn from_relkind(c: &str) -> Option<Self> {
        Some(match c {
            "r" => Self::Table,
            "p" => Self::PartitionedTable,
            "v" => Self::View,
            "m" => Self::MaterializedView,
            "f" => Self::ForeignTable,
            _ => return None,
        })
    }

    /// Folder the relation is listed under.
    pub fn group(self) -> RelationGroup {
        match self {
            Self::Table | Self::PartitionedTable => RelationGroup::Tables,
            Self::View => RelationGroup::Views,
            Self::MaterializedView => RelationGroup::MaterializedViews,
            Self::ForeignTable => RelationGroup::ForeignTables,
            Self::VirtualTable => RelationGroup::VirtualTables,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RelationGroup {
    Tables,
    Views,
    MaterializedViews,
    ForeignTables,
    VirtualTables,
}

impl RelationGroup {
    pub const ALL: [RelationGroup; 5] = [
        Self::Tables,
        Self::Views,
        Self::MaterializedViews,
        Self::ForeignTables,
        Self::VirtualTables,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tables => "Tables",
            Self::Views => "Views",
            Self::MaterializedViews => "Materialized Views",
            Self::ForeignTables => "Foreign Tables",
            Self::VirtualTables => "Virtual Tables",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Tables => "tables",
            Self::Views => "views",
            Self::MaterializedViews => "matviews",
            Self::ForeignTables => "foreign",
            Self::VirtualTables => "virtual",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RelationInfo {
    pub name: String,
    pub kind: RelationKind,
    /// `(schema, name)` of the partitioned parent, for partitions.
    pub parent: Option<(String, String)>,
    /// Estimated rows; `None` when unknown (`reltuples = -1`, no CRDB statistics yet).
    pub estimated_rows: Option<i64>,
    pub comment: Option<String>,
    /// Filled in by Phase 5 (needs column/constraint info).
    pub has_row_identity: Option<bool>,
}

/// A database object to open in a tab.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RelationRef {
    pub database: String,
    pub schema: String,
    pub name: String,
    pub kind: RelationKind,
}

impl RelationRef {
    /// The schema and name, quoted as `d` quotes identifiers.
    pub fn qualified(&self, d: &dyn crate::Dialect) -> String {
        let q = |s: &str| d.quote_ident(s).unwrap_or_else(|_| s.to_owned());
        format!("{}.{}", q(&self.schema), q(&self.name))
    }

    /// `SELECT * FROM "schema"."name"`: every shown column, no limit (CockroachDB's hidden columns are not in `*`).
    pub fn export_all_sql(&self, d: &dyn crate::Dialect) -> String {
        format!("SELECT * FROM {}", self.qualified(d))
    }

    /// `SELECT * FROM "schema"."name" LIMIT n;` for the sidebar's "Select top rows".
    pub fn select_star_sql(&self, d: &dyn crate::Dialect, limit: u32) -> String {
        format!("SELECT * FROM {} LIMIT {limit};", self.qualified(d))
    }
}

pub fn is_system_database(engine: EngineKind, name: &str) -> bool {
    match engine {
        EngineKind::Cockroach => matches!(name, "system" | "defaultdb" | "postgres"),
        EngineKind::Sqlite => false,
        EngineKind::DuckDb => matches!(name, "system" | "temp"),
        _ => name.starts_with("template"),
    }
}

pub fn is_system_schema(name: &str) -> bool {
    matches!(
        name,
        "pg_catalog" | "information_schema" | "crdb_internal" | "pg_extension" | "temp"
    ) || name.starts_with("pg_toast")
        || name.starts_with("pg_temp_")
        || name.starts_with("pg_toast_temp_")
}

/// "≈12k" style badge. `None` for unknown.
pub fn format_estimate(rows: Option<i64>) -> Option<String> {
    let n = rows.filter(|n| *n >= 0)?;
    Some(match n {
        0..=999 => format!("≈{n}"),
        1_000..=999_999 => format!("≈{}k", (n + 500) / 1_000),
        _ => format!("≈{:.1}M", n as f64 / 1_000_000.0),
    })
}

// ---- cache -----------------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub enum Load<T> {
    #[default]
    Unloaded,
    Loading,
    Loaded {
        data: T,
        at: Instant,
        stale: bool,
    },
    Failed(String),
}

impl<T> Load<T> {
    pub fn data(&self) -> Option<&T> {
        match self {
            Load::Loaded { data, .. } => Some(data),
            _ => None,
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, Load::Loading)
    }

    /// Needs (re)loading: never loaded, or marked stale. A failed load is only retried explicitly.
    pub fn needs_load(&self) -> bool {
        matches!(self, Load::Unloaded | Load::Loaded { stale: true, .. })
    }

    pub fn loaded(data: T) -> Self {
        Load::Loaded {
            data,
            at: Instant::now(),
            stale: false,
        }
    }

    pub fn mark_stale(&mut self) {
        if let Load::Loaded { stale, .. } = self {
            *stale = true;
        }
    }
}

#[derive(Debug, Default)]
pub struct DbCache {
    pub schemas: Load<Vec<SchemaInfo>>,
    pub relations: BTreeMap<String, Load<Vec<RelationInfo>>>,
}

/// Everything known about one profile's databases. Lives in `ProfileConnections`.
#[derive(Debug, Default)]
pub struct SchemaCache {
    pub databases: Load<Vec<DatabaseInfo>>,
    pub per_db: BTreeMap<String, DbCache>,
}

impl SchemaCache {
    pub fn db(&mut self, name: &str) -> &mut DbCache {
        self.per_db.entry(name.to_owned()).or_default()
    }

    pub fn relations(&self, db: &str, schema: &str) -> Option<&Load<Vec<RelationInfo>>> {
        self.per_db.get(db)?.relations.get(schema)
    }

    /// `DdlExecuted { database }`: everything in that database may have changed.
    pub fn mark_database_stale(&mut self, db: &str) {
        if let Some(d) = self.per_db.get_mut(db) {
            d.schemas.mark_stale();
            d.relations.values_mut().for_each(Load::mark_stale);
        }
    }

    /// Manual refresh of one schema's relations.
    pub fn mark_schema_stale(&mut self, db: &str, schema: &str) {
        if let Some(l) = self
            .per_db
            .get_mut(db)
            .and_then(|d| d.relations.get_mut(schema))
        {
            l.mark_stale();
        }
    }

    /// Record whether a relation can be edited (from `describe_table`), for the sidebar lock badge.
    /// Returns whether anything changed.
    pub fn set_row_identity(&mut self, db: &str, schema: &str, name: &str, editable: bool) -> bool {
        let Some(Load::Loaded { data, .. }) = self
            .per_db
            .get_mut(db)
            .and_then(|d| d.relations.get_mut(schema))
        else {
            return false;
        };
        match data.iter_mut().find(|r| r.name == name) {
            Some(r) if r.has_row_identity != Some(editable) => {
                r.has_row_identity = Some(editable);
                true
            }
            _ => false,
        }
    }

    pub fn mark_all_stale(&mut self) {
        self.databases.mark_stale();
        let names: Vec<String> = self.per_db.keys().cloned().collect();
        for n in names {
            self.mark_database_stale(&n);
        }
    }

    /// `RowsChanged { table }`: only the row estimate can have changed; keep the data, mark stale.
    pub fn mark_estimate_stale(&mut self, db: &str, schema: &str) {
        self.mark_schema_stale(db, schema);
    }
}

// ---- tree rows -------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum RowKind {
    /// "System" folder holding system databases.
    SystemFolder,
    Database {
        system: bool,
    },
    Schema {
        system: bool,
    },
    Group(RelationGroup),
    Relation(RelationKind),
    Partition(RelationKind),
    Spinner,
    /// Inline failure with a retry affordance; `id` of the parent node is `retry_of`.
    Error {
        retry_of: String,
    },
    Hint,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TreeRow {
    /// Stable id: `db/schema/kind/name` path, so expansion and selection survive refreshes.
    pub id: String,
    pub depth: usize,
    pub kind: RowKind,
    pub label: String,
    pub badge: Option<String>,
    /// `Some(expanded)` for nodes that can be expanded.
    pub expanded: Option<bool>,
    /// Byte ranges of `label` that matched the filter.
    pub highlight: Vec<std::ops::Range<usize>>,
    pub target: Option<RelationRef>,
    /// Database / schema this row belongs to (for refresh and expand-to-load).
    pub db: Option<String>,
    pub schema: Option<String>,
    /// Known not to be editable (no usable row identity): the sidebar shows a lock.
    pub lock: bool,
}

impl TreeRow {
    fn scoped(mut self, db: &str, schema: Option<&str>) -> Self {
        self.db = Some(db.to_owned());
        self.schema = schema.map(str::to_owned);
        self
    }
}

pub fn db_id(db: &str) -> String {
    format!("db:{db}")
}
pub fn schema_id(db: &str, schema: &str) -> String {
    format!("db:{db}/schema:{schema}")
}
pub fn group_id(db: &str, schema: &str, g: RelationGroup) -> String {
    format!("db:{db}/schema:{schema}/group:{}", g.slug())
}
pub fn relation_id(db: &str, schema: &str, name: &str) -> String {
    format!("db:{db}/schema:{schema}/rel:{name}")
}
pub const SYSTEM_DBS_ID: &str = "system-dbs";
pub fn system_schemas_id(db: &str) -> String {
    format!("db:{db}/system-schemas")
}

pub struct TreeOptions<'a> {
    pub expanded: &'a HashSet<String>,
    pub filter: &'a str,
    /// Show system databases/schemas inline instead of in a "System" folder.
    pub show_system_inline: bool,
    /// The connected database is always listed inline, even when it counts as a system database
    /// (CockroachDB's `defaultdb`).
    pub pinned_db: Option<&'a str>,
}

/// Case-insensitive substring match; returns the matching byte range of `label`.
pub fn match_range(label: &str, needle: &str) -> Option<std::ops::Range<usize>> {
    if needle.is_empty() {
        return None;
    }
    let (l, n) = (label.to_lowercase(), needle.to_lowercase());
    // Lowercasing can change byte offsets for exotic characters; fall back to no highlight then.
    let start = l.find(&n)?;
    if l.len() == label.len() {
        Some(start..start + n.len())
    } else {
        Some(0..0)
    }
}

/// Flatten the cache into visible rows. With a non-empty filter only matching loaded nodes and
/// their ancestors are shown, and ancestors are shown expanded. Nothing is loaded by filtering.
pub fn build_rows(cache: &SchemaCache, opts: &TreeOptions<'_>) -> Vec<TreeRow> {
    let filtering = !opts.filter.trim().is_empty();
    let needle = opts.filter.trim();
    let mut rows = Vec::new();

    let dbs = match &cache.databases {
        Load::Loaded { data, .. } => data.as_slice(),
        Load::Loading | Load::Unloaded => {
            rows.push(spinner("databases", 0));
            return rows;
        }
        Load::Failed(e) => {
            rows.push(error_row("databases", 0, e, "databases"));
            return rows;
        }
    };

    let (system, user): (Vec<&DatabaseInfo>, Vec<&DatabaseInfo>) = dbs
        .iter()
        .partition(|d| d.is_system && opts.pinned_db != Some(d.name.as_str()));
    let emit_db = |d: &DatabaseInfo, depth: usize, rows: &mut Vec<TreeRow>| {
        emit_database(cache, d, depth, opts, filtering, needle, rows);
    };
    for d in &user {
        emit_db(d, 0, &mut rows);
    }
    if opts.show_system_inline {
        for d in &system {
            emit_db(d, 0, &mut rows);
        }
    } else if !system.is_empty() {
        let mut sub = Vec::new();
        for d in &system {
            emit_db(d, 1, &mut sub);
        }
        let expanded = opts.expanded.contains(SYSTEM_DBS_ID) || (filtering && !sub.is_empty());
        if !filtering || !sub.is_empty() {
            rows.push(TreeRow {
                id: SYSTEM_DBS_ID.into(),
                depth: 0,
                kind: RowKind::SystemFolder,
                label: "System".into(),
                badge: Some(system.len().to_string()),
                expanded: Some(expanded),
                highlight: vec![],
                target: None,
                db: None,
                schema: None,
                lock: false,
            });
            if expanded {
                rows.extend(sub);
            }
        }
    }
    if filtering {
        rows.push(TreeRow {
            id: "hint".into(),
            depth: 0,
            kind: RowKind::Hint,
            label: "Expand a schema to search inside it".into(),
            badge: None,
            expanded: None,
            highlight: vec![],
            target: None,
            db: None,
            schema: None,
            lock: false,
        });
    }
    rows
}

fn spinner(id: &str, depth: usize) -> TreeRow {
    TreeRow {
        id: format!("{id}/spinner"),
        depth,
        kind: RowKind::Spinner,
        label: "Loading…".into(),
        badge: None,
        expanded: None,
        highlight: vec![],
        target: None,
        db: None,
        schema: None,
        lock: false,
    }
}

fn error_row(id: &str, depth: usize, msg: &str, retry_of: &str) -> TreeRow {
    TreeRow {
        id: format!("{id}/error"),
        depth,
        kind: RowKind::Error {
            retry_of: retry_of.into(),
        },
        label: msg.to_owned(),
        badge: None,
        expanded: None,
        highlight: vec![],
        target: None,
        db: None,
        schema: None,
        lock: false,
    }
}

fn emit_database(
    cache: &SchemaCache,
    d: &DatabaseInfo,
    depth: usize,
    opts: &TreeOptions<'_>,
    filtering: bool,
    needle: &str,
    out: &mut Vec<TreeRow>,
) {
    let id = db_id(&d.name);
    let mut children = Vec::new();
    let mut child_match = false;
    if let Some(dbc) = cache.per_db.get(&d.name) {
        match &dbc.schemas {
            Load::Loaded { data, .. } => {
                let (sys, user): (Vec<&SchemaInfo>, Vec<&SchemaInfo>) =
                    data.iter().partition(|s| s.is_system);
                for s in &user {
                    child_match |= emit_schema(
                        dbc,
                        &d.name,
                        s,
                        depth + 1,
                        opts,
                        filtering,
                        needle,
                        &mut children,
                    );
                }
                if opts.show_system_inline {
                    for s in &sys {
                        child_match |= emit_schema(
                            dbc,
                            &d.name,
                            s,
                            depth + 1,
                            opts,
                            filtering,
                            needle,
                            &mut children,
                        );
                    }
                } else if !sys.is_empty() {
                    let mut sub = Vec::new();
                    let mut m = false;
                    for s in &sys {
                        m |= emit_schema(
                            dbc,
                            &d.name,
                            s,
                            depth + 2,
                            opts,
                            filtering,
                            needle,
                            &mut sub,
                        );
                    }
                    let sid = system_schemas_id(&d.name);
                    let expanded = opts.expanded.contains(&sid) || (filtering && m);
                    if !filtering || m {
                        child_match |= m;
                        children.push(
                            TreeRow {
                                id: sid,
                                depth: depth + 1,
                                kind: RowKind::SystemFolder,
                                label: "System".into(),
                                badge: Some(sys.len().to_string()),
                                expanded: Some(expanded),
                                highlight: vec![],
                                target: None,
                                db: None,
                                schema: None,
                                lock: false,
                            }
                            .scoped(&d.name, None),
                        );
                        if expanded {
                            children.extend(sub);
                        }
                    }
                }
            }
            Load::Loading => children.push(spinner(&id, depth + 1)),
            Load::Failed(e) => children.push(error_row(&id, depth + 1, e, &id)),
            Load::Unloaded => {}
        }
    }
    let hl = match_range(&d.name, needle);
    if filtering && hl.is_none() && !child_match {
        return;
    }
    let expanded = opts.expanded.contains(&id) || (filtering && child_match);
    out.push(
        TreeRow {
            id: id.clone(),
            depth,
            kind: RowKind::Database {
                system: d.is_system,
            },
            label: d.name.clone(),
            badge: None,
            expanded: Some(expanded),
            highlight: hl.into_iter().collect(),
            target: None,
            db: None,
            schema: None,
            lock: false,
        }
        .scoped(&d.name, None),
    );
    if expanded {
        out.extend(children);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_schema(
    dbc: &DbCache,
    db: &str,
    s: &SchemaInfo,
    depth: usize,
    opts: &TreeOptions<'_>,
    filtering: bool,
    needle: &str,
    out: &mut Vec<TreeRow>,
) -> bool {
    let id = schema_id(db, &s.name);
    let mut children = Vec::new();
    let mut child_match = false;
    match dbc.relations.get(&s.name) {
        Some(Load::Loaded { data, .. }) => {
            child_match = emit_relations(
                db,
                &s.name,
                data,
                depth + 1,
                opts,
                filtering,
                needle,
                &mut children,
            );
        }
        Some(Load::Loading) => children.push(spinner(&id, depth + 1)),
        Some(Load::Failed(e)) => children.push(error_row(&id, depth + 1, e, &id)),
        Some(Load::Unloaded) | None => {}
    }
    let hl = match_range(&s.name, needle);
    if filtering && hl.is_none() && !child_match {
        return false;
    }
    let expanded = opts.expanded.contains(&id) || (filtering && child_match);
    out.push(
        TreeRow {
            id,
            depth,
            kind: RowKind::Schema {
                system: s.is_system,
            },
            label: s.name.clone(),
            badge: None,
            expanded: Some(expanded),
            highlight: hl.into_iter().collect(),
            target: None,
            db: None,
            schema: None,
            lock: false,
        }
        .scoped(db, Some(&s.name)),
    );
    if expanded {
        out.extend(children);
    }
    // The row was pushed: nothing filters, or it (or a child) matched.
    true
}

#[allow(clippy::too_many_arguments)]
fn emit_relations(
    db: &str,
    schema: &str,
    rels: &[RelationInfo],
    depth: usize,
    opts: &TreeOptions<'_>,
    filtering: bool,
    needle: &str,
    out: &mut Vec<TreeRow>,
) -> bool {
    // Partitions nest under their parent when it is in the same schema.
    let names: HashSet<&str> = rels.iter().map(|r| r.name.as_str()).collect();
    let is_child = |r: &RelationInfo| {
        r.parent
            .as_ref()
            .is_some_and(|(ps, pn)| ps == schema && names.contains(pn.as_str()))
    };
    let mut any = false;
    for g in RelationGroup::ALL {
        let top: Vec<&RelationInfo> = rels
            .iter()
            .filter(|r| r.kind.group() == g && !is_child(r))
            .collect();
        if top.is_empty() {
            continue;
        }
        let gid = group_id(db, schema, g);
        let mut rows = Vec::new();
        let mut group_match = false;
        for r in &top {
            group_match |= emit_relation(
                db,
                schema,
                r,
                rels,
                depth + 1,
                opts,
                filtering,
                needle,
                &mut rows,
            );
        }
        let hl = match_range(g.label(), needle);
        if filtering && !group_match && hl.is_none() {
            continue;
        }
        any |= group_match;
        let expanded = opts.expanded.contains(&gid) || (filtering && group_match);
        out.push(
            TreeRow {
                id: gid,
                depth,
                kind: RowKind::Group(g),
                label: g.label().into(),
                badge: Some(top.len().to_string()),
                expanded: Some(expanded),
                highlight: vec![],
                target: None,
                db: None,
                schema: None,
                lock: false,
            }
            .scoped(db, Some(schema)),
        );
        if expanded {
            out.extend(rows);
        }
    }
    any
}

#[allow(clippy::too_many_arguments)]
fn emit_relation(
    db: &str,
    schema: &str,
    r: &RelationInfo,
    all: &[RelationInfo],
    depth: usize,
    opts: &TreeOptions<'_>,
    filtering: bool,
    needle: &str,
    out: &mut Vec<TreeRow>,
) -> bool {
    let id = relation_id(db, schema, &r.name);
    let target = |r: &RelationInfo| RelationRef {
        database: db.into(),
        schema: schema.into(),
        name: r.name.clone(),
        kind: r.kind,
    };
    let mut kids = Vec::new();
    let mut kid_match = false;
    for p in all.iter().filter(|p| {
        p.parent
            .as_ref()
            .is_some_and(|(ps, pn)| ps == schema && *pn == r.name)
    }) {
        let hl = match_range(&p.name, needle);
        kid_match |= hl.is_some();
        if filtering && hl.is_none() {
            continue;
        }
        kids.push(
            TreeRow {
                id: relation_id(db, schema, &p.name),
                depth: depth + 1,
                kind: RowKind::Partition(p.kind),
                label: p.name.clone(),
                badge: format_estimate(p.estimated_rows),
                expanded: None,
                highlight: hl.into_iter().collect(),
                target: Some(target(p)),
                db: None,
                schema: None,
                lock: p.has_row_identity == Some(false),
            }
            .scoped(db, Some(schema)),
        );
    }
    let hl = match_range(&r.name, needle);
    if filtering && hl.is_none() && !kid_match {
        return false;
    }
    let has_kids = all.iter().any(|p| {
        p.parent
            .as_ref()
            .is_some_and(|(ps, pn)| ps == schema && *pn == r.name)
    });
    // Partitions are collapsed by default.
    let expanded = has_kids && (opts.expanded.contains(&id) || (filtering && kid_match));
    out.push(
        TreeRow {
            id,
            depth,
            kind: RowKind::Relation(r.kind),
            label: r.name.clone(),
            badge: format_estimate(r.estimated_rows),
            expanded: has_kids.then_some(expanded),
            highlight: hl.into_iter().collect(),
            target: Some(target(r)),
            db: None,
            schema: None,
            lock: r.has_row_identity == Some(false),
        }
        .scoped(db, Some(schema)),
    );
    if expanded {
        out.extend(kids);
    }
    true
}

// ---- session LRU -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolEntry {
    pub database: String,
    /// Monotonic "last used" tick; smaller = older.
    pub last_used: u64,
    pub busy: bool,
}

/// Choose a metadata session to close so a new one can open under `cap`. Returns `Ok(None)` when
/// there is room, `Ok(Some(db))` to evict `db` (least recently used idle session that is not
/// `keep`), and `Err(())` when the cap is reached and nothing can be closed.
#[allow(clippy::result_unit_err)]
pub fn pick_eviction(entries: &[PoolEntry], cap: usize, keep: &str) -> Result<Option<String>, ()> {
    if entries.len() < cap {
        return Ok(None);
    }
    entries
        .iter()
        .filter(|e| !e.busy && e.database != keep)
        .min_by_key(|e| e.last_used)
        .map(|e| Some(e.database.clone()))
        .ok_or(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel(
        name: &str,
        kind: RelationKind,
        parent: Option<&str>,
        rows: Option<i64>,
    ) -> RelationInfo {
        RelationInfo {
            name: name.into(),
            kind,
            parent: parent.map(|p| ("public".to_owned(), p.to_owned())),
            estimated_rows: rows,
            comment: None,
            has_row_identity: None,
        }
    }

    #[allow(clippy::field_reassign_with_default)]
    fn cache() -> SchemaCache {
        let mut c = SchemaCache::default();
        c.databases = Load::loaded(vec![
            DatabaseInfo {
                name: "app".into(),
                owner: None,
                comment: None,
                is_system: false,
            },
            DatabaseInfo {
                name: "template1".into(),
                owner: None,
                comment: None,
                is_system: true,
            },
        ]);
        let d = c.db("app");
        d.schemas = Load::loaded(vec![
            SchemaInfo {
                name: "public".into(),
                owner: None,
                is_system: false,
            },
            SchemaInfo {
                name: "pg_catalog".into(),
                owner: None,
                is_system: true,
            },
        ]);
        d.relations.insert(
            "public".into(),
            Load::loaded(vec![
                rel("orders", Kind::T, None, Some(12_000)),
                rel("events", Kind::P, None, None),
                rel("events_2024", Kind::T, Some("events"), Some(5)),
                rel("active_users", Kind::V, None, None),
                rel("stats", Kind::M, None, Some(2_500_000)),
            ]),
        );
        c
    }
    use RelationKind as Kind;
    impl Kind {
        const T: Kind = Kind::Table;
        const P: Kind = Kind::PartitionedTable;
        const V: Kind = Kind::View;
        const M: Kind = Kind::MaterializedView;
    }

    fn rows(c: &SchemaCache, expanded: &[&str], filter: &str, inline: bool) -> Vec<TreeRow> {
        let ex: HashSet<String> = expanded.iter().map(|s| s.to_string()).collect();
        build_rows(
            c,
            &TreeOptions {
                expanded: &ex,
                filter,
                show_system_inline: inline,
                pinned_db: None,
            },
        )
    }

    fn labels(r: &[TreeRow]) -> Vec<String> {
        r.iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.label))
            .collect()
    }

    #[test]
    fn collapsed_tree_groups_system_databases() {
        let r = rows(&cache(), &[], "", false);
        assert_eq!(labels(&r)[..2], ["app", "System"]);
        assert!(!labels(&r).contains(&"template1".to_owned()));
    }

    #[test]
    fn expanding_shows_schemas_groups_and_relations_with_nested_partitions() {
        let ex = [
            "db:app",
            "db:app/schema:public",
            "db:app/schema:public/group:tables",
        ];
        let r = rows(&cache(), &ex, "", false);
        let l = labels(&r);
        assert!(l.contains(&"  public".to_owned()));
        assert!(l.contains(&"    Tables".to_owned()));
        assert!(l.contains(&"      orders".to_owned()));
        // partitions are collapsed under their parent by default and not listed on their own
        assert!(!l.iter().any(|x| x.contains("events_2024")));
        let events = r.iter().find(|r| r.label == "events").unwrap();
        assert_eq!(events.expanded, Some(false));
        let ex2 = [
            "db:app",
            "db:app/schema:public",
            "db:app/schema:public/group:tables",
            "db:app/schema:public/rel:events",
        ];
        assert!(
            labels(&rows(&cache(), &ex2, "", false)).contains(&"        events_2024".to_owned())
        );
    }

    #[test]
    fn views_and_matviews_have_their_own_groups_and_system_schemas_are_folded() {
        let ex = ["db:app", "db:app/schema:public"];
        let l = labels(&rows(&cache(), &ex, "", false));
        assert!(
            l.contains(&"    Views".to_owned()) && l.contains(&"    Materialized Views".to_owned())
        );
        assert!(l.contains(&"  System".to_owned()));
        assert!(!l.iter().any(|x| x.trim() == "pg_catalog"));
        let l = labels(&rows(
            &cache(),
            &["db:app", "db:app/system-schemas"],
            "",
            false,
        ));
        assert!(l.iter().any(|x| x.trim() == "pg_catalog"));
        let l = labels(&rows(&cache(), &["db:app"], "", true));
        assert!(l.iter().any(|x| x.trim() == "pg_catalog"));
    }

    #[test]
    fn the_connected_database_is_never_hidden_in_the_system_folder() {
        let mut c = cache();
        if let Load::Loaded { data, .. } = &mut c.databases {
            data.push(DatabaseInfo {
                name: "defaultdb".into(),
                owner: None,
                comment: None,
                is_system: true,
            });
        }
        let ex = HashSet::new();
        let r = build_rows(
            &c,
            &TreeOptions {
                expanded: &ex,
                filter: "",
                show_system_inline: false,
                pinned_db: Some("defaultdb"),
            },
        );
        assert!(r.iter().any(|r| r.label == "defaultdb" && r.depth == 0));
        let r = build_rows(
            &c,
            &TreeOptions {
                expanded: &ex,
                filter: "",
                show_system_inline: false,
                pinned_db: None,
            },
        );
        assert!(!r.iter().any(|r| r.label == "defaultdb"));
    }

    #[test]
    fn badges_use_estimates() {
        let ex = [
            "db:app",
            "db:app/schema:public",
            "db:app/schema:public/group:tables",
            "db:app/schema:public/group:matviews",
        ];
        let r = rows(&cache(), &ex, "", false);
        let badge = |n: &str| r.iter().find(|r| r.label == n).unwrap().badge.clone();
        assert_eq!(badge("orders").as_deref(), Some("≈12k"));
        assert_eq!(badge("events"), None);
        assert_eq!(badge("stats").as_deref(), Some("≈2.5M"));
        assert_eq!(format_estimate(Some(7)).as_deref(), Some("≈7"));
        assert_eq!(format_estimate(Some(-1)), None);
    }

    #[test]
    fn filter_auto_expands_ancestors_and_highlights() {
        let r = rows(&cache(), &[], "ord", false);
        let l = labels(&r);
        assert_eq!(l[..4], ["app", "  public", "    Tables", "      orders"]);
        let o = r.iter().find(|r| r.label == "orders").unwrap();
        assert_eq!(o.highlight, vec![0..3]);
        assert!(!l.iter().any(|x| x.trim() == "active_users"));
        assert_eq!(r.last().unwrap().kind, RowKind::Hint);
    }

    #[test]
    fn filter_matches_partitions_through_their_parent() {
        let l = labels(&rows(&cache(), &[], "2024", false));
        assert!(l.iter().any(|x| x.trim() == "events"));
        assert!(l.iter().any(|x| x.trim() == "events_2024"));
    }

    #[test]
    fn filter_does_not_surface_unloaded_content_and_is_case_insensitive() {
        let r = rows(&cache(), &[], "ORD", false);
        assert!(r.iter().any(|r| r.label == "orders"));
        assert!(
            rows(&cache(), &[], "zzz", false)
                .iter()
                .all(|r| r.kind == RowKind::Hint)
        );
    }

    #[test]
    fn loading_and_failed_nodes_render_inline() {
        let mut c = cache();
        c.db("app").relations.insert("public".into(), Load::Loading);
        let r = rows(&c, &["db:app", "db:app/schema:public"], "", false);
        assert!(r.iter().any(|r| r.kind == RowKind::Spinner));
        c.db("app")
            .relations
            .insert("public".into(), Load::Failed("permission denied".into()));
        let r = rows(&c, &["db:app", "db:app/schema:public"], "", false);
        let e = r
            .iter()
            .find(|r| matches!(r.kind, RowKind::Error { .. }))
            .unwrap();
        assert_eq!(e.label, "permission denied");
        // the sibling database is unaffected
        assert!(r.iter().any(|r| r.label == "app"));
    }

    #[test]
    fn ids_are_stable_across_reloads() {
        let a = rows(&cache(), &["db:app"], "", false);
        let mut c = cache();
        c.db("app").relations.insert(
            "public".into(),
            Load::loaded(vec![rel("orders", Kind::T, None, Some(1))]),
        );
        let b = rows(&c, &["db:app"], "", false);
        assert_eq!(
            a.iter().find(|r| r.label == "public").unwrap().id,
            b.iter().find(|r| r.label == "public").unwrap().id
        );
    }

    #[test]
    fn staleness_and_invalidation() {
        let mut c = cache();
        assert!(!c.relations("app", "public").unwrap().needs_load());
        c.mark_database_stale("app");
        assert!(c.relations("app", "public").unwrap().needs_load());
        assert!(c.per_db["app"].schemas.needs_load());
        // data stays visible while stale
        assert!(c.relations("app", "public").unwrap().data().is_some());
        let mut c = cache();
        c.mark_schema_stale("app", "public");
        assert!(c.relations("app", "public").unwrap().needs_load());
        assert!(!c.per_db["app"].schemas.needs_load());
        assert!(!Load::<()>::Failed("x".into()).needs_load());
    }

    #[test]
    fn the_lock_follows_the_recorded_row_identity() {
        let mut c = cache();
        let ex = [
            "db:app",
            "db:app/schema:public",
            "db:app/schema:public/group:tables",
        ];
        let lock = |c: &SchemaCache, n: &str| {
            rows(c, &ex, "", false)
                .iter()
                .find(|r| r.label == n)
                .unwrap()
                .lock
        };
        assert!(!lock(&c, "orders"), "unknown identity shows no lock");
        assert!(c.set_row_identity("app", "public", "orders", false));
        assert!(lock(&c, "orders"));
        assert!(
            !c.set_row_identity("app", "public", "orders", false),
            "no change"
        );
        assert!(c.set_row_identity("app", "public", "orders", true));
        assert!(!lock(&c, "orders"));
        assert!(!c.set_row_identity("app", "nope", "orders", true));
    }

    #[test]
    fn lru_eviction() {
        let e = |d: &str, t: u64, busy: bool| PoolEntry {
            database: d.into(),
            last_used: t,
            busy,
        };
        let v = vec![e("a", 5, false), e("b", 1, false), e("c", 3, false)];
        assert_eq!(pick_eviction(&v, 4, "x"), Ok(None));
        assert_eq!(pick_eviction(&v, 3, "x"), Ok(Some("b".into())));
        assert_eq!(pick_eviction(&v, 3, "b"), Ok(Some("c".into())));
        let v = vec![e("a", 5, true), e("b", 1, true), e("c", 3, false)];
        assert_eq!(pick_eviction(&v, 3, "c"), Err(()));
    }

    #[test]
    fn system_classification() {
        assert!(is_system_database(EngineKind::Postgres, "template0"));
        assert!(!is_system_database(EngineKind::Postgres, "postgres"));
        assert!(is_system_database(EngineKind::Cockroach, "system"));
        assert!(is_system_database(EngineKind::Cockroach, "defaultdb"));
        assert!(
            is_system_schema("pg_catalog")
                && is_system_schema("crdb_internal")
                && is_system_schema("pg_temp_3")
        );
        assert!(!is_system_schema("public"));
    }

    #[test]
    fn qualified_names_are_quoted() {
        let r = RelationRef {
            database: "d".into(),
            schema: "My Schema".into(),
            name: "t\"x".into(),
            kind: Kind::T,
        };
        let pg = crate::dialect_for(crate::EngineKind::Postgres);
        assert_eq!(r.qualified(pg), "\"My Schema\".\"t\"\"x\"");
        assert_eq!(
            r.select_star_sql(pg, 5),
            "SELECT * FROM \"My Schema\".\"t\"\"x\" LIMIT 5;"
        );
        // MySQL reads a double-quoted name as a string.
        let my = crate::dialect_for(crate::EngineKind::MySql);
        assert_eq!(r.export_all_sql(my), "SELECT * FROM `My Schema`.`t\"x`");
    }
}
