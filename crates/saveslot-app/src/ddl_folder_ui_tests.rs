//! A folder of DDL files as a data source: opening it, following its files, and what it never
//! does. No server.

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Context, Entity, Focusable as _, Modifiers, MouseButton,
    TestAppContext, VisualTestContext, Window,
};
use saveslot_core::timing::ActionTag;
#[cfg(unix)]
use saveslot_core::workspace::Mapping;
use saveslot_core::{
    ConnectionProfile, DdlSettings, EngineKind, EnvTag, SqliteOpenMode, SqliteSettings,
};
use saveslot_lang::UsageTarget;
use saveslot_model::{
    ConstraintKind, DatabaseModel, Group, NodeKind, ObjectId, ObjectKind, group_node_id,
};
use saveslot_store::{Draft, DraftStore, ModelStore};
use tempfile::TempDir;

use crate::app_view::{AppView, Screen};
use crate::connection_form::{ConnectionForm, FormEvent, FormTab};
use crate::connection_manager::ConnectionManager;
use crate::copy_dialog::CopySource;
use crate::ddl_problems_tab::DdlProblemsTab;
use crate::form_model::{DdlForm, FormValues};
use crate::keymap::{DATA_ACTIONS, NEEDS_SERVER, needs_server};
use crate::main_window::TabView;
use crate::palette::{PaletteTab, Target};
use crate::profile_connections::{ModelPhase, ProfileConnections, ProfileEvent};
use crate::query_tab::{QueryTab, RunScope};
use crate::routine_tab::RoutineTarget;
use crate::schema_compare_tab::SchemaCompareTab;
use crate::sidebar::{MenuKind, SidebarEvent, ddl_menu_items};
use crate::state::AppState;
use crate::ui_tests::{Connected, connect_profile, has_label, open, rows, setup, wait_for};
use crate::usages_dialog::{UsagesTarget, open_usages_dialog};

const NAME: &str = "Shop schema";
const T: &str = "CREATE TABLE t (id int PRIMARY KEY);\n";
const V: &str = "CREATE VIEW v AS SELECT id FROM t;\n";
const EMPTY: &str = "No objects in these files";

pub(crate) fn write(root: &Path, name: &str, text: impl AsRef<[u8]>) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

pub(crate) fn folder_profile(root: &Path, dialect: EngineKind) -> ConnectionProfile {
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
                Some((dir.path().canonicalize().unwrap().join("tables/t.sql"), 1))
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

/// A folder that is a repository root is written to all the time by builds and tools.
#[gpui_kit::test]
fn only_what_the_reader_looks_at_is_read_again(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    write(dir.path(), "out/first.log", "1");
    quiet(cx, &c.conns);
    let count = reads(cx, &c.conns);
    write(dir.path(), "out/first.log", "rewritten");
    write(dir.path(), "out/second.log", "new, in a subfolder");
    write(dir.path(), "build.log", "new, in the folder");
    quiet(cx, &c.conns);
    assert_eq!(reads(cx, &c.conns), count);

    write(dir.path(), "t.sql", "CREATE TABLE u (id int);");
    follow(cx, "the changed file", |cx| has_label(&rows(cx, &c), "u"));
    write(dir.path(), "w.SQL", "CREATE TABLE w (id int);");
    follow(cx, "the file in capitals", |cx| {
        has_label(&rows(cx, &c), "w")
    });
    fs::remove_file(dir.path().join("w.SQL")).unwrap();
    follow(cx, "the deleted file", |cx| !has_label(&rows(cx, &c), "w"));
}

/// Temporary files of a build are gone when they are looked at, so they still count: a slow folder
/// must then not be read without a pause.
#[gpui_kit::test]
fn after_a_slow_read_the_next_change_waits_as_long(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    quiet(cx, &c.conns);
    let count = reads(cx, &c.conns);
    c.conns.update(cx, |p, cx| p.load_model(NAME, true, cx));
    while reads(cx, &c.conns) == count {
        assert!(cx.executor().tick(), "the read did not start");
    }
    // It took a minute.
    c.conns.update(cx, |p, _| {
        let ddl = p.ddl.as_mut().unwrap();
        ddl.backdate_read_for_test(Duration::from_secs(60));
    });
    wait_for(cx, "the reading to end", |cx| {
        c.conns
            .read_with(cx, |p, _| p.ddl.as_ref().unwrap().cancel_for_test())
            .is_none()
    });

    write(dir.path(), "u.sql", "CREATE TABLE u (id int);");
    // Half of the minute; the report of the write is in long before the end.
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(20));
        tick(cx);
        cx.run_until_parked();
    }
    assert_eq!(reads(cx, &c.conns), count + 1);
    // Asking is answered at once.
    c.conns.update(cx, |p, cx| p.load_model(NAME, true, cx));
    wait_for(cx, "the asked read", |cx| has_label(&rows(cx, &c), "u"));
    assert_eq!(reads(cx, &c.conns), count + 2);
    follow(cx, "the change that waited", |cx| {
        reads(cx, &c.conns) == count + 3
    });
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

// ---- opening an object ---------------------------------------------------------------------

/// The one file tab in front: its file's name, the line of the caret and the caret.
fn shown_file(cx: &mut TestAppContext, c: &Connected) -> Option<(String, usize, usize)> {
    c.ws.read_with(cx, |w, cx| {
        let q = w.active.and_then(|a| w.tabs.get(a))?.query_view()?.read(cx);
        let name = q.file()?.path.file_name()?.to_string_lossy().into_owned();
        let (text, caret) = q.draft_text(cx);
        Some((name, text[..caret].matches('\n').count() + 1, caret))
    })
}

/// Waits for the caret to be on `line` of the file `name`.
fn expect_place(cx: &mut TestAppContext, c: &Connected, name: &str, line: usize) {
    wait_for(cx, &format!("{name}:{line}"), |cx| {
        shown_file(cx, c).is_some_and(|(n, l, _)| n == name && l == line)
    });
}

fn tab_count(cx: &mut TestAppContext, c: &Connected) -> usize {
    c.ws.read_with(cx, |w, _| w.tabs.len())
}

fn row_id(cx: &mut TestAppContext, c: &Connected, kind: NodeKind, label: &str) -> String {
    let all = rows(cx, c);
    all.iter()
        .find(|r| r.kind == kind && r.label == label)
        .unwrap_or_else(|| panic!("no {kind:?} {label}: {all:?}"))
        .id
        .clone()
}

fn open_group(cx: &mut TestAppContext, c: &Connected, kind: ObjectKind) {
    let group = Group::of(kind).expect("a kind with a group");
    c.sidebar.update(cx, |s, cx| {
        s.toggle(&group_node_id(NAME, "public", group), cx)
    });
}

/// Two clicks, as the explorer gets them.
fn double_click(cx: &mut TestAppContext, c: &Connected, id: &str) {
    c.sidebar.update(cx, |s, cx| {
        s.click_for_test(id, 1, cx);
        s.click_for_test(id, 2, cx);
    });
}

fn enter(cx: &mut TestAppContext, c: &Connected, id: &str) {
    c.sidebar.update(cx, |s, cx| {
        s.select(id, cx);
        s.activate(cx);
    });
}

const SHOP: &str = "-- shop\n\n\n\nCREATE TABLE t (\n  id int,\n  name text,\n  CONSTRAINT t_pk PRIMARY KEY (id)\n);\n\nCREATE INDEX t_name ON t (name);\n";

#[gpui_kit::test]
fn a_double_click_goes_to_the_statement_that_created_the_object(cx: &mut TestAppContext) {
    let files = [
        ("tables/t.sql", SHOP),
        ("views/v.sql", "\n\nCREATE VIEW v AS SELECT id FROM t;\n"),
        (
            "functions.sql",
            "CREATE FUNCTION f(a int) RETURNS int LANGUAGE sql AS 'SELECT 1';\n\
             CREATE FUNCTION f(a text) RETURNS int LANGUAGE sql AS 'SELECT 2';\n",
        ),
    ];
    let (c, _dir) = open_folder(cx, &files, EngineKind::Postgres);
    let t = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    double_click(cx, &c, &t);
    expect_place(cx, &c, "t.sql", 5);
    assert_eq!(tab_count(cx, &c), 1);
    assert_eq!(
        c.sidebar.read_with(cx, |s, _| s.selected_id_for_test()),
        Some(t.clone())
    );
    double_click(cx, &c, &t);
    cx.run_until_parked();
    assert_eq!(tab_count(cx, &c), 1);

    open_group(cx, &c, ObjectKind::View);
    let v = row_id(cx, &c, NodeKind::Object(ObjectKind::View), "v");
    double_click(cx, &c, &v);
    expect_place(cx, &c, "v.sql", 3);

    // Overloads share their name: each goes to its own statement.
    open_group(cx, &c, ObjectKind::Function);
    let functions: Vec<String> = rows(cx, &c)
        .into_iter()
        .filter(|r| r.kind == NodeKind::Object(ObjectKind::Function))
        .map(|r| r.id)
        .collect();
    let mut lines = Vec::new();
    for f in &functions {
        let before = shown_file(cx, &c);
        double_click(cx, &c, f);
        wait_for(cx, "the function", |cx| {
            shown_file(cx, &c) != before
                && shown_file(cx, &c).is_some_and(|s| s.0 == "functions.sql")
        });
        lines.push(shown_file(cx, &c).unwrap().1);
    }
    lines.sort_unstable();
    assert_eq!(lines, [1, 2]);
    assert_eq!(tab_count(cx, &c), 3);
}

