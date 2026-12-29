#![no_main]
//! Any `keymap.toml` is read or refused without a panic, and what was read is still the same after
//! SaveSlot has written it back.
use libfuzzer_sys::fuzz_target;
use saveslot_core::keymap::{Area, Catalogue, Command, Os, read, write};

static CATALOGUE: Catalogue = Catalogue {
    commands: &[
        Command {
            name: "RunStatement",
            places: &[(Area::SqlEditor, "Run"), (Area::MainWindow, "Run")],
            reached: "",
            assignable: true,
        },
        Command {
            name: "DuplicateLine",
            places: &[(Area::SqlEditor, "Duplicate")],
            reached: "",
            assignable: true,
        },
        Command {
            name: "NavigateBack",
            places: &[(Area::MainWindow, "Back"), (Area::Everywhere, "Back")],
            reached: "",
            assignable: true,
        },
    ],
    aliases: &[("Back", "NavigateBack")],
    meant: &[],
};

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    for os in Os::ALL {
        let Ok(file) = read(text, os, &CATALOGUE) else {
            continue;
        };
        let written = write(text, &file, os, &CATALOGUE).expect("a file that was read is written");
        let again = read(&written, os, &CATALOGUE).expect("a written file is read");
        assert_eq!(again.preset, file.preset, "{written}");
        let sorted = |entries: &[_]| {
            let mut all: Vec<String> = entries.iter().map(|e| format!("{e:?}")).collect();
            all.sort();
            all
        };
        assert_eq!(sorted(&again.entries), sorted(&file.entries), "{written}");
    }
});
