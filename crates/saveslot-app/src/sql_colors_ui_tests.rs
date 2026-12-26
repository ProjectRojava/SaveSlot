//! The user's own SQL colours in Settings: changing them, the preview, and what is hard to read.

use gpui_kit::base::test_support::{snapshots, texts};
use gpui_kit::component::color_picker::ColorPickerState;
use gpui_kit::component::theme::Theme;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, ElementId, Entity, TestAppContext, Window, hsla, rgb,
};
use saveslot_store::{Rgb, SqlPart, Store, UserSettings};

use crate::settings_view::{Page, SettingsView, open_settings_page};
use crate::state::AppState;
use crate::ui_tests::{labels_sharing_an_id, open, setup};
use crate::{theme, theme_watch};

const TEAL: Rgb = Rgb([0x4f, 0xd1, 0xc5]);

/// Settings open on the Editor page.
struct Colors {
    window: AnyWindowHandle,
    view: Entity<SettingsView>,
    store: Store,
}

fn settings(cx: &mut TestAppContext, change: impl FnOnce(&mut UserSettings)) -> Colors {
    let store = setup(cx);
    settings_of(cx, store, change)
}

fn settings_of(
    cx: &mut TestAppContext,
    store: Store,
    change: impl FnOnce(&mut UserSettings),
) -> Colors {
    cx.update(|cx| {
        change(&mut cx.global_mut::<AppState>().settings.user);
        let choice = cx.global::<AppState>().settings.user.general.theme;
        theme::set_dark(theme::initial_dark(choice).unwrap_or(false), cx);
    });
    let (window, _) = open(cx);
    let view = cx
        .update_window(window, |_, w, cx| open_settings_page(Page::Editor, w, cx))
        .unwrap();
    let c = Colors {
        window,
        view,
        store,
    };
    // Alone on screen: a click only reaches what is in view.
    c.search(cx, "SQL colours");
    c
}

fn field(part: SqlPart) -> ElementId {
    ("sql-color", part as usize).into()
}

fn reset(part: SqlPart) -> ElementId {
    ("sql-color-reset", part as usize).into()
}

