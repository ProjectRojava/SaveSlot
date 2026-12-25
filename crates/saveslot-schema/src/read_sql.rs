//! DDL files to a model (Phase 14n, ADR-067): `CREATE`, `ALTER`, `DROP`, `COMMENT` and `GRANT`
//! statements applied in order, so that the diff engine can compare files with a database and a
//! DDL folder can be browsed (ADR-097). Pure: the caller reads the files.
//!
//! It reads what SaveSlot's own generator writes and the common hand-written forms. Anything else
//! is reported with its file and line; nothing is dropped silently. The model holds text as
//! written and leaves spelling to the diff engine's normalisation (ADR-058), except CockroachDB's
//! `INT`, which is read as the 8 bytes the server makes of it.

use std::collections::HashMap;

use saveslot_core::script::{ScriptSplitter, ScriptStatement, sql_dialect};
use saveslot_core::{Capabilities, EngineKind, dialect_for};
use saveslot_model::{
    Body, ConstraintKind, DatabaseModel, Dependency, DependencyKind, Index, Level, Object,
    ObjectId, ObjectKind, SchemaModel,
};

pub(crate) mod cursor;
mod mysql;
mod statements;
mod table;
#[cfg(test)]
mod tests;

use crate::names::same;
use cursor::{Cursor, Parsed};

/// One file of a folder of DDL.
#[derive(Debug, Clone)]
pub struct DdlFile {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    /// The statement is not in the model: the model differs from what the file says.
    Unsupported,
    /// Skipped on purpose: it defines nothing (data, settings, transaction control).
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub kind: ReportKind,
    pub file: String,
    /// 1-based.
    pub line: u64,
    pub message: String,
    /// The start of the statement.
    pub statement: String,
}

#[derive(Debug, Clone)]
pub struct ReadModel {
    pub model: DatabaseModel,
    pub reports: Vec<Report>,
    pub places: Places,
}

/// Where a statement is in the files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    pub file: String,
    /// 1-based, the first line that is not a comment.
    pub line: u64,
}

/// Where the files create each object of a model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    objects: HashMap<ObjectId, Place>,
    /// Indexes by table and name: they live in the table's body and have no id of their own.
    parts: HashMap<ObjectId, HashMap<String, Place>>,
}

impl Places {
    /// The place of an object, or of its index `part`. An index written inside its table's
    /// `CREATE` has no statement of its own: it has the table's place.
    pub fn get(&self, id: &ObjectId, part: Option<&str>) -> Option<&Place> {
        part.and_then(|name| self.parts.get(id)?.get(name))
            .or_else(|| self.objects.get(id))
    }

    /// Forgets what was dropped again.
    fn keep_only(&mut self, schemas: &[SchemaModel]) {
        let objects: HashMap<&ObjectId, &Object> = schemas
            .iter()
            .flat_map(|s| &s.objects)
            .map(|o| (&o.meta.id, o))
            .collect();
        self.objects.retain(|id, _| objects.contains_key(id));
        self.parts.retain(|id, parts| {
            let indexes = objects.get(id).map_or(&[][..], |o| indexes(o));
            parts.retain(|name, _| indexes.iter().any(|i| i.name == *name));
            !parts.is_empty()
        });
    }
}

fn indexes(object: &Object) -> &[Index] {
    match &object.body {
        Body::Table(t) => &t.indexes,
        Body::View(v) => &v.indexes,
        _ => &[],
    }
}

const QUOTED: usize = 100;

fn excerpt(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = line.chars().take(QUOTED).collect();
    if line.chars().count() > QUOTED {
        out.push('…');
    }
    out
}

/// The files' model being built.
struct Reader {
    engine: EngineKind,
    default_schema: String,
    schemas: Vec<SchemaModel>,
    /// The place of the statement being read.
    at: Place,
    places: Places,
}

impl Reader {
    fn server(&self) -> bool {
        self.engine.capabilities().contains(Capabilities::ROLES)
    }

    fn schema(&mut self, name: Option<&str>) -> &mut SchemaModel {
        let name = self.resolved(name);
        let at = self
            .schemas
            .iter()
            .position(|s| s.name == name)
            .unwrap_or_else(|| {
                self.schemas
                    .push(SchemaModel::new(name.clone(), Level::Sources));
                self.schemas.len() - 1
            });
        &mut self.schemas[at]
    }

    /// The schema a name is in, spelled as the schema was first met.
    fn resolved(&self, schema: Option<&str>) -> String {
        let written = schema.unwrap_or(&self.default_schema);
        self.schemas
            .iter()
            .find(|s| same(self.engine, &s.name, written))
            .map_or(written, |s| &s.name)
            .to_owned()
    }

