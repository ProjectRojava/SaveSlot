//! The workspace's settings laid over the user's (ADR-085), and a workspace carried from one
//! machine to another: everything comes with the folder except passwords.

use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::workspace::Mapping;
use saveslot_core::{ConnectionProfile, VirtualForeignKey, VirtualSchema};
use saveslot_pg::SessionHandle;

use crate::extractors::Extractors;
use crate::files_ui_tests::{Files, files_app};
use crate::query_tab::QueryTab;
use crate::state::AppState;
use crate::workspace_state;

fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn console(cx: &mut TestAppContext, f: &Files) -> Entity<QueryTab> {
    let q = crate::query_ui_tests::new_query(cx, f.window, &f.main, None);
    cx.run_until_parked();
    q
}

fn format(cx: &mut TestAppContext, f: &Files, q: &Entity<QueryTab>) -> String {
    f.type_text(cx, q, "select 1");
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.format_sql(w, cx))
    })
    .unwrap();
    q.read_with(cx, |q, cx| q.text(cx))
}

#[gpui_kit::test]
fn the_workspace_code_style_wins_over_yours(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let f = files_app(cx, Some(dir.path()));
    write(
        &f.store.config_dir,
        "code-style.toml",
        "keyword_case = \"lower\"\n",
    );
    let q = console(cx, &f);
    assert!(format(cx, &f, &q).starts_with("select"));
    write(
        dir.path(),
        ".saveslot/code-style.toml",
        "keyword_case = \"upper\"\n",
    );
    assert!(format(cx, &f, &q).starts_with("SELECT"));
}

#[gpui_kit::test]
fn a_broken_workspace_layer_is_reported_and_yours_still_applies(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), ".saveslot/code-style.toml", "keyword_case = [");
    let f = files_app(cx, Some(dir.path()));
    write(
        &f.store.config_dir,
        "code-style.toml",
        "keyword_case = \"lower\"\n",
    );
    let q = console(cx, &f);
    assert!(format(cx, &f, &q).starts_with("select"));
    let log = q.read_with(cx, |q, _| q.messages_for_test().join("\n"));
    assert!(log.contains("code-style.toml"), "{log}");
}

#[gpui_kit::test]
fn the_workspace_inspections_and_templates_apply(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".saveslot/inspections.toml",
        "[inspections]\ndelete-without-where = \"off\"\n",
    );
    write(
        dir.path(),
        ".saveslot/templates/team.toml",
        "[[template]]\nabbreviation = \"teamq\"\ndescription = \"team query\"\n\
         body = \"select 'team'\"\n",
    );
    let f = files_app(cx, Some(dir.path()));
    let q = console(cx, &f);
    crate::language_ui_tests::edit_at(cx, f.window, &q, "delete from t", 0);
    let messages = q.read_with(cx, |q, cx| {
        q.editor
            .read(cx)
            .diagnostics()
            .map(|d| {
                d.iter()
                    .map(|e| e.diagnostic.message.to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    });
    assert!(
        !messages.iter().any(|m| m.to_lowercase().contains("where")),
        "{messages:?}"
    );
    crate::language_ui_tests::edit_at(cx, f.window, &q, "teamq", 5);
    let expanded = cx
        .update_window(f.window, |_, w, cx| {
            q.update(cx, |q, cx| q.expand_template(w, cx))
        })
        .unwrap();
    assert!(expanded);
    assert_eq!(q.read_with(cx, |q, cx| q.text(cx)), "select 'team'");
}

#[gpui_kit::test]
fn a_workspace_extractor_is_offered_and_wins_over_yours(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".saveslot/extractors/team.jinja",
        "from the team",
    );
    let f = files_app(cx, Some(dir.path()));
    f.store.save_extractor("team", "from me").unwrap();
    let source = cx.update(|cx| {
        Extractors::reload(cx)
            .list
            .iter()
            .find(|e| e.name == "team")
            .map(|e| e.source.clone())
    });
    assert_eq!(source.as_deref(), Some("from the team"));
}

#[gpui_kit::test]
fn a_workspace_never_changes_guards_or_confirmations(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        ".saveslot/settings.toml",
        "[user]\nrequire_where = false\nconfirm_production_writes = false\n",
    );
    let before = {
        let f = files_app(cx, None);
        drop(f);
        cx.update(|cx| format!("{:?}", cx.global::<AppState>().settings.user))
    };
    let f = files_app(cx, Some(dir.path()));
    let after = cx.update(|cx| format!("{:?}", cx.global::<AppState>().settings.user));
    assert_eq!(before, after);
    drop(f);
}

