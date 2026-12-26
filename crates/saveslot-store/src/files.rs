//! The workspace's and the user's script files (ADR-085): read as text with their line endings
//! and byte order mark remembered, saved only over the bytes that were read, and never deleted
//! outright. No UI; call these off the UI thread.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sha2::{Digest as _, Sha256};

/// Larger files are not opened in the editor.
pub const MAX_TEXT_FILE: u64 = 8 * 1024 * 1024;
const BOM: &[u8] = b"\xef\xbb\xbf";

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("The file is not UTF-8 text, so it was not opened.")]
    NotUtf8,
    #[error("The file is larger than 8 MiB, too large to edit.")]
    TooLarge,
    #[error("This is not a file.")]
    NotAFile,
    #[error("The file changed on disk since it was read.")]
    Changed,
    #[error("The file was deleted or moved.")]
    Missing,
    #[error("Something with this name is already there.")]
    Exists,
    #[error("Could not move to the trash: {0}")]
    Trash(String),
    #[error(transparent)]
    Io(std::io::Error),
}

impl From<std::io::Error> for FileError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => Self::Missing,
            std::io::ErrorKind::AlreadyExists => Self::Exists,
            _ => Self::Io(e),
        }
    }
}

/// What a file held when it was last read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub len: u64,
    pub modified: Option<SystemTime>,
    pub hash: [u8; 32],
}

impl FileStamp {
    fn of(bytes: &[u8], modified: Option<SystemTime>) -> Self {
        Self {
            len: bytes.len() as u64,
            modified,
            hash: Sha256::digest(bytes).into(),
        }
    }

    /// The same bytes, whenever they were written.
    pub fn same_content(&self, other: &FileStamp) -> bool {
        self.hash == other.hash
    }
}

/// A text file as the editor holds it: line endings LF and no byte order mark, both restored on
/// save. A file that mixes endings is held, and written, as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFile {
    pub text: String,
    pub stamp: FileStamp,
    pub crlf: bool,
    pub bom: bool,
}

impl TextFile {
    /// The bytes `text` is written as.
    pub fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.text.len() + BOM.len());
        if self.bom {
            out.extend_from_slice(BOM);
        }
        if self.crlf {
            let lf = self.text.replace("\r\n", "\n");
            out.extend_from_slice(lf.replace('\n', "\r\n").as_bytes());
        } else {
            out.extend_from_slice(self.text.as_bytes());
        }
        out
    }
}

/// Writes a new text to every file, or to none. Each `(path, as read, new text)` must still hold
/// what was read; line ends and the byte-order mark stay as they were.
pub fn save_all_or_none(files: &[(PathBuf, TextFile, String)]) -> Result<(), (PathBuf, FileError)> {
    for (path, read, _) in files {
        let (bytes, modified) = read_bytes(path).map_err(|e| (path.clone(), e))?;
        if !FileStamp::of(&bytes, modified).same_content(&read.stamp) {
            return Err((path.clone(), FileError::Changed));
        }
    }
    let mut written: Vec<(&Path, &TextFile, FileStamp)> = Vec::new();
    for (path, read, text) in files {
        let new = TextFile {
            text: text.clone(),
            ..read.clone()
        };
        match save_text(path, &new, Some(&read.stamp)) {
            Ok(stamp) => written.push((path, read, stamp)),
            Err(e) => {
                for (path, read, stamp) in written {
                    // Best effort: the snapshot taken before still holds the text.
                    let _ = save_text(path, read, Some(&stamp));
                }
                return Err((path.clone(), e));
            }
        }
    }
    Ok(())
}

/// The file's bytes and when it was last written; a pipe or device is not read.
fn read_bytes(path: &Path) -> Result<(Vec<u8>, Option<SystemTime>), FileError> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(FileError::NotAFile);
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_TEXT_FILE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_TEXT_FILE {
        return Err(FileError::TooLarge);
    }
    Ok((bytes, meta.modified().ok()))
}

pub fn read_text(path: &Path) -> Result<TextFile, FileError> {
    let (bytes, modified) = read_bytes(path)?;
    let stamp = FileStamp::of(&bytes, modified);
    let bom = bytes.starts_with(BOM);
    let body = bytes
        .get(if bom { BOM.len() } else { 0 }..)
        .unwrap_or_default();
    let text = std::str::from_utf8(body).map_err(|_| FileError::NotUtf8)?;
    let breaks = text.matches('\n').count();
    let crlf = breaks > 0 && text.matches("\r\n").count() == breaks;
    let text = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text.to_string()
    };
    Ok(TextFile {
        text,
        stamp,
        crlf,
        bom,
    })
}

