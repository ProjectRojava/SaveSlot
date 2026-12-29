//! Find usages and rename across every file of a workspace.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::workspace::Mapping;
use saveslot_lang::UsageTarget;
use saveslot_model::{
    Body, DatabaseModel, Level, Object, ObjectId, ObjectKind, SchemaModel, TableBody, ViewBody,
};
use saveslot_store::SnapshotReason;

use crate::files_ui_tests::{Files, files_app};
use crate::history_view::{file_key, history};
use crate::ui_tests::wait_for;
use crate::usages_dialog::UsagesDialog;
use crate::workspace_state;

/// 500 files, 37 of which read the table `orders`.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("reports")).unwrap();
    for i in 0..500 {
        let text = if i < 37 * 13 && i % 13 == 0 {
            "SELECT * FROM orders;\n".to_owned()
        } else {
            "SELECT 'orders'; -- orders\n".to_owned()
        };
        fs::write(path(&dir, i), text).unwrap();
    }
    // Line ends and the byte-order mark stay as they are.
    fs::write(path(&dir, 0), "\u{feff}SELECT *\r\nFROM orders;\r\n").unwrap();
    dir
}

fn path(dir: &tempfile::TempDir, i: usize) -> PathBuf {
    fs::canonicalize(dir.path())
        .unwrap()
        .join(if i.is_multiple_of(2) { "reports" } else { "" })
        .join(format!("q{i:03}.sql"))
}

fn text(dir: &tempfile::TempDir, i: usize) -> String {
    fs::read_to_string(path(dir, i)).unwrap()
}

fn model() -> DatabaseModel {
    let table = |oid: u32| {
        let mut t = Object::named(
            ObjectId::Oid { class: 1259, oid },
            "orders",
            ObjectKind::Table,
            Level::Structure,
        );
        t.body = Body::Table(TableBody::default());
        t
    };
    let schema = |name: &str, objects: Vec<Object>| SchemaModel {
        name: name.into(),
        owner: None,
        grants: Vec::new(),
        level: Level::Structure,
        introspected_at: 0,
        fingerprint: None,
        objects,
        dependencies: Vec::new(),
        below: None,
    };
    let mut view = Object::named(
        ObjectId::Oid {
            class: 1259,
            oid: 3,
        },
        "recent",
        ObjectKind::View,
        Level::Sources,
    );
    view.body = Body::View(ViewBody {
        definition: Some("SELECT * FROM orders".into()),
        ..ViewBody::default()
    });
    DatabaseModel {
        name: "db".into(),
        schemas: vec![
            schema("public", vec![table(1), view]),
            schema("sales", vec![table(2)]),
        ],
        shared: Vec::new(),
    }
}

/// The app with the workspace read and the model in place.
fn ready(cx: &mut TestAppContext, dir: &tempfile::TempDir) -> Files {
    let f = files_app(cx, Some(dir.path()));
    let conns = f.main.read_with(cx, |m, _| m.conns.clone());
    let database = conns.read_with(cx, |c, _| c.primary_database());
    // The session's own (empty) schema has to arrive first, or it lands on top of this one.
    wait_for(cx, "the session's schema", |cx| {
        conns.read_with(cx, |c, _| {
            c.models.get(&database).is_some_and(|m| m.model.is_some())
        })
    });
    conns.update(cx, |c, cx| c.set_model_for_test(&database, model(), cx));
    wait_for(cx, "the index", |cx| {
        cx.update(|cx| workspace_state::current(cx).is_some_and(|w| w.read(cx).index().is_some()))
    });
    f
}

fn open(cx: &mut TestAppContext, f: &Files) -> (Entity<UsagesDialog>, Rc<RefCell<Vec<String>>>) {
    let database = f
        .main
        .read_with(cx, |m, cx| m.conns.read(cx).primary_database());
    let d = cx
        .update_window(f.window, |_, w, cx| {
            f.main.update(cx, |m, cx| {
                m.open_usages(
                    database,
                    "public".into(),
                    UsageTarget::Object {
                        id: ObjectId::Oid {
                            class: 1259,
                            oid: 1,
                        },
                        name: "orders".into(),
                    },
                    "public.orders".into(),
                    w,
                    cx,
                )
            })
        })
        .unwrap();
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let into = seen.clone();
    cx.update(|cx| {
        cx.observe(&d, move |d, cx| {
            if let Some(m) = d.read(cx).message_for_test() {
                into.borrow_mut().push(m.to_owned());
            }
        })
        .detach();
    });
    (d, seen)
}

