//! Copying a table or a query result to another connection, schema or table (Phase 13f, IO-6,
//! SC-12): the target's column types (through [`crate::type_map`], with the user's overrides), the
//! statements that prepare the target for each mode, the indexes built after the rows are in and
//! the foreign keys added at the very end. The rows themselves move through the load paths of
//! [`crate::load`]; this module decides everything that can be decided without a connection.
//!
//! Indexes and foreign keys are rebuilt from their columns, not from the source's DDL text, which
//! is engine-specific: an index on expressions, with a predicate or of a method other than a plain
//! b-tree is skipped and listed, so the user knows what was left behind.

use crate::describe::{ColumnDef, ForeignKeyDef, IndexDef, KeyDef, TableDescription};
use crate::load::{LoadColumn, LoadTarget};
use crate::type_map::{TargetType, map_column};
use crate::{CoreError, Dialect, EngineKind, dialect_for};

/// What happens to the target table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyMode {
    /// Create the table; fails if it exists.
    Create,
    /// Add the rows to an existing table.
    Append,
    /// Drop the table if it exists and create it again (the UI confirms).
    Replace,
}

impl CopyMode {
    pub const ALL: [CopyMode; 3] = [CopyMode::Create, CopyMode::Append, CopyMode::Replace];

    pub fn label(self) -> &'static str {
        match self {
            CopyMode::Create => "Create a new table",
            CopyMode::Append => "Append to an existing table",
            CopyMode::Replace => "Replace the table",
        }
    }

    pub fn creates(self) -> bool {
        self != CopyMode::Append
    }
}

/// One copied column: its source type and the type it gets on the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyColumn {
    pub name: String,
    pub source_type: String,
    pub target: TargetType,
    pub not_null: bool,
}

/// The parts of the source table worth recreating, besides its columns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceShape {
    pub primary_key: Vec<String>,
    pub unique_keys: Vec<Vec<String>>,
    pub indexes: Vec<IndexDef>,
    pub foreign_keys: Vec<ForeignKeyDef>,
}

impl SourceShape {
    pub fn of(desc: &TableDescription) -> Self {
        Self {
            primary_key: desc
                .primary_key
                .as_ref()
                .map(|k| k.columns.clone())
                .unwrap_or_default(),
            unique_keys: desc
                .unique_keys
                .iter()
                .map(|k: &KeyDef| k.columns.clone())
                .collect(),
            indexes: desc.indexes.clone(),
            foreign_keys: desc.foreign_keys.clone(),
        }
    }
}

/// What to recreate besides the columns and the primary key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CopyExtras {
    pub indexes: bool,
    pub foreign_keys: bool,
}

/// The statements of one copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CopyDdl {
    /// Before the first row, in the load's transaction (`DROP`, `CREATE TABLE`).
    pub setup: Vec<String>,
    /// After the last row, before the commit (indexes and unique keys).
    pub finish: Vec<String>,
    /// After every table of the copy is in (foreign keys may point at a table copied later).
    pub foreign_keys: Vec<String>,
    /// What was left out and why, for the dialog.
    pub skipped: Vec<String>,
}

