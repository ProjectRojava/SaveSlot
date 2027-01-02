//! The archive as text. `version` and `needs` are looked at before anything else, so that a newer
//! SaveSlot can change the rest.

use std::collections::BTreeMap;

use serde::Serialize;
use toml_edit::{DocumentMut, Item, Table};

use super::{Archive, ConfigFile};
use crate::external_tool::{ExternalTool, ToolOutput, ToolsDoc};
use crate::folders::normalize_path;
use crate::workspace::{FormatError, read_entry, read_source, source_entry};
use crate::{ConnectionProfile, FolderMeta, SavedProfile};

pub const ARCHIVE_VERSION: u32 = 1;
/// The oldest SaveSlot that reads this form.
pub const ARCHIVE_NEEDS: &str = "0.10.0";

/// The settings that are tables themselves: each colour is a setting of its own.
const COLORS: &str = "editor.colors";

/// The keys of a connection, as `ConnectionProfile` writes them.
const CONNECTION_KEYS: [&str; 22] = [
    "id",
    "name",
    "engine",
    "sqlite",
    "duckdb",
    "ddl",
    "color",
    "folder",
    "host",
    "port",
    "database",
    "user",
    "auth",
    "transport",
    "session",
    "auth_source",
    "tls",
    "read_only",
    "connect_timeout",
    "options",
    "expected_flavor",
    "visibility",
];
/// More unknown keys than this in one connection are not named.
const MOST_UNKNOWN: usize = 20;
const TOOL_KEYS: [&str; 5] = ["name", "program", "arguments", "folder", "output"];
const FOLDER_KEYS: [&str; 2] = ["path", "color"];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArchiveError {
    #[error("this file is not a settings export of SaveSlot")]
    NotAnArchive,
    #[error("the file is damaged: {0}")]
    Damaged(FormatError),
    #[error("{}", match needs {
        Some(v) => format!("a newer SaveSlot made this file; it needs SaveSlot {v} or newer"),
        None => "a newer SaveSlot made this file".to_string(),
    })]
    Newer { needs: Option<String> },
}

/// `text` if it looks like a release (`0.11.0`, `0.11.0-beta.1`). It is shown to the user, so
/// anything else in its place is ignored.
pub fn release_name(text: &str) -> Option<String> {
    let release = text.len() <= 20
        && text.starts_with(|c: char| c.is_ascii_digit())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
    release.then(|| text.to_owned())
}

#[derive(Serialize)]
struct Form<'a> {
    version: u32,
    needs: &'static str,
    made_by: &'a str,
    #[serde(skip_serializing_if = "toml::Table::is_empty")]
    settings: toml::Table,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    files: BTreeMap<&'a str, &'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool: Vec<ToolForm<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    folder: Vec<&'a FolderMeta>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    connection: Vec<SavedProfile<'a>>,
}

#[derive(Serialize)]
struct ToolForm<'a> {
    name: &'a str,
    program: &'a str,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    arguments: &'a [String],
    #[serde(skip_serializing_if = "str::is_empty")]
    folder: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<&'static str>,
}

fn tool_form(tool: &ExternalTool) -> ToolForm<'_> {
    ToolForm {
        name: &tool.name,
        program: &tool.program,
        arguments: &tool.arguments,
        folder: &tool.folder,
        output: (tool.output == ToolOutput::Console).then_some("console"),
    }
}

/// The tables a setting is written in, and its name in the last.
fn place_of(key: &str) -> Vec<&str> {
    match key.strip_prefix(COLORS).and_then(|r| r.strip_prefix('.')) {
        Some(color) => ["editor", "colors"]
            .into_iter()
            .chain(color.split('.'))
            .collect(),
        None => key.splitn(2, '.').collect(),
    }
}

fn nested(settings: &BTreeMap<String, toml::Value>) -> toml::Table {
    let mut all = toml::Table::new();
    for (key, value) in settings {
        let mut place = place_of(key);
        let Some(name) = place.pop() else { continue };
        let mut table = Some(&mut all);
        for step in place {
            table = table.and_then(|t| {
                t.entry(step)
                    .or_insert_with(|| toml::Value::Table(toml::Table::new()))
                    .as_table_mut()
            });
        }
        if let Some(table) = table {
            table.insert(name.to_string(), value.clone());
        }
    }
    all
}

impl Archive {
    pub fn to_text(&self) -> String {
        let form = Form {
            version: ARCHIVE_VERSION,
            needs: ARCHIVE_NEEDS,
            made_by: &self.made_by,
            settings: nested(&self.settings),
            files: self
                .files
                .iter()
                .map(|(f, text)| (f.path(), text.as_str()))
                .collect(),
            tool: self.tools.iter().map(tool_form).collect(),
            folder: self.folders.iter().collect(),
            connection: self.connections.iter().map(SavedProfile).collect(),
        };
        // Only a path that is not text cannot be written, and a profile with one cannot be saved
        // either.
        toml::to_string_pretty(&form).unwrap_or_default()
    }
}