#[gpui_kit::test]
fn parts_of_a_table_go_to_the_table(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", SHOP)], EngineKind::Postgres);
    let t = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    c.sidebar.update(cx, |s, cx| s.toggle(&t, cx));
    let sections: Vec<String> = rows(cx, &c)
        .into_iter()
        .filter(|r| matches!(r.kind, NodeKind::Section(_)))
        .map(|r| r.id)
        .collect();
    for id in &sections {
        c.sidebar.update(cx, |s, cx| s.toggle(id, cx));
    }
    let column = row_id(cx, &c, NodeKind::Column, "name");
    let index = row_id(cx, &c, NodeKind::Index, "t_name");
    let constraint = row_id(
        cx,
        &c,
        NodeKind::Constraint(ConstraintKind::PrimaryKey),
        "t_pk",
    );
    // From the index's statement to the table's and back, by key and by mouse.
    enter(cx, &c, &index);
    expect_place(cx, &c, "t.sql", 11);
    enter(cx, &c, &column);
    expect_place(cx, &c, "t.sql", 5);
    double_click(cx, &c, &index);
    expect_place(cx, &c, "t.sql", 11);
    double_click(cx, &c, &constraint);
    expect_place(cx, &c, "t.sql", 5);
    assert_eq!(tab_count(cx, &c), 1);
}

fn last_said(cx: &mut TestAppContext) -> Option<String> {
    cx.update(crate::notify::said_for_test).pop()
}

#[gpui_kit::test]
fn an_object_no_file_defines_says_so(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    let target = saveslot_core::RelationRef {
        database: NAME.into(),
        schema: "public".into(),
        name: "gone".into(),
        kind: saveslot_core::RelationKind::Table,
    };
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| {
            ws.open_relation(target, crate::tabs::SubView::Data, w, cx)
        })
    })
    .unwrap();
    assert_eq!(
        last_said(cx).as_deref(),
        Some("No file defines gone."),
        "a relation"
    );
    let routine = crate::sidebar::ObjectRef {
        database: NAME.into(),
        schema: "public".into(),
        name: "lost".into(),
        kind: ObjectKind::Function,
        id: ObjectId::path(["public", "function", "lost", "int"]),
    };
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| {
            ws.open_routine(RoutineTarget::Existing(routine), w, cx)
        })
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        last_said(cx).as_deref(),
        Some("No file defines lost."),
        "a routine"
    );
    assert_eq!(tab_count(cx, &c), 0);
}

/// The Files panel and a workspace know a file by its real path.
#[cfg(unix)]
#[gpui_kit::test]
fn a_file_of_a_folder_behind_a_link_opens_in_one_tab(cx: &mut TestAppContext) {
    let (real, links) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write(real.path(), "t.sql", SHOP);
    let link = links.path().join("db");
    std::os::unix::fs::symlink(real.path(), &link).unwrap();
    let c = connect_profile(
        cx,
        folder_profile(&link, EngineKind::Postgres),
        None,
        |_| {},
    );
    settled(cx, &c.conns);
    let file = fs::canonicalize(real.path()).unwrap().join("t.sql");
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.open_file(file, w, cx))
    })
    .unwrap();
    expect_place(cx, &c, "t.sql", 1);
    let t = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    enter(cx, &c, &t);
    expect_place(cx, &c, "t.sql", 5);
    assert_eq!(tab_count(cx, &c), 1);
}

#[gpui_kit::test]
fn an_open_file_keeps_its_unsaved_text(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", SHOP)], EngineKind::Postgres);
    let t = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    enter(cx, &c, &t);
    expect_place(cx, &c, "t.sql", 5);
    let q = front(cx, &c);
    let typed = SHOP.replace("name text", "name text, note text");
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| {
            q.editor
                .update(cx, |e, cx| e.set_value(typed.clone(), w, cx));
            q.set_caret(0, w, cx);
        })
    })
    .unwrap();
    expect_place(cx, &c, "t.sql", 1);
    enter(cx, &c, &t);
    expect_place(cx, &c, "t.sql", 5);
    assert_eq!(q.read_with(cx, |q, cx| q.draft_text(cx).0), typed);
    assert_eq!(tab_count(cx, &c), 1);
}

#[gpui_kit::test]
fn a_file_deleted_since_it_was_read_is_said_to_be_missing(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    let t = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    fs::remove_file(dir.path().join("t.sql")).unwrap();
    enter(cx, &c, &t);
    wait_for(cx, "the message", |cx| last_said(cx).is_some());
    let why = last_said(cx).unwrap();
    assert!(why.contains("t.sql: "), "{why}");
    assert_eq!(tab_count(cx, &c), 0);
}

#[gpui_kit::test]
fn a_trigger_and_a_partition_go_to_their_statements(cx: &mut TestAppContext) {
    let sql = "CREATE TABLE log (id int) PARTITION BY LIST (id);\n\
               CREATE TABLE log_1 PARTITION OF log FOR VALUES IN (1);\n\
               CREATE TABLE log_2 PARTITION OF log (CHECK (id > 0)) FOR VALUES IN (2);\n\
               CREATE TRIGGER noted AFTER INSERT ON log FOR EACH ROW EXECUTE FUNCTION f();\n";
    let (c, _dir) = open_folder(cx, &[("log.sql", sql)], EngineKind::Postgres);
    let log = row_id(
        cx,
        &c,
        NodeKind::Object(ObjectKind::PartitionedTable),
        "log",
    );
    c.sidebar.update(cx, |s, cx| s.toggle(&log, cx));
    let sections: Vec<String> = rows(cx, &c)
        .into_iter()
        .filter(|r| matches!(r.kind, NodeKind::Section(_)))
        .map(|r| r.id)
        .collect();
    for id in &sections {
        c.sidebar.update(cx, |s, cx| s.toggle(id, cx));
    }
    let trigger = row_id(cx, &c, NodeKind::Trigger, "noted");
    double_click(cx, &c, &trigger);
    expect_place(cx, &c, "log.sql", 4);
    let read = row_id(cx, &c, NodeKind::Partition, "log_1");
    double_click(cx, &c, &read);
    expect_place(cx, &c, "log.sql", 2);
    // Its statement was not read, so it is no object: the table it belongs to is shown.
    let unread = row_id(cx, &c, NodeKind::Partition, "log_2");
    double_click(cx, &c, &unread);
    expect_place(cx, &c, "log.sql", 1);
    assert_eq!(tab_count(cx, &c), 1);
}

#[gpui_kit::test]
fn search_and_go_to_definition_go_to_the_file_too(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", SHOP)], EngineKind::Postgres);
    let palette = cx
        .update_window(c.window, |_, w, cx| {
            c.ws.update(cx, |ws, cx| ws.open_search(PaletteTab::Objects, w, cx))
        })
        .unwrap();
    cx.update_window(c.window, |_, w, cx| {
        palette.update(cx, |p, cx| p.set_query_for_test("t", w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    let results = palette.read_with(cx, |p, _| p.results_for_test());
    let ix = results
        .iter()
        .position(|(title, target)| title == "t" && matches!(target, Target::Object(_)))
        .unwrap_or_else(|| panic!("t not found: {results:?}"));
    palette.update(cx, |p, cx| p.choose_for_test(ix, cx));
    expect_place(cx, &c, "t.sql", 5);

    let q = console(cx, &c, "SELECT name FROM t");
    for at in ["SELECT name FROM t".len(), "SELECT na".len()] {
        let tab = c.ws.read_with(cx, |w, _| {
            w.tabs
                .iter()
                .position(|t| t.query_view() == Some(&q))
                .unwrap()
        });
        c.ws.update(cx, |w, cx| w.select_tab(tab, cx));
        wait_for(cx, "go to definition", |cx| {
            cx.update_window(c.window, |_, w, cx| {
                q.update(cx, |q, cx| {
                    q.set_caret(at, w, cx);
                    q.go_to_declaration(w, cx)
                })
            })
            .unwrap();
            cx.run_until_parked();
            shown_file(cx, &c).is_some_and(|(name, line, _)| name == "t.sql" && line == 5)
        });
    }
}

/// The console or file in front.
fn front(cx: &mut TestAppContext, c: &Connected) -> Entity<QueryTab> {
    c.ws.read_with(cx, |w, _| {
        w.active
            .and_then(|a| w.tabs.get(a))
            .and_then(|t| t.query_view())
            .expect("a console or a file")
            .clone()
    })
}

/// A console in front holding `text`, once it has been analysed against the folder.
fn console(cx: &mut TestAppContext, c: &Connected, text: &str) -> Entity<QueryTab> {
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.new_default_query_tab(w, cx))
    })
    .unwrap();
    let q = front(cx, c);
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| {
            q.editor
                .update(cx, |e, cx| e.set_value(text.to_owned(), w, cx))
        })
    })
    .unwrap();
    wait_for(cx, "the analysis", |cx| {
        cx.executor().advance_clock(Duration::from_millis(150));
        q.read_with(cx, |q, _| q.analysis_is_current_for_test())
    });
    q
}