    /// Adds an object; `parts` tell overloads and per-table names apart.
    fn add(
        &mut self,
        schema: Option<&str>,
        name: &str,
        kind: ObjectKind,
        extra: &str,
        body: Body,
        if_not_exists: bool,
    ) -> Parsed<ObjectId> {
        let schema_name = self.resolved(schema);
        let id = ObjectId::path([schema_name.as_str(), kind.label(), name, extra]);
        let relation = kind.is_relation();
        let engine = self.engine;
        let target = self.schema(Some(&schema_name));
        let taken = target.objects.iter().any(|o| {
            o.meta.id == id
                || relation && o.meta.kind.is_relation() && same(engine, &o.meta.name, name)
        });
        if taken {
            return if if_not_exists {
                Ok(id)
            } else {
                Err(format!("{schema_name}.{name} is defined twice"))
            };
        }
        let mut object = Object::named(id.clone(), name, kind, Level::Sources);
        object.body = body;
        target.objects.push(object);
        // What a dropped object of the same id had says nothing about this one.
        self.places.parts.remove(&id);
        self.places.objects.insert(id.clone(), self.at.clone());
        Ok(id)
    }

    /// Records that the statement being read created the index `name` of `table`.
    fn index_added(&mut self, table: ObjectId, name: &str) {
        let at = self.at.clone();
        self.places
            .parts
            .entry(table)
            .or_default()
            .insert(name.to_owned(), at);
    }

    /// The relation (table or view) of this name.
    fn relation(&mut self, schema: Option<&str>, name: &str) -> Parsed<&mut Object> {
        let engine = self.engine;
        self.schema(schema)
            .objects
            .iter_mut()
            .find(|o| o.meta.kind.is_relation() && same(engine, &o.meta.name, name))
            .ok_or_else(|| format!("no table or view named {name} is defined before this"))
    }

    fn statement(&mut self, statement: &ScriptStatement) -> Parsed<Option<&'static str>> {
        let text = statement.text.trim().trim_end_matches(';').trim_end();
        let mut c = Cursor::new(text, self.engine);
        // The statement's line, past the comments above it.
        let trimmed = statement.text.len() - statement.text.trim_start().len();
        let before = statement
            .text
            .get(..trimmed + c.start())
            .unwrap_or_default();
        self.at.line = statement.line + before.matches('\n').count() as u64;
        if statement.is_meta {
            return Ok(Some("a psql command"));
        }
        match c.upper().as_str() {
            "CREATE" => self.create(&mut c, text)?,
            "USE" if self.engine.is_mysql_family() => self.mysql_use(&mut c)?,
            "ALTER" => self.alter(&mut c)?,
            "DROP" => self.drop_statement(&mut c)?,
            "COMMENT" => self.comment(&mut c)?,
            "GRANT" | "REVOKE" => self.grant(&mut c)?,
            "INSERT" | "UPDATE" | "DELETE" | "COPY" | "SELECT" | "WITH" | "TRUNCATE"
            | "REPLACE" | "LOAD" => {
                return Ok(Some("data statements are not read"));
            }
            "SET" | "RESET" | "PRAGMA" | "BEGIN" | "COMMIT" | "END" | "START" | "ROLLBACK"
            | "ANALYZE" | "VACUUM" | "LOCK" | "UNLOCK" | "DELIMITER" => {
                return Ok(Some("a setting or transaction statement"));
            }
            "" => return Ok(None),
            _ => return Err("this kind of statement is not read".into()),
        }
        Ok(None)
    }

    /// Spells the table of every foreign key as it was created, which SQLite finds in any case.
    /// Returns what to say of those that no file defines.
    fn spell_referenced_tables(&mut self) -> Vec<String> {
        let tables: Vec<(String, String)> = self
            .schemas
            .iter()
            .flat_map(|s| {
                s.objects
                    .iter()
                    .filter(|o| o.meta.kind.is_relation())
                    .map(|o| (s.name.clone(), o.meta.name.clone()))
            })
            .collect();
        let engine = self.engine;
        let mut missing = Vec::new();
        for schema in &mut self.schemas {
            for o in &mut schema.objects {
                let Body::Table(t) = &mut o.body else {
                    continue;
                };
                for f in t
                    .constraints
                    .iter_mut()
                    .filter(|c| c.kind == ConstraintKind::ForeignKey)
                    .filter_map(|c| c.foreign.as_mut())
                {
                    let found = tables.iter().find(|(s, table)| {
                        same(engine, s, &f.schema) && same(engine, table, &f.table)
                    });
                    match found {
                        Some((s, table)) => {
                            f.schema.clone_from(s);
                            f.table.clone_from(table);
                        }
                        None => missing.push(format!(
                            "{}.{} refers to {}.{}, which no file defines",
                            schema.name, o.meta.name, f.schema, f.table
                        )),
                    }
                }
            }
        }
        missing
    }

    /// What can only be decided once every file is read.
    fn finish(mut self, database: &str, mut reports: Vec<Report>) -> ReadModel {
        self.places.keep_only(&self.schemas);
        let server = self.server();
        let missing = self.spell_referenced_tables();
        for message in missing {
            reports.push(Report {
                kind: ReportKind::Unsupported,
                file: String::new(),
                line: 0,
                message,
                statement: String::new(),
            });
        }
        // A foreign key without columns points at the primary key.
        let keys: Vec<(String, String, Vec<String>)> = self
            .schemas
            .iter()
            .flat_map(|s| {
                s.objects.iter().filter_map(|o| match &o.body {
                    Body::Table(t) => t
                        .constraints
                        .iter()
                        .find(|c| c.kind == ConstraintKind::PrimaryKey)
                        .map(|c| (s.name.clone(), o.meta.name.clone(), c.columns.clone())),
                    _ => None,
                })
            })
            .collect();
        for schema in &mut self.schemas {
            for o in &mut schema.objects {
                let Body::Table(t) = &mut o.body else {
                    continue;
                };
                for f in t.constraints.iter_mut().filter_map(|c| c.foreign.as_mut()) {
                    if f.columns.is_empty()
                        && let Some((.., columns)) = keys
                            .iter()
                            .find(|(s, table, _)| *s == f.schema && *table == f.table)
                    {
                        f.columns = columns.clone();
                    }
                }
            }
            dependencies(schema, self.engine);
        }
        if !server {
            for schema in &mut self.schemas {
                schema.grants.clear();
            }
        }
        let model = DatabaseModel {
            name: database.to_owned(),
            schemas: self.schemas,
            shared: Vec::new(),
        };
        ReadModel {
            model,
            reports,
            places: self.places,
        }
    }
}

