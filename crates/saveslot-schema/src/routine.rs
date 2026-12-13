//! Editing routines, triggers and rules (Phase 14j): the text the editor starts from, what
//! Compile runs, and the script that calls a routine. Pure.

use saveslot_core::script::sql_dialect;
use saveslot_core::{EngineKind, SchemaStatement, dialect_for, sql};
use saveslot_model::ObjectKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileError {
    /// The text is not one `CREATE` statement of the kind being edited.
    NotOneDefinition(&'static str),
    Name(String),
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompileError::NotOneDefinition(what) => write!(
                f,
                "Compile runs one CREATE {what} statement and nothing else. Run other \
                 statements in a console."
            ),
            CompileError::Name(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for CompileError {}

fn keyword(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Procedure => "PROCEDURE",
        ObjectKind::Trigger => "TRIGGER",
        ObjectKind::Rule => "RULE",
        _ => "FUNCTION",
    }
}

/// The words of `text` before its first parenthesis or quote, upper case.
fn head(text: &str) -> Vec<String> {
    sql::tokenize(text)
        .into_iter()
        .map(|t| text[t.range].to_ascii_uppercase())
        .filter(|w| !w.trim().is_empty() && !w.starts_with("--") && !w.starts_with("/*"))
        .take(6)
        .collect()
}

/// CockroachDB writes a trigger's `WHEN` without the parentheses its parser asks for.
pub(crate) fn parenthesised_when(definition: &str) -> String {
    let Some((head, rest)) = definition.split_once(" WHEN ") else {
        return definition.to_owned();
    };
    let Some(at) = rest.rfind(" EXECUTE ") else {
        return definition.to_owned();
    };
    let (condition, tail) = rest.split_at(at);
    format!("{head} WHEN ({condition}){tail}")
}

/// The definition as the editor shows it: `CREATE OR REPLACE` where the engine has it.
pub fn editable(engine: EngineKind, definition: &str) -> String {
    let definition = definition.trim().trim_end_matches(';').trim_end();
    let words = head(definition);
    let repaired;
    let definition = if engine == EngineKind::Cockroach && words.iter().any(|w| w == "TRIGGER") {
        repaired = parenthesised_when(definition);
        repaired.as_str()
    } else {
        definition
    };
    let replaces = words.get(1).is_some_and(|w| w == "OR");
    match definition.get(..7) {
        Some(create)
            if engine != EngineKind::Sqlite
                && !replaces
                && create.eq_ignore_ascii_case("CREATE ") =>
        {
            format!("CREATE OR REPLACE {}", &definition[7..])
        }
        _ => definition.to_owned(),
    }
}

/// What Compile runs for `text`. SQLite has no `OR REPLACE`: a trigger that `exists` is dropped
/// and created in the same transaction.
pub fn compile(
    engine: EngineKind,
    kind: ObjectKind,
    schema: &str,
    name: &str,
    exists: bool,
    text: &str,
) -> Result<Vec<SchemaStatement>, CompileError> {
    let what = keyword(kind);
    // The engine's own grammar: a SQLite trigger's body has semicolons of its own.
    let statements = sql::split_dialect(text, sql_dialect(engine));
    let [one] = statements.as_slice() else {
        return Err(CompileError::NotOneDefinition(what));
    };
    // The text as typed, so that a position the server gives is a position in the editor.
    let sql = text[..one.byte_range.end].trim_end().trim_end_matches(';');
    let words = head(one.text(text));
    let kind_at = words.iter().position(|w| w == what);
    let creates = words.first().is_some_and(|w| w == "CREATE")
        && kind_at.is_some_and(|at| {
            words[1..at]
                .iter()
                .all(|w| matches!(w.as_str(), "OR" | "REPLACE" | "CONSTRAINT" | "TEMP"))
        });
    if !creates {
        return Err(CompileError::NotOneDefinition(what));
    }
    let object = format!("{schema}.{name}");
    let mut out = Vec::new();
    if engine == EngineKind::Sqlite && kind == ObjectKind::Trigger && exists {
        let quote = |n: &str| {
            dialect_for(engine)
                .quote_ident(n)
                .map_err(|e| CompileError::Name(e.to_string()))
        };
        out.push(SchemaStatement::new(
            format!("DROP TRIGGER {}.{}", quote(schema)?, quote(name)?),
            object.clone(),
        ));
    }
    out.push(SchemaStatement::new(sql, object));
    Ok(out)
}

/// The input arguments of an argument list as the engine writes it, `(x integer, OUT y text)`:
/// `(mode is OUT, name, type)`.
fn arguments(list: &str) -> Vec<(bool, String, String)> {
    let inner = list.trim();
    let inner = inner
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(inner);
    saveslot_core::split_top_level(inner)
        .into_iter()
        .filter_map(|argument| {
            let mut rest = argument.trim();
            let mut out_only = false;
            for mode in ["INOUT ", "OUT ", "IN ", "VARIADIC "] {
                if let Some(after) = rest.strip_prefix(mode) {
                    out_only = mode == "OUT ";
                    rest = after.trim_start();
                    break;
                }
            }
            let rest = rest.split(" DEFAULT ").next().unwrap_or(rest).trim();
            if rest.is_empty() {
                return None;
            }
            // An unnamed argument is a type alone; `double precision` has a space of its own.
            let named = rest
                .split_once(' ')
                .filter(|_| !rest.starts_with("double ") && !rest.starts_with("character "));
            Some(match named {
                Some((name, type_name)) => (out_only, name.to_owned(), type_name.to_owned()),
                None => (out_only, String::new(), rest.to_owned()),
            })
        })
        .collect()
}

/// The script that calls a routine, with a `:parameter` of the signature's type for every input,
/// so the parameter dialog asks for each (ADR-029).
pub fn call_script(
    engine: EngineKind,
    procedure: bool,
    returns_set: bool,
    schema: &str,
    name: &str,
    argument_list: &str,
) -> Result<String, CompileError> {
    let quote = |n: &str| {
        dialect_for(engine)
            .quote_ident(n)
            .map_err(|e| CompileError::Name(e.to_string()))
    };
    let target = format!("{}.{}", quote(schema)?, quote(name)?);
    let mut values = Vec::new();
    for (i, (out_only, argument, type_name)) in arguments(argument_list).into_iter().enumerate() {
        if out_only {
            // `CALL` names a placeholder for every output; `SELECT` does not.
            if procedure {
                values.push(format!("NULL::{type_name}"));
            }
            continue;
        }
        let plain: String = argument
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let parameter = if plain.is_empty() || plain.starts_with(|c: char| c.is_ascii_digit()) {
            format!("p{}", i + 1)
        } else {
            plain
        };
        values.push(format!(":{parameter}::{type_name}"));
    }
    let values = values.join(", ");
    Ok(match (procedure, returns_set) {
        (true, _) => format!("CALL {target}({values});\n"),
        (false, true) => format!("SELECT * FROM {target}({values});\n"),
        (false, false) => format!("SELECT {target}({values});\n"),
    })
}

/// The object a definition names: `(schema, name)`, unquoted, the schema only when written.
pub fn defined_name(
    engine: EngineKind,
    kind: ObjectKind,
    text: &str,
) -> Option<(Option<String>, String)> {
    let what = keyword(kind);
    let words: Vec<&str> = sql::tokenize(text)
        .into_iter()
        .map(|t| &text[t.range])
        .filter(|w| !w.trim().is_empty() && !w.starts_with("--") && !w.starts_with("/*"))
        .take(12)
        .collect();
    let mut rest = words
        .iter()
        .skip_while(|w| !w.eq_ignore_ascii_case(what))
        .skip(1)
        .skip_while(|w| {
            ["IF", "NOT", "EXISTS"]
                .iter()
                .any(|s| w.eq_ignore_ascii_case(s))
        });
    let unquote = |w: &str| match w.strip_prefix('"').and_then(|w| w.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None if engine == EngineKind::Sqlite => w.to_owned(),
        None => w.to_lowercase(),
    };
    let first = *rest.next()?;
    Some(match rest.next() {
        Some(&".") => (Some(unquote(first)), unquote(rest.next()?)),
        _ => (None, unquote(first)),
    })
}

/// What a new function, procedure or trigger starts as. `table` is the trigger's table and
/// `function` the trigger function it calls, on servers.
pub fn template(
    engine: EngineKind,
    kind: ObjectKind,
    schema: &str,
    table: &str,
) -> Result<String, CompileError> {
    let quote = |n: &str| {
        dialect_for(engine)
            .quote_ident(n)
            .map_err(|e| CompileError::Name(e.to_string()))
    };
    let (s, t) = (quote(schema)?, quote(table)?);
    Ok(match kind {
        ObjectKind::Procedure => format!(
            "CREATE OR REPLACE PROCEDURE {s}.new_procedure(x integer)\nLANGUAGE plpgsql\nAS \
             $$\nBEGIN\n    NULL;\nEND\n$$"
        ),
        ObjectKind::Trigger if engine == EngineKind::Sqlite => {
            format!("CREATE TRIGGER {s}.new_trigger AFTER INSERT ON {t}\nBEGIN\n    SELECT 1;\nEND")
        }
        ObjectKind::Trigger => format!(
            "CREATE OR REPLACE TRIGGER new_trigger\nBEFORE INSERT ON {s}.{t}\nFOR EACH ROW\n\
             EXECUTE FUNCTION {s}.trigger_function()"
        ),
        ObjectKind::Rule => {
            format!("CREATE OR REPLACE RULE new_rule AS\nON DELETE TO {s}.{t}\nDO INSTEAD NOTHING")
        }
        _ => format!(
            "CREATE OR REPLACE FUNCTION {s}.new_function(x integer)\nRETURNS integer\nLANGUAGE \
             plpgsql\nAS $$\nBEGIN\n    RETURN x;\nEND\n$$"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PG: EngineKind = EngineKind::Postgres;

    #[test]
    fn the_editor_starts_from_a_definition_that_replaces() {
        assert_eq!(
            editable(PG, "CREATE FUNCTION f() ...;\n"),
            "CREATE OR REPLACE FUNCTION f() ..."
        );
        assert_eq!(
            editable(PG, "CREATE OR REPLACE FUNCTION f()"),
            "CREATE OR REPLACE FUNCTION f()"
        );
        assert_eq!(
            editable(EngineKind::Sqlite, "CREATE TRIGGER x"),
            "CREATE TRIGGER x"
        );
    }

    #[test]
    fn compile_takes_one_definition_of_the_kind_and_nothing_else() {
        let compile = |kind, text| compile(PG, kind, "s", "f", true, text);
        let ok = "CREATE OR REPLACE FUNCTION s.f() RETURNS int LANGUAGE sql AS $$ SELECT 1; $$;\n";
        let statements = compile(ObjectKind::Function, ok).expect("compiles");
        assert_eq!(statements.len(), 1);
        assert!(ok.starts_with(&statements[0].sql));
        for bad in [
            "DROP TABLE t",
            "CREATE TABLE function (a int)",
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'select 1'; DROP TABLE t",
            "",
        ] {
            assert!(compile(ObjectKind::Function, bad).is_err(), "{bad}");
        }
        assert!(
            compile(
                ObjectKind::Trigger,
                "CREATE CONSTRAINT TRIGGER x AFTER INSERT ON t"
            )
            .is_ok()
        );
    }

    #[test]
    fn a_sqlite_trigger_that_exists_is_dropped_first() {
        let text = "CREATE TRIGGER x AFTER INSERT ON t BEGIN SELECT 1; SELECT 2; END";
        let statements = compile(
            EngineKind::Sqlite,
            ObjectKind::Trigger,
            "main",
            "x",
            true,
            text,
        )
        .expect("compiles");
        assert_eq!(statements.len(), 2);
        assert_eq!(statements[0].sql, "DROP TRIGGER \"main\".\"x\"");
        assert_eq!(statements[1].sql, text);
    }

    #[test]
    fn a_call_names_a_parameter_of_each_input() {
        let call = |procedure, set, args| {
            call_script(PG, procedure, set, "s", "f", args).expect("written")
        };
        assert_eq!(
            call(false, false, "(x integer, y double precision DEFAULT 1.5)"),
            "SELECT \"s\".\"f\"(:x::integer, :y::double precision);\n"
        );
        assert_eq!(
            call(true, false, "(INOUT a integer, OUT b text, integer)"),
            "CALL \"s\".\"f\"(:a::integer, NULL::text, :p3::integer);\n"
        );
        assert_eq!(call(false, true, "()"), "SELECT * FROM \"s\".\"f\"();\n");
    }

    #[test]
    fn the_name_a_definition_gives_is_read() {
        let name = |kind, text| defined_name(PG, kind, text);
        let owned = |s: &str| s.to_owned();
        assert_eq!(
            name(
                ObjectKind::Function,
                "CREATE OR REPLACE FUNCTION s.\"Odd Name\"(x int)"
            ),
            Some((Some(owned("s")), owned("Odd Name")))
        );
        assert_eq!(
            name(
                ObjectKind::Trigger,
                "CREATE TRIGGER IF NOT EXISTS Audit BEFORE INSERT"
            ),
            Some((None, owned("audit")))
        );
        assert_eq!(name(ObjectKind::Function, "DROP TABLE t"), None);
    }

    #[test]
    fn a_new_object_starts_from_a_definition_compile_accepts() {
        for engine in [PG, EngineKind::Cockroach, EngineKind::Sqlite] {
            for kind in [
                ObjectKind::Function,
                ObjectKind::Procedure,
                ObjectKind::Trigger,
            ] {
                if engine == EngineKind::Sqlite && kind != ObjectKind::Trigger {
                    continue;
                }
                let text = template(engine, kind, "s", "t").expect("written");
                compile(engine, kind, "s", "x", false, &text).expect("accepted");
            }
        }
    }
}
