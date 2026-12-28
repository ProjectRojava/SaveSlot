//! Importing connections of other tools: the preview, what the user chooses in it, and the report.
//! The files are made up and in temporary folders.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::base::test_support::{snapshots, texts};
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, App, AppContext as _, ElementId, Entity, TestAppContext, Window};
use saveslot_core::{ConnectionProfile, TlsMode};
use saveslot_store::ForeignRoots;
use serde_json::{Value, json};

use crate::app_view::AppView;
use crate::connection_manager::ConnectionManager;
use crate::import_connections_dialog::ImportConnectionsDialog;
use crate::ui_tests::{labels_sharing_an_id, open, setup};

struct Import {
    window: AnyWindowHandle,
    view: Entity<AppView>,
    manager: Entity<ConnectionManager>,
    store: saveslot_store::Store,
    home: tempfile::TempDir,
}

/// A connection in DBeaver's file.
fn connection(name: &str, host: &str, more: Value) -> Value {
    let mut configuration = json!({ "host": host, "database": "d" });
    for (key, value) in more.as_object().unwrap() {
        configuration[key] = value.clone();
    }
    json!({ "name": name, "driver": "postgres-jdbc", "configuration": configuration })
}

fn file(connections: &[Value]) -> String {
    let all: serde_json::Map<_, _> = connections
        .iter()
        .enumerate()
        .map(|(i, c)| (i.to_string(), c.clone()))
        .collect();
    json!({ "connections": all }).to_string()
}

fn user(name: &str) -> Value {
    json!({ "user": name })
}

fn tunnel() -> Value {
    json!({ "user": "u", "handlers": { "ssh_tunnel": { "enabled": true, "properties": {} } } })
}

fn own(name: &str, host: &str, user: &str) -> ConnectionProfile {
    let mut p = ConnectionProfile::new(name);
    p.host = host.into();
    p.database = "d".into();
    p.user = user.into();
    p
}

/// The app with the user's connections `own` and a home where DBeaver has `found`.
fn app(cx: &mut TestAppContext, own: &[ConnectionProfile], found: &[Value]) -> Import {
    let store = setup(cx);
    store.save_connections(own, &[]).unwrap();
    let (window, view) = open(cx);
    let import = Import {
        window,
        manager: view.read_with(cx, |v, _| v.connections.clone()),
        view,
        store,
        home: tempfile::tempdir().unwrap(),
    };
    if !found.is_empty() {
        import.add_project("General", &file(found));
    }
    import
}

/// The same with the dialog open and its first list shown.
fn preview(cx: &mut TestAppContext, own: &[ConnectionProfile], found: &[Value]) -> Import {
    let import = app(cx, own, found);
    import.open(cx);
    import
}

impl Import {
    fn add_project(&self, name: &str, text: &str) {
        let folder = self.home.path().join("data/DBeaverData/workspace6");
        let folder = folder.join(name).join(".dbeaver");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("data-sources.json"), text).unwrap();
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.home.path().join(name);
        fs::write(&path, text).unwrap();
        path
    }

    fn roots(&self) -> ForeignRoots {
        ForeignRoots {
            home: self.home.path().into(),
            config: self.home.path().join("config"),
            data: self.home.path().join("data"),
        }
    }

    fn open(&self, cx: &mut TestAppContext) {
        let roots = self.roots();
        self.with(cx, |w, cx| {
            self.manager
                .update(cx, |m, cx| m.open_import_from(Some(roots), w, cx))
        });
    }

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

    /// Types into the field `id`.
    fn type_in(&self, cx: &mut TestAppContext, id: impl Into<ElementId>, text: &str) {
        self.click(cx, id);
        self.with(cx, |w, cx| w.input(text, cx));
    }

    /// Every text on screen, and what a screen reader says.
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
    fn sees(&self, cx: &mut TestAppContext, text: &str) {
        let shown = self.shown(cx);
        assert!(
            shown.iter().any(|t| t.contains(text)),
            "{text:?} in {shown:#?}"
        );
    }

    #[track_caller]
    fn sees_not(&self, cx: &mut TestAppContext, text: &str) {
        let shown = self.shown(cx);
        assert!(
            !shown.iter().any(|t| t.contains(text)),
            "{text:?} in {shown:#?}"
        );
    }

    fn choose(&self, cx: &mut TestAppContext, path: &Path) {
        self.click(cx, "import-connections-file");
        let path = path.to_owned();
        cx.simulate_path_prompt_response(move |options| {
            assert!(options.files && !options.directories);
            Some(vec![path])
        });
        self.with(cx, |_, _| ());
    }

    fn dialog(&self, cx: &mut TestAppContext) -> Entity<ImportConnectionsDialog> {
        self.manager
            .read_with(cx, |m, _| m.importing_for_test())
            .unwrap()
    }

    /// The place the choice shows.
    fn place(&self, cx: &mut TestAppContext) -> Option<String> {
        let dialog = self.dialog(cx);
        dialog.read_with(cx, |d, cx| d.place_for_test(cx))
    }

    fn is_open(&self, cx: &mut TestAppContext) -> bool {
        self.with(cx, |w, cx| w.has_active_dialog(cx))
    }

    /// The saved connections as `name user`.
    fn saved(&self) -> Vec<String> {
        let saved = self.store.load_connections().profiles;
        saved
            .iter()
            .map(|p| format!("{} {}", p.name, p.user))
            .collect()
    }

    fn open_folder(&self, cx: &mut TestAppContext) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(".saveslot")).unwrap();
        let id = "6f2c1a10-0000-4000-8000-000000000002".parse().unwrap();
        let text = saveslot_core::workspace::WorkspaceDoc::new(id).to_text();
        fs::write(dir.path().join(".saveslot/workspace.toml"), text).unwrap();
        let path = dir.path().to_path_buf();
        self.with(cx, |w, cx| {
            self.view.update(cx, |v, cx| v.open_folder(path, w, cx))
        });
        dir
    }
}

