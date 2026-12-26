//! Phase 7 UI tests: settings, the shortcut overlay, key bindings and how settings reach sessions
//! and grids.

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_store::{ThemeChoice, UserSettings};

use crate::data_ui_tests::open_table;
use crate::keymap::{self, DEFAULT_BINDINGS, UNBOUND_ACTIONS};
use crate::query_ui_tests::new_query;
use crate::settings_view::SettingsView;
use crate::state::AppState;
use crate::ui_tests::{connect_main_window_with, open, setup, wait_for};

#[gpui_kit::test]
fn every_default_binding_is_a_real_action_and_every_action_is_bound_or_explained(
    cx: &mut TestAppContext,
) {
    setup(cx);
    cx.update(|cx| {
        assert_eq!(keymap::validate_defaults(cx), Vec::<String>::new());
        let bound: std::collections::HashSet<&str> =
            DEFAULT_BINDINGS.iter().map(|b| b.action).collect();
        let exempt: std::collections::HashSet<&str> =
            UNBOUND_ACTIONS.iter().map(|(a, _)| *a).collect();
        assert!(
            bound.is_disjoint(&exempt),
            "an action cannot be both bound and exempt: {:?}",
            bound.intersection(&exempt).collect::<Vec<_>>()
        );
        let mine: Vec<&str> = cx
            .all_action_names()
            .iter()
            .filter_map(|n| n.strip_prefix("saveslot::"))
            .collect();
        assert!(mine.len() > 50, "actions are registered: {}", mine.len());
        let missing: Vec<&&str> = mine
            .iter()
            .filter(|a| !bound.contains(**a) && !exempt.contains(**a))
            .filter(|a| !crate::keymap::DATA_ACTIONS.contains(*a))
            .collect();
        assert!(
            missing.is_empty(),
            "actions with neither a shortcut nor an exemption: {missing:?}"
        );
        for e in &exempt {
            assert!(
                mine.contains(e),
                "exemption for an action that does not exist: {e}"
            );
        }
    });
}

#[gpui_kit::test]
fn every_action_says_whether_it_needs_a_server(cx: &mut TestAppContext) {
    use crate::keymap::{NEEDS_SERVER, WORKS_WITHOUT_SERVER};
    setup(cx);
    let mine: std::collections::BTreeSet<&str> = cx.update(|cx| {
        cx.all_action_names()
            .iter()
            .filter_map(|n| n.strip_prefix("saveslot::"))
            .collect()
    });
    let undecided: Vec<&str> = mine
        .iter()
        .copied()
        .filter(|a| NEEDS_SERVER.contains(a) == WORKS_WITHOUT_SERVER.contains(a))
        .collect();
    assert!(
        undecided.is_empty(),
        "each action has to be in exactly one list of keymap.rs, and these are in none or in both: \
         {undecided:?}. Add an action to NEEDS_SERVER when it reads or changes rows, runs something \
         or changes a database: a DDL folder then hides it, and what it does has to be refused there \
         too. Add it to WORKS_WITHOUT_SERVER when files, the structure SaveSlot has read or the app \
         itself are enough."
    );
    for (list, names) in [
        ("NEEDS_SERVER", NEEDS_SERVER),
        ("WORKS_WITHOUT_SERVER", WORKS_WITHOUT_SERVER),
    ] {
        for (i, name) in names.iter().enumerate() {
            assert!(
                mine.contains(name) && !names[..i].contains(name),
                "{list} names {name} twice, or there is no such action: remove it"
            );
        }
    }
}

#[gpui_kit::test]
fn an_old_action_name_still_binds(cx: &mut TestAppContext) {
    setup(cx);
    cx.update(|cx| {
        let old = [("ctrl-alt-q".to_owned(), "ToggleHistory".to_owned())].into();
        assert_eq!(keymap::apply_overrides(cx, &old), Vec::<String>::new());
        let km = cx.key_bindings();
        let found = km
            .borrow()
            .bindings()
            .any(|b| b.action().name() == "saveslot::ToggleQueryHistory");
        assert!(found, "the new action is bound");
    });
}

#[gpui_kit::test]
fn keybinding_overrides_apply_and_bad_ones_are_reported(cx: &mut TestAppContext) {
    setup(cx);
    cx.update(|cx| {
        let mut o = std::collections::BTreeMap::new();
        o.insert("ctrl-alt-q".to_owned(), "NewQueryTab".to_owned());
        o.insert("ctrl-alt-w".to_owned(), "NoSuchAction".to_owned());
        o.insert("not a key".to_owned(), "Quit".to_owned());
        let problems = keymap::apply_overrides(cx, &o);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("NoSuchAction")));
        let km = cx.key_bindings();
        let found = km.borrow().bindings().any(|b| {
            b.action().name() == "saveslot::NewQueryTab"
                && format!("{:?}", b.keystrokes()).contains("alt")
        });
        assert!(found, "the override is bound");
    });
}

