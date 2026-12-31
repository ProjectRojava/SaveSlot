//! Fill the object model from a DuckDB schema (ADR-109). One call per schema.

use saveslot_core::{CoreError, dialect_for};
use saveslot_model::{
    Attribute, Body, ConstraintKind, GenericBody, Level, Object, ObjectId, ObjectKind,
    RelationStats, RoutineBody, SchemaModel, SequenceBody, SequenceOptions, TypeBody, TypeShape,
    body_from_description, kind_of,
};

use crate::Engine;
use crate::introspect::of_schema;

/// Between the fields of a fingerprinted line, and for a field that is NULL.
const FIELD: &str = "\u{1f}";

impl Engine {
    /// The change detector of one schema: a digest of everything the model shows of it, because
    /// DuckDB keeps no version of its catalog. The prefix is bumped when a model of the same
    /// schema gets another meaning, so that one an older version cached is read again.
    pub fn schema_fingerprint(&self, schema: &str) -> Result<String, CoreError> {
        self.check_schema(schema)?;
        // Not a sequence's `sql` or `last_value`, which move with every `nextval`, nor a table's
        // size.
        macro_rules! lines {
            ($what:literal, $from:literal, [$($column:literal),+]) => {
                concat!(
                    "SELECT concat_ws(chr(31), '", $what, "'",
                    $(", coalesce(", $column, "::VARCHAR, chr(30))",)+
                    ") AS line FROM ", $from, "() WHERE ", of_schema!()
                )
            };
        }
        let rows = self.catalog(
            concat!(
                "SELECT line FROM (",
                lines!("table", "duckdb_tables", ["table_name", "sql", "comment"]),
                " UNION ALL ",
                lines!(
                    "column",
                    "duckdb_columns",
                    [
                        "table_name",
                        "column_index",
                        "column_name",
                        "data_type",
                        "is_nullable",
                        "column_default",
                        "comment"
                    ]
                ),
                " UNION ALL ",
                lines!("view", "duckdb_views", ["view_name", "sql", "comment"]),
                " UNION ALL ",
                lines!("index", "duckdb_indexes", ["index_name", "sql", "comment"]),
                " UNION ALL ",
                lines!(
                    "sequence",
                    "duckdb_sequences",
                    [
                        "sequence_name",
                        "start_value",
                        "increment_by",
                        "min_value",
                        "max_value",
                        "cycle",
                        "comment"
                    ]
                ),
                " UNION ALL ",
                lines!(
                    "type",
                    "duckdb_types",
                    ["type_name", "logical_type", "labels", "comment"]
                ),
                " UNION ALL ",
                lines!(
                    "function",
                    "duckdb_functions",
                    [
                        "function_name",
                        "function_type",
                        "parameters",
                        "parameter_types",
                        "macro_definition",
                        "comment"
                    ]
                ),
                ") ORDER BY line"
            ),
            &[schema],
        )?;
        let mut all: Vec<String> = rows.iter().map(|r| r.text(0)).collect();
        // The catalog functions do not say what a type other than an enum consists of.
        for user_type in self.types(schema)? {
            if user_type.logical != "ENUM" {
                all.push(self.full_type(schema, &user_type.name)?);
            }
        }
        let digest = self.catalog("SELECT md5($1)", &[&all.join("\n")])?;
        let digest = digest
            .first()
            .map(|r| r.text(0))
            .ok_or_else(|| CoreError::Invalid(format!("no fingerprint for schema {schema}")))?;
        Ok(format!("1:{digest}"))
    }

    /// DuckDB tells no size per table cheaply.
    pub fn relation_stats(&self, schema: &str, _name: &str) -> Result<RelationStats, CoreError> {
        self.check_schema(schema)?;
        Ok(RelationStats::default())
    }