impl Colors {
    fn with<R>(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = cx.update_window(self.window, |_, w, cx| f(w, cx)).unwrap();
        cx.run_until_parked();
        cx.update_window(self.window, |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
        result
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        self.with(cx, |w, cx| w.click(id, cx));
    }

    fn press(&self, cx: &mut TestAppContext, keys: &str) {
        for key in keys.split(' ') {
            self.with(cx, |w, cx| w.press(key, cx));
        }
    }

    fn search(&self, cx: &mut TestAppContext, text: &str) {
        self.with(cx, |w, cx| {
            self.view.update(cx, |v, cx| v.search_for_test(text, w, cx))
        });
    }

    /// Types over what is in a part's field.
    fn type_in(&self, cx: &mut TestAppContext, part: SqlPart, text: &str) {
        self.click(cx, field(part));
        self.press(cx, "secondary-a");
        self.with(cx, |w, cx| w.input(text, cx));
    }

    fn shown(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.with(cx, |w, cx| {
            w.render_frame(cx);
            let labels: Vec<String> = snapshots(w)
                .into_iter()
                .filter_map(|e| e.label().map(str::to_owned))
                .collect();
            let texts = texts(w).iter().map(|t| t.text().to_owned()).collect();
            [labels, texts].concat()
        })
    }

    #[track_caller]
    fn sees(&self, cx: &mut TestAppContext, text: &str, there: bool) {
        let shown = self.shown(cx);
        assert_eq!(
            shown.iter().any(|t| t.contains(text)),
            there,
            "{text:?} in {shown:#?}"
        );
    }

    fn draft(&self, cx: &mut TestAppContext) -> UserSettings {
        self.view.read_with(cx, |v, cx| v.collect(cx))
    }

    fn drafted(&self, cx: &mut TestAppContext, dark: bool, part: SqlPart) -> Option<Rgb> {
        self.draft(cx).editor.colors.of(dark).get(&part).copied()
    }

    /// What a part's field says.
    fn text(&self, cx: &mut TestAppContext, part: SqlPart) -> String {
        self.view
            .read_with(cx, |v, cx| v.color_text_for_test(part, cx))
    }

    fn picker(&self, cx: &mut TestAppContext, part: SqlPart) -> Entity<ColorPickerState> {
        self.view
            .read_with(cx, |v, _| v.color_picker_for_test(part))
    }

    fn pick(&self, cx: &mut TestAppContext, part: SqlPart, color: gpui_kit::Hsla) {
        let picker = self.picker(cx, part);
        self.with(cx, |w, cx| {
            picker.update(cx, |p, cx| p.select_color(color, w, cx))
        });
    }

    fn save(&self, cx: &mut TestAppContext) {
        self.with(cx, |w, cx| {
            self.view.update(cx, |v, cx| v.save_for_test(w, cx))
        });
    }

    fn mode(&self, cx: &mut TestAppContext, dark: bool) {
        self.click(cx, ("sql-colors-mode", usize::from(!dark)));
    }

    /// Background and colours of the preview.
    fn preview(&self, cx: &mut TestAppContext) -> (Rgb, Vec<Rgb>) {
        self.view.update(cx, |v, cx| v.color_preview_for_test(cx))
    }
}

fn live(cx: &mut TestAppContext, part: SqlPart) -> Rgb {
    cx.read(|cx| theme::part_color(Theme::global(cx), part))
}

fn of_theme(cx: &mut TestAppContext, name: &str, dark: bool, part: SqlPart) -> Rgb {
    cx.read(|cx| {
        let config = theme::theme_for(name, dark, &Default::default(), cx);
        theme::part_color(&theme::applied(&config), part)
    })
}

#[gpui_kit::test]
fn a_colour_is_changed_saved_and_shown(cx: &mut TestAppContext) {
    let c = settings(cx, |_| ());
    c.type_in(cx, SqlPart::String, "#4FD1C5");
    assert_eq!(c.drafted(cx, true, SqlPart::String), Some(TEAL));
    // The swatch goes along.
    let picked = c.picker(cx, SqlPart::String);
    let swatch = picked.read_with(cx, |p, _| p.value()).unwrap();
    assert_eq!(theme::over(swatch, swatch), TEAL);

    // Half see-through: the colour itself is taken, and the picker says so.
    let mut half: gpui_kit::Hsla = rgb(0x204060).into();
    half.a = 0.5;
    c.pick(cx, SqlPart::Keyword, half);
    let blue = Rgb([0x20, 0x40, 0x60]);
    assert_eq!(c.drafted(cx, true, SqlPart::Keyword), Some(blue));
    assert_eq!(c.text(cx, SqlPart::Keyword), "#204060");
    let picked = c.picker(cx, SqlPart::Keyword);
    assert_eq!(
        picked.read_with(cx, |p, _| p.value()).map(|v| v.a),
        Some(1.0)
    );

    assert_ne!(live(cx, SqlPart::String), TEAL, "a draft until it is saved");
    assert_eq!(
        c.view.read_with(cx, |v, cx| v.unsaved_for_test(cx)),
        ["editor.colors"]
    );
    c.save(cx);
    assert_eq!(live(cx, SqlPart::String), TEAL);
    assert_eq!(live(cx, SqlPart::Keyword), blue);
    let saved = c.store.load_settings().settings.editor.colors;
    assert_eq!((saved.dark.len(), saved.light.len()), (2, 0));
    let diff = cx.read(crate::diff_view::string_color_for_test).unwrap();
    assert_eq!(theme::over(diff, diff), TEAL);
}

#[gpui_kit::test]
fn a_colour_that_is_not_one_is_not_taken(cx: &mut TestAppContext) {
    let c = settings(cx, |s| {
        s.editor.colors.dark.insert(SqlPart::String, TEAL);
    });
    for text in ["#12", "red", ""] {
        c.type_in(cx, SqlPart::String, "x");
        c.press(cx, "backspace");
        if !text.is_empty() {
            c.with(cx, |w, cx| w.input(text, cx));
        }
        assert_eq!(c.text(cx, SqlPart::String), text);
        assert_eq!(c.drafted(cx, true, SqlPart::String), Some(TEAL), "{text}");
        c.sees(cx, "Write a colour like #4fd1c5.", true);
    }
    c.type_in(cx, SqlPart::String, "#000001");
    c.sees(cx, "Write a colour like #4fd1c5.", false);
}

#[gpui_kit::test]
fn typing_the_colour_that_is_there_changes_nothing(cx: &mut TestAppContext) {
    let c = settings(cx, |_| ());
    let same = c.text(cx, SqlPart::String);
    c.type_in(cx, SqlPart::String, &same);
    assert_eq!(c.drafted(cx, true, SqlPart::String), None);
}

#[gpui_kit::test]
fn reset_gives_back_the_themes_colour(cx: &mut TestAppContext) {
    let c = settings(cx, |s| {
        s.editor.colors.dark.insert(SqlPart::String, TEAL);
        s.editor.colors.dark.insert(SqlPart::Number, TEAL);
    });
    assert_eq!(c.text(cx, SqlPart::String), "#4fd1c5");
    c.with(cx, |w, _| {
        assert!(w.try_find(reset(SqlPart::Keyword)).is_none());
    });
    c.click(cx, reset(SqlPart::String));
    let name = c.draft(cx).general.dark_theme;
    let own = of_theme(cx, &name, true, SqlPart::String);
    assert_eq!(c.drafted(cx, true, SqlPart::String), None);
    assert_eq!(c.text(cx, SqlPart::String), own.to_string());
    assert_eq!(c.drafted(cx, true, SqlPart::Number), Some(TEAL));
}

#[gpui_kit::test]
fn reset_all_leaves_the_other_mode(cx: &mut TestAppContext) {
    let c = settings(cx, |s| {
        s.editor.colors.dark.insert(SqlPart::String, TEAL);
        s.editor.colors.light.insert(SqlPart::String, TEAL);
    });
    c.click(cx, "sql-colors-reset-all");
    assert_eq!(c.drafted(cx, true, SqlPart::String), None);
    assert_eq!(c.drafted(cx, false, SqlPart::String), Some(TEAL));
    assert_ne!(c.text(cx, SqlPart::String), "#4fd1c5");
    c.mode(cx, false);
    assert_eq!(c.text(cx, SqlPart::String), "#4fd1c5");
}

#[gpui_kit::test]
fn it_opens_on_the_mode_in_use(cx: &mut TestAppContext) {
    for dark in [true, false] {
        let c = settings(cx, |s| {
            s.general.theme = if dark {
                saveslot_store::ThemeChoice::Dark
            } else {
                saveslot_store::ThemeChoice::Light
            };
        });
        c.type_in(cx, SqlPart::String, "#4fd1c5");
        assert_eq!(c.drafted(cx, dark, SqlPart::String), Some(TEAL));
        assert_eq!(c.drafted(cx, !dark, SqlPart::String), None);
    }
}

#[gpui_kit::test]
fn the_preview_follows_the_themes_in_the_draft(cx: &mut TestAppContext) {
    let c = settings(cx, |_| ());
    let before = c.preview(cx);
    c.with(cx, |w, cx| {
        c.view
            .update(cx, |v, cx| v.pick_theme(true, "Nord".into(), w, cx))
    });
    let (background, colors) = c.preview(cx);
    assert_ne!(background, before.0);
    let wanted: Vec<Rgb> = SqlPart::ALL
        .into_iter()
        .map(|p| of_theme(cx, "Nord", true, p))
        .collect();
    assert_eq!(colors, wanted);
    let text = c.text(cx, SqlPart::Keyword);
    assert_eq!(text, wanted[0].to_string(), "the fields go along");
    c.type_in(cx, SqlPart::Error, "#4fd1c5");
    assert_eq!(c.preview(cx).1[SqlPart::Error as usize], TEAL);
}

#[gpui_kit::test]
fn a_colour_that_is_hard_to_read_is_named(cx: &mut TestAppContext) {
    let c = settings(cx, |s| s.general.dark_theme = "SaveSlot Pixel Dark".into());
    c.sees(cx, "Hard to read", false);
    let (background, _) = c.preview(cx);
    c.type_in(cx, SqlPart::String, &background.to_string());
    c.sees(cx, "Hard to read on this background: Strings.", true);
    // About 3.6:1 on black: enough for a line, not for a text.
    c.type_in(cx, SqlPart::Error, "#6a6a6a");
    c.sees(cx, "Hard to read on this background: Strings.", true);
    c.type_in(cx, SqlPart::Number, "#6a6a6a");
    c.sees(
        cx,
        "Hard to read on this background: Strings, Numbers.",
        true,
    );
    c.type_in(cx, SqlPart::Error, "#202020");
    c.sees(cx, "Strings, Numbers, Error underline.", true);
}

/// The message on an error is written in the colour of the line.
#[gpui_kit::test]
fn an_error_colour_too_faint_for_messages_is_named(cx: &mut TestAppContext) {
    let c = settings(cx, |s| s.general.dark_theme = "SaveSlot Pixel Dark".into());
    let note = "Error messages are hard to read in the colour of the error underline.";
    c.sees(cx, note, false);
    c.type_in(cx, SqlPart::Error, "#6a6a6a");
    c.sees(cx, note, true);
    c.sees(cx, "Hard to read", false);
    c.type_in(cx, SqlPart::Error, "#ffa0a0");
    c.sees(cx, note, false);
}

/// Only the colours the user chose: they can change those.
#[gpui_kit::test]
fn the_themes_own_colours_are_not_judged(cx: &mut TestAppContext) {
    let store = setup(cx);
    std::fs::create_dir_all(store.themes_dir()).unwrap();
    let dim = r##"{"name":"M","themes":[{"name":"Dim","mode":"dark","colors":{"background":"#101010"},
        "highlight":{"editor.background":"#101010","syntax":{"keyword":{"color":"#151515"}}}}]}"##;
    std::fs::write(store.themes_dir().join("dim.json"), dim).unwrap();
    let c = settings_of(cx, store, |s| s.general.dark_theme = "Dim".into());
    assert_eq!(c.preview(cx).1[0], Rgb([0x15; 3]));
    c.sees(cx, "Hard to read", false);
}

