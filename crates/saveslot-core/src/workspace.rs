//! The workspace file, `.saveslot/workspace.toml` (ADR-085): data sources and the mapping of
//! files to them, kept in a document that preserves the keys SaveSlot does not know.
//!
//! A workspace travels in Git, so what it says is somebody else's input: [`WorkspaceDoc::sources`]
//! leaves out everything a committed file may not decide. No file system here.

mod secrets;

use std::collections::BTreeMap;

use serde::Deserialize as _;
use serde::de::IntoDeserializer as _;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};
use uuid::Uuid;

pub(crate) use secrets::holds_secret;
pub use secrets::{SecretFound, check_secrets, is_secret_name, is_secret_parameter};

use crate::EngineKind;
use crate::careful::CarefulPart;
use crate::profile::{
    AuthSource, ConnectionProfile, DdlSettings, SavedProfile, Transport, complete_saved_profile,
};

/// The newest format this version reads and writes.
pub const WORKSPACE_FORMAT: i64 = 2;
/// What a workspace is written as until it holds a DDL folder, which SaveSlot 0.9 cannot read.
const BASE_FORMAT: i64 = 1;

/// Why a workspace file could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}{message}", line.map(|l| format!("line {l}: ")).unwrap_or_default())]
pub struct FormatError {
    pub line: Option<usize>,
    pub message: String,
}

impl FormatError {
    pub(crate) fn from_toml(text: &str, e: &toml_edit::TomlError) -> Self {
        Self {
            line: e
                .span()
                .and_then(|s| text.get(..s.start))
                .map(|before| before.matches('\n').count() + 1),
            message: e.message().to_string(),
        }
    }
}

/// A path inside the workspace folder, with `/` separators. The folder itself is [`RelPath::root`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RelPath(String);

impl RelPath {
    pub fn root() -> Self {
        Self(String::new())
    }

    /// `None` for anything that could leave the folder: absolute paths, drive letters and `..`.
    pub fn new(s: &str) -> Option<Self> {
        let s = s.replace('\\', "/");
        if s.starts_with('/') || s.chars().nth(1) == Some(':') {
            return None;
        }
        let mut parts = Vec::new();
        for part in s.split('/') {
            match part {
                "" | "." => {}
                ".." => return None,
                p => parts.push(p),
            }
        }
        Some(Self(parts.join("/")))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn parent(&self) -> Option<RelPath> {
        match self.0.rsplit_once('/') {
            Some((p, _)) => Some(Self(p.to_string())),
            None => (!self.0.is_empty()).then(Self::root),
        }
    }

    /// The name of the key in `[mapping]`: `.` for the folder itself.
    fn key(&self) -> &str {
        if self.0.is_empty() { "." } else { &self.0 }
    }
}

/// What a file or folder is bound to. An unset field is inherited from the folder above.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mapping {
    pub source: Option<Uuid>,
    pub database: Option<String>,
    pub schema: Option<String>,
}

impl Mapping {
    pub fn is_empty(&self) -> bool {
        self.source.is_none() && self.database.is_none() && self.schema.is_none()
    }

    fn overlay(&mut self, lower: &Mapping) {
        if lower.source.is_some() {
            self.source = lower.source;
        }
        if lower.database.is_some() {
            self.database = lower.database.clone();
        }
        if lower.schema.is_some() {
            self.schema = lower.schema.clone();
        }
    }
}

/// The mapping in force for `path`: the folder's, then each folder's below it, then its own.
pub fn resolve_mapping(all: &BTreeMap<RelPath, Mapping>, path: &RelPath) -> Mapping {
    let mut chain = vec![path.clone()];
    while let Some(parent) = chain.last().and_then(RelPath::parent) {
        chain.push(parent);
    }
    let mut out = Mapping::default();
    for p in chain.iter().rev() {
        if let Some(m) = all.get(p) {
            out.overlay(m);
        }
    }
    out
}