const GO: &str = "import-connections-go";

fn tick(row: usize) -> ElementId {
    ("import-connections-tick", row).into()
}

fn user_of(row: usize) -> ElementId {
    ("import-connections-user", row).into()
}

#[gpui_kit::test]
fn import_lists_what_was_found(cx: &mut TestAppContext) {
    let mut other = connection("Warehouse", "w", json!({}));
    other["driver"] = json!("oracle_thin");
    let i = preview(
        cx,
        &[own("Mine", "c", "u")],
        &[
            connection("A shop", "a", json!({ "user": "u", "type": "prod" })),
            connection("Billing", "b", tunnel()),
            connection("Copy", "c", user("u")),
            other,
        ],
    );
    for text in [
        "A shop",
        "a:5432/d",
        "Production",
        "Uses an SSH tunnel, which SaveSlot does not have. Without it, this may reach a different database.",
        "You already have it as \"Mine\"",
        "SaveSlot does not support Oracle",
        "Passwords are not imported. SaveSlot asks when you connect.",
        "Import 1 connection",
        "User for Billing",
    ] {
        i.sees(cx, text);
    }
    assert_eq!(i.place(cx).as_deref(), Some("DBeaver · General"));
    i.click(cx, tick(1));
    i.sees(cx, "Import 2 connections");
}

#[gpui_kit::test]
fn a_proxy_is_shown_with_the_address(cx: &mut TestAppContext) {
    let proxy = json!({ "user": "u", "handlers": { "socks_proxy": { "enabled": true,
        "properties": { "socks-host": "elsewhere", "socks-port": "1081" } } } });
    let import = preview(cx, &[], &[connection("a", "h", proxy)]);
    import.sees(cx, "through the SOCKS5 proxy elsewhere:1081");
}

#[gpui_kit::test]
fn a_missing_user_is_typed_once_for_all(cx: &mut TestAppContext) {
    let i = preview(
        cx,
        &[],
        &[
            connection("A", "a", json!({})),
            connection("B", "b", user("known")),
            connection("C", "c", json!({})),
            connection("D", "d", json!({})),
        ],
    );
    i.click(cx, tick(3));
    i.sees(cx, "2 connections need a user");
    // The button is off, so nothing happens.
    i.click(cx, GO);
    assert!(i.saved().is_empty());
    i.type_in(cx, "import-connections-user-for-all", "app");
    i.click(cx, "import-connections-use-for-all");
    i.sees_not(cx, "need a user");
    i.click(cx, GO);
    assert_eq!(i.saved(), ["A app", "B known", "C app"]);
    assert!(!i.is_open(cx));
}

#[gpui_kit::test]
fn the_button_says_why_it_is_off(cx: &mut TestAppContext) {
    let i = preview(cx, &[], &[connection("A", "a", json!({}))]);
    i.sees(cx, "1 connection needs a user");
    i.click(cx, tick(0));
    i.sees(cx, "Tick the connections to import");
    i.click(cx, GO);
    assert!(i.is_open(cx));
}