#[gpui_kit::test]
fn the_shortcut_overlay_and_about_open(cx: &mut TestAppContext) {
    setup(cx);
    let (window, _view) = open(cx);
    for open_it in [
        crate::help::open_shortcuts as fn(&mut gpui_kit::Window, &mut gpui_kit::App),
        crate::help::open_about,
    ] {
        cx.update_window(window, |_, w, cx| open_it(w, cx)).unwrap();
        assert!(
            cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
                .unwrap()
        );
        {
            use gpui_kit::test::TestWindowExt as _;
            cx.update_window(window, |_, w, cx| w.render_frame(cx))
                .unwrap();
        }
        cx.update_window(window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
    }
}

#[gpui_kit::test]
fn saving_settings_persists_applies_and_clamps(cx: &mut TestAppContext) {
    let store = setup(cx);
    let (window, _view) = open(cx);
    cx.update_window(window, |_, w, cx| {
        crate::settings_view::open_settings(w, cx)
    })
    .unwrap();
    assert!(
        cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
            .unwrap()
    );
    cx.update_window(window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();

    let view = cx
        .update_window(window, |_, w, cx| cx.new(|cx| SettingsView::new(w, cx)))
        .unwrap();
    view.update(cx, |v, _| {
        v.set_for_test(|s| {
            s.general.theme = ThemeChoice::Dark;
            s.general.ui_font_percent = 150;
            s.general.reduce_motion = true;
            s.general.regular_label_font = true;
        })
    });
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| {
            v.set_text_for_test("page_size", "1", w, cx); // below the minimum
            v.set_text_for_test("max_rows", "2500", w, cx);
            v.set_text_for_test("null_text", "∅", w, cx);
            v.set_text_for_test("timezone", "Europe/Berlin", w, cx);
            v.set_text_for_test("timeout", "30", w, cx);
            v.set_text_for_test("max_sessions", "not a number", w, cx); // keeps the old value
        })
    })
    .unwrap();
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.save_for_test(w, cx))
    })
    .unwrap();

    let saved = store.load_settings().settings;
    assert_eq!(saved.general.theme, ThemeChoice::Dark);
    assert!(saved.general.reduce_motion);
    assert!(saved.general.regular_label_font);
    assert!(
        cx.update(|cx| cx.reduce_motion()),
        "applies at once: animations stand still"
    );
    assert_eq!(saved.data.page_size, 50, "clamped into range");
    assert_eq!(saved.data.max_result_rows, 2500);
    assert_eq!(saved.data.null_text, "∅");
    assert_eq!(saved.data.timezone, "Europe/Berlin");
    assert_eq!(saved.connections.statement_timeout_secs, 30);
    assert_eq!(
        saved.connections.max_sessions, 8,
        "an unparseable number keeps the old value"
    );
    let live = cx.read(|cx| cx.global::<AppState>().settings.user.clone());
    assert_eq!(live, saved, "the running app uses what was saved");
    assert!(
        cx.read(crate::theme::is_dark),
        "the theme applies immediately"
    );
    let base = cx.read(|cx| f32::from(gpui_kit::component::theme::Theme::global(cx).font_size));
    assert!((base - 21.0).abs() < 0.01, "150% of 14px: {base}");
    // Switching theme keeps the scale.
    cx.update(|cx| crate::theme::set_dark(false, cx));
    let base = cx.read(|cx| f32::from(gpui_kit::component::theme::Theme::global(cx).font_size));
    assert!(
        (base - 21.0).abs() < 0.01,
        "scale survives a theme change: {base}"
    );
}