/// The id the keychain stores a workspace data source's password under. The source id is in a
/// committed file and can be copied into another, so the target is part of it: if any of it
/// differs, SaveSlot asks again instead of sending a stored password somewhere new.
pub fn secret_key(workspace: Uuid, p: &ConnectionProfile) -> Uuid {
    let transport = match &p.transport {
        Transport::Direct => String::from("direct"),
        Transport::Socks5 { host, port, user } => format!("socks5 {host:?} {port} {user:?}"),
        Transport::HttpConnect { host, port, user } => format!("http {host:?} {port} {user:?}"),
    };
    // Debug-quoted, so no value can imitate the separator.
    let mut target = format!(
        "{}|{}|{:?}|{}|{:?}|{:?}|{transport}|{:?}|{:?}|{:?}|{:?}",
        p.id,
        p.engine.display_name(),
        p.host,
        p.port,
        p.database,
        p.user,
        p.tls.mode,
        p.tls.ca_path,
        p.options.get("options"),
        p.sqlite.as_ref().map(|s| &s.path),
    );
    // Added only when there is one: the keys of other data sources must not change.
    if let Some(ddl) = &p.ddl {
        target.push_str(&format!("|{:?}", ddl.path));
    }
    Uuid::new_v5(&workspace, target.as_bytes())
}

/// Takes out what a committed file may not say (ADR-085), and says what was taken.
fn sanitise(mut p: ConnectionProfile) -> (ConnectionProfile, Vec<String>) {
    let mut warnings = Vec::new();
    let name = p.name.clone();
    let mut warn = |what: &str| warnings.push(format!("{name}: {what} ignored in a workspace."));
    for part in CarefulPart::ALL {
        if !part.is_in(&p) {
            continue;
        }
        part.take_out(&mut p);
        warn(match part {
            CarefulPart::StartupScript => "the startup script is",
            CarefulPart::SessionSets => "the extra SET lines are",
            CarefulPart::PasswordSource => "the password source is",
            CarefulPart::ClientCertificate => "the client certificate is",
            CarefulPart::Options => "connection options are",
        });
    }
    p.proxy_password = None;
    (p, warnings)
}

/// What `p` holds that a data source in a committed file may not (ADR-085). Its password source
/// is not listed: that one is kept on this computer instead.
pub fn not_shareable(p: &ConnectionProfile) -> Vec<String> {
    let mut p = p.clone();
    p.auth_source = AuthSource::Keychain;
    sanitise(p).1
}

/// Whether a committed file may name `source` as the password source.
pub fn shareable_source(source: &AuthSource) -> bool {
    !source.is_external()
}

/// Whether a DDL folder, or one of the files it reads first, is named by a path that could leave
/// the folder it is relative to.
pub fn leaves_workspace(ddl: &DdlSettings) -> bool {
    ddl.path.to_str().and_then(RelPath::new).is_none()
        || ddl.read_first.iter().any(|e| RelPath::new(e).is_none())
}

/// Leaves out a DDL folder that points outside the workspace, and writes the path of one inside it
/// the one way (`.`, or with `/`), so its key does not depend on how it was typed.
fn confine(mut p: ConnectionProfile) -> Result<ConnectionProfile, String> {
    if let Some(ddl) = &mut p.ddl {
        let inside = ddl.path.to_str().and_then(RelPath::new);
        match inside {
            Some(path) if !leaves_workspace(ddl) => ddl.path = path.key().into(),
            _ => {
                return Err(format!(
                    "{}: left out, because it points outside the workspace.",
                    p.name
                ));
            }
        }
    }
    Ok(p)
}

/// A table as a profile, unsanitised.
pub(crate) fn read_source(t: &Table) -> Result<ConnectionProfile, String> {
    read_entry(source_entry(t)?)
}

/// The database type of an entry, if this version has none of that name.
fn unknown_kind(t: &Table) -> Option<&str> {
    let kind = t.get("engine")?.as_str()?;
    let known = EngineKind::deserialize(kind.into_deserializer());
    known.map_err(|_: serde::de::value::Error| kind).err()
}

/// The entry as plain values.
pub(crate) fn source_entry(t: &Table) -> Result<toml::Table, String> {
    let mut doc = DocumentMut::new();
    *doc.as_table_mut() = t.clone();
    toml::from_str(&doc.to_string()).map_err(|e: toml::de::Error| e.message().to_string())
}

pub(crate) fn read_entry(mut entry: toml::Table) -> Result<ConnectionProfile, String> {
    complete_saved_profile(&mut entry);
    entry
        .try_into()
        .map_err(|e: toml::de::Error| e.message().to_string())
}

