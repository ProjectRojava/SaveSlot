//! UI tests of the keymap: that GPUI does what the table says, in the places people work.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, Focusable as _, InputEvent as _, KeyContext,
    KeyUpEvent, Keystroke, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    MouseUpEvent, ScrollDelta, ScrollEvent, TestAppContext, point, px,
};
use saveslot_core::CellInput;
use saveslot_core::keymap::{Area, Entry, KeymapFile, Keys, Os, Preset};

use crate::data_ui_tests::frame;
use crate::edit_ui_tests::{open_sqlite_table, sel};
use crate::keymap::{self, CATALOGUE, TEXT_COMMANDS, context};
use crate::keymap_page::{KeymapPage, PAUSE, ShortcutBox};
use crate::query_tab::QueryTab;
use crate::query_ui_tests::{fake_main_window, new_query, set_text};
use crate::settings_view::SettingsView;
use crate::ui_tests::{open, setup};

/// Every way the areas are found inside each other, outermost first.
const NESTINGS: &[&[Area]] = &[
    &[Area::Everywhere],
    &[Area::Everywhere, Area::Text],
    &[Area::Everywhere, Area::Connections],
    &[Area::Everywhere, Area::Connections, Area::Text],
    &[Area::Everywhere, Area::MainWindow],
    &[Area::Everywhere, Area::MainWindow, Area::Explorer],
    &[
        Area::Everywhere,
        Area::MainWindow,
        Area::Explorer,
        Area::Text,
    ],
    &[
        Area::Everywhere,
        Area::MainWindow,
        Area::SqlEditor,
        Area::Text,
    ],
    &[
        Area::Everywhere,
        Area::MainWindow,
        Area::SqlEditor,
        Area::DataGrid,
    ],
    &[Area::Everywhere, Area::MainWindow, Area::Recording],
    &[
        Area::Everywhere,
        Area::MainWindow,
        Area::Recording,
        Area::Text,
    ],
    &[Area::Everywhere, Area::MainWindow, Area::DataGrid],
    &[
        Area::Everywhere,
        Area::MainWindow,
        Area::DataGrid,
        Area::FilterBar,
        Area::Text,
    ],
    &[
        Area::Everywhere,
        Area::MainWindow,
        Area::DataGrid,
        Area::FindBar,
        Area::Text,
    ],
    &[
        Area::Everywhere,
        Area::MainWindow,
        Area::DataGrid,
        Area::CellEditor,
        Area::Text,
    ],
    &[Area::Everywhere, Area::Comparison],
    &[Area::Everywhere, Area::MainWindow, Area::Comparison],
    &[
        Area::Everywhere,
        Area::MainWindow,
        Area::SqlEditor,
        Area::DataGrid,
        Area::Comparison,
    ],
    &[Area::Everywhere, Area::MainWindow, Area::Problems],
    &[Area::Everywhere, Area::Search, Area::Text],
];

/// The commands the table runs for `keys` in a nesting, the first one first.
fn by_table(keys: &Keys, nesting: &[Area], cx: &App) -> Vec<String> {
    if keys.types_text() && nesting.contains(&Area::Text) {
        return Vec::new();
    }
    keymap::table(cx)
        .runs(keys)
        .into_iter()
        .filter(|r| nesting.contains(&r.area))
        .map(|r| r.command.name.to_owned())
        .collect()
}

/// The command an action of ours or of a text field stands for.
fn command_of(action: &str) -> Option<String> {
    TEXT_COMMANDS
        .iter()
        .find(|(_, library)| *library == action)
        .map(|(name, _)| (*name).to_owned())
        .or_else(|| action.strip_prefix("saveslot::").map(str::to_owned))
}

fn by_gpui(keys: &Keys, nesting: &[Area], cx: &App) -> Vec<String> {
    let (keys, os) = (keys.gpui(), cx.platform_info().os);
    let typed: Vec<Keystroke> = keys
        .split(' ')
        .map(|k| Keystroke::parse_with_os(k, os).expect("a key of the table"))
        .collect();
    let stack: Vec<KeyContext> = nesting
        .iter()
        .map(|a| KeyContext::parse(context(*a)).unwrap())
        .collect();
    let map = cx.key_bindings();
    let (found, _) = map.borrow().bindings_for_input(&typed, &stack);
    found
        .iter()
        .filter_map(|b| command_of(b.action().name()))
        .filter(|name| name != "ExpandTemplate")
        .collect()
}

fn check_all_nestings(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let all: BTreeSet<Keys> = keymap::table(cx)
            .rows()
            .iter()
            .flat_map(|r| r.keys.clone())
            .collect();
        for nesting in NESTINGS {
            for keys in &all {
                assert_eq!(
                    by_table(keys, nesting, cx),
                    by_gpui(keys, nesting, cx),
                    "{keys} in {nesting:?}"
                );
            }
        }
    });
}

/// What the table says must be what GPUI does.
#[gpui_kit::test]
fn the_table_and_gpui_agree_on_who_wins(cx: &mut TestAppContext) {
    setup(cx);
    for preset in Preset::ALL {
        install(
            cx,
            &KeymapFile {
                preset,
                ..KeymapFile::default()
            },
        );
        check_all_nestings(cx);
    }
}

/// Where the focus is, as areas, outermost first.
fn nesting(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<Area> {
    cx.update_window(window, |_, w, _| {
        w.context_stack()
            .iter()
            .filter_map(|c| Area::ALL.into_iter().find(|a| c.contains(context(*a))))
            .collect::<Vec<Area>>()
    })
    .map(|mut areas| {
        // The window's frame and its content are both the root.
        areas.dedup();
        areas
    })
    .unwrap()
}

fn draw(cx: &mut TestAppContext, window: AnyWindowHandle) {
    use gpui_kit::test::TestWindowExt as _;
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| w.render_frame(cx))
        .unwrap();
}

/// The places seen so far, with the commands that can run in each.
type Seen = BTreeMap<Vec<Area>, BTreeSet<&'static str>>;

fn see(cx: &mut TestAppContext, window: AnyWindowHandle, seen: &mut Seen) -> Vec<Area> {
    draw(cx, window);
    let here = nesting(cx, window);
    let can: BTreeSet<&'static str> = cx
        .update_window(window, |_, w, cx| {
            CATALOGUE
                .commands
                .iter()
                .filter(|c| {
                    let action = cx.build_action(&keymap::action_name(c.name), None).unwrap();
                    w.is_action_available(&*action, cx)
                })
                .map(|c| c.name)
                .collect()
        })
        .unwrap();
    seen.entry(here.clone()).or_default().extend(can);
    here
}

fn focus(cx: &mut TestAppContext, window: AnyWindowHandle, handle: gpui_kit::FocusHandle) {
    cx.update_window(window, |_, w, cx| w.focus(&handle, cx))
        .unwrap();
}

/// Puts the focus in every area there is.
fn tour(cx: &mut TestAppContext) -> Seen {
    let mut seen = Seen::new();
    setup(cx);
    let (window, view) = open(cx);
    let handle = view.read_with(cx, |v, cx| v.focus_handle(cx));
    focus(cx, window, handle);
    see(cx, window, &mut seen);
    let conns = view.read_with(cx, |v, _| v.connections.clone());
    let handle = conns.read_with(cx, |c, cx| c.focus_handle(cx));
    focus(cx, window, handle);
    see(cx, window, &mut seen);
    cx.update_window(window, |_, w, cx| {
        conns.update(cx, |c, cx| c.new_connection(w, cx));
    })
    .unwrap();
    see(cx, window, &mut seen);

    let dir = tempfile::tempdir().unwrap();
    let (c, data, table) = open_sqlite_table(
        cx,
        dir.path(),
        "places",
        "CREATE TABLE places (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO places VALUES (1, 'a')",
    );
    let handle = c.ws.read_with(cx, |w, cx| w.focus_handle(cx));
    focus(cx, c.window, handle);
    see(cx, c.window, &mut seen);
    let handle = c.sidebar.read_with(cx, |s, cx| s.focus_handle(cx));
    focus(cx, c.window, handle);
    see(cx, c.window, &mut seen);
    cx.update_window(c.window, |_, w, cx| {
        c.sidebar.update(cx, |s, cx| s.focus_filter(w, cx))
    })
    .unwrap();
    see(cx, c.window, &mut seen);
    let grid = data.read_with(cx, |d, cx| d.focus_handle(cx));
    focus(cx, c.window, grid.clone());
    see(cx, c.window, &mut seen);
    cx.dispatch_action(c.window, crate::actions::FindInGrid);
    see(cx, c.window, &mut seen);
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
    })
    .unwrap();
    see(cx, c.window, &mut seen);
    focus(cx, c.window, grid);
    sel(cx, &table, 0, 1);
    frame(cx, &c);
    cx.dispatch_action(c.window, crate::actions::EditCell);
    see(cx, c.window, &mut seen);

    let q = new_query(cx, c.window, &c.ws, Some("select 1 as x"));
    focus_editor(cx, c.window, &q);
    see(cx, c.window, &mut seen);
    crate::query_ui_tests::run(cx, c.window, &q, crate::query_tab::RunScope::All);
    crate::query_ui_tests::finished(cx, &q);
    let grid = q.read_with(cx, |q, cx| {
        q.result_table_for_test(0).unwrap().focus_handle(cx)
    });
    draw(cx, c.window);
    focus(cx, c.window, grid);
    see(cx, c.window, &mut seen);
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| {
            ws.open_search(crate::palette::PaletteTab::All, w, cx)
        });
    })
    .unwrap();
    see(cx, c.window, &mut seen);

    let (c, _dir) = crate::ddl_folder_ui_tests::open_folder(
        cx,
        &[("a.sql", "CREATE TABLE a (id int);")],
        saveslot_core::EngineKind::Postgres,
    );
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.open_problems(w, cx))
    })
    .unwrap();
    see(cx, c.window, &mut seen);
    let recording = crate::record_ui_tests::open_made_up(cx, &c);
    see(cx, c.window, &mut seen);
    let source = recording.read_with(cx, |r, _| r.editor_for_test().unwrap());
    let handle = source.read_with(cx, |e, cx| e.focus_handle(cx));
    focus(cx, c.window, handle);
    see(cx, c.window, &mut seen);
    let dir = tempfile::tempdir().unwrap();
    let (c, diff) = crate::compare_ui_tests::open_diff(cx, dir.path());
    let handle = diff.read_with(cx, |d, cx| d.focus_handle(cx));
    focus(cx, c.window, handle);
    see(cx, c.window, &mut seen);
    seen
}

