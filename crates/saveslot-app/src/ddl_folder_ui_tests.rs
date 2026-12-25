//! A folder of DDL files as a data source: opening it, following its files, and what it never
//! does. No server.

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::timing::ActionTag;
use saveslot_core::{ConnectionProfile, DdlSettings, EngineKind};
use saveslot_model::{DatabaseModel, Group, NodeKind, ObjectId, group_node_id};
use saveslot_store::ModelStore;
use tempfile::TempDir;

use crate::app_view::{AppView, Screen};
use crate::connection_form::{ConnectionForm, FormEvent, FormTab};
use crate::connection_manager::ConnectionManager;
use crate::form_model::{DdlForm, FormValues};
use crate::profile_connections::{ModelPhase, ProfileConnections, ProfileEvent};
use crate::state::AppState;
use crate::ui_tests::{Connected, connect_profile, has_label, open, rows, setup, wait_for};

const NAME: &str = "Shop schema";
const T: &str = "CREATE TABLE t (id int PRIMARY KEY);\n";
const V: &str = "CREATE VIEW v AS SELECT id FROM t;\n";
const EMPTY: &str = "No objects in these files";

fn write(root: &Path, name: &str, text: impl AsRef<[u8]>) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn folder_profile(root: &Path, dialect: EngineKind) -> ConnectionProfile {
    let mut settings = DdlSettings {
        path: root.to_owned(),
        schema: None,
        read_first: Vec::new(),
    };
    // MySQL and MariaDB have no schema of their own to fall back on.
    if settings.default_schema(dialect).is_empty() {
        settings.schema = Some("shop".into());
    }
    ConnectionProfile::ddl_folder(NAME, dialect, settings)
}

/// A folder holding `files` (name, text), opened as a data source and read once.
pub(crate) fn open_folder(
    cx: &mut TestAppContext,
    files: &[(&str, &str)],
    dialect: EngineKind,
) -> (Connected, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    let c = connect_profile(cx, folder_profile(dir.path(), dialect), None, |_| {});
    settled(cx, &c.conns);
    (c, dir)
}

/// Waits for the first read, whatever comes of it.
fn settled(cx: &mut TestAppContext, conns: &Entity<ProfileConnections>) {
    wait_for(cx, "the first read", |cx| {
        matches!(phase(cx, conns), ModelPhase::Ready | ModelPhase::Failed(_))
    });
}

fn phase(cx: &mut TestAppContext, conns: &Entity<ProfileConnections>) -> ModelPhase {
    conns.read_with(cx, |c, _| {
        c.models
            .get(&c.primary_database())
            .map(|m| m.phase.clone())
            .unwrap_or_default()
    })
}

fn model(cx: &mut TestAppContext, conns: &Entity<ProfileConnections>) -> Arc<DatabaseModel> {
    conns.read_with(cx, |c, _| {
        c.models[&c.primary_database()]
            .model
            .clone()
            .expect("a model")
    })
}

fn reads(cx: &mut TestAppContext, conns: &Entity<ProfileConnections>) -> usize {
    conns.read_with(cx, |c, _| c.ddl.as_ref().unwrap().reads_for_test())
}

/// Lets the time pass in which changes are taken in.
fn tick(cx: &mut TestAppContext) {
    cx.executor().advance_clock(Duration::from_millis(500));
}

/// Waits for `cond` while the app looks for changed files.
fn follow(cx: &mut TestAppContext, what: &str, mut cond: impl FnMut(&mut TestAppContext) -> bool) {
    wait_for(cx, what, |cx| {
        tick(cx);
        cond(cx)
    });
}

/// Waits until no more changes come in: the system reports what the test wrote before the
/// window opened, too.
fn quiet(cx: &mut TestAppContext, conns: &Entity<ProfileConnections>) {
    let (mut last, mut same) = (reads(cx, conns), 0);
    follow(cx, "the folder to be quiet", |cx| {
        let now = reads(cx, conns);
        same = if now == last { same + 1 } else { 0 };
        last = now;
        same == 25
    });
}

fn refresh(cx: &mut TestAppContext, c: &Connected) {
    c.sidebar.update(cx, |s, cx| s.refresh(cx));
}

/// The texts of the notices from now on.
fn notices(
    cx: &mut TestAppContext,
    conns: &Entity<ProfileConnections>,
) -> Rc<RefCell<Vec<String>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let into = seen.clone();
    cx.update(|cx| {
        cx.subscribe(conns, move |_, ev: &ProfileEvent, _| {
            if let ProfileEvent::Notice { text, .. } = ev {
                into.borrow_mut().push(text.to_string());
            }
        })
        .detach();
    });
    seen
}

fn table_id(schema: &str, name: &str) -> ObjectId {
    ObjectId::path([schema, "table", name, ""])
}