fn searched(cx: &mut TestAppContext, d: &Entity<UsagesDialog>) {
    wait_for(cx, "the search", |cx| {
        d.read_with(cx, |d, _| !d.counts_for_test().2)
    });
}

fn preview(cx: &mut TestAppContext, f: &Files, d: &Entity<UsagesDialog>) {
    cx.update_window(f.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_name_for_test("purchases", w, cx))
    })
    .unwrap();
    d.update(cx, |d, cx| d.preview_for_test(cx));
    wait_for(cx, "the preview", |cx| {
        d.read_with(cx, |d, _| {
            d.message_for_test()
                .is_some_and(|m| m.contains("will change"))
        })
    });
}

fn apply(cx: &mut TestAppContext, d: &Entity<UsagesDialog>) -> String {
    d.update(cx, |d, cx| d.apply_scripts_for_test(cx));
    wait_for(cx, "the rename", |cx| {
        d.read_with(cx, |d, _| {
            !d.counts_for_test().2
                && d.message_for_test()
                    .is_some_and(|m| !m.contains("will change"))
        })
    });
    d.read_with(cx, |d, _| {
        d.message_for_test().unwrap_or_default().to_owned()
    })
}

#[gpui_kit::test]
fn renaming_a_table_rewrites_closed_files_too(cx: &mut TestAppContext) {
    let dir = project();
    let f = ready(cx, &dir);
    let (d, _) = open(cx, &f);
    searched(cx, &d);
    // 37 files, and the view in the database.
    assert_eq!(d.read_with(cx, |d, _| d.counts_for_test()), (38, 38, false));
    preview(cx, &f, &d);
    assert_eq!(d.read_with(cx, |d, _| d.counts_for_test()), (37, 37, false));
    let said = apply(cx, &d);
    assert!(said.starts_with("Changed 37 file(s)"), "{said}");
    assert_eq!(text(&dir, 0), "\u{feff}SELECT *\r\nFROM purchases;\r\n");
    for i in 1..500 {
        let want = if i < 37 * 13 && i % 13 == 0 {
            "SELECT * FROM purchases;\n"
        } else {
            "SELECT 'orders'; -- orders\n"
        };
        assert_eq!(text(&dir, i), want, "q{i:03}");
    }
}

#[gpui_kit::test]
fn unticked_files_are_not_touched(cx: &mut TestAppContext) {
    let dir = project();
    let f = ready(cx, &dir);
    let (d, _) = open(cx, &f);
    searched(cx, &d);
    preview(cx, &f, &d);
    d.update(cx, |d, cx| d.untick_file_for_test("q013.sql", cx));
    let said = apply(cx, &d);
    assert!(said.starts_with("Changed 36 file(s)"), "{said}");
    assert_eq!(text(&dir, 13), "SELECT * FROM orders;\n");
    assert_eq!(text(&dir, 26), "SELECT * FROM purchases;\n");
}

#[gpui_kit::test]
fn a_file_that_changed_since_the_search_stops_the_whole_rename(cx: &mut TestAppContext) {
    let dir = project();
    let f = ready(cx, &dir);
    let (d, _) = open(cx, &f);
    searched(cx, &d);
    preview(cx, &f, &d);
    fs::write(path(&dir, 468), "SELECT * FROM orders; -- mine\n").unwrap();
    let said = apply(cx, &d);
    assert!(said.contains("as it was"), "{said}");
    assert_eq!(text(&dir, 13), "SELECT * FROM orders;\n");
    assert_eq!(text(&dir, 468), "SELECT * FROM orders; -- mine\n");
}

