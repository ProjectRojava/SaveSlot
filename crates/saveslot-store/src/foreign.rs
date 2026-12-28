//! Finds and reads the files DBeaver, DataGrip and Beekeeper Studio keep connections in (ADR-102).
//! They are only read. The files with their passwords are never opened.

mod app_db;
mod places;

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use saveslot_core::foreign::{
    Found, Places, Refusal, State, Tool, Unreadable, read_beekeeper, read_datagrip, read_dbeaver,
};
use saveslot_core::{ConnectionProfile, is_network_path};

use crate::files::{FileError, read_text};

pub use places::{ForeignFile, ForeignRoots, find_foreign};

/// Why a file of another tool gave no connections. Says nothing of what is in the file.
#[derive(Debug, thiserror::Error)]
pub enum ForeignError {
    #[error("the file has encrypted passwords and was not opened")]
    Credentials,
    #[error("the file is encrypted")]
    Encrypted,
    #[error("no connections of a known tool are in the file")]
    NotRecognised,
    #[error("the file is damaged")]
    Damaged,
    #[error("the file is too large")]
    TooLarge,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// The connections in the file at `path`, and whose they are, which its content says. `home` is
/// what DataGrip means by the user's home.
pub fn read_foreign(path: &Path, home: &Path) -> Result<(Tool, Vec<Found>), ForeignError> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    // By name, before it is opened.
    if name.starts_with("credentials-config") || name == ".key" {
        return Err(ForeignError::Credentials);
    }
    let (tool, mut found) = if is_database(path)? {
        let (rows, folders) = app_db::read(path)?;
        (Tool::BeekeeperStudio, read_beekeeper(rows, &folders))
    } else {
        read_as_text(path, &name, home)?
    };
    for f in &mut found {
        if !matches!(f.state, State::Refused(_))
            && let Some(file) = missing_file(&f.profile)
        {
            f.state = State::Refused(Refusal::MissingFile(file));
        }
    }
    Ok((tool, found))
}

fn is_database(path: &Path) -> Result<bool, ForeignError> {
    let mut start = Vec::new();
    File::open(path)?.take(16).read_to_end(&mut start)?;
    Ok(start == b"SQLite format 3\0")
}

fn read_as_text(path: &Path, name: &str, home: &Path) -> Result<(Tool, Vec<Found>), ForeignError> {
    let encrypted = name.starts_with("data-sources") && name.ends_with(".json");
    let text = match read_text(path) {
        Ok(file) => file.text,
        // DBeaver encrypts the whole file of a project that is protected so.
        Err(FileError::NotUtf8) if encrypted => return Err(ForeignError::Encrypted),
        Err(FileError::NotUtf8) => return Err(ForeignError::NotRecognised),
        Err(FileError::TooLarge) => return Err(ForeignError::TooLarge),
        Err(FileError::Io(e)) => return Err(ForeignError::Io(e)),
        Err(e) => return Err(ForeignError::Io(std::io::Error::other(e))),
    };
    let read = match text.trim_start().chars().next() {
        Some('{') => (Tool::DBeaver, read_dbeaver(&text)),
        Some('<') => (Tool::DataGrip, datagrip(path, name, &text, home)),
        Some(_) if encrypted => return Err(ForeignError::Encrypted),
        _ => return Err(ForeignError::NotRecognised),
    };
    match read {
        (tool, Ok(found)) => Ok((tool, found)),
        (_, Err(Unreadable::NotRecognised)) => Err(ForeignError::NotRecognised),
        (_, Err(Unreadable::Encrypted)) => Err(ForeignError::Encrypted),
        (_, Err(Unreadable::Damaged)) => Err(ForeignError::Damaged),
    }
}

/// DataGrip keeps half of a connection in a file beside the other, so picking either reads both.
fn datagrip(path: &Path, name: &str, text: &str, home: &Path) -> Result<Vec<Found>, Unreadable> {
    const MAIN: &str = "dataSources.xml";
    const LOCAL: &str = "dataSources.local.xml";
    let beside = |name| read_text(&path.with_file_name(name)).ok().map(|f| f.text);
    let folder = path.parent();
    let places = Places {
        home: home.to_owned(),
        project: folder
            .filter(|f| f.ends_with(".idea"))
            .and_then(Path::parent)
            .map(Path::to_owned),
    };
    if name == LOCAL.to_lowercase() {
        let main = beside(MAIN).ok_or(Unreadable::NotRecognised)?;
        return read_datagrip(&main, Some(text), &places);
    }
    let local = (name == MAIN.to_lowercase())
        .then(|| beside(LOCAL))
        .flatten();
    read_datagrip(text, local.as_deref(), &places)
}

/// A file the connection needs that is not there. A relative path counts as missing: it is
/// relative to a folder only the other tool knows.
fn missing_file(p: &ConnectionProfile) -> Option<PathBuf> {
    [
        p.sqlite.as_ref().map(|s| &s.path),
        p.tls.ca_path.as_ref(),
        p.tls.client_cert.as_ref(),
        p.tls.client_key.as_ref(),
    ]
    .into_iter()
    .flatten()
    .find(|path| !path.is_absolute() || !(is_network_path(path) || path.is_file()))
    .cloned()
}

#[cfg(test)]
mod tests;
