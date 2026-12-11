//! Bulk editing (Phase 12h, ADR-042): reading pasted spreadsheet text, placing it on the grid or
//! mapping it to columns for new rows, the values a cloned row starts with, and the one-row change
//! sets auto-submit applies. Pure functions; the grid turns their output into `CellInput`s.

use std::collections::BTreeMap;

use thiserror::Error;

use crate::copy::CellRange;
use crate::describe::{Generated, TableDescription};
use crate::edit::{CellInput, ChangeRef, ChangeSet};

// ---- parsing ------------------------------------------------------------------------------------

/// Pasted text as rows of fields. `None` is an empty, unquoted field (pasted as NULL); a quoted
/// empty field (`""`) is an empty string. Rows may differ in length.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PasteGrid {
    pub rows: Vec<Vec<Option<String>>>,
}

impl PasteGrid {
    /// The longest row's length.
    pub fn width(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }

    pub fn height(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.iter().all(|r| r.is_empty())
    }

    /// The grid without its first row (after a header was recognised).
    pub fn without_first_row(&self) -> PasteGrid {
        PasteGrid {
            rows: self.rows.iter().skip(1).cloned().collect(),
        }
    }
}

/// Fields separated by `sep`, rows by `\n`, `\r\n` or `\r`. A field starting with `"` is quoted:
/// `""` inside it is one quote and separators and line breaks are kept; text after the closing
/// quote is kept as written. A final line break does not start a row.
fn split(text: &str, sep: char) -> PasteGrid {
    let mut rows = Vec::new();
    let mut row: Vec<Option<String>> = Vec::new();
    let mut chars = text.chars().peekable();
    // At least one field has started on the current line (so an empty line is one NULL field).
    let mut line_started = false;
    loop {
        let Some(&first) = chars.peek() else {
            if line_started {
                rows.push(std::mem::take(&mut row));
            }
            break;
        };
        line_started = true;
        let mut field = String::new();
        let mut quoted = false;
        if first == '"' {
            quoted = true;
            chars.next();
            while let Some(c) = chars.next() {
                if c == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        break;
                    }
                } else {
                    field.push(c);
                }
            }
        }
        let mut end_of_line = false;
        while let Some(&c) = chars.peek() {
            if c == sep {
                chars.next();
                break;
            }
            if c == '\n' || c == '\r' {
                chars.next();
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                end_of_line = true;
                break;
            }
            field.push(c);
            chars.next();
        }
        row.push(if field.is_empty() && !quoted {
            None
        } else {
            Some(field)
        });
        if end_of_line {
            rows.push(std::mem::take(&mut row));
            line_started = false;
        } else if chars.peek().is_none() && text.ends_with(sep) {
            // `a<TAB>` ends with an empty last field.
            row.push(None);
        }
    }
    PasteGrid { rows }
}

/// Pasted text as a grid. Tab-separated when it contains a tab (what spreadsheets and SaveSlot's
/// own Copy put on the clipboard); comma-separated when every line splits into the same number
/// (two or more) of CSV fields; otherwise one column, a line per row.
pub fn parse_paste(text: &str) -> PasteGrid {
    if text.contains('\t') {
        return split(text, '\t');
    }
    if text.contains(',') {
        let csv = split(text, ',');
        let widths: Vec<usize> = csv
            .rows
            .iter()
            .filter(|r| r.iter().any(Option::is_some))
            .map(Vec::len)
            .collect();
        if widths.first().is_some_and(|w| *w >= 2) && widths.iter().all(|w| *w == widths[0]) {
            return csv;
        }
    }
    split(text, '\t')
}

// ---- placing on existing rows --------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    pub row: usize,
    pub col: usize,
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PasteError {
    #[error("The clipboard holds no text to paste.")]
    Empty,
    #[error(
        "The pasted text has {columns} columns but only {available} fit from the selected column."
    )]
    TooWide { columns: usize, available: usize },
    #[error(
        "The pasted text has {rows} rows but only {available} rows are below the selected cell. Paste the rest as new rows."
    )]
    TooTall { rows: usize, available: usize },
}

