//! Data movement (Phase 13, ADR-049): format readers and writers over `std::io`, gzip/zstd
//! wrappers, the error policy for bad rows, and the pipeline that streams batches between a
//! session and a file with bounded memory, progress and cancel.
//!
//! Boundaries: no GPUI and no `tokio`. Database work is `SessionHandle` futures awaited by the
//! caller's executor; file work runs on threads this crate starts. SQL for loading and the type
//! mapping between dialects live in `saveslot-core`.

pub mod compress;
pub mod copy;
mod error;
pub mod format;
pub mod generate;
pub mod import;
pub mod pipeline;
pub mod policy;
pub mod read;
pub mod script;
pub mod sql_script;
pub mod template;

pub use compress::Compression;
pub use error::TransferError;
pub use format::{
    CsvOptions, CsvReadOptions, CsvReader, ExportFormat, ExportOptions, JsonOptions, NullRepr,
    RowWriter, SQL_TARGETS, SqlKind, SqlOptions, XmlOptions, render_to_string, writer,
};
pub use pipeline::{BATCH_ROWS, Control, FileSink, RowSource, export_stream};
pub use policy::{ErrorPolicy, Rejects, RowError};