#[gpui_kit::test]
fn the_ddl_files_complete_against_the_folder(cx: &mut TestAppContext) {
    let files = [("t.sql", T), ("u.sql", "CREATE TABLE u (id int);\n")];
    let (c, _dir) = open_folder(cx, &files, EngineKind::Postgres);
    let sessions = c.conns.read_with(cx, |p, _| p.session_count());
    let t = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    enter(cx, &c, &t);
    expect_place(cx, &c, "t.sql", 1);
    let q = front(cx, &c);
    let sql = "SELECT * FROM ";
    wait_for(cx, "the other file's table", |cx| {
        cx.executor().advance_clock(Duration::from_millis(150));
        q.read_with(cx, |q, _| q.completions_for_test(sql, sql.len()))
            .iter()
            .any(|l| l == "u")
    });
    assert_eq!(c.conns.read_with(cx, |p, _| p.session_count()), sessions);
}

#[gpui_kit::test]
fn copy_ddl_works_without_a_server(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", SHOP)], EngineKind::Postgres);
    let id = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    let object = crate::sidebar::ObjectRef {
        database: NAME.into(),
        schema: "public".into(),
        name: "t".into(),
        kind: ObjectKind::Table,
        id: table_id("public", "t"),
    };
    assert!(id.ends_with("public.table.t."));
    c.sidebar
        .update(cx, |_, cx| cx.emit(SidebarEvent::CopyDdl(object)));
    wait_for(cx, "the clipboard", |cx| {
        cx.read_from_clipboard()
            .and_then(|c| c.text())
            .is_some_and(|t| t.contains("CREATE TABLE") && t.contains("name"))
    });
}

#[gpui_kit::test]
fn a_file_edited_since_it_was_read_still_opens(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", SHOP)], EngineKind::Postgres);
    let t = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    // Shorter than the place, and not read again yet.
    write(dir.path(), "t.sql", "-- gone");
    enter(cx, &c, &t);
    expect_place(cx, &c, "t.sql", 1);
    assert_eq!(shown_file(cx, &c).unwrap().2, "-- gone".len());
}

// ---- what needs a server ---------------------------------------------------------------------

const REFUSAL: &str = "Shop schema is a folder of DDL files, so nothing runs here.";

/// Every kind of row the explorer shows for a folder.
const EVERYTHING: &str = "CREATE TABLE t (id int PRIMARY KEY, n int);\n\
    CREATE INDEX t_n ON t (n);\n\
    CREATE VIEW v AS SELECT id FROM t;\n\
    CREATE SEQUENCE s;\n\
    CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1';\n";

/// A window on a new SQLite file, where everything is offered.
fn open_sqlite(cx: &mut TestAppContext) -> (Connected, TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let c = connect_profile(cx, sqlite_profile(dir.path()), None, |_| {});
    (c, dir)
}

