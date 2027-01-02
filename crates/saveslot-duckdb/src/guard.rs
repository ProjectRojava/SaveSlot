//! Keeping statements away from the database files DuckDB has open (ADR-109 §3).
//!
//! DuckDB holds a database file with a POSIX lock, which is lost as soon as the process closes any
//! other handle on the file, and a statement that reads the file as data does just that. So one
//! that names such a file, or a pattern that takes it in, is refused. Only the statement's quoted
//! text and the values bound to it are looked at: a path put together while the statement runs
//! gets past this.

use std::path::{Component, Path, PathBuf};

use duckdb::Connection;
use saveslot_core::duckdb::Statement;

use crate::registry;

/// Longer text than this is no path.
const LONGEST_PATH: usize = 4096;

/// The open database file that `statement` of `sql` would reach by name, in its text or in one of
/// the values bound to it.
pub(crate) fn reached_file(
    conn: &Connection,
    sql: &str,
    statement: &Statement,
    binds: &[Option<String>],
) -> duckdb::Result<Option<PathBuf>> {
    // DuckDB keeps an `ATTACH` from opening a file twice, and startup scripts repeat them.
    if statement.attaches() {
        return Ok(None);
    }
    let mut named = statement.quoted(sql);
    named.extend(binds.iter().flatten().cloned());
    named.retain(|text| !text.is_empty() && text.len() <= LONGEST_PATH && !text.contains('\0'));
    if named.is_empty() {
        return Ok(None);
    }
    let files = registry::open_files(conn)?;
    if files.is_empty() {
        return Ok(None);
    }
    let (home, searched) = places(conn)?;
    Ok(named.iter().find_map(|text| {
        let path = spelled_out(text, &home, cfg!(windows));
        // A bare `*` or `**` names no file or folder, and is far more often a value than a
        // pattern, so it is not matched against the working folder.
        let stars = text.chars().all(|c| c == '*');
        let mut folders = searched
            .iter()
            .filter(|folder| !(stars && folder.as_os_str().is_empty()));
        folders.find_map(|folder| {
            // An absolute path stays as it is.
            let path = plain(folder.join(&path), cfg!(windows));
            files.iter().find(|file| reaches(&path, file)).cloned()
        })
    }))
}

/// The home folder DuckDB reads `~` as, and where it looks for a relative path: the working folder
/// and whatever `file_search_path` names.
fn places(conn: &Connection) -> duckdb::Result<(String, Vec<PathBuf>)> {
    let (home, search): (String, String) = conn.query_row(
        "SELECT current_setting('home_directory')::VARCHAR, \
         current_setting('file_search_path')::VARCHAR",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let home = if home.is_empty() {
        std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default()
    } else {
        home
    };
    let mut folders = vec![PathBuf::new()];
    folders.extend(
        search
            .split(',')
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from),
    );
    Ok((home, folders))
}

/// A leading `~` or `file:` as DuckDB reads it.
fn spelled_out(named: &str, home: &str, windows: bool) -> PathBuf {
    if let Some(rest) = named.strip_prefix('~') {
        return PathBuf::from(format!("{home}{rest}"));
    }
    let url = ["file://localhost/", "file:///", "file:/"]
        .iter()
        .find_map(|start| named.strip_prefix(start));
    match url {
        // Windows starts such a path at the drive, the others at the slash before it.
        Some(rest) if windows => PathBuf::from(rest),
        Some(rest) => PathBuf::from(format!("/{rest}")),
        None => PathBuf::from(named),
    }
}

/// A Windows `\\?\` path as the plain one. DuckDB resolves `/`, `.` and `..` behind that prefix,
/// which Windows itself would not, and the `?` in it is no pattern.
fn plain(path: PathBuf, windows: bool) -> PathBuf {
    if !windows {
        return path;
    }
    let text = path.to_string_lossy().replace('/', "\\");
    if let Some(share) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{share}"))
    } else if let Some(local) = text.strip_prefix(r"\\?\") {
        PathBuf::from(local)
    } else {
        path
    }
}

