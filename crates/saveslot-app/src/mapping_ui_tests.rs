//! A file's data source, database and schema (ADR-085): inherited from folders, stored in
//! `workspace.toml`, and a file mapped elsewhere does not run on the connection you are on.

use std::fs;
use std::path::PathBuf;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::ConnectionProfile;
use saveslot_core::workspace::Mapping;
use saveslot_model::{
    Body, Column, DatabaseModel, Level, Object, ObjectId, ObjectKind, SchemaModel, TableBody,
};
use saveslot_pg::SessionHandle;
use uuid::Uuid;

use crate::files_ui_tests::{Files, files_app};
use crate::keymap_ui_tests::say_yes;
use crate::query_tab::{QueryTab, RunScope};
use crate::state::AppState;
use crate::workspace_state;

struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    /// `a.sql` and `sub/q.sql`.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.sql"), "select 1;").unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/q.sql"), "select 2;").unwrap();
        Self { dir }
    }

    fn path(&self, rel: &str) -> PathBuf {
        fs::canonicalize(self.dir.path()).unwrap().join(rel)
    }
}

/// A data source of the workspace: its id in the file, and as the app connects to it.
pub(crate) fn add_source(
    cx: &mut TestAppContext,
    f: &Files,
    name: &str,
) -> (Uuid, ConnectionProfile) {
    let mut profile = ConnectionProfile::new(name);
    profile.host = "db.invalid".into();
    let file_id = profile.id;
    let store = f.store.clone();
    let saved = cx.update(|cx| {
        workspace_state::current(cx)
            .unwrap()
            .update(cx, |w, _| w.save_source(&store, &profile))
    });
    // The connection list reads the folder again, as after saving from the form.
    f.view
        .read_with(cx, |v, _| v.connections.clone())
        .update(cx, |m, cx| m.load_workspace(cx));
    (file_id, saved.unwrap())
}

pub(crate) fn map(cx: &mut TestAppContext, f: &Files, path: &std::path::Path, mapping: Mapping) {
    cx.update_window(f.window, |_, _, cx| {
        workspace_state::current(cx).unwrap().update(cx, |w, cx| {
            w.set_mapping(path, Some(mapping)).unwrap();
            cx.notify();
        })
    })
    .unwrap();
    cx.run_until_parked();
}

fn schema(name: &str) -> Mapping {
    Mapping {
        schema: Some(name.into()),
        ..Mapping::default()
    }
}

fn source(id: Uuid) -> Mapping {
    Mapping {
        source: Some(id),
        ..Mapping::default()
    }
}

fn run(cx: &mut TestAppContext, f: &Files, q: &Entity<QueryTab>) {
    crate::query_ui_tests::run(cx, f.window, q, RunScope::All);
    crate::query_ui_tests::finished(cx, q);
}