/// The main window on a fake session of a workspace data source.
fn connect(
    cx: &mut TestAppContext,
    f: &Files,
    profile: ConnectionProfile,
) -> Entity<crate::main_window::MainWindow> {
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let fake = SessionHandle::fake(&rt);
    cx.update_window(f.window, |_, w, cx| {
        f.view.update(cx, |v, cx| {
            v.close_main_window(w, cx);
            v.open_main_window(profile, None, fake, w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    f.view.read_with(cx, |v, _| v.main_window.clone().unwrap())
}

fn sources(cx: &mut TestAppContext) -> Vec<ConnectionProfile> {
    cx.update(|cx| {
        workspace_state::current(cx)
            .unwrap()
            .read(cx)
            .sources()
            .cloned()
            .collect()
    })
}

fn keys() -> VirtualSchema {
    VirtualSchema {
        foreign_keys: vec![VirtualForeignKey {
            database: "db".into(),
            schema: "public".into(),
            table: "child".into(),
            columns: vec!["parent".into()],
            ref_schema: "public".into(),
            ref_table: "parent".into(),
            ref_columns: vec!["id".into()],
        }],
        columns: Vec::new(),
    }
}

pub(crate) fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        match entry.path() {
            p if p.is_dir() => out.extend(files_under(&p)),
            p => out.push(p),
        }
    }
    out
}

#[gpui_kit::test]
fn a_workspace_opens_on_a_second_machine_with_only_passwords_missing(
    cx: &mut TestAppContext,
    other: &mut TestAppContext,
) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "q.sql", "select 1;");
    write(
        dir.path(),
        ".saveslot/code-style.toml",
        "keyword_case = \"upper\"\n",
    );
    let script = fs::canonicalize(dir.path()).unwrap().join("q.sql");

    // Machine A.
    let a = files_app(cx, Some(dir.path()));
    let mut profile = ConnectionProfile::new("team db");
    profile.host = "db.invalid".into();
    let manager = a.view.read_with(cx, |v, _| v.connections.clone());
    manager.update(cx, |m, cx| {
        m.save_profile(
            profile.clone(),
            Some(saveslot_core::Secret::new("hunter2-secret".to_string())),
            true,
            true,
            cx,
        )
        .unwrap()
    });
    let on_a = sources(cx);
    assert_eq!(on_a.len(), 1);
    assert!(cx.update(|cx| cx.global::<AppState>().secret_for(&on_a[0]).is_some()));
    cx.update(|cx| {
        workspace_state::current(cx).unwrap().update(cx, |w, _| {
            w.set_mapping(
                &script,
                Some(Mapping {
                    source: Some(profile.id),
                    ..Mapping::default()
                }),
            )
            .unwrap()
        })
    });
    let main = connect(cx, &a, on_a[0].clone());
    let conns = main.read_with(cx, |m, _| m.conns.clone());
    conns.update(cx, |c, cx| c.set_virtual_schema(keys(), cx).unwrap());
    let mapping_on_a = cx.update(|cx| {
        workspace_state::current(cx)
            .unwrap()
            .read(cx)
            .mapping_for(&script)
    });

    // Machine B: its own config folder and keychain, the same project folder.
    let b = files_app(other, Some(dir.path()));
    let on_b = sources(other);
    assert_eq!(on_b, on_a);
    assert!(other.update(|cx| cx.global::<AppState>().secret_for(&on_b[0]).is_none()));
    assert_eq!(
        other.update(|cx| workspace_state::current(cx)
            .unwrap()
            .read(cx)
            .mapping_for(&script)),
        mapping_on_a
    );
    let main = connect(other, &b, on_b[0].clone());
    main.read_with(other, |m, cx| {
        assert_eq!(*m.conns.read(cx).virtual_schema, keys())
    });
    let q = crate::query_ui_tests::new_query(other, b.window, &main, None);
    b.type_text(other, &q, "select 1");
    other
        .update_window(b.window, |_, w, cx| {
            q.update(cx, |q, cx| q.format_sql(w, cx))
        })
        .unwrap();
    assert!(q.read_with(other, |q, cx| q.text(cx)).starts_with("SELECT"));

    for file in files_under(&dir.path().join(".saveslot")) {
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("hunter2-secret"), "{}", file.display());
    }
}
