//! The file an export writes to. Data goes to `<name>.partial` next to the destination and only a
//! successful [`ExportSink::commit`] renames it into place, so a cancelled or failed export never
//! leaves a truncated file under the real name (and never replaces an existing one).

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Where a new export is suggested: downloads, else documents, else the home directory.
pub fn default_export_dir() -> PathBuf {
    directories::UserDirs::new()
        .map(|d| {
            d.download_dir()
                .or(d.document_dir())
                .unwrap_or(d.home_dir())
                .to_path_buf()
        })
        .unwrap_or_else(std::env::temp_dir)
}

pub struct ExportSink {
    out: Option<BufWriter<File>>,
    partial: PathBuf,
    target: PathBuf,
    bytes: Arc<AtomicU64>,
}

fn partial_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    target.with_file_name(name)
}

impl ExportSink {
    /// Create `<target>.partial`. `bytes` is updated as data is written (for progress display).
    pub fn create(target: &Path, bytes: Arc<AtomicU64>) -> io::Result<Self> {
        let partial = partial_path(target);
        let file = File::create(&partial)?;
        Ok(Self {
            out: Some(BufWriter::with_capacity(256 * 1024, file)),
            partial,
            target: target.to_owned(),
            bytes,
        })
    }

    /// Flush and move the file to its final name.
    pub fn commit(mut self) -> io::Result<()> {
        let mut out = self.out.take().expect("an open sink has a writer");
        out.flush()?;
        out.into_inner()
            .map_err(io::IntoInnerError::into_error)?
            .sync_all()?;
        fs::rename(&self.partial, &self.target)
    }

    /// Drop the partial file explicitly (also what dropping the sink does).
    pub fn abort(self) {}
}

impl Write for ExportSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let w = self.out.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        let n = w.write(buf)?;
        self.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.as_mut().map_or(Ok(()), Write::flush)
    }
}

impl Drop for ExportSink {
    fn drop(&mut self) {
        // Not committed: close the file, then remove it.
        if self.out.take().is_some() {
            let _ = fs::remove_file(&self.partial);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("saveslot-export-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn commit_renames_and_counts_bytes() {
        let d = dir();
        let target = d.join("out.csv");
        let bytes = Arc::new(AtomicU64::new(0));
        let mut s = ExportSink::create(&target, bytes.clone()).unwrap();
        s.write_all(b"a,b\n1,2\n").unwrap();
        assert!(d.join("out.csv.partial").exists() && !target.exists());
        s.commit().unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "a,b\n1,2\n");
        assert!(!d.join("out.csv.partial").exists());
        assert_eq!(bytes.load(Ordering::Relaxed), 8);
        fs::remove_dir_all(d).ok();
    }

    #[test]
    fn dropping_or_aborting_removes_the_partial_and_keeps_an_existing_file() {
        let d = dir();
        let target = d.join("out.csv");
        fs::write(&target, "old").unwrap();
        let mut s = ExportSink::create(&target, Arc::default()).unwrap();
        s.write_all(b"new").unwrap();
        drop(s);
        assert!(!d.join("out.csv.partial").exists());
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        let s = ExportSink::create(&target, Arc::default()).unwrap();
        s.abort();
        assert!(!d.join("out.csv.partial").exists());
        // Committing replaces the old file.
        let mut s = ExportSink::create(&target, Arc::default()).unwrap();
        s.write_all(b"new").unwrap();
        s.commit().unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        fs::remove_dir_all(d).ok();
    }

    #[test]
    fn an_unwritable_destination_is_an_error_not_a_panic() {
        let r = ExportSink::create(Path::new("/nonexistent-dir/x.csv"), Arc::default());
        assert!(r.is_err());
    }
}
