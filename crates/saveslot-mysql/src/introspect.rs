//! The object model of one MySQL or MariaDB database (phase 16d), read from `information_schema`
//! in a fixed number of queries whatever the database's size. MySQL's "database" is the model's
//! schema; the server is the model's one database.
//!
//! Every query selects its columns by lower-case alias (MySQL 8 names the catalog's columns in
//! upper case), filters by the schema, and is read in full: a row naming a table the first query
//! did not see (dropped or created while this read ran) is ignored, never an error.

use std::collections::HashMap;

use saveslot_core::{
    CatalogShape, Dialect, IndexKey, MySqlFlavor, default_text, dialect_for_server, event_schedule,
    json_valid_column, normalize_column_type, strip_outer_parens,
};
use saveslot_model::{
    Body, Column, Constraint, ConstraintKind, EventBody, ForeignRef, GeneratedColumn, Index, Level,
    MySqlTableOptions, Object, ObjectId, ObjectKind, RelationStats, RoutineBody, SchemaModel,
    TableBody, TriggerBody, ViewBody,
};

use crate::connect::Connection;
use crate::error::MySqlError;
use crate::exec::Outcome;

const PROBE: &str = include_str!("queries/probe.sql");
const SCHEMAS: &str = include_str!("queries/schemas.sql");
const TABLES: &str = include_str!("queries/tables.sql");
const COLUMNS: &str = include_str!("queries/columns.sql");
const TABLE_COLUMNS: &str = include_str!("queries/table_columns.sql");
const LIST_RELATIONS: &str = include_str!("queries/list_relations.sql");
const TABLE_ESTIMATE: &str = include_str!("queries/table_estimate.sql");
const TABLE_SIZES: &str = include_str!("queries/table_sizes.sql");
const TABLE_PRIMARY_KEY: &str = include_str!("queries/table_primary_key.sql");
const INDEXES: &str = include_str!("queries/indexes.sql");
const INDEXES_WITH_EXPRESSIONS: &str = include_str!("queries/indexes_with_expressions.sql");
const KEY_COLUMNS: &str = include_str!("queries/key_columns.sql");
const CONSTRAINT_KINDS: &str = include_str!("queries/constraint_kinds.sql");
const FOREIGN_RULES: &str = include_str!("queries/foreign_rules.sql");
const CHECKS_MYSQL: &str = include_str!("queries/checks_mysql.sql");
const CHECKS_MARIADB: &str = include_str!("queries/checks_mariadb.sql");
const VIEWS: &str = include_str!("queries/views.sql");
const ROUTINES: &str = include_str!("queries/routines.sql");
const PARAMETERS: &str = include_str!("queries/parameters.sql");
const TRIGGERS: &str = include_str!("queries/triggers.sql");
const EVENTS: &str = include_str!("queries/events.sql");
const REFERENCING_KEYS: &str = include_str!("queries/referencing_keys.sql");
const REFERENCING_RULES: &str = include_str!("queries/referencing_rules.sql");
const VIEW_DEFINITION: &str = include_str!("queries/view_definition.sql");
const ACCOUNTS_MYSQL: &str = include_str!("queries/accounts_mysql.sql");
const ACCOUNTS_MARIADB: &str = include_str!("queries/accounts_mariadb.sql");

type Row = Vec<Option<String>>;

fn text(row: &Row, i: usize) -> Option<&str> {
    row.get(i).and_then(|c| c.as_deref())
}

fn owned(row: &Row, i: usize) -> Option<String> {
    text(row, i).map(str::to_owned)
}

async fn rows(conn: &mut Connection, sql: &str, params: &[&str]) -> Result<Vec<Row>, MySqlError> {
    let values: Vec<Option<String>> = params.iter().map(|p| Some((*p).to_owned())).collect();
    match conn.run(sql, &values, None).await? {
        Outcome::Rows { rows, .. } => Ok(rows),
        Outcome::Done { .. } => Err(MySqlError::Protocol(
            "a catalog query returned no result set".into(),
        )),
    }
}

/// `sql` (a catalog query filtered by `... = $1`, the schema) narrowed to one table, named by `$2`.
fn scope_to_table(sql: &str, table_column: &str) -> String {
    sql.replacen("= $1", &format!("= $1\n  AND {table_column} = $2"), 1)
}

/// A catalog query for the whole schema, or for the one table `only` names (the structure of a
/// single table must not cost a read of the schema's ten thousand).
async fn scoped_rows(
    conn: &mut Connection,
    sql: &str,
    table_column: &str,
    schema: &str,
    only: Option<&str>,
) -> Result<Vec<Row>, MySqlError> {
    match only {
        None => rows(conn, sql, &[schema]).await,
        Some(table) => rows(conn, &scope_to_table(sql, table_column), &[schema, table]).await,
    }
}

/// The databases the user may see: the model's schemas.
pub async fn list_schemas(conn: &mut Connection) -> Result<Vec<String>, MySqlError> {
    Ok(rows(conn, SCHEMAS, &[])
        .await?
        .iter()
        .filter_map(|r| owned(r, 0))
        .collect())
}