/// Writes `file` to `path`. With `expect`, only over the content it was read with.
pub fn save_text(
    path: &Path,
    file: &TextFile,
    expect: Option<&FileStamp>,
) -> Result<FileStamp, FileError> {
    if let Some(expect) = expect {
        let (bytes, modified) = read_bytes(path)?;
        if !FileStamp::of(&bytes, modified).same_content(expect) {
            return Err(FileError::Changed);
        }
    }
    // A link stays a link: what it points at is written.
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let bytes = file.bytes();
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    // A new name of our own: never a file, or a link, that was there already.
    let tmp = dir.join(format!(".saveslot-{}.tmp", uuid::Uuid::new_v4()));
    let written = write_new(&tmp, &bytes, fs::metadata(&target).ok())
        .and_then(|()| fs::rename(&tmp, &target));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    let modified = fs::metadata(&target).and_then(|m| m.modified()).ok();
    Ok(FileStamp::of(&bytes, modified))
}

fn write_new(path: &Path, bytes: &[u8], like: Option<fs::Metadata>) -> std::io::Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    f.write_all(bytes)?;
    if let Some(like) = like {
        f.set_permissions(like.permissions())?;
    }
    f.sync_all()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub path: PathBuf,
    pub dir: bool,
}

/// What a folder holds: folders first, then by name; names starting with a dot are left out.
pub fn list_dir(dir: &Path) -> Result<Vec<DirEntry>, FileError> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        out.push(DirEntry {
            name,
            dir: path.is_dir(),
            path,
        });
    }
    out.sort_by_cached_key(|e| (!e.dir, e.name.to_lowercase(), e.name.clone()));
    Ok(out)
}

pub fn create_file(path: &Path) -> Result<(), FileError> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    Ok(())
}

