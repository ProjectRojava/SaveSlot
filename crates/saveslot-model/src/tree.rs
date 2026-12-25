//! The explorer tree (phase 10.7) as a flat list of rows: data source → database → schema → kind
//! groups with counts → objects → children. Pure: the UI renders the rows and keeps the
//! expansion, selection and filter state; nothing here touches a server.

use std::collections::HashSet;
use std::ops::Range;

use saveslot_core::{Dialect, match_range};

use crate::index::ModelIndex;
use crate::types::{
    Body, ConstraintKind, DatabaseModel, Object, ObjectId, ObjectKind, SchemaModel,
};

/// What a row stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    /// "System" folder holding system databases or schemas.
    SystemFolder,
    Spinner,
    /// Inline failure; `retry_of` is the id of the node whose load failed.
    Error {
        retry_of: String,
    },
    Hint,
    /// The live list of the server's background jobs (opens a tab; not part of the model).
    Jobs,
    /// A live administration view (opens a tab; not part of the model).
    Admin(crate::AdminView),
    Favorites,
    /// The database-level objects (foreign data wrappers, publications, regions, …).
    SharedGroup,
    Database,
    Schema {
        system: bool,
    },
    Group(Group),
    Object(ObjectKind),
    /// A database-level object (foreign data wrapper, publication, region, …).
    Shared(ObjectKind),
    /// `Columns`, `Indexes`, … under an object.
    Section(Section),
    Column,
    Index,
    Constraint(ConstraintKind),
    Trigger,
    Partition,
}

/// The kind groups of a schema, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    Tables,
    Views,
    MaterializedViews,
    ForeignTables,
    Sequences,
    Functions,
    Procedures,
    Aggregates,
    Types,
    Collations,
    Operators,
    Extensions,
    Events,
}