/// Where each pasted value goes on a grid of `rows` × `cols` display cells. A single value fills
/// every selected cell; anything else starts at the selection's top-left cell, one cell per field.
pub fn place(
    grid: &PasteGrid,
    selection: CellRange,
    rows: usize,
    cols: usize,
) -> Result<Vec<Placement>, PasteError> {
    if grid.is_empty() {
        return Err(PasteError::Empty);
    }
    if grid.width() == 1 && grid.height() == 1 && selection.cell_count() > 1 {
        let value = grid.rows[0][0].clone();
        return Ok(selection
            .row_range()
            .flat_map(|row| {
                let value = value.clone();
                selection.col_range().map(move |col| Placement {
                    row,
                    col,
                    value: value.clone(),
                })
            })
            .collect());
    }
    let (top, left) = (selection.rows.0, selection.cols.0);
    let available_cols = cols.saturating_sub(left);
    if grid.width() > available_cols {
        return Err(PasteError::TooWide {
            columns: grid.width(),
            available: available_cols,
        });
    }
    let available_rows = rows.saturating_sub(top);
    if grid.height() > available_rows {
        return Err(PasteError::TooTall {
            rows: grid.height(),
            available: available_rows,
        });
    }
    Ok(grid
        .rows
        .iter()
        .enumerate()
        .flat_map(|(r, fields)| {
            fields.iter().enumerate().map(move |(c, v)| Placement {
                row: top + r,
                col: left + c,
                value: v.clone(),
            })
        })
        .collect())
}

/// The fields of one pasted row as cell inputs: NULL for `None`.
pub fn input_of(value: Option<String>) -> CellInput {
    value.map_or(CellInput::Null, CellInput::Value)
}

// ---- mapping to new rows ------------------------------------------------------------------------

/// How pasted columns map onto the table's writable columns for new rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnMapping {
    /// The first pasted row names columns and is not inserted.
    pub header: bool,
    /// For each pasted column, the index of the target column (`None`: skipped).
    pub targets: Vec<Option<usize>>,
}

impl ColumnMapping {
    /// Whether the user should confirm the mapping first: a header was recognised, or the pasted
    /// width differs from the number of columns.
    pub fn needs_review(&self, columns: usize) -> bool {
        self.header || self.targets.len() != columns
    }
}

/// Map pasted columns to `columns` (the writable column names, in grid order). A first row whose
/// fields all name columns (ignoring case) is a header and maps by name; otherwise columns map by
/// position, extra pasted columns are skipped.
pub fn map_columns(grid: &PasteGrid, columns: &[String]) -> ColumnMapping {
    let find = |name: &str| columns.iter().position(|c| c.eq_ignore_ascii_case(name));
    if let Some(first) = grid.rows.first()
        && grid.height() > 1
        && first.iter().any(Option::is_some)
        && first
            .iter()
            .all(|f| f.as_deref().is_some_and(|n| find(n.trim()).is_some()))
    {
        return ColumnMapping {
            header: true,
            targets: first
                .iter()
                .map(|f| f.as_deref().and_then(|n| find(n.trim())))
                .collect(),
        };
    }
    ColumnMapping {
        header: false,
        targets: (0..grid.width())
            .map(|i| (i < columns.len()).then_some(i))
            .collect(),
    }
}

/// The new rows' values: one map per pasted row (after the header), keyed by column name. Fields a
/// row does not have, and skipped columns, are left out (the server default applies).
pub fn new_rows(
    grid: &PasteGrid,
    mapping: &ColumnMapping,
    columns: &[String],
) -> Vec<BTreeMap<String, CellInput>> {
    let body = if mapping.header {
        grid.without_first_row()
    } else {
        grid.clone()
    };
    body.rows
        .into_iter()
        .map(|fields| {
            fields
                .into_iter()
                .enumerate()
                .filter_map(|(i, v)| {
                    let target = (*mapping.targets.get(i)?)?;
                    Some((columns.get(target)?.clone(), input_of(v)))
                })
                .collect()
        })
        .collect()
}

// ---- clone row ----------------------------------------------------------------------------------

/// The values a cloned row starts with: every column of `values` except the row identity, identity
/// and generated columns, which are left to their defaults (or for the user to fill).
pub fn clone_values(
    desc: &TableDescription,
    values: &[(String, Option<String>)],
) -> BTreeMap<String, CellInput> {
    let identity = desc.row_identity.columns().unwrap_or(&[]);
    values
        .iter()
        .filter(|(name, _)| !identity.contains(name))
        .filter(|(name, _)| {
            desc.column(name)
                .is_some_and(|c| c.generated == Generated::None)
        })
        .map(|(name, v)| (name.clone(), input_of(v.clone())))
        .collect()
}

