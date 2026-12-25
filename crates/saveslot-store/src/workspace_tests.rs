use std::fs;

use saveslot_core::workspace::{Mapping, RelPath, WorkspaceDoc};
use saveslot_core::{ConnectionProfile, DdlSettings, EngineKind};

use super::*;

fn read(root: &std::path::Path, name: &str) -> Option<String> {
    fs::read_to_string(root.join(".saveslot").join(name)).ok()
}

#[test]
fn opening_a_folder_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let w = open_workspace(dir.path()).unwrap();
    assert!(w.problem.is_none());
    assert!(!dir.path().join(".saveslot").exists());
    assert_eq!(open_workspace(dir.path()).unwrap().doc.id(), w.doc.id());
    assert!(matches!(
        open_workspace(&dir.path().join("missing")),
        Err(WorkspaceError::NotAFolder)
    ));
}

#[test]
fn the_first_write_adds_a_gitignore_for_local() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = open_workspace(dir.path()).unwrap();
    w.doc.set_mapping(
        &RelPath::new("a.sql").unwrap(),
        Some(Mapping {
            database: Some("app".into()),
            ..Mapping::default()
        }),
    );
    w.save().unwrap();
    assert_eq!(read(&w.root, ".gitignore").unwrap(), "local/\n");
    assert!(read(&w.root, "workspace.toml").unwrap().contains("app"));
    // A second save of the same session works; the user's own .gitignore is left alone.
    fs::write(w.root.join(".saveslot/.gitignore"), "mine\n").unwrap();
    w.save().unwrap();
    assert_eq!(read(&w.root, ".gitignore").unwrap(), "mine\n");
}

#[test]
fn a_refused_write_names_the_key_and_leaves_the_old_file() {
    let dir = tempfile::tempdir().unwrap();
    let w = open_workspace(dir.path()).unwrap();
    w.write("code-style.toml", "indent = 2\n").unwrap();
    let e = w
        .write("code-style.toml", "password = \"x\"\n")
        .unwrap_err();
    assert!(e.to_string().contains("code-style.toml"), "{e}");
    assert!(e.to_string().contains("password"), "{e}");
    assert_eq!(read(&w.root, "code-style.toml").unwrap(), "indent = 2\n");
}

#[test]
fn an_unreadable_file_stays_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let conflicted = "format = 1\n<<<<<<< HEAD\nid = 1\n";
    fs::create_dir_all(dir.path().join(".saveslot")).unwrap();
    fs::write(dir.path().join(".saveslot/workspace.toml"), conflicted).unwrap();
    let mut w = open_workspace(dir.path()).unwrap();
    assert!(
        w.problem.as_deref().unwrap().contains("line 2"),
        "{:?}",
        w.problem
    );
    assert!(matches!(w.save(), Err(WorkspaceError::Unreadable { .. })));
    assert_eq!(read(&w.root, "workspace.toml").unwrap(), conflicted);
    let names = fs::read_dir(w.root.join(".saveslot")).unwrap().count();
    assert_eq!(names, 1, "nothing was added beside it");
}

#[test]
fn a_newer_file_and_a_file_changed_since_it_was_read_are_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let mut w = open_workspace(dir.path()).unwrap();
    w.save().unwrap();
    let path = w.root.join(".saveslot/workspace.toml");
    let other = fs::read_to_string(&path).unwrap() + "theirs = 1\n";
    fs::write(&path, &other).unwrap();
    assert!(matches!(w.save(), Err(WorkspaceError::Changed { .. })));
    assert_eq!(fs::read_to_string(&path).unwrap(), other);

    let newer = other.replace("format = 1", "format = 9");
    fs::write(&path, &newer).unwrap();
    let mut w = open_workspace(dir.path()).unwrap();
    assert!(matches!(w.save(), Err(WorkspaceError::Newer { .. })));
    w.write("run.toml", "format = 1\n").unwrap();
    fs::write(w.root.join(".saveslot/run.toml"), "format = 2\n").unwrap();
    assert!(matches!(
        w.write("run.toml", "format = 1\n"),
        Err(WorkspaceError::Newer { .. })
    ));
}

#[cfg(unix)]
#[test]
fn a_symlink_out_of_the_folder_is_not_written_through() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let victim = outside.path().join("victim");
    fs::write(&victim, "mine").unwrap();
    let saveslot = dir.path().join(".saveslot");
    fs::create_dir(&saveslot).unwrap();
    symlink(&victim, saveslot.join("run.toml.tmp")).unwrap();
    symlink(&victim, saveslot.join("code-style.toml")).unwrap();
    symlink(outside.path(), saveslot.join("templates")).unwrap();
    let w = open_workspace(dir.path()).unwrap();
    for name in ["run.toml", "code-style.toml", "templates/x.sql"] {
        assert!(
            matches!(w.write(name, "a = 1\n"), Err(WorkspaceError::Outside(_))),
            "{name}"
        );
    }
    for name in ["../x", "/etc/x"] {
        assert!(matches!(w.write(name, ""), Err(WorkspaceError::Outside(_))));
    }
    assert_eq!(fs::read_to_string(&victim).unwrap(), "mine");
    assert!(!outside.path().join("x.sql").exists());
}

