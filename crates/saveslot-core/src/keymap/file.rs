//! The text of `keymap.toml` and of the shipped presets: a chosen keymap, and per area the commands
//! whose shortcuts differ from it. What cannot be read is skipped, named and kept in the file, and
//! a save changes only the entries that changed, so comments and other systems' sections survive.

use std::fmt;

use toml_edit::{Array, DocumentMut, Item, Table, TableLike, TomlError, Value};

use super::{Area, Catalogue, Keys, Os};

/// The version of the form.
pub const VERSION: u32 = 1;
/// The oldest SaveSlot that reads this form.
pub const NEEDS: &str = "0.10.0";

/// The shortcuts of a command in one area: all of them, or none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub command: &'static str,
    pub area: Area,
    pub keys: Vec<Keys>,
}

/// A shipped keymap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Preset {
    #[default]
    SaveSlot,
    DataGrip,
    VsCode,
}

impl Preset {
    pub const ALL: [Self; 3] = [Self::SaveSlot, Self::DataGrip, Self::VsCode];

    /// Its name in a file.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SaveSlot => "saveslot",
            Self::DataGrip => "datagrip",
            Self::VsCode => "vscode",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }
}

/// Something in a file that has no effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// `[sql-editor] RunStatment`
    pub place: String,
    pub why: String,
}

impl fmt::Display for Skipped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.place, self.why)
    }
}

/// What a keymap file says to one system.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeymapFile {
    pub preset: Preset,
    /// In file order. A command has at most one entry per area.
    pub entries: Vec<Entry>,
    pub skipped: Vec<Skipped>,
}

impl KeymapFile {
    fn skip(&mut self, place: impl Into<String>, why: impl Into<String>) {
        self.skipped.push(Skipped {
            place: place.into(),
            why: why.into(),
        });
    }
}

/// Reads a keymap file as `os` sees it: the sections of this system replace the plain ones, those
/// of the others are left out.
pub fn read(text: &str, os: Os, catalogue: &Catalogue) -> Result<KeymapFile, TomlError> {
    let doc: DocumentMut = text.parse()?;
    let mut file = KeymapFile::default();
    let mut own: Option<&dyn TableLike> = None;
    for (name, item) in doc.iter() {
        match name {
            "version" | "needs" => {}
            "preset" => {
                let preset = item.as_str().unwrap_or_default();
                match Preset::from_name(preset) {
                    Some(p) => file.preset = p,
                    None => file.skip(
                        name,
                        format!("there is no keymap `{preset}`, so SaveSlot is used"),
                    ),
                }
            }
            _ if Os::ALL.iter().any(|o| o.name() == name) => {
                if name == os.name() {
                    own = item.as_table_like();
                }
            }
            _ => read_area(&mut file, "", name, item, os, catalogue),
        }
    }
    let plain = std::mem::take(&mut file.entries);
    for (name, item) in own.into_iter().flat_map(TableLike::iter) {
        read_area(
            &mut file,
            &format!("{}.", os.name()),
            name,
            item,
            os,
            catalogue,
        );
    }
    let own = std::mem::replace(&mut file.entries, plain);
    for entry in own {
        match find(&mut file.entries, &entry) {
            Some(old) => *old = entry,
            None => file.entries.push(entry),
        }
    }
    Ok(file)
}

fn find<'a>(entries: &'a mut [Entry], like: &Entry) -> Option<&'a mut Entry> {
    entries
        .iter_mut()
        .find(|e| (e.command, e.area) == (like.command, like.area))
}

fn read_area(
    file: &mut KeymapFile,
    prefix: &str,
    name: &str,
    item: &Item,
    os: Os,
    catalogue: &Catalogue,
) {
    let section = format!("[{prefix}{name}]");
    let (Some(area), Some(table)) = (Area::from_name(name), item.as_table_like()) else {
        file.skip(section, "there is no such area");
        return;
    };
    let start = file.entries.len();
    for (name, item) in table.iter() {
        let place = format!("{section} {name}");
        let command = match catalogue.find(name) {
            None => Err("there is no such command"),
            Some(c) if !c.assignable => Err("this command cannot have a shortcut"),
            Some(c) if c.places.iter().all(|(a, _)| *a != area) => {
                Err("this command does not work in this area")
            }
            Some(c) if file.entries.iter().skip(start).any(|e| e.command == c.name) => {
                Err("this command is already set above")
            }
            Some(c) => Ok(c.name),
        };
        let command = match command {
            Ok(c) => c,
            Err(why) => {
                file.skip(place, why);
                continue;
            }
        };
        let Some(list) = item.as_array() else {
            file.skip(place, NOT_A_LIST);
            continue;
        };
        let mut keys = Vec::new();
        for value in list {
            match read_keys(value, area, os) {
                Ok(k) if keys.contains(&k) => {}
                Ok(k) => keys.push(k),
                Err(why) => file.skip(place.clone(), why),
            }
        }
        // A list with nothing readable in it is a mistake, not "no shortcut".
        if keys.is_empty() && !list.is_empty() {
            continue;
        }
        file.entries.push(Entry {
            command,
            area,
            keys,
        });
    }
}

const NOT_A_LIST: &str = "this has to be a list of shortcuts, such as [\"f9\"]";

fn read_keys(value: &Value, area: Area, os: Os) -> Result<Keys, String> {
    let text = value.as_str().ok_or(NOT_A_LIST)?;
    let keys = Keys::parse(text, os).map_err(|e| e.to_string())?;
    if let Some(why) = area.refusal(&keys) {
        return Err(why);
    }
    Ok(keys)
}