/// A name out of the file, to be shown on one line.
fn shown(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(100).collect()
}

/// Reads an archive, and says what in it was not understood.
pub fn read(text: &str) -> Result<(Archive, Vec<String>), ArchiveError> {
    let doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
        ArchiveError::Damaged(FormatError::from_toml(text, &e))
    })?;
    let version = doc.get("version").and_then(Item::as_integer);
    let made_by = doc.get("made_by").and_then(Item::as_str);
    let (Some(version), Some(made_by)) = (version, made_by) else {
        return Err(ArchiveError::NotAnArchive);
    };
    if version > i64::from(ARCHIVE_VERSION) {
        let needs = doc.get("needs").and_then(Item::as_str);
        return Err(ArchiveError::Newer {
            needs: needs.and_then(release_name),
        });
    }
    let mut archive = Archive {
        made_by: release_name(made_by).unwrap_or_default(),
        ..Archive::default()
    };
    let mut notes = Vec::new();
    for (key, item) in doc.iter() {
        let understood = match key {
            "version" | "needs" | "made_by" => true,
            "settings" => read_settings(item, &mut archive, &mut notes),
            "files" => read_files(item, &mut archive, &mut notes),
            "tool" => read_tools(item, &mut archive, &mut notes),
            "folder" => read_folders(item, &mut archive, &mut notes),
            "connection" => read_connections(item, &mut archive, &mut notes),
            _ => false,
        };
        if !understood {
            notes.push(format!("{}: SaveSlot does not know this.", shown(key)));
        }
    }
    Ok((archive, notes))
}

fn read_settings(item: &Item, archive: &mut Archive, notes: &mut Vec<String>) -> bool {
    let Some(table) = item.as_table_like() else {
        return false;
    };
    let mut doc = DocumentMut::new();
    for (key, item) in table.iter() {
        doc.insert(key, item.clone());
    }
    let Ok(all) = toml::from_str::<toml::Table>(&doc.to_string()) else {
        return false;
    };
    for (section, value) in all {
        let toml::Value::Table(keys) = value else {
            notes.push(format!("{}: SaveSlot does not know this.", shown(&section)));
            continue;
        };
        for (key, value) in keys {
            let key = format!("{section}.{key}");
            match value {
                toml::Value::Table(modes) if key == COLORS => {
                    for (mode, colors) in modes {
                        let toml::Value::Table(colors) = colors else {
                            notes.push(format!(
                                "{key}.{}: this is not a list of colours.",
                                shown(&mode)
                            ));
                            continue;
                        };
                        for (part, color) in colors {
                            archive
                                .settings
                                .insert(format!("{key}.{mode}.{part}"), color);
                        }
                    }
                }
                value => {
                    archive.settings.insert(key, value);
                }
            }
        }
    }
    true
}

fn read_files(item: &Item, archive: &mut Archive, notes: &mut Vec<String>) -> bool {
    let Some(table) = item.as_table_like() else {
        return false;
    };
    for (path, item) in table.iter() {
        let read = ConfigFile::parse(path).and_then(|file| {
            if archive.files.keys().any(|f| f.is_same(&file)) {
                return Err("another file has this name, apart from capitals".into());
            }
            let text = item.as_str().ok_or("it is not a text")?;
            Ok((file, text.to_string()))
        });
        match read {
            Ok((file, text)) => {
                archive.files.insert(file, text);
            }
            Err(why) => notes.push(format!("{}: left out, because {why}.", shown(path))),
        }
    }
    true
}

fn unknown_keys(table: &Table, known: &[&str], name: &str, notes: &mut Vec<String>) {
    for (key, _) in table.iter() {
        if !known.contains(&key) {
            notes.push(format!(
                "{}: SaveSlot does not know `{}`.",
                shown(name),
                shown(key)
            ));
        }
    }
}

fn name_in(table: &Table) -> &str {
    table.get("name").and_then(Item::as_str).unwrap_or("?")
}

fn read_tools(item: &Item, archive: &mut Archive, notes: &mut Vec<String>) -> bool {
    let Some(tables) = item.as_array_of_tables() else {
        return false;
    };
    for table in tables.iter() {
        unknown_keys(table, &TOOL_KEYS, name_in(table), notes);
    }
    let (tools, left_out) = ToolsDoc::of(tables.clone()).tools();
    archive.tools = tools;
    notes.extend(left_out);
    true
}