impl CopyDdl {
    /// Everything as one script, for the preview.
    pub fn script(&self) -> String {
        self.setup
            .iter()
            .chain(&self.finish)
            .chain(&self.foreign_keys)
            .map(|s| format!("{s};"))
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// The copied columns of a table: visible ones only (CockroachDB's hidden `rowid` stays behind),
/// with `overrides` (by position, empty: the mapped type) applied.
pub fn map_columns(
    from: EngineKind,
    to: EngineKind,
    columns: &[ColumnDef],
    overrides: &[Option<String>],
) -> Vec<CopyColumn> {
    columns
        .iter()
        .filter(|c| !c.hidden)
        .enumerate()
        .map(|(i, c)| CopyColumn {
            name: c.name.clone(),
            source_type: c.type_name.clone(),
            target: map_column(
                from,
                to,
                &c.type_name,
                overrides.get(i).and_then(|o| o.as_deref()),
            ),
            not_null: !c.nullable,
        })
        .collect()
}

/// The columns of a query result (no constraints are known): `(name, type)` pairs.
pub fn map_result_columns(
    from: EngineKind,
    to: EngineKind,
    columns: &[(String, String)],
    overrides: &[Option<String>],
) -> Vec<CopyColumn> {
    columns
        .iter()
        .enumerate()
        .map(|(i, (name, ty))| CopyColumn {
            name: name.clone(),
            source_type: ty.clone(),
            target: map_column(from, to, ty, overrides.get(i).and_then(|o| o.as_deref())),
            not_null: false,
        })
        .collect()
}

/// The load target for `columns` in `schema.table` (no schema: the connection's default).
pub fn load_target(schema: Option<&str>, table: &str, columns: &[CopyColumn]) -> LoadTarget {
    LoadTarget {
        schema: schema.filter(|s| !s.is_empty()).map(str::to_owned),
        table: table.to_owned(),
        columns: columns
            .iter()
            .map(|c| LoadColumn {
                name: c.name.clone(),
                type_name: c.target.name.clone(),
            })
            .collect(),
    }
}

fn mysql_family(e: EngineKind) -> bool {
    matches!(e, EngineKind::MySql | EngineKind::MariaDb)
}

/// How a column is read so it means the same on the target, or `None` to read it as it is.
fn converted(from: EngineKind, to: EngineKind, c: &CopyColumn, quoted: &str) -> Option<String> {
    if from == EngineKind::Sqlite || to == EngineKind::Sqlite {
        return None;
    }
    let ty = c.source_type.trim().to_ascii_lowercase();
    let base = ty.split(['(', ' ']).next().unwrap_or("");
    let bits = || {
        ty.split_once('(')
            .and_then(|(_, a)| a.split_once(')'))
            .and_then(|(n, _)| n.trim().parse::<u32>().ok())
    };
    match (mysql_family(from), mysql_family(to)) {
        // MySQL's `datetime` has no zone and MariaDB refuses one in the text.
        (false, true)
            if base == "timestamptz" || ty.contains("with time zone") && base == "timestamp" =>
        {
            Some(format!("{quoted} AT TIME ZONE 'UTC'"))
        }
        // PostgreSQL prints a bit string; MySQL would read `101` as one hundred and one.
        (false, true) if base == "bit" && !ty.contains("varying") => {
            Some(format!("CAST({quoted} AS int8)"))
        }
        // The session runs in UTC, but the text does not say so, and the target would read it in
        // its own zone.
        (true, false) if base == "timestamp" => Some(format!("CONCAT({quoted}, '+00:00')")),
        // MySQL sends a bit column as a number; PostgreSQL wants the bits.
        (true, false) if base == "bit" => bits()
            .filter(|n| *n > 1)
            .map(|n| format!("LPAD(BIN({quoted}), {n}, '0')")),
        _ => None,
    }
}

/// The select list, and whether any column is converted on the way.
fn select_list(
    from: EngineKind,
    to: EngineKind,
    columns: &[CopyColumn],
) -> Result<(String, bool), CoreError> {
    let d = dialect_for(from);
    let mut list = Vec::with_capacity(columns.len());
    let mut any = false;
    for c in columns {
        let quoted = d.quote_ident(&c.name)?;
        list.push(match converted(from, to, c, &quoted) {
            Some(expr) => {
                any = true;
                format!("{expr} AS {quoted}")
            }
            None => quoted,
        });
    }
    Ok((list.join(", "), any))
}

/// `SELECT "a", "b" FROM "s"."t"`: the source rows, in the target's column order, written in the
/// source's quoting.
pub fn select_sql(
    from: EngineKind,
    to: EngineKind,
    schema: &str,
    table: &str,
    columns: &[CopyColumn],
) -> Result<String, CoreError> {
    let d = dialect_for(from);
    let source = if schema.is_empty() {
        d.quote_ident(table)?
    } else {
        format!("{}.{}", d.quote_ident(schema)?, d.quote_ident(table)?)
    };
    let (list, _) = select_list(from, to, columns)?;
    Ok(format!("SELECT {list} FROM {source}"))
}

/// The query to copy a result from: `sql` as it is, or wrapped when a column has to be converted.
pub fn select_from_query(
    from: EngineKind,
    to: EngineKind,
    sql: &str,
    columns: &[CopyColumn],
) -> Result<String, CoreError> {
    let (list, any) = select_list(from, to, columns)?;
    if !any {
        return Ok(sql.to_owned());
    }
    // The line break ends a trailing `--` comment.
    let inner = sql.trim_end().trim_end_matches(';');
    Ok(format!("SELECT {list} FROM ({inner}\n) AS saveslot_t"))
}

/// The statements for copying into `target` on engine `to`.
pub fn copy_ddl(
    to: EngineKind,
    target: &LoadTarget,
    columns: &[CopyColumn],
    mode: CopyMode,
    shape: &SourceShape,
    extras: CopyExtras,
) -> Result<CopyDdl, CoreError> {
    let mut ddl = CopyDdl::default();
    if !mode.creates() {
        return Ok(ddl);
    }
    if target.columns.is_empty() {
        return Err(CoreError::Invalid(
            "a table needs at least one column".into(),
        ));
    }
    let d = dialect_for(to);
    let qualified = target.qualified(d)?;
    if mode == CopyMode::Replace {
        ddl.setup.push(format!("DROP TABLE IF EXISTS {qualified}"));
    }
    let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
    let all_copied = |cols: &[String]| cols.iter().all(|c| names.contains(&c.as_str()));
    let mut lines = Vec::with_capacity(columns.len() + 2);
    for c in columns {
        if c.target.name.trim().is_empty() {
            return Err(CoreError::Invalid(format!(
                "column {} needs a type",
                c.name
            )));
        }
        let mut ty = c.target.name.trim().to_owned();
        if mysql_family(to) && is_key_column(&c.name, shape, extras) {
            ty = indexable(&ty);
        }
        let null = null_clause(to, &ty, c.not_null);
        lines.push(format!("  {} {ty}{null}", d.quote_ident(&c.name)?));
    }
    if !shape.primary_key.is_empty() {
        if all_copied(&shape.primary_key) {
            lines.push(format!(
                "  PRIMARY KEY ({})",
                ident_list(d, &shape.primary_key)?
            ));
        } else {
            ddl.skipped
                .push("the primary key: not all of its columns are copied".into());
        }
    }
    let mut fks = Vec::new();
    if extras.foreign_keys {
        for fk in &shape.foreign_keys {
            if !all_copied(&fk.columns) {
                ddl.skipped.push(format!(
                    "foreign key {}: not all of its columns are copied",
                    fk.name
                ));
                continue;
            }
            fks.push(fk);
        }
    }
    // SQLite cannot add a constraint to an existing table, so its foreign keys are part of the
    // table; it does not check that the referenced table exists until rows are written.
    if to == EngineKind::Sqlite {
        for fk in &fks {
            lines.push(format!("  {}", fk_clause(d, fk, None)?));
        }
    }
    ddl.setup.push(format!(
        "CREATE TABLE {qualified} (\n{}\n)",
        lines.join(",\n")
    ));
    if extras.indexes {
        let mut seen: Vec<Vec<String>> = vec![shape.primary_key.clone()];
        let uniques = shape.unique_keys.iter().map(|k| (k.clone(), true, None));
        let indexes = shape
            .indexes
            .iter()
            .filter(|i| !i.primary && !i.is_constraint)
            .map(|i| (i.columns.clone(), i.unique, Some(i)));
        for (cols, unique, index) in uniques.chain(indexes) {
            if let Some(i) = index
                && let Some(why) = index_problem(i)
            {
                ddl.skipped.push(format!("index {}: {why}", i.name));
                continue;
            }
            let cols: Vec<String> = cols.iter().map(|c| c.trim().to_owned()).collect();
            let plain: Vec<String> = cols.iter().map(|c| bare(strip_order(c))).collect();
            if !all_copied(&plain) {
                let name = index.map_or_else(|| plain.join(", "), |i| i.name.clone());
                ddl.skipped
                    .push(format!("index {name}: not all of its columns are copied"));
                continue;
            }
            if seen.contains(&plain) {
                continue;
            }
            seen.push(plain.clone());
            let suffix = if unique { "key" } else { "idx" };
            let name = object_name(&target.table, &plain, suffix);
            let on = match &target.schema {
                // An index lives in its table's schema; only SQLite writes the schema on the name.
                Some(s) if to == EngineKind::Sqlite => {
                    format!("{}.{}", d.quote_ident(s)?, d.quote_ident(&name)?)
                }
                _ => d.quote_ident(&name)?,
            };
            let table = if to == EngineKind::Sqlite {
                d.quote_ident(&target.table)?
            } else {
                qualified.clone()
            };
            let list: Result<Vec<_>, CoreError> = cols
                .iter()
                .map(|c| {
                    let ordered = ordered_ident(d, c)?;
                    // A long column outside a key is indexed by its start.
                    let long = mysql_family(to)
                        && !unique
                        && columns
                            .iter()
                            .any(|x| x.name == bare(strip_order(c)) && is_long(&x.target.name));
                    Ok(match ordered.split_once(' ') {
                        Some((n, order)) if long => format!("{n}(191) {order}"),
                        None if long => format!("{ordered}(191)"),
                        _ => ordered,
                    })
                })
                .collect();
            ddl.finish.push(format!(
                "CREATE {}INDEX {on} ON {table} ({})",
                if unique { "UNIQUE " } else { "" },
                list?.join(", ")
            ));
        }
    }
    if to != EngineKind::Sqlite {
        for fk in fks {
            // MySQL's constraint names are unique in the whole database, and the table being
            // replaced still holds its own until the load ends: the server names these.
            let name = (!mysql_family(to)).then(|| object_name(&target.table, &fk.columns, "fkey"));
            ddl.foreign_keys.push(format!(
                "ALTER TABLE {qualified} ADD {}",
                fk_clause(d, fk, Some((name.as_deref(), target.schema.as_deref())))?
            ));
        }
    }
    Ok(ddl)
}

/// Whether the column is part of the primary key or of a unique key that is recreated.
fn is_key_column(name: &str, shape: &SourceShape, extras: CopyExtras) -> bool {
    let has = |cols: &[String]| cols.iter().any(|c| bare(strip_order(c)) == name);
    has(&shape.primary_key)
        || extras.indexes
            && (shape.unique_keys.iter().any(|k| has(k))
                || shape.indexes.iter().any(|i| i.unique && has(&i.columns)))
}

/// A `TEXT` or `BLOB` column, which MySQL and MariaDB can only index by a prefix.
fn is_long(ty: &str) -> bool {
    let t = ty.trim().to_ascii_lowercase();
    t.ends_with("text") || t.ends_with("blob")
}

/// The longest type a MySQL key can hold whole (3072 bytes), for a long key column; a value that
/// does not fit fails its row rather than being compared by its start.
fn indexable(ty: &str) -> String {
    let t = ty.to_ascii_lowercase();
    if !is_long(&t) {
        ty.to_owned()
    } else if t.ends_with("blob") {
        "varbinary(3072)".into()
    } else {
        "varchar(768)".into()
    }
}

/// `NOT NULL`, or for a MariaDB `TIMESTAMP` that may be null, `NULL`: without it the server adds
/// `NOT NULL` and a default of the current time.
pub(crate) fn null_clause(to: EngineKind, ty: &str, not_null: bool) -> &'static str {
    if not_null {
        " NOT NULL"
    } else if mysql_family(to)
        && ty
            .trim_start()
            .to_ascii_lowercase()
            .starts_with("timestamp")
    {
        " NULL"
    } else {
        ""
    }
}

/// Why an index cannot be rebuilt from its columns.
fn index_problem(i: &IndexDef) -> Option<&'static str> {
    if i.predicate.is_some() {
        return Some("it is a partial index");
    }
    let method = i.method.to_ascii_lowercase();
    if !(method.is_empty() || method == "btree" || method == "prefix") {
        return Some("it is not a plain b-tree index");
    }
    if i.columns.iter().any(|c| !is_plain_column(c)) {
        return Some("it indexes an expression");
    }
    None
}