#[test]
fn what_you_choose_for_a_workspace_stays_in_your_config_folder() {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::Store::new(dir.path().join("c"), dir.path().join("d"));
    let id = uuid::Uuid::new_v4();
    assert_eq!(store.load_workspace_user(id), WorkspaceUser::default());
    let user = WorkspaceUser {
        attached: vec![dir.path().to_path_buf()],
        ..WorkspaceUser::default()
    };
    store.save_workspace_user(id, &user).unwrap();
    assert_eq!(store.load_workspace_user(id), user);
    assert_eq!(
        store.load_workspace_user(uuid::Uuid::new_v4()),
        WorkspaceUser::default()
    );
}

#[test]
fn recent_workspaces_keeps_ten_newest_first() {
    let mut state = crate::AppStateFile::default();
    for i in 0..12 {
        state.remember_workspace(std::path::Path::new(&format!("/w/{i}")));
    }
    state.remember_workspace(std::path::Path::new("/w/5"));
    assert_eq!(state.recent_workspaces.len(), 10);
    assert_eq!(state.recent_workspaces[0], std::path::Path::new("/w/5"));
    assert_eq!(state.recent_workspaces[1], std::path::Path::new("/w/11"));
}

#[cfg(unix)]
#[test]
fn a_linked_workspace_file_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let real = outside.path().join("w.toml");
    fs::write(
        &real,
        "format = 1\nid = \"5b0a3c2e-0000-4000-8000-000000000001\"\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join(".saveslot")).unwrap();
    std::os::unix::fs::symlink(&real, dir.path().join(".saveslot/workspace.toml")).unwrap();
    assert!(open_workspace(dir.path()).unwrap().problem.is_some());
}

/// Files of a workspace are shared, and only `version` guards them (ADR-085).
#[test]
fn a_shared_file_does_not_say_which_release_it_needs() {
    let dir = tempfile::tempdir().unwrap();
    let w = open_workspace(dir.path()).unwrap();
    w.save_virtual(Uuid::nil(), &VirtualSchema::default())
        .unwrap();
    let text = read(dir.path(), "virtual.toml").unwrap();
    assert!(
        text.contains("version = 1") && !text.contains("needs"),
        "{text}"
    );
}

/// Format 2 is `workspace.toml` holding a DDL folder; the other files of a workspace stay at 1.
#[test]
fn only_the_workspace_file_is_written_over_at_format_2() {
    let dir = tempfile::tempdir().unwrap();
    let w = open_workspace(dir.path()).unwrap();
    w.write("workspace.toml", "").unwrap();
    let folder = ConnectionProfile::ddl_folder(
        "Shop",
        EngineKind::Postgres,
        DdlSettings {
            path: "db".into(),
            schema: None,
            read_first: Vec::new(),
        },
    );
    let mut doc = WorkspaceDoc::new(w.doc.id());
    doc.set_source(&folder);
    let two = doc.to_text();
    assert!(two.contains("format = 2"), "{two}");
    fs::write(w.root.join(".saveslot/workspace.toml"), &two).unwrap();

    let mut w = open_workspace(dir.path()).unwrap();
    assert!(w.problem.is_none(), "{:?}", w.problem);
    w.save().unwrap();
    w.save().unwrap();
    assert_eq!(read(&w.root, "workspace.toml").unwrap(), two);
    let again = open_workspace(dir.path()).unwrap();
    assert_eq!(again.doc.to_text(), two);

    let three = two.replace("format = 2", "format = 3");
    fs::write(w.root.join(".saveslot/workspace.toml"), &three).unwrap();
    let mut newer = open_workspace(dir.path()).unwrap();
    assert!(matches!(newer.save(), Err(WorkspaceError::Newer { .. })));
    assert!(matches!(
        newer.write("workspace.toml", &two),
        Err(WorkspaceError::Newer { .. })
    ));
    assert_eq!(read(&w.root, "workspace.toml").unwrap(), three);

    fs::write(w.root.join(".saveslot/code-style.toml"), "format = 2\n").unwrap();
    assert!(matches!(
        w.write("code-style.toml", "indent = 2\n"),
        Err(WorkspaceError::Newer { .. })
    ));
    assert_eq!(read(&w.root, "code-style.toml").unwrap(), "format = 2\n");
}
