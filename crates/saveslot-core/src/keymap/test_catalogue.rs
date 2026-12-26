//! A small catalogue for the tests of this module.

use super::{Area, Catalogue, Command, Entry, Keys, Os};

const fn c(name: &'static str, places: &'static [(Area, &'static str)]) -> Command {
    Command {
        name,
        places,
        reached: "",
        assignable: true,
    }
}

pub static COMMANDS: &[Command] = &[
    c("Quit", &[(Area::Everywhere, "Quit")]),
    c("Back", &[(Area::MainWindow, "Back")]),
    c("CloseTab", &[(Area::MainWindow, "Close tab")]),
    c("Find", &[(Area::MainWindow, "Find")]),
    c("Open", &[(Area::Explorer, "Open")]),
    c("Run", &[(Area::SqlEditor, "Run")]),
    c("RunAll", &[(Area::SqlEditor, "Run all")]),
    c("History", &[(Area::SqlEditor, "History")]),
    c(
        "Docs",
        &[(Area::Explorer, "Docs"), (Area::SqlEditor, "Docs")],
    ),
    c("Toggle", &[(Area::DataGrid, "Toggle")]),
    c("Undo", &[(Area::Text, "Undo")]),
    c("FindInText", &[(Area::Text, "Find")]),
    Command {
        name: "DropThis",
        places: &[(Area::Explorer, "Drop")],
        reached: "menu",
        assignable: false,
    },
];

pub static CATALOGUE: Catalogue = Catalogue {
    commands: COMMANDS,
    aliases: &[("ToggleHistory", "History")],
    meant: &[("Find", "FindInText")],
};

/// Keys as Linux reads them.
pub fn keys(text: &str) -> Keys {
    Keys::parse(text, Os::Linux).unwrap_or_else(|e| panic!("{text}: {e}"))
}

pub fn entry(area: Area, command: &str, all: &[&str]) -> Entry {
    Entry {
        command: CATALOGUE.find(command).expect("a test command").name,
        area,
        keys: all.iter().map(|k| keys(k)).collect(),
    }
}