/// `name`, `name DESC` or `"Quoted name" ASC`: a column, optionally ordered.
fn is_plain_column(c: &str) -> bool {
    let name = strip_order(c.trim());
    let unquoted = name
        .strip_prefix('"')
        .and_then(|n| n.strip_suffix('"'))
        .map(|n| !n.contains('"') || n.contains("\"\""));
    match unquoted {
        Some(ok) => ok,
        None => name.chars().all(|ch| ch.is_alphanumeric() || ch == '_') && !name.is_empty(),
    }
}

fn strip_order(c: &str) -> &str {
    let t = c.trim();
    for suffix in [" DESC", " ASC", " desc", " asc"] {
        if let Some(s) = t.strip_suffix(suffix) {
            return s.trim_end();
        }
    }
    t
}

/// A column name as the server printed it in an index (`"Note"`), unquoted.
fn bare(name: &str) -> String {
    name.strip_prefix('"')
        .and_then(|n| n.strip_suffix('"'))
        .map(|n| n.replace("\"\"", "\""))
        .unwrap_or_else(|| name.to_owned())
}

/// The column and its order, quoted for the target.
fn ordered_ident(d: &dyn Dialect, c: &str) -> Result<String, CoreError> {
    let t = c.trim();
    let name = strip_order(t);
    let order = &t[name.len()..];
    Ok(format!(
        "{}{}",
        d.quote_ident(&bare(name))?,
        order.to_uppercase()
    ))
}

