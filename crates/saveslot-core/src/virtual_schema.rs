//! Virtual foreign keys and columns (Phase 14p, ADR-069): relationships and computed columns that
//! exist only in SaveSlot. They are never part of a [`TableDescription`](crate::TableDescription)
//! or of the object model, so editing, diffing and generated SQL never see them.

use saveslot_sql::{SyntaxKind, TokenKind, parse, tokenize_with};
use serde::{Deserialize, Serialize};

use crate::EngineKind;
use crate::script::sql_dialect;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualForeignKey {
    pub database: String,
    pub schema: String,
    pub table: String,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

impl VirtualForeignKey {
    /// What it is called where a real key shows its constraint name.
    pub fn name(&self) -> String {
        format!(
            "(virtual) {} → {}.{}",
            self.columns.join(", "),
            self.ref_schema,
            self.ref_table
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualColumn {
    pub database: String,
    pub schema: String,
    pub table: String,
    pub name: String,
    pub expression: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualSchema {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub foreign_keys: Vec<VirtualForeignKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<VirtualColumn>,
}

impl VirtualSchema {
    pub fn is_empty(&self) -> bool {
        self.foreign_keys.is_empty() && self.columns.is_empty()
    }

    /// The columns declared on one table.
    pub fn columns_of(&self, database: &str, schema: &str, table: &str) -> Vec<&VirtualColumn> {
        self.columns
            .iter()
            .filter(|c| c.database == database && c.schema == schema && c.table == table)
            .collect()
    }

    /// What refers to a table or column of `database` that is not there. `columns_of` gives a
    /// table's column names, or `None` when there is no such table.
    pub fn problems(
        &self,
        database: &str,
        columns_of: impl Fn(&str, &str) -> Option<Vec<String>>,
    ) -> Vec<String> {
        let mut out = Vec::new();
        let mut check = |what: &str, schema: &str, table: &str, columns: &[String]| {
            let Some(found) = columns_of(schema, table) else {
                out.push(format!("{what}: there is no table {schema}.{table}."));
                return;
            };
            for c in columns.iter().filter(|c| !found.contains(c)) {
                out.push(format!("{what}: {schema}.{table} has no column {c}."));
            }
        };
        for k in self.foreign_keys.iter().filter(|k| k.database == database) {
            let what = format!("Virtual key {}.{} {}", k.schema, k.table, k.name());
            check(&what, &k.schema, &k.table, &k.columns);
            check(&what, &k.ref_schema, &k.ref_table, &k.ref_columns);
        }
        for c in self.columns.iter().filter(|c| c.database == database) {
            let what = format!("Virtual column {}.{}.{}", c.schema, c.table, c.name);
            check(&what, &c.schema, &c.table, &[]);
        }
        out
    }
}

/// Refuses anything but exactly one expression, so that nothing else can ride along with it in
/// the query it is put into.
pub fn validate_expression(engine: EngineKind, expression: &str) -> Result<(), &'static str> {
    const NOT_ONE: &str = "Enter one SQL expression.";
    if expression.trim().is_empty() {
        return Err(NOT_ONE);
    }
    let dialect = sql_dialect(engine);
    // With the wrapper's closing parenthesis, an unterminated string or comment swallows it.
    let wrapped = format!("({expression}\n)");
    let tokens: Vec<_> = tokenize_with(&wrapped, dialect.lex_config())
        .into_iter()
        .filter(|t| t.kind != TokenKind::Whitespace)
        .collect();
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate() {
        let text = wrapped.get(t.range.clone()).unwrap_or_default();
        match t.kind {
            TokenKind::LineComment | TokenKind::BlockComment => {
                return Err("Comments are not allowed in the expression.");
            }
            TokenKind::Semicolon | TokenKind::Param => return Err(NOT_ONE),
            _ => {}
        }
        match text {
            "(" => depth += 1,
            ")" => {
                depth = depth.checked_sub(1).ok_or(NOT_ONE)?;
                // The first parenthesis closes at the very end, not before.
                if depth == 0 && i + 1 != tokens.len() {
                    return Err(NOT_ONE);
                }
            }
            "," if depth == 1 => return Err(NOT_ONE),
            _ => {}
        }
    }
    if depth != 0 {
        return Err(NOT_ONE);
    }
    let parsed = parse(&format!("SELECT {wrapped}"), dialect);
    let opaque = parsed
        .syntax()
        .descendants()
        .any(|n| n.kind() == SyntaxKind::OPAQUE_STMT);
    if opaque || !parsed.errors().is_empty() {
        return Err(NOT_ONE);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENGINES: [EngineKind; 3] = [
        EngineKind::Postgres,
        EngineKind::Cockroach,
        EngineKind::Sqlite,
    ];

    #[test]
    fn only_one_expression_is_accepted() {
        for engine in ENGINES {
            for good in [
                "a + b",
                "coalesce(name, 'x, y')",
                "')'",
                "(SELECT count(*) FROM t WHERE t.a = 1)",
                "CASE WHEN a > 0 THEN 'yes' END",
            ] {
                assert_eq!(
                    validate_expression(engine, good),
                    Ok(()),
                    "{engine:?} {good}"
                );
            }
            for bad in [
                "",
                "1 --",
                "1; DROP TABLE t",
                "a, b",
                "1) x (",
                "1), (2",
                "'open",
                "/* open",
                "a b c +",
            ] {
                assert!(
                    validate_expression(engine, bad).is_err(),
                    "{engine:?} accepted {bad:?}"
                );
            }
        }
    }

    #[test]
    fn missing_tables_and_columns_are_reported() {
        let key = VirtualForeignKey {
            database: "db".into(),
            schema: "s".into(),
            table: "child".into(),
            columns: vec!["gone".into()],
            ref_schema: "s".into(),
            ref_table: "nowhere".into(),
            ref_columns: vec!["id".into()],
        };
        let schema = VirtualSchema {
            foreign_keys: vec![key],
            columns: Vec::new(),
        };
        let columns = |_: &str, table: &str| (table == "child").then(|| vec!["id".to_owned()]);
        let found = schema.problems("db", columns);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(schema.problems("other", columns).is_empty());
    }
}
