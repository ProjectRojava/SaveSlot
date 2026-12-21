//! Inputs shared by the benchmarks and the release-mode threshold tests (Phase 11m), so both
//! measure the same thing.

use std::fmt::Write as _;
use std::sync::Arc;

use saveslot_sql::Dialect;

use crate::{Analysis, FileContext, ModelSnapshot};

/// A file of at least 50 000 lines made of varied, realistic statements.
pub fn fifty_thousand_lines() -> String {
    let mut out = String::new();
    let mut lines = 0;
    let mut i = 0;
    while lines < 50_000 {
        let block = format!(
            "-- statement {i}\nSELECT t.id, t.name, count(*) OVER (PARTITION BY t.kind) AS n,\n       \
             coalesce(u.email, 'none') AS email\n  FROM schema_{:02}.table_{:02}_{:05} t\n  \
             LEFT JOIN schema_{:02}.table_{:02}_{:05} u ON u.id = t.id\n WHERE t.id > {i}\n   \
             AND t.name LIKE 'a%'\n ORDER BY t.id DESC\n LIMIT 100;\n\n\
             INSERT INTO schema_00.table_00_00000 (id, name) VALUES ({i}, 'x') ON CONFLICT (id) DO NOTHING;\n\n",
            i % 40,
            i % 40,
            i % 250,
            (i + 1) % 40,
            (i + 1) % 40,
            (i + 1) % 250,
        );
        lines += block.matches('\n').count();
        out.push_str(&block);
        i += 1;
    }
    out
}

/// One 200-line `SELECT` joining sixty tables of the large model.
pub fn big_statement() -> String {
    let mut sql = String::from("select\n");
    for i in 0..60 {
        let _ = writeln!(sql, "  t{i}.col_1,\n  t{i}.col_2 as c{i},");
    }
    sql.push_str("  1\n");
    for i in 0..60 {
        let (s, t) = (i % 40, i / 40);
        let _ = writeln!(
            sql,
            "{} schema_{s:02}.table_{s:02}_{t:05} t{i}{}",
            if i == 0 { "from" } else { "join" },
            if i == 0 {
                String::new()
            } else {
                format!(" on t{i}.id = t{}.id", i - 1)
            }
        );
    }
    sql
}

pub fn analysis_for(sql: &str, model: Arc<ModelSnapshot>) -> Analysis {
    Analysis::new(sql, Dialect::Postgres, model, FileContext::default())
}

/// A statement with the caret after `t.` and the byte offset of the caret.
pub fn completion_point(model: Arc<ModelSnapshot>) -> (Analysis, usize) {
    let sql = "select t. from schema_00.table_00_00000 t where t.id = 1";
    let offset = "select t.".len();
    (analysis_for(sql, model), offset)
}

/// The statements a MySQL session completes in: a column after `t.` and a table after `FROM`,
/// the second of which walks every schema of the model. `schema` is the current database.
pub fn mysql_completion_points(
    model: Arc<ModelSnapshot>,
    schema: &str,
    table: &str,
) -> Vec<(Analysis, usize)> {
    let dialect = Dialect::MySql(saveslot_sql::MySqlSyntax::default());
    let context = || FileContext {
        name_rules: Some(saveslot_core::NameRules {
            lower_case_table_names: 0,
            default_schema: Some(schema.to_owned()),
        }),
        ..FileContext::default()
    };
    let columns = format!("select t. from {schema}.{table} t where t.id = 1");
    let tables = "select * from ".to_owned();
    [(columns, "select t.".len()), (tables.clone(), tables.len())]
        .into_iter()
        .map(|(sql, at)| (Analysis::new(&sql, dialect, model.clone(), context()), at))
        .collect()
}