#[gpui_kit::test]
fn the_whole_page_resets_colours_too(cx: &mut TestAppContext) {
    let c = settings(cx, |s| {
        s.editor.colors.dark.insert(SqlPart::String, TEAL);
        s.editor.colors.light.insert(SqlPart::String, TEAL);
    });
    c.with(cx, |w, cx| {
        c.view.update(cx, |v, cx| v.reset_page_for_test(w, cx))
    });
    assert_eq!(c.draft(cx).editor.colors, Default::default());
    assert_ne!(c.text(cx, SqlPart::String), "#4fd1c5");
}

#[gpui_kit::test]
fn search_finds_the_colours(cx: &mut TestAppContext) {
    let c = settings(cx, |_| ());
    for text in ["colour", "keyword", "Error underline"] {
        c.search(cx, text);
        let shown = c.view.read_with(cx, |v, cx| v.shown_for_test(cx));
        assert!(shown.contains(&"SQL colours"), "{text}: {shown:?}");
    }
}

#[gpui_kit::test]
fn it_works_with_the_keyboard(cx: &mut TestAppContext) {
    let c = settings(cx, |_| ());
    c.type_in(cx, SqlPart::Keyword, "#4fd1c5");
    // Past its Reset to the next part's swatch, which opens and closes.
    c.press(cx, "tab tab enter");
    let table = c.picker(cx, SqlPart::Table);
    assert!(table.read_with(cx, |p, _| p.is_open()));
    c.press(cx, "escape");
    assert!(!table.read_with(cx, |p, _| p.is_open()));
    // Its field, and back to the first Reset.
    c.press(cx, "tab secondary-a");
    c.with(cx, |w, cx| w.input("#010203", cx));
    let own = Some(Rgb([1, 2, 3]));
    assert_eq!(c.drafted(cx, true, SqlPart::Table), own);
    c.press(cx, "shift-tab shift-tab enter");
    assert_eq!(c.drafted(cx, true, SqlPart::Keyword), None);
    assert_eq!(c.drafted(cx, true, SqlPart::Table), own);
}