#[gpui_kit::test]
fn each_rewritten_file_has_a_labelled_snapshot_taken_first(cx: &mut TestAppContext) {
    let dir = project();
    let f = ready(cx, &dir);
    let (d, _) = open(cx, &f);
    searched(cx, &d);
    preview(cx, &f, &d);
    apply(cx, &d);
    for i in [0, 13, 468] {
        cx.update(|cx| {
            let h = history(cx);
            let kept = h.list(&file_key(&path(&dir, i)));
            assert_eq!(kept.len(), 1, "q{i:03}");
            assert_eq!(kept[0].reason, SnapshotReason::Refactor);
            assert!(kept[0].label.as_deref().unwrap().contains("purchases"));
            assert!(h.text(kept[0].id).unwrap().contains("FROM orders"));
        });
    }
}

#[gpui_kit::test]
fn an_open_modified_tab_is_edited_in_the_editor_not_on_disk(cx: &mut TestAppContext) {
    let dir = project();
    let f = ready(cx, &dir);
    let q = f.open_file(cx, &path(&dir, 13));
    f.type_text(cx, &q, "SELECT id FROM orders;\n");
    let (d, _) = open(cx, &f);
    searched(cx, &d);
    preview(cx, &f, &d);
    let said = apply(cx, &d);
    assert!(
        said.starts_with("Changed 36 file(s) and 1 console(s)"),
        "{said}"
    );
    assert_eq!(text(&dir, 13), "SELECT * FROM orders;\n");
    assert_eq!(
        q.read_with(cx, |q, cx| q.text(cx)),
        "SELECT id FROM purchases;\n"
    );
    assert_eq!(f.state(cx, &q), crate::query_tab::FileState::Dirty);
}

#[gpui_kit::test]
fn the_search_shows_progress_and_can_be_cancelled(cx: &mut TestAppContext) {
    let dir = project();
    let f = ready(cx, &dir);
    let (d, seen) = open(cx, &f);
    searched(cx, &d);
    let progress = seen
        .borrow()
        .iter()
        .filter(|m| m.starts_with("Searching") && m.contains(" of "))
        .count();
    assert!(progress > 1, "{:?}", seen.borrow());
    d.update(cx, |d, cx| {
        d.search_for_test(cx);
        d.cancel_for_test(cx);
    });
    searched(cx, &d);
    let said = d.read_with(cx, |d, _| d.message_for_test().unwrap().to_owned());
    assert!(said.contains("cancelled"), "{said}");
    // A partial search is not renamed from.
    cx.update_window(f.window, |_, w, cx| {
        d.update(cx, |d, cx| d.set_name_for_test("purchases", w, cx))
    })
    .unwrap();
    d.update(cx, |d, cx| d.preview_for_test(cx));
    cx.run_until_parked();
    let said = d.read_with(cx, |d, _| d.message_for_test().unwrap().to_owned());
    assert!(said.contains("Search again"), "{said}");
}

#[gpui_kit::test]
fn a_file_mapped_to_another_schema_or_data_source_is_left_alone(cx: &mut TestAppContext) {
    let dir = project();
    let f = ready(cx, &dir);
    cx.update(|cx| {
        let workspace = workspace_state::current(cx).unwrap();
        workspace.update(cx, |w, _| {
            w.set_mapping(
                &path(&dir, 13),
                Some(Mapping {
                    schema: Some("sales".into()),
                    ..Mapping::default()
                }),
            )
            .unwrap();
            w.set_mapping(
                &path(&dir, 26),
                Some(Mapping {
                    source: Some(uuid::Uuid::from_u128(7)),
                    ..Mapping::default()
                }),
            )
            .unwrap();
        });
    });
    let (d, _) = open(cx, &f);
    searched(cx, &d);
    preview(cx, &f, &d);
    let said = apply(cx, &d);
    assert!(said.starts_with("Changed 35 file(s)"), "{said}");
    assert_eq!(text(&dir, 13), "SELECT * FROM orders;\n");
    assert_eq!(text(&dir, 26), "SELECT * FROM orders;\n");
}