fn sqlite_profile(dir: &Path) -> ConnectionProfile {
    let mut settings = SqliteSettings::new(dir.join("shop.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    ConnectionProfile::sqlite("shop.sqlite", settings)
}

/// Which of the elements marked `names` the window draws.
pub(crate) fn drawn(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    names: &[&'static str],
) -> Vec<&'static str> {
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    names
        .iter()
        .copied()
        .filter(|n| cx.debug_bounds(n).is_some())
        .collect()
}

/// Clicks the middle of the element marked `name`.
pub(crate) fn click(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    name: &'static str,
    button: MouseButton,
) {
    let mut cx = VisualTestContext::from_window(window, cx);
    cx.update(|w, _| w.refresh());
    cx.run_until_parked();
    let at = cx
        .debug_bounds(name)
        .unwrap_or_else(|| panic!("{name} is not drawn"))
        .center();
    cx.simulate_mouse_down(at, button, Modifiers::default());
    cx.simulate_mouse_up(at, button, Modifiers::default());
    cx.run_until_parked();
}

fn has_dialog(cx: &mut TestAppContext, c: &Connected) -> bool {
    cx.update_window(c.window, |_, w, cx| w.has_active_dialog(cx))
        .unwrap()
}

fn dispatch(cx: &mut TestAppContext, c: &Connected, action: &str) {
    cx.update_window(c.window, |_, w, cx| {
        let action = cx
            .build_action(&format!("saveslot::{action}"), None)
            .unwrap_or_else(|e| panic!("{action}: {e}"));
        w.dispatch_action(action, cx)
    })
    .unwrap();
    cx.run_until_parked();
}

/// The rows an action may be about: one of each kind.
fn one_row_of_each_kind(cx: &mut TestAppContext, c: &Connected) -> Vec<String> {
    for kind in [ObjectKind::View, ObjectKind::Sequence, ObjectKind::Function] {
        open_group(cx, c, kind);
    }
    let t = row_id(cx, c, NodeKind::Object(ObjectKind::Table), "t");
    c.sidebar.update(cx, |s, cx| s.toggle(&t, cx));
    // The groups under a table, whatever is shown of them.
    let folded: Vec<String> = rows(cx, c)
        .into_iter()
        .filter(|r| r.id.starts_with(&t) && r.expanded == Some(false))
        .map(|r| r.id)
        .collect();
    for id in folded {
        c.sidebar.update(cx, |s, cx| s.toggle(&id, cx));
    }
    let mut kinds: Vec<NodeKind> = Vec::new();
    let mut ids = Vec::new();
    for r in rows(cx, c) {
        if !kinds.contains(&r.kind) {
            kinds.push(r.kind);
            ids.push(r.id);
        }
    }
    for kind in [
        NodeKind::Database,
        NodeKind::Schema { system: false },
        NodeKind::Object(ObjectKind::Table),
        NodeKind::Object(ObjectKind::View),
        NodeKind::Object(ObjectKind::Function),
        NodeKind::Index,
        NodeKind::Column,
    ] {
        assert!(kinds.contains(&kind), "no {kind:?}: {kinds:?}");
    }
    ids
}

fn sessions(cx: &mut TestAppContext, c: &Connected) -> usize {
    c.conns.read_with(cx, |p, _| p.session_count())
}

#[gpui_kit::test]
fn no_menu_offers_what_needs_a_server(cx: &mut TestAppContext) {
    for kind in MenuKind::ALL {
        for (label, action) in ddl_menu_items(kind) {
            assert!(!needs_server(action), "{kind:?}: {label}");
        }
    }
    let schema: Vec<&str> = ddl_menu_items(MenuKind::Schema)
        .iter()
        .map(|(_, a)| *a)
        .collect();
    for action in [
        "CompareSchema",
        "ShowDiagram",
        "GenerateSql",
        "SaveSnapshot",
        "Refresh",
    ] {
        assert!(schema.contains(&action), "{action}");
    }

    // The menu a right click opens is that one: its first entry draws the diagram, where a
    // server's searches the data.
    let (c, _dir) = open_folder(cx, &[("t.sql", EVERYTHING)], EngineKind::Postgres);
    for (menu, action) in MenuKind::ALL.iter().flat_map(|k| ddl_menu_items(*k)) {
        cx.update(|cx| {
            cx.build_action(&format!("saveslot::{action}"), None)
                .unwrap_or_else(|e| panic!("{menu}: {e}"))
        });
    }
    let id = row_id(cx, &c, NodeKind::Schema { system: false }, "public");
    let marker: &'static str = format!("row-{id}").leak();
    click(cx, c.window, marker, MouseButton::Right);
    cx.simulate_keystrokes(c.window, "down enter");
    cx.run_until_parked();
    c.ws.read_with(cx, |w, _| {
        assert!(
            matches!(w.tabs.first().map(|t| &t.view), Some(TabView::Diagram(_))),
            "no diagram"
        )
    });
}

/// The native menu bar has no Reconnect while a folder is open.
#[test]
fn the_menu_bar_lists_only_what_works() {
    let actions = |runs: bool| -> Vec<String> {
        crate::menus(runs)
            .into_iter()
            .flat_map(|m| m.items)
            .filter_map(|item| match item {
                gpui_kit::MenuItem::Action { action, .. } => Some(action.name().to_owned()),
                _ => None,
            })
            .collect()
    };
    let gone: Vec<String> = actions(true)
        .into_iter()
        .filter(|a| !actions(false).contains(a))
        .collect();
    assert_eq!(gone, ["saveslot::Reconnect"]);
    for action in actions(false) {
        assert!(
            !needs_server(action.trim_start_matches("saveslot::")),
            "{action}"
        );
    }
}

fn offered_actions(cx: &mut TestAppContext, c: &Connected) -> Vec<&'static str> {
    let palette = cx
        .update_window(c.window, |_, w, cx| {
            c.ws.update(cx, |ws, cx| ws.open_search(PaletteTab::Actions, w, cx))
        })
        .unwrap();
    palette.read_with(cx, |p, _| p.actions_for_test())
}

#[gpui_kit::test]
fn find_action_lists_only_what_works(cx: &mut TestAppContext) {
    let (folder, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    let offered = offered_actions(cx, &folder);
    let wrong: Vec<_> = offered.iter().filter(|a| needs_server(a)).collect();
    assert!(wrong.is_empty(), "{wrong:?}");
    assert!(offered.contains(&"GenerateSql") && offered.contains(&"FormatSql"));

    let (sqlite, _dir) = open_sqlite(cx);
    let offered = offered_actions(cx, &sqlite);
    for action in NEEDS_SERVER.iter().filter(|a| !DATA_ACTIONS.contains(a)) {
        assert!(offered.contains(action), "{action}");
    }
}

#[gpui_kit::test]
fn a_console_on_a_folder_is_not_saved_as_a_run_configuration(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", EVERYTHING)], EngineKind::Postgres);
    dispatch(cx, &c, "NewQueryTab");
    assert_eq!(tab_count(cx, &c), 1);
    dispatch(cx, &c, "SaveAsRunConfiguration");
    assert!(!has_dialog(cx, &c));
    dispatch(cx, &c, "EditRunConfigurations");
    assert!(
        has_dialog(cx, &c),
        "those of other data sources can be edited"
    );
}

#[gpui_kit::test]
fn an_action_that_needs_a_server_does_nothing(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", EVERYTHING)], EngineKind::Postgres);
    let ids = one_row_of_each_kind(cx, &c);
    let actions = || NEEDS_SERVER.iter().filter(|a| !DATA_ACTIONS.contains(a));
    let count = sessions(cx, &c);
    for id in &ids {
        for action in actions() {
            cx.update_window(c.window, |_, w, cx| {
                c.sidebar.update(cx, |s, cx| {
                    s.select(id, cx);
                    let focus = s.focus_handle(cx);
                    w.focus(&focus, cx);
                })
            })
            .unwrap();
            dispatch(cx, &c, action);
            assert!(!has_dialog(cx, &c), "{action} on {id} opened a dialog");
            assert_eq!(tab_count(cx, &c), 0, "{action} on {id} opened a tab");
        }
    }

    // What acts on the chosen row says why it does not.
    let t = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    let v = row_id(cx, &c, NodeKind::Object(ObjectKind::View), "v");
    let schema = row_id(cx, &c, NodeKind::Schema { system: false }, "public");
    for (id, action) in [
        (&t, "OpenData"),
        (&t, "OpenStructure"),
        (&t, "OpenInfo"),
        (&t, "DropObject"),
        (&t, "ModifyTable"),
        (&t, "EditComment"),
        (&t, "NewSelectQuery"),
        (&t, "ExportRelation"),
        (&v, "ImportIntoTable"),
        (&v, "GenerateTestData"),
        (&schema, "NewTable"),
        (&schema, "SearchData"),
        (&schema, "ReadSchemaNames"),
        (&schema, "Reconnect"),
    ] {
        let before = cx.update(crate::notify::said_for_test).len();
        c.sidebar.update(cx, |s, cx| s.select(id, cx));
        dispatch(cx, &c, action);
        let said = cx.update(crate::notify::said_for_test);
        assert_eq!(said[before..], [REFUSAL], "{action} on {id}");
        assert_eq!(tab_count(cx, &c), 0, "{action} on {id}");
    }

    let q = console(cx, &c, "SELECT * FROM (SELECT 1) x");
    for action in actions() {
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| {
                q.set_caret("SELECT * FROM (SEL".len(), w, cx);
                let focus = q.focus_handle(cx);
                w.focus(&focus, cx);
            })
        })
        .unwrap();
        let before = cx.update(crate::notify::said_for_test).len();
        dispatch(cx, &c, action);
        assert!(!has_dialog(cx, &c), "{action} opened a dialog");
        assert_eq!(tab_count(cx, &c), 1, "{action} opened or closed a tab");
        let said = cx.update(crate::notify::said_for_test);
        assert!(
            said[before..].iter().all(|s| s == REFUSAL),
            "{action}: {said:?}"
        );
        // Escape has other uses in the editor, so stopping nothing says nothing.
        assert!(*action != "CancelQuery" || said.len() == before);
        assert!(q.read_with(cx, |q, _| !q.is_running() && !q.is_explaining_for_test()));
    }
    assert_eq!(sessions(cx, &c), count, "no session is opened");
}

/// What a console shows only where statements can run.
const RUNS: [&str; 6] = [
    "query-run",
    "query-run-all",
    "query-cancel",
    "query-database",
    "query-tx-mode",
    "query-plan",
];