fn read_folders(item: &Item, archive: &mut Archive, notes: &mut Vec<String>) -> bool {
    let Some(tables) = item.as_array_of_tables() else {
        return false;
    };
    for table in tables.iter() {
        let path = table.get("path").and_then(Item::as_str).unwrap_or("?");
        unknown_keys(table, &FOLDER_KEYS, path, notes);
        let known = archive.folders.iter().any(|f| f.path == path);
        match folder(table) {
            Some(folder) if !known => archive.folders.push(folder),
            _ => notes.push(format!("{}: this folder could not be read.", shown(path))),
        }
    }
    true
}

fn folder(table: &Table) -> Option<FolderMeta> {
    let mut doc = DocumentMut::new();
    *doc.as_table_mut() = table.clone();
    let folder: FolderMeta = toml::from_str(&doc.to_string()).ok()?;
    let clean = normalize_path(&folder.path).ok().flatten()?;
    (clean == folder.path).then_some(folder)
}

fn read_connections(item: &Item, archive: &mut Archive, notes: &mut Vec<String>) -> bool {
    let Some(tables) = item.as_array_of_tables() else {
        return false;
    };
    for table in tables.iter() {
        let name = name_in(table);
        match connection(table) {
            Ok(profile) => {
                unknown_keys(table, &CONNECTION_KEYS, name, notes);
                notes.extend(unknown_inside(table).into_iter().map(|key| {
                    format!("{}: SaveSlot does not know `{}`.", shown(name), shown(&key))
                }));
                archive.connections.push(profile);
            }
            Err(why) => notes.push(format!(
                "{}: left out, because {}.",
                shown(name),
                shown(&why)
            )),
        }
    }
    true
}

/// A step into a value: a table's key, or a place in a list.
#[derive(Clone, Copy)]
enum Step<'a> {
    Key(&'a str),
    At(usize),
}

/// The keys inside the tables of a connection that SaveSlot does not read, such as `tls.odd`, each
/// once. There are many, and some go with one kind of a thing only, so no list of them is kept: the
/// reader itself is asked. It does not mind what an unknown key holds, and refuses a number or a
/// text in the place of any other.
fn unknown_inside(table: &Table) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(entry) = source_entry(table) else {
        return found;
    };
    for (key, value) in &entry {
        // The names in `options` are the user's.
        let is_ours = CONNECTION_KEYS.contains(&key.as_str()) && key != "options";
        let mut path = vec![Step::Key(key)];
        // Some parts are not read at all, such as the server's of a DDL folder.
        if is_ours && matches!(value, toml::Value::Table(_)) && !is_ignored(&entry, &path) {
            look_inside(&entry, value, &mut path, &mut found);
        }
    }
    found
}

fn look_inside<'a>(
    entry: &toml::Table,
    value: &'a toml::Value,
    path: &mut Vec<Step<'a>>,
    found: &mut Vec<String>,
) {
    match value {
        toml::Value::Table(table) => {
            for (key, value) in table {
                if found.len() >= MOST_UNKNOWN {
                    return;
                }
                path.push(Step::Key(key));
                if is_ignored(entry, path) {
                    let keys = path.iter().filter_map(|step| match step {
                        Step::Key(key) => Some(*key),
                        Step::At(_) => None,
                    });
                    let name = keys.collect::<Vec<_>>().join(".");
                    if !found.contains(&name) {
                        found.push(name);
                    }
                } else {
                    look_inside(entry, value, path, found);
                }
                path.pop();
            }
        }
        toml::Value::Array(all) => {
            for (at, value) in all.iter().enumerate() {
                path.push(Step::At(at));
                look_inside(entry, value, path, found);
                path.pop();
            }
        }
        _ => {}
    }
}

/// Whether the reader does not look at what is at `path`.
fn is_ignored(entry: &toml::Table, path: &[Step<'_>]) -> bool {
    let reads_with = |value: toml::Value| {
        let mut entry = toml::Value::Table(entry.clone());
        let place = path.iter().try_fold(&mut entry, |at, step| match step {
            Step::Key(key) => at.get_mut(*key),
            Step::At(index) => at.get_mut(*index),
        });
        let Some(place) = place else {
            return false;
        };
        *place = value;
        entry
            .try_into::<toml::Table>()
            .is_ok_and(|entry| read_entry(entry).is_ok())
    };
    reads_with(i64::MIN.into()) && reads_with("\0".into())
}

fn connection(table: &Table) -> Result<ConnectionProfile, String> {
    let mut profile = read_source(table)?;
    if let Some(path) = &profile.folder {
        profile.folder = normalize_path(path)?;
    }
    Ok(profile)
}