/// MySQL 8 caches `information_schema` statistics (the auto-increment counter, row counts) for a
/// day. A model read asks for the current values; MariaDB and MySQL 5.7 have no such variable, and
/// a server that refuses the setting only reports what it has.
pub(crate) async fn fresh_statistics(conn: &mut Connection) -> Result<(), MySqlError> {
    let is_mysql = conn
        .info()
        .mysql
        .as_ref()
        .is_some_and(|m| m.flavor == MySqlFlavor::MySql);
    if !is_mysql {
        return Ok(());
    }
    match conn
        .query("SET SESSION information_schema_stats_expiry = 0")
        .await
    {
        Err(MySqlError::Lost(e)) => Err(MySqlError::Lost(e)),
        _ => Ok(()),
    }
}

/// The tables and views of `schema` (a MySQL database), in name order. A view has no row estimate
/// and no comment worth showing (the server writes `VIEW` there).
pub async fn list_relations(
    conn: &mut Connection,
    schema: &str,
) -> Result<Vec<saveslot_core::RelationInfo>, MySqlError> {
    Ok(rows(conn, LIST_RELATIONS, &[schema])
        .await?
        .iter()
        .filter_map(|r| {
            let name = owned(r, 0)?;
            let view = owned(r, 1)?.contains("VIEW");
            Some(saveslot_core::RelationInfo {
                name,
                kind: if view {
                    saveslot_core::RelationKind::View
                } else {
                    saveslot_core::RelationKind::Table
                },
                parent: None,
                estimated_rows: if view {
                    None
                } else {
                    owned(r, 2)
                        .and_then(|v| v.parse::<i64>().ok())
                        .filter(|n| *n >= 0)
                },
                comment: owned(r, 3).filter(|c| !c.is_empty() && !(view && c == "VIEW")),
                has_row_identity: None,
            })
        })
        .collect())
}

/// The server's estimate of a table's rows (InnoDB's statistics: off by up to a few tenths, and
/// exact for nothing). `None` for a view, which has no row count.
pub async fn estimate_rows(
    conn: &mut Connection,
    schema: &str,
    table: &str,
) -> Result<Option<i64>, MySqlError> {
    Ok(rows(conn, TABLE_ESTIMATE, &[schema, table])
        .await?
        .first()
        .and_then(|r| owned(r, 0))
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|n| *n >= 0))
}

/// The bytes of one table's rows and indexes, as the server estimates them now. A view holds
/// nothing, so all its sizes are unknown.
pub async fn relation_stats(
    conn: &mut Connection,
    schema: &str,
    table: &str,
) -> Result<RelationStats, MySqlError> {
    fresh_statistics(conn).await?;
    let found = rows(conn, TABLE_SIZES, &[schema, table]).await?;
    let bytes = |i| {
        found
            .first()
            .and_then(|r| owned(r, i))
            .and_then(|v| v.parse::<u64>().ok())
    };
    let (table_bytes, index_bytes) = (bytes(0), bytes(1));
    Ok(RelationStats {
        total_bytes: table_bytes
            .zip(index_bytes)
            .map(|(rows, indexes)| rows.saturating_add(indexes)),
        table_bytes,
        index_bytes,
        ranges: None,
    })
}

/// One table's columns for the grid, in order: the column type as the server spells it, whether
/// the column is invisible, its place in the primary key, and whether it refuses NULL. Two
/// join-free queries: a join of `information_schema` tables is slow on MariaDB (16d).
pub async fn table_columns(
    conn: &mut Connection,
    schema: &str,
    table: &str,
) -> Result<Vec<saveslot_core::TableColumn>, MySqlError> {
    let key: Vec<(String, u32)> = rows(conn, TABLE_PRIMARY_KEY, &[schema, table])
        .await?
        .iter()
        .filter_map(|r| Some((owned(r, 0)?, owned(r, 1)?.parse().ok()?)))
        .collect();
    Ok(rows(conn, TABLE_COLUMNS, &[schema, table])
        .await?
        .iter()
        .filter_map(|r| {
            let name = owned(r, 0)?;
            let pk_position = key.iter().find(|(c, _)| *c == name).map(|(_, p)| *p);
            Some(saveslot_core::TableColumn {
                type_name: owned(r, 1)?,
                // MySQL has no type oids; the text is what the value categories use.
                type_oid: 0,
                hidden: owned(r, 3).is_some_and(|e| e.to_ascii_uppercase().contains("INVISIBLE")),
                pk_position,
                not_null: owned(r, 2).as_deref() == Some("NO"),
                name,
            })
        })
        .collect())
}

pub(crate) async fn catalog_shape(conn: &mut Connection) -> Result<CatalogShape, MySqlError> {
    let found = rows(conn, PROBE, &[]).await?;
    Ok(CatalogShape::from_columns(
        found
            .iter()
            .filter_map(|r| Some((text(r, 0)?, text(r, 1)?))),
    ))
}

/// What a server's own flavour decides while mapping.
struct Mapper<'a> {
    flavor: MySqlFlavor,
    dialect: &'a dyn Dialect,
    no_backslash_escapes: bool,
    schema: &'a str,
}

impl Mapper<'_> {
    fn quote(&self, name: &str) -> String {
        self.dialect
            .quote_ident(name)
            .unwrap_or_else(|_| name.to_owned())
    }

    fn qualified(&self, table: &str) -> String {
        format!("{}.{}", self.quote(self.schema), self.quote(table))
    }
}