#[gpui_kit::test]
fn a_row_becomes_a_duplicate_while_the_user_is_typed(cx: &mut TestAppContext) {
    let i = preview(
        cx,
        &[own("Mine", "a", "app")],
        &[connection("A", "a", json!({}))],
    );
    i.type_in(cx, user_of(0), "app");
    i.sees(cx, "You already have it as \"Mine\"");
    i.with(cx, |w, cx| w.input("2", cx));
    i.sees_not(cx, "You already have it");
    i.click(cx, GO);
    assert_eq!(i.saved(), ["A app2", "Mine app"]);
}

#[gpui_kit::test]
fn a_row_that_cannot_be_imported_cannot_be_ticked(cx: &mut TestAppContext) {
    let i = preview(
        cx,
        &[own("Mine", "a", "u")],
        &[connection("A", "a", user("u"))],
    );
    i.click(cx, tick(0));
    i.press(cx, "space");
    i.sees(cx, "Tick the connections to import");
    i.click(cx, GO);
    assert_eq!(i.saved(), ["Mine u"]);
}

#[gpui_kit::test]
fn choosing_a_file_replaces_the_list(cx: &mut TestAppContext) {
    let i = preview(cx, &[], &[connection("First", "a", user("u"))]);
    i.sees(cx, "First");
    let good = i.write("other.json", &file(&[connection("Second", "b", user("u"))]));
    i.choose(cx, &good);
    i.sees(cx, "Second");
    i.sees_not(cx, "First");
    // What cannot be read says so and leaves the list.
    for (name, text, says) in [
        (
            "notes.txt",
            "hello",
            "No connections of DBeaver, DataGrip or Beekeeper Studio are in this file.",
        ),
        (
            "credentials-config.json",
            "x",
            "This file holds DBeaver's passwords, so SaveSlot does not open it. Choose data-sources.json in the same folder.",
        ),
        (
            "data-sources.json",
            "\u{1}x",
            "DBeaver encrypted this project, so SaveSlot cannot read it.",
        ),
        ("broken.json", "{", "damaged"),
        (
            "empty.json",
            r#"{"connections":{}}"#,
            "There are no connections in this file.",
        ),
    ] {
        i.choose(cx, &i.write(name, text));
        i.sees(cx, says);
        i.sees(cx, "Second");
        assert_eq!(i.place(cx).as_deref(), Some("DBeaver · other.json"));
    }
    i.click(cx, GO);
    assert_eq!(i.saved(), ["Second u"]);
}

#[gpui_kit::test]
fn another_place_can_be_chosen(cx: &mut TestAppContext) {
    let i = app(cx, &[], &[connection("First", "a", user("u"))]);
    i.add_project("Work", &file(&[connection("Second", "b", user("u"))]));
    i.open(cx);
    i.sees(cx, "First");
    let dialog = i.dialog(cx);
    i.with(cx, |w, cx| {
        dialog.update(cx, |d, cx| d.show_place(1, w, cx))
    });
    assert_eq!(i.place(cx).as_deref(), Some("DBeaver · Work"));
    i.sees(cx, "Second");
}

/// The first file is still being read when the second is chosen. Which one is read first differs
/// from one iteration to the next.
#[gpui_kit::test(iterations = 20)]
fn a_late_file_does_not_replace_a_newer_choice(cx: &mut TestAppContext) {
    let i = app(cx, &[], &[connection("First", "a", user("u"))]);
    i.add_project("Work", &file(&[connection("Second", "b", user("u"))]));
    i.open(cx);
    let dialog = i.dialog(cx);
    i.with(cx, |w, cx| {
        dialog.update(cx, |d, cx| {
            d.show_place(0, w, cx);
            d.show_place(1, w, cx);
        })
    });
    i.sees(cx, "Second");
    i.sees_not(cx, "First");
}

/// The usual places are still being searched, on a slow disk, when the user chooses a file.
#[gpui_kit::test]
fn a_file_chosen_during_the_search_is_shown_and_so_are_the_places(cx: &mut TestAppContext) {
    let i = app(cx, &[], &[connection("First", "a", user("u"))]);
    let path = i.write("other.json", &file(&[connection("Second", "b", user("u"))]));
    let roots = i.roots();
    i.with(cx, |w, cx| {
        i.manager
            .update(cx, |m, cx| m.open_import_from(Some(roots), w, cx));
        let dialog = i.manager.read(cx).importing_for_test().unwrap();
        dialog.update(cx, |d, cx| d.read(path, w, cx));
    });
    i.sees(cx, "Second");
    i.sees_not(cx, "Looking for connections…");
    assert_eq!(i.place(cx).as_deref(), Some("DBeaver · other.json"));
    let dialog = i.dialog(cx);
    i.with(cx, |w, cx| {
        dialog.update(cx, |d, cx| d.show_place(0, w, cx))
    });
    i.sees(cx, "First");
}