fn ident_list(d: &dyn Dialect, cols: &[String]) -> Result<String, CoreError> {
    let q: Result<Vec<_>, _> = cols.iter().map(|c| d.quote_ident(c)).collect();
    Ok(q?.join(", "))
}

/// `FOREIGN KEY (…) REFERENCES …`. `added` is given for `ALTER TABLE … ADD`: the constraint's name
/// (`None`: the server's) and the schema to look for the referenced table in, next to the copy,
/// since that is where a copy of it lands.
fn fk_clause(
    d: &dyn Dialect,
    fk: &ForeignKeyDef,
    added: Option<(Option<&str>, Option<&str>)>,
) -> Result<String, CoreError> {
    let mut s = String::new();
    let (name, schema) = added.unwrap_or((None, None));
    if let Some(name) = name {
        s.push_str(&format!("CONSTRAINT {} ", d.quote_ident(name)?));
    }
    let table = match schema {
        Some(sc) => format!("{}.{}", d.quote_ident(sc)?, d.quote_ident(&fk.ref_table)?),
        None => d.quote_ident(&fk.ref_table)?,
    };
    s.push_str(&format!(
        "FOREIGN KEY ({}) REFERENCES {table} ({})",
        ident_list(d, &fk.columns)?,
        ident_list(d, &fk.ref_columns)?
    ));
    for (kw, action) in [("UPDATE", &fk.on_update), ("DELETE", &fk.on_delete)] {
        let a = action.trim().to_ascii_uppercase();
        if matches!(
            a.as_str(),
            "RESTRICT" | "CASCADE" | "SET NULL" | "SET DEFAULT"
        ) {
            s.push_str(&format!(" ON {kw} {a}"));
        }
    }
    Ok(s)
}

