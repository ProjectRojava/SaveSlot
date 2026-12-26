//! The text of `run.toml`, in a workspace or in the config folder. A change touches one entry, and
//! of that only what is different, so comments, unknown keys and other people's changes stay.

use std::path::{Path, PathBuf};

use toml_edit::{ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value, value};
use uuid::Uuid;

use super::{Place, RunConfig, Script, SourceRef};
use crate::tx_mode::TxMode;
use crate::workspace::{FormatError, RelPath, is_secret_name, last_position, set_positions};

/// The version of the form, in both places.
pub const RUN_CONFIG_VERSION: u32 = 1;
/// The oldest SaveSlot that reads this form.
pub const RUN_CONFIG_NEEDS: &str = "0.10.0";

const ENTRIES: &str = "configuration";
const VALUES: &str = "values";

const fn mode_name(mode: TxMode) -> &'static str {
    match mode {
        TxMode::Auto => "auto",
        TxMode::Manual => "manual",
        TxMode::Smart => "smart",
    }
}

/// A `run.toml`, kept as the document it was read from.
#[derive(Debug, Clone)]
pub struct RunConfigDoc {
    doc: DocumentMut,
    place: Place,
}

impl RunConfigDoc {
    pub fn new(place: Place) -> Self {
        let mut doc = DocumentMut::new();
        doc[version_key(place)] = value(i64::from(RUN_CONFIG_VERSION));
        if place == Place::Computer {
            doc["needs"] = value(RUN_CONFIG_NEEDS);
        }
        Self { doc, place }
    }

    pub fn parse(text: &str, place: Place) -> Result<Self, FormatError> {
        let doc: DocumentMut = text
            .parse()
            .map_err(|e: toml_edit::TomlError| FormatError::from_toml(text, &e))?;
        // Read as if it were empty, a change would seem to be saved and not be there.
        if doc.get(ENTRIES).is_some_and(|e| !e.is_array_of_tables()) {
            return Err(FormatError {
                line: None,
                message: format!("`{ENTRIES}` is not a list of [[{ENTRIES}]]"),
            });
        }
        Ok(Self { doc, place })
    }

    /// Written by a newer SaveSlot: not to be written.
    pub fn is_newer(&self) -> bool {
        self.doc
            .get(version_key(self.place))
            .and_then(Item::as_integer)
            .is_some_and(|v| v > i64::from(RUN_CONFIG_VERSION))
    }

    fn entries(&self) -> impl Iterator<Item = &Table> {
        self.doc
            .get(ENTRIES)
            .and_then(Item::as_array_of_tables)
            .into_iter()
            .flat_map(ArrayOfTables::iter)
    }

    /// The configurations in file order, and what is wrong with the file, to be shown.
    pub fn configs(&self) -> (Vec<RunConfig>, Vec<String>) {
        let mut out: Vec<RunConfig> = Vec::new();
        let mut notes = Vec::new();
        // Also of those left out: a change goes to the first entry with an id.
        let mut ids: Vec<Uuid> = Vec::new();
        for table in self.entries() {
            let name = text(table, "name").unwrap_or_else(|| "?".into());
            let taken = id_of(table).is_some_and(|id| ids.contains(&id));
            ids.extend(id_of(table));
            match read(table, self.place) {
                Err(why) => notes.push(format!("{name}: left out, because {why}.")),
                Ok(_) if taken => notes.push(format!(
                    "{name}: left out, because another configuration has the same id."
                )),
                Ok(c) => {
                    if out.iter().any(|o| o.name.trim() == c.name.trim()) {
                        notes.push(format!("{name}: there are two with this name."));
                    }
                    out.push(c);
                }
            }
        }
        (out, notes)
    }

    fn position(&self, id: Uuid) -> Option<usize> {
        self.entries().position(|t| id_of(t) == Some(id))
    }

    pub fn set(&mut self, config: &RunConfig) {
        let position = self.position(config.id);
        let all = self
            .doc
            .entry(ENTRIES)
            .or_insert(Item::ArrayOfTables(ArrayOfTables::new()));
        let Some(all) = all.as_array_of_tables_mut() else {
            return;
        };
        match position.and_then(|i| all.get_mut(i)) {
            Some(entry) => write(entry, config),
            None => {
                let mut entry = Table::new();
                write(&mut entry, config);
                let end = all.iter().filter_map(last_position).max();
                set_positions(&mut entry, end);
                all.push(entry);
            }
        }
    }