#[gpui_kit::test]
fn a_console_has_no_run_and_says_why_when_asked(cx: &mut TestAppContext) {
    let (sqlite, _file) = open_sqlite(cx);
    console(cx, &sqlite, "SELECT 1");
    assert_eq!(drawn(cx, sqlite.window, &RUNS), RUNS);

    let (c, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    let count = sessions(cx, &c);
    let q = console(cx, &c, "SELECT * FROM (SELECT 1) x");
    assert_eq!(drawn(cx, c.window, &RUNS), [""; 0]);
    let stays = ["query-format", "query-schema"];
    assert_eq!(drawn(cx, c.window, &stays), stays);
    let promised = q.read_with(cx, |q, _| q.messages_for_test().join("\n"));
    assert!(!promised.contains("Ctrl+Enter"), "{promised}");

    type Ask = fn(&mut QueryTab, &mut Window, &mut Context<QueryTab>);
    let asks: [(&str, Ask); 8] = [
        ("run", |q, w, cx| q.run(RunScope::All, w, cx)),
        ("run one", |q, w, cx| q.run(RunScope::Statement, w, cx)),
        ("dry run", |q, w, cx| q.dry_run(RunScope::All, w, cx)),
        ("inner", |q, w, cx| q.run_inner_query(w, cx)),
        ("explain", |q, w, cx| q.explain(false, w, cx)),
        ("analyze", |q, w, cx| q.explain(true, w, cx)),
        ("commit", |q, w, cx| q.commit(w, cx)),
        ("rollback", |q, w, cx| q.rollback(w, cx)),
    ];
    // Also with nothing to run: that there is no server comes first.
    for text in ["SELECT 1", ""] {
        cx.update_window(c.window, |_, w, cx| {
            q.update(cx, |q, cx| {
                q.editor.update(cx, |e, cx| e.set_value(text, w, cx))
            })
        })
        .unwrap();
        for (name, ask) in asks {
            let before = cx.update(crate::notify::said_for_test).len();
            cx.update_window(c.window, |_, w, cx| q.update(cx, |q, cx| ask(q, w, cx)))
                .unwrap();
            cx.run_until_parked();
            let said = cx.update(crate::notify::said_for_test);
            assert_eq!(said[before..], [REFUSAL], "{name} of {text:?}");
        }
    }
    q.read_with(cx, |q, _| {
        assert!(!q.is_running() && !q.is_explaining_for_test())
    });
    assert_eq!(sessions(cx, &c), count);
}

/// Choosing a schema changes what names mean, not a session.
#[gpui_kit::test]
fn choosing_a_schema_sends_nothing(cx: &mut TestAppContext) {
    let files = [("t.sql", "CREATE SCHEMA a;\nCREATE TABLE a.in_a (id int);\n")];
    let (c, _dir) = open_folder(cx, &files, EngineKind::Postgres);
    let sql = "SELECT * FROM ";
    let q = console(cx, &c, sql);
    let said = cx.update(crate::notify::said_for_test).len();
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.set_schema("a".into(), w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    q.read_with(cx, |q, _| {
        assert_eq!(q.schema.as_deref(), Some("a"));
        assert_eq!(q.search_path_for_test(), ["a"]);
    });
    assert_eq!(cx.update(crate::notify::said_for_test).len(), said);
    wait_for(cx, "the schema's table", |cx| {
        cx.executor().advance_clock(Duration::from_millis(150));
        q.read_with(cx, |q, _| q.completions_for_test(sql, sql.len()))
            .iter()
            .any(|l| l == "in_a")
    });
}

/// "Create table …" opens the table dialog, which is for a server.
#[gpui_kit::test]
fn an_unknown_table_is_not_offered_to_be_created(cx: &mut TestAppContext) {
    let sql = "SELECT * FROM nope";
    let titles = |cx: &mut TestAppContext, c: &Connected| {
        let q = console(cx, c, sql);
        cx.read(|cx| QueryTab::code_actions_for_test(&q, sql.len() - 1, cx))
    };
    let (sqlite, _file) = open_sqlite(cx);
    wait_for(cx, "the structure", |cx| {
        matches!(phase(cx, &sqlite.conns), ModelPhase::Ready)
    });
    let there = titles(cx, &sqlite);
    assert!(there.iter().any(|t| t.contains("Create")), "{there:?}");
    let (c, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    let here = titles(cx, &c);
    assert!(!here.iter().any(|t| t.contains("Create")), "{here:?}");
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_mapped_script_completes_and_does_not_run(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    write(&root, "ddl/t.sql", T);
    write(&root, "q.sql", "SELECT * FROM nope;");
    let a = workspace_app(cx, &root, "ddl");
    let script = root.join("q.sql");
    cx.update(|cx| {
        crate::workspace_state::current(cx)
            .unwrap()
            .update(cx, |w, _| {
                let mapping = Mapping {
                    source: Some(w.open.doc.sources().0[0].id),
                    schema: Some("public".into()),
                    // As the server's is called: the folder is one database all the same.
                    database: Some("shop_production".into()),
                };
                w.set_mapping(&script, Some(mapping)).unwrap();
            })
    });

    // While another data source is connected.
    let db = tempfile::tempdir().unwrap();
    a.manager.update(cx, |m, cx| {
        m.connect_with(sqlite_profile(db.path()), None, cx)
    });
    let connected = |cx: &mut TestAppContext, name: &str| {
        wait_for(cx, name, |cx| {
            a.view.read_with(cx, |v, cx| {
                v.main_window
                    .as_ref()
                    .is_some_and(|w| w.read(cx).conns.read(cx).profile.name == name)
            })
        });
        let ws = a.view.read_with(cx, |v, _| v.main_window.clone().unwrap());
        let (sidebar, conns) = ws.read_with(cx, |w, _| (w.sidebar.clone(), w.conns.clone()));
        Connected {
            window: a.window,
            view: a.view.clone(),
            ws,
            sidebar,
            conns,
        }
    };
    let c = connected(cx, "shop.sqlite");
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |m, cx| m.open_file(script.clone(), w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    let q = front(cx, &c);
    assert_eq!(
        q.read_with(cx, |q, cx| q.mapped_elsewhere(cx)).as_deref(),
        Some(NAME),
        "the banner names the folder"
    );
    assert_eq!(
        q.read_with(cx, |q, cx| q.elsewhere_text(cx)).as_deref(),
        Some("This file is for Shop schema, a folder of DDL files."),
        "there is nothing to run it on"
    );
    click(cx, c.window, "switch-source", MouseButton::Left);
    assert!(has_dialog(cx, &c), "disconnecting is asked first");
    crate::keymap_ui_tests::say_yes(cx, c.window);

    // The folder opens with the file.
    let c = connected(cx, NAME);
    settled(cx, &c.conns);
    wait_for(cx, "the file", |cx| {
        shown_file(cx, &c).is_some_and(|(name, ..)| name == "q.sql")
    });
    assert!(drawn(cx, c.window, &["switch-source"]).is_empty());
    let count = sessions(cx, &c);
    let q = front(cx, &c);
    assert_eq!(
        q.read_with(cx, |q, _| q.schema.clone()).as_deref(),
        Some("public")
    );
    let sql = "SELECT * FROM ";
    wait_for(cx, "completion and the unknown table", |cx| {
        cx.executor().advance_clock(Duration::from_millis(150));
        q.read_with(cx, |q, _| {
            q.completions_for_test(sql, sql.len())
                .iter()
                .any(|l| l == "t")
                && q.problems().iter().any(|p| {
                    p.severity == saveslot_lang::Severity::Error && p.message.contains("nope")
                })
        })
    });
    cx.update_window(c.window, |_, w, cx| {
        q.update(cx, |q, cx| q.run(RunScope::All, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(last_said(cx).as_deref(), Some(REFUSAL));
    // The notice says why, so Output does not say it again.
    let log = q.read_with(cx, |q, _| q.messages_for_test().join("\n"));
    assert!(!log.contains("Schema public"), "{log}");
    assert_eq!(log, crate::i18n::t!("ddl-folder-ready"));
    assert_eq!(sessions(cx, &c), count);
}

#[gpui_kit::test]
fn the_title_bar_offers_to_run_only_where_something_can(cx: &mut TestAppContext) {
    let (sqlite, _file) = open_sqlite(cx);
    let menu = ["title-run-menu"];
    assert_eq!(drawn(cx, sqlite.window, &menu), menu);
    let (c, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    assert_eq!(drawn(cx, c.window, &menu), [""; 0]);
}

#[gpui_kit::test]
fn the_status_bar_names_the_folder_and_its_dialect(cx: &mut TestAppContext) {
    let items = [
        "status-health",
        "status-file",
        "status-read-only",
        "services",
        "title-read-only",
    ];
    for dialect in EngineKind::ALL {
        let (c, _dir) = open_folder(cx, &[("t.sql", T)], dialect);
        assert_eq!(
            c.ws.read_with(cx, |w, cx| w.server_label(cx)),
            format!("DDL folder · {}", dialect.display_name())
        );
        assert_eq!(drawn(cx, c.window, &["status-server"]), ["status-server"]);
        assert_eq!(drawn(cx, c.window, &items), [""; 0], "{dialect:?}");
        assert_eq!(c.conns.read_with(cx, |p, _| p.latency), None);
    }

    let dir = tempfile::tempdir().unwrap();
    let mut read_only = sqlite_profile(dir.path());
    drop(connect_profile(cx, read_only.clone(), None, |_| {}));
    read_only.read_only = true;
    read_only.sqlite.as_mut().unwrap().open_mode = SqliteOpenMode::ReadOnly;
    let c = connect_profile(cx, read_only, None, |_| {});
    assert_eq!(drawn(cx, c.window, &items), items);
    let label = c.ws.read_with(cx, |w, cx| w.server_label(cx));
    assert!(label.starts_with("SQLite 3"), "{label}");
}

#[gpui_kit::test]
fn diagram_generator_and_dependencies_open(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", EVERYTHING)], EngineKind::Postgres);
    let (database, schema) = (NAME.to_owned(), "public".to_owned());
    let t = crate::sidebar::ObjectRef {
        database: database.clone(),
        schema: schema.clone(),
        name: "t".into(),
        kind: ObjectKind::Table,
        id: table_id("public", "t"),
    };
    let said = cx.update(crate::notify::said_for_test).len();
    let send = |cx: &mut TestAppContext, ev: SidebarEvent| {
        c.sidebar.update(cx, |_, cx| cx.emit(ev));
        cx.run_until_parked();
    };
    send(cx, SidebarEvent::ShowDependencies(t));
    let deps = c.ws.read_with(cx, |w, _| match &w.tabs[0].view {
        TabView::Deps(d) => d.clone(),
        _ => panic!("no dependencies"),
    });
    let (_, used_by) = deps.read_with(cx, |d, _| d.labels_for_test());
    assert!(used_by.iter().any(|l| l.contains('v')), "{used_by:?}");

    send(
        cx,
        SidebarEvent::ShowDiagram {
            database: database.clone(),
            schema: schema.clone(),
            table: None,
        },
    );
    // Rows need a server; the structure is the file.
    let buttons = ["diagram-data", "diagram-structure"];
    assert_eq!(drawn(cx, c.window, &buttons), ["diagram-structure"]);

    send(
        cx,
        SidebarEvent::GenerateSql {
            database,
            schema,
            only: None,
        },
    );
    assert_eq!(tab_count(cx, &c), 3);
    assert_eq!(cx.update(crate::notify::said_for_test).len(), said);
    let tab = c.ws.read_with(cx, |w, _| match &w.tabs[2].view {
        TabView::Generate(g) => g.clone(),
        _ => panic!("no generator"),
    });
    wait_for(cx, "the script", |cx| {
        tab.read_with(cx, |g, _| {
            g.text_for_test()
                .is_some_and(|t| t.contains("CREATE TABLE") && t.contains("CREATE VIEW"))
        })
    });
    let choices = [
        "generate-owners",
        "generate-comments",
        "generate-data-None",
        "generate-data-INSERT",
    ];
    assert_eq!(drawn(cx, c.window, &choices), choices[..2]);

    // Saving writes the file without a session of its own, and leaves the shared one open.
    let count = sessions(cx, &c);
    let out = dir.path().join("out.txt");
    tab.update(cx, |g, cx| g.save_for_test(&out, cx));
    wait_for(cx, "the saved script", |cx| {
        tab.read_with(cx, |g, _| g.outcome_for_test().is_some())
    });
    let outcome = tab.read_with(cx, |g, _| g.outcome_for_test());
    assert!(matches!(outcome, Some(Ok(_))), "{outcome:?}");
    assert!(fs::read_to_string(&out).unwrap().contains("CREATE TABLE"));
    assert_eq!(sessions(cx, &c), count);
    assert_eq!(session_tables(cx, &c.conns, NAME), ["t", "v"]);
}

#[gpui_kit::test]
fn find_usages_has_no_rename_in_the_database(cx: &mut TestAppContext) {
    let buttons = ["usages-rename", "usages-copy"];
    let (c, _dir) = open_folder(cx, &[("t.sql", EVERYTHING)], EngineKind::Postgres);
    let t = row_id(cx, &c, NodeKind::Object(ObjectKind::Table), "t");
    c.sidebar.update(cx, |s, cx| s.select(&t, cx));
    cx.update_window(c.window, |_, w, cx| {
        let focus = c.sidebar.read(cx).focus_handle(cx);
        w.focus(&focus, cx)
    })
    .unwrap();
    dispatch(cx, &c, "FindUsages");
    assert!(has_dialog(cx, &c));
    assert_eq!(drawn(cx, c.window, &buttons), ["usages-copy"]);

    let target = UsagesTarget {
        database: NAME.into(),
        schema: "public".into(),
        target: UsageTarget::Object {
            id: table_id("public", "t"),
            name: "t".into(),
        },
        label: "public.t".into(),
    };
    let conns = c.conns.clone();
    let d = cx
        .update_window(c.window, |_, w, cx| {
            open_usages_dialog(conns, target, Vec::new(), w, cx)
        })
        .unwrap();
    d.read_with(cx, |d, _| {
        assert_eq!(
            d.object_note(),
            "as read from the DDL files, not changed here"
        );
        assert_eq!(
            d.scope_note(),
            "Open tabs, every file of the workspace and the objects read from the DDL files"
        );
    });
}

/// Nothing is applied to a folder, so a production colour warns of no confirmation.
#[gpui_kit::test]
fn a_production_folder_does_not_speak_of_confirming_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut p = folder_profile(dir.path(), EngineKind::Postgres);
    p.color = EnvTag::Prod;
    let c = connect_profile(cx, p, None, |_| {});
    assert_eq!(
        c.ws.read_with(cx, |w, cx| w.env_tip(cx)),
        "Environment of Shop schema"
    );
}

/// A copy goes to a server or a file, never into a folder.
#[gpui_kit::test]
fn a_folder_is_not_offered_to_copy_to(cx: &mut TestAppContext) {
    let (c, dir) = open_sqlite(cx);
    let mut other = sqlite_profile(dir.path());
    other.name = "other".into();
    let folder = folder_profile(dir.path(), EngineKind::Postgres);
    cx.update(|cx| {
        cx.global::<AppState>()
            .store
            .save_connections(&[folder, other], &[])
            .unwrap()
    });
    let tables = vec![saveslot_core::RelationRef {
        database: "main".into(),
        schema: "main".into(),
        name: "t".into(),
        kind: saveslot_core::RelationKind::Table,
    }];
    let source = CopySource::Tables {
        schema: "main".into(),
        tables,
    };
    let req = cx.read(|cx| crate::copy_dialog::request_for(&c.conns, "main", source, None, cx));
    let d = cx
        .update_window(c.window, |_, w, cx| {
            crate::copy_dialog::open_copy_dialog(req, w, cx)
        })
        .unwrap();
    wait_for(cx, "the saved connections", |cx| {
        d.read_with(cx, |d, _| d.target_names_for_test().len() > 1)
    });
    assert_eq!(
        d.read_with(cx, |d, _| d.target_names_for_test()),
        ["shop.sqlite", "other"]
    );
}

/// The consoles of a profile are kept: they come back, and nothing runs.
#[gpui_kit::test]
fn a_console_of_an_earlier_session_comes_back(cx: &mut TestAppContext) {
    setup(cx);
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "t.sql", T);
    let profile = folder_profile(dir.path(), EngineKind::Postgres);
    let (window, view) = open(cx);
    let manager = view.read_with(cx, |v, _| v.connections.clone());
    let connect = |cx: &mut TestAppContext| {
        manager.update(cx, |m, cx| m.connect_with(profile.clone(), None, cx));
        wait_for(cx, "main window", |cx| {
            view.read_with(cx, |v, _| v.main_window.is_some())
        });
        let ws = view.read_with(cx, |v, _| v.main_window.clone().unwrap());
        let (sidebar, conns) = ws.read_with(cx, |w, _| (w.sidebar.clone(), w.conns.clone()));
        settled(cx, &conns);
        Connected {
            window,
            view: view.clone(),
            ws,
            sidebar,
            conns,
        }
    };
    let c = connect(cx);
    console(cx, &c, "SELECT id FROM t");
    cx.update_window(window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.save_drafts(cx));
        view.update(cx, |v, cx| v.close_main_window(w, cx))
    })
    .unwrap();

    // One more from when the profile was a server connection with a database of another name.
    cx.update(|cx| {
        DraftStore::new(cx.global::<AppState>().db.clone())
            .save(&Draft {
                profile_id: profile.id.to_string(),
                slot: 99,
                database: "on_a_server".into(),
                title: "older".into(),
                text: "SELECT * FROM ".into(),
                caret: 0,
            })
            .unwrap()
    });

    let before = cx.update(crate::notify::said_for_test).len();
    let c = connect(cx);
    assert_eq!(c.ws.read_with(cx, |w, _| w.restored_consoles), 2);
    let q = front(cx, &c);
    q.read_with(cx, |q, cx| {
        assert_eq!(q.draft_text(cx).0, "SELECT id FROM t");
        assert!(!q.is_running());
    });
    let said = cx.update(crate::notify::said_for_test);
    assert_eq!(said.len(), before + 1);
    assert!(said[before].contains("2 consoles"), "{said:?}");
    assert_eq!(sessions(cx, &c), 1);

    let older =
        c.ws.read_with(cx, |w, _| w.tabs[1].query_view().unwrap().clone());
    let sql = "SELECT * FROM ";
    wait_for(cx, "the folder's table in the older console", |cx| {
        cx.executor().advance_clock(Duration::from_millis(150));
        older
            .read_with(cx, |q, _| q.completions_for_test(sql, sql.len()))
            .iter()
            .any(|l| l == "t")
    });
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

const AGGREGATE: &str = "CREATE TABLE t (id int);\n\nCREATE AGGREGATE agg (int) (sfunc = int4pl, stype = int);\nINSERT INTO t VALUES (1);\n";

fn problems(cx: &mut TestAppContext, c: &Connected) -> Entity<DdlProblemsTab> {
    c.ws.read_with(cx, |w, _| {
        w.tabs
            .iter()
            .find_map(|t| match &t.view {
                TabView::Problems(p) => Some(p.clone()),
                _ => None,
            })
            .expect("a Problems tab")
    })
}

fn listed(cx: &mut TestAppContext, c: &Connected) -> Vec<String> {
    problems(cx, c).read_with(cx, |p, _| p.rows_for_test())
}

/// Opens the tab by its action, as Find Action does.
fn show_problems(cx: &mut TestAppContext, c: &Connected) {
    cx.update_window(c.window, |_, w, cx| {
        c.ws.update(cx, |ws, cx| ws.open_problems(w, cx))
    })
    .unwrap();
    // Keys go to what is on the screen.
    drawn(cx, c.window, &[]);
}

fn count_in_status_bar(cx: &mut TestAppContext, c: &Connected) -> Option<String> {
    let text = c.ws.read_with(cx, |w, cx| w.problems_label(cx));
    let shown = !drawn(cx, c.window, &["status-problems"]).is_empty();
    assert_eq!(shown, text.is_some());
    text
}

#[gpui_kit::test]
fn what_was_not_read_is_listed_with_its_place(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "a.sql", AGGREGATE);
    write(dir.path(), "b.sql", b"CREATE TABLE caf\xe9 (id int);");
    let c = connect_profile(
        cx,
        folder_profile(dir.path(), EngineKind::Postgres),
        None,
        |_| {},
    );
    settled(cx, &c.conns);
    assert_eq!(count_in_status_bar(cx, &c).as_deref(), Some("2 not read"));

    click(cx, c.window, "status-problems", MouseButton::Left);
    let rows = listed(cx, &c);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(
        rows[0].starts_with("Not read a.sql:3 ") && rows[0].contains("CREATE AGGREGATE agg"),
        "{rows:?}"
    );
    assert!(
        rows[1].starts_with("Not read b.sql ") && rows[1].contains("UTF-8"),
        "{rows:?}"
    );

    click(cx, c.window, "show-skipped", MouseButton::Left);
    let rows = listed(cx, &c);
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(
        rows[1].starts_with("Skipped a.sql:4 ") && rows[1].contains("INSERT INTO t"),
        "{rows:?}"
    );
    assert_eq!(count_in_status_bar(cx, &c).as_deref(), Some("2 not read"));

    click(cx, c.window, "problem-row-0", MouseButton::Left);
    wait_for(cx, "the file", |cx| shown_file(cx, &c).is_some());
    expect_place(cx, &c, "a.sql", 3);
    // One tab, which keeps its switch.
    click(cx, c.window, "status-problems", MouseButton::Left);
    assert_eq!(tab_count(cx, &c), 2);
    assert_eq!(listed(cx, &c).len(), 3);
}

#[gpui_kit::test]
fn problems_follow_the_files(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("a.sql", AGGREGATE)], EngineKind::Postgres);
    show_problems(cx, &c);
    assert_eq!(listed(cx, &c).len(), 1);
    click(cx, c.window, "show-skipped", MouseButton::Left);
    assert_eq!(listed(cx, &c).len(), 2);
    // The switch stays as it is when the files are read again.
    write(dir.path(), "a.sql", format!("\n{AGGREGATE}"));
    follow(cx, "the new line", |cx| {
        listed(cx, &c)[0].contains("a.sql:4")
    });
    assert_eq!(listed(cx, &c).len(), 2);
    click(cx, c.window, "show-skipped", MouseButton::Left);
    assert_eq!(listed(cx, &c).len(), 1);
    let message = |cx: &mut TestAppContext| problems(cx, &c).read_with(cx, |p, cx| p.message(cx));

    write(
        dir.path(),
        "a.sql",
        "CREATE TABLE t (id int);\nINSERT INTO t VALUES (1);\n",
    );
    follow(cx, "the row to go", |cx| listed(cx, &c).is_empty());
    assert_eq!(count_in_status_bar(cx, &c), None);
    assert_eq!(
        message(cx).as_deref(),
        Some(
            "Nothing is missing. 1 statement was skipped on purpose; turn on Show skipped to see it."
        )
    );

    write(dir.path(), "a.sql", "CREATE TABLE t (id int);\n");
    follow(cx, "nothing skipped", |cx| {
        message(cx).as_deref() == Some("Everything in this folder was read.")
    });
}

#[gpui_kit::test]
fn the_problems_list_works_by_keyboard_and_keeps_its_row(cx: &mut TestAppContext) {
    let text = "CREATE TABLE t (id int);\nCREATE AGGREGATE one (int) (sfunc = f, stype = int);\nCREATE AGGREGATE two (int) (sfunc = f, stype = int);\n";
    let (c, dir) = open_folder(cx, &[("a.sql", text)], EngineKind::Postgres);
    quiet(cx, &c.conns);
    show_problems(cx, &c);
    let selected =
        |cx: &mut TestAppContext| problems(cx, &c).read_with(cx, |p, _| p.selected_for_test());
    assert_eq!(selected(cx), None);
    cx.simulate_keystrokes(c.window, "down down down up down");
    assert_eq!(selected(cx), Some(1));

    // The row moves down the file, and is the same report.
    write(dir.path(), "a.sql", format!("-- a\n\n{text}"));
    follow(cx, "the new lines", |cx| {
        listed(cx, &c)[0].contains("a.sql:4")
    });
    assert_eq!(selected(cx), Some(1));
    cx.simulate_keystrokes(c.window, "enter");
    wait_for(cx, "the file", |cx| shown_file(cx, &c).is_some());
    expect_place(cx, &c, "a.sql", 5);
}

#[gpui_kit::test]
fn a_problem_without_a_place_does_not_open_anything(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "a.sql",
        "CREATE TABLE t (id int REFERENCES gone (id));\n",
    );
    let mut p = folder_profile(dir.path(), EngineKind::Postgres);
    p.ddl.as_mut().unwrap().read_first = vec!["types".into()];
    let c = connect_profile(cx, p, None, |_| {});
    settled(cx, &c.conns);
    show_problems(cx, &c);
    let rows = listed(cx, &c);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(rows[0].starts_with("Not read types "), "{rows:?}");
    assert!(
        rows[1].contains("public.t refers to public.gone, which no file defines"),
        "{rows:?}"
    );
    let said = cx.update(crate::notify::said_for_test).len();
    for row in ["problem-row-0", "problem-row-1"] {
        click(cx, c.window, row, MouseButton::Left);
    }
    cx.simulate_keystrokes(c.window, "enter");
    cx.run_until_parked();
    assert_eq!(tab_count(cx, &c), 1);
    assert_eq!(cx.update(crate::notify::said_for_test).len(), said);
}

#[gpui_kit::test]
fn with_nothing_wrong_the_status_bar_shows_no_count(cx: &mut TestAppContext) {
    let (c, _dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    assert_eq!(count_in_status_bar(cx, &c), None);
    // Skipped statements can be reached all the same.
    assert!(offered_actions(cx, &c).contains(&"ShowProblems"));
    cx.simulate_keystrokes(c.window, "escape");
    show_problems(cx, &c);
    show_problems(cx, &c);
    assert_eq!(tab_count(cx, &c), 1);
    let message = problems(cx, &c).read_with(cx, |p, cx| p.message(cx));
    assert_eq!(
        message.as_deref(),
        Some("Everything in this folder was read.")
    );

    let (sqlite, _dir) = open_sqlite(cx);
    assert!(!offered_actions(cx, &sqlite).contains(&"ShowProblems"));
    show_problems(cx, &sqlite);
    assert_eq!(tab_count(cx, &sqlite), 0);
}

/// A report may name a link, and a link may lead anywhere.
#[cfg(unix)]
#[gpui_kit::test]
fn a_problem_that_leads_out_of_the_folder_is_not_opened(cx: &mut TestAppContext) {
    let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write(outside.path(), "secret.sql", T);
    std::os::unix::fs::symlink(outside.path().join("secret.sql"), dir.path().join("l.sql"))
        .unwrap();
    let c = connect_profile(
        cx,
        folder_profile(dir.path(), EngineKind::Postgres),
        None,
        |_| {},
    );
    settled(cx, &c.conns);
    show_problems(cx, &c);
    click(cx, c.window, "problem-row-0", MouseButton::Left);
    wait_for(cx, "the refusal", |cx| {
        last_said(cx).is_some_and(|m| m.contains("leads outside the folder"))
    });
    assert_eq!(tab_count(cx, &c), 1);
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_problem_about_a_link_to_a_folder_is_not_opened(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "tables/t.sql", T);
    std::os::unix::fs::symlink(dir.path().join("tables"), dir.path().join("l.sql")).unwrap();
    let c = connect_profile(
        cx,
        folder_profile(dir.path(), EngineKind::Postgres),
        None,
        |_| {},
    );
    settled(cx, &c.conns);
    show_problems(cx, &c);
    click(cx, c.window, "problem-row-0", MouseButton::Left);
    wait_for(cx, "the refusal", |cx| {
        last_said(cx).is_some_and(|m| m.contains("l.sql is not a file"))
    });
    assert_eq!(tab_count(cx, &c), 1);
}

impl App {
    /// The main window, once the folder it is connected to was read.
    fn connected(&self, cx: &mut TestAppContext) -> Connected {
        let ws = self
            .view
            .read_with(cx, |v, _| v.main_window.clone().unwrap());
        let c = Connected {
            window: self.window,
            view: self.view.clone(),
            sidebar: ws.read_with(cx, |w, _| w.sidebar.clone()),
            conns: ws.read_with(cx, |w, _| w.conns.clone()),
            ws,
        };
        settled(cx, &c.conns);
        c
    }
}

fn compared(
    cx: &mut TestAppContext,
    tab: &Entity<SchemaCompareTab>,
) -> Result<Vec<(String, bool)>, String> {
    tab.update(cx, |t, cx| t.compare_for_test(cx));
    wait_for(cx, "the comparison", |cx| {
        tab.read_with(cx, |t, _| t.result_for_test().is_some())
    });
    tab.read_with(cx, |t, _| t.result_for_test()).unwrap()
}

/// Opens Compare schema… on `schema` of the window's data source.
fn open_compare(cx: &mut TestAppContext, c: &Connected, schema: &str) -> Entity<SchemaCompareTab> {
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    let schema = schema.to_owned();
    c.sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::CompareSchema { database, schema })
    });
    cx.run_until_parked();
    c.ws.read_with(cx, |w, _| match &w.tabs.last().unwrap().view {
        TabView::Compare(tab) => tab.clone(),
        _ => panic!("no compare tab"),
    })
}

const MIGRATION: [&str; 3] = ["migration-copy", "migration-console", "migration-save"];

#[gpui_kit::test]
fn a_folder_is_compared_with_its_snapshot_from_its_own_window(cx: &mut TestAppContext) {
    // The aggregate is not read, whatever the folder is compared with.
    let (c, dir) = open_folder(cx, &[("a.sql", AGGREGATE)], EngineKind::Postgres);
    let database = c.conns.read_with(cx, |p, _| p.primary_database());
    c.sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::SaveSnapshot {
            database,
            schema: "public".into(),
        })
    });
    let snapshots =
        cx.read(|cx| saveslot_store::ModelSnapshots::new(cx.global::<AppState>().db.clone()));
    wait_for(cx, "the snapshot", |_| snapshots.list().unwrap().len() == 1);

    let changed = AGGREGATE.replace("(id int);", "(id int, added int);");
    write(dir.path(), "a.sql", changed);
    follow(cx, "the new column", |cx| {
        let m = model(cx, &c.conns);
        format!("{m:?}").contains("added")
    });
    let tab = open_compare(cx, &c, "public");
    cx.update_window(c.window, |_, w, cx| {
        tab.update(cx, |t, cx| t.set_snapshot_for_test(1, 0, w, cx))
    })
    .unwrap();
    let found = compared(cx, &tab).unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].0.contains("added"), "{found:?}");
    let unread = tab.read_with(cx, |t, _| t.reports_for_test());
    assert!(
        unread.len() == 1 && unread[0].starts_with("a.sql:3: "),
        "{unread:?}"
    );
    // Neither side is a database, whichever is changed.
    for forward in [true, false] {
        tab.update(cx, |t, cx| t.set_direction_for_test(forward, cx));
        let script = tab.read_with(cx, |t, _| t.script_for_test()).unwrap();
        assert!(script.contains(&format!("DDL source {NAME}")), "{script}");
        assert_eq!(
            drawn(cx, c.window, &MIGRATION),
            ["migration-copy", "migration-save"]
        );
    }
}