/// Whether `path`, a name or a pattern, takes in `file`.
fn reaches(path: &Path, file: &Path) -> bool {
    if same_file(path, file) {
        return true;
    }
    let parts: Vec<Component> = path.components().collect();
    let text = |part: &Component| part.as_os_str().to_string_lossy().into_owned();
    let Some(first) = parts
        .iter()
        .position(|part| text(part).contains(['*', '?', '[']))
    else {
        return false;
    };
    let mut start: PathBuf = parts.iter().take(first).collect();
    if start.as_os_str().is_empty() {
        start.push(".");
    }
    let pattern: Vec<String> = parts.iter().skip(first).map(text).collect();
    // The folder the pattern starts in, as whichever of the file's folders it is.
    file.ancestors()
        .skip(1)
        .filter(|folder| same_file(&start, folder))
        .any(|folder| {
            let Ok(below) = file.strip_prefix(folder) else {
                return false;
            };
            let names: Vec<String> = below.components().map(|part| text(&part)).collect();
            matches(&pattern, &names)
        })
}

/// DuckDB's patterns, one folder at a time: `**` stands for any number of folders.
fn matches(pattern: &[String], names: &[String]) -> bool {
    let Some((first, rest)) = pattern.split_first() else {
        return names.is_empty();
    };
    if first == "**" {
        return (0..=names.len()).any(|skip| matches(rest, names.get(skip..).unwrap_or_default()));
    }
    let Some((name, below)) = names.split_first() else {
        return false;
    };
    // Within a name, several stars are one.
    let mut one = first.clone();
    while one.contains("**") {
        one = one.replace("**", "*");
    }
    glob::Pattern::new(&one).is_ok_and(|one| one.matches(name)) && matches(rest, below)
}

/// However either is spelled or linked. Asking does not open the file.
#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let id = |path: &Path| std::fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
    id(a).is_some_and(|a| id(b) == Some(a))
}

#[cfg(not(unix))]
fn same_file(a: &Path, b: &Path) -> bool {
    let canonical = |path: &Path| std::fs::canonicalize(path).ok();
    canonical(a).is_some_and(|a| canonical(b) == Some(a))
}

#[cfg(test)]
mod tests {
    use saveslot_core::duckdb::statements;

    use super::*;

    #[test]
    fn a_session_that_cannot_be_asked_is_not_taken_to_hold_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        // An error leaves the transaction answering nothing but with an error.
        conn.execute_batch("BEGIN").unwrap();
        assert!(conn.execute_batch("SELECT nope").is_err());
        let sql = "SELECT * FROM 'phase19.csv'";
        let statement = &statements(sql)[0];
        assert!(reached_file(&conn, sql, statement, &[]).is_err());
    }

    #[test]
    fn a_file_address_is_read_as_duckdb_reads_it_on_each_system() {
        for (address, unix, windows) in [
            ("file:/C:/d/a.duckdb", "/C:/d/a.duckdb", "C:/d/a.duckdb"),
            ("file:///C:/d/a.duckdb", "/C:/d/a.duckdb", "C:/d/a.duckdb"),
            (
                "file://localhost/C:/d/a.duckdb",
                "/C:/d/a.duckdb",
                "C:/d/a.duckdb",
            ),
        ] {
            assert_eq!(
                spelled_out(address, "", false),
                Path::new(unix),
                "{address}"
            );
            assert_eq!(
                spelled_out(address, "", true),
                Path::new(windows),
                "{address}"
            );
        }
    }

    #[test]
    fn a_long_form_windows_path_is_compared_as_the_plain_one() {
        for (long, short) in [
            (r"\\?\C:\d\a.duckdb", r"C:\d\a.duckdb"),
            (r"\\?\C:\d/*", r"C:\d\*"),
            (r"//?/C:/d/a.duckdb", r"C:\d\a.duckdb"),
            (r"\\?\UNC\server\share\a.duckdb", r"\\server\share\a.duckdb"),
            (r"C:\d\a.duckdb", r"C:\d\a.duckdb"),
        ] {
            let read = |windows| plain(PathBuf::from(long), windows);
            assert_eq!(read(true), Path::new(short), "{long}");
            assert_eq!(read(false), Path::new(long), "{long}");
        }
    }
}
