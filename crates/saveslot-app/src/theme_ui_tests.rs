//! Themes in the live app: own SQL colours, theme files that change, and the system's mode.

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::theme::Theme;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Styled as _, TestAppContext};
use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};
use saveslot_store::{
    DEFAULT_DARK_THEME, HIGH_CONTRAST_DARK_THEME, HIGH_CONTRAST_LIGHT_THEME, Rgb, SqlPart,
    ThemeChoice, UserSettings,
};

use crate::actions::ToggleTheme;
use crate::grid::{EditState, cell_frame};
use crate::settings_view::SettingsView;
use crate::state::AppState;
use crate::ui_tests::{open, setup, wait_for};
use crate::{theme, theme_watch};

/// The colour a part of SQL has in the app now.
fn live(part: SqlPart, cx: &mut TestAppContext) -> Rgb {
    cx.read(|cx| theme::part_color(Theme::global(cx), part))
}

fn user(cx: &mut App) -> &mut UserSettings {
    &mut cx.global_mut::<AppState>().settings.user
}

/// The library keeps the editor colours of the theme before when the new one has none.
#[gpui_kit::test]
fn nothing_is_left_of_the_theme_or_the_colour_before(cx: &mut TestAppContext) {
    let store = setup(cx);
    std::fs::create_dir_all(store.themes_dir()).unwrap();
    std::fs::write(
        store.themes_dir().join("mine.json"),
        r##"{"name":"M","themes":[{"name":"Mine","mode":"dark","colors":{"background":"#101010"}}]}"##,
    )
    .unwrap();
    let teal = Rgb([0x4f, 0xd1, 0xc5]);
    let show = |cx: &mut TestAppContext, name: &str, string: Option<Rgb>| {
        cx.update(|cx| {
            let u = user(cx);
            u.general.dark_theme = name.into();
            u.editor.colors.dark.clear();
            u.editor
                .colors
                .dark
                .extend(string.map(|c| (SqlPart::String, c)));
            theme::set_dark(true, cx);
        });
        (live(SqlPart::String, cx), live(SqlPart::Keyword, cx))
    };
    let plain = show(cx, "Mine", None);
    let nord = show(cx, "Nord", None);
    assert_eq!(nord, (Rgb([0xa3, 0xbe, 0x8c]), Rgb([0x81, 0xa1, 0xc1])));
    assert_ne!(plain, nord);
    assert_eq!(show(cx, "Nord", Some(teal)), (teal, nord.1));
    assert_eq!(show(cx, "Mine", Some(teal)), (teal, plain.1));
    assert_eq!(show(cx, "Mine", None), plain);
    assert_eq!(show(cx, "Nord", None), nord);
}

#[gpui_kit::test]
fn light_and_dark_colours_stay_apart_and_out_of_the_catalogue(cx: &mut TestAppContext) {
    setup(cx);
    let (a, b) = (Rgb([1, 2, 3]), Rgb([4, 5, 6]));
    cx.update(|cx| {
        let u = user(cx);
        u.editor.colors.dark.insert(SqlPart::Table, a);
        u.editor.colors.light.insert(SqlPart::Table, b);
        theme::set_dark(true, cx);
    });
    assert_eq!(live(SqlPart::Table, cx), a);
    cx.update(|cx| theme::set_dark(false, cx));
    assert_eq!(live(SqlPart::Table, cx), b);
    cx.update(|cx| {
        let c = cx.global::<theme::ThemeCatalog>();
        let t = theme::applied(&c.resolve("Nord", true));
        assert_ne!(theme::part_color(&t, SqlPart::Table), a);
        let name = saveslot_store::DEFAULT_LIGHT_THEME;
        let t = theme::applied(&c.resolve(name, false));
        assert_ne!(theme::part_color(&t, SqlPart::Table), b);
    });
}