/// The window of a folder with `files`, in the list with another one, "Wanted", with `wanted`.
fn beside_another(
    cx: &mut TestAppContext,
    dialect: EngineKind,
    files: &str,
    wanted: &str,
) -> (Connected, ConnectionProfile, [TempDir; 2]) {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    write(dirs[0].path(), "a.sql", files);
    write(dirs[1].path(), "a.sql", wanted);
    let own = folder_profile(dirs[0].path(), dialect);
    let mut other = folder_profile(dirs[1].path(), dialect);
    other.name = "Wanted".into();
    let a = app(cx, vec![own.clone()]);
    cx.read(|cx| {
        cx.global::<AppState>()
            .store
            .save_connections(&[own, other.clone()], &[])
    })
    .unwrap();
    a.connect_selected(cx);
    (a.connected(cx), other, dirs)
}

#[gpui_kit::test]
fn a_folder_is_compared_with_another_one_and_not_offered_itself(cx: &mut TestAppContext) {
    let (c, wanted, dirs) = beside_another(
        cx,
        EngineKind::Postgres,
        AGGREGATE,
        &AGGREGATE.replace("INSERT", "?"),
    );
    let tab = open_compare(cx, &c, "public");
    assert_eq!(
        tab.read_with(cx, |t, _| t.sources_for_test()),
        [format!("Wanted · {}", dirs[1].path().display())]
    );
    tab.update(cx, |t, cx| t.set_source_for_test(1, &wanted, cx));
    assert_eq!(compared(cx, &tab), Ok(Vec::new()));
    // The files of the two are told apart.
    let unread = tab.read_with(cx, |t, _| t.reports_for_test());
    let starts = ["Left: a.sql:3: ", "Right: a.sql:3: ", "Right: a.sql:4: "];
    assert_eq!(unread.len(), starts.len(), "{unread:?}");
    for (line, start) in unread.iter().zip(starts) {
        assert!(line.starts_with(start), "{unread:?}");
    }
}

