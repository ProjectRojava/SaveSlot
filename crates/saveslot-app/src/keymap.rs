//! The running keymap: every shortcut comes from one table, made of the SaveSlot preset, the chosen
//! preset and the user's own entries (`saveslot_core::keymap`). This module gives the table to
//! GPUI and is where the rest of the app reads it, so what is shown is what works.
//!
//! GPUI lets the binding of the innermost key context win, which is the rule of the areas too. One
//! without a context would count as the innermost, so "everywhere" is bound to the window's root.

mod catalogue;
mod two_steps;

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;

use gpui_kit::{Action, App, Global, KeyBinding, KeyBindingContextPredicate};
use saveslot_core::keymap::{
    Area, Entry, KeymapFile, Keys, Os, Preset, Table, from_overrides, read as read_keymap,
};
use saveslot_store::Store;

use crate::i18n::t;

pub use catalogue::{CATALOGUE, ONLY_WITHOUT_SERVER, TEXT_COMMANDS, needs_server};
#[cfg(test)]
pub use catalogue::{DATA_ACTIONS, DATAGRIP_EQUIVALENTS, NEEDS_SERVER, WORKS_WITHOUT_SERVER};
#[cfg(test)]
pub use two_steps::WAIT;
pub use two_steps::watch as watch_two_steps;

/// The outermost view of every window, of GPUI Kit.
const CTX_ROOT: &str = "Root";
/// A text field, of GPUI Kit.
const CTX_INPUT: &str = "Input";
pub const CTX_MAIN_WINDOW: &str = "MainWindow";
pub const CTX_SQL_EDITOR: &str = "SqlEditor";
pub const CTX_DATA_GRID: &str = "DataGrid";
pub const CTX_CELL_EDIT: &str = "CellEdit";
pub const CTX_DATA_FILTER: &str = "DataFilter";
pub const CTX_SIDEBAR: &str = "Sidebar";
pub const CTX_CONNECTION_MANAGER: &str = "ConnectionManager";
pub const CTX_PALETTE: &str = "SearchPalette";
pub const CTX_FIND_BAR: &str = "FindBar";
pub const CTX_DIFF_VIEW: &str = "DiffView";
pub const CTX_PROBLEMS: &str = "Problems";
pub const CTX_RECORDING: &str = "Recording";

/// The key context of an area.
pub const fn context(area: Area) -> &'static str {
    match area {
        Area::Everywhere => CTX_ROOT,
        Area::Connections => CTX_CONNECTION_MANAGER,
        Area::MainWindow => CTX_MAIN_WINDOW,
        Area::Explorer => CTX_SIDEBAR,
        Area::SqlEditor => CTX_SQL_EDITOR,
        Area::DataGrid => CTX_DATA_GRID,
        Area::CellEditor => CTX_CELL_EDIT,
        Area::FilterBar => CTX_DATA_FILTER,
        Area::FindBar => CTX_FIND_BAR,
        Area::Comparison => CTX_DIFF_VIEW,
        Area::Problems => CTX_PROBLEMS,
        Area::Recording => CTX_RECORDING,
        Area::Search => CTX_PALETTE,
        Area::Text => CTX_INPUT,
    }
}

/// What people call an area.
pub const fn area_title(area: Area) -> &'static str {
    match area {
        Area::Everywhere => "Everywhere",
        Area::Connections => "Connections",
        Area::MainWindow => "Main window",
        Area::Explorer => "Schema tree",
        Area::SqlEditor => "SQL editor",
        Area::DataGrid => "Data grid",
        Area::CellEditor => "While editing a cell",
        Area::FilterBar => "Filter bar",
        Area::FindBar => "Find bar",
        Area::Comparison => "Comparison",
        Area::Problems => "Problems of a DDL folder",
        Area::Recording => "Recording",
        Area::Search => "Search",
        Area::Text => "Typing in any text field",
    }
}

/// Tab expands a template in the editor. It has to be as specific as the text field's own Tab and
/// registered after it, and it hands the key back as an indent when no template is spelled, so it
/// is not one that can be moved.
const EXPAND_TEMPLATE: (&str, &str, &str) =
    ("tab", "saveslot::ExpandTemplate", "SqlEditor > Input");

/// The Settings window, the box for one shortcut and the buttons of the run configurations. A
/// dialog would take Enter for its default button, which is not the one that has the focus.
pub const CTX_SETTINGS: &str = "Settings";
const ENTER_PRESSES_THE_BUTTON: (&str, &str, &str) = ("enter", "zed::NoAction", CTX_SETTINGS);
/// The same for Cancel and OK of a question, a context of the vendored library (ADR-013).
const ENTER_ANSWERS: (&str, &str, &str) = ("enter", "zed::NoAction", "AlertDialogButtons");