/// Shows a theme.
fn show(name: &str, dark: bool, cx: &mut TestAppContext) {
    cx.update(|cx| {
        let g = &mut user(cx).general;
        if dark {
            g.dark_theme = name.into();
        } else {
            g.light_theme = name.into();
        }
        theme::set_dark(dark, cx);
        assert_eq!(Theme::global(cx).theme_name().as_ref(), name);
    });
}

/// The other themes tint the bar with the colour of the database.
#[gpui_kit::test]
fn the_status_bar_is_plain_on_high_contrast(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let c = crate::ui_tests::connect_profile(cx, sqlite(dir.path()), None, |_| {});
    for (name, dark, plain) in [
        (HIGH_CONTRAST_DARK_THEME, true, true),
        (HIGH_CONTRAST_LIGHT_THEME, false, true),
        ("Nord", true, false),
    ] {
        show(name, dark, cx);
        let mut bar = c.ws.update(cx, |ws, cx| ws.status_bar_for_test(cx));
        let untinted = cx.read(|cx| Theme::global(cx).status_bar);
        assert_eq!(
            bar.style().background == Some(untinted.into()),
            plain,
            "{name}"
        );
    }
}

fn sqlite(dir: &std::path::Path) -> ConnectionProfile {
    ConnectionProfile::sqlite(
        "themes",
        SqliteSettings {
            path: dir.join("themes.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    )
}

#[gpui_kit::test]
fn a_changed_cell_is_readable_on_high_contrast(cx: &mut TestAppContext) {
    setup(cx);
    for (name, dark) in [
        (HIGH_CONTRAST_DARK_THEME, true),
        (HIGH_CONTRAST_LIGHT_THEME, false),
    ] {
        show(name, dark, cx);
        cx.update(|cx| {
            let t = Theme::global(cx);
            for edit in [
                EditState::Modified,
                EditState::Inserted,
                EditState::Deleted,
                EditState::Error("wrong".into()),
            ] {
                let mut plain = cell_frame(&edit, false, cx);
                let mut selected = cell_frame(&edit, true, cx);
                let ground = plain.style().background.clone().unwrap();
                let Some(color) = ground.color().and_then(|b| b.as_solid()) else {
                    panic!("{edit:?} has no plain background");
                };
                for text in [t.foreground, t.muted_foreground] {
                    let r = theme::contrast(theme::over(text, color), theme::over(color, color));
                    assert!(r >= 7.0, "{name} {edit:?}: {r:.2}");
                }
                // Selecting it keeps the tint and adds an outline.
                assert_eq!(selected.style().background, Some(ground), "{edit:?}");
                assert_eq!(selected.style().border_color, Some(t.primary), "{edit:?}");
            }
        });
    }
}

/// The main window with "Mine" chosen for dark mode, and its folder of themes.
fn with_mine(cx: &mut TestAppContext, files: &[(&str, &str)]) -> (AnyWindowHandle, PathBuf) {
    let store = setup(cx);
    let dir = store.themes_dir();
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    cx.update(|cx| {
        user(cx).general.dark_theme = "Mine".into();
        theme::set_dark(true, cx);
    });
    let (window, _) = open(cx);
    cx.run_until_parked();
    (window, dir)
}

fn mine(background: &str) -> String {
    named("Mine", background)
}

fn named(name: &str, background: &str) -> String {
    format!(
        r##"{{"name":"M","themes":[{{"name":"{name}","mode":"dark","colors":{{"background":"{background}"}}}}]}}"##
    )
}

/// One look at the folder, with exactly these files in it.
fn look(cx: &mut TestAppContext, window: AnyWindowHandle, files: &[(&str, &str)]) {
    let store = cx.read(|cx| cx.global::<AppState>().store.clone());
    for (old, _) in store.read_theme_files() {
        std::fs::remove_file(old).unwrap();
    }
    for (name, text) in files {
        std::fs::write(store.themes_dir().join(name), text).unwrap();
    }
    let read = store.read_theme_files();
    cx.update_window(window, |_, w, cx| theme_watch::take(read, false, w, cx))
        .unwrap();
}

fn background(cx: &mut TestAppContext) -> Rgb {
    cx.read(|cx| {
        let t = Theme::global(cx);
        theme::over(t.background, t.background)
    })
}

fn said(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(crate::notify::said_for_test)
}

/// How many notices are on screen.
fn shown(cx: &mut TestAppContext, window: AnyWindowHandle) -> usize {
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.notifications(cx).len())
        .unwrap()
}

const GREY: Rgb = Rgb([0x10; 3]);
const RED: Rgb = Rgb([0x40, 0, 0]);

#[gpui_kit::test]
fn a_saved_theme_applies_at_once(cx: &mut TestAppContext) {
    let (window, _) = with_mine(cx, &[("mine.json", &mine("#101010"))]);
    assert_eq!(background(cx), GREY);
    look(cx, window, &[("mine.json", &mine("#400000"))]);
    assert_eq!(background(cx), RED);
    assert_eq!(said(cx), Vec::<String>::new());
}

#[gpui_kit::test]
fn a_theme_not_in_use_does_not_redraw_the_look(cx: &mut TestAppContext) {
    let (window, _) = with_mine(cx, &[("mine.json", &mine("#101010"))]);
    // A colour nothing but applying the theme again takes away.
    cx.update(|cx| Theme::global_mut(cx).background = gpui_kit::white());
    let (a, b) = (mine("#101010"), named("Other", "#400000"));
    look(cx, window, &[("mine.json", &a), ("other.json", &b)]);
    assert_eq!(background(cx), Rgb([255; 3]));
    let there = cx.read(|cx| !cx.global::<theme::ThemeCatalog>().missing("Other", true));
    assert!(there);
    look(
        cx,
        window,
        &[("mine.json", &mine("#400000")), ("other.json", &b)],
    );
    assert_eq!(background(cx), RED);
}

#[gpui_kit::test]
fn a_broken_file_keeps_the_look_and_says_so_once(cx: &mut TestAppContext) {
    let (window, _) = with_mine(cx, &[("mine.json", &mine("#101010"))]);
    for _ in 0..3 {
        look(cx, window, &[("mine.json", "{ not json")]);
    }
    assert_eq!(background(cx), GREY);
    let texts = said(cx);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].starts_with("mine.json: "), "{texts:?}");
    assert!(texts[0].contains("last good version"), "{texts:?}");
    assert_eq!(shown(cx, window), 1);
    // Closed by the user, it does not come back.
    cx.update_window(window, |_, w, cx| w.clear_notifications(cx))
        .unwrap();
    look(cx, window, &[("mine.json", "{ not json")]);
    assert_eq!((said(cx).len(), shown(cx, window)), (1, 0));
}

