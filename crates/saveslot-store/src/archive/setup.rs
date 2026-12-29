//! Everything an import can change, as it is on disk now.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use saveslot_core::archive::{Archive, ConfigFile, Section};
use saveslot_core::external_tool::{ExternalTool, ToolsDoc};
use saveslot_core::keymap::{Catalogue, KeymapFile, Os, read};
use saveslot_core::{ConnectionProfile, FolderMeta};

use crate::newer::Format;
use crate::{Store, UserSettings, connections, keymap, settings, tools};

pub(super) const SETTINGS: &str = settings::FORMAT.file;
pub(super) const KEYMAP: &str = keymap::FORMAT.file;
pub(super) const TOOLS: &str = tools::FORMAT.file;
pub(super) const CONNECTIONS: &str = connections::FORMAT.file;

/// The folders whose files go into an archive, with their endings.
const FOLDERS: [(&str, &str, Section); 3] = [
    ("templates", "toml", Section::Templates),
    ("extractors", "jinja", Section::Extractors),
    ("themes", "json", Section::Themes),
];

/// The largest text of a section, as where these files are used.
pub(super) fn limit(section: Section) -> (u64, &'static str) {
    match section {
        Section::Extractors => (256 * 1024, "it is larger than 256 KiB"),
        _ => (1024 * 1024, "it is larger than 1 MiB"),
    }
}

/// A file as it was found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct OnDisk {
    /// `None` if there is no file, or it cannot be read.
    pub text: Option<String>,
    /// Why it cannot be written, to go into a sentence.
    pub blocked: Option<String>,
    /// Why what is in it cannot be exported.
    pub unusable: Option<String>,
}

impl OnDisk {
    /// Neither read nor written.
    fn bad(why: impl Into<String>) -> Self {
        let why = why.into();
        Self {
            text: None,
            blocked: Some(why.clone()),
            unusable: Some(why),
        }
    }

    fn damaged(&mut self, why: impl std::fmt::Display) {
        let why = format!("it cannot be read: {why}");
        self.blocked = Some(why.clone());
        self.unusable = Some(why);
    }
}

/// Everything an import can change, as it is on disk. Reading it changes no file.
#[derive(Debug, Clone)]
pub struct Setup {
    pub(super) os: Os,
    pub(super) catalogue: &'static Catalogue,
    /// By path in the config folder, with `/`. Also those in [`Self::named`].
    pub(super) files: BTreeMap<String, OnDisk>,
    /// The files that go into an archive as they are.
    pub(super) named: BTreeMap<ConfigFile, OnDisk>,
    pub(super) settings: UserSettings,
    pub(super) keymap: KeymapFile,
    pub(super) tools: Vec<ExternalTool>,
    pub(super) connections: Vec<ConnectionProfile>,
    pub(super) folders: Vec<FolderMeta>,
    problems: Vec<(Section, String)>,
}

fn read_file(path: &Path, max: Option<(u64, &str)>) -> OnDisk {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return OnDisk::default(),
        Err(e) => return OnDisk::bad(format!("it cannot be read: {e}")),
    };
    // A link can lead into a folder kept elsewhere; writing would put a file in its place.
    let blocked = meta
        .file_type()
        .is_symlink()
        .then(|| "the file here is a link".to_string());
    match fs::metadata(path) {
        Ok(meta) if !meta.is_file() => return OnDisk::bad("it is not a file"),
        Ok(meta) => {
            if let Some((_, why)) = max.filter(|(max, _)| meta.len() > *max) {
                return OnDisk::bad(why);
            }
        }
        Err(e) => return OnDisk::bad(format!("it cannot be read: {e}")),
    }
    match fs::read_to_string(path) {
        Ok(text) => OnDisk {
            text: Some(text),
            blocked,
            unusable: None,
        },
        Err(e) => OnDisk::bad(format!("it cannot be read: {e}")),
    }
}

impl Store {
    pub fn read_setup(&self, os: Os, catalogue: &'static Catalogue) -> Setup {
        let mut setup = Setup {
            os,
            catalogue,
            files: BTreeMap::new(),
            named: BTreeMap::new(),
            settings: UserSettings::default(),
            keymap: KeymapFile::default(),
            tools: Vec::new(),
            connections: Vec::new(),
            folders: Vec::new(),
            problems: Vec::new(),
        };
        self.read_settings_file(&mut setup);
        self.read_keymap_file(&mut setup);
        for (name, section) in [
            ("code-style.toml", Section::CodeStyle),
            ("inspections.toml", Section::Inspections),
        ] {
            let mut file = read_file(&self.config_dir.join(name), Some(limit(section)));
            if let Some(text) = &file.text
                && let Err(e) = text.parse::<toml_edit::DocumentMut>()
            {
                file.damaged(e.message().to_owned());
            }
            setup.put_named(name, file);
        }
        self.read_folders(&mut setup);
        self.read_tools_file(&mut setup);
        self.read_connections_file(&mut setup);
        setup
    }

    /// A file with a format number, which a newer SaveSlot may have written.
    fn read_versioned(&self, format: &Format) -> OnDisk {
        match self.newer_config_file(format) {
            Some(newer) => {
                let why = match newer.needs {
                    Some(v) => format!("a newer SaveSlot saved it; it needs SaveSlot {v} or newer"),
                    None => "a newer SaveSlot saved it".to_string(),
                };
                OnDisk {
                    // So that a change of it is noticed too.
                    text: fs::read_to_string(newer.path).ok(),
                    blocked: Some(why.clone()),
                    unusable: Some(why),
                }
            }
            None => read_file(&self.config_dir.join(format.file), None),
        }
    }

