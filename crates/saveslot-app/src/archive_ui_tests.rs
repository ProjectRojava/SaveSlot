//! Export and import of the settings (ADR-105): what the two dialogs show, what they write, and
//! that an import applies at once.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, Entity, TestAppContext, px, size};
use saveslot_core::archive::Section;
use saveslot_core::external_tool::ExternalTool;
use saveslot_core::keymap::Os;
use saveslot_core::{AuthSource, ConnectionProfile};
use saveslot_store::{CarefulId, Store, ThemeChoice, UserSettings};

use crate::actions::{ExportSettings, ImportSettings};
use crate::archive_dialogs::{ImportDialog, open_import};
use crate::files_ui_tests::{Files, files_app};
use crate::keymap::CATALOGUE;
use crate::keymap_ui_tests::tap;
use crate::notify::titles_for_test;
use crate::run_config_ui_tests::{click, dispatch, is_drawn, sees};
use crate::settings_view::{Page, open_settings_page};
use crate::state::AppState;

struct Case {
    f: Files,
    dir: tempfile::TempDir,
}

fn case(cx: &mut TestAppContext) -> Case {
    let f = files_app(cx, None);
    cx.simulate_window_resize(f.window, size(px(1400.), px(1000.)));
    let dir = tempfile::tempdir().unwrap();
    Case { f, dir }
}

fn lint(arguments: &[&str]) -> ExternalTool {
    ExternalTool {
        name: "Lint".into(),
        program: "/usr/bin/lint".into(),
        arguments: arguments.iter().map(|a| (*a).to_string()).collect(),
        ..ExternalTool::default()
    }
}

fn at(name: &str, host: &str) -> ConnectionProfile {
    let mut p = ConnectionProfile::new(name);
    p.host = host.into();
    p
}

const THEME: &str =
    r##"{"themes": [{"name": "Mine", "mode": "dark", "colors": {"background": "#102030"}}]}"##;