#[gpui_kit::test]
fn a_folder_opens_and_its_tables_are_in_the_explorer(cx: &mut TestAppContext) {
    for dialect in EngineKind::ALL {
        let files = [("tables/t.sql", T), ("views/v.sql", V)];
        let (c, dir) = open_folder(cx, &files, dialect);
        let schema = folder_profile(dir.path(), dialect)
            .ddl
            .unwrap()
            .default_schema(dialect);
        c.sidebar.update(cx, |s, cx| {
            s.toggle(&group_node_id(NAME, &schema, Group::Views), cx)
        });
        let r = rows(cx, &c);
        let database = r.iter().find(|r| r.kind == NodeKind::Database).unwrap();
        assert_eq!(database.label, NAME);
        for label in [schema.as_str(), "t", "v"] {
            assert!(has_label(&r, label), "{dialect:?}: {label}");
        }
        assert!(!has_label(&r, EMPTY));

        // The files are the source: nothing of them is kept in `saveslot.db`.
        let cached = c.conns.read_with(cx, |p, cx| {
            ModelStore::new(cx.global::<AppState>().db.clone())
                .load_database(&p.profile.id.to_string(), NAME)
                .unwrap()
        });
        assert!(cached.is_none());

        // The Info tab counts from the read, not from 1970.
        let m = model(cx, &c.conns);
        let now = crate::profile_connections::unix_now();
        for s in &m.schemas {
            assert!(now - s.introspected_at < 60);
            assert!(s.objects.iter().all(|o| now - o.meta.introspected_at < 60));
        }

        // Later tasks go to the place of an object.
        c.conns.read_with(cx, |p, _| {
            assert_eq!(
                p.place_of(&table_id(&schema, "t"), None),
                Some((dir.path().join("tables/t.sql"), 1))
            );
            assert_eq!(p.unread_count(), 0);
        });
    }
}

#[gpui_kit::test]
fn a_renamed_folder_shows_its_name_and_keeps_its_database(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "t.sql", T);
    let mut p = folder_profile(dir.path(), EngineKind::Postgres);
    p.name = "Shop".into();
    let c = connect_profile(cx, p, None, |_| {});
    settled(cx, &c.conns);
    let r = rows(cx, &c);
    let database = r.iter().find(|r| r.kind == NodeKind::Database).unwrap();
    assert_eq!(
        (database.label.as_str(), database.database.as_deref()),
        ("Shop", Some(NAME))
    );
    assert_eq!(
        c.ws.read_with(cx, |w, cx| w.database_choice_for_test(cx)),
        ("Shop".to_owned(), NAME.to_owned())
    );
}

#[gpui_kit::test]
fn a_change_on_disk_is_followed_and_the_tree_stays_as_it_was(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("tables/t.sql", T)], EngineKind::Postgres);
    let t = rows(cx, &c)
        .into_iter()
        .find(|r| r.label == "t")
        .unwrap()
        .id;
    c.sidebar.update(cx, |s, cx| {
        s.toggle(&t, cx);
        s.select(&t, cx);
    });
    write(
        dir.path(),
        "tables/u.sql",
        "CREATE TABLE u (id int PRIMARY KEY);",
    );
    follow(cx, "the new table", |cx| has_label(&rows(cx, &c), "u"));
    let r = rows(cx, &c);
    assert_eq!(r.iter().find(|r| r.id == t).unwrap().expanded, Some(true));
    assert_eq!(
        c.sidebar.read_with(cx, |s, _| s.selected_id_for_test()),
        Some(t)
    );
    // The session answers from the new structure too.
    let listed = session_tables(cx, &c.conns, NAME);
    assert_eq!(listed, ["t", "u"]);
}

/// The tables the session for `db` knows.
fn session_tables(
    cx: &mut TestAppContext,
    conns: &Entity<ProfileConnections>,
    db: &str,
) -> Vec<String> {
    let out = Rc::new(RefCell::new(None));
    let (into, weak, db) = (out.clone(), conns.downgrade(), db.to_owned());
    cx.spawn(async move |mut cx| {
        let tag = ActionTag::new("test");
        let s = ProfileConnections::session_in(&weak, &mut cx, &db, &tag)
            .await
            .expect("a session");
        let listed = s.list_relations("public").await.expect("the relations");
        *into.borrow_mut() = Some(listed.into_iter().map(|r| r.name).collect());
    })
    .detach();
    wait_for(cx, "the relations", |_| out.borrow().is_some());
    out.take().unwrap()
}

#[gpui_kit::test]
fn every_session_of_a_folder_knows_its_structure(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    assert_eq!(session_tables(cx, &c.conns, NAME), ["t"]);
    // A name no database has, as a file mapped before may give.
    assert_eq!(session_tables(cx, &c.conns, "other"), ["t"]);
    assert_eq!(
        c.conns.read_with(cx, |p, _| p.session_databases()),
        [NAME],
        "no second session"
    );

    let before = model(cx, &c.conns);
    c.conns.update(cx, |p, cx| p.reconnect(cx));
    wait_for(cx, "the new session", |cx| {
        c.conns.read_with(cx, |p, _| !p.reconnecting)
    });
    assert_eq!(session_tables(cx, &c.conns, NAME), ["t"]);
    assert!(Arc::ptr_eq(&before, &model(cx, &c.conns)));
}

#[gpui_kit::test]
fn rewriting_a_file_with_the_same_text_changes_nothing(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    quiet(cx, &c.conns);
    let (before, count) = (model(cx, &c.conns), reads(cx, &c.conns));
    let notified = Rc::new(RefCell::new(0));
    let n = notified.clone();
    cx.update(|cx| {
        cx.observe(&c.conns, move |_, _| *n.borrow_mut() += 1)
            .detach()
    });

    write(dir.path(), "t.sql", T);
    follow(cx, "another read", |cx| reads(cx, &c.conns) > count);
    quiet(cx, &c.conns);
    assert!(Arc::ptr_eq(&before, &model(cx, &c.conns)));
    assert_eq!(*notified.borrow(), 0, "the window is not told");

    // The same objects at another line: only the place moves.
    write(dir.path(), "t.sql", format!("-- the table\n\n{T}"));
    let place = |cx: &mut TestAppContext| {
        c.conns
            .read_with(cx, |p, _| p.place_of(&table_id("public", "t"), None))
            .unwrap()
            .1
    };
    follow(cx, "the new line", |cx| place(cx) == 3);
    assert!(Arc::ptr_eq(&before, &model(cx, &c.conns)));
}

