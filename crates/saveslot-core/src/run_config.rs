//! Run configurations (ADR-101): a script with everything it needs to run again, under a name.
//!
//! One is kept on this computer or in a workspace. What a workspace says is somebody else's
//! input, so a shared one may hold less, and can never make a run less safe. No I/O here.

mod file;

use std::collections::BTreeMap;
use std::path::PathBuf;

use uuid::Uuid;

pub use file::{RUN_CONFIG_NEEDS, RUN_CONFIG_VERSION, RunConfigDoc};

use crate::tx_mode::TxMode;
use crate::workspace::{RelPath, holds_secret};

/// Where a configuration is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    /// `.saveslot/run.toml`, shared with the folder.
    Workspace,
    /// `run.toml` in the config folder.
    Computer,
}

/// What a configuration runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Script {
    /// A file of the workspace a shared configuration is in.
    Inside(RelPath),
    /// Any file, for one of this computer.
    File(PathBuf),
    /// A console, by the number its draft has.
    Console(i64),
    /// Its console was closed.
    Gone,
}

/// Which data source, and which list it is in: an id in a committed file can be a copy of one of
/// the user's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceRef {
    /// By its id in the workspace's file.
    Workspace(Uuid),
    Computer(Uuid),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunConfig {
    pub id: Uuid,
    pub name: String,
    pub script: Script,
    pub source: SourceRef,
    /// The workspace a personal one belongs to; `None` in a workspace's own file.
    pub workspace: Option<Uuid>,
    pub database: Option<String>,
    pub schema: Option<String>,
    /// `None`: whatever the connection starts with.
    pub transactions: Option<TxMode>,
    pub stop_on_error: bool,
    /// Parameter values; `None` is NULL. A name that is missing is asked for.
    pub values: BTreeMap<String, Option<String>>,
}

/// Why a configuration cannot be kept as it is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unfit {
    #[error("Give the configuration a name.")]
    NoName,
    #[error("Another configuration here has this name.")]
    NameTaken,
    #[error("Choose what to run.")]
    NoScript,
    #[error("Only a file inside the workspace can be shared.")]
    ScriptOutside,
    #[error("A console stays on this computer. Save it as a file in the workspace to share it.")]
    ConsoleShared,
    #[error("Only a data source of the workspace can be shared.")]
    SourceNotShared,
    #[error("The value of {0} looks like a password or key. Leave it empty to be asked each time.")]
    SecretValue(String),
}

impl RunConfig {
    /// Whether it can be kept in `place`, beside `others`.
    pub fn check(&self, place: Place, others: &[RunConfig]) -> Result<(), Unfit> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(Unfit::NoName);
        }
        if others
            .iter()
            .any(|o| o.id != self.id && o.name.trim() == name)
        {
            return Err(Unfit::NameTaken);
        }
        match (&self.script, place) {
            (Script::Gone, _) => return Err(Unfit::NoScript),
            (Script::File(_), Place::Workspace) => return Err(Unfit::ScriptOutside),
            (Script::Console(_), Place::Workspace) => return Err(Unfit::ConsoleShared),
            _ => {}
        }
        if place == Place::Workspace && matches!(self.source, SourceRef::Computer(_)) {
            return Err(Unfit::SourceNotShared);
        }
        match self
            .values
            .iter()
            .find(|(_, v)| v.as_deref().is_some_and(holds_secret))
        {
            Some((name, _)) => Err(Unfit::SecretValue(name.clone())),
            None => Ok(()),
        }
    }
}

/// The transaction mode of a run, and whether a shared configuration's was made safer: it cannot
/// turn off what keeps an `UPDATE` on production from committing by itself.
pub fn run_mode(chosen: Option<TxMode>, place: Place, production: bool) -> (TxMode, bool) {
    match chosen {
        None => (TxMode::default_for(production), false),
        Some(TxMode::Auto) if place == Place::Workspace && production => (TxMode::Smart, true),
        Some(mode) => (mode, false),
    }
}

#[cfg(test)]
mod tests;