/// `orders_customer_id_idx`, cut to 63 bytes (PostgreSQL's limit) on a character boundary.
fn object_name(table: &str, columns: &[String], suffix: &str) -> String {
    let mut name = format!("{table}_{}_{suffix}", columns.join("_"));
    if name.len() > 63 {
        let keep = 63 - suffix.len() - 1;
        let mut cut = keep;
        while !name.is_char_boundary(cut) {
            cut -= 1;
        }
        name = format!("{}_{suffix}", &name[..cut]);
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::Generated;
    use crate::type_map::Fidelity;

    fn col(name: &str, ty: &str, nullable: bool) -> ColumnDef {
        ColumnDef {
            ordinal: 0,
            name: name.into(),
            type_name: ty.into(),
            type_oid: 0,
            nullable,
            default: None,
            generated: Generated::None,
            hidden: false,
            comment: None,
            collation: None,
        }
    }

    fn index(name: &str, cols: &[&str], unique: bool) -> IndexDef {
        IndexDef {
            name: name.into(),
            columns: cols.iter().map(|c| (*c).into()).collect(),
            include: vec![],
            unique,
            primary: false,
            method: "btree".into(),
            predicate: None,
            is_constraint: false,
            definition: String::new(),
            size_bytes: None,
        }
    }

    fn fk() -> ForeignKeyDef {
        ForeignKeyDef {
            name: "orders_customer_fk".into(),
            schema: "public".into(),
            table: "orders".into(),
            columns: vec!["customer_id".into()],
            ref_schema: "public".into(),
            ref_table: "customers".into(),
            ref_columns: vec!["id".into()],
            on_update: "NO ACTION".into(),
            on_delete: "CASCADE".into(),
            definition: String::new(),
        }
    }

    fn setup() -> (Vec<ColumnDef>, SourceShape) {
        let mut hidden = col("rowid", "int8", false);
        hidden.hidden = true;
        let cols = vec![
            col("id", "integer", false),
            col("customer_id", "bigint", true),
            col("placed", "timestamp with time zone", true),
            col("Note", "character varying(20)", true),
            hidden,
        ];
        let mut expr = index("orders_lower_idx", &["lower(\"Note\")"], false);
        expr.definition = "CREATE INDEX …".into();
        let mut partial = index("orders_partial_idx", &["placed"], false);
        partial.predicate = Some("placed IS NOT NULL".into());
        let shape = SourceShape {
            primary_key: vec!["id".into()],
            unique_keys: vec![],
            indexes: vec![
                index("orders_placed_idx", &["placed DESC"], false),
                index("orders_note_key", &["\"Note\""], true),
                expr,
                partial,
            ],
            foreign_keys: vec![fk()],
        };
        (cols, shape)
    }

    #[test]
    fn a_postgres_table_copies_to_sqlite_with_its_key_indexes_and_inline_foreign_keys() {
        let (cols, shape) = setup();
        let columns = map_columns(EngineKind::Postgres, EngineKind::Sqlite, &cols, &[]);
        assert_eq!(columns.len(), 4, "the hidden rowid stays behind");
        assert_eq!(columns[2].target.name, "text");
        let target = load_target(None, "orders", &columns);
        let extras = CopyExtras {
            indexes: true,
            foreign_keys: true,
        };
        let ddl = copy_ddl(
            EngineKind::Sqlite,
            &target,
            &columns,
            CopyMode::Replace,
            &shape,
            extras,
        )
        .unwrap();
        assert_eq!(ddl.setup[0], "DROP TABLE IF EXISTS \"orders\"");
        assert!(
            ddl.setup[1].contains("\"id\" integer NOT NULL")
                && ddl.setup[1].contains("PRIMARY KEY (\"id\")")
                && ddl.setup[1].contains(
                    "FOREIGN KEY (\"customer_id\") REFERENCES \"customers\" (\"id\") ON DELETE CASCADE"
                ),
            "{}",
            ddl.setup[1]
        );
        assert_eq!(
            ddl.finish,
            vec![
                "CREATE INDEX \"orders_placed_idx\" ON \"orders\" (\"placed\" DESC)",
                "CREATE UNIQUE INDEX \"orders_Note_key\" ON \"orders\" (\"Note\")",
            ]
        );
        assert!(ddl.foreign_keys.is_empty());
        assert_eq!(ddl.skipped.len(), 2, "{:?}", ddl.skipped);
    }

    #[test]
    fn foreign_keys_on_servers_come_last_and_overrides_win() {
        let (cols, shape) = setup();
        let over = vec![None, None, None, Some("text".to_owned())];
        let columns = map_columns(EngineKind::Postgres, EngineKind::Cockroach, &cols, &over);
        assert_eq!(columns[3].target.fidelity, Fidelity::Chosen);
        let target = load_target(Some("copy"), "orders", &columns);
        let ddl = copy_ddl(
            EngineKind::Cockroach,
            &target,
            &columns,
            CopyMode::Create,
            &shape,
            CopyExtras {
                indexes: false,
                foreign_keys: true,
            },
        )
        .unwrap();
        assert_eq!(ddl.setup.len(), 1);
        assert!(ddl.setup[0].starts_with("CREATE TABLE \"copy\".\"orders\""));
        assert!(ddl.setup[0].contains("\"Note\" text"));
        assert!(ddl.finish.is_empty());
        assert_eq!(
            ddl.foreign_keys,
            vec![
                "ALTER TABLE \"copy\".\"orders\" ADD CONSTRAINT \"orders_customer_id_fkey\" \
                 FOREIGN KEY (\"customer_id\") REFERENCES \"copy\".\"customers\" (\"id\") ON DELETE CASCADE"
            ]
        );
        assert!(ddl.script().contains(";\n\nALTER TABLE"));
    }

    #[test]
    fn append_changes_nothing_and_a_missing_key_column_is_reported() {
        let (cols, shape) = setup();
        let columns = map_columns(EngineKind::Postgres, EngineKind::Postgres, &cols[1..2], &[]);
        let target = load_target(None, "o", &columns);
        let append = copy_ddl(
            EngineKind::Postgres,
            &target,
            &columns,
            CopyMode::Append,
            &shape,
            CopyExtras::default(),
        )
        .unwrap();
        assert_eq!(append, CopyDdl::default());
        let create = copy_ddl(
            EngineKind::Postgres,
            &target,
            &columns,
            CopyMode::Create,
            &shape,
            CopyExtras::default(),
        )
        .unwrap();
        assert!(!create.setup[0].contains("PRIMARY KEY"));
        assert!(create.skipped[0].contains("primary key"));
    }

    #[test]
    fn names_stay_within_the_identifier_limit_on_a_char_boundary() {
        let long = "é".repeat(40);
        let n = object_name(&long, std::slice::from_ref(&long), "idx");
        assert!(n.len() <= 63 && n.ends_with("_idx"), "{n}");
    }

    #[test]
    fn the_select_lists_the_columns_in_order() {
        let (cols, _) = setup();
        let (from, to) = (EngineKind::Postgres, EngineKind::Sqlite);
        let columns = map_columns(from, to, &cols, &[]);
        assert_eq!(
            select_sql(from, to, "public", "orders", &columns).unwrap(),
            "SELECT \"id\", \"customer_id\", \"placed\", \"Note\" FROM \"public\".\"orders\""
        );
        assert_eq!(
            select_sql(from, to, "", "t", &columns[..1]).unwrap(),
            "SELECT \"id\" FROM \"t\""
        );
        assert_eq!(
            select_from_query(from, to, "SELECT * FROM t;", &columns).unwrap(),
            "SELECT * FROM t;",
            "nothing to convert: the query is left alone"
        );
    }

    #[test]
    fn values_that_would_change_meaning_on_the_other_side_are_converted_as_they_are_read() {
        let cols = |types: &[&str]| -> Vec<CopyColumn> {
            types
                .iter()
                .enumerate()
                .map(|(i, t)| CopyColumn {
                    name: format!("c{i}"),
                    source_type: (*t).into(),
                    target: TargetType {
                        name: "x".into(),
                        fidelity: Fidelity::Exact,
                    },
                    not_null: false,
                })
                .collect()
        };
        // A zoned time written into MySQL's datetime, and PostgreSQL's bit strings.
        let pg = cols(&["timestamp with time zone", "bit(3)", "text"]);
        assert_eq!(
            select_sql(EngineKind::Postgres, EngineKind::MySql, "s", "t", &pg).unwrap(),
            "SELECT \"c0\" AT TIME ZONE 'UTC' AS \"c0\", CAST(\"c1\" AS int8) AS \"c1\", \"c2\" \
             FROM \"s\".\"t\""
        );
        // MySQL prints a timestamp in the session's UTC without saying so, and a bit as a number.
        let my = cols(&["timestamp(6)", "bit(3)", "bit(1)"]);
        assert_eq!(
            select_sql(EngineKind::MariaDb, EngineKind::Postgres, "s", "t", &my).unwrap(),
            "SELECT CONCAT(`c0`, '+00:00') AS `c0`, LPAD(BIN(`c1`), 3, '0') AS `c1`, `c2` \
             FROM `s`.`t`"
        );
        assert_eq!(
            select_from_query(
                EngineKind::MySql,
                EngineKind::Cockroach,
                "SELECT 1; ",
                &my[..1]
            )
            .unwrap(),
            "SELECT CONCAT(`c0`, '+00:00') AS `c0` FROM (SELECT 1\n) AS saveslot_t"
        );
        // Between MySQL and MariaDB nothing needs converting.
        assert_eq!(
            select_sql(EngineKind::MySql, EngineKind::MariaDb, "", "t", &my[..1]).unwrap(),
            "SELECT `c0` FROM `t`"
        );
    }

    #[test]
    fn a_table_copied_into_mysql_is_quoted_its_way_with_keys_it_can_index() {
        let cols = vec![
            col("id", "text", false),
            col("body", "text", true),
            col("seen", "timestamp", true),
        ];
        let shape = SourceShape {
            primary_key: vec!["id".into()],
            unique_keys: vec![],
            indexes: vec![index("t_body_idx", &["body"], false)],
            foreign_keys: vec![ForeignKeyDef {
                columns: vec!["id".into()],
                ..fk()
            }],
        };
        let mut columns = map_columns(EngineKind::MariaDb, EngineKind::MySql, &cols, &[]);
        columns[0].target.name = "longtext".into();
        columns[1].target.name = "longtext".into();
        let target = load_target(Some("shop"), "t", &columns);
        let ddl = copy_ddl(
            EngineKind::MySql,
            &target,
            &columns,
            CopyMode::Create,
            &shape,
            CopyExtras {
                indexes: true,
                foreign_keys: true,
            },
        )
        .unwrap();
        // A TEXT key cannot be indexed whole; a nullable TIMESTAMP must say NULL on MariaDB.
        assert_eq!(
            ddl.setup[0],
            "CREATE TABLE `shop`.`t` (\n  `id` varchar(768) NOT NULL,\n  `body` longtext,\n  \
             `seen` timestamp NULL,\n  PRIMARY KEY (`id`)\n)"
        );
        assert_eq!(
            ddl.finish,
            vec!["CREATE INDEX `t_body_idx` ON `shop`.`t` (`body`(191))"]
        );
        // No constraint name: a replaced table's old constraints still hold theirs.
        assert_eq!(
            ddl.foreign_keys,
            vec![
                "ALTER TABLE `shop`.`t` ADD FOREIGN KEY (`id`) REFERENCES `shop`.`customers` \
                 (`id`) ON DELETE CASCADE"
            ]
        );
    }
}
