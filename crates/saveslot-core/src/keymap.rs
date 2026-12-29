//! Keyboard shortcuts without any toolkit: the commands that can have one, the areas they work in,
//! the keymap files and the one table made of them (ADR-100).

mod file;
mod keys;
mod table;
#[cfg(test)]
mod test_catalogue;

pub use file::{Entry, KeymapFile, NEEDS, Preset, Skipped, VERSION, read, write};
pub use keys::{Keys, KeysProblem};
pub use table::{Conflict, Row, Source, Table, from_overrides, set, take};

/// The system a keymap is read for. Presets are checked for all of them on any one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Os {
    MacOs,
    Windows,
    Linux,
}

impl Os {
    pub const ALL: [Self; 3] = [Self::MacOs, Self::Windows, Self::Linux];

    pub const fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    /// The section of a keymap file that holds only for this system.
    pub const fn name(self) -> &'static str {
        match self {
            Self::MacOs => "macos",
            Self::Windows => "windows",
            Self::Linux => "linux",
        }
    }
}

/// Where a shortcut works. When two apply, the one of the innermost area wins. The names are part of
/// the keymap files and never change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Area {
    Everywhere,
    Connections,
    MainWindow,
    Explorer,
    SqlEditor,
    DataGrid,
    CellEditor,
    FilterBar,
    FindBar,
    Comparison,
    Problems,
    Recording,
    Search,
    Text,
}

impl Area {
    pub const ALL: [Self; 14] = [
        Self::Everywhere,
        Self::Connections,
        Self::MainWindow,
        Self::Explorer,
        Self::SqlEditor,
        Self::DataGrid,
        Self::CellEditor,
        Self::FilterBar,
        Self::FindBar,
        Self::Comparison,
        Self::Problems,
        Self::Recording,
        Self::Search,
        Self::Text,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Everywhere => "everywhere",
            Self::Connections => "connections",
            Self::MainWindow => "main-window",
            Self::Explorer => "explorer",
            Self::SqlEditor => "sql-editor",
            Self::DataGrid => "data-grid",
            Self::CellEditor => "cell-editor",
            Self::FilterBar => "filter-bar",
            Self::FindBar => "find-bar",
            Self::Comparison => "comparison",
            Self::Problems => "problems",
            Self::Recording => "recording",
            Self::Search => "search",
            Self::Text => "text",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.name() == name)
    }

    /// Why `keys` cannot be a shortcut here, if they cannot.
    pub fn refusal(self, keys: &Keys) -> Option<String> {
        if self.is_typing() && keys.types_text() {
            Some(format!(
                "{keys} types a character here, so it cannot be a shortcut"
            ))
        } else if self.is_typing()
            && keys.is_fixed_in_text()
            && !self.gets_from_text().contains(&keys.gpui().as_str())
        {
            Some(format!("{keys} always does the same in a text field"))
        } else {
            None
        }
    }

    /// Whether the cursor is in a text field whenever this area has the focus, so that a key that
    /// types a character could never be a shortcut there.
    const fn is_typing(self) -> bool {
        matches!(
            self,
            Self::SqlEditor
                | Self::CellEditor
                | Self::FilterBar
                | Self::FindBar
                | Self::Search
                | Self::Text
        )
    }

    /// The fixed keys of a text field that it hands on to this area, because the area has a use for
    /// them.
    const fn gets_from_text(self) -> &'static [&'static str] {
        match self {
            Self::SqlEditor | Self::FilterBar => &["escape"],
            Self::CellEditor => &["escape", "tab", "shift-tab"],
            Self::FindBar => &["escape", "shift-enter"],
            Self::Search => &["up", "down", "tab", "shift-tab"],
            _ => &[],
        }
    }

    /// Every area this one can lie in.
    pub const fn outer(self) -> &'static [Self] {
        match self {
            Self::Everywhere => &[],
            Self::Connections | Self::MainWindow | Self::Search => &[Self::Everywhere],
            Self::Explorer | Self::SqlEditor | Self::Problems | Self::Recording => {
                &[Self::MainWindow, Self::Everywhere]
            }
            // The results of a console are a grid inside the editor's tab.
            Self::DataGrid => &[Self::SqlEditor, Self::MainWindow, Self::Everywhere],
            // Two results are compared in a tab among the results.
            Self::CellEditor | Self::FilterBar | Self::FindBar | Self::Comparison => &[
                Self::DataGrid,
                Self::SqlEditor,
                Self::MainWindow,
                Self::Everywhere,
            ],
            Self::Text => &[
                Self::CellEditor,
                Self::FilterBar,
                Self::FindBar,
                Self::DataGrid,
                Self::SqlEditor,
                Self::Explorer,
                Self::Comparison,
                Self::Problems,
                Self::Recording,
                Self::Search,
                Self::Connections,
                Self::MainWindow,
                Self::Everywhere,
            ],
        }
    }
}

/// Something a shortcut can run. Its name is part of the keymap files: it may be renamed only with
/// an alias.
#[derive(Debug, PartialEq, Eq)]
pub struct Command {
    pub name: &'static str,
    /// The areas it works in, with what it does there.
    pub places: &'static [(Area, &'static str)],
    /// How to reach it without a shortcut; empty when a shortcut is the only way.
    pub reached: &'static str,
    /// Whether it can have a shortcut. One that acts on what was clicked cannot.
    pub assignable: bool,
}

/// Every command, and the names some had before.
#[derive(Debug)]
pub struct Catalogue {
    pub commands: &'static [Command],
    /// Old name, new name.
    pub aliases: &'static [(&'static str, &'static str)],
    /// Reviewed pairs, outer and inner command: that the inner one takes the key is what one
    /// expects, so nobody is told about it.
    pub meant: &'static [(&'static str, &'static str)],
}

impl Catalogue {
    /// The command called `name`, or called so before.
    pub fn find(&self, name: &str) -> Option<&'static Command> {
        let name = self
            .aliases
            .iter()
            .find(|(old, _)| *old == name)
            .map_or(name, |(_, new)| new);
        self.commands.iter().find(|c| c.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_have_one_name_each_and_nest_without_a_loop() {
        for a in Area::ALL {
            assert_eq!(Area::from_name(a.name()), Some(a));
            for o in a.outer() {
                assert!(!o.outer().contains(&a), "{a:?} and {o:?} hold each other");
                for oo in o.outer() {
                    assert!(
                        a.outer().contains(oo),
                        "{a:?} lies in {o:?} but not in {oo:?}"
                    );
                }
            }
        }
        assert_eq!(Area::from_name("Text"), None);
    }

    #[test]
    fn a_command_is_found_by_its_old_name_too() {
        static COMMANDS: &[Command] = &[Command {
            name: "New",
            places: &[(Area::Everywhere, "")],
            reached: "",
            assignable: true,
        }];
        let c = Catalogue {
            commands: COMMANDS,
            aliases: &[("Old", "New")],
            meant: &[],
        };
        assert_eq!(c.find("Old").map(|c| c.name), Some("New"));
        assert_eq!(c.find("New").map(|c| c.name), Some("New"));
        assert!(c.find("Other").is_none());
    }
}
