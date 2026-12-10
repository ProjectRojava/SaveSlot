//! Comparing two sets of rows (Phase 12k, ADR-045): rows are matched by chosen key columns or by
//! position, then reported as the same, changed (with the changed cells), added or removed. The
//! result is aligned for a side-by-side view: left rows keep their order, right rows keep theirs,
//! and a right-only row sits after the last row it follows on the right.
//!
//! Columns are matched by name (the k-th column of a name on the left with the k-th of that name
//! on the right); a column on one side only is shown but not compared. Cells compare by their
//! text exactly, NULL equal to NULL: `1.0` and `1.00` differ, as the server sent them.

use std::collections::{HashMap, VecDeque};

use thiserror::Error;

use crate::model::Cell;

/// One side of a comparison.
#[derive(Debug, Clone, Copy)]
pub struct DiffSide<'a> {
    pub columns: &'a [String],
    pub rows: &'a [Vec<Cell>],
}

/// How rows are paired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffMatch {
    /// Row `i` with row `i`.
    Position,
    /// Rows with the same values in these columns (by name, on both sides).
    Key(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DiffError {
    #[error("choose at least one key column")]
    EmptyKey,
    #[error("the key column {name} is not in the {side} result")]
    UnknownKeyColumn { name: String, side: &'static str },
    #[error("the key column {name} appears more than once in the {side} result")]
    AmbiguousKeyColumn { name: String, side: &'static str },
}

/// A column of the comparison and where it is on each side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffColumn {
    pub name: String,
    pub left: Option<usize>,
    pub right: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowChange {
    Same,
    Changed,
    /// Only on the right.
    Added,
    /// Only on the left.
    Removed,
}

/// One aligned line of the comparison.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRow {
    pub change: RowChange,
    pub left: Option<usize>,
    pub right: Option<usize>,
    /// Indices into [`RowDiff::columns`] whose cells differ (for `Changed` rows).
    pub changed: Vec<usize>,
}

impl DiffRow {
    pub fn is_difference(&self) -> bool {
        self.change != RowChange::Same
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffSummary {
    pub same: usize,
    pub changed: usize,
    pub added: usize,
    pub removed: usize,
    /// Rows whose key was already seen on their side (matched in order of appearance).
    pub duplicate_keys: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowDiff {
    pub columns: Vec<DiffColumn>,
    pub rows: Vec<DiffRow>,
    pub summary: DiffSummary,
}

/// Columns by name: left order, then right-only columns in right order.
fn match_columns(left: &[String], right: &[String]) -> Vec<DiffColumn> {
    let mut right_by_name: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (i, n) in right.iter().enumerate() {
        right_by_name.entry(n.as_str()).or_default().push_back(i);
    }
    let mut used = vec![false; right.len()];
    let mut cols: Vec<DiffColumn> = left
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let r = right_by_name
                .get_mut(n.as_str())
                .and_then(VecDeque::pop_front);
            if let Some(r) = r {
                used[r] = true;
            }
            DiffColumn {
                name: n.clone(),
                left: Some(i),
                right: r,
            }
        })
        .collect();
    cols.extend(
        right
            .iter()
            .enumerate()
            .filter(|(i, _)| !used[*i])
            .map(|(i, n)| DiffColumn {
                name: n.clone(),
                left: None,
                right: Some(i),
            }),
    );
    cols
}

/// Position of each key column on one side.
fn key_positions(
    columns: &[String],
    key: &[String],
    side: &'static str,
) -> Result<Vec<usize>, DiffError> {
    key.iter()
        .map(|k| {
            let mut found = columns.iter().enumerate().filter(|(_, c)| *c == k);
            let (i, _) = found.next().ok_or_else(|| DiffError::UnknownKeyColumn {
                name: k.clone(),
                side,
            })?;
            if found.next().is_some() {
                return Err(DiffError::AmbiguousKeyColumn {
                    name: k.clone(),
                    side,
                });
            }
            Ok(i)
        })
        .collect()
}

fn key_of(row: &[Cell], positions: &[usize]) -> Vec<Option<Cell>> {
    positions.iter().map(|p| row.get(*p).cloned()).collect()
}

/// Compare `left` with `right`.
pub fn diff_rows(
    left: DiffSide<'_>,
    right: DiffSide<'_>,
    by: &DiffMatch,
) -> Result<RowDiff, DiffError> {
    let columns = match_columns(left.columns, right.columns);
    let mut summary = DiffSummary::default();
    // For each left row, the right row it pairs with.
    let pairs: Vec<Option<usize>> = match by {
        DiffMatch::Position => (0..left.rows.len())
            .map(|i| (i < right.rows.len()).then_some(i))
            .collect(),
        DiffMatch::Key(key) => {
            if key.is_empty() {
                return Err(DiffError::EmptyKey);
            }
            let lk = key_positions(left.columns, key, "left")?;
            let rk = key_positions(right.columns, key, "right")?;
            let mut queues: HashMap<Vec<Option<Cell>>, VecDeque<usize>> = HashMap::new();
            for (j, row) in right.rows.iter().enumerate() {
                let q = queues.entry(key_of(row, &rk)).or_default();
                if !q.is_empty() {
                    summary.duplicate_keys += 1;
                }
                q.push_back(j);
            }
            let mut seen = std::collections::HashSet::new();
            left.rows
                .iter()
                .map(|row| {
                    let k = key_of(row, &lk);
                    if !seen.insert(k.clone()) {
                        summary.duplicate_keys += 1;
                    }
                    queues.get_mut(&k).and_then(VecDeque::pop_front)
                })
                .collect()
        }
    };

    let mut matched_right = vec![false; right.rows.len()];
    for j in pairs.iter().flatten() {
        matched_right[*j] = true;
    }
    let mut rows = Vec::with_capacity(left.rows.len().max(right.rows.len()));
    let mut next_right = 0;
    let added = |rows: &mut Vec<DiffRow>, s: &mut DiffSummary, j: usize| {
        s.added += 1;
        rows.push(DiffRow {
            change: RowChange::Added,
            left: None,
            right: Some(j),
            changed: Vec::new(),
        });
    };
    for (i, pair) in pairs.iter().enumerate() {
        match pair {
            Some(j) => {
                // Right-only rows that come before this one on the right.
                while next_right < *j {
                    if !matched_right[next_right] {
                        added(&mut rows, &mut summary, next_right);
                        matched_right[next_right] = true;
                    }
                    next_right += 1;
                }
                next_right = next_right.max(j + 1);
                let changed: Vec<usize> = columns
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| match (c.left, c.right) {
                        (Some(l), Some(r)) => left.rows[i].get(l) != right.rows[*j].get(r),
                        _ => false,
                    })
                    .map(|(k, _)| k)
                    .collect();
                let change = if changed.is_empty() {
                    summary.same += 1;
                    RowChange::Same
                } else {
                    summary.changed += 1;
                    RowChange::Changed
                };
                rows.push(DiffRow {
                    change,
                    left: Some(i),
                    right: Some(*j),
                    changed,
                });
            }
            None => {
                summary.removed += 1;
                rows.push(DiffRow {
                    change: RowChange::Removed,
                    left: Some(i),
                    right: None,
                    changed: Vec::new(),
                });
            }
        }
    }
    for (j, _) in matched_right.iter().enumerate().filter(|(_, m)| !**m) {
        added(&mut rows, &mut summary, j);
    }
    Ok(RowDiff {
        columns,
        rows,
        summary,
    })
}

/// The next (or previous) difference after `from`; from the start (or end) when `from` is `None`.
pub fn next_difference(rows: &[DiffRow], from: Option<usize>, forward: bool) -> Option<usize> {
    if forward {
        let start = from.map_or(0, |f| f + 1);
        (start..rows.len()).find(|i| rows[*i].is_difference())
    } else {
        let end = from.unwrap_or(rows.len());
        (0..end).rev().find(|i| rows[*i].is_difference())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).to_owned()).collect()
    }

    fn rows(r: &[&[Option<&str>]]) -> Vec<Vec<Cell>> {
        r.iter()
            .map(|r| r.iter().map(|c| c.map_or(Cell::Null, Cell::text)).collect())
            .collect()
    }

    fn shape(d: &RowDiff) -> Vec<(RowChange, Option<usize>, Option<usize>)> {
        d.rows.iter().map(|r| (r.change, r.left, r.right)).collect()
    }

    use RowChange::*;

    #[test]
    fn by_key_reports_changed_cells_added_and_removed_rows_in_order() {
        let lc = names(&["id", "name", "gone"]);
        let rc = names(&["name", "id", "new"]);
        let l = rows(&[
            &[Some("1"), Some("a"), Some("x")],
            &[Some("2"), Some("b"), None],
            &[Some("3"), Some("c"), None],
        ]);
        let r = rows(&[
            &[Some("A"), Some("1"), None],
            &[Some("z"), Some("9"), None],
            &[Some("c"), Some("3"), Some("y")],
        ]);
        let d = diff_rows(
            DiffSide {
                columns: &lc,
                rows: &l,
            },
            DiffSide {
                columns: &rc,
                rows: &r,
            },
            &DiffMatch::Key(names(&["id"])),
        )
        .unwrap();
        assert_eq!(
            d.columns
                .iter()
                .map(|c| (c.name.as_str(), c.left, c.right))
                .collect::<Vec<_>>(),
            [
                ("id", Some(0), Some(1)),
                ("name", Some(1), Some(0)),
                ("gone", Some(2), None),
                ("new", None, Some(2)),
            ]
        );
        assert_eq!(
            shape(&d),
            [
                (Changed, Some(0), Some(0)),
                (Removed, Some(1), None),
                (Added, None, Some(1)),
                (Same, Some(2), Some(2)),
            ]
        );
        assert_eq!(d.rows[0].changed, [1]);
        assert_eq!(
            d.summary,
            DiffSummary {
                same: 1,
                changed: 1,
                added: 1,
                removed: 1,
                duplicate_keys: 0
            }
        );
    }

    #[test]
    fn by_position_pairs_rows_and_reports_the_extra_ones() {
        let c = names(&["v"]);
        let l = rows(&[&[Some("a")], &[None], &[Some("c")]]);
        let r = rows(&[&[Some("a")], &[Some("B")]]);
        let side = |rows| DiffSide { columns: &c, rows };
        let d = diff_rows(side(&l), side(&r), &DiffMatch::Position).unwrap();
        assert_eq!(
            shape(&d),
            [
                (Same, Some(0), Some(0)),
                (Changed, Some(1), Some(1)),
                (Removed, Some(2), None)
            ]
        );
        let d = diff_rows(side(&r), side(&l), &DiffMatch::Position).unwrap();
        assert_eq!(d.rows[2].change, Added);
    }

    #[test]
    fn duplicate_and_null_keys_match_in_order() {
        let c = names(&["k", "v"]);
        let l = rows(&[
            &[None, Some("1")],
            &[Some("a"), Some("1")],
            &[Some("a"), Some("2")],
        ]);
        let r = rows(&[
            &[Some("a"), Some("1")],
            &[Some("a"), Some("3")],
            &[None, Some("1")],
        ]);
        let side = |rows| DiffSide { columns: &c, rows };
        let d = diff_rows(side(&l), side(&r), &DiffMatch::Key(names(&["k"]))).unwrap();
        assert_eq!(d.summary.duplicate_keys, 2);
        assert_eq!(
            shape(&d),
            [
                (Same, Some(0), Some(2)),
                (Same, Some(1), Some(0)),
                (Changed, Some(2), Some(1)),
            ]
        );
    }

    #[test]
    fn key_columns_must_exist_once_on_both_sides() {
        let l = names(&["id", "id"]);
        let r = names(&["id"]);
        let side = |columns| DiffSide { columns, rows: &[] };
        assert_eq!(
            diff_rows(side(&r), side(&r), &DiffMatch::Key(vec![])),
            Err(DiffError::EmptyKey)
        );
        assert_eq!(
            diff_rows(side(&r), side(&r), &DiffMatch::Key(names(&["x"])))
                .unwrap_err()
                .to_string(),
            "the key column x is not in the left result"
        );
        assert_eq!(
            diff_rows(side(&r), side(&l), &DiffMatch::Key(names(&["id"]))),
            Err(DiffError::AmbiguousKeyColumn {
                name: "id".into(),
                side: "right"
            })
        );
    }

    #[test]
    fn navigation_steps_over_unchanged_rows() {
        let row = |change| DiffRow {
            change,
            left: None,
            right: None,
            changed: vec![],
        };
        let r = [row(Same), row(Changed), row(Same), row(Added)];
        assert_eq!(next_difference(&r, None, true), Some(1));
        assert_eq!(next_difference(&r, Some(1), true), Some(3));
        assert_eq!(next_difference(&r, Some(3), true), None);
        assert_eq!(next_difference(&r, None, false), Some(3));
        assert_eq!(next_difference(&r, Some(3), false), Some(1));
        assert_eq!(next_difference(&r, Some(1), false), None);
    }

    fn table() -> impl Strategy<Value = Vec<Vec<Cell>>> {
        // Keys from a small range so rows pair up, values small so some cells match.
        prop::collection::vec(
            (0u8..12, prop::option::of(0u8..3)).prop_map(|(k, v)| {
                vec![
                    Cell::text(k.to_string()),
                    v.map_or(Cell::Null, |v| Cell::text(v.to_string())),
                ]
            }),
            0..20,
        )
    }

    proptest! {
        #[test]
        fn every_row_appears_once_in_order_and_the_counts_add_up(
            l in table(),
            r in table(),
            by_key in any::<bool>(),
        ) {
            let c = names(&["k", "v"]);
            let by = if by_key { DiffMatch::Key(names(&["k"])) } else { DiffMatch::Position };
            let d = diff_rows(
                DiffSide { columns: &c, rows: &l },
                DiffSide { columns: &c, rows: &r },
                &by,
            ).unwrap();
            let lefts: Vec<usize> = d.rows.iter().filter_map(|x| x.left).collect();
            prop_assert_eq!(lefts, (0..l.len()).collect::<Vec<_>>());
            let mut rights: Vec<usize> = d.rows.iter().filter_map(|x| x.right).collect();
            rights.sort_unstable();
            prop_assert_eq!(rights, (0..r.len()).collect::<Vec<_>>());
            let s = d.summary;
            prop_assert_eq!(s.same + s.changed + s.removed, l.len());
            prop_assert_eq!(s.same + s.changed + s.added, r.len());
            for row in &d.rows {
                if let (Some(i), Some(j)) = (row.left, row.right) {
                    prop_assert_eq!(row.change == Same, l[i] == r[j]);
                    if by_key {
                        prop_assert_eq!(&l[i][0], &r[j][0]);
                    }
                }
            }
        }

        #[test]
        fn a_table_compared_with_itself_shuffled_by_key_has_no_differences(l in table()) {
            // Unique keys: keep the first row of each key.
            let mut seen = std::collections::HashSet::new();
            let l: Vec<Vec<Cell>> = l.into_iter().filter(|r| seen.insert(r[0].clone())).collect();
            let mut r = l.clone();
            r.reverse();
            let c = names(&["k", "v"]);
            let d = diff_rows(
                DiffSide { columns: &c, rows: &l },
                DiffSide { columns: &c, rows: &r },
                &DiffMatch::Key(names(&["k"])),
            ).unwrap();
            prop_assert_eq!(d.summary.same, l.len());
            prop_assert!(next_difference(&d.rows, None, true).is_none());
        }
    }
}
