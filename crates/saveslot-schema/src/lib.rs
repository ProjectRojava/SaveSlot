//! What turns one schema into another (Phase 14d, ADR-058/059): [`diff`] compares two database
//! models and lists the changes in an order that can run; [`script`] writes them as statements
//! (14e, 14f).
//! Compared so far: schemas, tables (with columns, constraints, indexes and partitions),
//! sequences, views and materialized views, types, domains and extensions; routines, triggers and
//! grants arrive with 14i. [`TableDraft`] is the table dialog's edits (14g). Pure: no I/O, no UI.

mod ddl;
mod diff;
mod draft;
mod normalize;

#[cfg(any(test, feature = "testing"))]
pub mod generate;

pub use ddl::{DdlError, DdlOptions, ddl_text, migration, object_statements, script};
pub use diff::{
    AlterOp, Change, ChangeKind, ColumnChange, DiffError, DiffOptions, Rename, Side, Subject, diff,
    renames,
};
pub use draft::{DraftColumn, DraftError, TableDraft, new_constraint, new_index};
pub use normalize::normalize_expression;