    pub fn remove(&mut self, id: Uuid) {
        let position = self.position(id);
        if let Some(at) = position
            && let Some(all) = self
                .doc
                .get_mut(ENTRIES)
                .and_then(Item::as_array_of_tables_mut)
        {
            all.remove(at);
        }
    }

    pub fn to_text(&self) -> String {
        self.doc.to_string()
    }
}

const fn version_key(place: Place) -> &'static str {
    match place {
        Place::Workspace => "format",
        Place::Computer => "version",
    }
}

fn text(t: &Table, key: &str) -> Option<String> {
    t.get(key).and_then(Item::as_str).map(str::to_string)
}

fn id_of(t: &Table) -> Option<Uuid> {
    Uuid::parse_str(t.get("id")?.as_str()?).ok()
}

/// The id under `key`; `Err` when there is something else.
fn id_at(t: &Table, key: &str) -> Result<Option<Uuid>, String> {
    match t.get(key) {
        None => Ok(None),
        Some(item) => item
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .map(Some)
            .ok_or_else(|| format!("`{key}` is not an id")),
    }
}

/// The text under `key`; `Err` when there is something else.
fn text_at(t: &Table, key: &str) -> Result<Option<String>, String> {
    match t.get(key) {
        None => Ok(None),
        Some(item) => match item.as_str() {
            Some(s) => Ok(Some(s.to_string()).filter(|s| !s.is_empty())),
            None => Err(format!("`{key}` is not a text")),
        },
    }
}

/// An entry as a configuration, or why it is none. Nothing is guessed: a run with a setting that
/// was not understood would not be the run its author meant.
fn read(t: &Table, place: Place) -> Result<RunConfig, String> {
    let id = id_of(t).ok_or("it has no valid id")?;
    let name = text_at(t, "name")?.ok_or("it has no name")?;
    if place == Place::Workspace
        && let Some(key) = ["connection", "console", "workspace"]
            .into_iter()
            .find(|k| t.contains_key(k))
    {
        return Err(format!("`{key}` is not allowed in a shared configuration"));
    }
    let source = match (id_at(t, "source")?, id_at(t, "connection")?) {
        (Some(id), None) => SourceRef::Workspace(id),
        (None, Some(id)) => SourceRef::Computer(id),
        (None, None) => return Err("it names no data source".into()),
        (Some(_), Some(_)) => return Err("it names two data sources".into()),
    };
    let console = match t.get("console") {
        None => None,
        Some(item) => Some(item.as_integer().ok_or("`console` is not a number")?),
    };
    let script = match (text_at(t, "file")?, console) {
        (Some(_), Some(_)) => return Err("it names a file and a console".into()),
        (None, Some(slot)) => Script::Console(slot),
        (None, None) => Script::Gone,
        (Some(file), None) => match place {
            Place::Workspace => Script::Inside(
                RelPath::new(&file)
                    .filter(|p| !p.as_str().is_empty())
                    .ok_or("its file is outside the workspace")?,
            ),
            Place::Computer if Path::new(&file).is_absolute() => Script::File(PathBuf::from(file)),
            Place::Computer => return Err("its file has no full path".into()),
        },
    };
    let transactions = match text_at(t, "transactions")? {
        None => None,
        Some(name) => Some(
            TxMode::ALL
                .into_iter()
                .find(|m| mode_name(*m) == name)
                .ok_or_else(|| format!("there is no transaction mode `{name}`"))?,
        ),
    };
    let stop_on_error = match t.get("stop-on-error") {
        None => true,
        Some(item) => item
            .as_bool()
            .ok_or("`stop-on-error` is not true or false")?,
    };
    let values = t
        .get(VALUES)
        .and_then(Item::as_table_like)
        .into_iter()
        .flat_map(|t| t.iter())
        .filter(|(name, _)| !is_secret_name(name))
        .filter_map(|(name, item)| Some((name.to_string(), read_value(item)?)))
        .collect();
    Ok(RunConfig {
        id,
        name,
        script,
        source,
        workspace: id_at(t, "workspace")?,
        database: text_at(t, "database")?,
        schema: text_at(t, "schema")?,
        transactions,
        stop_on_error,
        values,
    })
}

