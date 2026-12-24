//! DDL files to a model (Phase 14n, ADR-067): `CREATE`, `ALTER`, `DROP`, `COMMENT` and `GRANT`
//! statements applied in order, so that the diff engine can compare files with a database. Pure:
//! the caller reads the files.
//!
//! It reads what SaveSlot's own generator writes and the common hand-written forms. Anything else
//! is reported with its file and line; nothing is dropped silently. The model holds text as
//! written and leaves spelling to the diff engine's normalisation (ADR-058).

use saveslot_core::script::{ScriptSplitter, ScriptStatement, sql_dialect};
use saveslot_core::{Capabilities, EngineKind, dialect_for};
use saveslot_model::{
    Body, ConstraintKind, DatabaseModel, Dependency, DependencyKind, Level, Object, ObjectId,
    ObjectKind, SchemaModel,
};

mod cursor;
mod mysql;
mod statements;
mod table;
#[cfg(test)]
mod tests;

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
}

impl Reader {
    fn server(&self) -> bool {
        self.engine.capabilities().contains(Capabilities::ROLES)
    }

    fn schema(&mut self, name: Option<&str>) -> &mut SchemaModel {
        let name = name.unwrap_or(&self.default_schema).to_owned();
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

    fn resolved(&self, schema: Option<&str>) -> String {
        schema.unwrap_or(&self.default_schema).to_owned()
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
        let target = self.schema(Some(&schema_name));
        let taken = target.objects.iter().any(|o| {
            o.meta.id == id || (relation && o.meta.kind.is_relation() && o.meta.name == name)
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
        Ok(id)
    }

    /// The relation (table or view) of this name.
    fn relation(&mut self, schema: Option<&str>, name: &str) -> Parsed<&mut Object> {
        self.schema(schema)
            .objects
            .iter_mut()
            .find(|o| o.meta.kind.is_relation() && o.meta.name == name)
            .ok_or_else(|| format!("no table or view named {name} is defined before this"))
    }

    fn statement(&mut self, statement: &ScriptStatement) -> Parsed<Option<&'static str>> {
        let text = statement.text.trim().trim_end_matches(';').trim_end();
        let mut c = Cursor::new(text, self.engine);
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

    /// What can only be decided once every file is read.
    fn finish(mut self, database: &str, reports: &mut Vec<Report>) -> DatabaseModel {
        let server = self.server();
        let mut missing = Vec::new();
        for schema in &self.schemas {
            for o in &schema.objects {
                let Body::Table(t) = &o.body else { continue };
                for f in t
                    .constraints
                    .iter()
                    .filter(|c| c.kind == ConstraintKind::ForeignKey)
                    .filter_map(|c| c.foreign.as_ref())
                {
                    let found = self.schemas.iter().any(|s| {
                        s.name == f.schema && s.objects.iter().any(|o| o.meta.name == f.table)
                    });
                    if !found {
                        missing.push(format!(
                            "{}.{} refers to {}.{}, which no file defines",
                            schema.name, o.meta.name, f.schema, f.table
                        ));
                    }
                }
            }
        }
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
        DatabaseModel {
            name: database.to_owned(),
            schemas: self.schemas,
            shared: Vec::new(),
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

/// The model the files describe, read in name order. `database` names it; names without a schema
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
    };
    reader.schema(None);
    let mut ordered: Vec<&DdlFile> = files.iter().collect();
    ordered.sort_by(|a, b| a.name.cmp(&b.name));
    let mut reports = Vec::new();
    for file in ordered {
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
                line: statement.line,
                message,
                statement: excerpt(&statement.text),
            });
        }
    }
    let model = reader.finish(database, &mut reports);
    ReadModel { model, reports }
}
