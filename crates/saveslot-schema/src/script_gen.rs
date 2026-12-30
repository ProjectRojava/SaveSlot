//! The SQL generator (Phase 14l, SC-5, IO-9): the DDL of a selection of a schema's objects in
//! dependency order, split around the data when rows are to be included. The statements come from
//! the same diff and generators as every other change, against an empty schema. Pure: no I/O.

use std::collections::BTreeSet;

use saveslot_core::{Capabilities, EngineKind, SchemaStatement, dialect_for};
use saveslot_model::{
    Body, ConstraintKind, DatabaseModel, Object, ObjectKind, SchemaModel, TableBody,
};

use crate::diff::{DiffOptions, Side, attached_to, diff};
use crate::{DdlError, DdlOptions, script};

/// Which of a schema's objects, by kind and name. What hangs on a selected table (indexes,
/// constraints, triggers, rules, policies, owned sequences and partitions) comes with it.
pub type Selection = BTreeSet<(ObjectKind, String)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DataStyle {
    #[default]
    None,
    Insert,
    /// `COPY … FROM stdin`, which `psql` runs.
    Copy,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct GenerateOptions {
    /// Drop the selected objects first.
    pub drops: bool,
    pub if_not_exists: bool,
    pub owners: bool,
    pub grants: bool,
    pub comments: bool,
    pub data: DataStyle,
}

/// A table whose rows go into the script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataTable {
    pub name: String,
    /// The columns to read and write: generated ones are computed again.
    pub columns: Vec<String>,
    /// An `ALWAYS` identity column takes a value only with `OVERRIDING SYSTEM VALUE`.
    pub overriding: bool,
}

#[derive(Debug, Clone, Default)]
pub struct GeneratedScript {
    /// What runs before the rows: everything when there is no data.
    pub before: Vec<SchemaStatement>,
    pub tables: Vec<DataTable>,
    /// Foreign keys, views, triggers and the like, and sequence positions.
    pub after: Vec<SchemaStatement>,
}

/// Whether `engine`'s scripts have a schema of this name already on an empty database.
fn built_in(engine: EngineKind, schema: &str) -> bool {
    match engine {
        EngineKind::Sqlite | EngineKind::DuckDb => schema == "main",
        _ => schema == "public",
    }
}

fn is_table(kind: ObjectKind) -> bool {
    matches!(kind, ObjectKind::Table | ObjectKind::PartitionedTable)
}

fn parent_of(o: &Object) -> Option<&str> {
    match &o.body {
        Body::Table(t) => t
            .partition
            .as_ref()
            .and_then(|p| p.parent.as_ref())
            .map(|(_, name)| name.as_str()),
        _ => None,
    }
}