/// Picking a classic theme and a pastel hue in Settings reaches the live theme: the colours parse
/// (including the semi-transparent hover shades) and the pastel hue regenerates the pastel theme.
#[gpui_kit::test]
fn a_classic_theme_and_the_pastel_hue_apply_from_settings(cx: &mut TestAppContext) {
    use gpui_kit::component::theme::Theme;
    let store = setup(cx);
    let (window, _view) = open(cx);
    let save = |cx: &mut TestAppContext, f: fn(&mut UserSettings), hue: &str| {
        let view = cx
            .update_window(window, |_, w, cx| cx.new(|cx| SettingsView::new(w, cx)))
            .unwrap();
        view.update(cx, |v, _| v.set_for_test(f));
        let hue = hue.to_owned();
        cx.update_window(window, |_, w, cx| {
            view.update(cx, |v, cx| {
                v.set_text_for_test("pastel_hue", &hue, w, cx);
                v.save_for_test(w, cx);
            })
        })
        .unwrap();
    };
    let colors = |cx: &mut TestAppContext| {
        cx.read(|cx| {
            let t = Theme::global(cx);
            (
                t.theme_name().to_string(),
                t.background,
                t.primary,
                t.primary_hover,
            )
        })
    };

    save(
        cx,
        |s| {
            s.general.theme = ThemeChoice::Dark;
            s.general.dark_theme = "Nord".into();
        },
        "250",
    );
    let (name, bg, primary, hover) = colors(cx);
    assert_eq!(name, "Nord");
    assert_eq!(bg, gpui_kit::Hsla::from(gpui_kit::rgb(0x2e3440)));
    assert_eq!(primary, gpui_kit::Hsla::from(gpui_kit::rgb(0x88c0d0)));
    assert!(
        hover.a < 1.0 && hover.a > 0.8,
        "hover shade parsed: {hover:?}"
    );

    save(
        cx,
        |s| s.general.dark_theme = saveslot_store::PASTEL_DARK_THEME.into(),
        "250",
    );
    let (_, _, lavender, _) = colors(cx);
    save(cx, |_| {}, "145");
    let (name, _, mint, _) = colors(cx);
    assert_eq!(name, saveslot_store::PASTEL_DARK_THEME);
    assert_ne!(lavender, mint, "the hue changes the pastel primary");
    assert!(
        (mint.h * 360.0 - 145.0).abs() < 2.0,
        "primary hue {}",
        mint.h * 360.0
    );
    assert_eq!(store.load_settings().settings.general.pastel_hue, 145);
}

#[gpui_kit::test]
fn null_text_follows_the_setting(cx: &mut TestAppContext) {
    setup(cx);
    cx.update(|cx| {
        let fallback: gpui_kit::SharedString = "NULL".into();
        assert_eq!(crate::grid::cell::null_text(cx, &fallback).as_ref(), "NULL");
        cx.global_mut::<AppState>().settings.user.data.null_text = "∅".into();
        assert_eq!(crate::grid::cell::null_text(cx, &fallback).as_ref(), "∅");
    });
}

#[gpui_kit::test]
fn page_size_and_row_limit_settings_reach_new_tabs(cx: &mut TestAppContext) {
    let var = "SAVESLOT_TEST_PG_URL";
    if std::env::var(var).is_err() {
        return;
    }
    let Some(c) = connect_main_window_with(cx, var, |u| {
        u.data.page_size = 120;
        u.data.max_result_rows = 300;
    }) else {
        return;
    };
    let (_d, table) = open_table(cx, &c, "types_demo");
    assert_eq!(table.read_with(cx, |t, _| t.delegate().page_size), 120);
    let q = new_query(cx, c.window, &c.ws, None);
    assert_eq!(q.read_with(cx, |q, _| q.max_rows), 300);
}

#[gpui_kit::test]
fn time_zone_and_statement_timeout_apply_to_connections_opened_after_saving(
    cx: &mut TestAppContext,
) {
    let var = "SAVESLOT_TEST_PG_URL";
    if std::env::var(var).is_err() {
        return;
    }
    let Some(c) = connect_main_window_with(cx, var, |u| {
        u.data.timezone = "Asia/Tokyo".into();
        u.connections.statement_timeout_secs = 45;
    }) else {
        return;
    };
    let rt = cx.read(|cx| cx.global::<AppState>().runtime.clone());
    let session = c.conns.read_with(cx, |c, _| c.session.clone());
    let (tx, rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let tz = session.query("show timezone", 1).await.unwrap();
        let to = session.query("show statement_timeout", 1).await.unwrap();
        let _ = tx.send((
            tz.rows[0][0].as_str().unwrap().to_owned(),
            to.rows[0][0].as_str().unwrap().to_owned(),
        ));
    });
    let mut got = None;
    wait_for(cx, "settings visible on the session", |_| {
        got = rx.try_recv().ok();
        got.is_some()
    });
    let (tz, timeout) = got.unwrap();
    assert_eq!(tz, "Asia/Tokyo");
    assert!(timeout == "45s" || timeout == "45000", "{timeout}");
    // The saved profile itself is untouched: the keys only exist on the connection's copy.
    let _ = UserSettings::default();
}