#[gpui_kit::test]
fn screen_readers_hear_the_part(cx: &mut TestAppContext) {
    let c = settings(cx, |s| {
        s.editor.colors.dark.insert(SqlPart::Table, TEAL);
    });
    for text in ["Colour of Tables and views", "Reset Tables and views"] {
        c.sees(cx, text, true);
    }
}

#[gpui_kit::test]
fn labels_do_not_share_an_id(cx: &mut TestAppContext) {
    let c = settings(cx, |s| {
        s.editor.colors.dark.insert(SqlPart::String, TEAL);
    });
    c.type_in(cx, SqlPart::Table, "red");
    c.type_in(cx, SqlPart::Column, "red");
    let shared = c.with(cx, |w, _| labels_sharing_an_id(w));
    assert_eq!(shared, Vec::<String>::new());
}

fn mine(name: &str, keyword: &str) -> String {
    format!(
        r##"{{"name":"M","themes":[{{"name":"{name}","mode":"dark","colors":{{"background":"#101010"}},
        "highlight":{{"syntax":{{"keyword":{{"color":"{keyword}"}}}}}}}}]}}"##
    )
}

/// Settings with the theme "Mine" chosen for dark mode.
fn with_mine(cx: &mut TestAppContext) -> Colors {
    let store = setup(cx);
    std::fs::create_dir_all(store.themes_dir()).unwrap();
    std::fs::write(
        store.themes_dir().join("mine.json"),
        mine("Mine", "#aaaaaa"),
    )
    .unwrap();
    settings_of(cx, store, |s| s.general.dark_theme = "Mine".into())
}

