//! Crash-safe file writes.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

/// Write `bytes` to `path` atomically: temp file in the same directory, fsync, rename.
/// If `keep_backup` and `path` exists, the previous content is copied to `<path>.bak` first.
pub fn atomic_write(path: &Path, bytes: &[u8], keep_backup: bool) -> std::io::Result<()> {
    write(path, bytes, keep_backup, false)
}

/// [`atomic_write`] for the user's eyes only, and so are the folders it has to make. (On Windows
/// both have the rights of the folder they are in.)
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write(path, bytes, false, true)
}

fn create_dirs(dir: &Path, private: bool) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    #[cfg(not(unix))]
    let _ = private;
    builder.create(dir)
}

fn create_file(path: &Path, private: bool) -> std::io::Result<File> {
    let mut options = File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
        options.mode(0o600);
        let file = options.open(path)?;
        // One left over from before has its own.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        return Ok(file);
    }
    #[cfg(not(unix))]
    let _ = private;
    options.open(path)
}

fn write(path: &Path, bytes: &[u8], keep_backup: bool, private: bool) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    create_dirs(dir, private)?;
    if keep_backup && path.exists() {
        let mut bak = path.as_os_str().to_owned();
        bak.push(".bak");
        let _ = fs::copy(path, bak);
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let mut file = create_file(&tmp, private)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    // Windows does not rename or remove a file that is open.
    drop(file);
    if let Err(e) = written.and_then(|()| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // Best effort: fsync the directory so the rename itself is durable (not possible on Windows).
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_write_leaves_no_file_behind() {
        let d = tempfile::tempdir().unwrap();
        // A folder that is not empty cannot be replaced by a file.
        let there = d.path().join("there");
        fs::create_dir(&there).unwrap();
        fs::write(there.join("x"), "").unwrap();
        assert!(atomic_write(&there, b"text", false).is_err());
        assert!(!d.path().join("there.tmp").exists());
        assert!(there.join("x").exists());
    }
}
