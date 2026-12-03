//! Clipboard formats (TSV, CSV, JSON, SQL `IN (…)`) and rectangular range math.

use std::ops::RangeInclusive;

use crate::display::TypeClass;

/// A rectangular cell range, inclusive on both ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellRange {
    pub rows: (usize, usize),
    pub cols: (usize, usize),
}

impl CellRange {
    /// From an anchor and a focus cell in any relative position.
    pub fn from_corners(anchor: (usize, usize), focus: (usize, usize)) -> Self {
        Self {
            rows: (anchor.0.min(focus.0), anchor.0.max(focus.0)),
            cols: (anchor.1.min(focus.1), anchor.1.max(focus.1)),
        }
    }

    pub fn single(cell: (usize, usize)) -> Self {
        Self::from_corners(cell, cell)
    }

    pub fn contains(&self, row: usize, col: usize) -> bool {
        (self.rows.0..=self.rows.1).contains(&row) && (self.cols.0..=self.cols.1).contains(&col)
    }

    pub fn row_range(&self) -> RangeInclusive<usize> {
        self.rows.0..=self.rows.1
    }

    pub fn col_range(&self) -> RangeInclusive<usize> {
        self.cols.0..=self.cols.1
    }

    pub fn cell_count(&self) -> usize {
        (self.rows.1 - self.rows.0 + 1) * (self.cols.1 - self.cols.0 + 1)
    }
}

/// Move a cell by `(dr, dc)`, clamped to the table bounds.
pub fn step_cell(
    cell: (usize, usize),
    delta: (isize, isize),
    rows: usize,
    cols: usize,
) -> (usize, usize) {
    let clamp = |v: usize, d: isize, max: usize| {
        (v as isize + d).clamp(0, max.saturating_sub(1) as isize) as usize
    };
    (clamp(cell.0, delta.0, rows), clamp(cell.1, delta.1, cols))
}

/// A value for copying: `None` is SQL NULL.
pub type CopyValue = Option<String>;