    /// Introspect `schema` up to `level`. `now` (unix seconds) stamps the objects.
    pub fn introspect_schema(
        &self,
        schema: &str,
        level: Level,
        now: u64,
    ) -> Result<SchemaModel, CoreError> {
        let mut out = SchemaModel::new(schema, level);
        out.introspected_at = now;
        // Taken first: a change racing with the reads makes the next check differ.
        out.fingerprint = Some(self.schema_fingerprint(schema)?);
        let object = |id: ObjectId, name: &str, kind: ObjectKind, comment: Option<String>| {
            let mut o = Object::named(id, name, kind, level);
            o.meta.introspected_at = now;
            o.meta.comment = comment;
            o
        };
        let tables = (level >= Level::Structure)
            .then(|| self.schema_tables(schema))
            .transpose()?;
        for rel in self.list_relations(schema)? {
            let id = ObjectId::path([schema, rel.name.as_str()]);
            let mut o = object(id, &rel.name, kind_of(rel.kind), rel.comment);
            if let Some(tables) = &tables {
                let described = tables.describe(&self.info().current_database, &rel.name)?;
                o.body = body_from_description(&described, level >= Level::Sources);
                if let Body::Table(t) = &mut o.body {
                    for c in &mut t.constraints {
                        if c.kind == ConstraintKind::Check {
                            c.check_expr = c
                                .definition
                                .strip_prefix("CHECK(")
                                .and_then(|d| d.strip_suffix(')'))
                                .map(str::to_owned);
                        }
                    }
                }
            }
            out.objects.push(o);
        }
        for (name, comment, options) in self.sequences(schema)? {
            let id = ObjectId::path([schema, "sequence", &name]);
            let mut o = object(id, &name, ObjectKind::Sequence, comment);
            if level >= Level::Structure {
                o.body = Body::Sequence(SequenceBody {
                    options,
                    owned_by: None,
                });
            }
            out.objects.push(o);
        }
        for user_type in self.types(schema)? {
            let id = ObjectId::path([schema, "type", &user_type.name]);
            let mut o = object(
                id,
                &user_type.name,
                ObjectKind::Type,
                user_type.comment.clone(),
            );
            if level >= Level::Structure {
                o.body = self.type_body(schema, &user_type, level)?;
            }
            out.objects.push(o);
        }
        for routine in self.macros(schema)? {
            let kind = if routine.table {
                "table function"
            } else {
                "function"
            };
            let id = ObjectId::path([schema, kind, &routine.name, &routine.arguments()]);
            let mut o = object(
                id,
                &routine.name,
                ObjectKind::Function,
                routine.comment.clone(),
            );
            if level >= Level::Structure {
                o.body = Body::Routine(RoutineBody {
                    arguments: routine.arguments(),
                    argument_types: routine.argument_types(),
                    returns: routine.table.then(|| "TABLE".to_owned()),
                    language: Some("SQL".into()),
                    source: (level >= Level::Sources)
                        .then(|| routine.source(schema))
                        .transpose()?,
                });
            }
            out.objects.push(o);
        }
        Ok(out)
    }

    fn sequences(
        &self,
        schema: &str,
    ) -> Result<Vec<(String, Option<String>, SequenceOptions)>, CoreError> {
        let rows = self.catalog(
            concat!(
                "SELECT sequence_name, comment, start_value::VARCHAR, increment_by::VARCHAR, \
                 min_value::VARCHAR, max_value::VARCHAR, cycle::VARCHAR FROM duckdb_sequences() \
                 WHERE ",
                of_schema!(),
                " ORDER BY sequence_name"
            ),
            &[schema],
        )?;
        Ok(rows
            .iter()
            .map(|r| {
                let number = |at| r.number(at).unwrap_or_default();
                let options = SequenceOptions {
                    data_type: "bigint".into(),
                    start: number(2),
                    increment: number(3),
                    min: number(4),
                    max: number(5),
                    cache: 1,
                    cycle: r.is_true(6),
                };
                (r.text(0), r.owned(1), options)
            })
            .collect())
    }

    fn types(&self, schema: &str) -> Result<Vec<UserType>, CoreError> {
        let rows = self.catalog(
            concat!(
                "SELECT type_name, logical_type, comment FROM duckdb_types() WHERE NOT internal \
                 AND ",
                of_schema!(),
                " ORDER BY type_name"
            ),
            &[schema],
        )?;
        Ok(rows
            .iter()
            .map(|r| UserType {
                name: r.text(0),
                logical: r.text(1),
                comment: r.owned(2),
            })
            .collect())
    }

    /// What a user type stands for, as DuckDB spells it.
    fn full_type(&self, schema: &str, name: &str) -> Result<String, CoreError> {
        let sql = format!("SELECT typeof(NULL::{})", qualified(schema, name)?);
        Ok(self
            .catalog(&sql, &[])?
            .first()
            .map(|r| r.text(0))
            .unwrap_or_default())
    }

