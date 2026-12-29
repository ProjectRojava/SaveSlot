//! Export and import of the user's settings (ADR-105): one file with everything of the config
//! folder that can go to another computer. The form is `saveslot_core::archive`'s; this module
//! reads what is here, compares it with an archive, and writes what the user ticked.

mod apply;
mod compare;
mod setup;

use std::fs::{self, File};
use std::io::Read as _;
use std::path::Path;

use saveslot_core::archive::{Archive, ArchiveError, Found, read};

pub use apply::ImportError;
pub use compare::{
    Careful, CarefulId, Change, Item, Judge, Merged, Preview, Report, SectionPreview, Ticks,
    compare, merged,
};
pub use setup::Setup;

use crate::Store;
use crate::fsutil::write_private;

const MAX_ARCHIVE: u64 = 16 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("{} looks like it holds {}", .0.item, .0.what)]
    Secret(Found),
    #[error("it would be larger than 16 MiB")]
    TooLarge,
    #[error("{0}")]
    Write(#[from] std::io::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum ReadArchiveError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("the file is larger than 16 MiB")]
    TooLarge,
    #[error("{0}")]
    Archive(#[from] ArchiveError),
}

impl Store {
    /// Writes `archive` to `path`, unless something in it looks like a secret. A file that is
    /// there is replaced as a whole or not at all.
    pub fn export_archive(&self, path: &Path, archive: &Archive) -> Result<(), ExportError> {
        archive.check().map_err(ExportError::Secret)?;
        let text = archive.to_text();
        if text.len() as u64 > MAX_ARCHIVE {
            return Err(ExportError::TooLarge);
        }
        // Through a link, not over it.
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        write_private(&path, text.as_bytes())?;
        Ok(())
    }

    /// The archive at `path`, and what in it was not understood.
    pub fn read_archive(&self, path: &Path) -> Result<(Archive, Vec<String>), ReadArchiveError> {
        if !fs::metadata(path)?.is_file() {
            return Err(ArchiveError::NotAnArchive.into());
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_ARCHIVE + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_ARCHIVE {
            return Err(ReadArchiveError::TooLarge);
        }
        let text = String::from_utf8(bytes).map_err(|_| ArchiveError::NotAnArchive)?;
        Ok(read(&text)?)
    }
}

#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;