#[gpui_kit::test]
fn a_subfolder_moved_in_or_out_is_noticed(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "more/u.sql", "CREATE TABLE u (id int);");
    let (out, inside) = (outside.path().join("more"), dir.path().join("more"));
    quiet(cx, &c.conns);
    fs::rename(&out, &inside).unwrap();
    follow(cx, "the folder moved in", |cx| {
        has_label(&rows(cx, &c), "u")
    });
    fs::rename(&inside, &out).unwrap();
    follow(cx, "the folder moved out", |cx| {
        !has_label(&rows(cx, &c), "u")
    });
    assert!(has_label(&rows(cx, &c), "t"));
}

#[gpui_kit::test]
fn an_empty_folder_opens_and_says_so(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[], EngineKind::Postgres);
    let r = rows(cx, &c);
    assert!(has_label(&r, NAME) && has_label(&r, EMPTY), "{r:?}");
    // One where nothing could be read says how much.
    fs::write(
        dir.path().join("latin1.sql"),
        b"CREATE TABLE caf\xe9 (id int);",
    )
    .unwrap();
    follow(cx, "the unread file", |cx| {
        rows(cx, &c)
            .iter()
            .any(|r| r.label == EMPTY && r.detail.as_deref() == Some("1 not read"))
    });
    c.conns.read_with(cx, |p, _| {
        let reports = &p.ddl.as_ref().unwrap().reports;
        assert_eq!((reports.len(), p.unread_count()), (1, 1));
        assert_eq!(
            (reports[0].file.as_str(), reports[0].line),
            ("latin1.sql", 1)
        );
    });
    // Skipped on purpose: not counted.
    fs::write(dir.path().join("latin1.sql"), "INSERT INTO t VALUES (1);").unwrap();
    follow(cx, "the file to be read", |cx| {
        c.conns.read_with(cx, |p, _| p.unread_count()) == 0
    });
    assert_eq!(
        c.conns
            .read_with(cx, |p, _| p.ddl.as_ref().unwrap().reports.len()),
        1
    );
}

#[gpui_kit::test]
fn a_folder_that_goes_away_keeps_its_last_structure(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    quiet(cx, &c.conns);
    let said = notices(cx, &c.conns);
    fs::remove_dir_all(dir.path()).unwrap();
    follow(cx, "a notice", |_| !said.borrow().is_empty());
    quiet(cx, &c.conns);
    let texts = said.borrow().clone();
    assert_eq!(texts.len(), 1, "said once: {texts:?}");
    assert!(
        texts[0].contains(&dir.path().display().to_string()),
        "{texts:?}"
    );
    assert!(has_label(&rows(cx, &c), "t"));
    assert_eq!(phase(cx, &c.conns), ModelPhase::Ready);

    // Asked again, it answers again.
    refresh(cx, &c);
    follow(cx, "a second notice", |_| said.borrow().len() == 2);

    write(dir.path(), "u.sql", "CREATE TABLE u (id int);");
    refresh(cx, &c);
    wait_for(cx, "the new structure", |cx| {
        let r = rows(cx, &c);
        has_label(&r, "u") && !has_label(&r, "t")
    });
    // It is watched again, also where the system watched the folder that was deleted.
    write(dir.path(), "w.sql", "CREATE TABLE w (id int);");
    follow(cx, "a later change", |cx| has_label(&rows(cx, &c), "w"));
    quiet(cx, &c.conns);
    assert_eq!(said.borrow().len(), 2);

    // Lost a second time, it is said a second time.
    fs::remove_dir_all(dir.path()).unwrap();
    follow(cx, "a third notice", |_| said.borrow().len() == 3);
    assert!(has_label(&rows(cx, &c), "w"));
}

#[gpui_kit::test]
fn changes_during_a_read_are_followed_by_exactly_one_more(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    quiet(cx, &c.conns);
    let count = reads(cx, &c.conns);
    let ask = |cx: &mut TestAppContext| c.conns.update(cx, |p, cx| p.load_model(NAME, true, cx));
    ask(cx);
    // One step at a time, so that the read is running and not yet done.
    while reads(cx, &c.conns) == count {
        assert!(cx.executor().tick(), "the read did not start");
    }
    ask(cx);
    ask(cx);
    cx.run_until_parked();
    wait_for(cx, "the reading to end", |cx| {
        c.conns
            .read_with(cx, |p, _| p.ddl.as_ref().unwrap().cancel_for_test())
            .is_none()
    });
    assert_eq!(reads(cx, &c.conns), count + 2);
}

/// Also while there is no model, when the row is made from the list of databases.
#[gpui_kit::test]
fn the_explorer_filter_finds_a_renamed_folder_by_its_name(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut p = folder_profile(dir.path(), EngineKind::Postgres);
    p.name = "Shop".into();
    let c = connect_profile(cx, p, None, |_| {});
    settled(cx, &c.conns);
    quiet(cx, &c.conns);
    c.conns.update(cx, |p, cx| {
        let state = p.models.get_mut(NAME).unwrap();
        state.phase = ModelPhase::Failed("gone".into());
        state.model = None;
        cx.notify();
    });
    let mut filtered = |text: &str| {
        cx.update_window(c.window, |_, w, cx| {
            c.sidebar.update(cx, |s, cx| s.set_filter(text, w, cx))
        })
        .unwrap();
        cx.run_until_parked();
        rows(cx, &c)
            .into_iter()
            .find(|r| r.kind == NodeKind::Database)
            .map(|r| (r.label, r.highlight))
    };
    assert_eq!(
        filtered("sho"),
        Some(("Shop".to_owned(), std::iter::once(0..3).collect()))
    );
    // "schema" is only in the name it is stored under, which is not shown.
    assert_eq!(filtered("schema"), None);
}