    fn type_body(
        &self,
        schema: &str,
        user_type: &UserType,
        level: Level,
    ) -> Result<Body, CoreError> {
        let dialect = dialect_for(self.info().engine);
        let name = qualified(schema, &user_type.name)?;
        let source = |definition: String| {
            (level >= Level::Sources).then(|| format!("CREATE TYPE {name} AS {definition};"))
        };
        Ok(match user_type.logical.as_str() {
            "ENUM" => {
                let labels: Vec<String> = self
                    .catalog(
                        concat!(
                            "SELECT label FROM (SELECT unnest(labels) AS label, \
                             unnest(range(len(labels))) AS pos FROM duckdb_types() WHERE ",
                            of_schema!(),
                            " AND type_name = $2) ORDER BY pos"
                        ),
                        &[schema, &user_type.name],
                    )?
                    .iter()
                    .map(|r| r.text(0))
                    .collect();
                let written: Vec<String> = labels.iter().map(|l| dialect.literal(l)).collect();
                Body::Type(TypeBody {
                    source: source(format!("ENUM ({})", written.join(", "))),
                    shape: TypeShape::Enum(labels),
                })
            }
            "STRUCT" => {
                let fields = self.catalog(&format!("DESCRIBE SELECT unnest(NULL::{name})"), &[])?;
                Body::Type(TypeBody {
                    source: source(self.full_type(schema, &user_type.name)?),
                    shape: TypeShape::Composite(
                        fields
                            .iter()
                            .map(|r| Attribute {
                                name: r.text(0),
                                type_name: r.text(1),
                            })
                            .collect(),
                    ),
                })
            }
            _ => {
                let base = self.full_type(schema, &user_type.name)?;
                Body::Generic(GenericBody {
                    source: source(base.clone()),
                    attrs: vec![("base type".into(), base)],
                })
            }
        })
    }

    /// One entry per overload, the fewest parameters first.
    fn macros(&self, schema: &str) -> Result<Vec<Macro>, CoreError> {
        let rows = self.catalog(
            concat!(
                "SELECT function_name, function_type, macro_definition, comment, \
                 len(parameters)::VARCHAR, array_to_string(parameters, chr(31)), \
                 array_to_string(list_transform(parameter_types, lambda t: coalesce(t, '')), \
                 chr(31)) FROM duckdb_functions() WHERE NOT internal AND function_type IN \
                 ('macro', 'table_macro') AND ",
                of_schema!(),
                " ORDER BY function_name, function_type, len(parameters), parameters"
            ),
            &[schema],
        )?;
        Ok(rows
            .iter()
            .map(|r| {
                let count: usize = r.number(4).unwrap_or_default();
                let mut names = r.get(5).unwrap_or_default().split(FIELD);
                let mut types = r.get(6).unwrap_or_default().split(FIELD);
                Macro {
                    name: r.text(0),
                    table: r.get(1) == Some("table_macro"),
                    definition: r.text(2),
                    comment: r.owned(3),
                    parameters: (0..count)
                        .map(|_| {
                            (
                                names.next().unwrap_or_default().to_owned(),
                                types.next().unwrap_or_default().to_owned(),
                            )
                        })
                        .collect(),
                }
            })
            .collect())
    }
}

struct UserType {
    name: String,
    logical: String,
    comment: Option<String>,
}

struct Macro {
    name: String,
    table: bool,
    definition: String,
    comment: Option<String>,
    /// Names and types; the type is empty when none was declared.
    parameters: Vec<(String, String)>,
}

impl Macro {
    fn arguments(&self) -> String {
        let written: Vec<String> = self
            .parameters
            .iter()
            .map(|(name, type_name)| format!("{name} {type_name}").trim_end().to_owned())
            .collect();
        format!("({})", written.join(", "))
    }

    fn argument_types(&self) -> String {
        let types: Vec<&str> = self
            .parameters
            .iter()
            .map(|(_, t)| if t.is_empty() { "any" } else { t })
            .collect();
        types.join(", ")
    }

    /// `CREATE MACRO` for this overload. Without `OR REPLACE`: DuckDB does not report defaults,
    /// so running it must not be able to replace the macro it was read from.
    fn source(&self, schema: &str) -> Result<String, CoreError> {
        let dialect = dialect_for(saveslot_core::EngineKind::DuckDb);
        let parameters = self
            .parameters
            .iter()
            .map(|(name, type_name)| {
                let name = dialect.quote_ident(name)?;
                Ok(format!("{name} {type_name}").trim_end().to_owned())
            })
            .collect::<Result<Vec<_>, CoreError>>()?;
        let body = if self.table { "TABLE " } else { "" };
        Ok(format!(
            "-- DuckDB does not report default values of parameters.\n\
             CREATE MACRO {}({}) AS {body}{};",
            qualified(schema, &self.name)?,
            parameters.join(", "),
            self.definition
        ))
    }
}

fn qualified(schema: &str, name: &str) -> Result<String, CoreError> {
    let dialect = dialect_for(saveslot_core::EngineKind::DuckDb);
    Ok(format!(
        "{}.{}",
        dialect.quote_ident(schema)?,
        dialect.quote_ident(name)?
    ))
}