/// Writes `text` to a new file, and makes the folder it is in. What is already there is never
/// replaced.
pub fn create_text(path: &Path, text: &str) -> Result<(), FileError> {
    if text.len() as u64 > MAX_TEXT_FILE {
        return Err(FileError::TooLarge);
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let written = write_new(path, text.as_bytes(), None).map_err(FileError::from);
    if !matches!(written, Ok(()) | Err(FileError::Exists)) {
        // Half of a script is not to be found there.
        let _ = fs::remove_file(path);
    }
    written
}

pub fn create_dir(path: &Path) -> Result<(), FileError> {
    Ok(fs::create_dir(path)?)
}

/// Renames or moves; what is already at `to` is never replaced.
pub fn rename(from: &Path, to: &Path) -> Result<(), FileError> {
    // Changing only the case of a name finds itself on a file system that ignores case.
    let same = fs::canonicalize(from)
        .ok()
        .is_some_and(|f| fs::canonicalize(to).ok() == Some(f));
    if !same && fs::symlink_metadata(to).is_ok() {
        return Err(FileError::Exists);
    }
    Ok(fs::rename(from, to)?)
}

pub fn move_to_trash(path: &Path) -> Result<(), FileError> {
    trash::delete(path).map_err(|e| FileError::Trash(e.to_string()))
}

/// Where scratch files live: they belong to the user, not to any workspace.
pub fn scratch_dir(config: &Path) -> PathBuf {
    config.join("scratches")
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_new_file_never_replaces_one() {
        let d = dir();
        let path = d.path().join("new/a.sql");
        create_text(&path, "select 1;\n").unwrap();
        assert!(matches!(create_text(&path, "x"), Err(FileError::Exists)));
        assert_eq!(fs::read_to_string(&path).unwrap(), "select 1;\n");
        let large = " ".repeat(MAX_TEXT_FILE as usize + 1);
        let other = d.path().join("b.sql");
        assert!(matches!(
            create_text(&other, &large),
            Err(FileError::TooLarge)
        ));
        assert!(!other.exists());
    }

    #[test]
    fn crlf_and_a_byte_order_mark_are_kept() {
        let d = dir();
        let path = d.path().join("a.sql");
        let bytes = b"\xef\xbb\xbfselect 1;\r\nselect 2;\r\n";
        fs::write(&path, bytes).unwrap();
        let mut f = read_text(&path).unwrap();
        assert!(f.crlf && f.bom);
        assert_eq!(f.text, "select 1;\nselect 2;\n");
        save_text(&path, &f, Some(&f.stamp)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        f.text.push_str("select 3;\n");
        save_text(&path, &f, None).unwrap();
        assert!(fs::read(&path).unwrap().ends_with(b"select 3;\r\n"));
    }

    #[test]
    fn mixed_line_endings_are_left_as_they_are() {
        let d = dir();
        let path = d.path().join("a.sql");
        fs::write(&path, "a\r\nb\nc\r\n").unwrap();
        let f = read_text(&path).unwrap();
        save_text(&path, &f, Some(&f.stamp)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"a\r\nb\nc\r\n");
    }

    #[test]
    fn a_file_that_is_not_utf8_is_refused_and_untouched() {
        let d = dir();
        let path = d.path().join("a.sql");
        fs::write(&path, b"caf\xe9").unwrap();
        assert!(matches!(read_text(&path), Err(FileError::NotUtf8)));
        assert_eq!(fs::read(&path).unwrap(), b"caf\xe9");
        let big = d.path().join("b.sql");
        fs::File::create(&big)
            .unwrap()
            .set_len(MAX_TEXT_FILE + 1)
            .unwrap();
        assert!(matches!(read_text(&big), Err(FileError::TooLarge)));
        assert!(matches!(read_text(d.path()), Err(FileError::NotAFile)));
    }

    #[test]
    fn saving_over_a_changed_file_is_refused() {
        let d = dir();
        let path = d.path().join("a.sql");
        fs::write(&path, "select 1;").unwrap();
        let mut f = read_text(&path).unwrap();
        fs::write(&path, "select 2;").unwrap();
        f.text = "select 3;".into();
        assert!(matches!(
            save_text(&path, &f, Some(&f.stamp)),
            Err(FileError::Changed)
        ));
        assert_eq!(fs::read_to_string(&path).unwrap(), "select 2;");
    }

    #[test]
    fn saving_a_deleted_file_says_missing() {
        let d = dir();
        let path = d.path().join("a.sql");
        fs::write(&path, "x").unwrap();
        let f = read_text(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(matches!(
            save_text(&path, &f, Some(&f.stamp)),
            Err(FileError::Missing)
        ));
        assert!(!path.exists());
        save_text(&path, &f, None).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "x");
    }

    #[test]
    fn create_and_rename_never_overwrite() {
        let d = dir();
        let (a, b) = (d.path().join("a.sql"), d.path().join("b.sql"));
        create_file(&a).unwrap();
        fs::write(&b, "mine").unwrap();
        assert!(matches!(create_file(&b), Err(FileError::Exists)));
        assert!(matches!(create_dir(&b), Err(FileError::Exists)));
        assert!(matches!(rename(&a, &b), Err(FileError::Exists)));
        assert_eq!(fs::read_to_string(&b).unwrap(), "mine");
        create_dir(&d.path().join("sub")).unwrap();
        rename(&a, &d.path().join("sub/a.sql")).unwrap();
        assert!(!a.exists() && d.path().join("sub/a.sql").exists());
    }

    #[test]
    fn folders_come_first_and_hidden_files_are_left_out() {
        let d = dir();
        fs::create_dir(d.path().join("zed")).unwrap();
        fs::create_dir(d.path().join(".saveslot")).unwrap();
        for name in ["b.sql", "A.sql", ".env"] {
            fs::write(d.path().join(name), "").unwrap();
        }
        let listed = list_dir(d.path()).unwrap();
        let names: Vec<&str> = listed.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["zed", "A.sql", "b.sql"]);
        assert!(listed[0].dir);
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_permissions_and_ignores_a_planted_temp_link() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let d = dir();
        let path = d.path().join("a.sql");
        let victim = d.path().join("victim");
        fs::write(&path, "x").unwrap();
        fs::write(&victim, "mine").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&victim, d.path().join("a.sql.tmp")).unwrap();
        let mut f = read_text(&path).unwrap();
        f.text = "y".into();
        save_text(&path, &f, Some(&f.stamp)).unwrap();
        assert_eq!(fs::read_to_string(&victim).unwrap(), "mine");
        assert_eq!(fs::read_to_string(&path).unwrap(), "y");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);

        // A link the user made is written through, and stays a link.
        let link = d.path().join("link.sql");
        symlink(&path, &link).unwrap();
        let f = read_text(&link).unwrap();
        save_text(&link, &f, Some(&f.stamp)).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    }

    /// The trash is found through `XDG_DATA_HOME`, so the test runs itself again with that set.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn a_deleted_file_goes_to_the_trash() {
        const DIR: &str = "SAVESLOT_TRASH_TEST_DIR";
        if let Some(d) = std::env::var_os(DIR).map(std::path::PathBuf::from) {
            let path = d.join("a.sql");
            fs::write(&path, "x").unwrap();
            move_to_trash(&path).unwrap();
            assert!(!path.exists());
            let kept = d.join("data/Trash/files/a.sql");
            assert_eq!(fs::read_to_string(kept).unwrap(), "x");
            return;
        }
        let d = dir();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "files::tests::a_deleted_file_goes_to_the_trash"])
            .env(DIR, d.path())
            .env("XDG_DATA_HOME", d.path().join("data"))
            .status()
            .unwrap();
        assert!(status.success());
    }
}