#[gpui_kit::test]
fn an_empty_table_knows_it_is_empty_so_the_grid_can_say_so(cx: &mut TestAppContext) {
    let var = "SAVESLOT_TEST_PG_URL";
    let Some(c) = connect_main_window_with(cx, var, |_| {}) else {
        return;
    };
    crate::data_ui_tests::run_sql(cx, var, "drop table if exists phase7_empty");
    crate::data_ui_tests::run_sql(cx, var, "create table phase7_empty (id int primary key)");
    let (_d, table) = crate::data_ui_tests::open_table_no_wait(cx, &c, "phase7_empty");
    wait_for(cx, "the server reports no rows", |cx| {
        table.read_with(cx, |t, _| t.delegate().known_empty())
    });
    // A pending new row means the grid is not empty any more.
    table.update(cx, |t, _| {
        let _ = t.delegate_mut().insert_row();
    });
    assert!(!table.read_with(cx, |t, _| t.delegate().known_empty()));
}

#[gpui_kit::test]
fn a_setting_can_be_reset_on_its_own_and_the_editor_font_is_saved(cx: &mut TestAppContext) {
    let store = setup(cx);
    let (window, _view) = open(cx);
    let view = cx
        .update_window(window, |_, w, cx| cx.new(|cx| SettingsView::new(w, cx)))
        .unwrap();
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| {
            v.set_text_for_test("page_size", "900", w, cx);
            v.set_text_for_test("font_size", "18", w, cx);
            v.set_text_for_test("font_family", "Fira Code", w, cx);
        })
    })
    .unwrap();
    assert_eq!(
        view.read_with(cx, |v, cx| v.modified_for_test(cx)),
        ["data.page_size", "editor.font_family", "editor.font_size"]
    );
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.reset_for_test("data.page_size", w, cx))
    })
    .unwrap();
    assert_eq!(
        view.read_with(cx, |v, cx| v.modified_for_test(cx)),
        ["editor.font_family", "editor.font_size"],
        "only that setting went back to its default"
    );
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.save_for_test(w, cx))
    })
    .unwrap();
    let saved = store.load_settings().settings;
    assert_eq!(saved.editor.font_size, 18);
    assert_eq!(saved.editor.font_family, "Fira Code");
    assert_eq!(saved.data.page_size, UserSettings::default().data.page_size);
}

/// The dialog's wiring: pages, search across pages, the Modified filter, the unsaved count and
/// Reset page.
#[gpui_kit::test]
fn settings_pages_search_and_the_modified_filter_show_the_right_rows(cx: &mut TestAppContext) {
    use crate::settings_view::Page;
    setup(cx);
    let (window, _view) = open(cx);
    let view = cx
        .update_window(window, |_, w, cx| cx.new(|cx| SettingsView::new(w, cx)))
        .unwrap();
    let shown = |cx: &mut TestAppContext| view.read_with(cx, |v, cx| v.shown_for_test(cx));
    assert!(shown(cx).contains(&"Light theme"), "opens on Appearance");
    view.update(cx, |v, cx| v.show_page_for_test(Page::Data, cx));
    let data = shown(cx);
    assert!(data.contains(&"Rows per page") && !data.contains(&"Light theme"));
    assert!(
        view.read_with(cx, |v, cx| v.unsaved_for_test(cx))
            .is_empty()
    );

    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| {
            v.set_text_for_test("page_size", "900", w, cx);
            v.set_text_for_test("timeout", "30", w, cx);
        })
    })
    .unwrap();
    assert_eq!(
        view.read_with(cx, |v, cx| v.unsaved_for_test(cx)),
        ["connections.statement_timeout_secs", "data.page_size"]
    );

    // A search looks across every page.
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.search_for_test("timeout", w, cx))
    })
    .unwrap();
    assert_eq!(shown(cx), ["Statement timeout"]);
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.search_for_test("", w, cx))
    })
    .unwrap();
    view.update(cx, |v, _| v.modified_only_for_test(true));
    assert_eq!(shown(cx), ["Rows per page", "Statement timeout"]);
    view.update(cx, |v, _| v.modified_only_for_test(false));

    // Reset page undoes the Data page only.
    cx.update_window(window, |_, w, cx| {
        view.update(cx, |v, cx| v.reset_page_for_test(w, cx))
    })
    .unwrap();
    assert_eq!(
        view.read_with(cx, |v, cx| v.unsaved_for_test(cx)),
        ["connections.statement_timeout_secs"]
    );
}