/// The list on screen is still that of the place before.
#[gpui_kit::test]
fn nothing_is_imported_while_another_file_is_read(cx: &mut TestAppContext) {
    let i = app(cx, &[], &[connection("First", "a", user("u"))]);
    i.add_project("Work", &file(&[connection("Second", "b", user("u"))]));
    i.open(cx);
    let dialog = i.dialog(cx);
    cx.update_window(i.window, |_, w, cx| {
        dialog.update(cx, |d, cx| d.show_place(1, w, cx));
        w.render_frame(cx);
        w.click(GO, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(i.saved().is_empty());
    i.sees(cx, "Second");
    i.click(cx, GO);
    assert_eq!(i.saved(), ["Second u"]);
}

#[gpui_kit::test]
fn a_long_list_leaves_the_buttons_in_a_small_window(cx: &mut TestAppContext) {
    let many: Vec<Value> = (0..60)
        .map(|n| connection(&format!("C{n}"), &format!("h{n}"), json!({})))
        .collect();
    let i = preview(cx, &[], &many);
    let mut cx = gpui_kit::VisualTestContext::from_window(i.window, cx);
    for height in [509., 420., 900.] {
        let height = gpui_kit::px(height);
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(750.), height));
        cx.run_until_parked();
        for id in ["import-connections-cancel", "import-connections-go"] {
            let button = cx.debug_bounds(id).unwrap();
            assert!(button.bottom() <= height, "{height}: {id} {button:?}");
        }
    }
}

#[gpui_kit::test]
fn the_place_is_offered_only_with_a_workspace(cx: &mut TestAppContext) {
    let i = preview(
        cx,
        &[own("Mine", "a", "u")],
        &[connection("A", "a", user("u"))],
    );
    i.sees_not(cx, "In this workspace");
    i.click(cx, "import-connections-cancel");
    let dir = i.open_folder(cx);
    i.open(cx);
    i.sees(cx, "You already have it as \"Mine\"");
    // The workspace has no such connection.
    i.click(cx, ("import-connections-save-in", 1usize));
    i.sees_not(cx, "You already have it");
    i.click(cx, GO);
    assert_eq!(i.saved(), ["Mine u"]);
    let text = fs::read_to_string(dir.path().join(".saveslot/workspace.toml")).unwrap();
    assert!(text.contains("name = \"A\""), "{text}");
}

#[gpui_kit::test]
fn after_the_import_the_report_names_what_was_left_out(cx: &mut TestAppContext) {
    let mut other = connection("Warehouse", "w", json!({}));
    other["driver"] = json!("oracle_thin");
    let i = preview(
        cx,
        &[],
        &[
            connection(
                "A",
                "a",
                json!({ "user": "u", "bootstrap": { "query": ["SELECT 1"] } }),
            ),
            connection("B", "b", tunnel()),
            connection("C", "c", user("u")),
            other,
        ],
    );
    i.click(cx, GO);
    assert_eq!(i.saved(), ["A u", "C u"]);
    i.sees(cx, "2 connections were imported");
    for text in [
        "Not imported",
        "SaveSlot does not support Oracle",
        "Imported with changes",
        "Start-up SQL was not carried over",
    ] {
        i.sees(cx, text);
    }
    let expected = [
        "A: Start-up SQL was not carried over",
        "B (not imported): Uses an SSH tunnel, which SaveSlot does not have. Without it, this may reach a different database.",
        "Warehouse (not imported): SaveSlot does not support Oracle",
    ];
    i.click(cx, "import-connections-copy");
    let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert_eq!(copied, expected.join("\n"));
    i.click(cx, "import-connections-close");
    assert!(!i.is_open(cx));
}

/// It could reach a different database, so the report says it again.
#[gpui_kit::test]
fn a_tunnel_ticked_anyway_is_in_the_report(cx: &mut TestAppContext) {
    let i = preview(cx, &[], &[connection("B", "b", tunnel())]);
    i.click(cx, tick(0));
    i.click(cx, GO);
    assert_eq!(i.saved(), ["B u"]);
    i.sees(cx, "Imported with changes");
    i.sees(cx, "Uses an SSH tunnel");
}

#[gpui_kit::test]
fn a_failed_write_keeps_the_dialog_open(cx: &mut TestAppContext) {
    let i = preview(cx, &[], &[connection("A", "a", user("u"))]);
    let path = i.store.config_dir.join("connections.toml");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(path.join("x"), "").unwrap();
    i.click(cx, GO);
    assert!(i.is_open(cx));
    i.sees(cx, "Nothing was imported");
    fs::remove_dir_all(&path).unwrap();
    i.click(cx, GO);
    assert_eq!(i.saved(), ["A u"]);
}

#[gpui_kit::test]
fn a_connection_saved_meanwhile_shows_in_the_preview(cx: &mut TestAppContext) {
    let i = preview(cx, &[], &[connection("A", "a", user("u"))]);
    i.with(cx, |_, cx| {
        i.manager
            .update(cx, |m, cx| {
                m.save_profile(own("Mine", "a", "u"), None, true, false, cx)
            })
            .unwrap()
    });
    i.sees(cx, "You already have it as \"Mine\"");
}

#[gpui_kit::test]
fn import_works_with_the_keyboard(cx: &mut TestAppContext) {
    let i = preview(
        cx,
        &[],
        &[
            connection("A", "a", json!({})),
            connection("B", "b", user("u")),
        ],
    );
    // From Choose file… to the first row: its tick and its user.
    i.press(cx, "tab space");
    i.sees(cx, "Import 1 connection");
    i.press(cx, "space tab");
    i.with(cx, |w, cx| w.input("app", cx));
    i.sees(cx, "Import 2 connections");
    // Past the second row, the user for all and Cancel.
    i.press(cx, "tab tab tab tab tab enter");
    assert_eq!(i.saved(), ["A app", "B u"]);
}

#[gpui_kit::test]
fn a_place_is_chosen_with_the_keyboard(cx: &mut TestAppContext) {
    let i = app(cx, &[], &[connection("First", "a", user("u"))]);
    i.add_project("Work", &file(&[connection("Second", "b", user("u"))]));
    i.open(cx);
    i.press(cx, "shift-tab enter down enter");
    i.sees(cx, "Second");
    // The focus is still there.
    i.press(cx, "enter up enter");
    i.sees(cx, "First");
}

#[gpui_kit::test]
fn labels_do_not_share_an_id(cx: &mut TestAppContext) {
    let i = preview(
        cx,
        &[],
        &[
            connection("Same", "a", tunnel()),
            connection("Same", "a", tunnel()),
            connection("B", "b", user("u")),
        ],
    );
    i.sees(cx, "Same");
    assert_eq!(
        i.with(cx, |w, _| labels_sharing_an_id(w)),
        Vec::<String>::new()
    );
    i.click(cx, GO);
    i.sees(cx, "not imported");
    assert_eq!(
        i.with(cx, |w, _| labels_sharing_an_id(w)),
        Vec::<String>::new()
    );
}

#[gpui_kit::test]
fn with_nothing_found_a_file_can_be_chosen(cx: &mut TestAppContext) {
    let i = preview(cx, &[], &[]);
    for text in [
        "No connections of another program were found",
        "DBeaver",
        "data-sources.json",
    ] {
        i.sees(cx, text);
    }
    let path = i.write("x.json", &file(&[connection("A", "a", user("u"))]));
    i.choose(cx, &path);
    i.sees(cx, "a:5432/d");
}

#[gpui_kit::test]
fn an_empty_list_offers_the_import_too(cx: &mut TestAppContext) {
    let i = app(cx, &[], &[]);
    i.with(cx, |w, _| assert!(w.try_find("empty-import").is_some()));
    let i = app(cx, &[own("Mine", "a", "u")], &[]);
    i.with(cx, |w, _| {
        assert!(w.try_find("empty-import").is_none());
        assert!(w.try_find("import-connections").is_some());
    });
}

#[gpui_kit::test]
fn imported_tls_is_kept(cx: &mut TestAppContext) {
    let tls = json!({ "user": "u", "handlers": { "postgre_ssl": {
        "enabled": true, "properties": { "sslMode": "require" } } } });
    let i = preview(cx, &[], &[connection("A", "a", tls)]);
    i.click(cx, GO);
    let saved = i.store.load_connections().profiles;
    assert_eq!(saved.first().map(|p| p.tls.mode), Some(TlsMode::Require));
}
