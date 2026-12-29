//! `[editor.colors.dark]` and `[editor.colors.light]`: the user's own colours for the parts of SQL
//! (ADR-103). An entry that cannot be used costs only itself, and stays in the file.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use toml_edit::{Item, Table, TableLike};

/// A part of SQL with a colour of its own. The names in the file are frozen (ADR-103).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SqlPart {
    Keyword,
    Table,
    Column,
    Alias,
    Function,
    String,
    Number,
    Comment,
    Parameter,
    Error,
}

impl SqlPart {
    pub const ALL: [SqlPart; 10] = [
        SqlPart::Keyword,
        SqlPart::Table,
        SqlPart::Column,
        SqlPart::Alias,
        SqlPart::Function,
        SqlPart::String,
        SqlPart::Number,
        SqlPart::Comment,
        SqlPart::Parameter,
        SqlPart::Error,
    ];

    /// Its name in the file.
    pub fn key(self) -> &'static str {
        match self {
            SqlPart::Keyword => "keyword",
            SqlPart::Table => "table",
            SqlPart::Column => "column",
            SqlPart::Alias => "alias",
            SqlPart::Function => "function",
            SqlPart::String => "string",
            SqlPart::Number => "number",
            SqlPart::Comment => "comment",
            SqlPart::Parameter => "parameter",
            SqlPart::Error => "error",
        }
    }
}

/// An opaque colour, written `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub [u8; 3]);

/// The text is not `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a colour in the form #rrggbb")]
pub struct NotAColor;

impl FromStr for Rgb {
    type Err = NotAColor;

    fn from_str(s: &str) -> Result<Self, NotAColor> {
        let hex = s.strip_prefix('#').ok_or(NotAColor)?;
        // `from_str_radix` would take a sign.
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(NotAColor);
        }
        let n = u32::from_str_radix(hex, 16).map_err(|_| NotAColor)?;
        let [_, r, g, b] = n.to_be_bytes();
        Ok(Rgb([r, g, b]))
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// The parts the user gave a colour.
pub type PartColors = BTreeMap<SqlPart, Rgb>;

/// Own colours for dark and for light themes: one that reads well on black seldom does on white.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EditorColors {
    pub dark: PartColors,
    pub light: PartColors,
}

impl EditorColors {
    pub fn of(&self, dark: bool) -> &PartColors {
        if dark { &self.dark } else { &self.light }
    }

    pub fn of_mut(&mut self, dark: bool) -> &mut PartColors {
        if dark {
            &mut self.dark
        } else {
            &mut self.light
        }
    }
}

const MODES: [(&str, bool); 2] = [("dark", true), ("light", false)];

impl<'de> Deserialize<'de> for EditorColors {
    /// Never fails on what is in the file: an error would set all settings aside.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let all = toml::Value::deserialize(d)?;
        let mut colors = Self::default();
        for (mode, dark) in MODES {
            let Some(entries) = all.get(mode).and_then(toml::Value::as_table) else {
                continue;
            };
            for (key, value) in entries {
                let part = SqlPart::ALL.into_iter().find(|p| p.key() == key);
                let color = value.as_str().and_then(|v| v.parse().ok());
                if let (Some(part), Some(color)) = (part, color) {
                    colors.of_mut(dark).insert(part, color);
                } else {
                    tracing::warn!("settings.toml: editor.colors.{mode}.{key} is not used");
                }
            }
        }
        Ok(colors)
    }
}

/// The colour an entry of the file holds.
fn color_in(item: &Item) -> Option<Rgb> {
    item.as_str()?.parse().ok()
}

/// Write `colors` into the `[editor]` section. What the file has beyond them stays, unless it is a
/// colour the user has reset.
pub(super) fn merge(editor: &mut Table, colors: &EditorColors) {
    if *colors != EditorColors::default()
        && !editor
            .get("colors")
            .is_some_and(|item| item.as_table_like().is_some())
    {
        editor.insert("colors", section(true));
    }
    let Some(all) = like(editor.get_mut("colors")) else {
        return;
    };
    for (mode, dark) in MODES {
        let own = colors.of(dark);
        if !own.is_empty()
            && !all
                .get(mode)
                .is_some_and(|item| item.as_table_like().is_some())
        {
            all.insert(mode, section(false));
        }
        let Some(entries) = like(all.get_mut(mode)) else {
            continue;
        };
        let mut removed = false;
        for part in SqlPart::ALL {
            let key = part.key();
            let there = entries.get(key).and_then(color_in);
            match own.get(&part) {
                Some(color) if there != Some(*color) => put(entries, key, *color),
                None if there.is_some() => {
                    entries.remove(key);
                    removed = true;
                }
                _ => {}
            }
        }
        if removed && entries.is_empty() {
            all.remove(mode);
        }
    }
    if all.is_empty() {
        editor.remove("colors");
    }
}

fn like(item: Option<&mut Item>) -> Option<&mut dyn TableLike> {
    item?.as_table_like_mut()
}

/// A regular section; without a header of its own if it only holds others.
fn section(implicit: bool) -> Item {
    let mut table = Table::new();
    table.set_implicit(implicit);
    Item::Table(table)
}

/// Sets one entry and keeps the comments around it.
fn put(entries: &mut dyn TableLike, key: &str, color: Rgb) {
    let mut new = toml_edit::Value::from(color.to_string());
    if let Some(old) = entries.get(key).and_then(Item::as_value) {
        *new.decor_mut() = old.decor().clone();
    }
    match entries.get_mut(key) {
        Some(item) => *item = Item::Value(new),
        None => {
            entries.insert(key, Item::Value(new));
        }
    }
}