/// A parameter's value: `None` for what is asked for, which an empty or strange one is as well.
fn read_value(item: &Item) -> Option<Option<String>> {
    if let Some(s) = item.as_str() {
        return (!s.is_empty()).then(|| Some(s.to_string()));
    }
    let as_written = match item.as_value() {
        Some(Value::Integer(n)) => Some(n.value().to_string()),
        Some(Value::Float(n)) => Some(n.display_repr().into_owned()),
        Some(Value::Boolean(b)) => Some(b.value().to_string()),
        Some(Value::Datetime(d)) => Some(d.value().to_string()),
        _ => None,
    };
    if as_written.is_some() {
        return Some(as_written);
    }
    let null = item.as_table_like()?.get("null")?.as_bool()?;
    null.then_some(None)
}

/// Writes `new` under `key` unless it is there already, with what stood around the old value.
fn put(t: &mut Table, key: &str, new: Option<Value>) {
    let Some(mut new) = new else {
        t.remove(key);
        return;
    };
    if let Some(old) = t.get_mut(key) {
        if let Some(old) = old.as_value() {
            let same = old.as_str().is_some() && old.as_str() == new.as_str()
                || old.as_integer().is_some() && old.as_integer() == new.as_integer()
                || old.as_bool().is_some() && old.as_bool() == new.as_bool();
            if same {
                return;
            }
            *new.decor_mut() = old.decor().clone();
        }
        *old = Item::Value(new);
    } else {
        t.insert(key, Item::Value(new));
    }
}

fn write(t: &mut Table, c: &RunConfig) {
    let id = |id: Uuid| Value::from(id.to_string());
    let string = |s: &Option<String>| {
        s.as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| Value::from(s.to_string()))
    };
    let (file, console) = match &c.script {
        Script::Inside(path) => (Some(path.as_str().to_string()), None),
        Script::File(path) => (Some(path.to_string_lossy().into_owned()), None),
        Script::Console(slot) => (None, Some(*slot)),
        Script::Gone => (None, None),
    };
    let (source, connection) = match c.source {
        SourceRef::Workspace(s) => (Some(s), None),
        SourceRef::Computer(s) => (None, Some(s)),
    };
    // An id may be spelled in more than one way; one that means the same is left alone.
    if id_of(t) != Some(c.id) {
        put(t, "id", Some(id(c.id)));
    }
    put(t, "name", Some(Value::from(c.name.trim().to_string())));
    put(t, "file", file.map(Value::from));
    put(t, "console", console.map(Value::from));
    for (key, new) in [
        ("source", source),
        ("connection", connection),
        ("workspace", c.workspace),
    ] {
        if id_at(t, key) != Ok(new) {
            put(t, key, new.map(id));
        }
    }
    put(t, "database", string(&c.database));
    put(t, "schema", string(&c.schema));
    put(
        t,
        "transactions",
        c.transactions.map(|m| Value::from(mode_name(m))),
    );
    put(t, "stop-on-error", Some(Value::from(c.stop_on_error)));
    write_values(t, c);
}

fn write_values(t: &mut Table, c: &RunConfig) {
    let kept = |name: &str, v: &Option<String>| {
        !is_secret_name(name) && v.as_deref().is_none_or(|v| !v.is_empty())
    };
    if !t.get(VALUES).is_some_and(Item::is_table) {
        // Written on one line, or as something else: written anew as a table of its own.
        t.remove(VALUES);
        if !c.values.iter().any(|(n, v)| kept(n, v)) {
            return;
        }
        t.insert(VALUES, Item::Table(Table::new()));
    }
    let Some(all) = t.get_mut(VALUES).and_then(Item::as_table_mut) else {
        return;
    };
    let gone: Vec<String> = all
        .iter()
        // What cannot be read is not known to be unwanted.
        .filter(|(name, item)| is_secret_name(name) || read_value(item).is_some())
        .map(|(name, _)| name.to_string())
        .filter(|name| c.values.get(name).is_none_or(|v| !kept(name, v)))
        .collect();
    for name in gone {
        all.remove(&name);
    }
    for (name, v) in c.values.iter().filter(|(n, v)| kept(n, v)) {
        if all.get(name).and_then(read_value).as_ref() == Some(v) {
            continue;
        }
        let new = match v {
            Some(v) => Value::from(v.clone()),
            None => {
                let mut null = InlineTable::new();
                null.insert("null", Value::from(true));
                Value::from(null)
            }
        };
        put(all, name, Some(new));
    }
    if all.is_empty() {
        t.remove(VALUES);
    }
}
