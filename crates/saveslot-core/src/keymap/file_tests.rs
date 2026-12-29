use proptest::prelude::*;

use super::*;
use crate::keymap::test_catalogue::{CATALOGUE, COMMANDS, entry, keys};

const EXAMPLE: &str = r#"# My keys
version = 1
needs = "0.10.0"
preset = "datagrip"          # saveslot, datagrip or vscode

[sql-editor]
Run = ["secondary-enter", "f9"]
# never used
RunAll = []           # no shortcut

[macos.main-window]          # only there
Back = ["ctrl-["]
"#;

fn read_on(text: &str, os: Os) -> KeymapFile {
    read(text, os, &CATALOGUE).unwrap()
}

fn write_on(text: &str, file: &KeymapFile, os: Os) -> String {
    write(text, file, os, &CATALOGUE).unwrap()
}

/// What a save adds to a file that says nothing about itself.
fn text_with_head(text: &str) -> String {
    format!("version = 1\nneeds = \"0.10.0\"\npreset = \"saveslot\"\n{text}")
}

/// The lines of `new` that `old` does not have.
fn changed<'a>(old: &str, new: &'a str) -> Vec<&'a str> {
    let old: Vec<&str> = old.lines().collect();
    new.lines().filter(|l| !old.contains(l)).collect()
}