#[gpui_kit::test]
fn another_fault_replaces_the_notice_and_a_fixed_file_takes_it_away(cx: &mut TestAppContext) {
    let (window, _) = with_mine(cx, &[("mine.json", &mine("#101010"))]);
    for text in ["{ not json", "{}"] {
        look(cx, window, &[("mine.json", text)]);
        look(cx, window, &[("mine.json", text)]);
        assert_eq!(shown(cx, window), 1, "{text}");
    }
    assert_eq!(said(cx).len(), 2);
    look(cx, window, &[("mine.json", &mine("#400000"))]);
    assert_eq!((background(cx), shown(cx, window)), (RED, 0));
}

#[gpui_kit::test]
fn a_file_that_was_never_good_is_said_to_have_no_themes(cx: &mut TestAppContext) {
    let (window, _) = with_mine(cx, &[("mine.json", &mine("#101010"))]);
    let a = mine("#101010");
    for _ in 0..2 {
        look(cx, window, &[("mine.json", &a), ("new.json", "{")]);
    }
    let texts = said(cx);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].contains("not available"), "{texts:?}");
}

#[gpui_kit::test]
fn a_deleted_theme_in_use_falls_back_and_comes_back(cx: &mut TestAppContext) {
    let (window, _) = with_mine(cx, &[("mine.json", &mine("#101010"))]);
    look(cx, window, &[]);
    assert_eq!(background(cx), GREY, "it may just be written anew");
    look(cx, window, &[]);
    let name = |cx: &mut TestAppContext| cx.read(|cx| Theme::global(cx).theme_name().to_string());
    assert_eq!(name(cx), DEFAULT_DARK_THEME);
    assert_eq!(cx.update(|cx| user(cx).general.dark_theme.clone()), "Mine");
    let texts = said(cx);
    assert!(
        texts[0].contains("cannot find a dark theme called “Mine”"),
        "{texts:?}"
    );
    assert!(texts[0].contains(DEFAULT_DARK_THEME), "{texts:?}");
    assert_eq!(shown(cx, window), 1);
    look(cx, window, &[("mine.json", &mine("#400000"))]);
    assert_eq!((name(cx).as_str(), background(cx)), ("Mine", RED));
    assert_eq!((said(cx).len(), shown(cx, window)), (1, 0));
}