/// The folder is there and stays watched: it needs no Refresh.
#[gpui_kit::test]
fn a_folder_that_became_too_large_is_told_once_and_followed_on(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    quiet(cx, &c.conns);
    let said = notices(cx, &c.conns);
    let big = dir.path().join("dump.sql");
    fs::File::create(&big).unwrap().set_len(33 << 20).unwrap();
    follow(cx, "a notice", |_| !said.borrow().is_empty());
    write(dir.path(), "u.sql", "CREATE TABLE u (id int);");
    quiet(cx, &c.conns);
    assert_eq!(said.borrow().len(), 1, "{:?}", said.borrow());
    assert!(!has_label(&rows(cx, &c), "u"));
    fs::remove_file(&big).unwrap();
    follow(cx, "the new structure", |cx| has_label(&rows(cx, &c), "u"));
}

#[gpui_kit::test]
fn a_folder_that_cannot_be_read_at_first_says_why_and_retries(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let c = connect_profile(
        cx,
        folder_profile(dir.path(), EngineKind::Postgres),
        None,
        |_| {},
    );
    // Gone between the connect and the first read, which a test can only do afterwards.
    settled(cx, &c.conns);
    c.conns.update(cx, |p, _| p.models.clear());
    fs::remove_dir_all(dir.path()).unwrap();
    c.conns.update(cx, |p, cx| p.load_model(NAME, false, cx));
    wait_for(cx, "the failure", |cx| {
        matches!(phase(cx, &c.conns), ModelPhase::Failed(why)
            if why.contains(&dir.path().display().to_string()))
    });
    assert!(
        rows(cx, &c)
            .iter()
            .any(|r| matches!(r.kind, NodeKind::Error { .. }))
    );
    write(dir.path(), "t.sql", T);
    refresh(cx, &c);
    wait_for(cx, "the table", |cx| has_label(&rows(cx, &c), "t"));
}

#[gpui_kit::test]
fn closing_the_window_stops_the_reading(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    quiet(cx, &c.conns);
    let (before, count) = (model(cx, &c.conns), reads(cx, &c.conns));
    write(dir.path(), "u.sql", "CREATE TABLE u (id int);");
    // Held: started, and not run until the test lets the executor go on.
    let cancel = c.conns.update(cx, |p, cx| {
        p.load_model(NAME, true, cx);
        assert!(p.ddl.as_ref().unwrap().watching_for_test());
        p.ddl.as_ref().unwrap().cancel_for_test().expect("a read")
    });
    assert!(!cancel.load(Ordering::SeqCst));
    c.ws.update(cx, |w, cx| w.disconnect_now(cx));
    assert!(cancel.load(Ordering::SeqCst));
    c.conns.read_with(cx, |p, _| {
        let ddl = p.ddl.as_ref().unwrap();
        assert!(!ddl.watching_for_test() && ddl.cancel_for_test().is_none());
    });
    for _ in 0..5 {
        tick(cx);
        cx.run_until_parked();
    }
    assert_eq!(reads(cx, &c.conns), count);
    assert!(Arc::ptr_eq(&before, &model(cx, &c.conns)));
}

/// The timed refresh would read a folder again that is followed anyway.
#[gpui_kit::test]
fn nothing_is_measured_or_refreshed_on_a_timer(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    quiet(cx, &c.conns);
    let count = reads(cx, &c.conns);
    cx.update(|cx| {
        cx.global_mut::<AppState>()
            .settings
            .user
            .connections
            .schema_refresh_minutes = 1;
    });
    for _ in 0..3 {
        cx.executor().advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
    }
    assert_eq!(reads(cx, &c.conns), count);
    assert!(c.conns.read_with(cx, |p, _| p.latency.is_none()));
}

/// Tabs open sessions of their own until that is stopped: they must not panic on a folder.
#[gpui_kit::test]
fn opening_a_table_or_a_console_does_not_panic(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    let target = saveslot_core::RelationRef {
        database: NAME.into(),
        schema: "public".into(),
        name: "t".into(),
        kind: saveslot_core::RelationKind::Table,
    };
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| {
            ws.open_relation(target, crate::tabs::SubView::Data, w, cx);
            ws.new_default_query_tab(w, cx);
        })
    })
    .unwrap();
    for _ in 0..20 {
        tick(cx);
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    assert_eq!(c.ws.read_with(cx, |w, _| w.tabs.len()), 2);
}

// ---- the connection list -------------------------------------------------------------------

struct App {
    window: gpui_kit::AnyWindowHandle,
    view: Entity<AppView>,
    manager: Entity<ConnectionManager>,
}

fn app(cx: &mut TestAppContext, profiles: Vec<ConnectionProfile>) -> App {
    setup(cx);
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    manager.update(cx, |m, _| {
        m.profiles = profiles;
        m.selected = Some(0);
    });
    App {
        window,
        view,
        manager,
    }
}