#[gpui_kit::test]
fn the_nestings_are_the_real_ones_and_every_command_can_run_in_its_area(cx: &mut TestAppContext) {
    let seen = tour(cx);
    let known: BTreeSet<&[Area]> = NESTINGS.iter().copied().collect();
    let missed: Vec<&[Area]> = known
        .iter()
        .copied()
        .filter(|n| !seen.contains_key(*n))
        .collect();
    assert_eq!(
        missed,
        [
            // The search field of the connections, and the same comparison view in the history
            // dialog and in a schema comparison.
            &[Area::Everywhere, Area::Connections, Area::Text][..],
            &[Area::Everywhere, Area::MainWindow, Area::Comparison],
            &[Area::Everywhere, Area::Comparison],
        ]
    );
    let new: Vec<&Vec<Area>> = seen
        .keys()
        .filter(|n| !known.contains(n.as_slice()))
        .collect();
    assert!(new.is_empty(), "add to NESTINGS: {new:?}");

    let mut dead: Vec<(&str, Area)> = Vec::new();
    for command in CATALOGUE.commands.iter().filter(|c| c.assignable) {
        for (area, _) in command.places {
            let runs = seen
                .iter()
                .any(|(n, can)| n.contains(area) && can.contains(command.name));
            if !runs {
                dead.push((command.name, *area));
            }
        }
    }
    assert_eq!(dead, [], "a shortcut for these would do nothing");
}

fn focus_editor(cx: &mut TestAppContext, window: AnyWindowHandle, q: &Entity<QueryTab>) {
    let handle = q.read_with(cx, |q, cx| q.focus_handle(cx));
    focus(cx, window, handle);
    draw(cx, window);
}

/// The commands `keys` run in the window, in order.
fn ran(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &str) -> Vec<String> {
    draw(cx, window);
    let log = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    let sub = cx.update(|cx| {
        cx.observe_keystrokes(move |ev, _, _| {
            if let Some(a) = &ev.action {
                sink.borrow_mut().push(a.name().to_owned());
            }
        })
    });
    cx.simulate_keystrokes(window, keys);
    drop(sub);
    let all = log.borrow().clone();
    all.iter()
        .map(|a| command_of(a).unwrap_or(a.clone()))
        .collect()
}

fn user(entries: &[(Area, &str, &[&str])]) -> KeymapFile {
    KeymapFile {
        entries: entries
            .iter()
            .map(|(area, command, keys)| Entry {
                command: CATALOGUE.find(command).unwrap().name,
                area: *area,
                keys: keys
                    .iter()
                    .map(|k| Keys::parse(k, Os::current()).unwrap())
                    .collect(),
            })
            .collect(),
        ..KeymapFile::default()
    }
}

fn install(cx: &mut TestAppContext, file: &KeymapFile) {
    cx.update(|cx| keymap::install(file, cx));
}

#[gpui_kit::test]
fn shortcuts_in_the_editor_do_what_the_docs_say(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let mac = cfg!(target_os = "macos");
    for (keys, command) in [
        ("secondary-shift-n", "GoToFile"),
        ("secondary-shift-f", "SearchSources"),
        (if mac { "cmd-[" } else { "ctrl-alt-left" }, "NavigateBack"),
        (
            if mac { "cmd-]" } else { "ctrl-alt-right" },
            "NavigateForward",
        ),
        (
            if mac { "cmd-h" } else { "ctrl-alt-h" },
            "ToggleQueryHistory",
        ),
        (if mac { "cmd-alt-f" } else { "ctrl-h" }, "ReplaceInText"),
        ("secondary-z", "Undo"),
    ] {
        focus_editor(cx, window, &q);
        assert_eq!(ran(cx, window, keys), [command], "{keys}");
        cx.update_window(window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
    }
}

#[gpui_kit::test]
fn a_key_given_to_the_last_configuration_runs_it(cx: &mut TestAppContext) {
    let (window, ws, _q) = fake_main_window(cx);
    let command = "RunLastConfiguration";
    install(cx, &user(&[(Area::MainWindow, command, &["secondary-f9"])]));
    let handle = ws.read_with(cx, |w, cx| w.focus_handle(cx));
    focus(cx, window, handle);
    assert_eq!(ran(cx, window, "secondary-f9"), [command]);
}

#[gpui_kit::test]
fn undo_survives_a_shortcut_made_for_everywhere(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    install(
        cx,
        &user(&[(Area::Everywhere, "ShowAbout", &["secondary-z"])]),
    );
    focus_editor(cx, window, &q);
    assert_eq!(ran(cx, window, "secondary-z"), ["Undo"]);
}

#[gpui_kit::test]
fn installing_again_leaves_nothing_of_the_old_table(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let count =
        |cx: &mut TestAppContext| cx.update(|cx| cx.key_bindings().borrow().bindings().count());
    let library = |cx: &mut TestAppContext| {
        cx.update(|cx| {
            cx.key_bindings()
                .borrow()
                .bindings()
                .filter(|b| !b.action().name().starts_with("saveslot::"))
                .count()
        })
    };
    let (before, theirs) = (count(cx), library(cx));
    install(cx, &user(&[(Area::SqlEditor, "DuplicateLine", &[])]));
    focus_editor(cx, window, &q);
    assert_eq!(ran(cx, window, "secondary-d"), Vec::<String>::new());
    assert_eq!((count(cx), library(cx)), (before - 1, theirs));
    install(cx, &KeymapFile::default());
    assert_eq!(count(cx), before);
    assert_eq!(ran(cx, window, "secondary-d"), ["DuplicateLine"]);
}

fn shift(cx: &mut TestAppContext, window: AnyWindowHandle, down: bool) {
    cx.update_window(window, |_, w, cx| {
        let modifiers = if down {
            Modifiers::shift()
        } else {
            Modifiers::none()
        };
        let capslock = w.capslock();
        w.dispatch_event(
            ModifiersChangedEvent {
                modifiers,
                capslock,
            }
            .to_platform_input(),
            cx,
        );
    })
    .unwrap();
}

fn tap_shift(cx: &mut TestAppContext, window: AnyWindowHandle) {
    shift(cx, window, true);
    shift(cx, window, false);
}

fn dialog_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, w, cx| w.has_active_dialog(cx))
        .unwrap()
}

#[gpui_kit::test]
fn shift_twice_opens_the_search_and_once_does_not(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    focus_editor(cx, window, &q);
    tap_shift(cx, window);
    assert!(!dialog_open(cx, window), "one press must not open it");
    tap_shift(cx, window);
    assert!(dialog_open(cx, window));
}

#[gpui_kit::test]
fn a_capital_letter_right_after_a_tap_of_shift_is_typed(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    set_text(cx, window, &q, "", 0);
    focus_editor(cx, window, &q);
    tap_shift(cx, window);
    shift(cx, window, true);
    cx.simulate_input(window, "A");
    shift(cx, window, false);
    cx.simulate_input(window, "b");
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), "Ab");
    assert!(!dialog_open(cx, window));
}

