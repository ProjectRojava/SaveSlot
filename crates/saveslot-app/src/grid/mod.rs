//! The data grid: GPUI Kit's `DataTable` driven by SaveSlot's delegates (design §9.3, ADR-007).
//!
//! * [`PagedTableDelegate`]: table data, fetched page by page (500 rows) from a dedicated data
//!   session. Keeps a window of pages around the viewport, drops stale responses on sort/filter
//!   changes (design §6.1) and stages a new request until its first page arrives, so a bad filter
//!   never clears the old results.
//! * [`ResultSetDelegate`]: one in-memory `Arc<ResultSet>` with client-side sorting; used by
//!   query results (Phase 4) and structure tables (Phase 5).
//! * [`render_cell`]: the single cell renderer both delegates share. It takes an [`EditState`] so
//!   Phase 6 editing is additive (`Normal` only for now).
//!
//! Display strings are built once per cell when a page arrives ([`GridCell`]), never in `render_td`.
//! Rectangular range selection does not exist in `DataTable` (spike S6), so the delegates track an
//! anchor + focus cell ([`CellRange`]) and paint the range themselves.

pub(crate) mod cell;
mod paged;
mod quick_filter;
mod result;

#[cfg(test)]
pub use cell::EditState;
pub use paged::{PagedTableDelegate, error_text};
#[cfg(test)]
pub use quick_filter::QuickOp;
pub use quick_filter::{QuickFilterBar, QuickFilterEvent};
pub use result::ResultSetDelegate;