pub struct Keymap {
    /// The shortcuts of the UI library as it registered them.
    library: Vec<KeyBinding>,
    /// The user's keymap that made the table.
    file: KeymapFile,
    table: Table,
}

impl Global for Keymap {}

fn preset_text(preset: Preset) -> &'static str {
    match preset {
        Preset::SaveSlot => include_str!("keymap/presets/saveslot.toml"),
        Preset::DataGrip => include_str!("keymap/presets/datagrip.toml"),
        Preset::VsCode => include_str!("keymap/presets/vscode.toml"),
    }
}

/// A shipped preset as `os` reads it.
fn read_preset(preset: Preset, os: Os) -> KeymapFile {
    read_keymap(preset_text(preset), os, &CATALOGUE)
        .expect("a shipped preset is TOML, which a test checks")
}

/// The entries of a shipped preset on this system.
pub fn preset_entries(preset: Preset) -> &'static [Entry] {
    static ALL: OnceLock<Vec<(Preset, Vec<Entry>)>> = OnceLock::new();
    ALL.get_or_init(|| {
        Preset::ALL
            .into_iter()
            .map(|p| (p, read_preset(p, Os::current()).entries))
            .collect()
    })
    .iter()
    .find(|(p, _)| *p == preset)
    .map_or(&[], |(_, entries)| entries)
}

/// The table a keymap file makes on this system.
pub fn table_of(file: &KeymapFile) -> Table {
    let chosen = match file.preset {
        Preset::SaveSlot => &[],
        other => preset_entries(other),
    };
    Table::build(
        &CATALOGUE,
        preset_entries(Preset::SaveSlot),
        chosen,
        &file.entries,
    )
}

/// The registered name of a command's action.
pub(crate) fn action_name(command: &str) -> String {
    TEXT_COMMANDS
        .iter()
        .find(|(name, _)| *name == command)
        .map_or_else(
            || format!("saveslot::{command}"),
            |(_, library)| (*library).to_owned(),
        )
}

fn predicate(area: Area, keys: &Keys) -> String {
    let context = context(area);
    // The filter bar sits inside the grid's area: its text would never get the character.
    if keys.types_text() {
        format!("{context} && !{CTX_INPUT}")
    } else {
        context.to_owned()
    }
}

fn binding(
    keys: &str,
    action: &str,
    context: Option<&str>,
    cx: &App,
) -> Result<KeyBinding, String> {
    let action = cx
        .build_action(action, None)
        .map_err(|_| format!("`{action}` is not an action"))?;
    let predicate = context
        .map(KeyBindingContextPredicate::parse)
        .transpose()
        .map_err(|e| format!("context {context:?}: {e}"))?
        .map(Rc::new);
    KeyBinding::load(keys, action, predicate, false, None, cx)
        .map_err(|e| format!("`{keys}` is not a valid key: {e}"))
}

/// Whether the table takes the place of one of the library's shortcuts.
fn is_replaced(library: &KeyBinding, table: &Table, cx: &App) -> bool {
    let name = library.action().name();
    if !name.starts_with("input::") {
        return false;
    }
    let os = cx.platform_info().os;
    let text: Vec<String> = library.keystrokes().iter().map(|k| k.unparse(os)).collect();
    let Ok(keys) = Keys::parse(&text.join(" "), Os::current()) else {
        return false;
    };
    // Ctrl+Enter in a field that is not the SQL editor means what the library says.
    if keys.is_fixed_in_text() || name == "input::Enter" {
        return false;
    }
    TEXT_COMMANDS.iter().any(|(_, l)| *l == name)
        || name == "input::ToggleCodeActions"
        || !table.runs(&keys).is_empty()
}

/// Makes `file` the keymap in use: every shortcut of the app is replaced.
pub fn install(file: &KeymapFile, cx: &mut App) {
    let library = match cx.try_global::<Keymap>() {
        Some(k) => k.library.clone(),
        None => cx.key_bindings().borrow().bindings().cloned().collect(),
    };
    let table = table_of(file);
    let mut all: Vec<KeyBinding> = library
        .iter()
        .filter(|b| !is_replaced(b, &table, cx))
        .cloned()
        .collect();
    let mut add =
        |keys: &str, action: &str, context: &str| match binding(keys, action, Some(context), cx) {
            Ok(b) => all.push(b),
            Err(e) => tracing::error!("shortcut {keys} of {action}: {e}"),
        };
    for row in table.rows() {
        for keys in &row.keys {
            add(
                &keys.gpui(),
                &action_name(row.command.name),
                &predicate(row.area, keys),
            );
        }
    }
    for (keys, action, context) in [EXPAND_TEMPLATE, ENTER_PRESSES_THE_BUTTON, ENTER_ANSWERS] {
        add(keys, action, context);
    }
    cx.clear_key_bindings();
    cx.bind_keys(all);
    cx.set_global(Keymap {
        library,
        file: file.clone(),
        table,
    });
}

