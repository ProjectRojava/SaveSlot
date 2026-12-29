//! The files a user writes by hand, and an export of the settings, as v0.10 had them, opened by
//! the code of today (ADR-107). `saveslot-store/tests/upgrades.rs` does the same for the files
//! SaveSlot writes itself. The examples stay as they are: a test that fails here means that a
//! file on someone's computer would no longer be read.

use std::fs;
use std::path::{Path, PathBuf};

use saveslot_core::archive::Section;
use saveslot_core::keymap::{Area, Os, Preset};
use saveslot_lang::{FormatStyle, InspectionProfile, Layer as _, TemplateSet};
use saveslot_store::Store;
use saveslot_transfer::template::Template;

use crate::keymap::CATALOGUE;

fn example(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../saveslot-store/tests/fixtures/v0.10")
        .join(path)
}

fn text(path: &str) -> String {
    fs::read_to_string(example(path)).unwrap()
}

/// A copy of the config folder, as reading can set a damaged file aside.
fn config() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let to = dir.path().join("config");
    for folder in ["", "templates", "extractors", "themes"] {
        fs::create_dir_all(to.join(folder)).unwrap();
        for entry in fs::read_dir(example("config").join(folder)).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_file() {
                fs::copy(entry.path(), to.join(folder).join(entry.file_name())).unwrap();
            }
        }
    }
    let store = Store::new(to, dir.path().join("data"));
    (dir, store)
}

#[test]
fn a_keymap_of_v0_10_is_read() {
    for os in Os::ALL {
        let (_dir, store) = config();
        let loaded = store.load_keymap(os, &CATALOGUE);
        assert_eq!(loaded.notice, None);
        assert_eq!(loaded.file.skipped, []);
        assert_eq!(loaded.file.preset, Preset::DataGrip);
        let entries = loaded.file.entries.iter();
        let entries: Vec<_> = entries.map(|e| (e.command, e.area, e.keys.len())).collect();
        assert_eq!(
            entries,
            [
                ("RunStatement", Area::SqlEditor, 2),
                ("DuplicateLine", Area::SqlEditor, 0),
                ("NavigateBack", Area::MainWindow, 1),
            ],
            "{os:?}"
        );
    }
}

#[test]
fn code_styles_and_inspections_of_v0_10_are_read() {
    let style = FormatStyle::from_toml(&text("config/code-style.toml")).unwrap();
    // Every value of the example differs from the default, so none may be equal to it.
    let (now, default) = (
        format!("{style:#?}"),
        format!("{:#?}", FormatStyle::default()),
    );
    let same: Vec<_> = now.lines().zip(default.lines()).collect();
    let same = same.iter().filter(|(a, b)| a == b && a.contains(':'));
    assert_eq!(same.count(), 0, "{now}");
    FormatStyle::from_toml(&text("workspace/.saveslot/code-style.toml")).unwrap();

    for (file, count) in [
        ("config/inspections.toml", 23),
        ("workspace/.saveslot/inspections.toml", 1),
    ] {
        let (profile, problems) = InspectionProfile::read(&text(file));
        assert_eq!(
            (problems.len(), profile.iter().count()),
            (0, count),
            "{file}"
        );
    }
}

#[test]
fn live_templates_and_extractors_of_v0_10_are_read() {
    for (file, name) in [
        ("config/templates/mine.toml", "recent"),
        ("workspace/.saveslot/templates/team.toml", "team"),
    ] {
        let set = TemplateSet::parse(&text(file)).unwrap();
        assert_eq!(set.problems, [""; 0], "{file}");
        assert!(set.get(name).is_some(), "{file}");
    }
    for file in [
        "config/extractors/Promised.jinja",
        "workspace/.saveslot/extractors/Team.jinja",
    ] {
        Template::compile("", &text(file)).unwrap();
    }
}

#[test]
fn themes_of_v0_10_are_read() {
    crate::theme::check_file(&text("config/themes/kept.json")).unwrap();
}

#[test]
fn a_settings_file_exported_by_v0_10_holds_everything() {
    let (_dir, store) = config();
    let setup = store.read_setup(Os::Linux, &CATALOGUE);
    assert_eq!(setup.problems(), []);
    let now = setup.archive(&Section::ALL.into_iter().collect());

    let (then, notes) = store.read_archive(&example("export.toml")).unwrap();
    assert_eq!(notes, [""; 0]);
    for section in Section::ALL {
        assert!(then.count(section) > 0, "{section:?}");
        assert_eq!(then.count(section), now.count(section), "{section:?}");
    }
    assert_eq!(then.files, now.files);
    assert_eq!(then.tools, now.tools);
}