/// Some editors save so.
#[gpui_kit::test]
fn delete_and_write_again_says_nothing(cx: &mut TestAppContext) {
    let (window, _) = with_mine(cx, &[("mine.json", &mine("#101010"))]);
    look(cx, window, &[]);
    look(cx, window, &[("mine.json", &mine("#400000"))]);
    assert_eq!((background(cx), said(cx)), (RED, vec![]));
}

#[gpui_kit::test]
fn a_missing_theme_at_start_is_named_only_for_the_mode_in_use(cx: &mut TestAppContext) {
    // No folder at all.
    setup(cx);
    cx.update(|cx| {
        user(cx).general.dark_theme = "Mine".into();
        theme::set_dark(false, cx);
    });
    let (window, _) = open(cx);
    cx.run_until_parked();
    assert_eq!(said(cx), Vec::<String>::new());
    cx.update_window(window, |_, w, cx| {
        theme::set_dark(true, cx);
        theme_watch::tell(w, cx);
    })
    .unwrap();
    assert!(said(cx)[0].contains("“Mine”"), "{:?}", said(cx));
}

#[gpui_kit::test]
fn a_theme_missing_from_the_start_is_named(cx: &mut TestAppContext) {
    let (window, _) = with_mine(cx, &[("other.json", &named("Other", "#101010"))]);
    assert!(said(cx)[0].contains("“Mine”"), "{:?}", said(cx));
    assert_eq!(shown(cx, window), 1);
}

/// Lets the watcher report and its timer run until `cond`.
fn follow(cx: &mut TestAppContext, what: &str, mut cond: impl FnMut(&mut TestAppContext) -> bool) {
    wait_for(cx, what, |cx| {
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.run_until_parked();
        cond(cx)
    });
}

fn watching(cx: &mut TestAppContext) -> bool {
    cx.update(theme_watch::watching_for_test)
}

fn ensure(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, w, cx| theme_watch::ensure(w, cx))
        .unwrap();
}

#[gpui_kit::test]
fn a_file_changed_on_disk_applies(cx: &mut TestAppContext) {
    let (_, dir) = with_mine(cx, &[("mine.json", &mine("#101010"))]);
    assert_eq!(background(cx), GREY);
    std::fs::write(dir.join("mine.json"), mine("#400000")).unwrap();
    follow(cx, "the new colour", |cx| background(cx) == RED);
}

#[gpui_kit::test]
fn the_folder_is_watched_once_it_is_there(cx: &mut TestAppContext) {
    let store = setup(cx);
    cx.update(|cx| {
        user(cx).general.dark_theme = "Mine".into();
        theme::set_dark(true, cx);
    });
    let (window, _) = open(cx);
    follow(cx, "the first look", |cx| !watching(cx));
    assert!(!store.themes_dir().exists(), "SaveSlot does not make it");
    std::fs::create_dir_all(store.themes_dir()).unwrap();
    ensure(cx, window);
    ensure(cx, window);
    std::fs::write(store.themes_dir().join("mine.json"), mine("#400000")).unwrap();
    follow(cx, "the new theme", |cx| background(cx) == RED);
    assert!(watching(cx));
}