#[test]
fn a_file_round_trips_with_its_comments_and_order() {
    let mut f = read_on(EXAMPLE, Os::Linux);
    assert_eq!(f.preset, Preset::DataGrip);
    assert_eq!(
        f.entries,
        [
            entry(Area::SqlEditor, "Run", &["ctrl-enter", "f9"]),
            entry(Area::SqlEditor, "RunAll", &[]),
        ]
    );
    assert_eq!(f.skipped, []);
    assert_eq!(write_on(EXAMPLE, &f, Os::Linux), EXAMPLE);

    f.entries[1].keys.push(keys("ctrl-shift-enter"));
    let new = write_on(EXAMPLE, &f, Os::Linux);
    assert_eq!(
        changed(EXAMPLE, &new),
        [r#"RunAll = ["secondary-shift-enter"]           # no shortcut"#]
    );
    assert_eq!(new.lines().count(), EXAMPLE.lines().count());
    assert_eq!(read_on(&new, Os::Linux), f);
}

#[test]
fn a_section_for_this_system_wins_and_the_others_are_kept() {
    let text = "[main-window]\nBack = [\"cmd-e\"]\nCloseTab = [\"f4\"]\n\n[macos.main-window]\nBack = [\"ctrl-[\"]  # mine\n";
    let mac = read_on(text, Os::MacOs);
    assert_eq!(mac.entries.len(), 2);
    assert_eq!(mac.entries[0].keys, [keys("ctrl-[")]);

    let mut linux = read_on(text, Os::Linux);
    assert_eq!(linux.entries[0].keys, [keys("cmd-e")]);
    assert_eq!(linux.skipped, []);
    linux.entries[1].keys = vec![keys("ctrl-f4")];
    let new = write_on(text, &linux, Os::Linux);
    assert!(
        new.contains("[macos.main-window]\nBack = [\"ctrl-[\"]  # mine\n"),
        "{new}"
    );
    assert!(new.contains("\nBack = [\"cmd-e\"]\n"), "{new}");
    assert!(new.contains("CloseTab = [\"secondary-f4\"]"), "{new}");
}

#[test]
fn a_change_goes_where_the_entry_was() {
    let text = "[main-window]\nBack = [\"f1\"]\n\n[macos.main-window]\nBack = [\"f2\"]\n";
    let mut f = read_on(text, Os::MacOs);
    f.entries[0].keys = vec![keys("f3")];
    let new = write_on(text, &f, Os::MacOs);
    assert_eq!(new, text_with_head(&text.replace("f2", "f3")));
}

#[test]
fn a_shortcut_that_stays_keeps_its_spelling() {
    let text = "[main-window]\nBack = [\"ctrl-e\"]\n";
    let mut f = read_on(text, Os::Linux);
    f.entries[0].keys.push(keys("ctrl-u"));
    let new = write_on(text, &f, Os::Linux);
    assert!(new.contains(r#"Back = ["ctrl-e", "secondary-u"]"#), "{new}");
}

#[test]
fn a_change_keeps_what_this_system_cannot_use() {
    // Cmd+E on macOS; the same as the first one here.
    let old = text_with_head("[sql-editor]\nRun = [\"ctrl-e\", \"hyper-q\", \"secondary-e\"]\n");
    let mut f = read_on(&old, Os::Linux);
    f.entries[0].keys.push(keys("f7"));
    let new = write_on(&old, &f, Os::Linux);
    assert_eq!(
        changed(&old, &new),
        [r#"Run = ["ctrl-e", "secondary-e", "f7", "hyper-q"]"#]
    );
    f.entries[0].keys.remove(0);
    let new = write_on(&new, &f, Os::Linux);
    assert!(new.contains(r#"Run = ["f7", "hyper-q"]"#), "{new}");
}

#[test]
fn an_entry_that_is_gone_is_removed_for_this_system() {
    let text = "[main-window]\nBack = [\"f1\"]\nCloseTab = []\n\n[macos.main-window]\nBack = [\"f2\"]\n\n[linux.main-window]\nBack = [\"f3\"]\n";
    let mut f = read_on(text, Os::MacOs);
    f.entries.retain(|e| e.command != "Back");
    let new = write_on(text, &f, Os::MacOs);
    assert_eq!(read_on(&new, Os::MacOs), f, "{new}");
    assert!(!new.contains("[macos"), "{new}");
    assert_eq!(
        read_on(&new, Os::Linux).entries,
        [
            entry(Area::MainWindow, "CloseTab", &[]),
            entry(Area::MainWindow, "Back", &["f3"]),
        ]
    );
}

#[test]
fn what_cannot_be_read_is_skipped_named_and_kept() {
    let text = r#"
[sql-editor]
RunStatment = ["f1"]
Run = ["f9", "hyper-x"]
RunAll = 5
History = ["x"]
Back = ["f2"]

[grid]
Run = ["f3"]

[explorer]
DropThis = ["f4"]
Open = ["f25"]
"#;
    let mut f = read_on(text, Os::Linux);
    assert_eq!(f.entries, [entry(Area::SqlEditor, "Run", &["f9"])]);
    let found: Vec<String> = f.skipped.iter().map(ToString::to_string).collect();
    assert_eq!(
        found,
        [
            "[sql-editor] RunStatment: there is no such command",
            "[sql-editor] Run: there is no modifier `hyper`",
            "[sql-editor] RunAll: this has to be a list of shortcuts, such as [\"f9\"]",
            "[sql-editor] History: X types a character here, so it cannot be a shortcut",
            "[sql-editor] Back: this command does not work in this area",
            "[grid]: there is no such area",
            "[explorer] DropThis: this command cannot have a shortcut",
            "[explorer] Open: there is no key `f25`",
        ]
    );
    f.entries.push(entry(Area::MainWindow, "Back", &["f8"]));
    let new = write_on(text, &f, Os::Linux);
    for line in text.lines() {
        assert!(new.lines().any(|l| l == line), "{line} is gone from {new}");
    }
    assert_eq!(read_on(&new, Os::Linux), f);
}

#[test]
fn an_unknown_preset_is_saveslot_and_said() {
    let f = read_on("preset = \"emacs\"\n", Os::Linux);
    assert_eq!(f.preset, Preset::SaveSlot);
    assert_eq!(
        f.skipped[0].to_string(),
        "preset: there is no keymap `emacs`, so SaveSlot is used"
    );
    // Kept until another one is chosen.
    assert!(write_on("preset = \"emacs\"\n", &f, Os::Linux).contains("emacs"));
    let other = KeymapFile {
        preset: Preset::VsCode,
        ..f
    };
    assert!(write_on("preset = \"emacs\"\n", &other, Os::Linux).contains("preset = \"vscode\""));
}

#[test]
fn an_alias_is_read_and_written_back_as_it_was() {
    let text = "[sql-editor]\nToggleHistory = [\"f1\"]\nHistory = [\"f2\"]\n";
    let mut f = read_on(text, Os::Linux);
    assert_eq!(f.entries, [entry(Area::SqlEditor, "History", &["f1"])]);
    assert_eq!(
        f.skipped[0].to_string(),
        "[sql-editor] History: this command is already set above"
    );
    assert!(write_on(text, &f, Os::Linux).contains(text));
    f.entries[0].keys = vec![keys("f3")];
    let new = write_on(text, &f, Os::Linux);
    assert!(!new.contains("ToggleHistory"), "{new}");
    assert_eq!(read_on(&new, Os::Linux).entries, f.entries);
}

#[test]
fn a_new_file_says_what_it_needs() {
    let new = write_on("", &KeymapFile::default(), Os::Linux);
    assert_eq!(
        new,
        "version = 1\nneeds = \"0.10.0\"\npreset = \"saveslot\"\n"
    );
}

#[test]
fn a_file_that_is_not_toml_is_an_error() {
    assert!(read("[sql-editor", Os::Linux, &CATALOGUE).is_err());
    assert!(write("[sql-editor", &KeymapFile::default(), Os::Linux, &CATALOGUE).is_err());
}

fn any_file() -> impl Strategy<Value = KeymapFile> {
    let keys = prop::collection::btree_set("(ctrl-|alt-|cmd-|ctrl-shift-)(f[1-9]|[a-z]|/|-)", 0..3);
    (
        prop::collection::btree_map(0..COMMANDS.len() - 1, keys, 0..6),
        prop::sample::select(&Preset::ALL[..]),
    )
        .prop_map(|(all, preset)| {
            let mut entries: Vec<Entry> = all
                .into_iter()
                .map(|(i, keys)| {
                    let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
                    entry(COMMANDS[i].places[0].0, COMMANDS[i].name, &keys)
                })
                .collect();
            // A file is written area by area.
            entries.sort_by_key(|e| e.area);
            KeymapFile {
                preset,
                entries,
                skipped: Vec::new(),
            }
        })
}

proptest! {
    #[test]
    fn what_is_written_is_read_back(old in any_file(), new in any_file()) {
        let text = write_on("", &old, Os::Linux);
        prop_assert_eq!(&read_on(&text, Os::Linux), &old);
        let mut got = read_on(&write_on(&text, &new, Os::Linux), Os::Linux);
        got.entries.sort_by_key(|e| (e.area, e.command));
        let mut want = new;
        want.entries.sort_by_key(|e| (e.area, e.command));
        prop_assert_eq!(got, want);
    }

    #[test]
    fn any_toml_is_read(
        parts in prop::collection::vec(
            ("(sql-editor|text|macos|linux\\.text|preset|x|\"\")", "(Run|Undo|version|x)",
             "(1|true|\\[\\]|\"a\"|\\[1, \"f1\"\\]|\\{ Run = \\[\"\"\\] \\}|1979-05-27)"), 0..5),
        junk in ".{0,40}",
    ) {
        let text: String = parts.iter().map(|(t, k, v)| format!("[{t}]\n{k} = {v}\n")).collect();
        for text in [text, junk] {
            for os in Os::ALL {
                if let Ok(f) = read(&text, os, &CATALOGUE) {
                    let again = write_on(&text, &f, os);
                    prop_assert_eq!(read_on(&again, os), f);
                }
            }
        }
    }
}