// ---- auto-submit ----------------------------------------------------------------------------------

/// A change set holding only the change `r` of `changes` (empty when there is none), so it can be
/// planned and applied on its own.
pub fn only(changes: &ChangeSet, r: &ChangeRef) -> ChangeSet {
    let mut one = ChangeSet::new();
    match r {
        ChangeRef::Update(key) => {
            if let Some(u) = changes.update(key) {
                for (col, input) in &u.set {
                    let original = u.original.get(col).cloned().flatten();
                    let _ = one.set_cell(key, col, original, input.clone());
                }
            }
        }
        ChangeRef::Delete(key) => {
            if let Some((_, d)) = changes.deletes().find(|(k, _)| *k == key) {
                one.mark_delete(key, d.originals.clone());
            }
        }
        ChangeRef::Insert(id) => {
            if let Some(row) = changes.new_row(*id) {
                one.restore_new_row(*id, row.clone());
            }
        }
    }
    one
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::describe::{ColumnDef, RowIdentity};
    use crate::model::ObjectRef;
    use crate::schema::RelationKind;

    fn s(v: &str) -> Option<String> {
        Some(v.to_owned())
    }

    #[test]
    fn tsv_and_csv_are_recognised_with_quotes_and_line_breaks() {
        let g = parse_paste("a\t\"b\tc\"\t\n\"multi\nline\"\t\"\"\tx\r\n");
        assert_eq!(
            g.rows,
            vec![
                vec![s("a"), s("b\tc"), None],
                vec![s("multi\nline"), s(""), s("x")]
            ]
        );
        let c = parse_paste("1,\"x, y\",\"say \"\"hi\"\"\"\n2,z,");
        assert_eq!(
            c.rows,
            vec![
                vec![s("1"), s("x, y"), s("say \"hi\"")],
                vec![s("2"), s("z"), None]
            ]
        );
        assert_eq!(
            parse_paste("one, two\nthree").rows,
            vec![vec![s("one, two")], vec![s("three")]],
            "uneven commas: one column"
        );
        assert_eq!(
            parse_paste("é\n").rows,
            vec![vec![s("é")]],
            "a final line break adds no row"
        );
        assert_eq!(
            parse_paste("a\n\nb").rows,
            vec![vec![s("a")], vec![None], vec![s("b")]]
        );
        assert!(parse_paste("").is_empty());
    }

    #[test]
    fn pasted_blocks_land_at_the_selection_and_single_values_fill_it() {
        let g = parse_paste("1\t2\n3\t4");
        let sel = CellRange::single((5, 1));
        let p = place(&g, sel, 10, 4).unwrap();
        assert_eq!(
            p.iter().map(|p| (p.row, p.col)).collect::<Vec<_>>(),
            [(5, 1), (5, 2), (6, 1), (6, 2)]
        );
        assert_eq!(
            place(&g, CellRange::single((5, 3)), 10, 4),
            Err(PasteError::TooWide {
                columns: 2,
                available: 1
            })
        );
        assert_eq!(
            place(&g, CellRange::single((9, 0)), 10, 4),
            Err(PasteError::TooTall {
                rows: 2,
                available: 1
            })
        );
        let one = parse_paste("x");
        let fill = place(&one, CellRange::from_corners((0, 0), (2, 1)), 10, 4).unwrap();
        assert_eq!(fill.len(), 6);
        assert!(fill.iter().all(|p| p.value == s("x")));
        assert_eq!(place(&parse_paste(""), sel, 10, 4), Err(PasteError::Empty));
    }

    #[test]
    fn headers_map_by_name_and_other_pastes_by_position() {
        let cols: Vec<String> = ["id", "name", "qty"].map(String::from).to_vec();
        let g = parse_paste("QTY\tname\n5\tfive\n6\tsix");
        let m = map_columns(&g, &cols);
        assert_eq!(
            m,
            ColumnMapping {
                header: true,
                targets: vec![Some(2), Some(1)]
            }
        );
        assert!(m.needs_review(3));
        let rows = new_rows(&g, &m, &cols);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["qty"], CellInput::Value("5".into()));
        assert!(
            !rows[0].contains_key("id"),
            "unmapped columns keep their default"
        );

        let g = parse_paste("1\ta\t9\textra");
        let m = map_columns(&g, &cols);
        assert_eq!(m.targets, vec![Some(0), Some(1), Some(2), None]);
        assert!(m.needs_review(3), "a column too many");
        let g = parse_paste("1\t\t9");
        let m = map_columns(&g, &cols);
        assert!(!m.needs_review(3));
        assert_eq!(new_rows(&g, &m, &cols)[0]["name"], CellInput::Null);
    }

    fn col(name: &str, generated: Generated) -> ColumnDef {
        ColumnDef {
            ordinal: 0,
            name: name.into(),
            type_name: "text".into(),
            type_oid: 25,
            nullable: true,
            default: None,
            generated,
            hidden: false,
            comment: None,
            collation: None,
        }
    }

    #[test]
    fn a_cloned_row_leaves_identity_and_generated_columns_out() {
        let desc = TableDescription {
            object: ObjectRef {
                database: "d".into(),
                schema: "s".into(),
                name: "t".into(),
            },
            kind: RelationKind::Table,
            comment: None,
            columns: vec![
                col("id", Generated::None),
                col("code", Generated::IdentityByDefault),
                col("name", Generated::None),
                col("total", Generated::Stored("a+b".into())),
                col("note", Generated::None),
            ],
            primary_key: None,
            unique_keys: vec![],
            foreign_keys: vec![],
            referenced_by: vec![],
            checks: vec![],
            indexes: vec![],
            partition: None,
            partition_of: None,
            view_definition: None,
            row_identity: RowIdentity::PrimaryKey(vec!["id".into()]),
        };
        let values = [
            ("id", s("1")),
            ("code", s("7")),
            ("name", s("x")),
            ("total", s("3")),
            ("note", None),
        ]
        .map(|(n, v)| (n.to_owned(), v));
        let c = clone_values(&desc, &values);
        assert_eq!(c.keys().collect::<Vec<_>>(), ["name", "note"]);
        assert_eq!(c["note"], CellInput::Null);
    }

    #[test]
    fn one_change_is_split_out_of_a_change_set() {
        let mut cs = ChangeSet::new();
        let k1 = crate::edit::RowKey(vec!["1".into()]);
        let k2 = crate::edit::RowKey(vec!["2".into()]);
        cs.set_cell(&k1, "a", s("old"), CellInput::Value("new".into()))
            .unwrap();
        cs.set_cell(&k2, "a", s("x"), CellInput::Null).unwrap();
        let id = cs.add_row();
        cs.set_new_cell(id, "a", Some(CellInput::Value("v".into())))
            .unwrap();
        let one = only(&cs, &ChangeRef::Update(k1.clone()));
        assert_eq!(one.len(), 1);
        assert_eq!(one.update(&k1), cs.update(&k1));
        let ins = only(&cs, &ChangeRef::Insert(id));
        assert_eq!(ins.new_row(id), cs.new_row(id));
        assert!(only(&cs, &ChangeRef::Delete(k1)).is_empty());
    }

    mod props {
        use proptest::prelude::*;

        use super::*;
        use crate::copy::format_tsv;

        proptest! {
            /// What SaveSlot copies as TSV pastes back as the same values (NULL and the empty
            /// string both copy as an empty field, so both come back as NULL).
            #[test]
            fn copied_tsv_pastes_back(rows in proptest::collection::vec(
                proptest::collection::vec(proptest::option::of("\\PC*"), 2..4), 1..6)
            ) {
                let width = rows[0].len();
                let rows: Vec<Vec<Option<String>>> = rows.into_iter()
                    .map(|mut r| { r.resize(width, None); r })
                    .collect();
                let text = format_tsv(None, &rows);
                let expected: Vec<Vec<Option<String>>> = rows.iter()
                    .map(|r| r.iter().map(|v| v.clone().filter(|s| !s.is_empty())).collect())
                    .collect();
                prop_assert_eq!(split(&text, '\t').rows, expected);
            }

            /// Arbitrary text never panics the parser, and placements stay inside the grid.
            #[test]
            fn arbitrary_pastes_never_panic(text in "\\PC*", r in 0usize..5, c in 0usize..5) {
                let g = parse_paste(&text);
                if let Ok(p) = place(&g, CellRange::single((r, c)), 8, 6) {
                    prop_assert!(p.iter().all(|p| p.row < 8 && p.col < 6));
                }
            }
        }
    }
}