/// `existing` with what `file` says to `os`. Only entries that differ are touched.
pub fn write(
    existing: &str,
    file: &KeymapFile,
    os: Os,
    catalogue: &Catalogue,
) -> Result<String, TomlError> {
    let old = read(existing, os, catalogue)?;
    let mut doc: DocumentMut = existing.parse()?;
    set(&mut doc, "version", i64::from(VERSION).into());
    set(&mut doc, "needs", NEEDS.into());
    // An unknown name stays until another keymap is chosen.
    if old.preset != file.preset || !doc.contains_key("preset") {
        set(&mut doc, "preset", file.preset.name().into());
    }
    for gone in &old.entries {
        if !file
            .entries
            .iter()
            .any(|e| (e.command, e.area) == (gone.command, gone.area))
        {
            // Out of both sections: this system would go on reading the other one.
            for section in [Some(os), None] {
                if let Some(table) = section_mut(&mut doc, section, gone.area, false) {
                    remove(table, gone.command, catalogue);
                }
                drop_if_empty(&mut doc, section, gone.area);
            }
        }
    }
    for entry in &file.entries {
        if old.entries.contains(entry) {
            continue;
        }
        let own = section_mut(&mut doc, Some(os), entry.area, false)
            .is_some_and(|t| spellings(t, entry.command, catalogue).next().is_some());
        let section = own.then_some(os);
        if let Some(table) = section_mut(&mut doc, section, entry.area, true) {
            put(table, entry, os, catalogue);
        }
    }
    Ok(doc.to_string())
}

/// Sets a key of the file itself, with the comment behind it kept.
fn set(doc: &mut DocumentMut, name: &str, mut value: Value) {
    let old = doc.get(name).and_then(Item::as_value);
    if let Some(old) = old {
        *value.decor_mut() = old.decor().clone();
    }
    doc[name] = Item::Value(value);
}

fn section_mut(
    doc: &mut DocumentMut,
    os: Option<Os>,
    area: Area,
    create: bool,
) -> Option<&mut dyn TableLike> {
    let mut at: &mut dyn TableLike = doc.as_table_mut();
    for name in os.map(Os::name).into_iter().chain([area.name()]) {
        if !at.get(name).is_some_and(Item::is_table_like) {
            if !create {
                return None;
            }
            at.insert(name, Item::Table(Table::new()));
        }
        at = at.get_mut(name)?.as_table_like_mut()?;
    }
    Some(at)
}

/// A header with nothing under it says nothing, unless someone wrote a comment on it.
fn drop_if_empty(doc: &mut DocumentMut, os: Option<Os>, area: Area) {
    let empty = |item: &Item| {
        item.as_table().is_some_and(|t| {
            let decor = t.decor();
            let comment = [decor.prefix(), decor.suffix()]
                .into_iter()
                .flatten()
                .any(|d| d.as_str().is_some_and(|d| d.contains('#')));
            t.is_empty() && !comment
        })
    };
    let mut parent: &mut dyn TableLike = doc.as_table_mut();
    if let Some(os) = os {
        match parent.get_mut(os.name()).and_then(Item::as_table_like_mut) {
            Some(t) => parent = t,
            None => return,
        }
    }
    if parent.get(area.name()).is_some_and(empty) {
        parent.remove(area.name());
    }
}

/// The names `command` has in `table`: its own and old ones.
fn spellings<'a>(
    table: &'a dyn TableLike,
    command: &'a str,
    catalogue: &'a Catalogue,
) -> impl Iterator<Item = String> + 'a {
    table
        .iter()
        .filter(move |(name, _)| catalogue.find(name).is_some_and(|c| c.name == command))
        .map(|(name, _)| name.to_owned())
}

fn remove(table: &mut dyn TableLike, command: &str, catalogue: &Catalogue) {
    let all: Vec<String> = spellings(table, command, catalogue).collect();
    for name in all {
        table.remove(&name);
    }
}

fn put(table: &mut dyn TableLike, entry: &Entry, os: Os, catalogue: &Catalogue) {
    let old = spellings(table, entry.command, catalogue)
        .next()
        .and_then(|name| table.get(&name).and_then(Item::as_value).cloned());
    let before: Vec<&Value> = old
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let mut list = Array::new();
    for keys in &entry.keys {
        // As the user wrote it, if it was there, and if twice, twice: `ctrl` and `secondary` are
        // one here and two on another system.
        let mut spelled = before
            .iter()
            .filter(|v| read_keys(v, entry.area, os).as_ref() == Ok(keys))
            .peekable();
        if spelled.peek().is_none() {
            list.push(keys.for_file(os));
        }
        for value in spelled {
            list.push((*value).clone());
        }
    }
    // What has no effect here is still the user's.
    for value in before {
        if read_keys(value, entry.area, os).is_err() {
            list.push(value.clone());
        }
    }
    list.fmt();
    let mut value = Value::Array(list);
    if let Some(old) = &old {
        *value.decor_mut() = old.decor().clone();
    }
    if table.contains_key(entry.command) {
        for name in spellings(table, entry.command, catalogue).collect::<Vec<_>>() {
            if name != entry.command {
                table.remove(&name);
            }
        }
    } else {
        remove(table, entry.command, catalogue);
    }
    match table.get_mut(entry.command) {
        // In place, so that the comment above the name stays.
        Some(item) => *item = Item::Value(value),
        None => {
            table.insert(entry.command, Item::Value(value));
        }
    }
}

#[cfg(test)]
#[path = "file_tests.rs"]
mod tests;