/// An export of another computer, with something careful in it.
fn exported(case: &Case) -> PathBuf {
    let other = tempfile::tempdir().unwrap();
    let store = Store::new(other.path().join("cfg"), other.path().join("data"));
    let mut s = UserSettings::default();
    s.general.theme = ThemeChoice::Dark;
    s.general.dark_theme = "Mine".into();
    s.data.page_size = 1000;
    s.guard.insert("prod-ddl".into(), "allow".into());
    store.save_settings(&s).unwrap();
    let write = |name: &str, text: &str| {
        let path = store.config_dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("keymap.toml", "[main-window]\nFindAction = [\"f8\"]\n");
    write("themes/mine.json", THEME);
    write("code-style.toml", "indent_size = 3\n");
    store
        .change_tools(|doc| doc.set(None, &lint(&["--all", "--strict"])))
        .unwrap();
    let mut shop = at("Shop", "db.example.com");
    shop.auth_source = AuthSource::Command {
        program: "op".into(),
        args: vec!["read".into(), "op://work/shop".into()],
    };
    store.save_connections(&[shop], &[]).unwrap();
    let archive = store
        .read_setup(Os::current(), &CATALOGUE)
        .archive(&BTreeSet::from(Section::ALL));
    let path = case.dir.path().join("saveslot-settings.toml");
    store.export_archive(&path, &archive).unwrap();
    path
}

/// The title of the last notice, but for those about the stand-in connection.
fn last_title(cx: &mut TestAppContext) -> String {
    let mut all = cx.update(titles_for_test);
    all.retain(|t| t != "Connection lost");
    all.pop().unwrap_or_default()
}

impl Case {
    fn config(&self, name: &str) -> PathBuf {
        self.f.store.config_dir.join(name)
    }

    fn import(&self, cx: &mut TestAppContext, path: &std::path::Path) -> Entity<ImportDialog> {
        let dialog = cx
            .update_window(self.f.window, |_, w, cx| {
                let manager = self.f.view.read(cx).connections.clone();
                open_import(&manager, path, w, cx).unwrap()
            })
            .unwrap();
        cx.run_until_parked();
        dialog
    }

    fn click(&self, cx: &mut TestAppContext, name: &'static str) {
        click(cx, &self.f, name);
    }

    fn sees(&self, cx: &mut TestAppContext, text: &str) -> bool {
        sees(cx, &self.f, text)
    }

    fn has_dialog(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.f.window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    }

    /// Everything in the configuration folder.
    fn files(&self) -> Vec<(PathBuf, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(PathBuf, String)>) {
            for e in fs::read_dir(dir).into_iter().flatten().flatten() {
                match e.path().is_dir() {
                    true => walk(&e.path(), out),
                    false => out.push((e.path(), fs::read_to_string(e.path()).unwrap())),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.f.store.config_dir, &mut out);
        out.sort();
        out
    }

    fn export_to(&self, cx: &mut TestAppContext) -> PathBuf {
        let path = self.dir.path().join("out.toml");
        self.click(cx, "archive-export-go");
        let chosen = path.clone();
        cx.simulate_new_path_selection(move |_| Some(chosen));
        cx.run_until_parked();
        path
    }

    fn fill(&self) {
        let mut s = UserSettings::default();
        s.data.page_size = 200;
        self.f.store.save_settings(&s).unwrap();
        fs::write(self.config("code-style.toml"), "indent_size = 2\n").unwrap();
        let shop = at("Mine", "localhost");
        self.f.store.save_connections(&[shop], &[]).unwrap();
    }
}

// ---- export ------------------------------------------------------------------------------------

#[gpui_kit::test]
fn everything_there_is_goes_into_an_export(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    dispatch(cx, &c.f, ExportSettings);
    assert!(c.sees(cx, "Settings, 1 item"));
    // What the user has nothing of is said once, and has no tick.
    let nothing = "You have nothing of your own in Shortcuts, Inspections, Live templates, \
                   Extractors, Themes and External tools.";
    assert!(c.sees(cx, nothing));
    assert!(!is_drawn(cx, &c.f, "archive-export-6"));
    let path = c.export_to(cx);
    assert!(!c.has_dialog(cx));
    assert_eq!(last_title(cx), "Settings exported");
    let (archive, notes) = c.f.store.read_archive(&path).unwrap();
    assert_eq!(notes, Vec::<String>::new());
    let filled = Section::ALL.map(|s| (s, archive.count(s)));
    let filled: Vec<_> = filled.into_iter().filter(|(_, n)| *n > 0).collect();
    let expected = [
        (Section::Settings, 1),
        (Section::CodeStyle, 1),
        (Section::DataSources, 1),
    ];
    assert_eq!(filled, expected);
}

#[gpui_kit::test]
fn a_section_that_is_not_ticked_is_not_in_the_file(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    dispatch(cx, &c.f, ExportSettings);
    c.click(cx, "archive-export-8");
    let path = c.export_to(cx);
    let (archive, _) = c.f.store.read_archive(&path).unwrap();
    assert_eq!(archive.count(Section::DataSources), 0);
    assert_eq!(archive.count(Section::Settings), 1);
    assert!(!fs::read_to_string(path).unwrap().contains("localhost"));
}

#[gpui_kit::test]
fn a_secret_stops_the_export_and_names_the_place(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    fs::create_dir_all(c.config("templates")).unwrap();
    let text = "# postgres://me:hunter2@host/db\n";
    fs::write(c.config("templates/a.toml"), text).unwrap();
    dispatch(cx, &c.f, ExportSettings);
    let path = c.export_to(cx);
    assert!(!path.exists());
    assert!(c.sees(cx, "Nothing was exported"));
    let why = "templates/a.toml, line 1 looks like it holds a URL with a password. \
               Remove it there, or untick Live templates.";
    assert!(c.sees(cx, why));
    // Once it is taken out, the same dialog exports.
    fs::write(c.config("templates/a.toml"), "").unwrap();
    assert!(c.export_to(cx).exists());
}

#[gpui_kit::test]
fn what_cannot_be_read_is_named_and_the_rest_is_exported(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    fs::write(c.config("inspections.toml"), "= nope").unwrap();
    dispatch(cx, &c.f, ExportSettings);
    assert!(is_drawn(cx, &c.f, "archive-export-go"));
    let shown = crate::run_config_ui_tests::shown(cx, &c.f);
    let named = shown
        .iter()
        .find(|t| t.starts_with("inspections.toml: it cannot be read: "));
    assert!(named.is_some(), "{shown:?}");
    assert!(c.export_to(cx).exists());
}

// ---- import ------------------------------------------------------------------------------------

#[gpui_kit::test]
fn the_preview_changes_nothing(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    let path = exported(&c);
    let before = c.files();
    c.import(cx, &path);
    assert!(c.sees(cx, "saveslot-settings.toml"));
    assert!(c.sees(cx, concat!("Made by SaveSlot ", env!("CARGO_PKG_VERSION"))));
    assert!(c.sees(cx, "Nothing of yours is deleted."));
    c.click(cx, "archive-tick-all");
    c.click(cx, "archive-close");
    assert!(!c.has_dialog(cx));
    assert_eq!(c.files(), before);
}

#[gpui_kit::test]
fn sections_are_ticked_and_careful_things_are_not(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    let dialog = c.import(cx, &exported(&c));
    let ticks = |cx: &mut TestAppContext| {
        dialog
            .read_with(cx, |d, _| d.ticks_for_test())
            .expect("a preview")
    };
    let first = ticks(cx);
    let expected = [
        Section::Settings,
        Section::Keymap,
        Section::CodeStyle,
        Section::Themes,
        Section::DataSources,
    ];
    assert_eq!(first.sections, expected.into_iter().collect());
    assert_eq!(first.careful, BTreeSet::new());
    // What changes is shown with the names of the Settings window.
    assert!(c.sees(cx, "Rows per page"));
    assert!(c.sees(cx, "200 → 1000"));
    assert!(c.sees(cx, "Indent size"));
    c.click(cx, "archive-tick-all");
    assert_eq!(ticks(cx).careful.len(), 3);
    // Without its connection, where a password comes from has no place.
    c.click(cx, "archive-section-8");
    assert_eq!(ticks(cx).careful.len(), 2);
    c.click(cx, "archive-tick-all");
    assert_eq!(ticks(cx).careful, BTreeSet::new());
}

#[gpui_kit::test]
fn the_whole_command_is_shown(cx: &mut TestAppContext) {
    let c = case(cx);
    c.import(cx, &exported(&c));
    for text in [
        "Look at these first",
        "Rules for risky statements, prod-ddl = allow",
        "prod-ddl = allow",
        "Tool Lint, /usr/bin/lint --all --strict",
        "/usr/bin/lint --all --strict",
        "Password of Shop, op read op://work/shop",
        "op read op://work/shop",
    ] {
        assert!(c.sees(cx, text), "{text}");
    }
}

/// The phase's exit criterion: the ticked parts come over, and the rest stays as it was.
#[gpui_kit::test]
fn ticked_sections_are_imported_and_the_rest_stays(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    c.import(cx, &exported(&c));
    c.click(cx, "archive-section-2");
    // The rules, the tool, then the password.
    c.click(cx, "archive-careful-1");
    c.click(cx, "archive-import-go");
    assert!(c.sees(cx, "Settings imported"));
    for text in [
        "Imported",
        "Settings",
        "2 changed",
        "Data sources",
        "External tools",
        "1 added",
        "Left out",
        "Shop",
        "Where its password comes from was not ticked, so SaveSlot asks for it",
        "Rules for risky statements",
        "The rules that allow more were not ticked",
    ] {
        assert!(c.sees(cx, text), "{text}");
    }

    let style = fs::read_to_string(c.config("code-style.toml")).unwrap();
    assert_eq!(style, "indent_size = 2\n");
    let setup = c.f.store.load_settings().settings;
    assert_eq!(setup.data.page_size, 1000);
    assert!(setup.guard.is_empty());
    assert_eq!(c.f.store.load_tools().tools.len(), 1);
    // The copies of what was replaced can be opened.
    assert!(is_drawn(cx, &c.f, "archive-copies"));
    c.click(cx, "archive-close");
    assert!(!c.has_dialog(cx));
}

#[gpui_kit::test]
fn a_connection_without_its_careful_tick_asks_for_its_password(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    let manager = c.f.view.read_with(cx, |v, _| v.connections.clone());
    manager.update(cx, |m, cx| m.reload_own(cx));
    let mine = manager.read_with(cx, |m, _| m.profiles[0].clone());
    manager.update(cx, |m, cx| m.select_profile(mine.id, cx));
    c.import(cx, &exported(&c));
    c.click(cx, "archive-import-go");
    // It is in the list at once, and the one that was chosen still is.
    manager.read_with(cx, |m, _| {
        assert_eq!(m.selected_profile(), Some(&mine));
        let shop = m.profiles.iter().find(|p| p.name == "Shop").unwrap();
        assert_eq!(shop.auth_source, AuthSource::Keychain);
    });
}

#[gpui_kit::test]
fn an_open_connection_stays_connected(cx: &mut TestAppContext) {
    let c = case(cx);
    c.import(cx, &exported(&c));
    c.click(cx, "archive-import-go");
    c.click(cx, "archive-close");
    c.f.view.read_with(cx, |v, cx| {
        let main = v.main_window.as_ref().expect("still connected");
        assert_eq!(main.entity_id(), c.f.main.entity_id());
        assert_eq!(main.read(cx).conns.read(cx).profile.name, "fake");
    });
}

#[gpui_kit::test]
fn the_theme_and_shortcuts_apply_at_once(cx: &mut TestAppContext) {
    let c = case(cx);
    c.import(cx, &exported(&c));
    c.click(cx, "archive-import-go");
    c.click(cx, "archive-close");
    cx.read(|cx| {
        use gpui_kit::component::theme::ActiveTheme as _;
        assert_eq!(cx.theme().background, gpui_kit::rgb(0x102030).into());
        assert_eq!(cx.global::<AppState>().settings.user.data.page_size, 1000);
    });
    assert!(!c.has_dialog(cx));
    dispatch(cx, &c.f, crate::actions::NavigateBack);
    tap(cx, c.f.window, "f8");
    cx.run_until_parked();
    assert!(c.has_dialog(cx), "the new shortcut opens the search");
}

#[gpui_kit::test]
fn a_change_meanwhile_shows_the_new_preview(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    let dialog = c.import(cx, &exported(&c));
    c.click(cx, "archive-tick-all");
    c.click(cx, "archive-section-0");
    // The tool is here now, with another command; so this one is not what was ticked.
    c.f.store
        .change_tools(|doc| doc.set(None, &lint(&["other"])))
        .unwrap();
    let before = c.files();
    c.click(cx, "archive-import-go");
    let said = "Something here was changed meanwhile, so nothing was imported yet. \
                This is the new comparison.";
    assert!(c.sees(cx, said));
    assert_eq!(c.files(), before);
    let ticks = dialog.read_with(cx, |d, _| d.ticks_for_test()).unwrap();
    assert!(!ticks.sections.contains(&Section::Settings), "as unticked");
    assert!(ticks.sections.contains(&Section::DataSources));
    assert!(!ticks.careful.contains(&CarefulId::Tool("Lint".into())));
    assert!(ticks.careful.contains(&CarefulId::Guard));
    c.click(cx, "archive-import-go");
    assert!(c.sees(cx, "Settings imported"));
}

#[gpui_kit::test]
fn a_failed_import_says_that_nothing_changed(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    // Where the text of the last file is prepared, a folder is in the way.
    fs::create_dir_all(c.config("themes/mine.json.tmp/x")).unwrap();
    c.import(cx, &exported(&c));
    let before = c.files();
    c.click(cx, "archive-import-go");
    let shown = crate::run_config_ui_tests::shown(cx, &c.f);
    let said = shown
        .iter()
        .any(|t| t.starts_with("Nothing was imported: "));
    assert!(said, "{shown:?}");
    assert_eq!(c.files(), before);
}

#[gpui_kit::test]
fn a_text_that_changes_can_be_compared(cx: &mut TestAppContext) {
    let c = case(cx);
    fs::create_dir_all(c.config("themes")).unwrap();
    fs::write(c.config("themes/mine.json"), "{\"themes\": []}").unwrap();
    let dialog = c.import(cx, &exported(&c));
    c.click(cx, "archive-tick-all");
    let ticks = dialog.read_with(cx, |d, _| d.ticks_for_test());
    c.click(cx, "archive-compare-6-0");
    assert!(is_drawn(cx, &c.f, "archive-diff"));
    cx.update_window(c.f.window, |_, w, cx| w.close_dialog(cx))
        .unwrap();
    cx.run_until_parked();
    // The preview is as it was.
    assert!(c.has_dialog(cx));
    assert_eq!(dialog.read_with(cx, |d, _| d.ticks_for_test()), ticks);
    assert!(is_drawn(cx, &c.f, "archive-import-go"));
}

#[gpui_kit::test]
fn a_second_import_has_nothing_to_do(cx: &mut TestAppContext) {
    let c = case(cx);
    let path = exported(&c);
    c.import(cx, &path);
    c.click(cx, "archive-tick-all");
    c.click(cx, "archive-import-go");
    c.click(cx, "archive-close");
    let before = c.files();
    c.import(cx, &path);
    assert!(c.sees(cx, "There is nothing to import: you have all of it."));
    assert!(c.sees(cx, "Data sources, nothing to import: you have all 1"));
    c.click(cx, "archive-import-go");
    assert!(is_drawn(cx, &c.f, "archive-import-go"), "it is off");
    assert_eq!(c.files(), before);
}

#[gpui_kit::test]
fn an_archive_of_a_newer_saveslot_says_which_version_it_needs(cx: &mut TestAppContext) {
    let c = case(cx);
    let path = c.dir.path().join("x.toml");
    fs::write(
        &path,
        "version = 9\nneeds = \"0.99.0\"\nmade_by = \"0.99.0\"\n",
    )
    .unwrap();
    c.import(cx, &path);
    assert!(c.sees(cx, "This file needs a newer SaveSlot"));
    let why = format!(
        "It needs SaveSlot 0.99.0 or newer, and this is {}. Update SaveSlot, then import the file \
         again.",
        env!("CARGO_PKG_VERSION")
    );
    assert!(c.sees(cx, &why));
    assert!(!is_drawn(cx, &c.f, "archive-import-go"));
    c.click(cx, "archive-close");
    assert!(!c.has_dialog(cx));
}

// ---- where it starts ---------------------------------------------------------------------------

#[gpui_kit::test]
fn it_is_refused_with_unsaved_settings(cx: &mut TestAppContext) {
    let c = case(cx);
    let settings = cx
        .update_window(c.f.window, |_, w, cx| {
            let settings = open_settings_page(Page::Advanced, w, cx);
            settings.update(cx, |s, cx| s.search_for_test("export and import", w, cx));
            settings
        })
        .unwrap();
    settings.update(cx, |s, cx| {
        s.set_for_test(|s| s.general.reduce_motion = !s.general.reduce_motion);
        cx.notify();
    });
    for button in ["export-settings", "import-settings"] {
        c.click(cx, button);
        let said = "Save or cancel your changes in Settings first.";
        assert_eq!(last_title(cx), said);
        assert!(is_drawn(cx, &c.f, button), "Settings stays open");
    }
    // Without changes, the dialog takes the place of Settings.
    settings.update(cx, |s, cx| {
        s.set_for_test(|s| s.general.reduce_motion = !s.general.reduce_motion);
        cx.notify();
    });
    c.click(cx, "export-settings");
    assert!(is_drawn(cx, &c.f, "archive-export-go"));
    assert!(!is_drawn(cx, &c.f, "export-settings"));
}

#[gpui_kit::test]
fn after_a_file_that_is_refused_another_can_be_chosen(cx: &mut TestAppContext) {
    let c = case(cx);
    let good = exported(&c);
    let bad = c.dir.path().join("notes.toml");
    fs::write(&bad, "hello").unwrap();
    c.import(cx, &bad);
    assert!(c.sees(cx, "This file cannot be imported"));
    c.click(cx, "archive-other-file");
    cx.simulate_path_prompt_response(move |_| Some(vec![good]));
    cx.run_until_parked();
    assert!(c.sees(cx, "saveslot-settings.toml"));
    assert!(is_drawn(cx, &c.f, "archive-import-go"));
}

#[gpui_kit::test]
fn it_is_refused_while_a_connection_is_edited(cx: &mut TestAppContext) {
    let c = case(cx);
    let path = exported(&c);
    let manager = c.f.view.read_with(cx, |v, _| v.connections.clone());
    cx.update_window(c.f.window, |_, w, cx| {
        manager.update(cx, |m, cx| m.new_connection(w, cx));
        assert!(open_import(&manager, &path, w, cx).is_none());
    })
    .unwrap();
    let said = "Save or close the connection you are editing first.";
    assert_eq!(last_title(cx), said);
}

#[gpui_kit::test]
fn an_import_asks_for_the_file(cx: &mut TestAppContext) {
    let c = case(cx);
    let path = exported(&c);
    dispatch(cx, &c.f, ImportSettings);
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.files && !options.directories && !options.multiple);
        Some(vec![path])
    });
    cx.run_until_parked();
    assert!(is_drawn(cx, &c.f, "archive-import-go"));
}