#[gpui_kit::test]
fn clicking_twice_with_shift_held_is_not_shift_twice(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    focus_editor(cx, window, &q);
    for _ in 0..2 {
        shift(cx, window, true);
        cx.update_window(window, |_, w, cx| {
            let at = point(px(500.), px(300.));
            for event in [
                MouseDownEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers: Modifiers::shift(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                MouseUpEvent {
                    button: MouseButton::Left,
                    position: at,
                    modifiers: Modifiers::shift(),
                    click_count: 1,
                }
                .to_platform_input(),
            ] {
                w.dispatch_event(event, cx);
            }
        })
        .unwrap();
        shift(cx, window, false);
    }
    assert!(!dialog_open(cx, window));
}

#[gpui_kit::test]
fn space_toggles_a_cell_and_is_typed_in_the_filter(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (c, data, table) = open_sqlite_table(
        cx,
        dir.path(),
        "spaces",
        "CREATE TABLE spaces (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO spaces VALUES (1, 'a')",
    );
    sel(cx, &table, 0, 1);
    let grid = data.read_with(cx, |d, cx| d.focus_handle(cx));
    focus(cx, c.window, grid);
    assert_eq!(ran(cx, c.window, "space"), ["ToggleBool"]);
    cx.update_window(c.window, |_, w, cx| {
        data.update(cx, |d, cx| d.focus_filter_for_test(w, cx))
    })
    .unwrap();
    draw(cx, c.window);
    cx.simulate_keystrokes(c.window, "a space b");
    assert_eq!(
        data.read_with(cx, |d, cx| d.filter_text_for_test(cx)),
        "a b"
    );
}

/// The library may gain a shortcut with an update: it then needs a command, or a reason not to.
#[gpui_kit::test]
fn every_text_shortcut_of_the_library_is_known(cx: &mut TestAppContext) {
    /// What the keys that stay fixed do, and an extra key for some of it.
    const FIXED: &[&str] = &[
        "Backspace",
        "Delete",
        "Enter",
        "Escape",
        "IndentInline",
        "OutdentInline",
        "MoveUp",
        "MoveDown",
        "MoveLeft",
        "MoveRight",
        "MovePageUp",
        "MovePageDown",
        "SelectLeft",
        "SelectRight",
        "SelectUp",
        "SelectDown",
        "ShowCharacterPalette",
        // A second key of our Show code actions.
        "ToggleCodeActions",
    ];
    cx.update(|cx| {
        gpui_kit::init(cx);
        let map = cx.key_bindings();
        let unknown: BTreeSet<String> = map
            .borrow()
            .bindings()
            .map(|b| b.action().name())
            .filter(|name| {
                name.strip_prefix("input::")
                    .is_some_and(|n| !FIXED.contains(&n))
                    && !TEXT_COMMANDS.iter().any(|(_, library)| library == name)
            })
            .map(str::to_owned)
            .collect();
        assert_eq!(unknown, BTreeSet::new());

        // Ours are the library's, but for the changes the docs name.
        let mut theirs: BTreeSet<(String, String)> = BTreeSet::new();
        for b in map.borrow().bindings() {
            let keys: Vec<String> = b
                .keystrokes()
                .iter()
                .map(|k| k.unparse(cx.platform_info().os))
                .collect();
            let keys = Keys::parse(&keys.join(" "), Os::current()).unwrap();
            if let Some(name) = command_of(b.action().name())
                && !keys.is_fixed_in_text()
            {
                theirs.insert((name, keys.gpui()));
            }
        }
        keymap::bind_keys(cx);
        let ours: BTreeSet<(String, String)> = keymap::table(cx)
            .rows()
            .iter()
            .filter(|r| r.area == Area::Text)
            .flat_map(|r| r.keys.iter().map(|k| (r.command.name.to_owned(), k.gpui())))
            .collect();
        let changed: Vec<&str> = theirs
            .symmetric_difference(&ours)
            .map(|(name, _)| name.as_str())
            .collect();
        let expected: &[&str] = if cfg!(target_os = "macos") {
            &[
                "IndentLines",
                "OutdentLines",
                "ReplaceInText",
                "ReplaceInText",
            ]
        } else {
            &[]
        };
        assert_eq!(changed, expected);
    });
}

#[gpui_kit::test]
fn scrolling_twice_with_shift_held_is_not_shift_twice(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    focus_editor(cx, window, &q);
    for _ in 0..2 {
        shift(cx, window, true);
        cx.update_window(window, |_, w, cx| {
            let event = ScrollEvent {
                position: point(px(500.), px(300.)),
                delta: ScrollDelta::Lines(point(0., -3.)),
                modifiers: Modifiers::shift(),
                ..Default::default()
            };
            w.dispatch_event(event.to_platform_input(), cx);
        })
        .unwrap();
        shift(cx, window, false);
    }
    assert!(!dialog_open(cx, window));
}

/// The window behind a dialog must not get its keys.
#[gpui_kit::test]
fn a_lost_focus_stays_in_the_open_dialog(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let b = e.edit(cx, "JoinLines", Area::SqlEditor);
    tap(cx, e.window, "shift-tab enter");
    assert_eq!(
        e.keys(cx, "JoinLines", Area::SqlEditor),
        Vec::<String>::new()
    );
    cx.executor().advance_clock(crate::app_view::FOCUS_GRACE);
    draw(cx, e.window);
    // Enter goes on with the box.
    tap(cx, e.window, "enter");
    assert_eq!(choices(cx, &b), ["Cancel"]);
    e.choose(cx, &b, "Cancel");
    // And when what had the focus is gone, for whatever reason.
    cx.update_window(e.window, |_, w, cx| w.blur(cx)).unwrap();
    draw(cx, e.window);
    cx.executor().advance_clock(crate::app_view::FOCUS_GRACE);
    draw(cx, e.window);
    assert!(!nesting(cx, e.window).contains(&Area::MainWindow));
    // Escape closes the box, and then Settings.
    for open in [true, false] {
        tap(cx, e.window, "escape");
        cx.executor().advance_clock(crate::app_view::FOCUS_GRACE);
        draw(cx, e.window);
        assert_eq!(dialog_open(cx, e.window), open);
    }
}

/// What had the focus can go away, and then no shortcut would reach the app.
#[gpui_kit::test]
fn shortcuts_work_after_the_focus_is_lost(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    cx.update_window(window, |_, w, cx| w.blur(cx)).unwrap();
    draw(cx, window);
    cx.executor().advance_clock(crate::app_view::FOCUS_GRACE);
    draw(cx, window);
    assert_eq!(nesting(cx, window), [Area::Everywhere, Area::MainWindow]);
    assert_eq!(ran(cx, window, "secondary-,"), ["OpenSettings"]);
}

/// Closing a dialog leaves the focus nowhere for a moment, and then gives it back itself.
#[gpui_kit::test]
fn closing_a_dialog_gives_the_focus_back_to_the_editor(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    focus_editor(cx, window, &q);
    let before = nesting(cx, window);
    assert_eq!(ran(cx, window, "secondary-,"), ["OpenSettings"]);
    draw(cx, window);
    cx.update_window(window, |_, w, cx| w.close_dialog(cx))
        .unwrap();
    for _ in 0..4 {
        draw(cx, window);
        cx.executor()
            .advance_clock(crate::app_view::FOCUS_GRACE / 2);
    }
    draw(cx, window);
    assert_eq!(nesting(cx, window), before);
}

#[gpui_kit::test]
fn texts_follow_a_changed_shortcut(cx: &mut TestAppContext) {
    let (window, ws, _q) = fake_main_window(cx);
    ws.update(cx, |w, cx| w.set_sidebar_width_for_test(600., cx));
    draw(cx, window);
    let placeholder = |cx: &mut TestAppContext| {
        let sidebar = ws.read_with(cx, |w, _| w.sidebar.clone());
        let filter = sidebar.read_with(cx, |s, _| s.filter_for_test());
        filter.read_with(cx, |f, _| f.presentation().placeholder().to_string())
    };
    let ready = |cx: &mut TestAppContext| {
        let q = new_query(cx, window, &ws, None);
        q.read_with(cx, |q, _| q.messages[0].text.to_string())
    };
    install(
        cx,
        &user(&[
            (Area::MainWindow, "FocusSidebarFilter", &["ctrl-alt-j"]),
            (Area::SqlEditor, "RunStatement", &["f5"]),
            (Area::SqlEditor, "RunAll", &["ctrl-k ctrl-e"]),
        ]),
    );
    cx.run_until_parked();
    assert_eq!(placeholder(cx), "Filter objects (Ctrl+Alt+J)");
    assert_eq!(
        ready(cx),
        "Ready. F5 runs the statement under the cursor. Ctrl+K Ctrl+E runs everything."
    );
    install(
        cx,
        &user(&[
            (Area::MainWindow, "FocusSidebarFilter", &[]),
            (Area::SqlEditor, "RunAll", &[]),
            (Area::SqlEditor, "RunStatement", &["f5"]),
        ]),
    );
    cx.run_until_parked();
    assert_eq!(placeholder(cx), "Filter objects");
    assert_eq!(ready(cx), "Ready. F5 runs the statement under the cursor.");
}

/// The hint of the explorer's filter is cut to what fits, at a word.
#[gpui_kit::test]
fn a_narrow_explorer_has_a_short_filter_hint(cx: &mut TestAppContext) {
    let (window, ws, _q) = fake_main_window(cx);
    let sidebar = ws.read_with(cx, |w, _| w.sidebar.clone());
    let mut hint_at = |width: f32| {
        ws.update(cx, |w, cx| w.set_sidebar_width_for_test(width, cx));
        draw(cx, window);
        draw(cx, window);
        let filter = sidebar.read_with(cx, |s, _| s.filter_for_test());
        filter.read_with(cx, |f, _| f.presentation().placeholder().to_string())
    };
    assert!(hint_at(600.).starts_with("Filter objects ("));
    assert_eq!(hint_at(160.), "Filter");
    assert!(hint_at(600.).starts_with("Filter objects ("));
}

#[gpui_kit::test]
fn hints_and_tooltips_find_the_shortcut_of_every_command(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    for preset in [Preset::SaveSlot, Preset::DataGrip, Preset::VsCode] {
        install(
            cx,
            &KeymapFile {
                preset,
                ..KeymapFile::default()
            },
        );
        cx.update_window(window, |_, w, cx| {
            let mut missing = Vec::new();
            for command in CATALOGUE.commands {
                let (area, _) = command.places[0];
                let row = keymap::table(cx).row(command.name, area);
                if area == Area::Text || row.is_none_or(|r| r.keys.is_empty()) {
                    continue;
                }
                let name = keymap::action_name(command.name);
                let action = cx.build_action(&name, None).unwrap();
                let context = keymap::context_of(action.as_ref());
                let kbd =
                    gpui_kit::component::kbd::Kbd::binding_for_action(action.as_ref(), context, w);
                if kbd.is_none() {
                    missing.push(command.name);
                }
            }
            assert!(missing.is_empty(), "{preset:?}: {missing:?}");
        })
        .unwrap();
    }
}

#[gpui_kit::test]
fn a_two_step_shortcut_is_shown_whole(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    install(
        cx,
        &user(&[(Area::MainWindow, "GoToObject", &["ctrl-k ctrl-g"])]),
    );
    // Hints and tooltips both draw a `Kbd` of the binding.
    cx.update_window(window, |_, w, cx| {
        let kbd = gpui_kit::component::kbd::Kbd::binding_for_action(
            &crate::actions::GoToObject,
            Some(keymap::CTX_MAIN_WINDOW),
            w,
        );
        let text = kbd.expect("it has a shortcut").text().to_string();
        let one = if cfg!(target_os = "macos") {
            "⌃K ⌃G"
        } else {
            "Ctrl+K Ctrl+G"
        };
        assert_eq!(text, one);

        let actions = keymap::action_entries(keymap::table(cx));
        let entry = actions.iter().find(|a| a.action == "GoToObject").unwrap();
        assert_eq!(entry.keys, ["Ctrl+K Ctrl+G"]);

        let shown = crate::help::grouped(keymap::table(cx));
        let row = shown
            .iter()
            .flat_map(|(_, rows)| rows)
            .find(|r| r.changed)
            .unwrap();
        let caps = |s: &str| vec!["Ctrl".to_owned(), s.to_owned()];
        assert_eq!(row.keys, [vec![caps("K"), caps("G")]]);
    })
    .unwrap();
    drop(q);
}

#[gpui_kit::test]
fn old_shortcuts_move_once(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let store = cx.update(|cx| cx.global::<crate::state::AppState>().store.clone());
    let settings = store.config_dir.join("settings.toml");
    let old = "version = 2\n\n[keybindings]\nctrl-alt-q = \"NewQueryTab\"\nctrl-alt-w = \"NoSuchAction\"\nctrl-alt-j = \"ToggleHistory\"\n";
    let start = |cx: &mut TestAppContext| {
        std::fs::create_dir_all(&store.config_dir).unwrap();
        std::fs::write(&settings, old).unwrap();
        let old = store.load_settings().settings.keybindings;
        let notices = cx.update(|cx| keymap::start(&store, &old, cx));
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(
            notices[0].contains("ctrl-alt-w = \"NoSuchAction\""),
            "{notices:?}"
        );
        assert!(store.load_settings().settings.keybindings.is_empty());
        std::fs::read_to_string(store.keymap_path()).unwrap()
    };
    let first = start(cx);
    assert!(first.contains("[main-window]\nNewQueryTab = ["), "{first}");
    assert!(first.contains("ToggleQueryHistory = ["), "{first}");
    focus_editor(cx, window, &q);
    assert_eq!(ran(cx, window, "ctrl-alt-j"), ["ToggleQueryHistory"]);
    assert_eq!(ran(cx, window, "ctrl-alt-q"), ["NewQueryTab"]);
    // As after a crash before the old section was removed.
    assert_eq!(start(cx), first);
}

#[gpui_kit::test]
fn a_first_step_without_a_second_changes_nothing(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    install(
        cx,
        &KeymapFile {
            preset: Preset::VsCode,
            ..KeymapFile::default()
        },
    );
    set_text(cx, window, &q, "select 1", 8);
    focus_editor(cx, window, &q);
    let text = |cx: &mut TestAppContext| q.read_with(cx, |q, cx| q.text(cx));
    // No shortcut starts with these two. The second would undo, cut, delete or write by itself.
    cx.simulate_keystrokes(window, "shift-left");
    for second in ["secondary-u", "secondary-x", "backspace", "x", "escape"] {
        cx.simulate_keystrokes(window, "secondary-k");
        cx.simulate_keystrokes(window, second);
        draw(cx, window);
        assert_eq!(text(cx), "select 1", "{second}");
    }
    // A held key repeats, and is not the second step.
    cx.simulate_keystrokes(window, "secondary-k secondary-k secondary-k");
    assert_eq!(ran(cx, window, "secondary-s"), ["ShowShortcuts"]);
    cx.update_window(window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    focus_editor(cx, window, &q);
    cx.simulate_keystrokes(window, "right");
    cx.simulate_input(window, "a");
    assert_eq!(text(cx), "select 1a");
}

#[gpui_kit::test]
fn a_first_step_does_not_wait_for_ever(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    install(
        cx,
        &KeymapFile {
            preset: Preset::VsCode,
            ..KeymapFile::default()
        },
    );
    focus_editor(cx, window, &q);
    cx.simulate_keystrokes(window, "secondary-k");
    cx.executor().advance_clock(keymap::WAIT / 2);
    assert_eq!(ran(cx, window, "secondary-s"), ["ShowShortcuts"]);
    cx.update_window(window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    focus_editor(cx, window, &q);
    cx.simulate_keystrokes(window, "secondary-k");
    cx.executor().advance_clock(keymap::WAIT);
    cx.run_until_parked();
    assert_eq!(ran(cx, window, "secondary-s"), ["SaveFile"]);
}

/// The systems report the sign that is typed, not the key with Shift.
#[gpui_kit::test]
fn shortcuts_with_shift_and_a_sign_work_as_the_systems_report_them(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    focus_editor(cx, window, &q);
    assert_eq!(ran(cx, window, "secondary-?"), ["ToggleBlockComment"]);
    assert_eq!(ran(cx, window, "secondary-alt-{"), ["FoldAll"]);
    assert_eq!(ran(cx, window, "secondary-alt-}"), ["UnfoldAll"]);
}

/// One key press may open the review, but nothing is written without it.
#[gpui_kit::test]
fn no_preset_applies_without_the_review(cx: &mut TestAppContext) {
    for preset in Preset::ALL {
        let dir = tempfile::tempdir().unwrap();
        let (c, data, table) = open_sqlite_table(
            cx,
            dir.path(),
            "reviewed",
            "CREATE TABLE reviewed (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO reviewed VALUES (1, 'a')",
        );
        install(
            cx,
            &KeymapFile {
                preset,
                ..KeymapFile::default()
            },
        );
        table.update(cx, |t, _| {
            t.delegate_mut()
                .set_input(0, 1, CellInput::Value("b".into()))
                .unwrap()
        });
        let grid = data.read_with(cx, |d, cx| d.focus_handle(cx));
        focus(cx, c.window, grid);
        let keys = cx.update(|cx| {
            let row = keymap::table(cx).row("ApplyChanges", Area::DataGrid);
            row.unwrap().keys[0].gpui()
        });
        assert_eq!(ran(cx, c.window, &keys), ["ApplyChanges"]);
        assert!(dialog_open(cx, c.window), "{preset:?}: the review is open");
        let session = c.conns.read_with(cx, |p, _| p.session.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        cx.background_executor
            .spawn(async move {
                let r = session
                    .query("SELECT id FROM reviewed WHERE name = 'a'", 2)
                    .await;
                let _ = tx.send(r.unwrap().rows.len());
            })
            .detach();
        let mut unchanged = None;
        crate::ui_tests::wait_for(cx, "the stored row", |_| {
            unchanged = rx.try_recv().ok();
            unchanged.is_some()
        });
        assert_eq!(unchanged, Some(1), "{preset:?}: nothing is written");
    }
}

fn settings(cx: &mut TestAppContext, window: AnyWindowHandle) -> Entity<SettingsView> {
    cx.update_window(window, |_, w, cx| cx.new(|cx| SettingsView::new(w, cx)))
        .unwrap()
}

fn page(cx: &mut TestAppContext, settings: &Entity<SettingsView>) -> Entity<KeymapPage> {
    settings.read_with(cx, |s, _| s.keymap_for_test())
}

fn save(cx: &mut TestAppContext, window: AnyWindowHandle, settings: &Entity<SettingsView>) {
    cx.update_window(window, |_, w, cx| {
        settings.update(cx, |s, cx| s.save_for_test(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
}

fn lines(cx: &mut TestAppContext, page: &Entity<KeymapPage>) -> Vec<String> {
    page.read_with(cx, |p, _| p.lines_for_test())
}

fn keymap_file(cx: &mut TestAppContext) -> std::path::PathBuf {
    cx.update(|cx| cx.global::<crate::state::AppState>().store.keymap_path())
}

fn write_keymap(cx: &mut TestAppContext, text: &str) {
    let path = keymap_file(cx);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// The first shortcut of a command in use.
fn first_keys(cx: &mut TestAppContext, command: &str, area: Area) -> String {
    cx.update(|cx| {
        let row = keymap::table(cx).row(command, area).unwrap();
        row.keys
            .first()
            .map(ToString::to_string)
            .unwrap_or_default()
    })
}

#[gpui_kit::test]
fn the_page_lists_commands_by_area_with_their_keys(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    // F9 goes to another command, so Run statement is left without one of its keys.
    write_keymap(
        cx,
        "version = 1\n[sql-editor]\nRunStatement = [\"f9\"]\nFormatSql = [\"f9\"]\n",
    );
    let settings = settings(cx, window);
    let page = page(cx, &settings);
    let lines = lines(cx, &page);
    let heads: Vec<&str> = lines.iter().filter_map(|l| l.strip_prefix("# ")).collect();
    let areas: Vec<&str> = Area::ALL.map(keymap::area_title).to_vec();
    assert_eq!(heads, areas);
    let taken: Vec<&String> = lines.iter().filter(|l| l.contains("(F9 is ")).collect();
    assert_eq!(taken.len(), 1, "{lines:#?}");
    assert!(
        taken[0].contains(": (") || taken[0].contains(":  ("),
        "{}",
        taken[0]
    );
    let fixed = lines.iter().filter(|l| l.ends_with("[fixed]")).count();
    assert_eq!(fixed, 4);
    // It draws.
    cx.update_window(window, |_, w, cx| {
        crate::keymap_page::open_keymap(w, cx);
    })
    .unwrap();
    draw(cx, window);
    assert!(dialog_open(cx, window));
}

#[gpui_kit::test]
fn search_finds_by_name_and_by_changed_only(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    write_keymap(
        cx,
        "version = 1\n[sql-editor]\nFormatSql = [\"ctrl-alt-p\"]\n",
    );
    let settings = settings(cx, window);
    let page = page(cx, &settings);
    let search = |cx: &mut TestAppContext, text: &str| {
        cx.update_window(window, |_, w, cx| {
            page.update(cx, |p, cx| p.search_for_test(text, w, cx))
        })
        .unwrap();
        lines(cx, &page)
    };
    let by_name = search(cx, "FORMAT sql");
    assert_eq!(by_name.len(), 2, "{by_name:?}");
    assert_eq!(by_name[0], "# SQL editor");
    assert!(by_name[1].ends_with(": Ctrl+Alt+P"), "{by_name:?}");
    assert_eq!(search(cx, "ctrl+alt+p"), by_name);
    assert_eq!(search(cx, "no such command"), Vec::<String>::new());
    search(cx, "");
    page.update(cx, |p, cx| p.changed_only_for_test(true, cx));
    assert_eq!(lines(cx, &page), by_name);
}

#[gpui_kit::test]
fn another_preset_shows_at_once_and_works_after_save(cx: &mut TestAppContext) {
    let (window, _ws, q) = fake_main_window(cx);
    let store = cx.update(|cx| cx.global::<crate::state::AppState>().store.clone());
    let settings = settings(cx, window);
    let page = page(cx, &settings);
    let before = lines(cx, &page);
    let old = first_keys(cx, "MoveStatementUp", Area::SqlEditor);
    page.update(cx, |p, cx| p.choose_preset(Preset::DataGrip, cx));
    assert_ne!(lines(cx, &page), before);
    assert_eq!(page.read_with(cx, |p, _| p.changed()), 1);
    assert_eq!(first_keys(cx, "MoveStatementUp", Area::SqlEditor), old);

    // The menus show the keys that were in use when they were set.
    cx.update(|cx| cx.set_menus(Vec::new()));
    save(cx, window, &settings);
    assert!(!cx.update(|cx| cx.get_menus()).unwrap().is_empty());
    assert_eq!(page.read_with(cx, |p, _| p.changed()), 0);
    let new = first_keys(cx, "MoveStatementUp", Area::SqlEditor);
    assert_ne!(new, old);
    focus_editor(cx, window, &q);
    assert_eq!(
        ran(cx, window, "secondary-shift-up"),
        ["MoveStatementUp"],
        "{new}"
    );
    let help = cx.update(|cx| {
        crate::help::grouped(keymap::table(cx))
            .iter()
            .flat_map(|(_, rows)| rows.iter().map(|r| format!("{:?}", r.keys)))
            .collect::<Vec<_>>()
    });
    let caps = Keys::parse(&new.to_lowercase().replace('+', "-"), Os::current()).unwrap();
    let shown = format!("{:?}", caps.caps());
    assert!(help.iter().any(|k| k.contains(&shown)), "{shown}: {help:?}");
    let loaded = store.load_keymap(Os::current(), &CATALOGUE);
    assert_eq!(loaded.file.preset, Preset::DataGrip);
}

#[gpui_kit::test]
fn own_changes_stay_when_the_preset_changes(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    write_keymap(
        cx,
        "version = 1\n[sql-editor]\nFormatSql = [\"ctrl-alt-p\"]\n",
    );
    let settings = settings(cx, window);
    let page = page(cx, &settings);
    for preset in [Preset::VsCode, Preset::DataGrip] {
        page.update(cx, |p, cx| p.choose_preset(preset, cx));
        save(cx, window, &settings);
        assert_eq!(first_keys(cx, "FormatSql", Area::SqlEditor), "Ctrl+Alt+P");
    }
}

#[gpui_kit::test]
fn reset_brings_back_one_command_or_all(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    let shipped = first_keys(cx, "FormatSql", Area::SqlEditor);
    write_keymap(
        cx,
        "version = 1\n[sql-editor]\nFormatSql = [\"ctrl-alt-p\"]\nRunAll = [\"ctrl-alt-q\"]\nJoinLines = []\n",
    );
    let settings = settings(cx, window);
    let page = page(cx, &settings);
    assert_eq!(first_keys(cx, "FormatSql", Area::SqlEditor), "Ctrl+Alt+P");
    page.update(cx, |p, cx| p.reset("FormatSql", Area::SqlEditor, cx));
    assert_eq!(page.read_with(cx, |p, _| p.changed()), 1);
    save(cx, window, &settings);
    assert_eq!(first_keys(cx, "FormatSql", Area::SqlEditor), shipped);
    assert_eq!(first_keys(cx, "RunAll", Area::SqlEditor), "Ctrl+Alt+Q");
    page.update(cx, |p, cx| p.reset_all(cx));
    assert_eq!(page.read_with(cx, |p, _| p.changed()), 2);
    save(cx, window, &settings);
    assert_ne!(first_keys(cx, "RunAll", Area::SqlEditor), "Ctrl+Alt+Q");
    let text = std::fs::read_to_string(keymap_file(cx)).unwrap();
    assert!(!text.contains("RunAll"), "{text}");
    assert!(!text.contains("JoinLines"), "{text}");
    assert_ne!(first_keys(cx, "JoinLines", Area::SqlEditor), "");
}

#[gpui_kit::test]
fn what_the_file_has_wrong_is_listed_with_the_reason(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    write_keymap(cx, "version = 1\n[sql-editor]\nRunStatment = [\"f5\"]\n");
    let settings = settings(cx, window);
    let page = page(cx, &settings);
    let lines = lines(cx, &page);
    let problems: Vec<&String> = lines.iter().filter(|l| l.starts_with("! ")).collect();
    assert_eq!(problems.len(), 1, "{lines:#?}");
    assert!(problems[0].contains("RunStatment: "), "{problems:?}");
}

#[gpui_kit::test]
fn edits_made_in_the_file_meanwhile_are_not_lost(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    let settings = settings(cx, window);
    let page = page(cx, &settings);
    write_keymap(
        cx,
        "version = 1\n[sql-editor]\nFormatSql = [\"ctrl-alt-p\"]\n",
    );
    page.update(cx, |p, cx| p.choose_preset(Preset::VsCode, cx));
    save(cx, window, &settings);
    assert_eq!(first_keys(cx, "FormatSql", Area::SqlEditor), "Ctrl+Alt+P");
    let text = std::fs::read_to_string(keymap_file(cx)).unwrap();
    assert!(
        text.contains("vs-code") || text.contains("vscode"),
        "{text}"
    );
    assert!(text.contains("ctrl-alt-p"), "{text}");
}

#[gpui_kit::test]
fn a_failed_save_says_why_and_keeps_the_draft(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    cx.update_window(window, |_, w, cx| crate::keymap_page::open_keymap(w, cx))
        .unwrap();
    let settings = settings(cx, window);
    let page = page(cx, &settings);
    page.update(cx, |p, cx| p.choose_preset(Preset::VsCode, cx));
    let old = first_keys(cx, "FormatSql", Area::SqlEditor);
    write_keymap(cx, "version = 1\n[sql-editor\n");
    save(cx, window, &settings);
    assert!(dialog_open(cx, window), "Settings stay open");
    let said = cx.update(crate::notify::said_for_test).join("\n");
    assert!(said.contains("keymap.toml cannot be read"), "{said}");
    page.read_with(cx, |p, _| {
        assert_eq!(p.changed(), 1);
        assert_eq!(p.draft().preset, Preset::VsCode);
    });
    assert_eq!(first_keys(cx, "FormatSql", Area::SqlEditor), old);
    let text = std::fs::read_to_string(keymap_file(cx)).unwrap();
    assert_eq!(text, "version = 1\n[sql-editor\n");
}

struct Editing {
    window: AnyWindowHandle,
    settings: Entity<SettingsView>,
    page: Entity<KeymapPage>,
    q: Entity<QueryTab>,
}

/// Settings on the Keymap page, in a window with a console.
fn editing(cx: &mut TestAppContext, file: &str) -> Editing {
    let (window, _ws, q) = fake_main_window(cx);
    if !file.is_empty() {
        write_keymap(cx, &format!("version = 1\n{file}\n"));
    }
    let settings = cx
        .update_window(window, |_, w, cx| crate::keymap_page::open_keymap(w, cx))
        .unwrap();
    let page = page(cx, &settings);
    draw(cx, window);
    Editing {
        window,
        settings,
        page,
        q,
    }
}

impl Editing {
    fn edit(&self, cx: &mut TestAppContext, command: &str, area: Area) -> Entity<ShortcutBox> {
        let opened = cx
            .update_window(self.window, |_, w, cx| {
                self.page.update(cx, |p, cx| p.edit(command, area, w, cx))
            })
            .unwrap();
        draw(cx, self.window);
        opened.expect("the command can be changed")
    }

    /// Listens and presses, up to the moment the keys are taken as they are.
    fn record(&self, cx: &mut TestAppContext, b: &Entity<ShortcutBox>, keys: &str) {
        self.choose(cx, b, "Add shortcut");
        cx.simulate_keystrokes(self.window, keys);
        self.pause(cx);
    }

    fn pause(&self, cx: &mut TestAppContext) {
        cx.executor().advance_clock(PAUSE);
        cx.run_until_parked();
        draw(cx, self.window);
    }

    fn choose(&self, cx: &mut TestAppContext, b: &Entity<ShortcutBox>, label: &str) {
        let all = choices(cx, b);
        let ix = all.iter().position(|c| c == label);
        let ix = ix.unwrap_or_else(|| panic!("{label} is not among {all:?}"));
        cx.update_window(self.window, |_, w, cx| {
            b.update(cx, |b, cx| b.choose(ix, w, cx))
        })
        .unwrap();
        cx.run_until_parked();
        draw(cx, self.window);
    }

    fn save(&self, cx: &mut TestAppContext) {
        save(cx, self.window, &self.settings);
        cx.update_window(self.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
        cx.run_until_parked();
        draw(cx, self.window);
    }

    fn keys(&self, cx: &mut TestAppContext, command: &str, area: Area) -> Vec<String> {
        self.page.read_with(cx, |p, _| {
            let keys = &p.table().row(command, area).unwrap().keys;
            keys.iter().map(ToString::to_string).collect()
        })
    }
}

/// A question with Cancel and OK, and how often each was chosen.
fn question(cx: &mut TestAppContext, window: AnyWindowHandle) -> Rc<Cell<(u32, u32)>> {
    let chosen = Rc::new(Cell::new((0, 0)));
    let (ok, cancel) = (chosen.clone(), chosen.clone());
    cx.update_window(window, |_, w, cx| {
        w.open_alert_dialog(cx, move |alert, _, _| {
            let (ok, cancel) = (ok.clone(), cancel.clone());
            alert
                .title("Delete it?")
                .show_cancel(true)
                .on_ok(move |_, _, _| {
                    ok.set((ok.get().0 + 1, ok.get().1));
                    true
                })
                .on_cancel(move |_, _, _| {
                    cancel.set((cancel.get().0, cancel.get().1 + 1));
                    true
                })
        })
    })
    .unwrap();
    cx.run_until_parked();
    draw(cx, window);
    chosen
}

#[gpui_kit::test]
fn enter_in_a_question_presses_the_button_that_has_the_focus(cx: &mut TestAppContext) {
    let (window, _ws, _q) = fake_main_window(cx);
    // Cancel has the focus when it opens.
    let chosen = question(cx, window);
    tap(cx, window, "enter");
    assert_eq!(chosen.get(), (0, 1));
    assert!(!dialog_open(cx, window));

    let chosen = question(cx, window);
    tap(cx, window, "tab enter");
    assert_eq!(chosen.get(), (1, 0));
    assert!(!dialog_open(cx, window));

    let chosen = question(cx, window);
    tap(cx, window, "escape");
    assert_eq!(chosen.get(), (0, 1));
}

/// Presses keys and lets them go, as a button needs it.
pub(crate) fn tap(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &str) {
    let os = cx.read(|cx| cx.platform_info().os);
    for key in keys.split(' ') {
        cx.simulate_keystrokes(window, key);
        let keystroke = Keystroke::parse_with_os(key, os).unwrap();
        cx.update_window(window, |_, w, cx| {
            w.dispatch_event(KeyUpEvent { keystroke }.to_platform_input(), cx);
        })
        .unwrap();
        draw(cx, window);
    }
}

/// Answers a question with its second button: the first, Cancel, has the focus.
pub(crate) fn say_yes(cx: &mut TestAppContext, window: AnyWindowHandle) {
    draw(cx, window);
    tap(cx, window, "tab enter");
    cx.run_until_parked();
}

fn choices(cx: &mut TestAppContext, b: &Entity<ShortcutBox>) -> Vec<String> {
    b.read_with(cx, |b, cx| {
        b.choices(cx).into_iter().map(|(label, _)| label).collect()
    })
}

fn notes(cx: &mut TestAppContext, b: &Entity<ShortcutBox>) -> String {
    b.read_with(cx, |b, cx| b.notes(cx).join("\n"))
}

const MAIN: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

#[gpui_kit::test]
fn a_new_shortcut_works_without_a_restart(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let b = e.edit(cx, "JoinLines", Area::SqlEditor);
    e.record(cx, &b, "ctrl-alt-p");
    e.choose(cx, &b, "Use Ctrl+Alt+P");
    assert!(
        e.keys(cx, "JoinLines", Area::SqlEditor)
            .contains(&"Ctrl+Alt+P".to_owned())
    );
    e.save(cx);
    focus_editor(cx, e.window, &e.q);
    assert_eq!(ran(cx, e.window, "ctrl-alt-p"), ["JoinLines"]);
}

#[gpui_kit::test]
fn listening_takes_every_key(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let b = e.edit(cx, "JoinLines", Area::SqlEditor);
    let recorded = |cx: &mut TestAppContext| b.read_with(cx, |b, _| b.recorded_for_test());
    // Keys that would close, accept or quit are only recorded.
    for (keys, text) in [
        ("secondary-w", format!("{MAIN}+W")),
        ("secondary-q", format!("{MAIN}+Q")),
        ("secondary-,", format!("{MAIN}+,")),
        ("escape", "Esc".to_owned()),
        ("enter", "Enter".to_owned()),
        ("tab", "Tab".to_owned()),
    ] {
        e.record(cx, &b, keys);
        assert_eq!(recorded(cx), Some(text), "{keys}");
        assert!(dialog_open(cx, e.window));
        e.choose(cx, &b, "Cancel");
    }
    // Two steps are complete at once, one after a pause.
    e.choose(cx, &b, "Add shortcut");
    cx.simulate_keystrokes(e.window, "ctrl-k");
    assert_eq!(recorded(cx), None);
    cx.simulate_keystrokes(e.window, "ctrl-y");
    assert_eq!(recorded(cx).as_deref(), Some("Ctrl+K Ctrl+Y"));
    draw(cx, e.window);
    // Enter accepts.
    tap(cx, e.window, "enter");
    assert_eq!(recorded(cx), None);
    assert!(
        e.keys(cx, "JoinLines", Area::SqlEditor)
            .contains(&"Ctrl+K Ctrl+Y".to_owned())
    );
    // Escape cancels what was recorded, and only then closes the box.
    e.record(cx, &b, "ctrl-alt-p");
    cx.simulate_keystrokes(e.window, "escape");
    draw(cx, e.window);
    assert_eq!(recorded(cx), None);
    assert_eq!(choices(cx, &b), ["Add shortcut"]);
    assert!(
        !e.keys(cx, "JoinLines", Area::SqlEditor)
            .contains(&"Ctrl+Alt+P".to_owned())
    );
    // Shift twice is a shortcut, one modifier alone is not.
    e.choose(cx, &b, "Add shortcut");
    tap_shift(cx, e.window);
    e.pause(cx);
    assert_eq!(choices(cx, &b), ["Cancel"], "it still listens");
    tap_shift(cx, e.window);
    tap_shift(cx, e.window);
    assert_eq!(recorded(cx).as_deref(), Some("Shift Shift"));
}

/// A key that is held down repeats; that is not a second step.
#[gpui_kit::test]
fn a_held_key_is_one_step(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let b = e.edit(cx, "JoinLines", Area::SqlEditor);
    e.record(cx, &b, "ctrl-alt-p ctrl-alt-p ctrl-alt-p");
    let recorded = b.read_with(cx, |b, _| b.recorded_for_test());
    assert_eq!(recorded.as_deref(), Some("Ctrl+Alt+P"));
}

#[gpui_kit::test]
fn closing_the_page_while_listening_gives_the_keys_back(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let b = e.edit(cx, "JoinLines", Area::SqlEditor);
    e.choose(cx, &b, "Add shortcut");
    let (window, q) = (e.window, e.q.clone());
    drop((b, e));
    cx.update_window(window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    cx.run_until_parked();
    draw(cx, window);
    focus_editor(cx, window, &q);
    assert_eq!(ran(cx, window, "secondary-d"), ["DuplicateLine"]);
}

#[gpui_kit::test]
fn a_taken_key_offers_two_ways_and_saves_neither_twice(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let b = e.edit(cx, "JoinLines", Area::SqlEditor);
    e.record(cx, &b, "secondary-d");
    let what = format!("{MAIN}+D is Duplicate line in SQL editor.");
    assert!(notes(cx, &b).contains(&what), "{}", notes(cx, &b));
    assert_eq!(
        choices(cx, &b),
        ["Choose other keys", "Take it from Duplicate line", "Cancel"]
    );
    e.choose(cx, &b, "Take it from Duplicate line");
    let d = format!("{MAIN}+D");
    assert!(e.keys(cx, "JoinLines", Area::SqlEditor).contains(&d));
    assert!(!e.keys(cx, "DuplicateLine", Area::SqlEditor).contains(&d));
    let clash = e.page.read_with(cx, |p, _| p.table().conflicts().len());
    assert_eq!(clash, 0);
    e.save(cx);
    focus_editor(cx, e.window, &e.q);
    assert_eq!(ran(cx, e.window, "secondary-d"), ["JoinLines"]);
}

#[gpui_kit::test]
fn a_key_used_further_in_is_a_note_that_can_be_solved(cx: &mut TestAppContext) {
    let e = editing(cx, "[sql-editor]\nJoinLines = [\"ctrl-alt-p\"]");
    let b = e.edit(cx, "NewQueryTab", Area::MainWindow);
    e.record(cx, &b, "ctrl-alt-p");
    let what = "SQL editor: Ctrl+Alt+P is Join lines there.";
    assert!(notes(cx, &b).contains(what), "{}", notes(cx, &b));
    let all = [
        "Use Ctrl+Alt+P",
        "Also remove it from Join lines",
        "Choose other keys",
        "Cancel",
    ];
    assert_eq!(choices(cx, &b), all);
    // Both may stay: the editor's comes first.
    e.choose(cx, &b, "Use Ctrl+Alt+P");
    let has = |cx: &mut TestAppContext, command: &str, area: Area| {
        e.keys(cx, command, area).contains(&"Ctrl+Alt+P".to_owned())
    };
    assert!(has(cx, "NewQueryTab", Area::MainWindow));
    assert!(has(cx, "JoinLines", Area::SqlEditor));
    let p = Keys::parse("ctrl-alt-p", Os::current()).unwrap();
    b.update(cx, |b, cx| b.remove(&p, cx));
    e.record(cx, &b, "ctrl-alt-p");
    e.choose(cx, &b, "Also remove it from Join lines");
    assert!(has(cx, "NewQueryTab", Area::MainWindow));
    assert!(!has(cx, "JoinLines", Area::SqlEditor));
}

#[gpui_kit::test]
fn a_key_taken_from_further_out_is_a_note_and_marked_in_the_list(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let b = e.edit(cx, "MoveToLineStart", Area::Text);
    e.record(cx, &b, "secondary-enter");
    let what =
        format!("SQL editor: {MAIN}+Enter is Run statement. Here this command takes its place.");
    assert!(notes(cx, &b).contains(&what), "{}", notes(cx, &b));
    e.choose(cx, &b, &format!("Use {MAIN}+Enter"));
    let lines = lines(cx, &e.page);
    let line = lines.iter().find(|l| l.starts_with("Run the statement"));
    let there = format!("Typing in any text field: {MAIN}+Enter is Move to line start there.");
    assert!(line.unwrap().contains(&there), "{line:?}");
    // No shipped shortcut is marked.
    e.page.update(cx, |p, cx| p.reset_all(cx));
    let lines = self::lines(cx, &e.page);
    assert!(!lines.iter().any(|l| l.contains(" there.")), "{lines:#?}");
}

#[gpui_kit::test]
fn two_own_shortcuts_on_one_key_are_settled_on_the_page(cx: &mut TestAppContext) {
    let file = "[sql-editor]\nFormatSql = [\"f9\"]\nJoinLines = [\"f8\", \"f9\"]";
    let e = editing(cx, file);
    let marked = |cx: &mut TestAppContext| {
        let lines = lines(cx, &e.page);
        lines.iter().filter(|l| l.contains("[conflict]")).count()
    };
    assert_eq!(marked(cx), 2, "both are marked");
    let b = e.edit(cx, "FormatSql", Area::SqlEditor);
    assert!(notes(cx, &b).contains("F9 is also set for Join lines."));
    assert_eq!(
        choices(cx, &b),
        ["Add shortcut", "Remove F9 from Join lines"]
    );
    let b = e.edit(cx, "JoinLines", Area::SqlEditor);
    assert!(notes(cx, &b).contains("F9 is Format sql in SQL editor."));
    assert_eq!(
        choices(cx, &b),
        [
            "Add shortcut",
            "Take it from Format sql",
            "Remove F9 from Join lines"
        ]
    );
    e.choose(cx, &b, "Take it from Format sql");
    assert_eq!(e.keys(cx, "JoinLines", Area::SqlEditor), ["F8", "F9"]);
    assert_eq!(
        e.keys(cx, "FormatSql", Area::SqlEditor),
        Vec::<String>::new()
    );
    assert_eq!(marked(cx), 0);
    assert_eq!(choices(cx, &b), ["Add shortcut"]);
}

#[gpui_kit::test]
fn a_file_damaged_by_hand_keeps_the_shortcuts_in_use(cx: &mut TestAppContext) {
    let e = editing(cx, "[sql-editor]\nJoinLines = [\"ctrl-alt-p\"]");
    let window = e.window;
    e.save(cx);
    write_keymap(cx, "version = 1\n[sql-editor\nJoinLines = [\"f7\"]\n");
    let settings = cx
        .update_window(window, |_, w, cx| crate::keymap_page::open_keymap(w, cx))
        .unwrap();
    cx.run_until_parked();
    let said = cx.update(crate::notify::said_for_test).join("\n");
    assert!(said.contains("kept as keymap.toml.corrupt-"), "{said}");
    assert_eq!(first_keys(cx, "JoinLines", Area::SqlEditor), "Ctrl+Alt+P");
    // Saving writes them down again.
    let page = page(cx, &settings);
    assert_eq!(page.read_with(cx, |p, _| p.changed()), 1);
    save(cx, window, &settings);
    let text = std::fs::read_to_string(keymap_file(cx)).unwrap();
    assert!(
        text.contains("ctrl-alt-p") || text.contains("secondary-alt-p"),
        "{text}"
    );
}

#[gpui_kit::test]
fn another_page_ends_the_listening(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    cx.update_window(e.window, |_, w, cx| {
        e.page.update(cx, |p, cx| p.search_by_keys(w, cx))
    })
    .unwrap();
    e.settings.update(cx, |s, cx| {
        s.show_page_for_test(crate::settings_view::Page::Advanced, cx)
    });
    draw(cx, e.window);
    cx.simulate_keystrokes(e.window, "ctrl-alt-p");
    e.pause(cx);
    let all = lines(cx, &e.page).len();
    assert!(all > 100, "nothing was searched for: {all}");
}

#[gpui_kit::test]
fn the_last_key_of_undo_is_not_taken_without_asking(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    for command in ["Undo", "Redo", "Cut", "Copy", "Paste", "SelectAll"] {
        // One key left, so that it is the last one.
        let row = cx.update(|cx| keymap::table(cx).row(command, Area::Text).unwrap().clone());
        let title = row.command.places[0].1;
        let last = row.keys[0].clone();
        let b = e.edit(cx, command, Area::Text);
        for keys in &row.keys[1..] {
            b.update(cx, |b, cx| b.remove(keys, cx));
        }
        let key = last.to_string();
        // Removing it, and taking it for another command, both ask.
        b.update(cx, |b, cx| b.remove(&last, cx));
        assert_eq!(e.keys(cx, command, Area::Text).join(" "), key, "{command}");
        assert!(notes(cx, &b).contains(&format!("{title} would have no shortcut")));
        e.choose(cx, &b, "Keep it");

        let b = e.edit(cx, "NewQueryTab", Area::MainWindow);
        e.record(cx, &b, &last.gpui());
        e.choose(cx, &b, &format!("Also remove it from {title}"));
        assert_eq!(e.keys(cx, command, Area::Text).join(" "), key, "{command}");
        assert!(notes(cx, &b).contains(&format!("{title} would have no shortcut")));
        e.choose(cx, &b, "Go on");
        assert_eq!(e.keys(cx, command, Area::Text), Vec::<String>::new());
        assert!(e.keys(cx, "NewQueryTab", Area::MainWindow).contains(&key));
        e.page.update(cx, |p, cx| p.reset_all(cx));
    }
}

#[gpui_kit::test]
fn keys_that_type_are_refused_in_the_editor_with_the_reason(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let b = e.edit(cx, "JoinLines", Area::SqlEditor);
    e.record(cx, &b, "x");
    assert!(
        notes(cx, &b).contains("X types a character here"),
        "{}",
        notes(cx, &b)
    );
    assert_eq!(choices(cx, &b), ["Choose other keys", "Cancel"]);
}

#[gpui_kit::test]
fn a_first_step_that_has_to_wait_gets_a_note(cx: &mut TestAppContext) {
    let e = editing(cx, "[sql-editor]\nFormatSql = [\"ctrl-alt-p ctrl-alt-f\"]");
    let b = e.edit(cx, "JoinLines", Area::SqlEditor);
    e.record(cx, &b, "ctrl-alt-p");
    let what = "Ctrl+Alt+P waits a moment, because Ctrl+Alt+P Ctrl+Alt+F starts with it.";
    assert!(notes(cx, &b).contains(what), "{}", notes(cx, &b));
    assert_eq!(choices(cx, &b)[0], "Use Ctrl+Alt+P");
}

#[gpui_kit::test]
fn press_keys_lists_what_they_run_innermost_first(cx: &mut TestAppContext) {
    let e = editing(
        cx,
        "[main-window]\nNewQueryTab = [\"ctrl-alt-p\"]\n[sql-editor]\nJoinLines = [\"ctrl-alt-p\"]",
    );
    cx.update_window(e.window, |_, w, cx| {
        e.page.update(cx, |p, cx| p.search_by_keys(w, cx))
    })
    .unwrap();
    cx.simulate_keystrokes(e.window, "ctrl-alt-p");
    e.pause(cx);
    let found = lines(cx, &e.page);
    assert_eq!(found.len(), 4, "{found:?}");
    assert_eq!(
        (found[0].as_str(), found[2].as_str()),
        ("# SQL editor", "# Main window")
    );
    assert!(found[1].starts_with("Join"), "{found:?}");
    e.page.update(cx, |p, cx| p.clear_keys(cx));
    assert!(lines(cx, &e.page).len() > 100);
}

#[gpui_kit::test]
fn a_key_the_system_takes_gets_a_note(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let b = e.edit(cx, "NewQueryTab", Area::MainWindow);
    let keys = if cfg!(target_os = "macos") {
        "cmd-space"
    } else {
        "alt-f4"
    };
    e.record(cx, &b, keys);
    assert!(notes(cx, &b).contains("may take"), "{}", notes(cx, &b));
}

#[gpui_kit::test]
fn settings_open_without_any_shortcut(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let row = cx.update(|cx| {
        let row = keymap::table(cx).row("OpenSettings", Area::Everywhere);
        row.unwrap().clone()
    });
    let b = e.edit(cx, "OpenSettings", Area::Everywhere);
    for keys in &row.keys {
        b.update(cx, |b, cx| b.remove(keys, cx));
    }
    e.save(cx);
    focus_editor(cx, e.window, &e.q);
    assert_eq!(ran(cx, e.window, &row.keys[0].gpui()), Vec::<String>::new());
    assert!(!dialog_open(cx, e.window));
    let menus = cx.update(|cx| cx.get_menus()).unwrap();
    let listed = menus.iter().flat_map(|m| &m.items).any(|i| {
        matches!(i, gpui_kit::OwnedMenuItem::Action { action, .. }
            if action.name() == "saveslot::OpenSettings")
    });
    assert!(listed);
    // What the menu and the title bar's button send.
    cx.update_window(e.window, |_, w, cx| {
        w.dispatch_action(Box::new(crate::actions::OpenSettings), cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert!(dialog_open(cx, e.window));
}

/// Without a mouse: choose DataGrip, open the first command, close it, and save.
#[gpui_kit::test]
fn the_page_works_by_keyboard(cx: &mut TestAppContext) {
    let e = editing(cx, "");
    let press = |cx: &mut TestAppContext, keys: &str| tap(cx, e.window, keys);
    let mut tabs = 0;
    let in_list = |cx: &mut TestAppContext| {
        cx.update_window(e.window, |_, w, cx| e.page.read(cx).list_focused(w))
            .unwrap()
    };
    while !in_list(cx) {
        press(cx, "tab");
        tabs += 1;
        assert!(tabs < 60, "Tab never reaches the list");
    }
    // Back over Changed only, Press keys, the search and VS Code.
    press(
        cx,
        "shift-tab shift-tab shift-tab shift-tab shift-tab enter",
    );
    let preset = e.page.read_with(cx, |p, _| p.draft().preset);
    assert_eq!(preset, Preset::DataGrip);
    press(cx, "tab tab tab tab tab");
    assert!(in_list(cx));
    let chosen = |cx: &mut TestAppContext| e.page.read_with(cx, |p, _| p.chosen_for_test());
    let first = chosen(cx);
    press(cx, "down");
    let (command, area) = chosen(cx).unwrap();
    assert_ne!(first, Some((command, area)));
    // Enter opens the box, starts to listen, and accepts.
    press(cx, "enter");
    press(cx, "enter");
    press(cx, "ctrl-alt-p");
    e.pause(cx);
    press(cx, "enter");
    let keys = e.keys(cx, command, area);
    assert!(
        keys.contains(&"Ctrl+Alt+P".to_owned()),
        "{command}: {keys:?}"
    );
    press(cx, "escape");
    assert!(dialog_open(cx, e.window), "only the box closes");
    let in_use = |cx: &mut TestAppContext| cx.update(|cx| keymap::file(cx).preset);
    assert!(in_list(cx), "the focus is back in the list");
    while in_use(cx) != Preset::DataGrip {
        press(cx, "tab");
        tabs += 1;
        assert!(tabs < 90, "Tab never reaches Save");
        if cx
            .update_window(e.window, |_, w, cx| {
                e.settings.read(cx).save_focused_for_test(w)
            })
            .unwrap()
        {
            press(cx, "enter");
        }
    }
}