impl Group {
    pub const ALL: [Group; 13] = [
        Group::Tables,
        Group::Views,
        Group::MaterializedViews,
        Group::ForeignTables,
        Group::Sequences,
        Group::Functions,
        Group::Procedures,
        Group::Aggregates,
        Group::Types,
        Group::Collations,
        Group::Operators,
        Group::Extensions,
        Group::Events,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Group::Tables => "Tables",
            Group::Views => "Views",
            Group::MaterializedViews => "Materialized views",
            Group::ForeignTables => "Foreign tables",
            Group::Sequences => "Sequences",
            Group::Functions => "Functions",
            Group::Procedures => "Procedures",
            Group::Aggregates => "Aggregates",
            Group::Types => "Types",
            Group::Collations => "Collations",
            Group::Operators => "Operators",
            Group::Extensions => "Extensions",
            Group::Events => "Events",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Group::Tables => "tables",
            Group::Views => "views",
            Group::MaterializedViews => "matviews",
            Group::ForeignTables => "foreign",
            Group::Sequences => "sequences",
            Group::Functions => "functions",
            Group::Procedures => "procedures",
            Group::Aggregates => "aggregates",
            Group::Types => "types",
            Group::Collations => "collations",
            Group::Operators => "operators",
            Group::Extensions => "extensions",
            Group::Events => "events",
        }
    }

    /// The group an object is listed in; triggers, rules and policies are children of their
    /// table, not group members.
    pub fn of(kind: ObjectKind) -> Option<Group> {
        Some(match kind {
            ObjectKind::Table | ObjectKind::PartitionedTable | ObjectKind::VirtualTable => {
                Group::Tables
            }
            ObjectKind::View => Group::Views,
            ObjectKind::MaterializedView => Group::MaterializedViews,
            ObjectKind::ForeignTable => Group::ForeignTables,
            ObjectKind::Sequence => Group::Sequences,
            ObjectKind::Function => Group::Functions,
            ObjectKind::Procedure => Group::Procedures,
            ObjectKind::Aggregate => Group::Aggregates,
            ObjectKind::Type | ObjectKind::Domain => Group::Types,
            ObjectKind::Collation => Group::Collations,
            ObjectKind::Operator => Group::Operators,
            ObjectKind::Extension => Group::Extensions,
            ObjectKind::Event => Group::Events,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Columns,
    Indexes,
    Constraints,
    Triggers,
    Partitions,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Section::Columns => "Columns",
            Section::Indexes => "Indexes",
            Section::Constraints => "Keys and constraints",
            Section::Triggers => "Triggers",
            Section::Partitions => "Partitions",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Section::Columns => "columns",
            Section::Indexes => "indexes",
            Section::Constraints => "constraints",
            Section::Triggers => "triggers",
            Section::Partitions => "partitions",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Badge {
    PrimaryKey,
    ForeignKey,
    Unique,
    Partitioned,
    RowSecurity,
    Unlogged,
    Virtual,
    /// A member of an extension, shown only with "Show system objects".
    Member,
}

impl Badge {
    pub fn label(self) -> &'static str {
        match self {
            Badge::PrimaryKey => "PK",
            Badge::ForeignKey => "FK",
            Badge::Unique => "unique",
            Badge::Partitioned => "partitioned",
            Badge::RowSecurity => "RLS on",
            Badge::Unlogged => "unlogged",
            Badge::Virtual => "virtual",
            Badge::Member => "extension",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplorerRow {
    /// Stable path id: expansion and selection survive refreshes.
    pub id: String,
    pub depth: usize,
    pub kind: NodeKind,
    pub label: String,
    /// A count or short note after the label.
    pub detail: Option<String>,
    pub badges: Vec<Badge>,
    /// `Some(expanded)` for nodes that can be expanded.
    pub expanded: Option<bool>,
    /// Byte ranges of `label` matched by the filter.
    pub highlight: Vec<Range<usize>>,
    pub object: Option<ObjectId>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub favorite: bool,
    /// Known not to be editable (no usable row identity, or a view): the sidebar shows a lock.
    pub lock: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortBy {
    #[default]
    Name,
    /// By kind first (the group order), then name; within a group this equals `Name`, so it
    /// changes only the order of groups' objects that share a group (tables, partitioned, …).
    Kind,
}

pub struct ExplorerOptions<'a> {
    pub expanded: &'a HashSet<String>,
    /// Free text: a name substring, optionally with a leading `kind:<word>` token.
    pub filter: &'a str,
    pub show_system: bool,
    pub hide_empty_groups: bool,
    pub sort: SortBy,
    pub favorites: &'a HashSet<ObjectId>,
    /// List every database of the server, not only the one the session is in (EX-11).
    pub all_databases: bool,
    /// A database shown under another name than its own, `(name, shown as)`.
    pub renamed: Option<(&'a str, &'a str)>,
    /// The engine has background jobs worth a node of their own (CockroachDB).
    pub jobs: bool,
    /// Administration views the engine offers; the capability flags that gate each are checked
    /// by the caller.
    pub admin: Vec<crate::AdminView>,
}

pub fn database_id(db: &str) -> String {
    format!("db:{db}")
}

pub fn schema_node_id(db: &str, schema: &str) -> String {
    format!("db:{db}/schema:{schema}")
}

pub fn group_node_id(db: &str, schema: &str, g: Group) -> String {
    format!("db:{db}/schema:{schema}/group:{}", g.slug())
}

fn object_key(id: &ObjectId) -> String {
    match id {
        ObjectId::Oid { class, oid } => format!("{class}.{oid}"),
        ObjectId::Path(p) => p.join("."),
    }
}

pub fn object_node_id(db: &str, id: &ObjectId) -> String {
    format!("db:{db}/obj:{}", object_key(id))
}

fn section_id(parent: &str, s: Section) -> String {
    format!("{parent}/{}", s.slug())
}

impl ExplorerOptions<'_> {
    /// What the database `name` is shown as, and so what the filter matches.
    fn shown_as<'n>(&'n self, name: &'n str) -> &'n str {
        match self.renamed {
            Some((renamed, shown)) if renamed == name => shown,
            _ => name,
        }
    }
}

/// The filter split into its kind word and the name text.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ParsedFilter {
    pub kind_word: Option<String>,
    pub text: String,
}

impl ParsedFilter {
    pub fn parse(filter: &str) -> Self {
        let f = filter.trim();
        match f.strip_prefix("kind:") {
            Some(rest) => {
                let rest = rest.trim_start();
                let (word, text) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                ParsedFilter {
                    kind_word: Some(word.to_lowercase()).filter(|w| !w.is_empty()),
                    text: text.trim().to_owned(),
                }
            }
            None => ParsedFilter {
                kind_word: None,
                text: f.to_owned(),
            },
        }
    }

    fn is_empty(&self) -> bool {
        self.kind_word.is_none() && self.text.is_empty()
    }

    /// `kind:view` matches "view" and "materialized view"; `kind:mat` matches by prefix of any
    /// word of the kind's label.
    pub(crate) fn kind_matches(&self, kind: ObjectKind) -> bool {
        let Some(w) = &self.kind_word else {
            return true;
        };
        kind.label()
            .split_whitespace()
            .any(|part| part.starts_with(w.as_str()))
    }
}

pub fn build_explorer(
    db: &DatabaseModel,
    index: &ModelIndex,
    dialect: &dyn Dialect,
    opts: &ExplorerOptions<'_>,
) -> Vec<ExplorerRow> {
    database_rows(
        db,
        index,
        dialect,
        opts,
        &ParsedFilter::parse(opts.filter),
        0,
    )
}

/// One loaded database as rows, starting at depth `base`.
fn database_rows(
    db: &DatabaseModel,
    index: &ModelIndex,
    dialect: &dyn Dialect,
    opts: &ExplorerOptions<'_>,
    filter: &ParsedFilter,
    base: usize,
) -> Vec<ExplorerRow> {
    let mut rows = Vec::new();
    let db_id = database_id(&db.name);
    let mut body = Vec::new();

    let favorites = favorite_rows(db, index, opts, filter);
    if !favorites.is_empty() {
        let id = format!("db:{}/favorites", db.name);
        let expanded = opts.expanded.contains(&id) || !filter.is_empty();
        body.push(row(
            id,
            1,
            NodeKind::Favorites,
            "Favorites",
            Some(favorites.len().to_string()),
            Some(expanded),
        ));
        if expanded {
            body.extend(favorites);
        }
    }
    for schema in &db.schemas {
        let system = dialect.is_system_schema(&schema.name);
        if system && !opts.show_system {
            continue;
        }
        let sub = schema_rows(db, schema, index, dialect, opts, filter, system);
        body.extend(sub);
    }
    let mut shared = shared_rows(db, opts, filter);
    if opts.jobs
        && filter
            .kind_word
            .as_deref()
            .is_none_or(|w| "job".starts_with(w))
        && (filter.text.is_empty() || match_range("Jobs", &filter.text).is_some())
    {
        let mut r = row(
            format!("db:{}/jobs", db.name),
            2,
            NodeKind::Jobs,
            "Jobs",
            None,
            None,
        );
        r.database = Some(db.name.clone());
        shared.insert(0, r);
    }
    for (i, v) in opts.admin.iter().enumerate() {
        let title = v.title();
        if filter
            .kind_word
            .as_deref()
            .is_none_or(|w| "admin".starts_with(w))
            && (filter.text.is_empty() || match_range(title, &filter.text).is_some())
        {
            let mut r = row(
                format!("db:{}/admin/{title}", db.name),
                2,
                NodeKind::Admin(*v),
                title,
                None,
                None,
            );
            r.database = Some(db.name.clone());
            shared.insert(i, r);
        }
    }
    if !shared.is_empty() {
        let id = format!("db:{}/shared", db.name);
        let expanded = opts.expanded.contains(&id) || !filter.is_empty();
        body.push(row(
            id,
            1,
            NodeKind::Group(Group::Extensions),
            "Database objects",
            Some(shared.len().to_string()),
            Some(expanded),
        ));
        if expanded {
            body.extend(shared);
        }
    }
    if filter.is_empty() || !body.is_empty() {
        let expanded = opts.expanded.contains(&db_id) || !filter.is_empty();
        rows.push(row(
            db_id,
            0,
            NodeKind::Database,
            opts.shown_as(&db.name),
            None,
            Some(expanded),
        ));
        if expanded {
            rows.extend(body);
        }
    }
    for r in &mut rows {
        r.depth += base;
        r.database = Some(db.name.clone());
    }
    rows
}

fn row(
    id: String,
    depth: usize,
    kind: NodeKind,
    label: &str,
    detail: Option<String>,
    expanded: Option<bool>,
) -> ExplorerRow {
    ExplorerRow {
        id,
        depth,
        kind,
        label: label.to_owned(),
        detail,
        badges: vec![],
        expanded,
        highlight: vec![],
        object: None,
        database: None,
        schema: None,
        favorite: false,
        lock: false,
    }
}

fn shared_rows(
    db: &DatabaseModel,
    opts: &ExplorerOptions<'_>,
    filter: &ParsedFilter,
) -> Vec<ExplorerRow> {
    let mut objs: Vec<&Object> = db
        .shared
        .iter()
        .filter(|o| filter.kind_matches(o.meta.kind))
        .filter(|o| filter.text.is_empty() || match_range(&o.meta.name, &filter.text).is_some())
        .collect();
    objs.sort_by(|a, b| (a.meta.kind, &a.meta.name).cmp(&(b.meta.kind, &b.meta.name)));
    objs.into_iter()
        .map(|o| {
            let mut r = row(
                object_node_id(&db.name, &o.meta.id),
                2,
                NodeKind::Shared(o.meta.kind),
                &o.meta.name,
                Some(o.meta.kind.label().to_owned()),
                None,
            );
            r.object = Some(o.meta.id.clone());
            r.favorite = opts.favorites.contains(&o.meta.id);
            r
        })
        .collect()
}

fn favorite_rows(
    db: &DatabaseModel,
    index: &ModelIndex,
    opts: &ExplorerOptions<'_>,
    filter: &ParsedFilter,
) -> Vec<ExplorerRow> {
    let mut found: Vec<(&SchemaModel, &Object)> = Vec::new();
    for s in &db.schemas {
        for o in &s.objects {
            if opts.favorites.contains(&o.meta.id)
                && filter.kind_matches(o.meta.kind)
                && (filter.text.is_empty() || match_range(&o.meta.name, &filter.text).is_some())
            {
                found.push((s, o));
            }
        }
    }
    found.sort_by(|a, b| (&a.0.name, &a.1.meta.name).cmp(&(&b.0.name, &b.1.meta.name)));
    found
        .into_iter()
        .map(|(s, o)| {
            let mut r = object_row(db, s, o, index, 2, &filter.text, true);
            // The same object appears in its schema too: the favorites copy gets its own id.
            r.id = format!("db:{}/favorite:{}", db.name, object_key(&o.meta.id));
            r.expanded = None;
            r.label = format!("{}.{}", s.name, o.meta.name);
            r.highlight = vec![];
            r
        })
        .collect()
}

fn badges_of(o: &Object, member: bool) -> Vec<Badge> {
    let mut b = Vec::new();
    match (&o.body, o.meta.kind) {
        (_, ObjectKind::PartitionedTable) => b.push(Badge::Partitioned),
        (_, ObjectKind::VirtualTable) => b.push(Badge::Virtual),
        _ => {}
    }
    if let Body::Table(t) = &o.body {
        if t.row_security {
            b.push(Badge::RowSecurity);
        }
        if t.unlogged {
            b.push(Badge::Unlogged);
        }
    }
    if member {
        b.push(Badge::Member);
    }
    b
}

fn object_row(
    db: &DatabaseModel,
    schema: &SchemaModel,
    o: &Object,
    index: &ModelIndex,
    depth: usize,
    needle: &str,
    favorite: bool,
) -> ExplorerRow {
    let mut r = row(
        object_node_id(&db.name, &o.meta.id),
        depth,
        NodeKind::Object(o.meta.kind),
        &o.meta.name,
        routine_detail(o),
        None,
    );
    r.badges = badges_of(o, index.is_member(db, &o.meta.id));
    r.highlight = match_range(&o.meta.name, needle).into_iter().collect();
    r.object = Some(o.meta.id.clone());
    r.schema = Some(schema.name.clone());
    r.favorite = favorite;
    r.lock = read_only(o);
    r
}

/// Rows of this object cannot be edited through the grid: it has no key to identify a row by, or
/// it is not a plain table. Unknown (`Names` level) is not locked.
fn read_only(o: &Object) -> bool {
    match (&o.body, o.meta.kind) {
        (
            _,
            ObjectKind::View
            | ObjectKind::MaterializedView
            | ObjectKind::ForeignTable
            | ObjectKind::VirtualTable,
        ) => true,
        (Body::Table(t), ObjectKind::Table | ObjectKind::PartitionedTable) => {
            let key = t.hidden_row_id.is_some()
                || t.constraints.iter().any(|c| {
                    c.kind == ConstraintKind::PrimaryKey
                        || (c.kind == ConstraintKind::Unique
                            && c.columns.iter().all(|n| {
                                t.columns
                                    .iter()
                                    .any(|col| col.name == *n && !t.takes_null(col))
                            }))
                });
            !key
        }
        _ => false,
    }
}

/// Overloads share a name, so routines show their argument list.
fn routine_detail(o: &Object) -> Option<String> {
    match &o.body {
        Body::Routine(r) if !r.arguments.is_empty() => Some(r.arguments.clone()),
        _ => None,
    }
}

/// Partitions with a parent in the same schema are listed under that parent only.
fn is_nested_partition(o: &Object, schema: &SchemaModel) -> bool {
    matches!(&o.body, Body::Table(t) if t.partition.as_ref().and_then(|p| p.parent.as_ref())
        .is_some_and(|(s, _)| *s == schema.name))
}

fn schema_rows(
    db: &DatabaseModel,
    schema: &SchemaModel,
    index: &ModelIndex,
    dialect: &dyn Dialect,
    opts: &ExplorerOptions<'_>,
    filter: &ParsedFilter,
    system: bool,
) -> Vec<ExplorerRow> {
    let sid = schema_node_id(&db.name, &schema.name);
    let filtering = !filter.is_empty();
    let mut groups: Vec<ExplorerRow> = Vec::new();
    let mut shown_any = false;
    for g in Group::ALL {
        let mut objs: Vec<&Object> = schema
            .objects
            .iter()
            .filter(|o| Group::of(o.meta.kind) == Some(g))
            .filter(|o| opts.show_system || !index.is_member(db, &o.meta.id))
            .filter(|o| !is_nested_partition(o, schema))
            .collect();
        let total = objs.len();
        objs.retain(|o| {
            filter.kind_matches(o.meta.kind)
                && (filter.text.is_empty() || match_range(&o.meta.name, &filter.text).is_some())
        });
        if (opts.hide_empty_groups && total == 0) || (filtering && objs.is_empty()) {
            continue;
        }
        match opts.sort {
            SortBy::Name => {
                objs.sort_by_key(|o| (dialect.fold_case(&o.meta.name), o.meta.id.clone()))
            }
            SortBy::Kind => objs.sort_by_key(|o| {
                (
                    o.meta.kind,
                    dialect.fold_case(&o.meta.name),
                    o.meta.id.clone(),
                )
            }),
        }
        shown_any = true;
        let gid = group_node_id(&db.name, &schema.name, g);
        let expanded = opts.expanded.contains(&gid) || filtering;
        let mut grow = row(
            gid,
            2,
            NodeKind::Group(g),
            g.label(),
            Some(if filtering && objs.len() != total {
                format!("{} of {total}", objs.len())
            } else {
                total.to_string()
            }),
            Some(expanded),
        );
        grow.schema = Some(schema.name.clone());
        groups.push(grow);
        if expanded {
            for o in objs {
                object_with_children(db, schema, o, index, opts, filter, 3, &mut groups);
            }
        }
    }
    if filtering && !shown_any {
        return vec![];
    }
    let expanded = opts.expanded.contains(&sid) || filtering;
    let mut out = vec![{
        let mut r = row(
            sid,
            1,
            NodeKind::Schema { system },
            &schema.name,
            Some(
                schema
                    .objects
                    .iter()
                    .filter(|o| Group::of(o.meta.kind).is_some())
                    .count()
                    .to_string(),
            ),
            Some(expanded),
        );
        r.schema = Some(schema.name.clone());
        r.highlight = match_range(&schema.name, &filter.text)
            .into_iter()
            .collect();
        r
    }];
    if expanded {
        out.extend(groups);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn object_with_children(
    db: &DatabaseModel,
    schema: &SchemaModel,
    o: &Object,
    index: &ModelIndex,
    opts: &ExplorerOptions<'_>,
    filter: &ParsedFilter,
    depth: usize,
    out: &mut Vec<ExplorerRow>,
) {
    let favorite = opts.favorites.contains(&o.meta.id);
    let mut r = object_row(db, schema, o, index, depth, &filter.text, favorite);
    let sections = sections_of(db, schema, o, opts);
    r.expanded = (!sections.is_empty()).then(|| opts.expanded.contains(&r.id));
    let (oid, expanded) = (r.id.clone(), r.expanded == Some(true));
    let database = r.database.clone();
    out.push(r);
    if !expanded {
        return;
    }
    for (section, children) in sections {
        let sid = section_id(&oid, section);
        out.push({
            let mut s = row(
                sid.clone(),
                depth + 1,
                NodeKind::Section(section),
                section.label(),
                Some(children.len().to_string()),
                Some(opts.expanded.contains(&sid)),
            );
            s.schema = Some(schema.name.clone());
            s
        });
        if opts.expanded.contains(&sid) {
            for mut c in children {
                c.depth = depth + 2;
                c.schema.get_or_insert_with(|| schema.name.clone());
                // A column row names its object, so its comment can be edited.
                if c.kind == NodeKind::Column {
                    c.object = Some(o.meta.id.clone());
                    c.database = database.clone();
                }
                c.id = format!("{sid}/{}", c.id);
                out.push(c);
            }
        }
    }
}

type SectionRows = Vec<(Section, Vec<ExplorerRow>)>;

fn child(kind: NodeKind, label: &str, detail: Option<String>, badges: Vec<Badge>) -> ExplorerRow {
    let mut r = row(label.to_owned(), 0, kind, label, detail, None);
    r.badges = badges;
    r
}

/// Non-empty sections of an object, with their child rows (ids are completed by the caller).
fn sections_of(
    db: &DatabaseModel,
    schema: &SchemaModel,
    o: &Object,
    opts: &ExplorerOptions<'_>,
) -> SectionRows {
    let mut out: SectionRows = Vec::new();
    let (columns, constraints, indexes) = match &o.body {
        Body::Table(t) => (&t.columns, Some(&t.constraints), &t.indexes),
        Body::View(v) => (&v.columns, None, &v.indexes),
        _ => return out,
    };
    let in_constraint = |name: &str, kind: ConstraintKind| {
        constraints.is_some_and(|cs| {
            cs.iter()
                .any(|c| c.kind == kind && c.columns.iter().any(|x| x == name))
        })
    };
    let cols: Vec<ExplorerRow> = columns
        .iter()
        .filter(|c| opts.show_system || !c.hidden)
        .map(|c| {
            let mut badges = Vec::new();
            for (kind, badge) in [
                (ConstraintKind::PrimaryKey, Badge::PrimaryKey),
                (ConstraintKind::ForeignKey, Badge::ForeignKey),
                (ConstraintKind::Unique, Badge::Unique),
            ] {
                if in_constraint(&c.name, kind) {
                    badges.push(badge);
                }
            }
            child(NodeKind::Column, &c.name, Some(c.type_name.clone()), badges)
        })
        .collect();
    if !cols.is_empty() {
        out.push((Section::Columns, cols));
    }
    let idx: Vec<ExplorerRow> = indexes
        .iter()
        .map(|i| {
            let badges = if i.primary {
                vec![Badge::PrimaryKey]
            } else if i.unique {
                vec![Badge::Unique]
            } else {
                vec![]
            };
            child(
                NodeKind::Index,
                &i.name,
                Some(
                    i.keys
                        .iter()
                        .map(|k| k.expr.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                ),
                badges,
            )
        })
        .collect();
    if !idx.is_empty() {
        out.push((Section::Indexes, idx));
    }
    if let Some(cs) = constraints {
        let rows: Vec<ExplorerRow> = cs
            .iter()
            .map(|c| {
                child(
                    NodeKind::Constraint(c.kind),
                    &c.name,
                    Some(c.definition.clone()),
                    vec![],
                )
            })
            .collect();
        if !rows.is_empty() {
            out.push((Section::Constraints, rows));
        }
    }
    let trig: Vec<ExplorerRow> = schema
        .objects
        .iter()
        .filter(|t| t.meta.kind == ObjectKind::Trigger)
        .filter(|t| matches!(&t.body, Body::Trigger(b) if b.table.0 == schema.name && b.table.1 == o.meta.name))
        .map(|t| {
            let mut r = child(NodeKind::Trigger, &t.meta.name, None, vec![]);
            r.object = Some(t.meta.id.clone());
            r
        })
        .collect();
    if !trig.is_empty() {
        out.push((Section::Triggers, trig));
    }
    if let Body::Table(t) = &o.body
        && let Some(p) = &t.partition
    {
        let parts: Vec<ExplorerRow> = p
            .children
            .iter()
            .map(|(s, n)| {
                let target = db
                    .schema(s)
                    .and_then(|sm| sm.objects.iter().find(|x| x.meta.name == *n));
                let mut r = child(NodeKind::Partition, n, p_bound(target), vec![]);
                r.object = target.map(|x| x.meta.id.clone());
                r.schema = Some(s.clone());
                r
            })
            .collect();
        if !parts.is_empty() {
            out.push((Section::Partitions, parts));
        }
    }
    out
}

fn p_bound(o: Option<&Object>) -> Option<String> {
    match &o?.body {
        Body::Table(t) => t.partition.as_ref()?.bound.clone(),
        _ => None,
    }
}

/// How far a database's model is.
pub enum DbState<'a> {
    Unloaded,
    /// Reading the cache or the server; the text is the progress ("schema 12/40").
    Loading(Option<String>),
    Failed(String),
    Ready {
        model: &'a DatabaseModel,
        index: &'a ModelIndex,
    },
}

pub const SYSTEM_DATABASES_ID: &str = "system-dbs";

fn status_row(id: String, depth: usize, kind: NodeKind, label: &str) -> ExplorerRow {
    row(id, depth, kind, label, None, None)
}

/// The whole tree: the data source's databases (system ones in a "System" folder unless
/// `opts.show_system`), each as rows from its model when ready, else a node that says why not.
pub fn build_data_source(
    databases: &saveslot_core::Load<Vec<saveslot_core::DatabaseInfo>>,
    states: &std::collections::HashMap<String, DbState<'_>>,
    dialect: &dyn Dialect,
    opts: &ExplorerOptions<'_>,
    pinned_db: Option<&str>,
) -> Vec<ExplorerRow> {
    use saveslot_core::Load;
    let dbs = match databases {
        Load::Loaded { data, .. } => data.as_slice(),
        Load::Loading | Load::Unloaded => {
            return vec![status_row(
                "databases/spinner".into(),
                0,
                NodeKind::Spinner,
                "Loading…",
            )];
        }
        Load::Failed(e) => {
            return vec![status_row(
                "databases/error".into(),
                0,
                NodeKind::Error {
                    retry_of: "databases".into(),
                },
                e,
            )];
        }
    };
    let filter = ParsedFilter::parse(opts.filter);
    let (system, user): (Vec<_>, Vec<_>) = dbs
        .iter()
        .filter(|d| opts.all_databases || pinned_db.is_none_or(|p| p == d.name))
        .partition(|d| d.is_system && pinned_db != Some(d.name.as_str()));
    let emit =
        |d: &saveslot_core::DatabaseInfo, base: usize, out: &mut Vec<ExplorerRow>| match states
            .get(&d.name)
        {
            Some(DbState::Ready { model, index }) => {
                out.extend(database_rows(model, index, dialect, opts, &filter, base));
            }
            other => {
                let shown = opts.shown_as(&d.name);
                if !filter.text.is_empty() && match_range(shown, &filter.text).is_none() {
                    return;
                }
                if filter.kind_word.is_some() {
                    return;
                }
                let id = database_id(&d.name);
                let expanded = opts.expanded.contains(&id);
                let mut r = row(
                    id.clone(),
                    base,
                    NodeKind::Database,
                    shown,
                    None,
                    Some(expanded),
                );
                r.highlight = match_range(shown, &filter.text).into_iter().collect();
                r.database = Some(d.name.clone());
                out.push(r);
                if expanded {
                    match other {
                        Some(DbState::Failed(e)) => out.push(status_row(
                            format!("{id}/error"),
                            base + 1,
                            NodeKind::Error {
                                retry_of: id.clone(),
                            },
                            e,
                        )),
                        Some(DbState::Loading(text)) => out.push(status_row(
                            format!("{id}/spinner"),
                            base + 1,
                            NodeKind::Spinner,
                            text.as_deref().unwrap_or("Loading…"),
                        )),
                        _ => {}
                    }
                }
            }
        };
    let mut rows = Vec::new();
    for d in &user {
        emit(d, 0, &mut rows);
    }
    if opts.show_system {
        for d in &system {
            emit(d, 0, &mut rows);
        }
    } else if !system.is_empty() {
        let mut sub = Vec::new();
        for d in &system {
            emit(d, 1, &mut sub);
        }
        let filtering = !filter.is_empty();
        if !filtering || !sub.is_empty() {
            let expanded =
                opts.expanded.contains(SYSTEM_DATABASES_ID) || (filtering && !sub.is_empty());
            rows.push(row(
                SYSTEM_DATABASES_ID.into(),
                0,
                NodeKind::SystemFolder,
                "System",
                Some(system.len().to_string()),
                Some(expanded),
            ));
            if expanded {
                rows.extend(sub);
            }
        }
    }
    let unsearched = states.values().any(|s| !matches!(s, DbState::Ready { .. }))
        || dbs.iter().any(|d| !states.contains_key(&d.name));
    if !filter.is_empty() && unsearched {
        rows.push(status_row(
            "hint".into(),
            0,
            NodeKind::Hint,
            "Open a database to search inside it",
        ));
    }
    rows
}