/// The folder is a link into a folder of dotfiles.
#[cfg(unix)]
#[gpui_kit::test]
fn a_linked_folder_is_watched(cx: &mut TestAppContext) {
    let store = setup(cx);
    let dotfiles = tempfile::tempdir().unwrap();
    std::fs::write(dotfiles.path().join("mine.json"), mine("#101010")).unwrap();
    std::fs::create_dir_all(store.themes_dir().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(dotfiles.path(), store.themes_dir()).unwrap();
    cx.update(|cx| {
        user(cx).general.dark_theme = "Mine".into();
        theme::set_dark(true, cx);
    });
    let _window = open(cx);
    cx.run_until_parked();
    assert_eq!(background(cx), GREY);
    std::fs::write(dotfiles.path().join("mine.json"), mine("#400000")).unwrap();
    follow(cx, "the new colour", |cx| background(cx) == RED);
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_link_pointed_at_another_folder_is_followed(cx: &mut TestAppContext) {
    let store = setup(cx);
    let [one, two] = [("#101010"), ("#400000")].map(|color| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mine.json"), mine(color)).unwrap();
        dir
    });
    std::fs::create_dir_all(store.themes_dir().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(one.path(), store.themes_dir()).unwrap();
    cx.update(|cx| {
        user(cx).general.dark_theme = "Mine".into();
        theme::set_dark(true, cx);
    });
    let _window = open(cx);
    cx.run_until_parked();
    assert_eq!(background(cx), GREY);
    std::fs::remove_file(store.themes_dir()).unwrap();
    std::os::unix::fs::symlink(two.path(), store.themes_dir()).unwrap();
    follow(cx, "the other folder", |cx| background(cx) == RED);
    std::fs::write(two.path().join("mine.json"), mine("#101010")).unwrap();
    follow(cx, "a change in it", |cx| background(cx) == GREY);
}

#[gpui_kit::test]
fn a_folder_deleted_and_made_again_is_watched_after_settings_opens(cx: &mut TestAppContext) {
    let (window, dir) = with_mine(cx, &[("mine.json", &mine("#101010"))]);
    assert!(watching(cx));
    std::fs::remove_dir_all(&dir).unwrap();
    follow(cx, "the end of the watching", |cx| !watching(cx));
    assert_eq!(said(cx).len(), 1);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mine.json"), mine("#101010")).unwrap();
    cx.update_window(window, |_, w, cx| cx.new(|cx| SettingsView::new(w, cx)))
        .unwrap();
    follow(cx, "the theme", |cx| background(cx) == GREY);
    std::fs::write(dir.join("mine.json"), mine("#400000")).unwrap();
    follow(cx, "the new colour", |cx| background(cx) == RED);
    assert_eq!(shown(cx, window), 0);
}

/// The library keeps what the theme before set.
#[gpui_kit::test]
fn fonts_and_shadows_of_a_theme_go_with_it(cx: &mut TestAppContext) {
    let store = setup(cx);
    std::fs::create_dir_all(store.themes_dir()).unwrap();
    std::fs::write(
        store.themes_dir().join("mine.json"),
        r##"{"themes":[{"name":"Mine","mode":"dark","font.family":"Papyrus","mono_font.family":"Courier","shadow":false,"colors":{}},{"name":"Plain","mode":"dark","colors":{}}]}"##,
    )
    .unwrap();
    let look = |name: &str, cx: &mut TestAppContext| {
        show(name, true, cx);
        cx.read(|cx| {
            let t = Theme::global(cx);
            (
                t.font_family.to_string(),
                t.mono_font_family.to_string(),
                t.shadow,
            )
        })
    };
    let plain = look("Plain", cx);
    let mine = look("Mine", cx);
    assert_eq!(mine, ("Papyrus".into(), "Courier".into(), false));
    assert_eq!(look("Plain", cx), plain);
    assert!(plain.2, "shadows are the library's default");
}

/// The app with a theme choice, on a system that is light.
fn choosing(cx: &mut TestAppContext, choice: ThemeChoice) -> AnyWindowHandle {
    setup(cx);
    cx.update(|cx| user(cx).general.theme = choice);
    let (window, _) = open(cx);
    cx.update_window(window, |_, w, cx| {
        theme::init_theme(w, theme::initial_dark(choice), cx)
    })
    .unwrap();
    window
}

fn dark(cx: &mut TestAppContext) -> bool {
    cx.read(theme::is_dark)
}

fn system(cx: &mut TestAppContext, dark: bool) {
    cx.update(|cx| theme::system_changed(dark, cx));
}

/// Saves Settings after a change made in it.
fn save(cx: &mut TestAppContext, window: AnyWindowHandle, change: fn(&mut UserSettings)) {
    cx.update_window(window, |_, w, cx| {
        let view = cx.new(|cx| SettingsView::new(w, cx));
        view.update(cx, |v, cx| {
            v.set_for_test(change);
            v.save_for_test(w, cx);
        });
    })
    .unwrap();
}

#[gpui_kit::test]
fn system_follows_a_change(cx: &mut TestAppContext) {
    choosing(cx, ThemeChoice::System);
    assert!(!dark(cx));
    system(cx, true);
    assert!(dark(cx));
    system(cx, false);
    assert!(!dark(cx));
}

#[gpui_kit::test]
fn the_shortcut_holds_until_the_system_changes(cx: &mut TestAppContext) {
    let window = choosing(cx, ThemeChoice::System);
    cx.dispatch_action(window, ToggleTheme);
    assert!(dark(cx));
    // Reported again without a change, as when the window gets another kind of light.
    system(cx, false);
    assert!(dark(cx));
    system(cx, true);
    assert!(dark(cx));
    system(cx, false);
    assert!(!dark(cx));
}

#[gpui_kit::test]
fn light_and_dark_ignore_the_system(cx: &mut TestAppContext) {
    let window = choosing(cx, ThemeChoice::Light);
    system(cx, true);
    assert!(!dark(cx));
    cx.dispatch_action(window, ToggleTheme);
    assert!(dark(cx));
    system(cx, false);
    assert!(dark(cx));
}

#[gpui_kit::test]
fn the_shortcut_is_not_remembered_with_system(cx: &mut TestAppContext) {
    let window = choosing(cx, ThemeChoice::System);
    cx.dispatch_action(window, ToggleTheme);
    let choice = cx.update(|cx| user(cx).general.theme);
    assert_eq!(choice, ThemeChoice::System);
    assert_eq!(theme::initial_dark(choice), None);
}

#[gpui_kit::test]
fn saving_another_setting_keeps_the_switched_mode(cx: &mut TestAppContext) {
    let window = choosing(cx, ThemeChoice::System);
    cx.dispatch_action(window, ToggleTheme);
    save(cx, window, |s| s.editor.font_size = 18);
    assert!(dark(cx));
    // Chosen anew, System takes the system's.
    save(cx, window, |s| s.general.theme = ThemeChoice::Dark);
    assert!(dark(cx));
    save(cx, window, |s| s.general.theme = ThemeChoice::System);
    assert!(!dark(cx));
}

#[gpui_kit::test]
fn a_long_theme_name_is_shown_on_two_lines(cx: &mut TestAppContext) {
    setup(cx);
    let (window, _) = open(cx);
    cx.update_window(window, |_, w, cx| {
        crate::settings_view::open_settings_page(crate::settings_view::Page::Appearance, w, cx);
    })
    .unwrap();
    cx.run_until_parked();
    let height = |name: &str, cx: &mut TestAppContext| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let texts = gpui_kit::base::test_support::texts(w);
            let text = texts.iter().find(|t| t.text() == name);
            text.unwrap_or_else(|| panic!("no {name}"))
                .bounds()
                .size
                .height
        })
        .unwrap()
    };
    let one = height("One Light", cx);
    assert_eq!(height(HIGH_CONTRAST_LIGHT_THEME, cx), one * 2.0);
}