fn spreadsheet_field(s: &str, sep: char) -> String {
    if s.contains([sep, '\n', '\r', '"']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

fn delimited(headers: Option<&[String]>, rows: &[Vec<CopyValue>], sep: char, eol: &str) -> String {
    let mut lines = Vec::new();
    let join = |it: Vec<String>| it.join(&sep.to_string());
    if let Some(h) = headers {
        lines.push(join(h.iter().map(|s| spreadsheet_field(s, sep)).collect()));
    }
    for r in rows {
        lines.push(join(
            r.iter()
                .map(|v| spreadsheet_field(v.as_deref().unwrap_or(""), sep))
                .collect(),
        ));
    }
    lines.join(eol)
}

/// Tab separated; fields with tabs, newlines or quotes are quoted so spreadsheets paste them into
/// one cell. NULL becomes an empty string.
pub fn format_tsv(headers: Option<&[String]>, rows: &[Vec<CopyValue>]) -> String {
    delimited(headers, rows, '\t', "\n")
}

/// RFC 4180 style CSV.
pub fn format_csv(headers: Option<&[String]>, rows: &[Vec<CopyValue>]) -> String {
    delimited(headers, rows, ',', "\r\n")
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// Array of objects. Numbers and booleans keep their JSON types; NULL is `null`.
pub fn format_json(headers: &[String], classes: &[TypeClass], rows: &[Vec<CopyValue>]) -> String {
    let objs: Vec<String> = rows
        .iter()
        .map(|r| {
            let fields: Vec<String> = headers
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let v = match r.get(i).and_then(|v| v.as_deref()) {
                        None => "null".to_owned(),
                        Some(s) => match classes.get(i).copied().unwrap_or(TypeClass::Text) {
                            TypeClass::Number if is_json_number(s) => s.to_owned(),
                            TypeClass::Bool if matches!(s, "t" | "true") => "true".to_owned(),
                            TypeClass::Bool if matches!(s, "f" | "false") => "false".to_owned(),
                            TypeClass::Json
                                if serde_json::from_str::<serde::de::IgnoredAny>(s).is_ok() =>
                            {
                                s.to_owned()
                            }
                            _ => json_string(s),
                        },
                    };
                    format!("{}: {v}", json_string(h))
                })
                .collect();
            format!("  {{{}}}", fields.join(", "))
        })
        .collect();
    if objs.is_empty() {
        "[]".to_owned()
    } else {
        format!("[\n{}\n]", objs.join(",\n"))
    }
}

fn is_json_number(s: &str) -> bool {
    serde_json::from_str::<serde_json::Number>(s).is_ok()
}

/// `('a', 'b', 3)` for a single column. NULLs are skipped (they never match `IN`).
pub fn format_sql_in_list(class: TypeClass, values: &[CopyValue]) -> String {
    let items: Vec<String> = values
        .iter()
        .flatten()
        .map(|v| match class {
            TypeClass::Number if is_json_number(v) || v.eq_ignore_ascii_case("nan") => v.clone(),
            TypeClass::Bool => {
                if matches!(v.as_str(), "t" | "true") {
                    "true".into()
                } else {
                    "false".into()
                }
            }
            _ => format!("'{}'", v.replace('\'', "''")),
        })
        .collect();
    format!("({})", items.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> CopyValue {
        Some(s.to_owned())
    }

    #[test]
    fn range_math() {
        let r = CellRange::from_corners((5, 3), (2, 7));
        assert_eq!((r.rows, r.cols), ((2, 5), (3, 7)));
        assert!(r.contains(2, 7) && r.contains(5, 3) && !r.contains(6, 3) && !r.contains(3, 8));
        assert_eq!(r.cell_count(), 4 * 5);
        assert_eq!(CellRange::single((1, 1)).cell_count(), 1);
        assert_eq!(step_cell((0, 0), (-1, -1), 10, 3), (0, 0));
        assert_eq!(step_cell((9, 2), (1, 1), 10, 3), (9, 2));
        assert_eq!(step_cell((4, 1), (1, -1), 10, 3), (5, 0));
    }

    #[test]
    fn tsv_quotes_tabs_newlines_and_quotes_and_nulls_are_empty() {
        let rows = vec![
            vec![v("plain"), v("has\ttab"), None],
            vec![v("line1\nline2"), v("say \"hi\""), v("")],
        ];
        assert_eq!(
            format_tsv(None, &rows),
            "plain\t\"has\ttab\"\t\n\"line1\nline2\"\t\"say \"\"hi\"\"\"\t"
        );
        let h = vec!["a".to_owned(), "b c".to_owned(), "d".to_owned()];
        assert!(format_tsv(Some(&h), &rows).starts_with("a\tb c\td\nplain"));
    }

    #[test]
    fn a_3x4_range_round_trips_through_tsv() {
        let rows: Vec<Vec<CopyValue>> = (0..3)
            .map(|r| (0..4).map(|c| v(&format!("r{r}c{c}"))).collect())
            .collect();
        let t = format_tsv(None, &rows);
        assert_eq!(t.lines().count(), 3);
        assert!(t.lines().all(|l| l.split('\t').count() == 4));
    }

    #[test]
    fn csv_escaping() {
        let rows = vec![vec![v("a,b"), v("q\"x"), None, v("l1\r\nl2")]];
        assert_eq!(format_csv(None, &rows), "\"a,b\",\"q\"\"x\",,\"l1\r\nl2\"");
    }

    #[test]
    fn json_types_and_null() {
        let h = vec![
            "id".to_owned(),
            "ok".to_owned(),
            "name".to_owned(),
            "doc".to_owned(),
            "gone".to_owned(),
        ];
        let c = [
            TypeClass::Number,
            TypeClass::Bool,
            TypeClass::Text,
            TypeClass::Json,
            TypeClass::Text,
        ];
        let rows = vec![vec![v("7"), v("t"), v("a\"b"), v("{\"x\": 1}"), None]];
        assert_eq!(
            format_json(&h, &c, &rows),
            "[\n  {\"id\": 7, \"ok\": true, \"name\": \"a\\\"b\", \"doc\": {\"x\": 1}, \"gone\": null}\n]"
        );
        assert_eq!(format_json(&h, &c, &[]), "[]");
        // A "number" that is not valid JSON (NaN) is quoted.
        assert!(
            format_json(&["n".to_owned()], &[TypeClass::Number], &[vec![v("NaN")]])
                .contains("\"NaN\"")
        );
    }

    #[test]
    fn sql_in_list() {
        assert_eq!(
            format_sql_in_list(TypeClass::Number, &[v("1"), None, v("2.5")]),
            "(1, 2.5)"
        );
        assert_eq!(
            format_sql_in_list(TypeClass::Text, &[v("it's"), v("x")]),
            "('it''s', 'x')"
        );
        assert_eq!(
            format_sql_in_list(TypeClass::Bool, &[v("t"), v("f")]),
            "(true, false)"
        );
        assert_eq!(format_sql_in_list(TypeClass::Text, &[]), "()");
    }
}