fn source_table(p: &ConnectionProfile) -> Option<Table> {
    let text = toml::to_string(&SavedProfile(p)).ok()?;
    let mut table = text.parse::<DocumentMut>().ok()?.as_table().clone();
    set_positions(&mut table, None);
    Some(table)
}

/// Says where in the text `table` and the tables inside it are written. A table parsed on its own
/// keeps the places it had there, and `to_text` would sort it by them in among the others.
pub(crate) fn set_positions(table: &mut Table, at: Option<isize>) {
    table.set_position(at);
    for (_, item) in table.iter_mut() {
        match item {
            Item::Table(inner) => set_positions(inner, at),
            Item::ArrayOfTables(all) => all.iter_mut().for_each(|t| set_positions(t, at)),
            _ => {}
        }
    }
}

/// The furthest place in the text of `table` or a table inside it.
pub(crate) fn last_position(table: &Table) -> Option<isize> {
    let inside = table.iter().filter_map(|(_, item)| match item {
        Item::Table(inner) => last_position(inner),
        Item::ArrayOfTables(all) => all.iter().filter_map(last_position).max(),
        _ => None,
    });
    inside.chain(table.position()).max()
}

/// Writes `new` over `entry`. `old` is what SaveSlot would write for the entry as it was: a key
/// in it and not in `new` was taken away on purpose; a key in neither is one SaveSlot does not
/// know, and stays.
fn merge(entry: &mut Table, old: &Table, new: &Table) {
    for (key, _) in old.iter() {
        if !new.contains_key(key) {
            entry.remove(key);
        }
    }
    for (key, item) in new.iter() {
        let nested = (
            entry.get_mut(key).and_then(Item::as_table_mut),
            item.as_table(),
        );
        if let (Some(into), Some(table)) = nested {
            let empty = Table::new();
            let was = old.get(key).and_then(Item::as_table).unwrap_or(&empty);
            merge(into, was, table);
        } else {
            entry.insert(key, item.clone());
        }
    }
}

/// `workspace.toml`, kept as the document it was read from.
#[derive(Debug, Clone)]
pub struct WorkspaceDoc {
    doc: DocumentMut,
}

impl WorkspaceDoc {
    pub fn new(id: Uuid) -> Self {
        let mut doc = DocumentMut::new();
        doc["format"] = value(BASE_FORMAT);
        doc["id"] = value(id.to_string());
        Self { doc }
    }

    pub fn parse(text: &str) -> Result<Self, FormatError> {
        let doc: DocumentMut = text
            .parse()
            .map_err(|e: toml_edit::TomlError| FormatError::from_toml(text, &e))?;
        let id = doc.get("id").and_then(Item::as_str);
        if id.is_none_or(|s| Uuid::parse_str(s).is_err()) {
            return Err(FormatError {
                line: None,
                message: "the workspace has no valid id".into(),
            });
        }
        Ok(Self { doc })
    }