/// What reads what, from the names in the texts: the diff orders its statements by it.
fn dependencies(schema: &mut SchemaModel, engine: EngineKind) {
    let mut edges = Vec::new();
    for o in &schema.objects {
        let text = match &o.body {
            Body::View(v) => v.definition.as_deref(),
            Body::Trigger(t) => t.definition.as_deref(),
            _ => None,
        };
        let Some(text) = text else { continue };
        let mut c = Cursor::new(text, engine);
        let mut words = Vec::new();
        while !c.done() {
            match c.name() {
                Ok(name) => words.push(name),
                Err(_) => {
                    c.advance();
                }
            }
        }
        for other in &schema.objects {
            let read = other.meta.kind.is_relation()
                || matches!(
                    other.meta.kind,
                    ObjectKind::Function | ObjectKind::Procedure
                );
            if read && other.meta.id != o.meta.id && words.contains(&other.meta.name) {
                edges.push(Dependency {
                    from: o.meta.id.clone(),
                    to: other.meta.id.clone(),
                    kind: DependencyKind::Normal,
                });
            }
        }
    }
    schema.dependencies = edges;
}

/// The rows a `COPY … FROM stdin` carries are not statements: blank them, keeping the line count.
fn without_copy_data(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_data = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if in_data {
            in_data = trimmed != "\\.";
            out.push('\n');
            continue;
        }
        let upper = trimmed.trim_start().to_ascii_uppercase();
        in_data = upper.starts_with("COPY ") && upper.ends_with("FROM STDIN;");
        out.push_str(line);
    }
    out
}

/// The model the files describe, read in the order given. `database` names it; names without a schema
/// go to `default_schema`, else to the engine's.
pub fn read_ddl(
    engine: EngineKind,
    database: &str,
    default_schema: Option<&str>,
    files: &[DdlFile],
) -> ReadModel {
    let mut reader = Reader {
        engine,
        default_schema: default_schema
            .unwrap_or_else(|| dialect_for(engine).default_schema())
            .to_owned(),
        schemas: Vec::new(),
        at: Place::default(),
        places: Places::default(),
    };
    reader.schema(None);
    let mut reports = Vec::new();
    for file in files {
        reader.at.file.clone_from(&file.name);
        let text = without_copy_data(&file.text);
        let mut splitter = ScriptSplitter::new(sql_dialect(engine));
        let statements = splitter.push(text.as_bytes()).and_then(|mut first| {
            first.extend(splitter.finish()?);
            Ok(first)
        });
        let statements = match statements {
            Ok(s) => s,
            // Cannot happen for a `String`, which is UTF-8.
            Err(e) => {
                reports.push(Report {
                    kind: ReportKind::Unsupported,
                    file: file.name.clone(),
                    line: 1,
                    message: e.to_string(),
                    statement: String::new(),
                });
                continue;
            }
        };
        for statement in &statements {
            let (kind, message) = match reader.statement(statement) {
                Ok(None) => continue,
                Ok(Some(why)) => (ReportKind::Skipped, why.to_owned()),
                Err(why) => (ReportKind::Unsupported, why),
            };
            reports.push(Report {
                kind,
                file: file.name.clone(),
                line: reader.at.line,
                message,
                statement: excerpt(&statement.text),
            });
        }
    }
    reader.finish(database, reports)
}