/// The schema cut down to `selection`; `None` keeps all of it.
fn selected(schema: &SchemaModel, selection: Option<&Selection>) -> SchemaModel {
    let mut out = schema.clone();
    let Some(selection) = selection else {
        return out;
    };
    let mut tables: BTreeSet<String> = selection
        .iter()
        .filter(|(kind, _)| {
            is_table(*kind) || matches!(kind, ObjectKind::View | ObjectKind::MaterializedView)
        })
        .map(|(_, name)| name.clone())
        .collect();
    // Partitions of partitions.
    loop {
        let more: Vec<String> = schema
            .objects
            .iter()
            .filter(|o| !tables.contains(&o.meta.name))
            .filter(|o| parent_of(o).is_some_and(|p| tables.contains(p)))
            .map(|o| o.meta.name.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        tables.extend(more);
    }
    out.objects.retain(|o| {
        selection.contains(&(o.meta.kind, o.meta.name.clone()))
            || parent_of(o).is_some_and(|p| tables.contains(p))
            || attached_to(o).is_some_and(|t| tables.contains(t))
            || matches!(&o.body, Body::Sequence(q)
                if q.owned_by.as_ref().is_some_and(|(_, t, _)| tables.contains(t)))
    });
    out
}

fn without_comments(schema: &mut SchemaModel) {
    for o in &mut schema.objects {
        o.meta.comment = None;
        match &mut o.body {
            Body::Table(t) => t.columns.iter_mut().for_each(|c| c.comment = None),
            Body::View(v) => v.columns.iter_mut().for_each(|c| c.comment = None),
            _ => {}
        }
    }
}

/// What can be in place while rows are loaded: no foreign keys to order the tables by, nothing
/// that fires or filters, and no view to fill before its rows are there.
fn before_data(schema: &SchemaModel, engine: EngineKind) -> SchemaModel {
    let mut out = schema.clone();
    let server = engine != EngineKind::Sqlite;
    out.objects.retain(|o| {
        !matches!(
            o.meta.kind,
            ObjectKind::View
                | ObjectKind::MaterializedView
                | ObjectKind::Trigger
                | ObjectKind::Rule
                | ObjectKind::Policy
        )
    });
    // SQLite declares a foreign key with its table; the script switches the checks off instead.
    if server {
        for o in &mut out.objects {
            if let Body::Table(t) = &mut o.body {
                t.constraints
                    .retain(|c| c.kind != ConstraintKind::ForeignKey);
                t.row_security = false;
                t.force_row_security = false;
            }
        }
    }
    out
}

/// CockroachDB checks a routine's body as it creates it, so a routine comes after the tables,
/// unless a table's own definition calls it.
fn late_routine(engine: EngineKind, schema: &SchemaModel, o: &Object) -> bool {
    if engine != EngineKind::Cockroach
        || !matches!(o.meta.kind, ObjectKind::Function | ObjectKind::Procedure)
    {
        return false;
    }
    let call = format!("{}(", o.meta.name);
    let calls = |text: &str| text.contains(&call);
    !schema.objects.iter().any(|t| match &t.body {
        Body::Table(t) => {
            t.columns.iter().any(|c| {
                c.default.as_deref().is_some_and(calls)
                    || c.generated.as_ref().is_some_and(|g| calls(&g.expr))
            }) || t.constraints.iter().any(|c| calls(&c.definition))
        }
        _ => false,
    })
}

fn statements(
    engine: EngineKind,
    database: &str,
    left: Option<SchemaModel>,
    right: Option<SchemaModel>,
    options: &DdlOptions,
) -> Result<Vec<SchemaStatement>, DdlError> {
    let model = |schema: Option<SchemaModel>| DatabaseModel {
        name: database.to_owned(),
        schemas: schema.into_iter().collect(),
        shared: Vec::new(),
    };
    let (left, right) = (model(left), model(right));
    let side = |model| Side { model, engine };
    let compare = DiffOptions {
        ignore_owners: !options.owners,
        ignore_grants: !options.grants,
        ..DiffOptions::default()
    };
    let changes = diff(side(&left), side(&right), &compare)?;
    script(&changes, side(&left), side(&right), options)
}

/// The tables, each after the ones its foreign keys point at (where no cycle forbids it), so a
/// script also loads where the checks are on.
fn parents_first(schema: &SchemaModel) -> Vec<&Object> {
    let mut left: Vec<&Object> = schema.objects.iter().collect();
    let mut out = Vec::with_capacity(left.len());
    while !left.is_empty() {
        let waits = |o: &Object| match &o.body {
            Body::Table(t) => t.constraints.iter().any(|c| {
                c.foreign.as_ref().is_some_and(|f| {
                    f.table != o.meta.name && left.iter().any(|p| p.meta.name == f.table)
                })
            }),
            _ => false,
        };
        // In a cycle every table waits; the first goes anyway.
        let next = left.iter().position(|o| !waits(o)).unwrap_or(0);
        out.push(left.remove(next));
    }
    out
}

fn data_tables(schema: &SchemaModel) -> Vec<DataTable> {
    parents_first(schema)
        .into_iter()
        // A partition's rows are read, and written, through its parent.
        .filter(|o| is_table(o.meta.kind) && parent_of(o).is_none())
        .filter_map(|o| {
            let Body::Table(t) = &o.body else {
                return None;
            };
            let columns: Vec<_> = t
                .columns
                .iter()
                .filter(|c| !c.hidden && c.generated.is_none())
                .collect();
            Some(DataTable {
                name: o.meta.name.clone(),
                overriding: columns
                    .iter()
                    .any(|c| c.identity.as_ref().is_some_and(|i| i.always)),
                columns: columns.iter().map(|c| c.name.clone()).collect(),
            })
        })
        .filter(|t| !t.columns.is_empty())
        .collect()
}

/// Moves the sequence behind each serial or identity column past the rows just loaded.
fn sequence_positions(
    engine: EngineKind,
    schema: &str,
    tables: &[DataTable],
    model: &SchemaModel,
) -> Result<Vec<SchemaStatement>, DdlError> {
    if !engine
        .capabilities()
        .contains(Capabilities::IDENTITY_COLUMNS)
    {
        return Ok(Vec::new());
    }
    let dialect = dialect_for(engine);
    let quote = |n: &str| {
        dialect
            .quote_ident(n)
            .map_err(|e| DdlError::Name(e.to_string()))
    };
    let mut out = Vec::new();
    for table in tables {
        let body: Option<&TableBody> = model.objects.iter().find_map(|o| match &o.body {
            Body::Table(t) if o.meta.name == table.name => Some(t),
            _ => None,
        });
        let qualified = format!("{}.{}", quote(schema)?, quote(&table.name)?);
        for column in body.into_iter().flat_map(|t| &t.columns) {
            let serial = column.identity.is_some()
                || column
                    .default
                    .as_deref()
                    .is_some_and(|d| d.starts_with("nextval("));
            if !serial {
                continue;
            }
            let name = quote(&column.name)?;
            let literal = |s: &str| format!("'{}'", s.replace('\'', "''"));
            out.push(SchemaStatement::new(
                format!(
                    "SELECT setval(pg_get_serial_sequence({}, {}), COALESCE(max({name}), 1), \
                     max({name}) IS NOT NULL) FROM {qualified}",
                    literal(&qualified),
                    literal(&column.name),
                ),
                format!("{schema}.{}", table.name),
            ));
        }
    }
    Ok(out)
}

/// The script for `selection` (all when `None`) of `schema`, read at
/// [`saveslot_model::Level::Sources`].
pub fn generate(
    engine: EngineKind,
    database: &str,
    schema: &SchemaModel,
    selection: Option<&Selection>,
    options: &GenerateOptions,
) -> Result<GeneratedScript, DdlError> {
    let mut wanted = selected(schema, selection);
    // Extensions belong to the database; only a whole schema brings them.
    if selection.is_some() {
        wanted
            .objects
            .retain(|o| o.meta.kind != ObjectKind::Extension);
    }
    if !options.comments {
        without_comments(&mut wanted);
    }
    let empty = built_in(engine, &wanted.name).then(|| {
        let mut empty = wanted.clone();
        empty.objects.clear();
        empty.dependencies.clear();
        // Privileges granted on it are not on a new one.
        empty.grants.clear();
        empty
    });
    let ddl = DdlOptions {
        owners: options.owners,
        grants: options.grants,
        if_not_exists: options.if_not_exists,
        ..DdlOptions::default()
    };
    let late = |o: &Object| late_routine(engine, &wanted, o);
    let mut before = Vec::new();
    if options.drops {
        let view =
            |o: &Object| matches!(o.meta.kind, ObjectKind::View | ObjectKind::MaterializedView);
        let drop = DdlOptions {
            if_exists: true,
            cascade: engine.capabilities().contains(Capabilities::DROP_CASCADE),
            ..DdlOptions::default()
        };
        // Views and late routines read the tables, so they go first.
        let mut readers = wanted.clone();
        readers.objects.retain(|o| view(o) || late(o));
        let mut kept = readers.clone();
        kept.objects.clear();
        before = statements(engine, database, Some(readers), Some(kept), &drop)?;
        // Dropping a table takes what hangs on it, so only the tables and the rest are named.
        let mut gone = before_data(&wanted, engine);
        gone.objects
            .retain(|o| o.meta.kind != ObjectKind::Extension && !late(o));
        before.extend(statements(
            engine,
            database,
            Some(gone),
            empty.clone(),
            &drop,
        )?);
    }
    let mut out = GeneratedScript::default();
    let data = options.data != DataStyle::None;
    let mut stage = if data {
        before_data(&wanted, engine)
    } else {
        wanted.clone()
    };
    stage.objects.retain(|o| !late(o));
    before.extend(statements(
        engine,
        database,
        empty,
        Some(stage.clone()),
        &ddl,
    )?);
    let rest = statements(engine, database, Some(stage), Some(wanted.clone()), &ddl)?;
    if data {
        out.tables = data_tables(&wanted);
        out.after = rest;
        out.after.extend(sequence_positions(
            engine,
            &schema.name,
            &out.tables,
            &wanted,
        )?);
    } else {
        before.extend(rest);
    }
    // Settings the script itself needs, put back at its end.
    let mut settings = Vec::new();
    let mut restored = Vec::new();
    if engine == EngineKind::Postgres
        && schema
            .objects
            .iter()
            .any(|o| matches!(o.meta.kind, ObjectKind::Function | ObjectKind::Procedure))
    {
        // Functions are created before the tables their bodies read.
        settings.push(SchemaStatement::new(
            "SET check_function_bodies = off",
            schema.name.clone(),
        ));
        restored.push(SchemaStatement::new(
            "RESET check_function_bodies",
            schema.name.clone(),
        ));
    }
    if engine == EngineKind::Sqlite && (options.data != DataStyle::None || options.drops) {
        settings.push(SchemaStatement::new(
            "PRAGMA foreign_keys = off",
            schema.name.clone(),
        ));
        restored.push(SchemaStatement::new(
            "PRAGMA foreign_keys = on",
            schema.name.clone(),
        ));
    }
    settings.append(&mut before);
    out.before = settings;
    out.after.append(&mut restored);
    Ok(out)
}

#[cfg(test)]
mod tests;