/// A foreign key of another table that points at the table being described.
pub(crate) struct ReferencingKey {
    pub schema: String,
    pub table: String,
    pub name: String,
    pub columns: Vec<String>,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

pub(crate) async fn referencing_keys(
    conn: &mut Connection,
    schema: &str,
    table: &str,
) -> Result<Vec<ReferencingKey>, MySqlError> {
    let rules = rows(conn, REFERENCING_RULES, &[schema, table]).await?;
    let rule = |from_table: &str, name: &str, i: usize| {
        rules
            .iter()
            .find(|r| text(r, 0) == Some(from_table) && text(r, 1) == Some(name))
            .and_then(|r| owned(r, i))
    };
    let mut keys: Vec<ReferencingKey> = Vec::new();
    for r in &rows(conn, REFERENCING_KEYS, &[schema, table]).await? {
        let (Some(from_table), Some(name)) = (owned(r, 0), owned(r, 1)) else {
            continue;
        };
        let same = |k: &ReferencingKey| k.table == from_table && k.name == name;
        if !keys.last().is_some_and(same) {
            keys.push(ReferencingKey {
                schema: schema.to_owned(),
                on_update: rule(&from_table, &name, 2).unwrap_or_else(|| "NO ACTION".into()),
                on_delete: rule(&from_table, &name, 3).unwrap_or_else(|| "NO ACTION".into()),
                table: from_table,
                name,
                columns: Vec::new(),
                ref_columns: Vec::new(),
            });
        }
        if let Some(key) = keys.last_mut() {
            key.columns.extend(owned(r, 2));
            key.ref_columns.extend(owned(r, 3));
        }
    }
    Ok(keys)
}

pub(crate) async fn view_definition(
    conn: &mut Connection,
    schema: &str,
    view: &str,
) -> Result<Option<String>, MySqlError> {
    Ok(rows(conn, VIEW_DEFINITION, &[schema, view])
        .await?
        .first()
        .and_then(|r| owned(r, 0)))
}

/// One schema's objects up to `level`. `now` (unix seconds) stamps the result.
pub async fn load_schema(
    conn: &mut Connection,
    schema: &str,
    level: Level,
    now: u64,
) -> Result<SchemaModel, MySqlError> {
    load(conn, schema, None, level, now).await
}

/// The structure of one table or view, or `None` when the schema has no such relation.
pub(crate) async fn load_table(
    conn: &mut Connection,
    schema: &str,
    table: &str,
    now: u64,
) -> Result<Option<Object>, MySqlError> {
    let model = load(conn, schema, Some(table), Level::Structure, now).await?;
    Ok(model.objects.into_iter().next())
}

async fn load(
    conn: &mut Connection,
    schema: &str,
    only: Option<&str>,
    level: Level,
    now: u64,
) -> Result<SchemaModel, MySqlError> {
    let info = conn
        .info()
        .mysql
        .clone()
        .ok_or_else(|| MySqlError::Protocol("the session has no MySQL server facts".into()))?;
    let dialect = dialect_for_server(conn.info().engine, &info.sql_mode);
    let mapper = Mapper {
        flavor: info.flavor,
        dialect,
        no_backslash_escapes: info.no_backslash_escapes(),
        schema,
    };
    fresh_statistics(conn).await?;

    let mut model = SchemaModel::new(schema, level);
    model.introspected_at = now;
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for r in &scoped_rows(conn, TABLES, "t.table_name", schema, only).await? {
        let Some(name) = owned(r, 0) else { continue };
        by_name.insert(name.clone(), model.objects.len());
        model
            .objects
            .push(table_object(&mapper, r, &name, level, now));
    }
    if only.is_none() {
        add_code(conn, &mapper, &mut model, level, now).await?;
    }
    if level < Level::Structure {
        return Ok(model);
    }

    let shape = catalog_shape(conn).await?;
    let mut json_columns: Vec<(String, String)> = Vec::new();
    let checks = if shape.check_constraints {
        let sql = if shape.check_levels {
            CHECKS_MARIADB
        } else {
            CHECKS_MYSQL
        };
        let column = if shape.check_levels {
            "table_name"
        } else {
            "tc.table_name"
        };
        scoped_rows(conn, sql, column, schema, only).await?
    } else {
        Vec::new()
    };
    for r in &checks {
        // MariaDB stores JSON as LONGTEXT guarded by `json_valid`: not a constraint of the user's.
        if let (Some(table), Some("Column"), Some(clause)) = (text(r, 0), text(r, 4), text(r, 2))
            && let Some(column) = json_valid_column(clause)
        {
            json_columns.push((table.to_owned(), column));
        }
    }

    for r in &scoped_rows(conn, COLUMNS, "table_name", schema, only).await? {
        let Some(&at) = text(r, 0).and_then(|t| by_name.get(t)) else {
            continue;
        };
        let object = &mut model.objects[at];
        let column = column_of(&mapper, r, &json_columns);
        match &mut object.body {
            Body::Table(t) => t.columns.push(column),
            Body::View(v) => v.columns.push(column),
            _ => {}
        }
    }

    let index_sql = if shape.index_expressions {
        INDEXES_WITH_EXPRESSIONS
    } else {
        INDEXES
    };
    add_indexes(
        &mapper,
        &mut model,
        &by_name,
        &scoped_rows(conn, index_sql, "table_name", schema, only).await?,
    );
    let key_columns = scoped_rows(conn, KEY_COLUMNS, "table_name", schema, only).await?;
    let kinds = scoped_rows(conn, CONSTRAINT_KINDS, "table_name", schema, only).await?;
    let rules = scoped_rows(conn, FOREIGN_RULES, "table_name", schema, only).await?;
    add_keys(
        &mapper,
        &mut model,
        &by_name,
        &join_key_rows(&key_columns, &kinds, &rules),
    );
    add_checks(&mapper, &mut model, &by_name, &checks, &json_columns);
    add_view_options(
        &mut model,
        &by_name,
        &scoped_rows(conn, VIEWS, "table_name", schema, only).await?,
    );
    if level >= Level::Sources && only.is_none() {
        add_sources(conn, &mut model).await?;
    }
    Ok(model)
}

fn table_object(m: &Mapper<'_>, r: &Row, name: &str, level: Level, now: u64) -> Object {
    let table_type = text(r, 1).unwrap_or("BASE TABLE");
    let partitioned = text(r, 8).is_some_and(|o| o.to_ascii_lowercase().contains("partitioned"));
    let kind = match table_type {
        "VIEW" | "SYSTEM VIEW" => ObjectKind::View,
        "SEQUENCE" => ObjectKind::Sequence,
        _ if partitioned => ObjectKind::PartitionedTable,
        _ => ObjectKind::Table,
    };
    let mut o = Object::named(ObjectId::path([m.schema, name]), name, kind, level);
    o.meta.introspected_at = now;
    if level < Level::Structure {
        return o;
    }
    // A view's `table_comment` is the word VIEW, not a comment.
    if kind != ObjectKind::View {
        o.meta.comment = owned(r, 7).filter(|c| !c.is_empty());
    }
    match kind {
        ObjectKind::Table | ObjectKind::PartitionedTable => {
            o.body = Body::Table(TableBody {
                mysql: Some(MySqlTableOptions {
                    engine: owned(r, 2).unwrap_or_default(),
                    row_format: owned(r, 3).unwrap_or_default(),
                    charset: owned(r, 5).unwrap_or_default(),
                    collation: owned(r, 4).unwrap_or_default(),
                    auto_increment: text(r, 6).and_then(|n| n.parse().ok()),
                }),
                ..TableBody::default()
            });
        }
        ObjectKind::View => o.body = Body::View(ViewBody::default()),
        _ => {}
    }
    o
}

fn column_of(m: &Mapper<'_>, r: &Row, json_columns: &[(String, String)]) -> Column {
    let table = text(r, 0).unwrap_or_default();
    let name = owned(r, 1).unwrap_or_default();
    let data_type = text(r, 5).unwrap_or_default();
    let extra = text(r, 8).unwrap_or_default();
    let upper = extra.to_ascii_uppercase();
    let mut type_name = normalize_column_type(m.flavor, text(r, 6).unwrap_or(data_type));
    if m.flavor == MySqlFlavor::MariaDb
        && data_type.eq_ignore_ascii_case("longtext")
        && json_columns.iter().any(|(t, c)| t == table && *c == name)
    {
        type_name = "json".into();
    }
    let generated =
        (upper.contains("GENERATED") && !upper.contains("DEFAULT_GENERATED")).then(|| {
            GeneratedColumn {
                expr: owned(r, 9).unwrap_or_default(),
                stored: upper.contains("STORED") || upper.contains("PERSISTENT"),
            }
        });
    Column {
        ordinal: text(r, 2).and_then(|n| n.parse().ok()).unwrap_or(0),
        name,
        nullable: text(r, 4).is_some_and(|v| v.eq_ignore_ascii_case("YES")),
        default: if generated.is_some() {
            None
        } else {
            default_text(
                m.flavor,
                data_type,
                text(r, 3),
                extra,
                m.no_backslash_escapes,
            )
        },
        identity: None,
        generated,
        hidden: false,
        invisible: upper.contains("INVISIBLE"),
        unsigned: type_name.to_ascii_lowercase().contains("unsigned"),
        auto_increment: upper.contains("AUTO_INCREMENT"),
        on_update: on_update_of(extra),
        collation: owned(r, 7),
        comment: owned(r, 10).filter(|c| !c.is_empty()),
        type_name,
    }
}

/// The expression of `ON UPDATE …` in a column's `EXTRA` (`on update CURRENT_TIMESTAMP(3)`).
fn on_update_of(extra: &str) -> Option<String> {
    let lower = extra.to_ascii_lowercase();
    let at = lower.find("on update ")?;
    let rest = extra.get(at + "on update ".len()..)?.trim();
    (!rest.is_empty()).then(|| rest.to_owned())
}

/// The rows of one index in order, keyed by `(table, index)`.
fn add_indexes(
    m: &Mapper<'_>,
    model: &mut SchemaModel,
    by_name: &HashMap<String, usize>,
    rows: &[Row],
) {
    let mut built: Vec<(usize, Index, bool)> = Vec::new();
    let mut at: HashMap<(usize, String), usize> = HashMap::new();
    for r in rows {
        let (Some(table), Some(name)) = (text(r, 0), owned(r, 1)) else {
            continue;
        };
        let Some(&object) = by_name.get(table) else {
            continue;
        };
        let method = text(r, 7).unwrap_or("BTREE").to_ascii_uppercase();
        let slot = *at.entry((object, name.clone())).or_insert_with(|| {
            built.push((
                object,
                Index {
                    primary: name == "PRIMARY",
                    unique: text(r, 2) == Some("0"),
                    method: method.clone(),
                    name: name.clone(),
                    keys: Vec::new(),
                    include: Vec::new(),
                    predicate: None,
                    nulls_not_distinct: false,
                    hash_buckets: None,
                    definition: String::new(),
                },
                false,
            ));
            built.len() - 1
        });
        // A prefix length counts only on a B-tree key: the catalog fills it with a size for
        // spatial keys.
        let prefix = (method == "BTREE" || method == "HASH")
            .then(|| text(r, 6).filter(|p| !p.is_empty()))
            .flatten();
        let expr = match (text(r, 4), text(r, 8)) {
            (Some(column), _) => match prefix {
                Some(n) => format!("{}({n})", m.quote(column)),
                None => m.quote(column),
            },
            (None, Some(expression)) => expression.to_owned(),
            (None, None) => continue,
        };
        built[slot].1.keys.push(IndexKey {
            expr,
            descending: text(r, 5) == Some("D"),
            ..IndexKey::default()
        });
    }
    for (object, mut index, _) in built {
        let table = model.objects[object].meta.name.clone();
        index.definition = index_definition(m, &table, &index);
        if let Body::Table(t) = &mut model.objects[object].body {
            t.indexes.push(index);
        }
    }
}

fn key_list(keys: &[IndexKey]) -> String {
    keys.iter()
        .map(|k| {
            if k.descending {
                format!("{} DESC", k.expr)
            } else {
                k.expr.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn index_definition(m: &Mapper<'_>, table: &str, index: &Index) -> String {
    if index.primary {
        return format!("PRIMARY KEY ({})", key_list(&index.keys));
    }
    let kind = match index.method.as_str() {
        "FULLTEXT" => "FULLTEXT ",
        "SPATIAL" | "RTREE" => "SPATIAL ",
        _ if index.unique => "UNIQUE ",
        _ => "",
    };
    let using = if index.method == "HASH" {
        " USING HASH"
    } else {
        ""
    };
    format!(
        "CREATE {kind}INDEX {} ON {} ({}){using}",
        m.quote(&index.name),
        m.qualified(table),
        key_list(&index.keys)
    )
}

/// The rows `add_keys` reads, put together from the three catalog reads: for each key column, the
/// key's kind (`PRIMARY KEY`, `UNIQUE`, `FOREIGN KEY`) and, for a foreign key, its rules. A key
/// whose kind was not read (it was dropped between the reads) is left out.
///
/// Columns: table, name, kind, column, ordinal, referenced schema, table and column, update rule,
/// delete rule, match option.
fn join_key_rows(columns: &[Row], kinds: &[Row], rules: &[Row]) -> Vec<Row> {
    let by_key = |rows: &'_ [Row]| -> HashMap<(String, String), usize> {
        rows.iter()
            .enumerate()
            .filter_map(|(at, r)| Some(((owned(r, 0)?, owned(r, 1)?), at)))
            .collect()
    };
    let (kind_at, rule_at) = (by_key(kinds), by_key(rules));
    columns
        .iter()
        .filter_map(|r| {
            let key = (owned(r, 0)?, owned(r, 1)?);
            let kind = kind_at.get(&key).and_then(|&at| kinds[at].get(2))?;
            let rule = rule_at.get(&key).map(|&at| &rules[at]);
            let from_rule = |i: usize| rule.and_then(|r| r.get(i)).cloned().flatten();
            Some(vec![
                r.first().cloned().flatten(),
                r.get(1).cloned().flatten(),
                kind.clone(),
                r.get(2).cloned().flatten(),
                r.get(3).cloned().flatten(),
                r.get(4).cloned().flatten(),
                r.get(5).cloned().flatten(),
                r.get(6).cloned().flatten(),
                from_rule(2),
                from_rule(3),
                from_rule(4),
            ])
        })
        .collect()
}

/// Primary, unique and foreign keys: one row per key column, grouped by constraint.
fn add_keys(
    m: &Mapper<'_>,
    model: &mut SchemaModel,
    by_name: &HashMap<String, usize>,
    rows: &[Row],
) {
    struct Pending {
        object: usize,
        constraint: Constraint,
        referenced: Vec<String>,
    }
    let mut pending: Vec<Pending> = Vec::new();
    let mut at: HashMap<(usize, String), usize> = HashMap::new();
    for r in rows {
        let (Some(table), Some(name), Some(kind)) = (text(r, 0), owned(r, 1), text(r, 2)) else {
            continue;
        };
        let Some(&object) = by_name.get(table) else {
            continue;
        };
        let kind = match kind {
            "PRIMARY KEY" => ConstraintKind::PrimaryKey,
            "UNIQUE" => ConstraintKind::Unique,
            "FOREIGN KEY" => ConstraintKind::ForeignKey,
            _ => continue,
        };
        let slot = *at.entry((object, name.clone())).or_insert_with(|| {
            let foreign = (kind == ConstraintKind::ForeignKey).then(|| ForeignRef {
                schema: owned(r, 5).unwrap_or_else(|| m.schema.to_owned()),
                table: owned(r, 6).unwrap_or_default(),
                columns: Vec::new(),
                on_update: owned(r, 8).unwrap_or_else(|| "NO ACTION".into()),
                on_delete: owned(r, 9).unwrap_or_else(|| "NO ACTION".into()),
                match_full: text(r, 10).is_some_and(|v| v.eq_ignore_ascii_case("FULL")),
            });
            pending.push(Pending {
                object,
                constraint: Constraint {
                    name,
                    kind,
                    columns: Vec::new(),
                    definition: String::new(),
                    foreign,
                    deferrable: false,
                    initially_deferred: false,
                    validated: true,
                    check_expr: None,
                },
                referenced: Vec::new(),
            });
            pending.len() - 1
        });
        let p = &mut pending[slot];
        if let Some(column) = owned(r, 3) {
            p.constraint.columns.push(column);
        }
        if let Some(column) = owned(r, 7) {
            p.referenced.push(column);
        }
    }
    for mut p in pending {
        let list = |names: &[String]| {
            names
                .iter()
                .map(|n| m.quote(n))
                .collect::<Vec<_>>()
                .join(", ")
        };
        if let Some(f) = &mut p.constraint.foreign {
            f.columns = p.referenced;
        }
        p.constraint.definition = match (&p.constraint.kind, &p.constraint.foreign) {
            (ConstraintKind::PrimaryKey, _) => {
                format!("PRIMARY KEY ({})", list(&p.constraint.columns))
            }
            (ConstraintKind::ForeignKey, Some(f)) => format!(
                "FOREIGN KEY ({}) REFERENCES {}.{} ({}) ON UPDATE {} ON DELETE {}",
                list(&p.constraint.columns),
                m.quote(&f.schema),
                m.quote(&f.table),
                list(&f.columns),
                f.on_update,
                f.on_delete
            ),
            _ => format!("UNIQUE ({})", list(&p.constraint.columns)),
        };
        if let Body::Table(t) = &mut model.objects[p.object].body {
            t.constraints.push(p.constraint);
        }
    }
}

fn add_checks(
    _m: &Mapper<'_>,
    model: &mut SchemaModel,
    by_name: &HashMap<String, usize>,
    rows: &[Row],
    json_columns: &[(String, String)],
) {
    for r in rows {
        let (Some(table), Some(name), Some(clause)) = (text(r, 0), owned(r, 1), text(r, 2)) else {
            continue;
        };
        let Some(&object) = by_name.get(table) else {
            continue;
        };
        if text(r, 4) == Some("Column")
            && json_valid_column(clause)
                .is_some_and(|c| json_columns.iter().any(|(t, jc)| t == table && *jc == c))
        {
            continue;
        }
        let expr = strip_outer_parens(clause).to_owned();
        if let Body::Table(t) = &mut model.objects[object].body {
            t.constraints.push(Constraint {
                name,
                kind: ConstraintKind::Check,
                columns: Vec::new(),
                definition: format!("CHECK ({expr})"),
                foreign: None,
                deferrable: false,
                initially_deferred: false,
                validated: text(r, 3).is_none_or(|e| !e.eq_ignore_ascii_case("NO")),
                check_expr: Some(expr),
            });
        }
    }
}

fn add_view_options(model: &mut SchemaModel, by_name: &HashMap<String, usize>, rows: &[Row]) {
    for r in rows {
        let Some(&at) = text(r, 0).and_then(|t| by_name.get(t)) else {
            continue;
        };
        let object = &mut model.objects[at];
        if let Body::View(v) = &mut object.body {
            v.check_option = match text(r, 1).map(str::to_ascii_uppercase).as_deref() {
                Some("CASCADED") => Some("cascaded".into()),
                Some("LOCAL") => Some("local".into()),
                _ => None,
            };
            object.meta.owner = owned(r, 2);
        }
    }
}

fn code_object(
    m: &Mapper<'_>,
    kind: ObjectKind,
    name: &str,
    level: Level,
    now: u64,
    definer: Option<String>,
    body: Body,
) -> Object {
    // A routine, trigger or event has its own namespace: a table may share its name, so the id
    // names the kind.
    let noun = kind.label();
    let mut o = Object::named(ObjectId::path([m.schema, noun, name]), name, kind, level);
    o.meta.introspected_at = now;
    if level >= Level::Structure {
        o.meta.owner = definer;
        o.body = body;
    }
    o
}

/// One routine argument, as `information_schema.parameters` lists it.
struct Param {
    mode: Option<String>,
    name: Option<String>,
    type_name: String,
}

/// Routines, triggers and events: their names at every level, their details from `Structure`.
async fn add_code(
    conn: &mut Connection,
    m: &Mapper<'_>,
    model: &mut SchemaModel,
    level: Level,
    now: u64,
) -> Result<(), MySqlError> {
    let detailed = level >= Level::Structure;
    let mut params: HashMap<(String, String), Vec<Param>> = HashMap::new();
    if detailed {
        for r in &rows(conn, PARAMETERS, &[m.schema]).await? {
            let (Some(name), Some(kind), Some(type_name)) = (owned(r, 0), owned(r, 1), owned(r, 5))
            else {
                continue;
            };
            params
                .entry((kind.to_ascii_uppercase(), name))
                .or_default()
                .push(Param {
                    mode: owned(r, 3).map(|v| v.to_ascii_uppercase()),
                    name: owned(r, 4),
                    type_name: normalize_column_type(m.flavor, &type_name),
                });
        }
    }
    for r in &rows(conn, ROUTINES, &[m.schema]).await? {
        let (Some(name), Some(kind)) = (owned(r, 0), text(r, 1).map(str::to_ascii_uppercase))
        else {
            continue;
        };
        let function = kind == "FUNCTION";
        let list = params.remove(&(kind, name.clone())).unwrap_or_default();
        let arguments = list
            .iter()
            .map(|p| {
                let mut parts: Vec<&str> = Vec::new();
                if !function {
                    parts.push(p.mode.as_deref().unwrap_or("IN"));
                }
                parts.extend(p.name.as_deref());
                parts.push(&p.type_name);
                parts.join(" ")
            })
            .collect::<Vec<_>>()
            .join(", ");
        // What tells routines apart: the input types (MySQL has no overloading, but the model's
        // key is shared with the engines that do).
        let argument_types = list
            .iter()
            .filter(|p| !matches!(p.mode.as_deref(), Some("OUT")))
            .map(|p| p.type_name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let body = Body::Routine(RoutineBody {
            arguments: format!("({arguments})"),
            argument_types,
            returns: function
                .then(|| owned(r, 2).map(|t| normalize_column_type(m.flavor, &t)))
                .flatten(),
            language: owned(r, 3),
            source: None,
        });
        let kind = if function {
            ObjectKind::Function
        } else {
            ObjectKind::Procedure
        };
        let mut o = code_object(m, kind, &name, level, now, owned(r, 5), body);
        if detailed {
            o.meta.comment = owned(r, 4).filter(|c| !c.is_empty());
        }
        model.objects.push(o);
    }
    for r in &rows(conn, TRIGGERS, &[m.schema]).await? {
        let (Some(name), Some(table)) = (owned(r, 0), owned(r, 2)) else {
            continue;
        };
        let body = Body::Trigger(TriggerBody {
            table: (m.schema.to_owned(), table),
            timing: owned(r, 3).unwrap_or_default(),
            events: owned(r, 1).into_iter().collect(),
            enabled: true,
            definition: None,
        });
        model.objects.push(code_object(
            m,
            ObjectKind::Trigger,
            &name,
            level,
            now,
            owned(r, 4),
            body,
        ));
    }
    for r in &rows(conn, EVENTS, &[m.schema]).await? {
        let Some(name) = owned(r, 0) else { continue };
        let body = Body::Event(EventBody {
            schedule: event_schedule(
                text(r, 2).unwrap_or_default(),
                text(r, 3),
                text(r, 4),
                text(r, 5),
                text(r, 6),
                text(r, 7),
            ),
            status: owned(r, 8).unwrap_or_default(),
            definer: owned(r, 1).unwrap_or_default(),
            source: None,
        });
        let mut o = code_object(m, ObjectKind::Event, &name, level, now, owned(r, 1), body);
        if detailed {
            o.meta.comment = owned(r, 9).filter(|c| !c.is_empty());
        }
        model.objects.push(o);
    }
    Ok(())
}

/// What a `SHOW CREATE` statement reads, and which result column holds the text.
fn show_create_target(kind: ObjectKind) -> Option<(&'static str, usize)> {
    match kind {
        ObjectKind::View => Some(("VIEW", 1)),
        ObjectKind::Function => Some(("FUNCTION", 2)),
        ObjectKind::Procedure => Some(("PROCEDURE", 2)),
        ObjectKind::Trigger => Some(("TRIGGER", 2)),
        ObjectKind::Event => Some(("EVENT", 3)),
        _ => None,
    }
}

/// Server errors that mean "no text for you" and not "the read failed": the object was dropped
/// meanwhile, or this user may not see its definition.
const NO_SOURCE_CODES: [u16; 9] = [1044, 1142, 1143, 1146, 1227, 1305, 1347, 1360, 1370];

async fn show_create(
    conn: &mut Connection,
    dialect: &dyn Dialect,
    noun: &str,
    schema: &str,
    name: &str,
    column: usize,
) -> Result<Option<String>, MySqlError> {
    let (Ok(schema), Ok(name)) = (dialect.quote_ident(schema), dialect.quote_ident(name)) else {
        return Ok(None);
    };
    match conn
        .run(&format!("SHOW CREATE {noun} {schema}.{name}"), &[], None)
        .await
    {
        Ok(Outcome::Rows { rows, .. }) => Ok(rows.first().and_then(|r| owned(r, column))),
        Ok(Outcome::Done { .. }) => Ok(None),
        Err(MySqlError::Server { code, .. }) if NO_SOURCE_CODES.contains(&code) => Ok(None),
        // The event scheduler's "unknown event" has its own number.
        Err(MySqlError::Server { code: 1539, .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn dialect_of(conn: &Connection) -> Result<&'static dyn Dialect, MySqlError> {
    let info = conn
        .info()
        .mysql
        .as_ref()
        .ok_or_else(|| MySqlError::Protocol("the session has no MySQL server facts".into()))?;
    Ok(dialect_for_server(conn.info().engine, &info.sql_mode))
}

/// The statement text of every view, routine, trigger and event: one `SHOW CREATE` each, so the
/// pipeline reads this level only for schemas small enough to afford it.
async fn add_sources(conn: &mut Connection, model: &mut SchemaModel) -> Result<(), MySqlError> {
    let dialect = dialect_of(conn)?;
    for at in 0..model.objects.len() {
        let Some((noun, column)) = show_create_target(model.objects[at].meta.kind) else {
            continue;
        };
        let name = model.objects[at].meta.name.clone();
        let text = show_create(conn, dialect, noun, &model.name.clone(), &name, column).await?;
        match &mut model.objects[at].body {
            Body::View(v) => v.definition = text,
            Body::Routine(r) => r.source = text,
            Body::Trigger(t) => t.definition = text,
            Body::Event(e) => e.source = text,
            _ => {}
        }
    }
    Ok(())
}

/// The source text of one object of `schema`, read now: `path` is the model's object id. A table
/// or view is `[schema, name]`; routines, triggers and events carry their kind between
/// (`[schema, "function", name]`). `None` when the object is gone or its text is not visible.
pub async fn object_source(
    conn: &mut Connection,
    schema: &str,
    path: &[String],
) -> Result<Option<String>, MySqlError> {
    let (noun, column, name) = match path {
        // `SHOW CREATE TABLE` answers for a view too, with its `CREATE VIEW` text in the same column.
        [s, name] if s == schema => ("TABLE", 1, name),
        [s, kind, name] if s == schema => match kind.as_str() {
            "function" => ("FUNCTION", 2, name),
            "procedure" => ("PROCEDURE", 2, name),
            "trigger" => ("TRIGGER", 2, name),
            "event" => ("EVENT", 3, name),
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    let dialect = dialect_of(conn)?;
    show_create(conn, dialect, noun, schema, name, column).await
}

/// An account or role of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub user: String,
    pub host: String,
    pub locked: bool,
    pub role: bool,
}

/// The server's accounts, or why they are not listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accounts {
    Listed(Vec<Account>),
    /// The session may not read the account tables: a note to show, never an error.
    Skipped(String),
}

pub async fn list_accounts(conn: &mut Connection) -> Result<Accounts, MySqlError> {
    let sql = match conn.info().mysql.as_ref().map(|m| m.flavor) {
        Some(MySqlFlavor::MariaDb) => ACCOUNTS_MARIADB,
        _ => ACCOUNTS_MYSQL,
    };
    match rows(conn, sql, &[]).await {
        Ok(found) => Ok(Accounts::Listed(
            found
                .iter()
                .filter_map(|r| {
                    Some(Account {
                        user: owned(r, 0)?,
                        host: owned(r, 1)?,
                        locked: text(r, 2) == Some("Y"),
                        role: text(r, 3) == Some("Y"),
                    })
                })
                .collect(),
        )),
        Err(MySqlError::Server { code, message, .. }) => Ok(Accounts::Skipped(format!(
            "accounts are not listed: this user cannot read the server's account tables (MySQL error {code}: {message})"
        ))),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    fn row(cells: &[&str]) -> Row {
        cells.iter().map(|c| Some((*c).to_owned())).collect()
    }

    #[test]
    fn key_rows_join_a_columns_kind_and_rules_by_table_and_constraint() {
        let columns = vec![
            row(&["child", "PRIMARY", "id", "1", "", "", ""]),
            row(&["child", "fk", "parent_id", "1", "db", "parent", "id"]),
            row(&["child", "fk", "other_id", "2", "db", "parent", "other"]),
            // A key the kinds query did not list (dropped between the reads) has no kind: left out.
            row(&["child", "gone", "x", "1", "", "", ""]),
        ];
        let kinds = vec![
            row(&["child", "PRIMARY", "PRIMARY KEY"]),
            row(&["child", "fk", "FOREIGN KEY"]),
        ];
        let rules = vec![row(&["child", "fk", "RESTRICT", "CASCADE", "NONE"])];
        let joined = join_key_rows(&columns, &kinds, &rules);
        assert_eq!(joined.len(), 3);
        assert_eq!(text(&joined[0], 2), Some("PRIMARY KEY"));
        assert_eq!(
            text(&joined[0], 8),
            None,
            "a primary key has no referential rules"
        );
        assert_eq!(text(&joined[1], 3), Some("parent_id"));
        assert_eq!(text(&joined[1], 7), Some("id"));
        assert_eq!(
            (
                text(&joined[1], 8),
                text(&joined[1], 9),
                text(&joined[1], 10)
            ),
            (Some("RESTRICT"), Some("CASCADE"), Some("NONE"))
        );
        assert_eq!(
            text(&joined[2], 4),
            Some("2"),
            "the key's second column keeps its position"
        );
        assert_eq!(text(&joined[2], 7), Some("other"));
    }

    #[test]
    fn every_scoped_query_binds_the_table_and_keeps_its_ordering() {
        for (sql, column) in [
            (TABLES, "t.table_name"),
            (COLUMNS, "table_name"),
            (INDEXES, "table_name"),
            (INDEXES_WITH_EXPRESSIONS, "table_name"),
            (KEY_COLUMNS, "table_name"),
            (CONSTRAINT_KINDS, "table_name"),
            (FOREIGN_RULES, "table_name"),
            (CHECKS_MYSQL, "tc.table_name"),
            (CHECKS_MARIADB, "table_name"),
            (VIEWS, "table_name"),
        ] {
            let scoped = scope_to_table(sql, column);
            assert!(scoped.contains(&format!("AND {column} = $2")), "{scoped}");
            assert_eq!(scoped.matches("$1").count(), 1, "the schema is bound once");
            // MySQL 8 reads these from its data dictionary; its check query is the one join left.
            assert!(
                sql == CHECKS_MYSQL
                    || !scoped
                        .lines()
                        .filter(|l| !l.trim_start().starts_with("--"))
                        // A fixed list of collations, not one read per table.
                        .filter(|l| !l.contains("collation_character_set_applicability"))
                        .any(|l| l.to_lowercase().contains("join")),
                "information_schema tables are never joined: MariaDB re-reads every table of the schema for each row"
            );
            assert_eq!(scoped.matches("$2").count(), 1, "the table is bound once");
            let before_order = scoped.split("ORDER BY").next().unwrap_or_default();
            assert!(
                before_order.contains("$2"),
                "the filter is in the WHERE, not after"
            );
        }
    }
}