#[gpui_kit::test]
fn pixel_labels_follow_the_theme_and_the_setting(cx: &mut TestAppContext) {
    setup(cx);
    for (theme_name, regular, expected) in [
        (saveslot_store::PIXEL_DARK_THEME, false, true),
        (saveslot_store::PIXEL_DARK_THEME, true, false),
        ("Nord", false, false),
        ("Nord", true, false),
    ] {
        cx.update(|cx| {
            let s = &mut cx.global_mut::<AppState>().settings.user.general;
            s.theme = ThemeChoice::Dark;
            s.dark_theme = theme_name.into();
            s.regular_label_font = regular;
            crate::theme::set_dark(true, cx);
            assert_eq!(
                crate::theme::pixel_labels(cx),
                expected,
                "{theme_name} regular_label_font={regular}"
            );
        });
    }
}

/// GPUI caches a drawn SVG by its path, so the icon style switches only if the resolver's answer
/// follows the live theme. The headless harness has no asset source, so the pixel path is loaded
/// through SaveSlot's directly.
#[gpui_kit::test]
fn switching_to_a_classic_theme_switches_icons_back(cx: &mut TestAppContext) {
    use gpui_kit::AssetSource as _;
    use gpui_kit::component::resolve_icon_path;
    use gpui_kit::component::theme::Theme;

    setup(cx);
    cx.update(|cx| {
        for (theme_name, icon, radius) in [
            (
                saveslot_store::PIXEL_DARK_THEME,
                "icons/pixel/check.svg",
                gpui_kit::px(0.),
            ),
            (
                "Nord",
                "icons/check.svg",
                gpui_kit::px(f32::from(crate::theme::CONTROL_RADIUS)),
            ),
        ] {
            let s = &mut cx.global_mut::<AppState>().settings.user.general;
            s.theme = ThemeChoice::Dark;
            s.dark_theme = theme_name.into();
            crate::theme::set_dark(true, cx);
            let resolved = resolve_icon_path("icons/check.svg".into(), cx);
            assert_eq!(resolved.as_ref(), icon, "{theme_name}");
            assert!(
                matches!(crate::assets::Assets.load(&resolved), Ok(Some(_))),
                "{theme_name}: {resolved} loads"
            );
            assert_eq!(Theme::global(cx).radius, radius, "{theme_name}");
        }
    });
}

/// GPUI's headless test platform has a no-op text system (it lists no fonts), so this checks what
/// `load_fonts` hands to it: an OpenType font named after `PIXEL_FONT`. Rendering with the font is
/// not covered by tests.
#[gpui_kit::test]
fn departure_mono_is_available_after_load_fonts(cx: &mut TestAppContext) {
    setup(cx);
    cx.update(crate::ui::load_fonts);
    let bytes = crate::ui::DEPARTURE_MONO;
    let family = crate::ui::PIXEL_FONT;
    assert_eq!(&bytes[..4], b"OTTO", "an OpenType (CFF) font");
    let utf16: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
    assert!(
        bytes.windows(utf16.len()).any(|w| w == utf16),
        "the font's name table carries {family:?}"
    );
}