    pub fn id(&self) -> Uuid {
        self.doc
            .get("id")
            .and_then(Item::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .unwrap_or(Uuid::nil())
    }

    /// Written by a newer SaveSlot: read as far as it can be, and not written.
    pub fn is_newer(&self) -> bool {
        self.doc
            .get("format")
            .and_then(Item::as_integer)
            .is_some_and(|f| f > WORKSPACE_FORMAT)
    }

    fn source_tables(&self) -> impl Iterator<Item = &Table> {
        self.doc
            .get("data_source")
            .and_then(Item::as_array_of_tables)
            .into_iter()
            .flat_map(ArrayOfTables::iter)
    }

    /// The data sources, without what a committed file may not say, and what was wrong.
    pub fn sources(&self) -> (Vec<ConnectionProfile>, Vec<String>) {
        let mut out: Vec<ConnectionProfile> = Vec::new();
        let mut warnings = Vec::new();
        for table in self.source_tables() {
            let name = table.get("name").and_then(Item::as_str).unwrap_or("?");
            if let Err(found) = check_secrets("workspace.toml", &table.to_string()) {
                warnings.push(format!(
                    "{name}: {} looks like {}. Take it out of the file.",
                    found.key, found.what
                ));
            }
            match read_source(table).map(confine) {
                Ok(Err(outside)) => warnings.push(outside),
                Ok(Ok(p)) if out.iter().any(|o| o.id == p.id) => {
                    warnings.push(format!(
                        "{}: a second data source with the same id.",
                        p.name
                    ));
                }
                Ok(Ok(p)) => {
                    let (p, w) = sanitise(p);
                    out.push(p);
                    warnings.extend(w);
                }
                Err(e) => warnings.push(match unknown_kind(table) {
                    Some(kind) => format!(
                        "{name}: left out, because this SaveSlot does not know the database type \
                         \"{kind}\". A newer SaveSlot may."
                    ),
                    None => format!("{name}: left out, because it cannot be read: {e}"),
                }),
            }
        }
        (out, warnings)
    }

    fn source_position(&self, id: Uuid) -> Option<usize> {
        let id = id.to_string();
        self.source_tables()
            .position(|t| t.get("id").and_then(Item::as_str) == Some(id.as_str()))
    }

    pub fn set_source(&mut self, p: &ConnectionProfile) {
        let Some(mut new) = source_table(p) else {
            return;
        };
        let position = self.source_position(p.id);
        let all = self
            .doc
            .entry("data_source")
            .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
        let Some(all) = all.as_array_of_tables_mut() else {
            return;
        };
        match position.and_then(|i| all.get_mut(i)) {
            Some(entry) => {
                let old = read_source(entry)
                    .ok()
                    .and_then(|p| source_table(&p))
                    .unwrap_or_default();
                merge(entry, &old, &new);
            }
            None => {
                // After every table of the entries before, in whatever order theirs were written.
                let end = all.iter().filter_map(last_position).max();
                set_positions(&mut new, end);
                all.push(new);
            }
        }
        let format = self.doc.get("format").and_then(Item::as_integer);
        if p.ddl.is_some() && format.is_none_or(|f| f < WORKSPACE_FORMAT) {
            self.doc["format"] = value(WORKSPACE_FORMAT);
        }
    }

    pub fn remove_source(&mut self, id: Uuid) {
        let Some(at) = self.source_position(id) else {
            return;
        };
        if let Some(all) = self
            .doc
            .get_mut("data_source")
            .and_then(Item::as_array_of_tables_mut)
        {
            all.remove(at);
        }
    }

    /// Entries whose path could leave the folder are left out.
    pub fn mappings(&self) -> BTreeMap<RelPath, Mapping> {
        let Some(table) = self.doc.get("mapping").and_then(Item::as_table_like) else {
            return BTreeMap::new();
        };
        table
            .iter()
            .filter_map(|(path, item)| {
                let t = item.as_table_like()?;
                let text = |k| t.get(k).and_then(Item::as_str).map(str::to_string);
                let m = Mapping {
                    // One that is not an id names no data source, which is not the same as
                    // naming none: the file must not become free to run anywhere.
                    source: t.get("source").map(|s| {
                        s.as_str()
                            .and_then(|s| Uuid::parse_str(s).ok())
                            .unwrap_or(Uuid::nil())
                    }),
                    database: text("database"),
                    schema: text("schema"),
                };
                Some((RelPath::new(path)?, m))
            })
            .collect()
    }

    pub fn set_mapping(&mut self, path: &RelPath, mapping: Option<Mapping>) {
        let all = self.doc.entry("mapping").or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        let Some(all) = all.as_table_mut() else {
            return;
        };
        let Some(m) = mapping.filter(|m| !m.is_empty()) else {
            all.remove(path.key());
            return;
        };
        let entry = all
            .entry(path.key())
            .or_insert_with(|| Item::Table(Table::new()));
        let Some(entry) = entry.as_table_mut() else {
            return;
        };
        for (key, v) in [
            ("source", m.source.map(|s| s.to_string())),
            ("database", m.database),
            ("schema", m.schema),
        ] {
            match v {
                Some(v) => entry[key] = value(v),
                None => {
                    entry.remove(key);
                }
            }
        }
    }

    pub fn to_text(&self) -> String {
        self.doc.to_string()
    }
}

#[cfg(test)]
mod tests;
