//! Bookmarks: the margin, the window, jumping, and objects of the explorer.

use std::fs;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_model::{
    Body, DatabaseModel, Level, Object, ObjectId, ObjectKind, SchemaModel, TableBody,
};

use crate::bookmarks_panel::BookmarksView;
use crate::files_ui_tests::{Files, files_app};
use crate::sidebar::{ObjectRef, SidebarEvent};
use crate::ui_tests::wait_for;

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("a.sql"),
        "-- one\nSELECT 2;\nSELECT 'hunter2';\n",
    )
    .unwrap();
    dir
}

fn show(cx: &mut TestAppContext, f: &Files) -> Entity<BookmarksView> {
    let view = cx
        .update_window(f.window, |_, w, cx| {
            f.main.update(cx, |m, cx| m.show_bookmarks(w, cx))
        })
        .unwrap();
    cx.run_until_parked();
    view
}

fn rows(cx: &mut TestAppContext, v: &Entity<BookmarksView>) -> Vec<(String, String)> {
    v.read_with(cx, |v, _| {
        v.rows()
            .iter()
            .map(|r| (r.title.clone(), r.detail.clone()))
            .collect()
    })
}

#[gpui_kit::test]
fn bookmarks_show_in_the_window_and_jump(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = fs::canonicalize(dir.path()).unwrap().join("a.sql");
    let q = f.open_file(cx, &a);
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.set_caret(16, w, cx))
    })
    .unwrap();
    cx.update(crate::keymap::bind_keys);
    f.key(cx, "f11");
    f.key(cx, "f11");
    f.key(cx, "f11");
    assert_eq!(q.read_with(cx, |q, cx| q.marked_lines(cx)), [2]);
    // Lines typed above: the bookmark stays with its line.
    f.type_text(
        cx,
        &q,
        "-- new\n-- newer\n-- one\nSELECT 2;\nSELECT 'hunter2';\n",
    );
    assert_eq!(q.read_with(cx, |q, cx| q.marked_lines(cx)), [4]);
    let stored = fs::read_to_string(dir.path().join(".saveslot/local/bookmarks.toml")).unwrap();
    assert!(stored.contains("file:./a.sql"), "{stored}");
    assert!(!stored.contains("SELECT"), "{stored}");

    let view = show(cx, &f);
    assert_eq!(
        rows(cx, &view),
        [("a.sql:4".to_string(), "SELECT 2;".to_string())]
    );
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.set_caret(0, w, cx))
    })
    .unwrap();
    view.update(cx, |v, cx| v.jump(0, cx));
    cx.run_until_parked();
    assert_eq!(q.read_with(cx, |q, cx| q.caret_line(cx)), 4);
}

#[gpui_kit::test]
fn a_letter_bookmark_survives_closing_the_file(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = fs::canonicalize(dir.path()).unwrap().join("a.sql");
    let q = f.open_file(cx, &a);
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.set_caret(8, w, cx))
    })
    .unwrap();
    q.update(cx, |q, cx| q.mnemonic_bookmark('k', cx));
    f.close_active(cx);
    let view = show(cx, &f);
    view.read_with(cx, |v, _| {
        assert_eq!(v.rows()[0].bookmark.mnemonic, Some('K'));
    });
    view.update(cx, |v, cx| v.jump(0, cx));
    wait_for(cx, "the file", |cx| f.tabs(cx) == 1);
    let q = f.tab(cx);
    cx.run_until_parked();
    assert_eq!(q.read_with(cx, |q, cx| q.caret_line(cx)), 2);
    assert_eq!(q.read_with(cx, |q, cx| q.marked_lines(cx)), [2]);
}

fn model() -> DatabaseModel {
    let mut t = Object::named(
        ObjectId::Oid {
            class: 1259,
            oid: 1,
        },
        "orders",
        ObjectKind::Table,
        Level::Structure,
    );
    t.body = Body::Table(TableBody::default());
    DatabaseModel {
        name: "db".into(),
        schemas: vec![SchemaModel {
            name: "public".into(),
            owner: None,
            grants: Vec::new(),
            level: Level::Structure,
            introspected_at: 0,
            fingerprint: None,
            objects: vec![t],
            dependencies: Vec::new(),
            below: None,
        }],
        shared: Vec::new(),
    }
}

#[gpui_kit::test]
fn an_object_bookmark_reveals_it_in_the_explorer(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    let conns = f.main.read_with(cx, |m, _| m.conns.clone());
    let database = conns.read_with(cx, |c, _| c.primary_database());
    wait_for(cx, "the session's schema", |cx| {
        conns.read_with(cx, |c, _| {
            c.models.get(&database).is_some_and(|m| m.model.is_some())
        })
    });
    conns.update(cx, |c, cx| c.set_model_for_test(&database, model(), cx));
    let sidebar = f.main.read_with(cx, |m, _| m.sidebar.clone());
    sidebar.update(cx, |_, cx| {
        cx.emit(SidebarEvent::Bookmark(ObjectRef {
            database: database.clone(),
            schema: "public".into(),
            name: "orders".into(),
            kind: ObjectKind::Table,
            id: ObjectId::Oid {
                class: 1259,
                oid: 1,
            },
        }))
    });
    cx.run_until_parked();
    let view = show(cx, &f);
    assert_eq!(rows(cx, &view)[0].0, "table public.orders");
    view.update(cx, |v, cx| v.jump(0, cx));
    cx.run_until_parked();
    // The fake session lists no databases, so the tree has no rows: the selection is what counts.
    let selected = sidebar.read_with(cx, |s, _| s.selected_id_for_test());
    assert_eq!(selected, Some(format!("db:{database}/obj:1259.1")));
    assert_eq!(f.tabs(cx), 1, "its data opens");
}