impl App {
    fn connect_selected(&self, cx: &mut TestAppContext) -> Entity<ProfileConnections> {
        cx.update_window(self.window, |_, w, cx| {
            self.manager.update(cx, |m, cx| m.connect_selected(w, cx))
        })
        .unwrap();
        wait_for(cx, "main window", |cx| {
            self.view
                .read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow))
        });
        self.view.read_with(cx, |v, cx| {
            v.main_window.as_ref().unwrap().read(cx).conns.clone()
        })
    }
}

#[cfg(unix)]
#[gpui_kit::test]
fn no_password_is_looked_up_for_a_folder(cx: &mut TestAppContext) {
    use saveslot_core::{AuthMethod, AuthSource, Secret, Transport};
    let dir = tempfile::tempdir().unwrap();
    let ran = tempfile::tempdir().unwrap();
    let marker = ran.path().join("ran");
    let mut p = folder_profile(dir.path(), EngineKind::Postgres);
    p.auth = AuthMethod::Password;
    p.auth_source = AuthSource::Command {
        program: "sh".into(),
        args: vec!["-c".into(), format!("touch '{}'; echo x", marker.display())],
    };
    p.transport = Transport::Socks5 {
        host: "proxy.example".into(),
        port: 1080,
        user: None,
    };
    let a = app(cx, vec![p.clone()]);
    cx.update(|cx| {
        let st = cx.global::<AppState>();
        st.store_secret(p.id, &Secret::new("database"), true);
        st.store_proxy_secret(p.id, &Secret::new("proxy"));
        assert!(st.secret_for(&p).is_none());
        let mut with_proxy = p.clone();
        st.with_proxy_secret(&mut with_proxy);
        assert!(with_proxy.proxy_password.is_none());
    });

    // The form's Test button.
    cx.update_window(a.window, |_, w, cx| {
        a.manager.update(cx, |m, cx| {
            m.new_connection(w, cx);
            m.run_test(p.clone(), None, cx);
        })
    })
    .unwrap();
    let form = a.manager.read_with(cx, |m, _| m.form()).unwrap();
    wait_for(cx, "the test", |cx| {
        form.read_with(cx, |f, _| f.test_result_for_test().is_some())
    });
    assert!(!marker.exists(), "the test ran the password command");

    let conns = a.connect_selected(cx);
    settled(cx, &conns);
    assert!(!marker.exists(), "the connect ran the password command");
    conns.read_with(cx, |c, _| {
        assert!(c.connection_params(NAME).1.is_none());
        assert!(c.profile.proxy_password.is_none());
    });
}

#[gpui_kit::test]
fn the_list_offers_no_url_and_remembers_no_server_for_a_folder(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let p = folder_profile(dir.path(), EngineKind::Postgres);
    let a = app(cx, vec![p.clone()]);
    cx.update_window(a.window, |_, w, cx| {
        a.manager
            .update(cx, |m, cx| m.copy_connection_string(w, cx))
    })
    .unwrap();
    assert!(cx.read_from_clipboard().is_none());
    a.connect_selected(cx);
    cx.read(|cx| {
        let st = cx.global::<AppState>();
        assert!(st.last_used(p.id) > 0);
        assert_eq!(st.last_server(p.id), None);
    });
}

// ---- the connection form -------------------------------------------------------------------

impl App {
    /// Opens the form: new, or for the selected connection.
    fn form(&self, cx: &mut TestAppContext, edit: bool) -> Entity<ConnectionForm> {
        cx.update_window(self.window, |_, w, cx| {
            self.manager.update(cx, |m, cx| {
                if edit {
                    m.edit_selected(w, cx)
                } else {
                    m.new_connection(w, cx)
                }
            })
        })
        .unwrap();
        cx.run_until_parked();
        self.manager.read_with(cx, |m, _| m.form()).expect("a form")
    }

