//! What a streaming export session sends, and the statement checks for query exports. The file
//! formats and the pipeline that writes them live in `saveslot-transfer` (ADR-049).

use crate::model::{Cell, ColumnMeta};
use crate::sql::{is_cursorable, split, unsupported_reason};

/// What a streaming export session sends to the consumer.
#[derive(Debug)]
pub enum StreamEvent {
    /// Always first: the result columns.
    Columns(Vec<ColumnMeta>),
    Rows(Vec<Vec<Cell>>),
    /// All rows were sent.
    Done,
    Failed(crate::error::CoreError),
}

// ---- Statement checks ----------------------------------------------------------------------------

/// Why `sql` cannot be exported, if it cannot: exactly one row-returning statement is required.
pub fn export_statement_problem(sql: &str) -> Option<String> {
    let spans = split(sql);
    match spans.len() {
        0 => return Some("There is no statement to export.".into()),
        1 => {}
        n => {
            return Some(format!(
                "Export needs a single statement, but the script has {n}. Select one statement and try again."
            ));
        }
    }
    let text = spans[0].text(sql);
    if let Some(r) = unsupported_reason(text) {
        return Some(r.into());
    }
    if !is_cursorable(&spans[0].first_keyword) {
        return Some(format!(
            "Only statements that return rows can be exported ({} does not).",
            if spans[0].first_keyword.is_empty() {
                "this statement"
            } else {
                &spans[0].first_keyword
            }
        ));
    }
    None
}

/// The statement text as the exporter runs it: one statement, no trailing `;`.
pub fn export_statement_text(sql: &str) -> Option<String> {
    let spans = split(sql);
    (spans.len() == 1).then(|| spans[0].text(sql).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_for_export_are_single_and_row_returning() {
        assert!(export_statement_problem("select 1").is_none());
        assert!(export_statement_problem("with a as (select 1) select * from a;").is_none());
        assert!(
            export_statement_problem("select 1; select 2")
                .unwrap()
                .contains("2")
        );
        assert!(
            export_statement_problem("delete from t")
                .unwrap()
                .contains("DELETE")
        );
        assert!(export_statement_problem("  -- nothing\n").is_some());
        assert_eq!(
            export_statement_text("select 1;\n").as_deref(),
            Some("select 1")
        );
    }
}
