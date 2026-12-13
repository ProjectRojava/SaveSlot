//! `TableDescription`: everything known about one table or view. This is the input contract of
//! Phase 6 (editing): it decides editability (`row_identity`) and gives the column facts SQL
//! generation needs. Also holds the pure helpers that work on it: row identity resolution, index
//! definition parsing and the PostgreSQL DDL reconstruction.

use serde::{Deserialize, Serialize};

use crate::model::ObjectRef;
use crate::schema::RelationKind;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Generated {
    None,
    Stored(String),
    Virtual(String),
    IdentityAlways,
    IdentityByDefault,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDef {
    pub ordinal: i16,
    pub name: String,
    /// `format_type` output, e.g. `numeric(20,6)`.
    pub type_name: String,
    pub type_oid: u32,
    pub nullable: bool,
    pub default: Option<String>,
    pub generated: Generated,
    /// CockroachDB hidden column such as `rowid`.
    pub hidden: bool,
    pub comment: Option<String>,
    /// Non-default collation only.
    pub collation: Option<String>,
}

/// A primary key or unique constraint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyDef {
    pub name: String,
    pub columns: Vec<String>,
    /// `pg_get_constraintdef` text, e.g. `UNIQUE (a, b)`.
    pub definition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForeignKeyDef {
    pub name: String,
    /// The referencing table (this table for outgoing keys).
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    /// The referenced table (this table for incoming keys).
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
    pub definition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckDef {
    pub name: String,
    /// The full definition, e.g. `CHECK ((qty >= 0))`.
    pub definition: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDef {
    pub name: String,
    /// Key columns or expressions with their ordering, as written by the server (`c DESC`, `lower(b)`).
    pub columns: Vec<String>,
    /// `INCLUDE` / `STORING` columns.
    pub include: Vec<String>,
    pub unique: bool,
    pub primary: bool,
    pub method: String,
    pub predicate: Option<String>,
    /// The index backs a constraint (so it is listed with the keys, not re-created by DDL).
    pub is_constraint: bool,
    /// `CREATE INDEX …` as the server prints it.
    pub definition: String,
    pub size_bytes: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartitionChild {
    pub name: String,
    /// `FOR VALUES FROM (…) TO (…)`.
    pub bound: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartitionInfo {
    /// `RANGE (at)`.
    pub key: String,
    pub children: Vec<PartitionChild>,
}

/// Set on a table that is itself a partition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartitionOf {
    pub schema: String,
    pub table: String,
    pub bound: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RowIdentity {
    PrimaryKey(Vec<String>),
    UniqueNotNull(Vec<String>),
    None { reason: String },
}

impl RowIdentity {
    pub fn is_editable(&self) -> bool {
        !matches!(self, RowIdentity::None { .. })
    }

    /// The columns that identify a row, if any.
    pub fn columns(&self) -> Option<&[String]> {
        match self {
            RowIdentity::PrimaryKey(c) | RowIdentity::UniqueNotNull(c) => Some(c),
            RowIdentity::None { .. } => None,
        }
    }

    /// One-line banner text for the Structure view.
    pub fn banner(&self) -> String {
        match self {
            RowIdentity::PrimaryKey(c) => format!("Editable via primary key ({})", c.join(", ")),
            RowIdentity::UniqueNotNull(c) => format!("Editable via unique key ({})", c.join(", ")),
            RowIdentity::None { reason } => format!("Read-only: {reason}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDescription {
    pub object: ObjectRef,
    pub kind: RelationKind,
    pub comment: Option<String>,
    pub columns: Vec<ColumnDef>,
    pub primary_key: Option<KeyDef>,
    pub unique_keys: Vec<KeyDef>,
    /// Outgoing foreign keys.
    pub foreign_keys: Vec<ForeignKeyDef>,
    /// Foreign keys of other tables that point here.
    pub referenced_by: Vec<ForeignKeyDef>,
    pub checks: Vec<CheckDef>,
    pub indexes: Vec<IndexDef>,
    pub partition: Option<PartitionInfo>,
    pub partition_of: Option<PartitionOf>,
    pub view_definition: Option<String>,
    pub row_identity: RowIdentity,
}

impl TableDescription {
    pub fn column(&self, name: &str) -> Option<&ColumnDef> {
        self.columns.iter().find(|c| c.name == name)
    }

    /// Columns taking part in any outgoing foreign key (for the 🔗 marker).
    pub fn is_fk_column(&self, name: &str) -> bool {
        self.foreign_keys
            .iter()
            .any(|f| f.columns.iter().any(|c| c == name))
    }

    pub fn is_pk_column(&self, name: &str) -> bool {
        self.primary_key
            .as_ref()
            .is_some_and(|k| k.columns.iter().any(|c| c == name))
    }
}

// ---- row identity ------------------------------------------------------------------------------

/// Decide how rows of this relation can be identified for editing (design §10.1).
///
/// The primary key wins (CockroachDB's hidden `rowid` is a primary key too). Otherwise the unique
/// *constraint* with the fewest columns, all `NOT NULL`. Unique *indexes* with predicates or
/// expressions are never considered: they are not constraints.
pub fn resolve_row_identity(
    kind: RelationKind,
    columns: &[ColumnDef],
    primary_key: &Option<KeyDef>,
    unique_keys: &[KeyDef],
) -> RowIdentity {
    let none = |r: &str| RowIdentity::None {
        reason: r.to_owned(),
    };
    match kind {
        RelationKind::View => return none("views are read-only"),
        RelationKind::MaterializedView => return none("materialized views are read-only"),
        RelationKind::ForeignTable => return none("foreign tables are read-only"),
        RelationKind::VirtualTable => return none("virtual tables are read-only"),
        RelationKind::Table | RelationKind::PartitionedTable => {}
    }
    if let Some(pk) = primary_key
        && !pk.columns.is_empty()
    {
        return RowIdentity::PrimaryKey(pk.columns.clone());
    }
    let not_null = |name: &str| {
        columns
            .iter()
            .find(|c| c.name == name)
            .is_some_and(|c| !c.nullable)
    };
    unique_keys
        .iter()
        .filter(|k| !k.columns.is_empty() && k.columns.iter().all(|c| not_null(c)))
        .min_by_key(|k| k.columns.len())
        .map(|k| RowIdentity::UniqueNotNull(k.columns.clone()))
        .unwrap_or_else(|| none("no primary key or NOT NULL unique constraint"))
}

// ---- parsing helpers -----------------------------------------------------------------------------

/// Split on commas that are not nested in parentheses, quotes or brackets.
pub fn split_top_level(s: &str) -> Vec<String> {
    let (mut out, mut cur) = (Vec::new(), String::new());
    let (mut depth, mut in_str, mut in_ident) = (0i32, false, false);
    for c in s.chars() {
        match c {
            '\'' if !in_ident => in_str = !in_str,
            '"' if !in_str => in_ident = !in_ident,
            '(' | '[' if !in_str && !in_ident => depth += 1,
            ')' | ']' if !in_str && !in_ident => depth -= 1,
            ',' if depth == 0 && !in_str && !in_ident => {
                out.push(cur.trim().to_owned());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_owned());
    }
    out
}

/// The text inside the first balanced parentheses of `s` starting at byte `from`, and the index just past the `)`.
fn paren_group(s: &str, from: usize) -> Option<(String, usize)> {
    let start = s[from..].find('(')? + from;
    let (mut depth, mut in_str, mut in_ident) = (0i32, false, false);
    for (i, c) in s[start..].char_indices() {
        match c {
            '\'' if !in_ident => in_str = !in_str,
            '"' if !in_str => in_ident = !in_ident,
            '(' if !in_str && !in_ident => depth += 1,
            ')' if !in_str && !in_ident => {
                depth -= 1;
                if depth == 0 {
                    return Some((s[start + 1..start + i].to_owned(), start + i + 1));
                }
            }
            _ => {}
        }
    }
    None
}

/// Key columns, `INCLUDE`/`STORING` columns and predicate parsed from a `CREATE INDEX` statement.
pub fn parse_index_def(def: &str) -> (Vec<String>, Vec<String>, Option<String>) {
    // Skip to the column list: the first `(` after `USING <method>`.
    let using = def.find(" USING ").map_or(0, |i| i + 7);
    let Some((cols, mut end)) = paren_group(def, using) else {
        return (vec![], vec![], None);
    };
    let keys = split_top_level(&cols);
    let mut include = Vec::new();
    let rest = def[end..].to_owned();
    let upper = rest.to_uppercase();
    for kw in [" INCLUDE ", " STORING "] {
        if let Some(i) = upper.find(kw)
            && let Some((inc, e2)) = paren_group(&rest, i)
        {
            include = split_top_level(&inc);
            end = end.max(def.len() - rest.len() + e2);
        }
    }
    let predicate = upper.find(" WHERE ").map(|i| {
        let p = rest[i + 7..].trim();
        // pg_get_indexdef wraps predicates in parentheses: `WHERE (c > 0)`; CockroachDB prints `WHERE (c > 0)` too.
        p.strip_prefix('(')
            .and_then(|x| x.strip_suffix(')'))
            .filter(|x| balanced(x))
            .unwrap_or(p)
            .to_owned()
    });
    (keys, include, predicate)
}

fn balanced(s: &str) -> bool {
    let mut d = 0i32;
    for c in s.chars() {
        match c {
            '(' => d += 1,
            ')' => {
                d -= 1;
                if d < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    d == 0
}

/// `ON UPDATE` / `ON DELETE` actions from a foreign key definition (`NO ACTION` when absent).
pub fn parse_fk_actions(def: &str) -> (String, String) {
    let find = |kw: &str| -> String {
        let up = def.to_uppercase();
        match up.find(kw) {
            Some(i) => {
                let rest = &up[i + kw.len()..];
                for a in [
                    "NO ACTION",
                    "RESTRICT",
                    "CASCADE",
                    "SET NULL",
                    "SET DEFAULT",
                ] {
                    if rest.trim_start().starts_with(a) {
                        return a.to_owned();
                    }
                }
                "NO ACTION".to_owned()
            }
            None => "NO ACTION".to_owned(),
        }
    };
    (find(" ON UPDATE "), find(" ON DELETE "))
}

/// `'text'` with quotes doubled (an `E''` string when it holds backslashes).
pub fn sql_literal(s: &str) -> String {
    if s.contains('\\') {
        format!("E'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, nullable: bool) -> ColumnDef {
        ColumnDef {
            ordinal: 1,
            name: name.into(),
            type_name: "integer".into(),
            type_oid: 23,
            nullable,
            default: None,
            generated: Generated::None,
            hidden: false,
            comment: None,
            collation: None,
        }
    }

    fn key(name: &str, cols: &[&str]) -> KeyDef {
        KeyDef {
            name: name.into(),
            columns: cols.iter().map(|c| c.to_string()).collect(),
            definition: format!("UNIQUE ({})", cols.join(", ")),
        }
    }

    #[test]
    fn row_identity_prefers_the_primary_key() {
        let cols = [col("id", false), col("email", false)];
        let r = resolve_row_identity(
            RelationKind::Table,
            &cols,
            &Some(key("pk", &["id"])),
            &[key("u", &["email"])],
        );
        assert_eq!(r, RowIdentity::PrimaryKey(vec!["id".into()]));
        assert_eq!(r.banner(), "Editable via primary key (id)");
        assert!(r.is_editable());
    }

    #[test]
    fn row_identity_falls_back_to_the_smallest_not_null_unique_key() {
        let cols = [
            col("email", false),
            col("nick", true),
            col("a", false),
            col("b", false),
        ];
        let uniques = [
            key("u_nick", &["nick"]),
            key("u_ab", &["a", "b"]),
            key("u_email", &["email"]),
        ];
        let r = resolve_row_identity(RelationKind::Table, &cols, &None, &uniques);
        assert_eq!(
            r,
            RowIdentity::UniqueNotNull(vec!["email".into()]),
            "nullable unique keys do not identify rows"
        );
        let r = resolve_row_identity(
            RelationKind::Table,
            &cols,
            &None,
            &[key("u_nick", &["nick"]), key("u_ab", &["a", "b"])],
        );
        assert_eq!(r, RowIdentity::UniqueNotNull(vec!["a".into(), "b".into()]));
        assert_eq!(r.columns().unwrap(), ["a", "b"]);
    }

    #[test]
    fn row_identity_none_cases_have_reasons() {
        let cols = [col("a", true)];
        let r = resolve_row_identity(RelationKind::Table, &cols, &None, &[key("u", &["a"])]);
        assert_eq!(
            r,
            RowIdentity::None {
                reason: "no primary key or NOT NULL unique constraint".into()
            }
        );
        assert_eq!(
            r.banner(),
            "Read-only: no primary key or NOT NULL unique constraint"
        );
        assert!(!r.is_editable());
        for (k, why) in [
            (RelationKind::View, "views"),
            (RelationKind::MaterializedView, "materialized"),
            (RelationKind::ForeignTable, "foreign"),
        ] {
            let r = resolve_row_identity(k, &cols, &Some(key("pk", &["a"])), &[]);
            match r {
                RowIdentity::None { reason } => assert!(reason.contains(why), "{reason}"),
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn crdb_hidden_rowid_is_a_primary_key() {
        let mut rowid = col("rowid", false);
        rowid.hidden = true;
        let r = resolve_row_identity(
            RelationKind::Table,
            &[col("a", true), rowid],
            &Some(key("primary", &["rowid"])),
            &[],
        );
        assert_eq!(r, RowIdentity::PrimaryKey(vec!["rowid".into()]));
    }

    #[test]
    fn top_level_splitting_respects_nesting_and_quotes() {
        assert_eq!(
            split_top_level("a, lower(b), \"x,y\" DESC, 'p,q'"),
            ["a", "lower(b)", "\"x,y\" DESC", "'p,q'"]
        );
        assert_eq!(
            split_top_level("f(a, b), g(c, (d, e))"),
            ["f(a, b)", "g(c, (d, e))"]
        );
        assert!(split_top_level("").is_empty());
    }

    #[test]
    fn index_definitions_are_parsed() {
        let (k, i, p) = parse_index_def(
            "CREATE UNIQUE INDEX s5_idx_cd ON public.s5_idx USING btree (c DESC, d)",
        );
        assert_eq!(
            (k, i, p),
            (vec!["c DESC".to_owned(), "d".to_owned()], vec![], None)
        );
        let (k, _, p) = parse_index_def("CREATE INDEX x ON public.t USING btree (c) WHERE (c > 0)");
        assert_eq!((k, p), (vec!["c".to_owned()], Some("c > 0".to_owned())));
        let (k, i, p) = parse_index_def(
            "CREATE INDEX x ON public.t USING btree (lower(b), a) INCLUDE (z, y) WHERE ((a > 1) AND (b IS NOT NULL))",
        );
        assert_eq!(k, ["lower(b)", "a"]);
        assert_eq!(i, ["z", "y"]);
        assert_eq!(p.as_deref(), Some("(a > 1) AND (b IS NOT NULL)"));
        let (k, i, _) =
            parse_index_def("CREATE INDEX x ON db.public.t USING btree (a ASC) STORING (b)");
        assert_eq!((k, i), (vec!["a ASC".to_owned()], vec!["b".to_owned()]));
        let (k, _, p) =
            parse_index_def("CREATE INDEX x ON public.t USING gin (doc jsonb_path_ops)");
        assert_eq!((k, p), (vec!["doc jsonb_path_ops".to_owned()], None));
        assert_eq!(parse_index_def("garbage"), (vec![], vec![], None));
    }

    #[test]
    fn foreign_key_actions() {
        assert_eq!(
            parse_fk_actions("FOREIGN KEY (a) REFERENCES t(id) ON DELETE CASCADE"),
            ("NO ACTION".into(), "CASCADE".into())
        );
        assert_eq!(
            parse_fk_actions(
                "FOREIGN KEY (a) REFERENCES t(id) ON UPDATE SET NULL ON DELETE SET DEFAULT"
            ),
            ("SET NULL".into(), "SET DEFAULT".into())
        );
        assert_eq!(
            parse_fk_actions("FOREIGN KEY (a) REFERENCES t(id)"),
            ("NO ACTION".into(), "NO ACTION".into())
        );
    }

    fn sample() -> TableDescription {
        let mut id = col("id", false);
        id.generated = Generated::IdentityAlways;
        let mut note = col("note", true);
        note.type_name = "text".into();
        note.default = Some("'n/a'::text".into());
        note.collation = Some("C".into());
        note.comment = Some("it's a note".into());
        let mut total = col("total", true);
        total.generated = Generated::Stored("(qty * 2)".into());
        let mut hidden = col("rowid", false);
        hidden.hidden = true;
        TableDescription {
            object: ObjectRef {
                database: "d".into(),
                schema: "public".into(),
                name: "My Table".into(),
            },
            kind: RelationKind::Table,
            comment: Some("Parent rows".into()),
            columns: vec![id, note, total, hidden],
            primary_key: Some(KeyDef {
                name: "pk".into(),
                columns: vec!["id".into()],
                definition: "PRIMARY KEY (id)".into(),
            }),
            unique_keys: vec![],
            foreign_keys: vec![],
            referenced_by: vec![],
            checks: vec![CheckDef {
                name: "c1".into(),
                definition: "CHECK ((qty >= 0))".into(),
            }],
            indexes: vec![
                IndexDef {
                    name: "pk".into(),
                    columns: vec!["id".into()],
                    include: vec![],
                    unique: true,
                    primary: true,
                    method: "btree".into(),
                    predicate: None,
                    is_constraint: true,
                    definition: "CREATE UNIQUE INDEX pk ON public.\"My Table\" USING btree (id)"
                        .into(),
                    size_bytes: None,
                },
                IndexDef {
                    name: "ix".into(),
                    columns: vec!["lower(note)".into()],
                    include: vec![],
                    unique: false,
                    primary: false,
                    method: "btree".into(),
                    predicate: None,
                    is_constraint: false,
                    definition: "CREATE INDEX ix ON public.\"My Table\" USING btree (lower(note))"
                        .into(),
                    size_bytes: None,
                },
            ],
            partition: None,
            partition_of: None,
            view_definition: None,
            row_identity: RowIdentity::PrimaryKey(vec!["id".into()]),
        }
    }

    #[test]
    fn literals() {
        assert_eq!(sql_literal("a'b"), "'a''b'");
        assert_eq!(sql_literal("a\\b"), "E'a\\\\b'");
    }

    #[test]
    fn helpers() {
        let d = sample();
        assert!(d.is_pk_column("id") && !d.is_pk_column("note"));
        assert!(d.column("note").is_some() && d.column("zzz").is_none());
        assert!(!d.is_fk_column("id"));
    }
}