    /// Changes the form's values as typing would.
    fn fill(
        &self,
        cx: &mut TestAppContext,
        form: &Entity<ConnectionForm>,
        change: impl FnOnce(&mut FormValues),
    ) {
        cx.update_window(self.window, |_, w, cx| {
            form.update(cx, |f, cx| {
                let mut v = f.values(cx);
                change(&mut v);
                f.set_values(&v, w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// Presses Save, which must close the form.
    fn save(&self, cx: &mut TestAppContext, form: &Entity<ConnectionForm>) {
        form.update(cx, |f, cx| f.save(cx));
        cx.run_until_parked();
        let error = form.read_with(cx, |f, _| f.error.clone());
        assert!(
            self.manager.read_with(cx, |m, _| m.form()).is_none(),
            "{error:?}"
        );
    }

    fn choose_ddl_folder(&self, cx: &mut TestAppContext, form: &Entity<ConnectionForm>) {
        cx.update_window(self.window, |_, _, cx| {
            form.update(cx, |f, cx| f.choose_ddl_folder(cx))
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// Presses Test and waits for what it says.
    fn test_result(
        &self,
        cx: &mut TestAppContext,
        form: &Entity<ConnectionForm>,
    ) -> Result<String, String> {
        form.update(cx, |f, cx| f.test(cx));
        wait_for(cx, "the test", |cx| {
            form.read_with(cx, |f, _| f.test_result.is_some())
        });
        form.read_with(cx, |f, _| match f.test_result.clone().unwrap() {
            Ok(msg) => Ok(msg.to_string()),
            Err((why, _)) => Err(why.to_string()),
        })
    }
}

fn folder_of(cx: &mut TestAppContext, form: &Entity<ConnectionForm>) -> DdlForm {
    form.read_with(cx, |f, cx| f.values(cx).ddl)
        .expect("a DDL folder")
}

fn saved(cx: &mut TestAppContext) -> Vec<ConnectionProfile> {
    cx.read(|cx| cx.global::<AppState>().store.load_connections().profiles)
}

#[gpui_kit::test]
fn the_form_adds_a_ddl_folder(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "db/t.sql", T);
    let path = dir.path().join("db");
    let a = app(cx, Vec::new());
    let form = a.form(cx, false);
    a.fill(cx, &form, |v| v.password = "typed for a server".into());
    a.choose_ddl_folder(cx, &form);
    form.read_with(cx, |f, _| {
        assert_eq!(f.tabs_for_test(), [FormTab::Connection]);
        assert!(f.layout_for_test().ddl_fields);
    });
    assert_eq!(folder_of(cx, &form).schema, "public");
    // Nothing about passwords: a folder has none.
    assert_eq!(form.read_with(cx, |f, _| f.subtitle_for_test()), None);

    // Choose… asks for a folder, not a file.
    cx.update_window(a.window, |_, w, cx| {
        form.update(cx, |f, cx| f.choose_folder_for_test(w, cx))
    })
    .unwrap();
    let chosen = path.clone();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories && !options.files);
        Some(vec![chosen])
    });
    cx.run_until_parked();
    assert_eq!(folder_of(cx, &form).path, path.display().to_string());

    a.save(cx, &form);
    let listed = a.manager.read_with(cx, |m, _| m.profiles.clone());
    assert_eq!(listed, saved(cx));
    let [p] = listed.as_slice() else {
        panic!("{listed:?}")
    };
    assert_eq!((p.name.as_str(), p.database.as_str()), ("db", "db"));
    assert_eq!(p.ddl.as_ref().unwrap().path, path);
    cx.read(|cx| {
        // The password of the other type was not kept.
        let mut server = p.clone();
        server.ddl = None;
        server.auth = saveslot_core::AuthMethod::Password;
        assert!(cx.global::<AppState>().secret_for(&server).is_none());
    });
}

#[gpui_kit::test]
fn a_renamed_ddl_folder_shows_its_new_name(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "t.sql", T);
    let a = app(cx, vec![folder_profile(dir.path(), EngineKind::Postgres)]);
    let form = a.form(cx, true);
    a.fill(cx, &form, |v| v.name = "Shop".into());
    a.save(cx, &form);
    assert_eq!(saved(cx)[0].database, NAME);

    let conns = a.connect_selected(cx);
    settled(cx, &conns);
    let sidebar = a.view.read_with(cx, |v, cx| {
        v.main_window.as_ref().unwrap().read(cx).sidebar.clone()
    });
    wait_for(cx, "the explorer", |cx| {
        sidebar.read_with(cx, |s, _| {
            s.rows
                .iter()
                .any(|r| r.kind == NodeKind::Database && r.label == "Shop")
        })
    });
    let refused = Rc::new(RefCell::new(None));
    let (into, weak) = (refused.clone(), conns.downgrade());
    cx.spawn(async move |mut cx| {
        let tag = ActionTag::new("test");
        let s = ProfileConnections::session_in(&weak, &mut cx, NAME, &tag)
            .await
            .expect("a session");
        let run = s.execute("SELECT 1", Default::default()).await;
        *into.borrow_mut() = Some(format!("{:?}", run.map(|r| r.outcome)));
    })
    .detach();
    wait_for(cx, "the refusal", |_| refused.borrow().is_some());
    let why = refused.take().unwrap();
    assert!(
        why.contains("Shop is a folder of DDL files, so nothing runs here."),
        "{why}"
    );
}

#[gpui_kit::test]
fn changing_the_dialect_changes_the_suggested_schema(cx: &mut TestAppContext) {
    let a = app(cx, Vec::new());
    let form = a.form(cx, false);
    a.choose_ddl_folder(cx, &form);
    let choose = |cx: &mut TestAppContext, dialect: EngineKind| {
        form.update(cx, |f, cx| f.choose_dialect_for_test(dialect, cx));
        cx.run_until_parked();
        let ddl = folder_of(cx, &form);
        assert_eq!(ddl.dialect, dialect);
        ddl.schema
    };
    assert_eq!(choose(cx, EngineKind::Sqlite), "main");
    assert_eq!(choose(cx, EngineKind::MySql), "");
    assert_eq!(choose(cx, EngineKind::Cockroach), "public");
    a.fill(cx, &form, |v| {
        v.ddl.as_mut().unwrap().schema = "shop".into()
    });
    assert_eq!(choose(cx, EngineKind::Sqlite), "shop");
    assert_eq!(choose(cx, EngineKind::MariaDb), "shop");
}

#[gpui_kit::test]
fn switching_the_type_and_pasting_a_url_keep_what_was_typed(cx: &mut TestAppContext) {
    let a = app(cx, Vec::new());
    let form = a.form(cx, false);
    a.fill(cx, &form, |v| v.host = "db.example.com".into());
    a.choose_ddl_folder(cx, &form);
    a.fill(cx, &form, |v| {
        let ddl = v.ddl.as_mut().unwrap();
        ddl.path = "/code/shop".into();
        ddl.read_first = "types.sql".into();
    });
    let typed = folder_of(cx, &form);
    cx.update_window(a.window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.set_engine_for_test(EngineKind::Postgres, w, cx);
            let v = f.values(cx);
            assert_eq!((v.ddl.as_ref(), v.host.as_str()), (None, "db.example.com"));
            f.choose_ddl_folder(cx);
            assert_eq!(f.values(cx).ddl.as_ref(), Some(&typed));

            // A URL names a server, so it leaves the folder behind.
            f.paste("mysql://app@h/d", w, cx);
            let v = f.values(cx);
            assert_eq!((v.ddl.as_ref(), v.engine), (None, EngineKind::MySql));
            assert!(f.layout_for_test().server_fields);
            f.choose_ddl_folder(cx);
            assert_eq!(f.values(cx).ddl.as_ref(), Some(&typed));
        })
    })
    .unwrap();
}

#[gpui_kit::test]
fn testing_a_ddl_folder_says_what_it_found(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "t.sql", T);
    write(dir.path(), "v.sql", V);
    write(
        dir.path(),
        "a.sql",
        "CREATE AGGREGATE s (int) (sfunc = int4pl, stype = int);",
    );
    let a = app(cx, vec![folder_profile(dir.path(), EngineKind::Postgres)]);
    let form = a.form(cx, true);
    assert_eq!(
        a.test_result(cx, &form),
        Ok("2 objects in 1 schema, 1 statement not read".to_owned())
    );

