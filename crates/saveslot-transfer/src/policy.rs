//! What happens to a row that cannot be read or loaded (ADR-049 §5): stop, skip it and keep a
//! log, or skip it and copy it to a rejects file so it can be fixed and loaded again.

use std::fmt;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;

use crate::error::TransferError;

/// How many rejected rows are kept in memory for the summary.
pub const LOGGED_ERRORS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ErrorPolicy {
    /// The first bad row stops the transfer.
    #[default]
    Stop,
    /// Skip bad rows; stop when more than `max_errors` were skipped.
    SkipAndLog { max_errors: u64 },
    /// Skip bad rows and write each one, as read, to `path` (one record per line).
    WriteRejects { path: PathBuf },
}

/// One rejected row, with where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowError {
    /// 1-based data row in the source (0: the header).
    pub row: u64,
    /// 1-based line in the source file where the row starts, when the source is a text file.
    pub line: Option<u64>,
    pub message: String,
    /// The row as read, for the rejects file.
    pub raw: Option<Vec<u8>>,
}

impl RowError {
    pub fn new(row: u64, line: Option<u64>, message: String) -> Self {
        Self {
            row,
            line,
            message,
            raw: None,
        }
    }

    pub fn with_raw(mut self, raw: Vec<u8>) -> Self {
        self.raw = Some(raw);
        self
    }
}

impl fmt::Display for RowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.row, self.line) {
            (0, Some(l)) => write!(f, "header (line {l}): {}", self.message),
            (r, Some(l)) => write!(f, "row {r} (line {l}): {}", self.message),
            (r, None) => write!(f, "row {r}: {}", self.message),
        }
    }
}

impl std::error::Error for RowError {}

/// Applies an `ErrorPolicy` to the rows rejected during one transfer.
pub struct Rejects {
    policy: ErrorPolicy,
    file: Option<BufWriter<File>>,
    count: u64,
    logged: Vec<RowError>,
}

impl Rejects {
    /// Creates the rejects file for `WriteRejects` (replacing an old one).
    pub fn new(policy: ErrorPolicy) -> io::Result<Self> {
        let file = match &policy {
            ErrorPolicy::WriteRejects { path } => Some(BufWriter::new(File::create(path)?)),
            _ => None,
        };
        Ok(Self {
            policy,
            file,
            count: 0,
            logged: Vec::new(),
        })
    }

    /// Record a bad row. `Err` means the transfer must stop.
    pub fn reject(&mut self, e: RowError) -> Result<(), TransferError> {
        self.count += 1;
        match &self.policy {
            ErrorPolicy::Stop => return Err(TransferError::Row(e)),
            ErrorPolicy::SkipAndLog { max_errors } if self.count > *max_errors => {
                return Err(TransferError::TooManyErrors {
                    max: *max_errors,
                    last: e,
                });
            }
            ErrorPolicy::SkipAndLog { .. } => {}
            ErrorPolicy::WriteRejects { .. } => {
                if let Some(f) = self.file.as_mut() {
                    let raw = e.raw.as_deref().unwrap_or_default();
                    f.write_all(raw)
                        .and_then(|()| f.write_all(b"\n"))
                        .map_err(TransferError::Write)?;
                }
            }
        }
        if self.logged.len() < LOGGED_ERRORS {
            self.logged.push(e);
        }
        Ok(())
    }

    /// Rows rejected so far.
    pub fn count(&self) -> u64 {
        self.count
    }

    /// The first `LOGGED_ERRORS` rejected rows.
    pub fn logged(&self) -> &[RowError] {
        &self.logged
    }

    /// Flush the rejects file. Call once at the end.
    pub fn finish(&mut self) -> Result<(), TransferError> {
        if let Some(f) = self.file.as_mut() {
            f.flush().map_err(TransferError::Write)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bad(row: u64) -> RowError {
        RowError::new(row, Some(row + 1), format!("bad {row}"))
            .with_raw(format!("raw,{row}").into_bytes())
    }

    #[test]
    fn stop_fails_on_the_first_row() {
        let mut r = Rejects::new(ErrorPolicy::Stop).unwrap();
        assert!(matches!(r.reject(bad(3)), Err(TransferError::Row(e)) if e.row == 3));
    }

    #[test]
    fn skip_and_log_stops_after_max_errors() {
        let mut r = Rejects::new(ErrorPolicy::SkipAndLog { max_errors: 2 }).unwrap();
        r.reject(bad(1)).unwrap();
        r.reject(bad(2)).unwrap();
        let e = r.reject(bad(3)).unwrap_err();
        assert!(matches!(e, TransferError::TooManyErrors { max: 2, ref last } if last.row == 3));
        assert_eq!(r.logged().len(), 2);
        assert_eq!(
            e.to_string(),
            "more than 2 rows were rejected; the last: row 3 (line 4): bad 3"
        );
    }

    #[test]
    fn write_rejects_copies_rows_as_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rejects.csv");
        let mut r = Rejects::new(ErrorPolicy::WriteRejects { path: path.clone() }).unwrap();
        for i in 0..150 {
            r.reject(bad(i)).unwrap();
        }
        r.finish().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 150);
        assert!(text.starts_with("raw,0\nraw,1\n"));
        assert_eq!(r.count(), 150);
        assert_eq!(
            r.logged().len(),
            LOGGED_ERRORS,
            "the in-memory log is bounded"
        );
    }
}