    fn read_settings_file(&self, setup: &mut Setup) {
        let mut file = self.read_versioned(&settings::FORMAT);
        if let (Some(text), None) = (&file.text, &file.unusable) {
            match settings::parse(text) {
                Ok(settings) => setup.settings = settings,
                Err(e) => file.damaged(e.message().to_owned()),
            }
        }
        setup.put(SETTINGS, Section::Settings, file);
    }

    fn read_keymap_file(&self, setup: &mut Setup) {
        let mut file = self.read_versioned(&keymap::FORMAT);
        if let (Some(text), None) = (&file.text, &file.unusable) {
            match read(text, setup.os, setup.catalogue) {
                Ok(keymap) => setup.keymap = keymap,
                Err(e) => file.damaged(e.message().to_owned()),
            }
        }
        setup.put_named(KEYMAP, file);
    }

    fn read_folders(&self, setup: &mut Setup) {
        for (folder, ending, section) in FOLDERS {
            let entries = match fs::read_dir(self.config_dir.join(folder)) {
                Ok(entries) => entries,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => {
                    let why = format!("{folder} cannot be read: {e}");
                    setup.problems.push((section, why.clone()));
                    setup
                        .files
                        .insert(folder.to_string(), OnDisk::bad("the folder cannot be read"));
                    continue;
                }
            };
            for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let name = format!("{folder}/{name}");
                if path.extension().is_none_or(|x| x != ending) {
                    // Only its name counts: some systems take `A.JSON` for `a.json`.
                    setup
                        .files
                        .insert(name, OnDisk::bad("another file has this name"));
                    continue;
                }
                let file = read_file(&path, Some(limit(section)));
                match ConfigFile::parse(&name) {
                    Ok(_) => setup.put_named(&name, file),
                    Err(why) => {
                        setup.problems.push((section, format!("{name}: {why}")));
                        setup.files.insert(name, file);
                    }
                }
            }
        }
        setup.problems.sort();
    }

    fn read_tools_file(&self, setup: &mut Setup) {
        let mut file = self.read_versioned(&tools::FORMAT);
        if let (Some(text), None) = (&file.text, &file.unusable) {
            match ToolsDoc::parse(text) {
                Ok(doc) => {
                    let (tools, notes) = doc.tools();
                    setup.tools = tools;
                    let notes = notes.into_iter().map(|n| (Section::Tools, n));
                    setup.problems.extend(notes);
                }
                Err(e) => file.damaged(e),
            }
        }
        setup.put(TOOLS, Section::Tools, file);
    }

    fn read_connections_file(&self, setup: &mut Setup) {
        let mut file = self.read_versioned(&connections::FORMAT);
        if let (Some(text), None) = (&file.text, &file.unusable) {
            match connections::parse_list(text) {
                Ok((connections, folders)) => {
                    setup.connections = connections;
                    setup.folders = folders;
                }
                Err(e) => file.damaged(e.message().to_owned()),
            }
        }
        setup.put(CONNECTIONS, Section::DataSources, file);
    }
}

impl Setup {
    fn put(&mut self, name: &str, section: Section, file: OnDisk) {
        if let Some(why) = &file.unusable {
            self.problems.push((section, format!("{name}: {why}")));
        }
        self.files.insert(name.to_string(), file);
    }

    fn put_named(&mut self, name: &str, file: OnDisk) {
        let Ok(config) = ConfigFile::parse(name) else {
            return;
        };
        self.named.insert(config.clone(), file.clone());
        self.put(name, config.section(), file);
    }

    /// Why the file at `path` cannot be written.
    pub(super) fn blocked(&self, path: &str) -> Option<&str> {
        self.files.get(path)?.blocked.as_deref()
    }

    pub(super) fn text(&self, path: &str) -> Option<&str> {
        self.files.get(path)?.text.as_deref()
    }

    /// Whether nothing on disk was changed between the two.
    pub(super) fn is_as(&self, other: &Self) -> bool {
        self.files == other.files
    }

    /// What of it cannot be exported.
    pub fn problems(&self) -> &[(Section, String)] {
        &self.problems
    }

    /// The parts of it that are `sections`.
    pub fn archive(&self, sections: &BTreeSet<Section>) -> Archive {
        let mut archive = Archive {
            made_by: env!("CARGO_PKG_VERSION").to_string(),
            ..Archive::default()
        };
        if sections.contains(&Section::Settings) {
            let defaults = settings::flat_with_colors(&UserSettings::default());
            archive.settings = settings::flat_with_colors(&self.settings)
                .into_iter()
                .filter(|(key, value)| {
                    !PLACES.contains(&key.as_str()) && defaults.get(key) != Some(value)
                })
                .collect();
        }
        let named = self.named.iter();
        archive.files = named
            .filter(|(f, on_disk)| sections.contains(&f.section()) && on_disk.unusable.is_none())
            .filter_map(|(f, on_disk)| Some((f.clone(), on_disk.text.clone()?)))
            .collect();
        if sections.contains(&Section::Tools) {
            archive.tools.clone_from(&self.tools);
        }
        if sections.contains(&Section::DataSources) {
            archive.connections.clone_from(&self.connections);
            archive.folders.clone_from(&self.folders);
        }
        archive
    }
}

/// Settings that name a place on one computer.
pub(super) const PLACES: [&str; 2] = ["advanced.pg_tools_dir", "advanced.mysql_tools_dir"];
