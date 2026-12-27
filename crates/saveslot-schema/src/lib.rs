//! What turns one schema into another (Phase 14d, ADR-058/059): [`diff`] compares two database
//! models and lists the changes in an order that can run; [`script`] writes them as statements
//! (14e, 14f).
//! Compared so far: schemas, tables (with columns, constraints, indexes and partitions),
//! sequences, views and materialized views, types, domains and extensions, routines, triggers,
//! rules, policies, owners and grants. [`TableDraft`] is the table dialog's edits (14g) and
//! [`routine`] what the routine editor runs (14j). Pure: no I/O, no UI.

mod applied;
mod cockroach_jobs;
mod ddl;
mod default_privileges;
mod diff;
mod draft;
mod grants_editor;
mod losses;
mod migration;
mod names;
mod normalize;
mod object_draft;
mod read_sql;
pub mod routine;
mod script_gen;

#[cfg(any(test, feature = "testing"))]
pub mod generate;

pub use cockroach_jobs::{
    BackupOptions, Built, ExportFormat, ImportFormat, Refusal as JobRefusal, RestoreOptions,
    Scope as JobScope, backup, export, import_into, mask_uri, restore, scrub, show_backups,
};
pub use ddl::{
    DdlError, DdlOptions, Loss, OnlineAlgorithm, OnlineLock, ddl_text, migration,
    object_statements, script,
};
pub use default_privileges::{
    default_privilege_statements, default_privileges_text, parse_default_privileges,
};
pub use diff::{
    AlterOp, Change, ChangeKind, ColumnChange, DiffError, DiffOptions, Rename, Side, Subject,
    comparable, diff, renames,
};
pub use draft::{DraftColumn, DraftError, NewPartition, TableDraft, new_constraint, new_index};
pub use grants_editor::{Cell as GrantCell, GrantKind, GrantsEditor, account_sql, privileges_for};
pub use migration::{Entry, Migration, Presence, describe as describe_change, migration_text};
pub use normalize::normalize_expression;
pub use object_draft::{
    DraftContext, DraftKind, FieldValue, FormField, MYSQL_PASSWORD_MASK, ObjectDraft,
    PASSWORD_MASK, Role, RoleDraft, columns_probe, role_statements,
};
pub use read_sql::{DdlFile, Place, Places, ReadModel, Report, ReportKind, read_ddl};
pub use script_gen::{
    DataStyle, DataTable, GenerateOptions, GeneratedScript, Selection, generate as generate_script,
};
