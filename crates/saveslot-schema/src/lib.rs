//! What turns one schema into another (Phase 14d, ADR-058/059): [`diff`] compares two database
//! models and lists the changes in an order that can run. DDL generation arrives in Phase 14e.
//! Compared so far: schemas, tables (with columns, constraints and indexes), sequences and views;
//! the other kinds arrive with their dialogs (14h, 14i). Pure: no I/O, no UI.

mod diff;
mod normalize;

#[cfg(any(test, feature = "testing"))]
pub mod generate;

pub use diff::{
    AlterOp, Change, ChangeKind, ColumnChange, DiffError, DiffOptions, Rename, Side, Subject, diff,
    renames,
};
pub use normalize::normalize_expression;
