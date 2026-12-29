//! The settings archive (ADR-105): one TOML file with a user's settings, files, tools and
//! connections, to take to another computer. An archive is somebody else's input, so its names are
//! checked here, and nothing in it is a password. No I/O here.

mod check;
mod connections;
mod form;
mod names;

use std::collections::BTreeMap;

pub use check::Found;
pub use connections::{Fate, FieldChange, Incoming, match_connections, merge_connections};
pub use form::{ARCHIVE_NEEDS, ARCHIVE_VERSION, ArchiveError, read, release_name};
pub use names::ConfigFile;

pub use crate::careful::CarefulPart;
use crate::external_tool::ExternalTool;
use crate::{ConnectionProfile, FolderMeta};

/// What can be exported and imported on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Section {
    Settings,
    Keymap,
    CodeStyle,
    Inspections,
    Templates,
    Extractors,
    Themes,
    Tools,
    DataSources,
}

impl Section {
    pub const ALL: [Self; 9] = [
        Self::Settings,
        Self::Keymap,
        Self::CodeStyle,
        Self::Inspections,
        Self::Templates,
        Self::Extractors,
        Self::Themes,
        Self::Tools,
        Self::DataSources,
    ];
}

/// What an archive holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Archive {
    /// The SaveSlot that wrote it, if the file says so.
    pub made_by: String,
    /// By `section.key`, and a colour by `editor.colors.dark.string`.
    pub settings: BTreeMap<String, toml::Value>,
    /// Files the user writes by hand, as they are.
    pub files: BTreeMap<ConfigFile, String>,
    pub tools: Vec<ExternalTool>,
    pub connections: Vec<ConnectionProfile>,
    pub folders: Vec<FolderMeta>,
}

impl Archive {
    /// How many items it has of `section`; a file is one.
    pub fn count(&self, section: Section) -> usize {
        match section {
            Section::Settings => self.settings.len(),
            Section::Tools => self.tools.len(),
            Section::DataSources => self.connections.len(),
            _ => self.files.keys().filter(|f| f.section() == section).count(),
        }
    }

    /// The part of it that is `section`.
    fn only(&self, section: Section) -> Self {
        let mut part = Self::default();
        match section {
            Section::Settings => part.settings = self.settings.clone(),
            Section::Tools => part.tools = self.tools.clone(),
            Section::DataSources => {
                part.connections = self.connections.clone();
                part.folders = self.folders.clone();
            }
            _ => {
                let files = self.files.iter().filter(|(f, _)| f.section() == section);
                part.files = files.map(|(f, text)| (f.clone(), text.clone())).collect();
            }
        }
        part
    }
}

#[cfg(test)]
mod tests;
