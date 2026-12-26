//! Run configurations (ADR-101): the list and what is wrong with each entry, what a run does, the
//! title bar, search and the dialog.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::{AppContext as _, Entity, TestAppContext};
use saveslot_core::ConnectionProfile;
use saveslot_core::run_config::{Place, RunConfig, Script, SourceRef, Unfit};
use saveslot_core::workspace::RelPath;
use saveslot_pg::SessionHandle;
use uuid::Uuid;

use crate::files_ui_tests::{Files, files_app, project};
use crate::main_window::MainWindow;
use crate::mapping_ui_tests::add_source;
use crate::run_configs::{Listed, RunConfigs, SaveError};
use crate::state::AppState;
use crate::workspace_state;

fn root(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().canonicalize().unwrap()
}

fn configs(cx: &mut TestAppContext, f: &Files) -> Entity<RunConfigs> {
    f.main.read_with(cx, |m, _| m.run_configs.clone())
}

fn listed(cx: &mut TestAppContext, f: &Files) -> Vec<Listed> {
    let c = configs(cx, f);
    c.update(cx, |c, cx| c.refresh(cx));
    c.read_with(cx, |c, _| c.listed().to_vec())
}

fn only(cx: &mut TestAppContext, f: &Files) -> Listed {
    let mut all = listed(cx, f);
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

fn problem(cx: &mut TestAppContext, f: &Files) -> String {
    only(cx, f).problem.unwrap_or_default()
}

fn config(name: &str, script: Script, source: SourceRef) -> RunConfig {
    RunConfig {
        id: Uuid::new_v4(),
        name: name.into(),
        script,
        source,
        workspace: None,
        database: None,
        schema: None,
        transactions: None,
        stop_on_error: true,
        values: BTreeMap::new(),
    }
}

fn inside(path: &str) -> Script {
    Script::Inside(RelPath::new(path).unwrap())
}

fn save(cx: &mut TestAppContext, f: &Files, place: Place, c: &RunConfig) -> Result<(), SaveError> {
    configs(cx, f).update(cx, |all, cx| all.save(None, (place, c.clone()), cx))
}

/// The connection the window is on, kept in the list of this computer.
fn own_connection(cx: &mut TestAppContext, f: &Files) -> ConnectionProfile {
    let profile = f
        .main
        .read_with(cx, |m, cx| m.conns.read(cx).profile.clone());
    f.store
        .save_connections(std::slice::from_ref(&profile), &[])
        .unwrap();
    profile
}

/// Quit and start again on `profile`.
fn restart(cx: &mut TestAppContext, f: &mut Files, profile: &ConnectionProfile) {
    f.main.update(cx, |m, cx| m.save_drafts(cx));
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    let fake = SessionHandle::fake(&rt);
    cx.update_window(f.window, |_, w, cx| {
        f.view.update(cx, |v, cx| {
            v.close_main_window(w, cx);
            v.open_main_window(profile.clone(), None, fake, w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    f.main = f.view.read_with(cx, |v, _| v.main_window.clone().unwrap());
}

fn new_console(cx: &mut TestAppContext, f: &Files) -> i64 {
    cx.update_window(f.window, |_, w, cx| {
        f.main.update(cx, |m, cx| m.new_default_query_tab(w, cx))
    })
    .unwrap();
    f.main
        .read_with(cx, |m, _| m.tabs[m.active.unwrap()].draft_slot.unwrap())
}

fn run_file(dir: &Path) -> String {
    fs::read_to_string(dir.join(".saveslot/run.toml")).unwrap_or_default()
}

const CLOSED: &str = "Its console was closed.";

#[gpui_kit::test]
fn each_problem_is_named(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let (shop, profile) = add_source(cx, &f, "shop");
    let mut c = config("Report", inside("a.sql"), SourceRef::Workspace(shop));
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    assert_eq!(l.problem, None);
    assert_eq!(l.profile, Some(profile));
    assert_eq!(l.path, Some(root(&dir).join("a.sql")));

    fs::remove_file(dir.path().join("a.sql")).unwrap();
    assert_eq!(problem(cx, &f), "a.sql is not there any more.");
    fs::create_dir(dir.path().join("a.sql")).unwrap();
    assert_eq!(problem(cx, &f), "a.sql is not there any more.");

    let ws = cx.update(|cx| workspace_state::current(cx).unwrap());
    let put = |cx: &mut TestAppContext, c: &RunConfig| {
        ws.read_with(cx, |w, _| {
            w.open
                .change_run_configs(|doc| {
                    for old in doc.configs().0 {
                        doc.remove(old.id);
                    }
                    doc.set(c);
                })
                .unwrap()
        })
    };
    c.script = inside("b.sql");
    c.source = SourceRef::Workspace(Uuid::new_v4());
    put(cx, &c);
    assert_eq!(problem(cx, &f), "Its data source is not there any more.");
    c.source = SourceRef::Workspace(shop);
    c.script = Script::Gone;
    put(cx, &c);
    assert_eq!(problem(cx, &f), "It names no file to run.");

    let mut folder = ConnectionProfile::new("schema files");
    folder.ddl = Some(saveslot_core::DdlSettings {
        path: root(&dir).join("sql"),
        schema: None,
        read_first: Vec::new(),
    });
    let ddl = folder.id;
    let store = f.store.clone();
    ws.update(cx, |w, _| w.save_source(&store, &folder))
        .unwrap();
    c.source = SourceRef::Workspace(ddl);
    c.script = inside("b.sql");
    put(cx, &c);
    assert_eq!(
        problem(cx, &f),
        "schema files is a folder of DDL files, so nothing can run on it."
    );
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_link_out_of_the_workspace_is_a_problem(cx: &mut TestAppContext) {
    let dir = project();
    let elsewhere = tempfile::tempdir().unwrap();
    fs::write(elsewhere.path().join("x.sql"), "select 1;").unwrap();
    std::os::unix::fs::symlink(elsewhere.path().join("x.sql"), dir.path().join("l.sql")).unwrap();
    let f = files_app(cx, Some(dir.path()));
    let (shop, _) = add_source(cx, &f, "shop");
    let c = config("Report", inside("l.sql"), SourceRef::Workspace(shop));
    save(cx, &f, Place::Workspace, &c).unwrap();
    assert_eq!(problem(cx, &f), "l.sql is outside the workspace.");
}

#[gpui_kit::test]
fn a_personal_one_of_a_workspace_is_listed_only_while_it_is_open(cx: &mut TestAppContext) {
    let (dir, outside) = (project(), project());
    let f = files_app(cx, Some(dir.path()));
    let own = SourceRef::Computer(own_connection(cx, &f).id);
    let here = config("Here", Script::File(root(&dir).join("a.sql")), own);
    let always = config("Always", Script::File(root(&outside).join("a.sql")), own);
    for c in [&here, &always] {
        save(cx, &f, Place::Computer, c).unwrap();
    }
    let names = |cx: &mut TestAppContext| -> Vec<String> {
        // Without another refresh: opening and closing a folder brings the list up to date.
        let c = configs(cx, &f);
        c.read_with(cx, |c, _| {
            c.listed().iter().map(|l| l.config.name.clone()).collect()
        })
    };
    assert_eq!(names(cx), ["Here", "Always"]);
    let view = f.view.clone();
    cx.update_window(f.window, |_, w, cx| {
        view.update(cx, |v, cx| v.close_folder(w, cx))
    })
    .unwrap();
    assert_eq!(names(cx), ["Always"]);
    cx.update_window(f.window, |_, w, cx| {
        view.update(cx, |v, cx| v.open_folder(dir.path().to_path_buf(), w, cx))
    })
    .unwrap();
    assert_eq!(names(cx), ["Here", "Always"]);
}

#[gpui_kit::test]
fn a_workspace_cannot_take_over_a_connection_of_this_computer(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let (shop, theirs) = add_source(cx, &f, "shop");
    // The file's id is one of the user's own.
    let mut mine = ConnectionProfile::new("mine");
    mine.id = shop;
    f.store
        .save_connections(std::slice::from_ref(&mine), &[])
        .unwrap();
    let a = Script::File(root(&dir).join("a.sql"));
    save(
        cx,
        &f,
        Place::Computer,
        &config("Mine", a.clone(), SourceRef::Computer(shop)),
    )
    .unwrap();
    assert_eq!(only(cx, &f).profile, Some(mine));
    f.store.save_connections(&[], &[]).unwrap();
    assert_eq!(only(cx, &f).profile, None);
    let c = config("Theirs", a, SourceRef::Workspace(shop));
    save(cx, &f, Place::Computer, &c).unwrap();
    assert_eq!(listed(cx, &f)[1].profile, Some(theirs));
}

#[gpui_kit::test]
fn renaming_a_file_or_its_folder_takes_its_configurations_along(cx: &mut TestAppContext) {
    let dir = project();
    fs::write(dir.path().join("sql/q.sql"), "select 3;").unwrap();
    let f = files_app(cx, Some(dir.path()));
    let (shop, _) = add_source(cx, &f, "shop");
    let source = SourceRef::Workspace(shop);
    let shared = config("Shared", inside("sql/q.sql"), source);
    let personal = config(
        "Personal",
        Script::File(root(&dir).join("sql/q.sql")),
        source,
    );
    save(cx, &f, Place::Workspace, &shared).unwrap();
    save(cx, &f, Place::Computer, &personal).unwrap();
    let paths = |cx: &mut TestAppContext| {
        let all = listed(cx, &f);
        assert!(all.iter().all(|l| l.problem.is_none()), "{all:?}");
        all.into_iter().map(|l| l.path.unwrap()).collect::<Vec<_>>()
    };
    let old = root(&dir).join("sql/q.sql");
    f.panel
        .update(cx, |p, cx| p.rename_entry(&old, "r.sql", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(paths(cx), vec![root(&dir).join("sql/r.sql"); 2]);
    let old = root(&dir).join("sql");
    f.panel
        .update(cx, |p, cx| p.rename_entry(&old, "kept", cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(paths(cx), vec![root(&dir).join("kept/r.sql"); 2]);
    assert!(run_file(dir.path()).contains("file = \"kept/r.sql\""));

    // Out of the workspace: the shared one cannot follow, the personal one can.
    let elsewhere = tempfile::tempdir().unwrap();
    let to = root(&elsewhere).join("r.sql");
    let from = root(&dir).join("kept/r.sql");
    fs::rename(&from, &to).unwrap();
    configs(cx, &f)
        .update(cx, |c, cx| c.script_moved(&from, &to, cx))
        .unwrap();
    let all = listed(cx, &f);
    assert_eq!(
        all[0].problem.as_deref(),
        Some("kept/r.sql is not there any more.")
    );
    assert_eq!((all[1].path.as_ref(), &all[1].problem), (Some(&to), &None));
}

#[gpui_kit::test]
fn closing_a_console_takes_it_out_of_its_configurations(cx: &mut TestAppContext) {
    let mut f = files_app(cx, None);
    let profile = own_connection(cx, &f);
    let source = SourceRef::Computer(profile.id);
    let (first, second) = (new_console(cx, &f), new_console(cx, &f));
    save(
        cx,
        &f,
        Place::Computer,
        &config("One", Script::Console(first), source),
    )
    .unwrap();
    save(
        cx,
        &f,
        Place::Computer,
        &config("Two", Script::Console(second), source),
    )
    .unwrap();
    // The console of the same number on another connection is another console.
    let other = config(
        "Other",
        Script::Console(first),
        SourceRef::Computer(Uuid::new_v4()),
    );
    save(cx, &f, Place::Computer, &other).unwrap();
    f.main.update(cx, |m, cx| m.close_tab(0, cx));
    let scripts = |cx: &mut TestAppContext, f: &Files| -> Vec<Script> {
        listed(cx, f).into_iter().map(|l| l.config.script).collect()
    };
    let want = [
        Script::Gone,
        Script::Console(second),
        Script::Console(first),
    ];
    assert_eq!(scripts(cx, &f), want);
    assert_eq!(listed(cx, &f)[0].problem.as_deref(), Some(CLOSED));
    // The other console has text, so it is there again after a restart.
    let q = f.tab(cx);
    f.type_text(cx, &q, "select 1");
    restart(cx, &mut f, &profile);
    assert_eq!(scripts(cx, &f), want);
}

#[gpui_kit::test]
fn a_console_number_used_again_never_belongs_to_an_old_configuration(cx: &mut TestAppContext) {
    let mut f = files_app(cx, None);
    let profile = own_connection(cx, &f);
    let slot = new_console(cx, &f);
    let c = config(
        "Old",
        Script::Console(slot),
        SourceRef::Computer(profile.id),
    );
    save(cx, &f, Place::Computer, &c).unwrap();
    restart(cx, &mut f, &profile);
    assert_eq!(new_console(cx, &f), slot, "the number is used again");
    assert_eq!(problem(cx, &f), CLOSED);
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_lost_console_stays_lost_when_the_file_cannot_be_written(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    let profile = own_connection(cx, &f);
    let slot = new_console(cx, &f);
    let c = config(
        "Old",
        Script::Console(slot),
        SourceRef::Computer(profile.id),
    );
    save(cx, &f, Place::Computer, &c).unwrap();
    let writable = locked(&f.store.config_dir);
    f.main.update(cx, |m, cx| m.close_tab(0, cx));
    assert_eq!(problem(cx, &f), CLOSED);
    writable();
}

#[gpui_kit::test]
fn a_console_saved_as_a_file_takes_its_configurations_along(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let profile = own_connection(cx, &f);
    let slot = new_console(cx, &f);
    let c = config(
        "Kept",
        Script::Console(slot),
        SourceRef::Computer(profile.id),
    );
    save(cx, &f, Place::Computer, &c).unwrap();
    let q = f.tab(cx);
    f.type_text(cx, &q, "select 'kept';");
    let target = root(&dir).join("kept.sql");
    f.save(cx, &q);
    cx.simulate_new_path_selection(|_| Some(target.clone()));
    cx.run_until_parked();
    let l = only(cx, &f);
    assert_eq!((l.path, l.problem), (Some(target), None));
    let ws = cx.update(|cx| workspace_state::current(cx).unwrap().read(cx).open.doc.id());
    assert_eq!(l.config.workspace, Some(ws), "its file is in the workspace");
}

/// Makes a folder read-only; the result makes it writable again.
#[cfg(unix)]
fn locked(dir: &Path) -> impl FnOnce() + use<> {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = dir.to_path_buf();
    let mode = |dir: &Path, m| fs::set_permissions(dir, fs::Permissions::from_mode(m)).unwrap();
    mode(&dir, 0o555);
    move || mode(&dir, 0o755)
}

#[cfg(unix)]
#[gpui_kit::test]
fn moving_to_the_other_place_writes_the_new_one_first(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let (shop, _) = add_source(cx, &f, "shop");
    let c = config("Report", inside("a.sql"), SourceRef::Workspace(shop));
    save(cx, &f, Place::Workspace, &c).unwrap();
    let all = configs(cx, &f);
    all.update(cx, |all, cx| all.set_last(Place::Workspace, c.id, cx));
    let mut now = c.clone();
    now.script = Script::File(root(&dir).join("a.sql"));
    let shift = |cx: &mut TestAppContext| {
        all.update(cx, |all, cx| {
            all.save(
                Some((Place::Workspace, c.clone())),
                (Place::Computer, now.clone()),
                cx,
            )
        })
    };
    let writable = locked(&f.store.config_dir);
    assert!(matches!(shift(cx), Err(SaveError::Failed(_))));
    writable();
    assert_eq!(only(cx, &f).place, Place::Workspace);
    shift(cx).unwrap();
    assert_eq!(only(cx, &f).place, Place::Computer);
    assert!(!run_file(dir.path()).contains("Report"));
    all.read_with(cx, |all, _| assert_eq!(all.last().unwrap().config.id, c.id));
}

#[gpui_kit::test]
fn saving_over_a_changed_or_deleted_one_is_not_done_unasked(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let (shop, _) = add_source(cx, &f, "shop");
    let c = config("Report", inside("a.sql"), SourceRef::Workspace(shop));
    save(cx, &f, Place::Workspace, &c).unwrap();
    let file = dir.path().join(".saveslot/run.toml");
    let theirs = run_file(dir.path()).replace("a.sql", "b.sql");
    for now_there in [theirs.as_str(), "format = 1\n"] {
        fs::write(&file, now_there).unwrap();
        let mut mine = c.clone();
        mine.schema = Some("s".into());
        let mut elsewhere = mine.clone();
        elsewhere.script = Script::File(root(&dir).join("a.sql"));
        for now in [(Place::Workspace, mine), (Place::Computer, elsewhere)] {
            let done = configs(cx, &f).update(cx, |all, cx| {
                all.save(Some((Place::Workspace, c.clone())), now, cx)
            });
            assert_eq!(done, Err(SaveError::Changed));
        }
        assert_eq!(run_file(dir.path()), now_there);
        assert!(!f.store.config_dir.join("run.toml").exists());
    }
}

#[gpui_kit::test]
fn a_name_is_used_once_in_each_place(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let (shop, _) = add_source(cx, &f, "shop");
    let c = || config("Report", inside("a.sql"), SourceRef::Workspace(shop));
    save(cx, &f, Place::Workspace, &c()).unwrap();
    let again = save(cx, &f, Place::Workspace, &c());
    assert_eq!(again, Err(SaveError::Unfit(Unfit::NameTaken)));
    let mut own = c();
    own.script = Script::File(root(&dir).join("a.sql"));
    save(cx, &f, Place::Computer, &own).unwrap();
    assert_eq!(listed(cx, &f).len(), 2);
    configs(cx, &f)
        .update(cx, |all, cx| all.delete(Place::Computer, own.id, cx))
        .unwrap();
    assert_eq!(only(cx, &f).place, Place::Workspace);
}

#[gpui_kit::test]
fn the_last_used_is_kept_per_workspace_and_over_a_restart(cx: &mut TestAppContext) {
    let dir = project();
    let mut f = files_app(cx, Some(dir.path()));
    let profile = own_connection(cx, &f);
    let (shop, _) = add_source(cx, &f, "shop");
    let shared = config("Shared", inside("a.sql"), SourceRef::Workspace(shop));
    save(cx, &f, Place::Workspace, &shared).unwrap();
    let slot = new_console(cx, &f);
    let mine = config(
        "Mine",
        Script::Console(slot),
        SourceRef::Computer(profile.id),
    );
    save(cx, &f, Place::Computer, &mine).unwrap();
    let last = |cx: &mut TestAppContext, main: &Entity<MainWindow>| {
        main.read_with(cx, |m, cx| {
            let last = m.run_configs.read(cx).last();
            last.map(|l| l.config.name.clone())
        })
    };
    assert_eq!(last(cx, &f.main), None);
    let use_it = |cx: &mut TestAppContext, f: &Files, place, id| {
        configs(cx, f).update(cx, |all, cx| all.set_last(place, id, cx));
    };
    use_it(cx, &f, Place::Workspace, shared.id);
    let folder = |cx: &mut TestAppContext, f: &Files, open: bool| {
        cx.update_window(f.window, |_, w, cx| {
            f.view.update(cx, |v, cx| match open {
                true => v.open_folder(dir.path().to_path_buf(), w, cx),
                false => v.close_folder(w, cx),
            })
        })
        .unwrap();
    };
    folder(cx, &f, false);
    assert_eq!(last(cx, &f.main), None);
    use_it(cx, &f, Place::Computer, mine.id);
    assert_eq!(last(cx, &f.main).as_deref(), Some("Mine"));
    folder(cx, &f, true);
    assert_eq!(last(cx, &f.main).as_deref(), Some("Shared"));
    restart(cx, &mut f, &profile);
    assert_eq!(last(cx, &f.main).as_deref(), Some("Shared"));
    configs(cx, &f)
        .update(cx, |all, cx| all.delete(Place::Workspace, shared.id, cx))
        .unwrap();
    assert_eq!(last(cx, &f.main), None);
}

#[gpui_kit::test]
fn what_is_wrong_with_a_file_is_noted_with_its_place(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let shared = "format = 1\n[[configuration]]\nname = \"No id\"\n";
    fs::write(dir.path().join(".saveslot/run.toml"), shared).unwrap();
    fs::write(f.store.config_dir.join("run.toml"), "version = = 1").unwrap();
    assert_eq!(listed(cx, &f), []);
    let notes = configs(cx, &f).read_with(cx, |c, _| c.notes().to_vec());
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(notes[0].0, Place::Workspace);
    assert!(notes[0].1.starts_with("No id: left out"), "{notes:?}");
    assert_eq!(notes[1].0, Place::Computer);
    assert!(notes[1].1.contains("cannot be read"), "{notes:?}");
}