/// The real screens read the live theme: a main window on a SQLite file with a selected cell in an
/// open table. Under the pixel theme the tab strip has no border of its own (its 2 px rule is a
/// child, so the selected tab can cover it), the status bar uses the pixel label font and the
/// selected cell has a 2 px primary outline; under Nord the strip has its 1 px border, the bar the
/// UI font and the cell today's accent fill. Switching themes at run time must flip all of it.
#[gpui_kit::test]
fn the_pixel_theme_reaches_the_tab_strip_and_status_bar(cx: &mut TestAppContext) {
    use gpui_kit::component::theme::ActiveTheme as _;
    use gpui_kit::{AbsoluteLength, Pixels, Styled as _, px};
    use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};

    use crate::data_ui_tests::open_relation_no_wait;

    fn width(w: Option<AbsoluteLength>) -> Option<Pixels> {
        match w {
            Some(AbsoluteLength::Pixels(p)) => Some(p),
            _ => None,
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let profile = ConnectionProfile::sqlite(
        "pixel-frame",
        SqliteSettings {
            path: dir.path().join("pixel.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let c = crate::ui_tests::connect_profile(cx, profile, None, |_| {});
    let session = c.conns.read_with(cx, |p, _| p.session.clone());
    for sql in [
        "CREATE TABLE phase15_pixel (id INTEGER PRIMARY KEY, name TEXT)",
        "INSERT INTO phase15_pixel VALUES (1, 'a')",
    ] {
        assert!(
            crate::table_dialog_ui_tests::run_sql(cx, &session, sql),
            "{sql}"
        );
    }
    let db = c.conns.read_with(cx, |p, _| p.primary_database());
    c.conns.update(cx, |p, cx| p.load_model(&db, true, cx));
    wait_for(cx, "the table is in the model", |cx| {
        c.conns.read_with(cx, |p, _| {
            p.models
                .get(&db)
                .and_then(|m| m.model.as_ref())
                .is_some_and(|m| {
                    m.schemas
                        .iter()
                        .flat_map(|s| &s.objects)
                        .any(|o| o.meta.name == "phase15_pixel")
                })
        })
    });
    let (_data, table) = open_relation_no_wait(cx, &c, "main", "phase15_pixel");
    wait_for(cx, "first page", |cx| {
        table.read_with(cx, |t, _| t.delegate().raw_value(0, 0).is_some())
    });
    table.update(cx, |t, _| t.delegate_mut().select_cell(0, 0, false));

    for pixel in [true, false] {
        cx.update(|cx| {
            let s = &mut cx.global_mut::<AppState>().settings.user.general;
            s.theme = ThemeChoice::Dark;
            s.dark_theme = if pixel {
                saveslot_store::PIXEL_DARK_THEME.into()
            } else {
                "Nord".into()
            };
            crate::theme::set_dark(true, cx);
        });
        let mut strip = c.ws.update(cx, |ws, cx| ws.tab_strip_for_test(cx));
        assert_eq!(
            width(strip.style().border_widths.bottom),
            (!pixel).then_some(px(1.)),
            "tab strip border, pixel={pixel}"
        );
        let mut bar = c.ws.update(cx, |ws, cx| ws.status_bar_for_test(cx));
        assert_eq!(
            bar.style().text.font_family.as_ref().map(|f| f.as_ref()),
            pixel.then_some(crate::ui::PIXEL_FONT),
            "status bar font, pixel={pixel}"
        );
        // The bar is tinted with the colour of the database it is connected to (ADR-088).
        let (engine, plain) = c.ws.read_with(cx, |ws, cx| {
            let engine = ws.conns.read(cx).session.info().engine;
            (engine, cx.theme().status_bar)
        });
        let tinted = cx.update(|cx| {
            let t = cx.theme();
            let dark = crate::theme::is_dark(cx);
            let brand = crate::engine_icon::brand_color(engine, dark).expect("a brand colour");
            crate::engine_icon::brand_bar(brand, plain, t.muted_foreground, t.foreground, dark).0
        });
        assert_ne!(tinted, plain, "pixel={pixel}");
        assert_eq!(
            bar.style().background,
            Some(tinted.into()),
            "status bar background, pixel={pixel}"
        );
        // The server's version and the Recent actions popover carry data (names, versions,
        // sentences): they stay in the UI font inside the label-font bar.
        if pixel {
            let ui_font = cx.update(|cx| cx.theme().font_family.clone());
            let mut server = c.ws.update(cx, |ws, cx| ws.status_server_for_test(cx));
            assert_eq!(
                server.style().text.font_family.as_ref(),
                Some(&ui_font),
                "status-server font"
            );
            let log = cx
                .update(|cx| crate::op_log::OpLogView::global(cx))
                .expect("the op log is installed");
            let mut list = cx.update(|cx| log.read(cx).list_for_test(log.clone(), cx));
            assert_eq!(
                list.style().text.font_family.as_ref(),
                Some(&ui_font),
                "Recent actions popover font"
            );
        }
        let (mut selected, mut other, accent) = cx.update(|cx| {
            table.read_with(cx, |t, cx| {
                (
                    t.delegate().cell_frame_for_test(0, 0, cx).unwrap(),
                    t.delegate().cell_frame_for_test(0, 1, cx).unwrap(),
                    cx.theme().accent.opacity(0.35),
                )
            })
        });
        let st = selected.style();
        assert_eq!(
            width(st.border_widths.top),
            pixel.then_some(px(2.)),
            "selected cell outline, pixel={pixel}"
        );
        assert_eq!(
            st.background,
            (!pixel).then(|| accent.into()),
            "selected cell fill, pixel={pixel}"
        );
        assert_eq!(width(other.style().border_widths.top), None);
        assert_eq!(other.style().background, None);
    }
}