/// The folder's session can do nothing, but the script is for a database that can: an indexed
/// column's type is changed in place, which CockroachDB can do and not every version could.
#[gpui_kit::test]
fn a_script_for_a_folder_is_one_for_a_database_of_its_dialect(cx: &mut TestAppContext) {
    let files = "CREATE TABLE t (id int PRIMARY KEY, n int4);\nCREATE INDEX t_n ON t (n);\n";
    let (c, wanted, _dirs) = beside_another(
        cx,
        EngineKind::Cockroach,
        files,
        &files.replace("n int4", "n text"),
    );
    let tab = open_compare(cx, &c, "public");
    tab.update(cx, |t, cx| t.set_source_for_test(1, &wanted, cx));
    assert_eq!(compared(cx, &tab).map(|found| found.len()), Ok(1));
    tab.update(cx, |t, cx| t.tick_all_for_test(cx));
    let script = tab.read_with(cx, |t, _| t.script_for_test());
    assert!(
        script
            .as_deref()
            .is_some_and(|s| s.contains("ALTER COLUMN \"n\" TYPE text")),
        "{script:?}"
    );
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_workspace_folder_that_comes_to_lead_out_is_not_compared(cx: &mut TestAppContext) {
    let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    write(dir.path(), "db/t.sql", T);
    write(outside.path(), "t.sql", T);
    let a = workspace_app(cx, dir.path(), "db");
    let shared = a.manager.read_with(cx, |m, _| m.profiles[0].clone());
    let own = tempfile::tempdir().unwrap();
    write(own.path(), "t.sql", T);
    a.manager.update(cx, |m, cx| {
        m.connect_with(folder_profile(own.path(), EngineKind::Postgres), None, cx)
    });
    wait_for(cx, "main window", |cx| {
        a.view
            .read_with(cx, |v, _| matches!(v.screen, Screen::MainWindow))
    });
    let c = a.connected(cx);
    let tab = open_compare(cx, &c, "public");
    tab.update(cx, |t, cx| t.set_source_for_test(1, &shared, cx));
    assert_eq!(compared(cx, &tab), Ok(Vec::new()));

    fs::rename(dir.path().join("db"), dir.path().join("moved")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("db")).unwrap();
    let why = compared(cx, &tab).unwrap_err();
    assert!(why.contains("outside the workspace"), "{why}");
}

/// Puts `p` among the saved connections, where compare looks for folders.
fn save(cx: &mut TestAppContext, p: &ConnectionProfile) {
    cx.read(|cx| {
        cx.global::<AppState>()
            .store
            .save_connections(std::slice::from_ref(p), &[])
    })
    .unwrap();
}

/// Connecting refuses it; a comparison must not read it from wherever SaveSlot was started.
#[gpui_kit::test]
fn a_saved_folder_with_a_relative_path_is_not_compared(cx: &mut TestAppContext) {
    let (c, dir) = open_folder(cx, &[("t.sql", T)], EngineKind::Postgres);
    let mut wanted = folder_profile(dir.path(), EngineKind::Postgres);
    wanted.name = "Wanted".into();
    // There is such a folder where the tests run.
    wanted.ddl.as_mut().unwrap().path = "src".into();
    save(cx, &wanted);
    let tab = open_compare(cx, &c, "public");
    tab.update(cx, |t, cx| t.set_source_for_test(1, &wanted, cx));
    let why = compared(cx, &tab).unwrap_err();
    assert_eq!(why, wanted.validate().unwrap_err().to_string());
    assert!(why.contains("full path"), "{why}");
}

/// On MySQL and MariaDB a schema is a database, which may be named otherwise than the one the
/// files were written for.
#[gpui_kit::test]
fn a_folder_of_another_schema_says_how_to_compare_it_anyway(cx: &mut TestAppContext) {
    for dialect in [EngineKind::MySql, EngineKind::MariaDb] {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        for dir in &dirs {
            write(dir.path(), "a.sql", T);
        }
        let mut own = folder_profile(dirs[0].path(), dialect);
        own.ddl.as_mut().unwrap().schema = Some("shop_dev".into());
        let c = connect_profile(cx, own, None, |_| {});
        settled(cx, &c.conns);
        let mut wanted = folder_profile(dirs[1].path(), dialect);
        wanted.name = "Wanted".into();
        save(cx, &wanted);

        let tab = open_compare(cx, &c, "shop_dev");
        tab.update(cx, |t, cx| t.set_source_for_test(1, &wanted, cx));
        let why = compared(cx, &tab).unwrap_err();
        assert!(
            why.contains("define nothing in the schema shop_dev"),
            "{why}"
        );
        assert!(why.contains("choose DDL files"), "{why}");
        // What it says to do works.
        tab.update(cx, |t, cx| t.set_folder_for_test(1, dirs[1].path(), cx));
        assert_eq!(compared(cx, &tab), Ok(Vec::new()), "{dialect:?}");
    }
}