fn look(cx: &mut TestAppContext, c: &Colors) {
    let read = c.store.read_theme_files();
    c.with(cx, |w, cx| theme_watch::take(read, true, w, cx));
}

#[gpui_kit::test]
fn a_theme_file_changed_meanwhile_updates_the_list_and_keeps_the_draft(cx: &mut TestAppContext) {
    let c = with_mine(cx);
    c.type_in(cx, SqlPart::String, "#4fd1c5");
    c.type_in(cx, SqlPart::Number, "#12");
    assert_eq!(c.text(cx, SqlPart::Keyword), "#aaaaaa");
    let dir = c.store.themes_dir();
    std::fs::write(dir.join("mine.json"), mine("Mine", "#bbbbbb")).unwrap();
    std::fs::write(dir.join("other.json"), mine("Another one", "#aaaaaa")).unwrap();
    std::fs::write(dir.join("bad.json"), "{").unwrap();
    look(cx, &c);
    assert_eq!(c.text(cx, SqlPart::Keyword), "#bbbbbb");
    assert_eq!(c.text(cx, SqlPart::String), "#4fd1c5");
    assert_eq!(c.text(cx, SqlPart::Number), "#12", "still being typed");
    assert_eq!(c.drafted(cx, true, SqlPart::String), Some(TEAL));
    c.search(cx, "Dark theme");
    c.sees(cx, "Another one", true);
    c.search(cx, "Theme files");
    c.sees(cx, "Not used: bad.json", true);
}

#[gpui_kit::test]
fn a_kept_theme_is_not_called_unused(cx: &mut TestAppContext) {
    let c = with_mine(cx);
    std::fs::write(c.store.themes_dir().join("mine.json"), "{").unwrap();
    look(cx, &c);
    c.search(cx, "Theme files");
    c.sees(cx, "Last good version in use: mine.json", true);
    c.sees(cx, "Not used", false);
}

#[gpui_kit::test]
fn saving_while_the_chosen_theme_is_gone_keeps_its_name(cx: &mut TestAppContext) {
    let c = with_mine(cx);
    std::fs::remove_file(c.store.themes_dir().join("mine.json")).unwrap();
    look(cx, &c);
    c.type_in(cx, SqlPart::String, "#4fd1c5");
    c.save(cx);
    let saved = c.store.load_settings().settings;
    assert_eq!(saved.general.dark_theme, "Mine");
    assert_eq!(saved.editor.colors.dark.get(&SqlPart::String), Some(&TEAL));
}

#[gpui_kit::test]
fn the_swatch_with_the_keyboard_focus_is_marked(cx: &mut TestAppContext) {
    let c = settings(cx, |_| ());
    c.click(cx, field(SqlPart::Keyword));
    let marked = |cx: &mut TestAppContext| c.view.read_with(cx, |v, _| v.focused_swatch_for_test());
    assert_eq!(marked(cx), None);
    c.press(cx, "shift-tab");
    assert_eq!(marked(cx), Some(SqlPart::Keyword));
    c.press(cx, "tab");
    assert_eq!(marked(cx), None);
}

/// A slider moves in steps finer than `#rrggbb`: writing the colour back would make it jump.
#[gpui_kit::test]
fn the_picker_keeps_its_own_hue(cx: &mut TestAppContext) {
    let c = settings(cx, |_| ());
    let grey = hsla(0.37, 0.0, 0.5, 1.0);
    c.pick(cx, SqlPart::String, grey);
    let picker = c.picker(cx, SqlPart::String);
    assert_eq!(picker.read_with(cx, |p, _| p.value()), Some(grey));
}

#[gpui_kit::test]
fn a_long_warning_stays_under_the_preview(cx: &mut TestAppContext) {
    let c = settings(cx, |s| {
        s.general.dark_theme = "SaveSlot Pixel Dark".into();
        let own = &mut s.editor.colors.dark;
        own.extend(SqlPart::ALL.map(|part| (part, Rgb([0x20; 3]))));
    });
    c.with(cx, |w, cx| {
        w.render_frame(cx);
        let texts = texts(w);
        let right = |start: &str| {
            let text = texts.iter().find(|t| t.text().starts_with(start));
            text.unwrap_or_else(|| panic!("no {start}"))
                .bounds()
                .right()
        };
        // The button is at the right edge of the setting.
        let reset = snapshots(w)
            .into_iter()
            .find(|e| e.label() == Some("Reset all"));
        let edge = reset.expect("the button is shown").bounds().right();
        for warning in ["Hard to read", "Error messages"] {
            assert!(right(warning) <= edge, "{warning}: {:?}", right(warning));
        }
    });
}