    fs::remove_file(dir.path().join("a.sql")).unwrap();
    fs::remove_file(dir.path().join("v.sql")).unwrap();
    assert_eq!(
        a.test_result(cx, &form),
        Ok("1 object in 1 schema".to_owned())
    );

    fs::write(dir.path().join("latin1.sql"), b"-- caf\xe9").unwrap();
    assert_eq!(
        a.test_result(cx, &form),
        Ok("1 object in 1 schema, 1 file not read".to_owned())
    );
}

#[gpui_kit::test]
fn closing_the_form_cancels_its_test(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let a = app(cx, vec![folder_profile(dir.path(), EngineKind::Postgres)]);
    let form = a.form(cx, true);
    form.update(cx, |f, cx| f.test(cx));
    let cancel = a
        .manager
        .read_with(cx, |m, _| m.test_cancel_for_test())
        .expect("a test");
    assert!(!cancel.load(Ordering::SeqCst));
    form.update(cx, |_, cx| cx.emit(FormEvent::Cancel));
    assert!(a.manager.read_with(cx, |m, _| m.form()).is_none());
    assert!(cancel.load(Ordering::SeqCst));
}

#[gpui_kit::test]
fn a_copy_of_a_ddl_folder_gets_its_own_database_name(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let a = app(cx, vec![folder_profile(dir.path(), EngineKind::Postgres)]);
    cx.update_window(a.window, |_, w, cx| {
        a.manager.update(cx, |m, cx| m.duplicate_selected(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    let form = a.manager.read_with(cx, |m, _| m.form()).expect("a form");
    // The same folder in the same dialect would be refused as a duplicate.
    a.fill(cx, &form, |v| {
        v.ddl.as_mut().unwrap().dialect = EngineKind::Cockroach
    });
    a.save(cx, &form);
    let copy = a.manager.read_with(cx, |m, _| m.profiles[0].clone());
    assert_eq!(copy.database, format!("{NAME} (copy)"));
}

#[gpui_kit::test]
fn a_second_folder_for_the_same_files_is_refused_in_a_folders_words(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let a = app(cx, vec![folder_profile(dir.path(), EngineKind::Postgres)]);
    cx.update_window(a.window, |_, w, cx| {
        a.manager.update(cx, |m, cx| m.duplicate_selected(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    let form = a.manager.read_with(cx, |m, _| m.form()).expect("a form");
    form.update(cx, |f, cx| f.save(cx));
    cx.run_until_parked();
    let why = form.read_with(cx, |f, _| f.error.clone()).expect("refused");
    assert_eq!(
        why.as_ref(),
        format!(
            "“{NAME}” already reads {}. Edit it, or choose another folder or dialect.",
            dir.path().display()
        )
    );
}

#[gpui_kit::test]
fn the_test_counts_what_the_open_folder_counts(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "a.sql",
        "CREATE AGGREGATE s (int) (sfunc = int4pl, stype = int);",
    );
    write(dir.path(), "latin1.sql", b"-- caf\xe9");
    write(
        dir.path(),
        "t.sql",
        "CREATE TABLE t (id int REFERENCES nowhere (id));",
    );
    let a = app(cx, vec![folder_profile(dir.path(), EngineKind::Postgres)]);
    let form = a.form(cx, true);
    assert_eq!(
        a.test_result(cx, &form),
        Ok(
            "1 object in 1 schema, 1 statement not read, 1 file not read, \
             1 reference to a table no file defines"
                .to_owned()
        )
    );
    form.update(cx, |_, cx| cx.emit(FormEvent::Cancel));
    let conns = a.connect_selected(cx);
    settled(cx, &conns);
    assert_eq!(conns.read_with(cx, |c, _| c.unread_count()), 3);
}

#[gpui_kit::test]
fn a_server_connection_made_a_folder_forgets_its_password(cx: &mut TestAppContext) {
    use saveslot_core::Secret;
    let dir = tempfile::tempdir().unwrap();
    let server = ConnectionProfile::new("server");
    let a = app(cx, vec![server.clone()]);
    let kept = |cx: &mut TestAppContext| {
        cx.read(|cx| cx.global::<AppState>().secret_for(&server).is_some())
    };
    cx.update(|cx| {
        cx.global::<AppState>()
            .store_secret(server.id, &Secret::new("stored"), true)
    });
    assert!(kept(cx));
    let form = a.form(cx, true);
    a.choose_ddl_folder(cx, &form);
    a.fill(cx, &form, |v| {
        v.ddl.as_mut().unwrap().path = dir.path().display().to_string()
    });
    a.save(cx, &form);
    assert!(saved(cx)[0].ddl.is_some());
    assert!(!kept(cx));
}

#[gpui_kit::test]
fn a_folder_made_a_server_connection_is_no_folder_any_more(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let a = app(cx, vec![folder_profile(dir.path(), EngineKind::Postgres)]);
    let form = a.form(cx, true);
    cx.update_window(a.window, |_, w, cx| {
        form.update(cx, |f, cx| {
            f.set_engine_for_test(EngineKind::Postgres, w, cx)
        })
    })
    .unwrap();
    a.save(cx, &form);
    let [p] = <[ConnectionProfile; 1]>::try_from(saved(cx)).expect("one connection");
    assert!(p.ddl.is_none() && p.is_networked() && !p.read_only);
    assert_eq!(
        (p.host.as_str(), p.database.as_str()),
        ("localhost", "postgres")
    );
}

// ---- workspaces ----------------------------------------------------------------------------

/// The app with a workspace at `root` whose file names the DDL folder `path`.
#[cfg(unix)]
fn workspace_app(cx: &mut TestAppContext, root: &Path, path: &str) -> App {
    let id = "6f2c1a10-0000-4000-8000-000000000001".parse().unwrap();
    let mut doc = saveslot_core::workspace::WorkspaceDoc::new(id);
    doc.set_source(&folder_profile(Path::new(path), EngineKind::Postgres));
    write(root, ".saveslot/workspace.toml", doc.to_text());
    let a = app(cx, Vec::new());
    cx.update_window(a.window, |_, w, cx| {
        a.view
            .update(cx, |v, cx| v.open_folder(root.to_path_buf(), w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    a.manager.read_with(cx, |m, _| {
        assert_eq!(m.profiles.len(), 1, "{:?}", m.workspace_notice)
    });
    a
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_workspace_folder_swapped_for_a_link_out_is_not_read(cx: &mut TestAppContext) {
    let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write(dir.path(), "db/t.sql", T);
    write(outside.path(), "s.sql", "CREATE TABLE secret (id int);");
    let a = workspace_app(cx, dir.path(), "db");
    let conns = a.connect_selected(cx);
    settled(cx, &conns);
    quiet(cx, &conns);
    let before = model(cx, &conns);
    assert_eq!(before.schemas[0].objects.len(), 1);

    let said = notices(cx, &conns);
    fs::rename(dir.path().join("db"), dir.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("db")).unwrap();
    conns.update(cx, |c, cx| c.load_model(NAME, true, cx));
    follow(cx, "a notice", |_| !said.borrow().is_empty());
    assert!(
        said.borrow()[0].contains("outside the workspace"),
        "{:?}",
        said.borrow()
    );
    quiet(cx, &conns);
    assert!(Arc::ptr_eq(&before, &model(cx, &conns)));
    assert_eq!(said.borrow().len(), 1);
}

/// When the workspace is opened nothing is at the end of the path, so nothing leads out yet.
#[cfg(unix)]
#[gpui_kit::test]
fn a_workspace_path_that_comes_to_lead_out_is_not_read(cx: &mut TestAppContext) {
    let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::os::unix::fs::symlink(outside.path(), dir.path().join("link")).unwrap();
    let a = workspace_app(cx, dir.path(), "link/missing/deeper");
    write(
        outside.path(),
        "missing/deeper/s.sql",
        "CREATE TABLE secret (id int);",
    );
    let conns = a.connect_selected(cx);
    settled(cx, &conns);
    let ModelPhase::Failed(why) = phase(cx, &conns) else {
        panic!("it was read");
    };
    assert!(why.contains("outside the workspace"), "{why}");
}

/// The form's Test reads the folder as opening it would.
#[cfg(unix)]
#[gpui_kit::test]
fn testing_a_workspace_folder_that_leads_out_reads_nothing(cx: &mut TestAppContext) {
    let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write(dir.path(), "db/t.sql", T);
    write(outside.path(), "s.sql", "CREATE TABLE secret (id int);");
    let a = workspace_app(cx, dir.path(), "db");
    let form = a.form(cx, true);
    assert_eq!(
        a.test_result(cx, &form),
        Ok("1 object in 1 schema".to_owned())
    );
    fs::rename(dir.path().join("db"), dir.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("db")).unwrap();
    // Still a folder, so the form's own check passes.
    let why = a.test_result(cx, &form).unwrap_err();
    assert!(why.contains("outside the workspace"), "{why}");
}

#[cfg(unix)]
#[gpui_kit::test]
fn saving_a_workspace_folder_writes_its_path_relative_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "db/t.sql", T);
    let a = workspace_app(cx, dir.path(), "db");
    let form = a.form(cx, true);
    // Loaded as a full path, which the form shows and checks.
    let shown = folder_of(cx, &form).path;
    assert!(
        Path::new(&shown).is_absolute() && shown.ends_with("db"),
        "{shown}"
    );
    a.fill(cx, &form, |v| v.name = "Shop".into());
    a.save(cx, &form);
    let file = fs::read_to_string(dir.path().join(".saveslot/workspace.toml")).unwrap();
    assert!(file.contains("name = \"Shop\""), "{file}");
    assert!(file.contains("path = \"db\""), "{file}");
}