#[gpui_kit::test]
fn it_works_with_the_keyboard(cx: &mut TestAppContext) {
    let c = case(cx);
    let path = exported(&c);
    // The tick that so many times Tab and then Space turn, in a dialog of its own each time: some
    // of the places are buttons that close it.
    let mut turned = BTreeSet::new();
    for tabs in 1..30 {
        let dialog = c.import(cx, &path);
        let ticks = |cx: &mut TestAppContext| dialog.read_with(cx, |d, _| d.ticks_for_test());
        let before = ticks(cx).unwrap();
        for _ in 0..tabs {
            tap(cx, c.f.window, "tab");
        }
        tap(cx, c.f.window, "space");
        // The last place is the button that imports.
        let Some(after) = ticks(cx) else { break };
        let sections = before.sections.symmetric_difference(&after.sections);
        let careful = before.careful.symmetric_difference(&after.careful);
        if careful.clone().count() < 2 {
            turned.extend(sections.map(|s| format!("{s:?}")));
            turned.extend(careful.map(|c| format!("{c:?}")));
        }
        cx.update_window(c.f.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
        cx.run_until_parked();
    }
    // Five parts, the rules, the tool and the password.
    assert_eq!(turned.len(), 5 + 3, "{turned:?}");
}

#[gpui_kit::test]
fn the_parts_of_an_export_are_reached_with_the_keyboard(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    dispatch(cx, &c.f, ExportSettings);
    // The first tick, then past two others to the button.
    tap(cx, c.f.window, "tab space tab tab tab tab enter");
    let path = c.dir.path().join("out.toml");
    let chosen = path.clone();
    cx.simulate_new_path_selection(move |_| Some(chosen));
    cx.run_until_parked();
    let (archive, _) = c.f.store.read_archive(&path).unwrap();
    assert_eq!(archive.count(Section::Settings), 0);
    assert_eq!(archive.count(Section::DataSources), 1);
}

#[gpui_kit::test]
fn labels_do_not_share_an_id(cx: &mut TestAppContext) {
    let c = case(cx);
    c.fill();
    c.import(cx, &exported(&c));
    let shared = |cx: &mut TestAppContext| {
        cx.update_window(c.f.window, |_, w, cx| {
            w.render_frame(cx);
            crate::ui_tests::labels_sharing_an_id(w)
        })
        .unwrap()
    };
    assert_eq!(shared(cx), Vec::<String>::new());
    c.click(cx, "archive-import-go");
    assert_eq!(shared(cx), Vec::<String>::new());
}

#[gpui_kit::test]
fn long_lists_scroll_and_the_buttons_stay(cx: &mut TestAppContext) {
    let c = case(cx);
    let many: Vec<ConnectionProfile> = (0..80)
        .map(|n| at(&format!("C{n}"), &format!("host{n}")))
        .collect();
    let other = tempfile::tempdir().unwrap();
    let store = Store::new(other.path().join("cfg"), other.path().join("data"));
    store.save_connections(&many, &[]).unwrap();
    let archive = store
        .read_setup(Os::current(), &CATALOGUE)
        .archive(&BTreeSet::from(Section::ALL));
    let path = c.dir.path().join("many.toml");
    store.export_archive(&path, &archive).unwrap();
    cx.simulate_window_resize(c.f.window, size(px(800.), px(500.)));
    c.import(cx, &path);
    c.click(cx, "archive-show-8");
    let mut v = gpui_kit::VisualTestContext::from_window(c.f.window, cx);
    let button = v.debug_bounds("archive-import-go").unwrap();
    assert!(button.bottom() < px(500.), "{button:?}");
    c.click(cx, "archive-import-go");
    assert_eq!(c.f.store.load_connections().profiles.len(), 80);
}

#[gpui_kit::test]
fn it_does_not_cover_another_dialog(cx: &mut TestAppContext) {
    let c = case(cx);
    let path = exported(&c);
    // Opened while the user was choosing the file.
    dispatch(cx, &c.f, ExportSettings);
    cx.update_window(c.f.window, |_, w, cx| {
        let manager = c.f.view.read(cx).connections.clone();
        assert!(open_import(&manager, &path, w, cx).is_none());
    })
    .unwrap();
    let said = "Close what is open in the window first.";
    assert_eq!(last_title(cx), said);
}