/// Installs the SaveSlot keymap, for a window that opens before the user's file is known.
pub fn bind_keys(cx: &mut App) {
    install(&KeymapFile::default(), cx);
}

/// The user's keymap in use.
pub fn file(cx: &App) -> &KeymapFile {
    &cx.global::<Keymap>().file
}

/// The shortcuts in use.
pub fn table(cx: &App) -> &Table {
    &cx.global::<Keymap>().table
}

/// The first shortcut of a command in an area, as people read it.
pub fn shown(command: &str, area: Area, cx: &App) -> Option<String> {
    let row = table(cx).row(command, area)?;
    row.keys.first().map(ToString::to_string)
}

/// `label` with the command's shortcut after it, if it has one: "Next match (F3)".
pub fn with_keys(label: String, command: &str, area: Area, cx: &App) -> String {
    match shown(command, area, cx) {
        Some(keys) => format!("{label} ({keys})"),
        None => label,
    }
}

/// The key context a hint or tooltip looks for the shortcut of `action` in: without one, GPUI only
/// finds the shortcuts that work everywhere.
pub fn context_of(action: &dyn Action) -> Option<&'static str> {
    let command = CATALOGUE.find(action.name().strip_prefix("saveslot::")?)?;
    command.places.first().map(|(area, _)| context(*area))
}

/// One entry of "Find Action": a command with its shortcuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionEntry {
    /// Name without the `saveslot::` namespace.
    pub action: &'static str,
    /// `CopyQualifiedName` → "Copy qualified name".
    pub title: String,
    /// Each shortcut as people read it.
    pub keys: Vec<String>,
    /// Where the action is available (the area, or how it is reached without a shortcut).
    pub where_: String,
}

/// `CopyQualifiedName` → "Copy qualified name".
pub fn humanize(action: &str) -> String {
    let mut out = String::new();
    for (i, c) in action.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Every action by title. The commands of text fields are left out: they need the field that the
/// list takes the focus from.
pub fn action_entries(table: &Table) -> Vec<ActionEntry> {
    let mut out: Vec<ActionEntry> = CATALOGUE
        .commands
        .iter()
        .filter(|c| !matches!(c.places, [(Area::Text, _)]))
        .map(|command| {
            let mut keys: Vec<String> = Vec::new();
            for row in table.rows().iter().filter(|r| r.command == command) {
                for k in row.keys.iter().map(Keys::to_string) {
                    if !keys.contains(&k) {
                        keys.push(k);
                    }
                }
            }
            let place = command.places.first().map_or("", |(a, _)| area_title(*a));
            ActionEntry {
                action: command.name,
                title: humanize(command.name),
                where_: if keys.is_empty() && !command.reached.is_empty() {
                    command.reached.to_owned()
                } else {
                    place.to_owned()
                },
                keys,
            }
        })
        .collect();
    out.sort_by(|a, b| a.title.cmp(&b.title));
    out
}

/// Reads the user's keymap and makes it the one in use. `old` are the shortcuts of `settings.toml`
/// from SaveSlot 0.9 and older, which move to `keymap.toml` once. Returns what the user has to know.
pub fn start(store: &Store, old: &BTreeMap<String, String>, cx: &mut App) -> Vec<String> {
    let os = Os::current();
    let loaded = store.load_keymap(os, &CATALOGUE);
    let mut notices: Vec<String> = loaded.notice.into_iter().collect();
    let mut file = loaded.file;
    if !old.is_empty() {
        let (moved, skipped) = from_overrides(old, &table_of(&file), os);
        let add = |file: &mut KeymapFile| {
            for entry in moved.clone() {
                file.entries
                    .retain(|e| (e.command, e.area) != (entry.command, entry.area));
                file.entries.push(entry);
            }
        };
        add(&mut file);
        // The new file first: a crash in between only means that they are moved again.
        let written = store
            .change_keymap(os, &CATALOGUE, add)
            .and_then(|_| store.remove_keybindings());
        if let Err(e) = written {
            notices.push(t!("keymap-not-moved", why = e.to_string()));
        } else if !skipped.is_empty() {
            let list: Vec<String> = skipped.iter().map(ToString::to_string).collect();
            notices.push(t!("keymap-not-all-moved", list = list.join("; ")));
        }
    }
    install(&file, cx);
    notices
}

#[cfg(test)]
#[path = "keymap/tests.rs"]
mod tests;