fn messages(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> String {
    q.read_with(cx, |q, _| q.messages_for_test().join("\n"))
}

#[gpui_kit::test]
fn a_folder_mapping_is_shown_on_its_files(cx: &mut TestAppContext) {
    let p = Project::new();
    let f = files_app(cx, Some(p.dir.path()));
    let (prod, _) = add_source(cx, &f, "prod");
    map(cx, &f, &p.path("sub"), schema("billing"));
    let q = f.open_file(cx, &p.path("sub/q.sql"));
    q.read_with(cx, |q, cx| {
        assert_eq!(q.schema.as_deref(), Some("billing"));
        assert_eq!(q.search_path_for_test(), ["billing"]);
        assert_eq!(q.mapped_elsewhere(cx), None);
    });
    // A change to the folder reaches the open file; the sibling outside it is untouched.
    map(cx, &f, &p.path("sub"), source(prod));
    assert_eq!(
        q.read_with(cx, |q, cx| q.mapped_elsewhere(cx)),
        Some("prod".into())
    );
    let other = f.open_file(cx, &p.path("a.sql"));
    other.read_with(cx, |q, cx| {
        assert_eq!(q.schema, None);
        assert_eq!(q.mapped_elsewhere(cx), None);
    });
}

fn two_schemas() -> DatabaseModel {
    let schema = |name: &str, column: &str, oid: u32| {
        let mut t = Object::named(
            ObjectId::Oid { class: 1259, oid },
            "t",
            ObjectKind::Table,
            Level::Structure,
        );
        t.body = Body::Table(TableBody {
            columns: vec![Column {
                auto_increment: false,
                on_update: None,
                invisible: false,
                unsigned: false,
                ordinal: 1,
                name: column.into(),
                type_name: "integer".into(),
                nullable: true,
                default: None,
                identity: None,
                generated: None,
                hidden: false,
                collation: None,
                comment: None,
            }],
            ..TableBody::default()
        });
        SchemaModel {
            name: name.into(),
            owner: None,
            grants: Vec::new(),
            level: Level::Structure,
            introspected_at: 0,
            fingerprint: None,
            objects: vec![t],
            dependencies: Vec::new(),
            below: None,
        }
    };
    DatabaseModel {
        name: "db".into(),
        schemas: vec![schema("first", "x", 1), schema("second", "y", 2)],
        shared: Vec::new(),
    }
}

#[gpui_kit::test]
fn changing_the_mapping_rebinds_analysis(cx: &mut TestAppContext) {
    let p = Project::new();
    let f = files_app(cx, Some(p.dir.path()));
    let conns = f.main.read_with(cx, |m, _| m.conns.clone());
    let database = conns.read_with(cx, |c, _| c.primary_database());
    // The session's own (empty) schema has to arrive first, or it lands on top of this one.
    crate::ui_tests::wait_for(cx, "the session's schema", |cx| {
        conns.read_with(cx, |c, _| {
            c.models.get(&database).is_some_and(|m| m.model.is_some())
        })
    });
    conns.update(cx, |c, cx| {
        c.set_model_for_test(&database, two_schemas(), cx)
    });
    let path = p.path("a.sql");
    map(cx, &f, &path, schema("first"));
    let q = f.open_file(cx, &path);
    let unknown = |cx: &mut TestAppContext| {
        crate::language_ui_tests::edit_at(cx, f.window, &q, "select y from t", 0);
        q.read_with(cx, |q, cx| {
            q.editor
                .read(cx)
                .diagnostics()
                .is_some_and(|d| d.iter().any(|e| e.diagnostic.message.contains('y')))
        })
    };
    crate::ui_tests::wait_for(cx, "y to be unknown in the first schema", unknown);
    map(cx, &f, &path, schema("second"));
    crate::ui_tests::wait_for(cx, "y to be known in the second", |cx| !unknown(cx));
}

#[gpui_kit::test]
fn the_mapped_schema_is_set_before_the_first_statement(cx: &mut TestAppContext) {
    let p = Project::new();
    let f = files_app(cx, Some(p.dir.path()));
    map(cx, &f, &p.path("a.sql"), schema("billing"));
    let q = f.open_file(cx, &p.path("a.sql"));
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    q.update(cx, |q, _| q.use_session_for_test(SessionHandle::fake(&rt)));
    run(cx, &f, &q);
    let log = messages(cx, &q);
    assert!(log.contains("Schema billing"), "{log}");
    // Once per session, not once per run.
    run(cx, &f, &q);
    assert_eq!(messages(cx, &q).matches("Schema billing").count(), 1);
}

#[gpui_kit::test]
fn a_file_mapped_to_another_data_source_does_not_run(cx: &mut TestAppContext) {
    let p = Project::new();
    let f = files_app(cx, Some(p.dir.path()));
    let (prod, prod_profile) = add_source(cx, &f, "prod");
    map(cx, &f, &p.path("a.sql"), source(prod));
    let q = f.open_file(cx, &p.path("a.sql"));
    crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| {
            assert!(!q.is_running());
            q.explain(false, w, cx);
            assert!(!q.is_explaining_for_test());
        })
    })
    .unwrap();
    cx.run_until_parked();
    let log = messages(cx, &q);
    assert!(log.contains("prod"), "{log}");
    q.read_with(cx, |q, _| assert!(!q.is_running()));

    // Connected to the mapped source, it runs.
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let fake = SessionHandle::fake(&rt);
    cx.update_window(f.window, |_, w, cx| {
        f.view.update(cx, |v, cx| {
            v.close_main_window(w, cx);
            v.open_main_window(prod_profile.clone(), None, fake, w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    let main = f.view.read_with(cx, |v, _| v.main_window.clone().unwrap());
    cx.update_window(f.window, |_, w, cx| {
        main.update(cx, |m, cx| m.open_file(p.path("a.sql"), w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    let q = main.read_with(cx, |m, _| {
        m.tabs[m.active.unwrap()].query_view().unwrap().clone()
    });
    assert_eq!(q.read_with(cx, |q, cx| q.mapped_elsewhere(cx)), None);
}

#[gpui_kit::test]
fn a_file_mapped_to_a_data_source_that_is_gone_does_not_run(cx: &mut TestAppContext) {
    let p = Project::new();
    let f = files_app(cx, Some(p.dir.path()));
    map(cx, &f, &p.path("a.sql"), source(Uuid::new_v4()));
    let q = f.open_file(cx, &p.path("a.sql"));
    crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
    cx.run_until_parked();
    assert!(q.read_with(cx, |q, cx| q.mapped_elsewhere(cx).is_some()));
    q.read_with(cx, |q, _| assert!(!q.is_running()));
}

#[gpui_kit::test]
fn switching_to_the_mapped_source_reopens_the_file(cx: &mut TestAppContext) {
    let p = Project::new();
    let f = files_app(cx, Some(p.dir.path()));
    let (prod, prod_profile) = add_source(cx, &f, "prod");
    map(cx, &f, &p.path("a.sql"), source(prod));
    let q = f.open_file(cx, &p.path("a.sql"));
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.switch_source(w, cx))
    })
    .unwrap();
    cx.run_until_parked();
    assert!(f.dialog(cx), "disconnecting is asked first");
    say_yes(cx, f.window);
    f.view.read_with(cx, |v, cx| {
        assert!(v.main_window.is_none());
        assert_eq!(
            v.connections.read(cx).selected_profile().map(|p| p.id),
            Some(prod_profile.id)
        );
    });
    // The connect succeeds: the file is there again.
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let fake = SessionHandle::fake(&rt);
    cx.update_window(f.window, |_, w, cx| {
        f.view.update(cx, |v, cx| {
            v.open_main_window(prod_profile.clone(), None, fake, w, cx)
        })
    })
    .unwrap();
    cx.run_until_parked();
    let main = f.view.read_with(cx, |v, _| v.main_window.clone().unwrap());
    main.read_with(cx, |m, _| {
        assert_eq!(m.tabs.len(), 1);
        assert_eq!(m.tabs[0].title, "a.sql");
    });
}

#[gpui_kit::test]
fn the_mapping_is_saved_in_workspace_toml_with_a_relative_path(cx: &mut TestAppContext) {
    let p = Project::new();
    let f = files_app(cx, Some(p.dir.path()));
    let path = p.path("sub/q.sql");
    let form = cx
        .update_window(f.window, |_, w, cx| {
            crate::mapping_dialog::open(path.clone(), w, cx)
        })
        .unwrap()
        .unwrap();
    assert!(f.dialog(cx));
    cx.update_window(f.window, |_, w, cx| {
        form.schema
            .update(cx, |i, cx| i.set_value("billing", w, cx));
        form.database.update(cx, |i, cx| i.set_value("shop", w, cx));
        // Enter in a field saves, as a user would.
        form.schema.update(cx, |i, cx| i.focus(w, cx));
    })
    .unwrap();
    f.key(cx, "enter");
    let file = fs::read_to_string(p.path(".saveslot/workspace.toml")).unwrap();
    assert!(file.contains("[mapping.\"sub/q.sql\"]"), "{file}");
    assert!(file.contains("schema = \"billing\"") && file.contains("database = \"shop\""));
    assert!(!file.contains(p.dir.path().to_str().unwrap()), "{file}");
    // Emptying every field removes the entry.
    let form = cx
        .update_window(f.window, |_, w, cx| {
            crate::mapping_dialog::open(path.clone(), w, cx)
        })
        .unwrap()
        .unwrap();
    assert!(f.dialog(cx));
    cx.update_window(f.window, |_, w, cx| {
        assert_eq!(form.schema.read(cx).value().as_ref(), "billing");
        form.schema.update(cx, |i, cx| i.set_value("", w, cx));
        form.database.update(cx, |i, cx| i.set_value("", w, cx));
        form.schema.update(cx, |i, cx| i.focus(w, cx));
    })
    .unwrap();
    f.key(cx, "enter");
    let file = fs::read_to_string(p.path(".saveslot/workspace.toml")).unwrap();
    assert!(!file.contains("sub/q.sql"), "{file}");
}

#[gpui_kit::test]
fn renaming_a_file_or_its_folder_keeps_the_mapping(cx: &mut TestAppContext) {
    let p = Project::new();
    let f = files_app(cx, Some(p.dir.path()));
    let (prod, _) = add_source(cx, &f, "prod");
    map(cx, &f, &p.path("a.sql"), source(prod));
    map(cx, &f, &p.path("sub/q.sql"), schema("billing"));
    f.panel.update(cx, |panel, cx| {
        panel.rename_entry(&p.path("a.sql"), "b.sql", cx).unwrap();
        panel.rename_entry(&p.path("sub"), "kept", cx).unwrap();
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let w = workspace_state::current(cx).unwrap();
        let w = w.read(cx);
        assert_eq!(w.mapping_for(&p.path("b.sql")), source(prod));
        assert_eq!(w.mapping_for(&p.path("kept/q.sql")), schema("billing"));
        assert_eq!(w.mapping_for(&p.path("a.sql")), Mapping::default());
    });
}

/// `a.sql` mapped to a data source, written the way a teammate would commit it.
fn mapped_project() -> Project {
    let p = Project::new();
    let mut ws = saveslot_store::open_workspace(p.dir.path()).unwrap();
    let rel = saveslot_core::workspace::RelPath::new("a.sql").unwrap();
    ws.doc.set_mapping(&rel, Some(source(Uuid::new_v4())));
    ws.save().unwrap();
    p
}

fn refused(cx: &mut TestAppContext, f: &Files, q: &Entity<QueryTab>) -> String {
    crate::query_ui_tests::run(cx, f.window, q, RunScope::All);
    cx.run_until_parked();
    q.read_with(cx, |q, _| assert!(!q.is_running()));
    messages(cx, q)
}

#[gpui_kit::test]
fn a_mapped_file_opened_without_its_workspace_does_not_run(cx: &mut TestAppContext) {
    let p = mapped_project();
    let f = files_app(cx, None);
    let q = f.open_file(cx, &p.path("a.sql"));
    assert!(q.read_with(cx, |q, cx| q.mapped_elsewhere(cx).is_some()));
    let log = refused(cx, &f, &q);
    assert!(log.contains("Open that folder"), "{log}");
    // A file of the same folder with no mapping still runs.
    let other = f.open_file(cx, &p.path("sub/q.sql"));
    assert_eq!(other.read_with(cx, |q, cx| q.mapped_elsewhere(cx)), None);
}

#[gpui_kit::test]
fn a_workspace_that_cannot_be_read_runs_nothing(cx: &mut TestAppContext) {
    let p = mapped_project();
    fs::write(
        p.path(".saveslot/workspace.toml"),
        "<<<<<<< ours\nformat = 1\n",
    )
    .unwrap();
    let f = files_app(cx, Some(p.dir.path()));
    let q = f.open_file(cx, &p.path("a.sql"));
    let log = refused(cx, &f, &q);
    assert!(log.contains("workspace.toml"), "{log}");
}

#[gpui_kit::test]
fn a_database_picked_by_hand_stays_until_the_mapping_changes(cx: &mut TestAppContext) {
    let p = Project::new();
    let f = files_app(cx, Some(p.dir.path()));
    let mapped = Mapping {
        database: Some("app".into()),
        ..Mapping::default()
    };
    map(cx, &f, &p.path("a.sql"), mapped.clone());
    let q = f.open_file(cx, &p.path("a.sql"));
    assert_eq!(q.read_with(cx, |q, _| q.database.clone()), "app");
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.rebind_for_test("app_test".into(), w, cx))
    })
    .unwrap();
    // Something else in the workspace changes.
    map(cx, &f, &p.path("sub"), schema("billing"));
    assert_eq!(q.read_with(cx, |q, _| q.database.clone()), "app_test");
    // The file's own mapping changes: it applies again.
    let again = Mapping {
        database: Some("app2".into()),
        ..mapped
    };
    map(cx, &f, &p.path("a.sql"), again);
    assert_eq!(q.read_with(cx, |q, _| q.database.clone()), "app2");
}
