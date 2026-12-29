//! Run configurations (ADR-101): the list and what is wrong with each entry, what a run does, the
//! title bar, search and the dialog.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::select::SelectEvent;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, Focusable as _, TestAppContext};
use saveslot_core::run_config::{Place, RunConfig, Script, SourceRef, Unfit};
use saveslot_core::workspace::Mapping;
use saveslot_core::workspace::RelPath;
use saveslot_core::{ConnectionProfile, EnvTag, SqliteOpenMode, SqliteSettings, TxMode};
use saveslot_pg::SessionHandle;
use uuid::Uuid;

use crate::files_ui_tests::{Files, files_app, project};
use crate::keymap_ui_tests::say_yes;
use crate::main_window::MainWindow;
use crate::main_window::run_config::{MenuRow, menu_rows};
use crate::mapping_ui_tests::{add_source, map};
use crate::palette::{PaletteTab, Target};
use crate::query_tab::{QueryTab, RunScope};
use crate::query_ui_tests::{finished, new_query, set_text};
use crate::run_config_dialog::{self, RunConfigDialog, Start};
use crate::run_configs::{Listed, RunConfigs, SaveError, ScriptCopy, TabScript};
use crate::state::AppState;
use crate::ui_tests::connect_profile;
use crate::workspace_state;

pub(crate) fn root(dir: &tempfile::TempDir) -> PathBuf {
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

pub(crate) fn new_console(cx: &mut TestAppContext, f: &Files) {
    cx.update_window(f.window, |_, w, cx| {
        f.main.update(cx, |m, cx| m.new_default_query_tab(w, cx))
    })
    .unwrap();
}

/// A console with `text`, in front.
fn typed_console(cx: &mut TestAppContext, f: &Files, text: &str) -> Entity<QueryTab> {
    new_console(cx, f);
    let q = f.tab(cx);
    f.type_text(cx, &q, text);
    q
}

/// The name of the tab in front.
fn title(cx: &mut TestAppContext, f: &Files) -> String {
    f.main
        .read_with(cx, |m, _| m.tabs[m.active.unwrap()].title.clone())
}

fn scratch(f: &Files, name: &str) -> PathBuf {
    saveslot_store::scratch_dir(&f.store.config_dir).join(name)
}

fn run_file(dir: &Path) -> String {
    fs::read_to_string(dir.join(".saveslot/run.toml")).unwrap_or_default()
}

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
fn a_list_of_connections_that_cannot_be_read_is_left_alone(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    let profile = own_connection(cx, &f);
    let script = f.store.config_dir.join("a.sql");
    fs::write(&script, "select 1").unwrap();
    let source = SourceRef::Computer(profile.id);
    let c = config("Old", Script::File(script), source);
    save(cx, &f, Place::Computer, &c).unwrap();
    fs::write(
        f.store.config_dir.join("connections.toml"),
        "version = [oops",
    )
    .unwrap();
    let l = only(cx, &f);
    assert_eq!(l.problem, None, "what was read before still counts");
    let text = fs::read_to_string(f.store.config_dir.join("connections.toml")).unwrap();
    assert_eq!(text, "version = [oops");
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
    let script = f.store.config_dir.join("mine.sql");
    fs::write(&script, "select 1").unwrap();
    let mine = config(
        "Mine",
        Script::File(script),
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

// ---- a tab with a configuration's settings ------------------------------------------------------

/// The file `path` in a tab, on a session that answers.
fn file_tab(cx: &mut TestAppContext, f: &Files, path: &Path) -> Entity<QueryTab> {
    let q = f.open_file(cx, path);
    answer(cx, &q);
    q
}

fn answer(cx: &mut TestAppContext, q: &Entity<QueryTab>) {
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    q.update(cx, |q, _| q.use_session_for_test(SessionHandle::fake(&rt)));
}

fn run_in(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    q: &Entity<QueryTab>,
    place: Place,
    c: &RunConfig,
) {
    cx.update_window(window, |_, w, cx| {
        q.update(cx, |q, cx| q.run_configured(c, place, w, cx))
    })
    .unwrap();
    finished(cx, q);
}

fn messages(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> Vec<String> {
    q.read_with(cx, |q, _| q.messages_for_test())
}

fn titles(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> Vec<String> {
    q.read_with(cx, |q, _| {
        q.results.iter().map(|r| r.title.to_string()).collect()
    })
}

fn said(cx: &mut TestAppContext, q: &Entity<QueryTab>, what: &str) -> usize {
    messages(cx, q).iter().filter(|m| m.contains(what)).count()
}

/// Any configuration: what it runs is the tab it is given to.
fn settings() -> RunConfig {
    config("Any", inside("a.sql"), SourceRef::Workspace(Uuid::nil()))
}

fn with_values(values: &[(&str, Option<&str>)]) -> RunConfig {
    let mut c = settings();
    c.values = values
        .iter()
        .map(|(n, v)| (n.to_string(), v.map(str::to_string)))
        .collect();
    c
}

/// Name and value of each entry of the open parameter dialog.
fn asked(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> Vec<(String, String)> {
    q.read_with(cx, |q, _| {
        q.pending_params()
            .map(|p| {
                p.entries
                    .iter()
                    .map(|e| (e.name.clone(), e.value.clone()))
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn owned(all: &[(&str, &str)]) -> Vec<(String, String)> {
    all.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

fn mapped_to(schema: &str) -> Mapping {
    Mapping {
        schema: Some(schema.into()),
        ..Mapping::default()
    }
}

/// A data source of the workspace that the file tags `file` and the user `user`, connected.
fn tagged(cx: &mut TestAppContext, f: &mut Files, dir: &Path, file: EnvTag, user: EnvTag) -> Uuid {
    let (shop, _) = add_source(cx, f, "shop");
    let ws = cx.update(|cx| workspace_state::current(cx).unwrap());
    let store = f.store.clone();
    ws.update(cx, |w, _| {
        let mut source = w.open.doc.sources().0.remove(0);
        source.color = file;
        w.open.doc.set_source(&source);
        w.open.save().unwrap();
        if user != file {
            w.user.colors.insert(shop, user);
        }
        store.save_workspace_user(w.open.doc.id(), &w.user).unwrap();
    });
    cx.update_window(f.window, |_, w, cx| {
        f.view
            .update(cx, |v, cx| v.open_folder(dir.to_path_buf(), w, cx))
    })
    .unwrap();
    let profile = cx.update(|cx| {
        let w = workspace_state::current(cx).unwrap();
        w.read(cx).source_in_file(shop).unwrap().clone()
    });
    assert_eq!(profile.color, user);
    restart(cx, f, &profile);
    shop
}

/// Runs `sql` by hand, with `x` for its parameter, and then as a configuration says; both must
/// leave the same behind. Returns the tab the configuration ran in and the results' titles.
fn same_as_by_hand(
    cx: &mut TestAppContext,
    c: &crate::ui_tests::Connected,
    sql: &str,
    stop_on_error: bool,
) -> (Entity<QueryTab>, Vec<String>) {
    let hand = new_query(cx, c.window, &c.ws, Some(sql));
    // Newest first, with what ran on this connection before.
    let ran = |cx: &mut TestAppContext| hand.read_with(cx, |q, cx| q.history_entries(cx).len());
    let before = ran(cx);
    cx.update_window(c.window, |_, w, cx| {
        hand.update(cx, |q, cx| {
            q.set_tx_mode(TxMode::Auto, cx);
            q.stop_on_error = stop_on_error;
            q.run(RunScope::All, w, cx);
            q.confirm_params(vec![Some("v".into())], w, cx);
        })
    })
    .unwrap();
    finished(cx, &hand);
    let statements = ran(cx) - before;
    let configured = new_query(cx, c.window, &c.ws, Some(sql));
    let mut settings = with_values(&[("x", Some("v"))]);
    settings.transactions = Some(TxMode::Auto);
    settings.stop_on_error = stop_on_error;
    run_in(cx, c.window, &configured, Place::Computer, &settings);

    let results = titles(cx, &hand);
    assert_eq!(titles(cx, &configured), results);
    assert_eq!(first_cell(cx, &configured), first_cell(cx, &hand));
    // Times differ from run to run.
    let lines = |cx: &mut TestAppContext, q: &Entity<QueryTab>| -> Vec<String> {
        messages(cx, q)
            .iter()
            .map(|m| m.replace(|c: char| c.is_ascii_digit() || c == '.', ""))
            .collect()
    };
    assert_eq!(lines(cx, &configured), lines(cx, &hand));
    let history: Vec<_> = hand.read_with(cx, |q, cx| {
        let entries = q.history_entries(cx);
        entries
            .into_iter()
            .map(|e| {
                (
                    e.sql,
                    e.outcome,
                    e.rows,
                    e.truncated,
                    e.database,
                    e.profile_id,
                )
            })
            .collect()
    });
    assert!(statements > 0);
    assert_eq!(history.len(), before + 2 * statements, "the same, twice");
    assert_eq!(history[..statements], history[statements..2 * statements]);
    (configured, results)
}

#[gpui_kit::test]
fn a_run_is_the_same_as_by_hand(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let profile = ConnectionProfile::sqlite(
        "file",
        SqliteSettings {
            path: dir.path().join("phase17g.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let c = connect_profile(cx, profile, None, |_| {});
    let sql = "drop table if exists phase17g_t; create table phase17g_t (a int); \
               insert into phase17g_t values (1), (2); select a, :x as x from phase17g_t; \
               select nothing; select 3";
    let (_, results) = same_as_by_hand(cx, &c, sql, true);
    assert_eq!(results.len(), 5, "it stops at the one that fails");
}

#[gpui_kit::test]
fn a_run_is_the_same_as_by_hand_on_every_server(cx: &mut TestAppContext) {
    for (var, table) in [
        ("SAVESLOT_TEST_PG_URL", "phase17g_postgres"),
        ("SAVESLOT_TEST_CRDB_URL", "phase17g_cockroachdb"),
        ("SAVESLOT_TEST_MYSQL_URL", "phase17g_mysql"),
        ("SAVESLOT_TEST_MARIADB_URL", "phase17g_mariadb"),
    ] {
        let Some(c) = crate::ui_tests::connect_main_window(cx, var) else {
            continue;
        };
        // There in both runs: dropping one that is not there says so.
        let setup = format!("create table if not exists {table} (a int)");
        let first = new_query(cx, c.window, &c.ws, Some(&setup));
        crate::query_ui_tests::run(cx, c.window, &first, RunScope::All);
        finished(cx, &first);
        let sql = format!(
            "drop table if exists {table}; create table {table} (a int, b varchar(20)); \
             insert into {table} values (1, :x); select phase17g_nothing; \
             select a, b from {table}"
        );
        let (q, results) = same_as_by_hand(cx, &c, &sql, false);
        assert_eq!(
            results.len(),
            5,
            "{var}: it goes on after the one that fails"
        );
        let rows = |cx: &mut TestAppContext| {
            let count = format!("select count(*) from {table}");
            let other = new_query(cx, c.window, &c.ws, Some(&count));
            crate::query_ui_tests::run(cx, c.window, &other, RunScope::All);
            finished(cx, &other);
            first_cell(cx, &other)
        };
        assert_eq!(rows(cx), "1", "{var}: committed as it ran");

        // Manual: what is not committed is gone with the transaction.
        set_text(
            cx,
            c.window,
            &q,
            &format!("insert into {table} values (2, 'w')"),
            0,
        );
        let mut manual = settings();
        manual.transactions = Some(TxMode::Manual);
        for (commit, left) in [(false, "1"), (true, "2")] {
            run_in(cx, c.window, &q, Place::Computer, &manual);
            assert!(q.read_with(cx, |q, _| q.tx_open()), "{var}");
            cx.update_window(c.window, |_, w, cx| {
                q.update(cx, |q, cx| match commit {
                    true => q.commit(w, cx),
                    false => q.rollback(w, cx),
                })
            })
            .unwrap();
            crate::ui_tests::wait_for(cx, "the transaction ends", |cx| {
                q.read_with(cx, |q, _| !q.tx_open() && !q.is_running())
            });
            assert_eq!(rows(cx), left, "{var}: commit {commit}");
        }
        set_text(cx, c.window, &q, &format!("drop table {table}"), 0);
        manual.transactions = Some(TxMode::Auto);
        run_in(cx, c.window, &q, Place::Computer, &manual);
        assert_eq!(rows(cx), "", "{var}: the table is gone");
    }
}

#[gpui_kit::test]
fn the_settings_are_shown_on_the_tab_and_stay(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q = file_tab(cx, &f, &root(&dir).join("a.sql"));
    let mut c = settings();
    c.schema = Some("sales".into());
    c.transactions = Some(TxMode::Manual);
    c.stop_on_error = false;
    run_in(cx, f.window, &q, Place::Workspace, &c);
    q.read_with(cx, |q, _| {
        assert_eq!(q.results.len(), 1);
        assert_eq!(q.schema.as_deref(), Some("sales"));
        assert_eq!(q.search_path_for_test(), ["sales"]);
        assert_eq!((q.tx_mode, q.stop_on_error), (TxMode::Manual, false));
    });
    // "As the connection" is what a new tab starts with, not what was used before.
    let other = file_tab(cx, &f, &root(&dir).join("b.sql"));
    other.update(cx, |q, cx| q.set_tx_mode(TxMode::Manual, cx));
    let mut c = settings();
    c.database = Some("elsewhere".into());
    run_in(cx, f.window, &other, Place::Workspace, &c);
    other.read_with(cx, |q, _| {
        assert_eq!(q.database, "elsewhere");
        assert_eq!((q.tx_mode, q.stop_on_error), (TxMode::Auto, true));
    });
}

#[gpui_kit::test]
fn the_configurations_schema_wins_over_the_files(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = root(&dir).join("a.sql");
    map(cx, &f, &a, mapped_to("theirs"));
    let q = file_tab(cx, &f, &a);
    let mut c = settings();
    c.schema = Some("ours".into());
    run_in(cx, f.window, &q, Place::Workspace, &c);
    assert_eq!(said(cx, &q, "Schema ours, from the run configuration."), 1);
    assert_eq!(said(cx, &q, "Schema theirs"), 0);
    // By hand it stays, and need not be set again.
    crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
    finished(cx, &q);
    assert_eq!(
        (said(cx, &q, "Schema ours"), said(cx, &q, "Schema theirs")),
        (1, 0)
    );
}

#[gpui_kit::test]
fn without_a_schema_the_files_own_applies(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = root(&dir).join("a.sql");
    map(cx, &f, &a, mapped_to("theirs"));
    let q = file_tab(cx, &f, &a);
    let mut c = settings();
    c.schema = Some("ours".into());
    run_in(cx, f.window, &q, Place::Workspace, &c);
    run_in(cx, f.window, &q, Place::Workspace, &settings());
    assert_eq!(said(cx, &q, "Schema theirs, as the file is mapped."), 1);
    assert_eq!(
        q.read_with(cx, |q, _| q.schema.clone()).as_deref(),
        Some("theirs")
    );
}

#[gpui_kit::test]
fn the_configurations_schema_ends_with_a_change_by_hand(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let a = root(&dir).join("a.sql");
    let q = file_tab(cx, &f, &a);
    let mut c = settings();
    c.schema = Some("ours".into());
    let run_all = |cx: &mut TestAppContext| {
        // A new session, to which every schema has to be told again.
        answer(cx, &q);
        crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
        finished(cx, &q);
    };
    run_in(cx, f.window, &q, Place::Workspace, &c);
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.set_schema("chosen".into(), w, cx))
    })
    .unwrap();
    finished(cx, &q);
    run_all(cx);
    assert_eq!(said(cx, &q, "Schema ours"), 1, "{:?}", messages(cx, &q));
    assert_eq!(
        q.read_with(cx, |q, _| q.schema.clone()).as_deref(),
        Some("chosen")
    );

    run_in(cx, f.window, &q, Place::Workspace, &c);
    map(cx, &f, &a, mapped_to("mapped"));
    run_all(cx);
    assert_eq!(
        (said(cx, &q, "Schema ours"), said(cx, &q, "Schema mapped")),
        (2, 1)
    );
    assert_eq!(
        q.read_with(cx, |q, _| q.schema.clone()).as_deref(),
        Some("mapped")
    );
}

#[gpui_kit::test]
fn with_every_value_there_is_no_question(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q = file_tab(cx, &f, &root(&dir).join("a.sql"));
    set_text(cx, f.window, &q, "select :month, :region", 0);
    let c = with_values(&[
        ("month", Some("2026-12")),
        ("region", None),
        ("old", Some("x")),
    ]);
    run_in(cx, f.window, &q, Place::Workspace, &c);
    assert!(asked(cx, &q).is_empty());
    assert!(!f.dialog(cx));
    assert_eq!(titles(cx, &q).len(), 1);
    // The next run by hand asks, with these filled in as the last ones.
    crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
    assert_eq!(
        asked(cx, &q),
        owned(&[("month", "2026-12"), ("region", "")])
    );
}

#[gpui_kit::test]
fn a_missing_value_asks_with_the_others_filled_in(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q = file_tab(cx, &f, &root(&dir).join("a.sql"));
    set_text(cx, f.window, &q, "select :month, :region", 0);
    let used = with_values(&[("month", Some("last")), ("region", Some("north"))]);
    run_in(cx, f.window, &q, Place::Workspace, &used);
    let c = with_values(&[("month", Some("2026-12"))]);
    save(
        cx,
        &f,
        Place::Computer,
        &with_values(&[("month", Some("2026-12"))]),
    )
    .ok();
    let before = run_file(dir.path());
    run_in(cx, f.window, &q, Place::Workspace, &c);
    assert_eq!(
        asked(cx, &q),
        owned(&[("month", "2026-12"), ("region", "north")])
    );
    assert!(f.dialog(cx));
    // What is typed is remembered for the tab, not written into the configuration.
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| {
            q.confirm_params(vec![Some("typed".into()), Some("south".into())], w, cx)
        })
    })
    .unwrap();
    finished(cx, &q);
    assert_eq!(run_file(dir.path()), before);
    crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
    assert_eq!(
        asked(cx, &q),
        owned(&[("month", "typed"), ("region", "south")])
    );
}

#[gpui_kit::test]
fn a_secret_is_asked_for_every_time(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q = file_tab(cx, &f, &root(&dir).join("a.sql"));
    set_text(cx, f.window, &q, "select :month, :api_token", 0);
    // As if somebody had got one past the file's check.
    let c = with_values(&[("month", Some("12")), ("api_token", Some("hush"))]);
    for _ in 0..2 {
        run_in(cx, f.window, &q, Place::Computer, &c);
        assert_eq!(asked(cx, &q), owned(&[("month", "12"), ("api_token", "")]));
        cx.update_window(f.window, |_, w, cx| {
            q.update(cx, |q, cx| {
                q.confirm_params(vec![Some("12".into()), Some("typed".into())], w, cx)
            })
        })
        .unwrap();
        finished(cx, &q);
    }
}

#[gpui_kit::test]
fn a_shared_text_value_is_always_shown(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q = file_tab(cx, &f, &root(&dir).join("a.sql"));
    set_text(cx, f.window, &q, "select * from ${table}", 0);
    let c = with_values(&[("table", Some("orders; drop table orders"))]);
    run_in(cx, f.window, &q, Place::Workspace, &c);
    assert_eq!(
        asked(cx, &q),
        owned(&[("table", "orders; drop table orders")])
    );
    assert!(titles(cx, &q).is_empty(), "nothing has run");
    // One of this computer is the user's own text.
    run_in(
        cx,
        f.window,
        &q,
        Place::Computer,
        &with_values(&[("table", Some("orders"))]),
    );
    assert!(asked(cx, &q).is_empty());
    assert_eq!(titles(cx, &q).len(), 1);
}

/// What a refused run must leave alone.
fn setting(
    cx: &mut TestAppContext,
    q: &Entity<QueryTab>,
) -> impl PartialEq + std::fmt::Debug + use<> {
    q.read_with(cx, |q, _| {
        (
            q.database.clone(),
            q.schema.clone(),
            q.tx_mode,
            q.stop_on_error,
        )
    })
}

fn all_changed() -> RunConfig {
    let mut c = settings();
    c.database = Some("elsewhere".into());
    c.schema = Some("ours".into());
    c.transactions = Some(TxMode::Manual);
    c.stop_on_error = false;
    c
}

#[gpui_kit::test]
fn an_open_transaction_or_a_running_statement_refuses_and_changes_nothing(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q = file_tab(cx, &f, &root(&dir).join("a.sql"));
    let before = setting(cx, &q);
    set_text(cx, f.window, &q, "begin", 0);
    crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
    finished(cx, &q);
    run_in(cx, f.window, &q, Place::Computer, &all_changed());
    assert_eq!(said(cx, &q, "open transaction"), 1);
    assert_eq!(setting(cx, &q), before);
    set_text(cx, f.window, &q, "rollback; select sleep 300", 0);
    crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
    assert!(q.read_with(cx, |q, _| q.is_running()));
    run_in(cx, f.window, &q, Place::Computer, &all_changed());
    assert_eq!(said(cx, &q, "still running in this tab"), 1);
    assert_eq!(setting(cx, &q), before);
}

#[gpui_kit::test]
fn a_transaction_ended_in_another_console_does_not_keep_the_old_database(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    new_console(cx, &f);
    let owner = f.tab(cx);
    let shared = owner.read_with(cx, |q, _| q.tab_id_for_test());
    let session = SessionHandle::fake(&cx.update(|cx| cx.global::<AppState>().runtime.clone()));
    owner.update(cx, |q, _| q.use_session_for_test(session.clone()));
    let conns = f.main.read_with(cx, |m, _| m.conns.clone());
    conns.update(cx, |c, cx| c.register_data_session(shared, session, cx));
    let run = |cx: &mut TestAppContext, sql: &str| {
        set_text(cx, f.window, &owner, sql, 0);
        crate::query_ui_tests::run(cx, f.window, &owner, RunScope::All);
        finished(cx, &owner);
    };
    run(cx, "begin");
    new_console(cx, &f);
    let q = f.tab(cx);
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| q.attach_to(shared, w, cx))
    })
    .unwrap()
    .unwrap();
    assert!(q.read_with(cx, |q, _| q.tx_open()));
    run(cx, "commit");
    set_text(cx, f.window, &q, "select 'moved'", 0);
    let mut c = settings();
    c.database = Some("other".into());
    run_in(cx, f.window, &q, Place::Computer, &c);
    assert_eq!(q.read_with(cx, |q, _| q.database.clone()), "other");
}

#[gpui_kit::test]
fn a_file_for_another_data_source_refuses_and_changes_nothing(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let (shop, _) = add_source(cx, &f, "shop");
    let a = root(&dir).join("a.sql");
    let mapping = Mapping {
        source: Some(shop),
        ..Mapping::default()
    };
    map(cx, &f, &a, mapping);
    let q = file_tab(cx, &f, &a);
    let before = setting(cx, &q);
    run_in(cx, f.window, &q, Place::Workspace, &all_changed());
    assert_eq!(said(cx, &q, "This file is mapped to shop"), 1);
    assert_eq!(setting(cx, &q), before);
    assert!(titles(cx, &q).is_empty());
}

#[gpui_kit::test]
fn a_schema_the_engine_does_not_have_refuses_and_changes_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let profile = ConnectionProfile::sqlite(
        "file",
        SqliteSettings {
            path: dir.path().join("phase17g_s.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let c = connect_profile(cx, profile, None, |_| {});
    let q = new_query(cx, c.window, &c.ws, Some("select 1"));
    let before = setting(cx, &q);
    run_in(cx, c.window, &q, Place::Computer, &all_changed());
    let log = messages(cx, &q);
    assert_eq!(said(cx, &q, "asks for the schema ours"), 1, "{log:?}");
    assert_eq!(setting(cx, &q), before);
}

#[gpui_kit::test]
fn the_configurations_schema_is_the_servers(cx: &mut TestAppContext) {
    for (var, schema, ask) in [
        ("SAVESLOT_TEST_PG_URL", "pg_catalog", "show search_path"),
        ("SAVESLOT_TEST_CRDB_URL", "pg_catalog", "show search_path"),
        (
            "SAVESLOT_TEST_MYSQL_URL",
            "information_schema",
            "select database()",
        ),
        (
            "SAVESLOT_TEST_MARIADB_URL",
            "information_schema",
            "select database()",
        ),
    ] {
        let Some(c) = crate::ui_tests::connect_main_window(cx, var) else {
            continue;
        };
        let q = new_query(cx, c.window, &c.ws, Some(ask));
        let mut settings = settings();
        settings.schema = Some(schema.into());
        run_in(cx, c.window, &q, Place::Computer, &settings);
        let shown = q.read_with(cx, |q, cx| q.first_cell_for_test(cx));
        let log = messages(cx, &q);
        assert!(
            shown.as_ref().is_some_and(|v| v.contains(schema)),
            "{var}: {shown:?} {log:?}"
        );
        if var.contains("MYSQL") || var.contains("MARIADB") {
            // One that is not there: the script does not run in the old one instead.
            settings.schema = Some("phase17g_nowhere".into());
            let before = titles(cx, &q);
            run_in(cx, c.window, &q, Place::Computer, &settings);
            assert_eq!(
                titles(cx, &q).len(),
                before.len() - 1,
                "the old result went"
            );
            assert_eq!(said(cx, &q, "phase17g_nowhere, from"), 0);
        }
    }
}

#[gpui_kit::test]
fn a_shared_auto_commit_is_smart_on_production_and_says_so(cx: &mut TestAppContext) {
    let why = "This connection is tagged production, so this shared configuration runs in Smart \
               mode, not Auto-commit.";
    let mut auto = settings();
    auto.transactions = Some(TxMode::Auto);
    auto.stop_on_error = false;
    let stops = "This connection is tagged production, so this shared configuration stops at the \
                 first error.";
    for (file, user, tagged_prod) in [
        (EnvTag::Prod, EnvTag::Prod, true),
        (EnvTag::Prod, EnvTag::Dev, true),
        (EnvTag::Dev, EnvTag::Prod, true),
        (EnvTag::Dev, EnvTag::Dev, false),
    ] {
        let dir = project();
        let mut f = files_app(cx, Some(dir.path()));
        tagged(cx, &mut f, dir.path(), file, user);
        let q = file_tab(cx, &f, &root(&dir).join("a.sql"));
        run_in(cx, f.window, &q, Place::Workspace, &auto);
        let mode = q.read_with(cx, |q, _| q.tx_mode);
        let want = if tagged_prod {
            TxMode::Smart
        } else {
            TxMode::Auto
        };
        assert_eq!(mode, want, "{file:?} {user:?}");
        assert_eq!(said(cx, &q, why), usize::from(tagged_prod));
        assert_eq!(said(cx, &q, stops), usize::from(tagged_prod));
        assert_eq!(q.read_with(cx, |q, _| q.stop_on_error), tagged_prod);
        // The user's own choice is theirs.
        run_in(cx, f.window, &q, Place::Computer, &auto);
        assert!(!q.read_with(cx, |q, _| q.stop_on_error));
        assert_eq!(q.read_with(cx, |q, _| q.tx_mode), TxMode::Auto);
        // As the connection is what a tab by hand would have.
        run_in(cx, f.window, &q, Place::Workspace, &settings());
        let by_hand = TxMode::default_for(user == EnvTag::Prod);
        assert_eq!(q.read_with(cx, |q, _| q.tx_mode), by_hand);
    }
}

#[gpui_kit::test]
fn production_still_confirms_and_a_read_only_connection_still_refuses(cx: &mut TestAppContext) {
    for read_only in [false, true] {
        let mut profile = ConnectionProfile::new("guarded");
        profile.color = EnvTag::Prod;
        profile.read_only = read_only;
        let (window, _main, q) = crate::query_ui_tests::fake_main_window_with(cx, profile);
        set_text(cx, window, &q, "select 1; delete from ${table}", 0);
        let mut c = with_values(&[("table", Some("t"))]);
        c.transactions = Some(TxMode::Auto);
        run_in(cx, window, &q, Place::Computer, &c);
        assert!(titles(cx, &q).is_empty(), "nothing has run");
        let held = q.read_with(cx, |q, _| {
            let pending = q.pending_guard()?;
            Some(
                pending
                    .findings
                    .iter()
                    .map(|f| f.sql.clone())
                    .collect::<Vec<_>>(),
            )
        });
        if read_only {
            assert_eq!(held, None);
            assert_eq!(said(cx, &q, "Statement 2:"), 1);
        } else {
            assert_eq!(held, Some(vec!["delete from t".to_string()]));
        }
    }
}

#[gpui_kit::test]
fn the_whole_script_runs_whatever_is_selected(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    let q = file_tab(cx, &f, &root(&dir).join("a.sql"));
    set_text(cx, f.window, &q, "select 1; select 2; select 3", 0);
    f.key(
        cx,
        "shift-right shift-right shift-right shift-right shift-right shift-right",
    );
    run_in(cx, f.window, &q, Place::Workspace, &settings());
    assert_eq!(titles(cx, &q).len(), 3);
    // An empty one has nothing to run, and says so without touching the tab.
    let before = setting(cx, &q);
    set_text(cx, f.window, &q, "-- nothing", 0);
    run_in(cx, f.window, &q, Place::Workspace, &all_changed());
    assert_eq!(setting(cx, &q), before);
}

// ---- from the main window ------------------------------------------------------------------------

/// A data source of the workspace that is an SQLite file in `dir`, and answers.
fn sqlite_source(
    cx: &mut TestAppContext,
    f: &Files,
    dir: &Path,
    name: &str,
) -> (SourceRef, ConnectionProfile) {
    let profile = ConnectionProfile::sqlite(
        name,
        SqliteSettings {
            path: dir.join(format!("{name}.sqlite")),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    let source = SourceRef::Workspace(profile.id);
    let store = f.store.clone();
    let saved = cx.update(|cx| {
        workspace_state::current(cx)
            .unwrap()
            .update(cx, |w, _| w.save_source(&store, &profile))
    });
    f.view
        .read_with(cx, |v, _| v.connections.clone())
        .update(cx, |m, cx| m.load_workspace(cx));
    (source, saved.unwrap())
}

/// Wait for a main window that is on `profile`.
fn arrive(cx: &mut TestAppContext, f: &mut Files, profile: &ConnectionProfile) {
    let view = f.view.clone();
    let on = |cx: &mut TestAppContext| {
        view.read_with(cx, |v, cx| {
            let main = v.main_window.clone()?;
            (main.read(cx).conns.read(cx).profile.id == profile.id).then_some(main)
        })
    };
    crate::ui_tests::wait_for(cx, "the other main window", |cx| on(cx).is_some());
    f.main = on(cx).unwrap();
    cx.run_until_parked();
}

/// The app with the folder `dir` open, connected to its data source "shop".
pub(crate) fn at_shop(cx: &mut TestAppContext, dir: &Path) -> (Files, SourceRef) {
    let mut f = files_app(cx, Some(dir));
    let (source, profile) = sqlite_source(cx, &f, dir, "shop");
    connect_to(cx, &mut f, &profile);
    (f, source)
}

fn connect_to(cx: &mut TestAppContext, f: &mut Files, profile: &ConnectionProfile) {
    cx.update_window(f.window, |_, w, cx| {
        f.view.update(cx, |v, cx| v.close_main_window(w, cx))
    })
    .unwrap();
    f.view
        .read_with(cx, |v, _| v.connections.clone())
        .update(cx, |m, cx| m.connect_with(profile.clone(), None, cx));
    arrive(cx, f, profile);
    // The first connection's "Connection lost" would lie over the title bar.
    cx.update_window(f.window, |_, w, cx| w.clear_notifications(cx))
        .unwrap();
}

/// Choose `l` in the menu `times` times at once.
fn press(cx: &mut TestAppContext, f: &Files, l: &Listed, times: usize) {
    cx.update_window(f.window, |_, w, cx| {
        for _ in 0..times {
            f.main.update(cx, |m, cx| m.run_configuration(l, w, cx));
        }
    })
    .unwrap();
    cx.run_until_parked();
}

/// Run `l` and wait for its tab.
fn run_listed(cx: &mut TestAppContext, f: &Files, l: &Listed) -> Entity<QueryTab> {
    press(cx, f, l, 1);
    crate::ui_tests::wait_for(cx, "the file is read", |cx| {
        f.main
            .read_with(cx, |m, _| !m.opening_configuration_for_test())
    });
    let q = f.tab(cx);
    finished(cx, &q);
    q
}

fn first_cell(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> String {
    q.read_with(cx, |q, cx| q.first_cell_for_test(cx))
        .unwrap_or_default()
}

fn notices(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(crate::notify::said_for_test)
}

/// Its script was not even opened.
fn nothing_ran(cx: &mut TestAppContext, f: &Files) {
    cx.run_until_parked();
    f.main.read_with(cx, |m, cx| {
        for q in m.tabs.iter().filter_map(|t| t.query_view()) {
            let q = q.read(cx);
            assert!(q.results.is_empty() && !q.is_running());
        }
    });
}

#[gpui_kit::test]
fn running_opens_the_file_and_runs_all_of_it(cx: &mut TestAppContext) {
    let dir = project();
    fs::write(dir.path().join("a.sql"), "select 41; select 42;").unwrap();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    let tabs = f.tabs(cx);
    let q = run_listed(cx, &f, &l);
    assert_eq!(titles(cx, &q).len(), 2);
    assert_eq!(f.tabs(cx), tabs + 1);
    let last = configs(cx, &f).read_with(cx, |c, _| c.last().map(|l| l.config.id));
    assert_eq!(last, Some(c.id));
    // The same tab the next time.
    run_listed(cx, &f, &l);
    assert_eq!(f.tabs(cx), tabs + 1);
}

#[gpui_kit::test]
fn an_open_tab_runs_its_unsaved_text(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    let q = f.open_file(cx, &root(&dir).join("a.sql"));
    f.type_text(cx, &q, "select 'typed'");
    let ran = run_listed(cx, &f, &l);
    assert_eq!(ran, q);
    assert_eq!(first_cell(cx, &q), "typed");
    let disk = fs::read_to_string(dir.path().join("a.sql")).unwrap();
    assert_eq!(disk, "select 1;", "running saves nothing");
}

#[gpui_kit::test]
fn a_file_changed_on_disk_runs_as_it_is_now(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    run_listed(cx, &f, &l);
    fs::write(dir.path().join("a.sql"), "select 'pulled';").unwrap();
    let q = run_listed(cx, &f, &l);
    assert_eq!(first_cell(cx, &q), "pulled");
}

#[gpui_kit::test]
fn pressing_run_twice_runs_once(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    let tabs = f.tabs(cx);
    press(cx, &f, &l, 2);
    let q = f.tab(cx);
    finished(cx, &q);
    assert_eq!(f.tabs(cx), tabs + 1);
    assert_eq!(said(cx, &q, "[1] select 1"), 1);
    assert_eq!(said(cx, &q, "still running"), 0);
}

#[gpui_kit::test]
fn a_double_click_runs_once(cx: &mut TestAppContext) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent};
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    configs(cx, &f).update(cx, |all, cx| all.set_last(Place::Workspace, c.id, cx));
    for click_count in [1, 2] {
        let mut cx = gpui_kit::VisualTestContext::from_window(f.window, cx);
        cx.update(|w, _| w.refresh());
        cx.run_until_parked();
        let position = cx.debug_bounds("title-run").unwrap().center();
        let button = MouseButton::Left;
        cx.simulate_event(MouseDownEvent {
            button,
            position,
            click_count,
            ..Default::default()
        });
        cx.simulate_event(MouseUpEvent {
            button,
            position,
            click_count,
            ..Default::default()
        });
        cx.run_until_parked();
        // The first run is over before the second click.
        ran(&mut cx, &f);
    }
    let q = f.tab(cx);
    assert_eq!(said(cx, &q, "[1] select 1"), 1);
}

#[gpui_kit::test]
fn a_file_too_large_for_the_editor_names_the_other_way(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    let path = root(&dir).join("a.sql");
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(saveslot_store::MAX_TEXT_FILE + 1).unwrap();
    press(cx, &f, &l, 1);
    crate::ui_tests::wait_for(cx, "the file is read", |cx| !notices(cx).is_empty());
    let want = format!(
        "{} is larger than 8 MiB. Use Run SQL script… for it.",
        path.display()
    );
    assert_eq!(notices(cx).last(), Some(&want));
    nothing_ran(cx, &f);
    // It can be tried again.
    fs::write(&path, "select 1;").unwrap();
    let q = run_listed(cx, &f, &l);
    assert_eq!(titles(cx, &q).len(), 1);
}

#[gpui_kit::test]
fn one_that_changed_since_the_menu_opened_does_not_run(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let mut c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let old = only(cx, &f);
    // A colleague's change arrives.
    c.script = inside("b.sql");
    let ws = cx.update(|cx| workspace_state::current(cx).unwrap());
    let change = |cx: &mut TestAppContext,
                  change: &dyn Fn(&mut saveslot_core::run_config::RunConfigDoc)| {
        ws.read_with(cx, |w, _| w.open.change_run_configs(change).unwrap());
    };
    change(cx, &|doc| doc.set(&c));
    press(cx, &f, &old, 1);
    assert_eq!(
        notices(cx).last().map(String::as_str),
        Some("Report was changed. Look at it and run it again.")
    );
    nothing_ran(cx, &f);
    let new = only(cx, &f);
    let q = run_listed(cx, &f, &new);
    assert_eq!(first_cell(cx, &q), "2");

    change(cx, &|doc| {
        doc.remove(c.id);
    });
    press(cx, &f, &new, 1);
    assert_eq!(
        notices(cx).last().map(String::as_str),
        Some("Report is not there any more.")
    );
    assert_eq!(said(cx, &q, "[1] select 2"), 1);
}

#[gpui_kit::test]
fn a_broken_one_says_why_and_runs_nothing(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    // Broken after the menu was drawn.
    let l = only(cx, &f);
    fs::remove_file(dir.path().join("a.sql")).unwrap();
    press(cx, &f, &l, 1);
    assert!(f.dialog(cx));
    nothing_ran(cx, &f);
}

#[gpui_kit::test]
fn the_wrong_connection_runs_nothing_before_and_after_the_switch(cx: &mut TestAppContext) {
    let dir = project();
    let (mut f, _) = at_shop(cx, &root(&dir));
    let (source, other) = sqlite_source(cx, &f, &root(&dir), "stock");
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    let shop = f.main.clone();
    press(cx, &f, &l, 1);
    assert!(f.dialog(cx));
    nothing_ran(cx, &f);
    f.key(cx, "escape");
    let still = f.view.read_with(cx, |v, _| v.main_window.clone());
    assert_eq!(still, Some(shop), "Cancel stays where it was");

    press(cx, &f, &l, 1);
    let all = shown(cx, &f);
    let there = |t: &str| all.iter().any(|a| a.contains(t));
    assert!(there("Report runs on stock"), "{all:?}");
    assert!(there("Switch to stock") && there("Cancel"), "{all:?}");
    say_yes(cx, f.window);
    arrive(cx, &mut f, &other);
    crate::ui_tests::wait_for(cx, "the file is open", |cx| f.tabs(cx) > 0);
    assert!(!f.dialog(cx), "asked once is enough");
    f.main.read_with(cx, |m, _| {
        assert_eq!(m.tabs[m.active.unwrap()].title, "a.sql")
    });
    nothing_ran(cx, &f);
    let last = configs(cx, &f).read_with(cx, |c, _| c.last().map(|l| l.config.id));
    assert_eq!(last, Some(c.id));
    assert_eq!(
        notices(cx).last().map(String::as_str),
        Some("Report has not run yet. Run it when you are ready.")
    );
}

#[gpui_kit::test]
fn switching_still_asks_about_unsaved_work(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let (source, _) = sqlite_source(cx, &f, &root(&dir), "stock");
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    new_console(cx, &f);
    let q = f.tab(cx);
    set_text(cx, f.window, &q, "begin", 0);
    crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
    finished(cx, &q);
    assert!(q.read_with(cx, |q, _| q.tx_open()));
    press(cx, &f, &l, 1);
    assert!(f.dialog(cx));
    say_yes(cx, f.window);
    assert!(f.dialog(cx), "the transaction is asked about");
    f.key(cx, "escape");
    assert!(q.read_with(cx, |q, _| q.tx_open()));
    f.view
        .read_with(cx, |v, _| assert_eq!(v.main_window.as_ref(), Some(&f.main)));
}

#[gpui_kit::test]
fn another_connection_forgets_what_was_waiting(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(dir.path()));
    // It cannot be reached, so the switch ends at the list of connections.
    let (shop, profile) = add_source(cx, &f, "shop");
    let c = config("Report", inside("a.sql"), SourceRef::Workspace(shop));
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    press(cx, &f, &l, 1);
    assert!(f.dialog(cx));
    say_yes(cx, f.window);
    let rt = cx.update(|cx| cx.global::<AppState>().runtime.clone());
    for profile in [ConnectionProfile::new("another"), profile] {
        let fake = SessionHandle::fake(&rt);
        cx.update_window(f.window, |_, w, cx| {
            f.view.update(cx, |v, cx| {
                v.open_main_window(profile.clone(), None, fake, w, cx);
            })
        })
        .unwrap();
        cx.run_until_parked();
        let main = f.view.read_with(cx, |v, _| v.main_window.clone().unwrap());
        assert_eq!(main.read_with(cx, |m, _| m.tabs.len()), 0);
        cx.update_window(f.window, |_, w, cx| {
            f.view.update(cx, |v, cx| v.close_main_window(w, cx))
        })
        .unwrap();
    }
}

// ---- the title bar, search and commands ----------------------------------------------------------

/// Every text on screen, and what a screen reader says for what has none.
pub(crate) fn shown(cx: &mut TestAppContext, f: &Files) -> Vec<String> {
    crate::ui_tests::assert_labels_have_their_own_ids(cx);
    cx.update_window(f.window, |_, w, cx| {
        w.render_frame(cx);
        use gpui_kit::base::test_support::{snapshots, texts};
        let texts: Vec<String> = texts(w).iter().map(|t| t.text().to_owned()).collect();
        let labels = snapshots(w).into_iter();
        let labels =
            labels.flat_map(|e| [e.label(), e.description()].map(|said| said.map(str::to_owned)));
        texts.into_iter().chain(labels.flatten()).collect()
    })
    .unwrap()
}

pub(crate) fn sees(cx: &mut TestAppContext, f: &Files, text: &str) -> bool {
    shown(cx, f).iter().any(|t| t == text)
}

pub(crate) fn click(cx: &mut TestAppContext, f: &Files, name: &'static str) {
    crate::ddl_folder_ui_tests::click(cx, f.window, name, gpui_kit::MouseButton::Left);
}

pub(crate) fn is_drawn(cx: &mut TestAppContext, f: &Files, name: &'static str) -> bool {
    !crate::ddl_folder_ui_tests::drawn(cx, f.window, &[name]).is_empty()
}

fn rows(cx: &mut TestAppContext, f: &Files) -> Vec<String> {
    configs(cx, f).read_with(cx, |c, _| {
        menu_rows(c, true)
            .into_iter()
            .map(|r| match r {
                MenuRow::Heading(t) => format!("# {t}"),
                MenuRow::Entry(l) => format!("{}: {}", l.config.name, l.detail()),
                MenuRow::Note(t) => format!("({t})"),
                MenuRow::SaveTab => "+save".into(),
                MenuRow::Edit => "+edit".into(),
            })
            .collect()
    })
}

pub(crate) fn palette(
    cx: &mut TestAppContext,
    f: &Files,
    tab: PaletteTab,
    q: &str,
) -> Vec<(String, Target)> {
    let p = cx
        .update_window(f.window, |_, w, cx| {
            f.main.update(cx, |m, cx| m.open_search(tab, w, cx))
        })
        .unwrap();
    cx.update_window(f.window, |_, w, cx| {
        p.update(cx, |p, cx| p.set_query_for_test(q, w, cx))
    })
    .unwrap();
    p.read_with(cx, |p, _| p.results_for_test())
}

pub(crate) fn dispatch(cx: &mut TestAppContext, f: &Files, action: impl gpui_kit::Action) {
    cx.update_window(f.window, |_, w, cx| {
        let focus = f.main.read(cx).focus_handle(cx);
        w.focus(&focus, cx);
        w.render_frame(cx);
        w.dispatch_action(Box::new(action), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Wait until the active tab has run once.
fn ran(cx: &mut TestAppContext, f: &Files) -> Entity<QueryTab> {
    crate::ui_tests::wait_for(cx, "a result", |cx| {
        f.main.read_with(cx, |m, cx| {
            m.active
                .and_then(|a| m.tabs[a].query_view())
                .is_some_and(|q| !q.read(cx).results.is_empty() && !q.read(cx).is_running())
        })
    });
    f.tab(cx)
}

#[gpui_kit::test]
fn the_button_names_the_last_used_or_opens_the_menu(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    assert!(!is_drawn(cx, &f, "title-run"));
    click(cx, &f, "title-run-menu");
    click(cx, &f, "run-config-entry-1");
    let q = ran(cx, &f);
    assert_eq!(first_cell(cx, &q), "1");
    assert!(!is_drawn(cx, &f, "run-config-entry-1"), "the menu closed");
    // Now it has a name, and runs without the menu.
    click(cx, &f, "title-run");
    crate::ui_tests::wait_for(cx, "the second run", |cx| said(cx, &q, "[1] select 1") == 2);
    configs(cx, &f)
        .update(cx, |all, cx| all.delete(Place::Workspace, c.id, cx))
        .unwrap();
    assert!(!is_drawn(cx, &f, "title-run"));
    assert!(is_drawn(cx, &f, "title-run-menu"));
}

#[gpui_kit::test]
fn the_menu_lists_both_places_and_the_reason_of_a_broken_one(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    assert_eq!(rows(cx, &f), ["+save", "+edit"]);
    save(
        cx,
        &f,
        Place::Workspace,
        &config("Shared", inside("a.sql"), source),
    )
    .unwrap();
    let file = Script::File(root(&dir).join("b.sql"));
    save(cx, &f, Place::Computer, &config("Mine", file, source)).unwrap();
    fs::remove_file(dir.path().join("b.sql")).unwrap();
    let gone = format!(
        "Mine: {} is not there any more.",
        root(&dir).join("b.sql").display()
    );
    click(cx, &f, "title-run-menu");
    let want = ["# This workspace", "Shared: shop", "# This computer"];
    let all = rows(cx, &f);
    assert_eq!(all[..3], want);
    assert_eq!(all[3], gone, "read again when the menu opened");
    assert!(sees(cx, &f, "shop"));
    assert!(sees(cx, &f, gone.strip_prefix("Mine: ").unwrap()));
    // Choosing it says why.
    click(cx, &f, "run-config-entry-3");
    assert!(f.dialog(cx));
    let all = shown(cx, &f);
    assert!(all.iter().any(|t| t == "Mine cannot run"), "{all:?}");
    nothing_ran(cx, &f);
}

#[gpui_kit::test]
fn opening_the_menu_reads_the_file_again(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let ws = cx.update(|cx| workspace_state::current(cx).unwrap());
    ws.read_with(cx, |w, _| {
        w.open
            .change_run_configs(|doc| doc.set(&config("Pulled", inside("a.sql"), source)))
            .unwrap()
    });
    assert_eq!(rows(cx, &f), ["+save", "+edit"]);
    click(cx, &f, "title-run-menu");
    assert!(is_drawn(cx, &f, "run-config-entry-1"), "in the menu itself");
}

#[gpui_kit::test]
fn what_was_left_out_of_a_file_is_said_in_the_menu(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    save(
        cx,
        &f,
        Place::Workspace,
        &config("Shared", inside("a.sql"), source),
    )
    .unwrap();
    let text = run_file(dir.path());
    let twice = format!("{text}\n[[configuration]]\nname = \"No id\"\nfile = \"a.sql\"\n");
    fs::write(dir.path().join(".saveslot/run.toml"), twice).unwrap();
    click(cx, &f, "title-run-menu");
    let all = rows(cx, &f);
    assert_eq!(all.len(), 5, "{all:?}");
    assert!(all[2].contains("No id"), "{all:?}");
    f.key(cx, "escape");
    fs::write(dir.path().join(".saveslot/run.toml"), "not = [toml").unwrap();
    click(cx, &f, "title-run-menu");
    let all = rows(cx, &f);
    assert_eq!((all.len(), all[0].as_str()), (4, "# This workspace"));
    assert!(sees(cx, &f, all[1].trim_matches(['(', ')'])));
}

#[gpui_kit::test]
fn a_long_name_does_not_push_the_other_buttons_away(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config(&"Quarterly ".repeat(20), inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    configs(cx, &f).update(cx, |all, cx| all.set_last(Place::Workspace, c.id, cx));
    for width in [700., 800., 1200.] {
        let mut cx = gpui_kit::VisualTestContext::from_window(f.window, cx);
        cx.simulate_resize(gpui_kit::size(gpui_kit::px(width), gpui_kit::px(600.)));
        cx.run_until_parked();
        let run = cx.debug_bounds("title-run").unwrap();
        let menu = cx.debug_bounds("title-run-menu").unwrap();
        let last = cx.debug_bounds("title-disconnect").unwrap();
        assert!(run.size.width <= gpui_kit::px(230.), "{run:?}");
        assert!(run.right() <= menu.left() && menu.right() <= last.left());
        assert!(last.right() <= gpui_kit::px(width), "{width}: {last:?}");
    }
}

#[gpui_kit::test]
fn choosing_by_command_lists_only_configurations(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    for (name, file) in [("One", "a.sql"), ("Two", "b.sql")] {
        save(
            cx,
            &f,
            Place::Workspace,
            &config(name, inside(file), source),
        )
        .unwrap();
    }
    let names: Vec<String> = palette(cx, &f, PaletteTab::Configurations, "")
        .into_iter()
        .map(|(title, _)| title)
        .collect();
    assert_eq!(names, ["Run One", "Run Two"]);
    f.key(cx, "escape");
    // Without a last one, running it chooses.
    dispatch(cx, &f, crate::actions::RunLastConfiguration);
    assert!(f.dialog(cx));
    f.key(cx, "down");
    f.key(cx, "enter");
    let q = ran(cx, &f);
    assert_eq!(first_cell(cx, &q), "2");
    dispatch(cx, &f, crate::actions::RunLastConfiguration);
    crate::ui_tests::wait_for(cx, "the second run", |cx| said(cx, &q, "[1] select 2") == 2);
    assert!(!f.dialog(cx));
    dispatch(cx, &f, crate::actions::ChooseRunConfiguration);
    assert!(f.dialog(cx));
}

#[gpui_kit::test]
fn search_everywhere_and_find_action_run_it(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    save(
        cx,
        &f,
        Place::Workspace,
        &config("Monthly", inside("a.sql"), source),
    )
    .unwrap();
    for tab in [PaletteTab::All, PaletteTab::Actions] {
        let found = palette(cx, &f, tab, "monthly");
        assert_eq!(found[0].0, "Run Monthly", "{tab:?}");
        assert!(sees(cx, &f, "shop"));
        f.key(cx, "escape");
    }
    assert!(palette(cx, &f, PaletteTab::Files, "monthly").is_empty());
    f.key(cx, "escape");
    palette(cx, &f, PaletteTab::All, "monthly");
    f.key(cx, "enter");
    let q = ran(cx, &f);
    assert_eq!(first_cell(cx, &q), "1");
}

#[gpui_kit::test]
fn find_action_puts_an_action_first_unless_the_configuration_fits_better(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    for name in ["A", "Sales clean-up"] {
        let c = config(name, inside("a.sql"), source);
        save(cx, &f, Place::Workspace, &c).unwrap();
    }
    for (typed, runs) in [("run", false), ("run s", false), ("sales", true)] {
        let found = palette(cx, &f, PaletteTab::Actions, typed);
        let is_run = |t: &Target| matches!(t, Target::RunConfiguration(_));
        assert_eq!(is_run(&found[0].1), runs, "{typed}: {}", found[0].0);
        assert!(found.iter().any(|(_, t)| is_run(t)), "{typed}");
        f.key(cx, "escape");
    }
}

#[gpui_kit::test]
fn every_menu_entry_can_be_reached_by_keyboard(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    for (name, file) in [("One", "a.sql"), ("Two", "b.sql")] {
        save(
            cx,
            &f,
            Place::Workspace,
            &config(name, inside(file), source),
        )
        .unwrap();
    }
    click(cx, &f, "title-run-menu");
    f.key(cx, "down");
    f.key(cx, "down");
    f.key(cx, "enter");
    let q = ran(cx, &f);
    assert_eq!(first_cell(cx, &q), "2");
}

#[test]
fn two_data_sources_of_one_name_are_told_apart() {
    let mut profile = ConnectionProfile::new("shop");
    let name = |p: &ConnectionProfile| crate::run_configs::source_name(p);
    assert_eq!(name(&profile), "shop");
    profile.color = EnvTag::Staging;
    assert_eq!(name(&profile), "shop (staging)");
}

// ---- the dialog ---------------------------------------------------------------------------------

fn open(cx: &mut TestAppContext, f: &Files, start: Start) -> Entity<RunConfigDialog> {
    let main = f.main.clone();
    let d = cx
        .update_window(f.window, |_, w, cx| {
            run_config_dialog::open(main, start, w, cx)
        })
        .unwrap();
    cx.run_until_parked();
    d
}

/// The dialog filled in from the tab in front, by the command.
fn from_tab(cx: &mut TestAppContext, f: &Files) -> Entity<RunConfigDialog> {
    dispatch(cx, f, crate::actions::SaveAsRunConfiguration);
    assert!(f.dialog(cx));
    cx.update(|cx| cx.global::<run_config_dialog::OpenedForTest>().0.clone())
}

fn act<R>(
    cx: &mut TestAppContext,
    f: &Files,
    d: &Entity<RunConfigDialog>,
    act: impl FnOnce(
        &mut RunConfigDialog,
        &mut gpui_kit::Window,
        &mut gpui_kit::Context<RunConfigDialog>,
    ) -> R,
) -> R {
    let done = cx
        .update_window(f.window, |_, w, cx| d.update(cx, |d, cx| act(d, w, cx)))
        .unwrap();
    cx.run_until_parked();
    done
}

fn now(cx: &mut TestAppContext, d: &Entity<RunConfigDialog>) -> (Place, RunConfig) {
    d.read_with(cx, |d, cx| d.form.now(cx).unwrap())
}

fn name_it(cx: &mut TestAppContext, f: &Files, d: &Entity<RunConfigDialog>, name: &str) {
    act(cx, f, d, |d, w, cx| {
        d.form
            .name
            .update(cx, |i, cx| i.set_value(name.to_string(), w, cx))
    });
}

fn value_it(cx: &mut TestAppContext, f: &Files, d: &Entity<RunConfigDialog>, of: &str, v: &str) {
    act(cx, f, d, |d, w, cx| {
        let row = d.form.values.iter().find(|r| r.name == of).unwrap();
        let input = row.input.clone();
        input.update(cx, |i, cx| i.set_value(v.to_string(), w, cx));
    });
}

/// 0 is the workspace, 1 this computer.
fn place_it(cx: &mut TestAppContext, f: &Files, d: &Entity<RunConfigDialog>, row: usize) {
    act(cx, f, d, |d, w, cx| {
        d.form.place.clone().unwrap().update(cx, |s, cx| {
            s.set_selected_index(Some(gpui_kit::component::IndexPath::new(row)), w, cx);
            // As when it is picked by hand.
            cx.emit(SelectEvent::Confirm(s.selected_value().cloned()));
        })
    });
    cx.run_until_parked();
}

fn unfit(cx: &mut TestAppContext, d: &Entity<RunConfigDialog>) -> Option<Unfit> {
    d.read_with(cx, |d, cx| d.unfit(cx))
}

/// The parameters with what is said beside each, as it is drawn.
fn parameters(cx: &mut TestAppContext, d: &Entity<RunConfigDialog>) -> Vec<(String, String)> {
    d.read_with(cx, |d, cx| {
        let rows = d.form.values.iter();
        rows.map(|v| (v.name.clone(), v.said(cx))).collect()
    })
}

#[gpui_kit::test]
fn a_tab_saved_as_a_configuration_runs_the_same(cx: &mut TestAppContext) {
    let dir = project();
    fs::write(
        dir.path().join("a.sql"),
        "select :a; select nope; select 3;",
    )
    .unwrap();
    let (f, source) = at_shop(cx, &root(&dir));
    let q = f.open_file(cx, &root(&dir).join("a.sql"));
    cx.update_window(f.window, |_, w, cx| {
        q.update(cx, |q, cx| {
            q.tx_mode = TxMode::Smart;
            q.stop_on_error = false;
            q.run(RunScope::All, w, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(f.window, |_, w, cx| {
        w.close_dialog(cx);
        q.update(cx, |q, cx| q.confirm_params(vec![Some("7".into())], w, cx));
    })
    .unwrap();
    finished(cx, &q);
    let by_hand = titles(cx, &q);

    let d = from_tab(cx, &f);
    let (place, c) = now(cx, &d);
    assert_eq!(place, Place::Workspace);
    assert_eq!(c.name, "a");
    assert_eq!((&c.script, c.source), (&inside("a.sql"), source));
    assert_eq!(
        (c.transactions, c.stop_on_error),
        (Some(TxMode::Smart), false)
    );
    assert_eq!(c.values, with_values(&[("a", Some("7"))]).values);
    assert_eq!(c.schema, None, "SQLite has none");
    click(cx, &f, "run-config-save");
    assert!(!f.dialog(cx));

    // Other settings in between.
    q.update(cx, |q, _| {
        q.tx_mode = TxMode::Manual;
        q.stop_on_error = true;
    });
    let l = only(cx, &f);
    assert_eq!(l.config, c);
    run_listed(cx, &f, &l);
    assert!(!f.dialog(cx), "every value is there");
    assert_eq!(titles(cx, &q), by_hand);
    q.read_with(cx, |q, _| {
        assert_eq!((q.tx_mode, q.stop_on_error), (TxMode::Smart, false));
    });
}

#[gpui_kit::test]
fn the_menu_and_the_two_commands_open_it(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    assert_eq!(rows(cx, &f), ["+save", "+edit"]);
    // Nothing is open to save.
    click(cx, &f, "title-run-menu");
    click(cx, &f, "run-config-save-tab");
    assert!(!f.dialog(cx));
    assert_eq!(
        notices(cx).last().map(String::as_str),
        Some("Open a SQL file or a console first.")
    );
    cx.update_window(f.window, |_, w, cx| w.clear_notifications(cx))
        .unwrap();
    f.open_file(cx, &root(&dir).join("a.sql"));
    click(cx, &f, "title-run-menu");
    click(cx, &f, "run-config-save-tab");
    assert!(sees(cx, &f, "Run configurations") && sees(cx, &f, "a.sql"));
    f.key(cx, "escape");
    assert!(!f.dialog(cx));

    click(cx, &f, "title-run-menu");
    click(cx, &f, "run-config-edit-all");
    assert!(sees(cx, &f, "Run configurations") && sees(cx, &f, "Nothing chosen"));
    f.key(cx, "escape");

    dispatch(cx, &f, crate::actions::EditRunConfigurations);
    assert!(sees(cx, &f, "Run configurations") && sees(cx, &f, "Nothing chosen"));
    f.key(cx, "escape");
    from_tab(cx, &f);
    assert!(sees(cx, &f, "a.sql"));
}

#[gpui_kit::test]
fn a_connection_that_runs_nothing_offers_no_tab_to_save(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    configs(cx, &f).read_with(cx, |c, _| {
        assert_eq!(menu_rows(c, false), [MenuRow::Edit]);
    });
}

#[gpui_kit::test]
fn a_new_one_goes_into_the_workspace_when_its_file_is_there(cx: &mut TestAppContext) {
    let (dir, outside) = (project(), project());
    let (f, _) = at_shop(cx, &root(&dir));
    f.open_file(cx, &root(&dir).join("a.sql"));
    let d = from_tab(cx, &f);
    assert_eq!(now(cx, &d).0, Place::Workspace);
    f.key(cx, "escape");
    let file = root(&outside).join("b.sql");
    f.open_file(cx, &file);
    let d = from_tab(cx, &f);
    let (place, c) = now(cx, &d);
    assert_eq!((place, c.script), (Place::Computer, Script::File(file)));
    f.key(cx, "escape");
    // A console, by the name of its tab.
    typed_console(cx, &f, "select 3");
    let title = title(cx, &f);
    let d = from_tab(cx, &f);
    let (place, c) = now(cx, &d);
    let file = Script::File(scratch(&f, &format!("{title}.sql")));
    assert_eq!((place, c.script), (Place::Computer, file));
    assert_eq!(c.name, title);
}

#[gpui_kit::test]
fn without_a_workspace_there_is_only_this_computer(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, None);
    own_connection(cx, &f);
    f.open_file(cx, &root(&dir).join("a.sql"));
    let d = from_tab(cx, &f);
    assert!(d.read_with(cx, |d, _| d.form.place.is_none()));
    click(cx, &f, "run-config-save");
    let l = only(cx, &f);
    assert_eq!((l.place, l.problem), (Place::Computer, None));
}

#[gpui_kit::test]
fn each_reason_not_to_share_is_shown_before_saving(cx: &mut TestAppContext) {
    let (dir, outside) = (project(), project());
    fs::write(dir.path().join("b.sql"), "select :link;").unwrap();
    let (f, source) = at_shop(cx, &root(&dir));
    let own = own_connection(cx, &f);
    let taken = config("Taken", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &taken).unwrap();
    let before = run_file(dir.path());
    let good = Script::File(root(&dir).join("b.sql"));
    let cases = [
        ("", good.clone(), source, Unfit::NoName),
        ("Taken", good.clone(), source, Unfit::NameTaken),
        ("New", Script::Gone, source, Unfit::NoScript),
        (
            "New",
            Script::File(root(&outside).join("a.sql")),
            source,
            Unfit::ScriptOutside,
        ),
        (
            "New",
            good.clone(),
            SourceRef::Computer(own.id),
            Unfit::SourceNotShared,
        ),
    ];
    let refused = |cx: &mut TestAppContext, d: &Entity<RunConfigDialog>, why: Unfit| {
        assert_eq!(unfit(cx, d), Some(why.clone()));
        assert!(sees(cx, &f, &why.to_string()), "{why}");
        // Neither the button nor the way behind it.
        click(cx, &f, "run-config-save");
        act(cx, &f, d, |d, w, cx| d.save(false, w, cx));
        assert!(f.dialog(cx));
        assert_eq!(run_file(dir.path()), before);
    };
    for (name, script, source, why) in cases {
        let d = open(
            cx,
            &f,
            Start::New(Box::new(config("x", script, source)), None),
        );
        name_it(cx, &f, &d, name);
        place_it(cx, &f, &d, 0);
        refused(cx, &d, why);
        cx.update_window(f.window, |_, w, cx| w.close_all_dialogs(cx))
            .unwrap();
    }
    let d = open(
        cx,
        &f,
        Start::New(Box::new(config("New", good, source)), None),
    );
    value_it(
        cx,
        &f,
        &d,
        "link",
        "postgres://ada:hunter2@example.com/shop",
    );
    refused(cx, &d, Unfit::SecretValue("link".into()));
    // The warning is below the value it is about, not at the top of the form.
    let mut drawn = gpui_kit::VisualTestContext::from_window(f.window, cx);
    let mut top = |of| drawn.debug_bounds(of).unwrap().top();
    assert!(top("run-config-unfit") > top("run-config-null-0"));
    value_it(cx, &f, &d, "link", "https://example.com");
    assert_eq!(unfit(cx, &d), None);
    click(cx, &f, "run-config-save");
    assert!(!f.dialog(cx));
    assert!(run_file(dir.path()).contains("New"));
}

#[gpui_kit::test]
fn the_parameters_come_from_the_script(cx: &mut TestAppContext) {
    let dir = project();
    let script = "select :month, :region; select :month, :api_token, ':no' -- :neither";
    fs::write(dir.path().join("a.sql"), script).unwrap();
    let (f, source) = at_shop(cx, &root(&dir));
    let mut c = config("Report", inside("a.sql"), source);
    c.values.insert("month".into(), Some("2026-12".into()));
    save(cx, &f, Place::Workspace, &c).unwrap();
    let d = open(cx, &f, Start::Edit(Place::Workspace, c.id));
    let from_file = owned(&[
        ("month", "saved"),
        ("region", "asks each time"),
        ("api_token", "never saved"),
    ]);
    assert_eq!(parameters(cx, &d), from_file);
    assert!(sees(cx, &f, "never saved") && sees(cx, &f, "asks each time"));
    assert!(!d.read_with(cx, |d, cx| d.is_changed(cx)));
    f.key(cx, "escape");
    assert!(!f.dialog(cx), "nothing was changed");

    // The open tab's text counts, also when it is not saved.
    let q = f.open_file(cx, &root(&dir).join("a.sql"));
    f.type_text(cx, &q, "select :other");
    let d = open(cx, &f, Start::Edit(Place::Workspace, c.id));
    let from_tab = owned(&[("other", "asks each time"), ("month", "unused")]);
    assert_eq!(parameters(cx, &d), from_tab);
}

#[gpui_kit::test]
fn a_file_that_cannot_be_read_says_so_and_keeps_the_values(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let mut c = config("Report", inside("a.sql"), source);
    c.values.insert("month".into(), Some("2026-12".into()));
    save(cx, &f, Place::Workspace, &c).unwrap();
    fs::remove_file(dir.path().join("a.sql")).unwrap();
    let d = open(cx, &f, Start::Edit(Place::Workspace, c.id));
    // "Runs" names it already.
    let all = shown(cx, &f);
    assert!(sees(cx, &f, "The file was deleted or moved."), "{all:?}");
    assert_eq!(parameters(cx, &d), owned(&[("month", "saved")]));
    // Another file is chosen instead.
    act(cx, &f, &d, |d, w, cx| {
        d.set_file(&root(&dir).join("b.sql"), w, cx)
    });
    click(cx, &f, "run-config-save");
    let l = only(cx, &f);
    assert_eq!((l.config.name.as_str(), l.problem), ("Report", None));
    assert_eq!(l.config.script, inside("b.sql"));
}

#[gpui_kit::test]
fn a_value_without_its_parameter_is_shown_as_unused_and_can_be_removed(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let mut c = config("Report", inside("a.sql"), source);
    c.values.insert("month".into(), Some("2026-12".into()));
    save(cx, &f, Place::Workspace, &c).unwrap();
    let d = open(cx, &f, Start::Edit(Place::Workspace, c.id));
    assert_eq!(parameters(cx, &d), owned(&[("month", "unused")]));
    assert_eq!(now(cx, &d).1.values.len(), 1, "kept until it is removed");
    click(cx, &f, "run-config-forget-0");
    assert!(parameters(cx, &d).is_empty());
    click(cx, &f, "run-config-save");
    assert!(only(cx, &f).config.values.is_empty());
}

#[gpui_kit::test]
fn null_and_nothing_are_different(cx: &mut TestAppContext) {
    let dir = project();
    fs::write(dir.path().join("a.sql"), "select :a, :b, :c;").unwrap();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    let d = open(
        cx,
        &f,
        Start::New(Box::new(config("Report", c.script, source)), None),
    );
    click(cx, &f, "run-config-null-0");
    value_it(cx, &f, &d, "c", " 0 ");
    let said = owned(&[("a", "saved"), ("b", "asks each time"), ("c", "saved")]);
    assert_eq!(parameters(cx, &d), said);
    click(cx, &f, "run-config-save");
    let want = with_values(&[("a", None), ("c", Some(" 0 "))]).values;
    assert_eq!(only(cx, &f).config.values, want);
    let file = run_file(dir.path());
    assert!(
        file.contains("null = true") && !file.contains("b ="),
        "{file}"
    );
}

#[gpui_kit::test]
fn duplicate_gets_its_own_name_and_id(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let mut c = config("Report", inside("a.sql"), source);
    c.transactions = Some(TxMode::Manual);
    save(cx, &f, Place::Workspace, &c).unwrap();
    for name in ["Report copy", "Report copy 2"] {
        let d = open(cx, &f, Start::Edit(Place::Workspace, c.id));
        click(cx, &f, "run-config-duplicate");
        let (place, copy) = now(cx, &d);
        assert_eq!((place, copy.name.as_str()), (Place::Workspace, name));
        assert_ne!(copy.id, c.id);
        click(cx, &f, "run-config-save");
    }
    let all = listed(cx, &f);
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].config, c);
    assert!(all.iter().all(|l| l.config.transactions == c.transactions));
}

#[gpui_kit::test]
fn delete_asks_first(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let (a, b) = (
        config("One", inside("a.sql"), source),
        config("Two", inside("b.sql"), source),
    );
    for c in [&a, &b] {
        save(cx, &f, Place::Workspace, c).unwrap();
    }
    let d = open(cx, &f, Start::Edit(Place::Workspace, a.id));
    click(cx, &f, "run-config-remove");
    assert!(sees(cx, &f, "Delete One?"));
    f.key(cx, "escape");
    assert_eq!(listed(cx, &f).len(), 2);
    click(cx, &f, "run-config-remove");
    say_yes(cx, f.window);
    assert_eq!(only(cx, &f).config.id, b.id);
    assert!(f.dialog(cx), "the list stays open");
    assert_eq!(now(cx, &d).1, b, "and shows another one");
    assert!(dir.path().join("a.sql").exists());
}

#[gpui_kit::test]
fn a_file_for_another_data_source_is_warned_about(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let (stock, _) = sqlite_source(cx, &f, &root(&dir), "stock");
    let SourceRef::Workspace(id) = stock else {
        panic!()
    };
    let set = Mapping {
        source: Some(id),
        ..Mapping::default()
    };
    map(cx, &f, &root(&dir).join("a.sql"), set);
    let start = |s| Start::New(Box::new(config("Report", inside("a.sql"), s)), None);
    let warning = "This file is set to stock, so it will not run here.";
    open(cx, &f, start(source));
    assert!(sees(cx, &f, warning));
    f.key(cx, "escape");
    open(cx, &f, start(stock));
    assert!(!sees(cx, &f, warning));
}

#[gpui_kit::test]
fn somebody_elses_change_asks_before_it_is_replaced(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let path = dir.path().join(".saveslot/run.toml");
    let theirs = fs::read_to_string(&path)
        .unwrap()
        .replace("Report", "Theirs");
    let d = open(cx, &f, Start::Edit(Place::Workspace, c.id));
    name_it(cx, &f, &d, "Mine");
    fs::write(&path, &theirs).unwrap();
    click(cx, &f, "run-config-save");
    assert!(sees(cx, &f, "This configuration was changed meanwhile"));
    assert_eq!(fs::read_to_string(&path).unwrap(), theirs);
    f.key(cx, "escape");
    assert!(f.dialog(cx), "back to what was typed");
    assert_eq!(now(cx, &d).1.name, "Mine");
    click(cx, &f, "run-config-save");
    say_yes(cx, f.window);
    assert!(!f.dialog(cx));
    assert_eq!(only(cx, &f).config.name, "Mine");

    // Deleted meanwhile.
    let d = open(cx, &f, Start::Edit(Place::Workspace, c.id));
    name_it(cx, &f, &d, "Again");
    fs::write(&path, "format = 1\n").unwrap();
    click(cx, &f, "run-config-save");
    assert!(listed(cx, &f).is_empty());
    say_yes(cx, f.window);
    assert_eq!(only(cx, &f).config.name, "Again");
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_failed_save_keeps_the_dialog_and_what_was_typed(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("a.sql"), source);
    let d = open(cx, &f, Start::New(Box::new(c), None));
    name_it(cx, &f, &d, "Typed");
    let unlock = locked(&dir.path().join(".saveslot"));
    click(cx, &f, "run-config-save-run");
    let all = shown(cx, &f);
    unlock();
    let said = all.iter().any(|t| t.starts_with("Nothing was changed: "));
    assert!(said, "{all:?}");
    assert!(f.dialog(cx));
    nothing_ran(cx, &f);
    assert_eq!(now(cx, &d).1.name, "Typed");
    click(cx, &f, "run-config-save");
    assert_eq!(only(cx, &f).config.name, "Typed");
}

#[gpui_kit::test]
fn leaving_a_changed_one_asks(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let (a, b) = (
        config("One", inside("a.sql"), source),
        config("Two", inside("b.sql"), source),
    );
    for c in [&a, &b] {
        save(cx, &f, Place::Workspace, c).unwrap();
    }
    let d = open(cx, &f, Start::Edit(Place::Workspace, a.id));
    // Unchanged: no question.
    click(cx, &f, "run-config-1");
    assert_eq!(now(cx, &d).1, b);
    click(cx, &f, "run-config-0");
    name_it(cx, &f, &d, "Changed");
    click(cx, &f, "run-config-1");
    assert!(sees(cx, &f, "Discard your changes?"));
    f.key(cx, "escape");
    assert_eq!(now(cx, &d).1.name, "Changed");
    click(cx, &f, "run-config-1");
    say_yes(cx, f.window);
    assert_eq!(now(cx, &d).1, b);

    // Closing: by key, and by the button.
    name_it(cx, &f, &d, "Changed");
    f.key(cx, "escape");
    assert!(sees(cx, &f, "Discard your changes?"));
    f.key(cx, "escape");
    assert!(f.dialog(cx));
    assert_eq!(now(cx, &d).1.name, "Changed");
    click(cx, &f, "run-config-cancel");
    assert!(sees(cx, &f, "Discard your changes?"));
    say_yes(cx, f.window);
    assert!(!f.dialog(cx));
    assert_eq!(listed(cx, &f)[1].config, b);
}

#[gpui_kit::test]
fn an_engine_without_schemas_has_no_schema_field(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let own = ConnectionProfile::new("postgres");
    f.store
        .save_connections(std::slice::from_ref(&own), &[])
        .unwrap();
    let mut c = config("Report", inside("a.sql"), source);
    c.schema = Some("sales".into());
    let d = open(cx, &f, Start::New(Box::new(c.clone()), None));
    assert!(!sees(cx, &f, "Schema"));
    assert_eq!(now(cx, &d).1.schema, None, "it would refuse the run");
    f.key(cx, "escape");
    c.source = SourceRef::Computer(own.id);
    let d = open(cx, &f, Start::New(Box::new(c), None));
    assert!(sees(cx, &f, "Schema"));
    assert_eq!(now(cx, &d).1.schema.as_deref(), Some("sales"));
}

#[gpui_kit::test]
fn a_folder_of_ddl_files_cannot_be_chosen(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let mut folder = ConnectionProfile::new("schema files");
    folder.ddl = Some(saveslot_core::DdlSettings {
        path: root(&dir).join("sql"),
        schema: None,
        read_first: Vec::new(),
    });
    f.store.save_connections(&[folder], &[]).unwrap();
    let d = open(cx, &f, Start::List);
    let names = d.read_with(cx, |d, _| d.source_names_for_test());
    assert_eq!(names, ["shop"]);
    assert_eq!(now(cx, &d).1.source, source);
}

#[gpui_kit::test]
fn the_dialog_works_with_the_keyboard_alone(cx: &mut TestAppContext) {
    let dir = project();
    fs::write(dir.path().join("a.sql"), "select :n;").unwrap();
    let (f, _) = at_shop(cx, &root(&dir));
    f.open_file(cx, &root(&dir).join("a.sql"));
    let d = from_tab(cx, &f);
    // The name has the focus, and all of it can be replaced.
    f.key(cx, "secondary-a");
    cx.update_window(f.window, |_, w, cx| w.render_frame(cx))
        .unwrap();
    let mut keys = gpui_kit::VisualTestContext::from_window(f.window, cx);
    keys.simulate_input("Typed");
    assert_eq!(now(cx, &d).1.name, "Typed");
    // On through the page to the value and to Save.
    tab_to_the_value(cx, &f, &d);
    let mut keys = gpui_kit::VisualTestContext::from_window(f.window, cx);
    keys.simulate_input("5");
    // NULL, Cancel, Save.
    for _ in 0..3 {
        f.key(cx, "tab");
    }
    crate::keymap_ui_tests::tap(cx, f.window, "enter");
    assert!(!f.dialog(cx));
    let c = only(cx, &f).config;
    assert_eq!(c.name, "Typed");
    assert_eq!(c.values, with_values(&[("n", Some("5"))]).values);
}

/// Press Tab until the first value has the focus.
fn tab_to_the_value(cx: &mut TestAppContext, f: &Files, d: &Entity<RunConfigDialog>) {
    let focused = |cx: &mut TestAppContext| {
        cx.update_window(f.window, |_, w, cx| {
            w.render_frame(cx);
            d.read(cx).form.values[0]
                .input
                .read(cx)
                .focus_handle(cx)
                .is_focused(w)
        })
        .unwrap()
    };
    let mut steps = 0;
    while !focused(cx) {
        f.key(cx, "tab");
        steps += 1;
        assert!(steps < 20, "the value is never reached");
    }
}

#[gpui_kit::test]
fn enter_presses_the_button_that_has_the_focus(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    fs::write(dir.path().join("n.sql"), "select :n as n").unwrap();
    let c = config("Report", inside("n.sql"), source);
    let c = RunConfig {
        values: with_values(&[("n", Some("5"))]).values,
        ..c
    };
    save(cx, &f, Place::Workspace, &c).unwrap();
    let edited = |cx: &mut TestAppContext, tabs: usize| {
        let d = open(cx, &f, Start::Edit(Place::Workspace, c.id));
        name_it(cx, &f, &d, "Typed");
        crate::ui_tests::wait_for(cx, "the file is read", |cx| {
            d.read_with(cx, |d, _| d.form.values.first().is_some_and(|v| v.used))
        });
        tab_to_the_value(cx, &f, &d);
        for _ in 0..tabs {
            f.key(cx, "tab");
        }
        crate::keymap_ui_tests::tap(cx, f.window, "enter");
    };
    // Cancel, after NULL: it asks, and nothing is written.
    edited(cx, 2);
    assert_eq!(only(cx, &f).config.name, "Report");
    assert!(shown(cx, &f).iter().any(|t| t == "Discard your changes?"));
    cx.update_window(f.window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    cx.run_until_parked();

    // Delete, the last one before the name.
    open(cx, &f, Start::Edit(Place::Workspace, c.id));
    f.key(cx, "shift-tab");
    crate::keymap_ui_tests::tap(cx, f.window, "enter");
    assert!(f.dialog(cx), "it asks first");
    assert_eq!(listed(cx, &f).len(), 1);
    say_yes(cx, f.window);
    assert!(listed(cx, &f).is_empty());
    cx.update_window(f.window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    cx.run_until_parked();

    // Save and run, after Save.
    save(cx, &f, Place::Workspace, &c).unwrap();
    edited(cx, 4);
    let q = ran(cx, &f);
    assert_eq!(first_cell(cx, &q), "5");
    assert_eq!(only(cx, &f).config.name, "Typed");
}

fn text_of(cx: &mut TestAppContext, q: &Entity<QueryTab>) -> String {
    q.read_with(cx, |q, cx| q.text(cx))
}

fn close_front(cx: &mut TestAppContext, f: &Files) {
    f.main
        .update(cx, |m, cx| m.close_tab(m.active.unwrap(), cx));
}

#[gpui_kit::test]
fn a_console_is_saved_as_a_file_of_its_own(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let console = typed_console(cx, &f, "select 'saved'");
    let called = title(cx, &f);
    let d = from_tab(cx, &f);
    name_it(cx, &f, &d, "test_query");
    let file = scratch(&f, "test_query.sql");
    assert!(sees(cx, &f, "Scratches/test_query.sql"));
    let copy = format!("A copy of {called}. Later changes there do not affect it.");
    assert!(sees(cx, &f, &copy));
    assert!(!file.exists(), "not before it is saved");
    click(cx, &f, "run-config-save");
    assert!(!f.dialog(cx));
    assert_eq!(fs::read_to_string(&file).unwrap(), "select 'saved'");
    let l = only(cx, &f);
    assert_eq!((l.path.as_ref(), &l.problem), (Some(&file), &None));

    // The console is as it was, and may be used for something else.
    assert_eq!((f.tab(cx), title(cx, &f)), (console.clone(), called));
    assert!(console.read_with(cx, |q, _| q.file().is_none()));
    set_text(cx, f.window, &console, "drop table t", 0);
    let ran = run_listed(cx, &f, &l);
    assert_ne!(ran, console);
    assert_eq!(first_cell(cx, &ran), "saved");
    assert_eq!(text_of(cx, &console), "drop table t");
    assert!(console.read_with(cx, |q, _| q.results.is_empty()));

    // Without either tab it still runs.
    close_front(cx, &f);
    close_front(cx, &f);
    assert_eq!(f.tabs(cx), 0);
    let l = only(cx, &f);
    let ran = run_listed(cx, &f, &l);
    assert_eq!(first_cell(cx, &ran), "saved");
}

#[gpui_kit::test]
fn a_console_can_be_saved_and_run_and_shared(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    typed_console(cx, &f, "select 'shared'");
    let d = from_tab(cx, &f);
    name_it(cx, &f, &d, "Report");
    place_it(cx, &f, &d, 0);
    assert_eq!(unfit(cx, &d), None);
    click(cx, &f, "run-config-save-run");
    let q = ran(cx, &f);
    assert_eq!(first_cell(cx, &q), "shared");
    let listed = f.main.read_with(cx, |m, cx| {
        let files = m.files.read(cx);
        files.rows().iter().any(|r| r.name == "Report.sql")
    });
    assert!(listed, "the Files window shows it");
    let l = only(cx, &f);
    assert_eq!(
        (l.place, l.config.script),
        (Place::Workspace, inside("Report.sql"))
    );
    assert_eq!(
        q.read_with(cx, |q, _| q.file().map(|f| f.path.clone())),
        Some(root(&dir).join("Report.sql"))
    );
}

#[gpui_kit::test]
fn the_file_goes_where_the_configuration_goes(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    typed_console(cx, &f, "select 1");
    let d = from_tab(cx, &f);
    let script = |cx: &mut TestAppContext| match d.read_with(cx, |d, _| d.form.script.clone()) {
        Script::File(path) => path,
        other => panic!("{other:?}"),
    };
    for name in ["One", "a/b"] {
        name_it(cx, &f, &d, name);
        let file = format!("{}.sql", name.replace('/', "-"));
        place_it(cx, &f, &d, 0);
        assert_eq!(script(cx), root(&dir).join(&file));
        assert!(sees(cx, &f, &file));
        place_it(cx, &f, &d, 1);
        assert_eq!(script(cx), scratch(&f, &file));
        assert!(sees(cx, &f, &format!("Scratches/{file}")));
    }
}

#[gpui_kit::test]
fn cancelling_writes_nothing(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    own_connection(cx, &f);
    typed_console(cx, &f, "select 1");
    let d = from_tab(cx, &f);
    // Nothing was changed yet, so there is no question.
    f.key(cx, "escape");
    assert!(!f.dialog(cx));
    drop(d);
    let d = from_tab(cx, &f);
    name_it(cx, &f, &d, "Other");
    click(cx, &f, "run-config-cancel");
    say_yes(cx, f.window);
    assert!(!f.dialog(cx));
    assert!(!scratch(&f, "").exists());
    assert!(listed(cx, &f).is_empty());
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_failed_save_leaves_no_file(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    own_connection(cx, &f);
    fs::create_dir_all(scratch(&f, "")).unwrap();
    typed_console(cx, &f, "select 1");
    let d = from_tab(cx, &f);
    name_it(cx, &f, &d, "Report");
    let file = scratch(&f, "Report.sql");
    // The configuration cannot be written.
    let writable = locked(&f.store.config_dir);
    click(cx, &f, "run-config-save");
    assert!(f.dialog(cx) && !file.exists());
    writable();
    // The script cannot.
    let writable = locked(&scratch(&f, ""));
    click(cx, &f, "run-config-save");
    assert!(f.dialog(cx) && listed(cx, &f).is_empty());
    let all = shown(cx, &f);
    assert!(all.iter().any(|t| t.contains("Report.sql: ")), "{all:?}");
    writable();
    click(cx, &f, "run-config-save");
    assert!(!f.dialog(cx) && file.exists());
}

#[gpui_kit::test]
fn a_taken_file_name_gets_a_number(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    let profile = own_connection(cx, &f);
    fs::create_dir_all(scratch(&f, "")).unwrap();
    fs::write(scratch(&f, "R.sql"), "mine").unwrap();
    // One that is broken must not find another script in its place.
    let source = SourceRef::Computer(profile.id);
    let broken = config("B", Script::File(scratch(&f, "R-2.sql")), source);
    save(cx, &f, Place::Computer, &broken).unwrap();
    typed_console(cx, &f, "select 1");
    let d = from_tab(cx, &f);
    name_it(cx, &f, &d, "R");
    assert!(sees(cx, &f, "Scratches/R-3.sql"));
    // Taken after it was shown.
    fs::write(scratch(&f, "R-3.sql"), "theirs").unwrap();
    click(cx, &f, "run-config-save");
    let read = |n: &str| fs::read_to_string(scratch(&f, n)).unwrap();
    assert_eq!(
        ["R.sql", "R-3.sql", "R-4.sql"].map(read),
        ["mine", "theirs", "select 1"]
    );
    let all = listed(cx, &f);
    assert_eq!(all[1].path, Some(scratch(&f, "R-4.sql")));
    assert!(all[0].problem.is_some());
}

#[gpui_kit::test]
fn a_tab_on_a_file_that_is_gone_does_not_run_in_its_place(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let old = scratch(&f, "R.sql");
    fs::create_dir_all(scratch(&f, "")).unwrap();
    fs::write(&old, "select 'old'").unwrap();
    let q = f.open_file(cx, &old);
    f.type_text(cx, &q, "select 'older'");
    fs::remove_file(&old).unwrap();
    typed_console(cx, &f, "select 'new'");
    let d = from_tab(cx, &f);
    name_it(cx, &f, &d, "R");
    click(cx, &f, "run-config-save-run");
    let q = ran(cx, &f);
    assert_eq!(first_cell(cx, &q), "new");
    assert_eq!(only(cx, &f).path, Some(scratch(&f, "R-2.sql")));
}

#[gpui_kit::test]
fn replacing_a_changed_one_makes_one_file(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("gone.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    typed_console(cx, &f, "select 1");
    let d = open(cx, &f, Start::Edit(Place::Workspace, c.id));
    let copy = ScriptCopy {
        from: "console 1".into(),
        text: "select 1".into(),
    };
    act(cx, &f, &d, |d, w, cx| {
        d.use_script(TabScript::Copy(copy), w, cx)
    });
    let theirs = run_file(dir.path()).replace("Report", "Theirs");
    fs::write(dir.path().join(".saveslot/run.toml"), theirs).unwrap();
    click(cx, &f, "run-config-save");
    assert!(!dir.path().join("Report.sql").exists());
    say_yes(cx, f.window);
    assert!(!f.dialog(cx));
    assert!(dir.path().join("Report.sql").exists());
    assert!(!dir.path().join("Report-2.sql").exists());
    assert_eq!(only(cx, &f).config.script, inside("Report.sql"));
}

#[gpui_kit::test]
fn a_folder_set_elsewhere_is_said_before_saving(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let (stock, _) = add_source(cx, &f, "stock");
    let mapping = Mapping {
        source: Some(stock),
        ..Mapping::default()
    };
    map(cx, &f, &root(&dir), mapping);
    typed_console(cx, &f, "select 1");
    let d = from_tab(cx, &f);
    let said = "This file is set to stock, so it will not run here.";
    assert!(!sees(cx, &f, said));
    place_it(cx, &f, &d, 0);
    assert!(sees(cx, &f, said));
}

#[gpui_kit::test]
fn an_empty_console_is_not_saved(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    own_connection(cx, &f);
    typed_console(cx, &f, " ");
    let called = title(cx, &f);
    dispatch(cx, &f, crate::actions::SaveAsRunConfiguration);
    assert!(!f.dialog(cx));
    assert_eq!(
        notices(cx).last(),
        Some(&format!("{called} is empty. Type a script first."))
    );
}

/// `Report`, whose file is gone, with settings of its own.
fn broken_report(cx: &mut TestAppContext, f: &Files, source: SourceRef) -> Listed {
    let mut c = config("Report", inside("gone.sql"), source);
    c.transactions = Some(TxMode::Manual);
    c.stop_on_error = false;
    save(cx, f, Place::Workspace, &c).unwrap();
    only(cx, f)
}

#[gpui_kit::test]
fn a_missing_script_offers_the_tab_in_front_and_a_file(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    typed_console(cx, &f, "select 'repaired'");
    let called = title(cx, &f);
    let l = broken_report(cx, &f, source);
    let before = run_file(dir.path());
    press(cx, &f, &l, 1);
    let said = "gone.sql is not there any more. Choose another script, or put the file back.";
    assert!(sees(cx, &f, said));
    assert!(sees(cx, &f, &format!("Use the script in {called}")));

    let mut drawn = gpui_kit::VisualTestContext::from_window(f.window, cx);
    let buttons = [
        "run-config-repair-edit",
        "run-config-repair-file",
        "run-config-repair-tab",
    ]
    .map(|b| drawn.debug_bounds(b).unwrap());
    assert!(buttons.iter().all(|b| b.top() == buttons[0].top()));
    assert!(buttons.windows(2).all(|b| b[0].right() < b[1].left()));

    // By a file. The system's own question for one cannot be answered here.
    assert!(is_drawn(cx, &f, "run-config-repair-file"));
    click(cx, &f, "run-config-repair-edit");
    let d = cx.update(|cx| cx.global::<run_config_dialog::OpenedForTest>().0.clone());
    let chosen = root(&dir).join("b.sql");
    act(cx, &f, &d, |d, w, cx| d.set_file(&chosen, w, cx));
    assert_eq!(now(cx, &d).1.script, inside("b.sql"));
    assert_eq!(run_file(dir.path()), before);
    click(cx, &f, "run-config-cancel");
    say_yes(cx, f.window);
    assert!(!f.dialog(cx));

    // By the tab.
    press(cx, &f, &l, 1);
    click(cx, &f, "run-config-repair-tab");
    let d = cx.update(|cx| cx.global::<run_config_dialog::OpenedForTest>().0.clone());
    let mut want = l.config.clone();
    want.script = inside("Report.sql");
    assert_eq!(now(cx, &d), (Place::Workspace, want.clone()));
    assert_eq!(run_file(dir.path()), before, "nothing is saved unasked");
    assert!(!dir.path().join("Report.sql").exists());
    click(cx, &f, "run-config-save");
    let l = only(cx, &f);
    assert_eq!((&l.config, &l.problem), (&want, &None));
    let q = run_listed(cx, &f, &l);
    assert_eq!(first_cell(cx, &q), "repaired");
}

#[gpui_kit::test]
fn a_configuration_of_an_older_builds_console_is_repaired(cx: &mut TestAppContext) {
    let f = files_app(cx, None);
    let profile = own_connection(cx, &f);
    let id = Uuid::new_v4();
    let entry = format!(
        "version = 1\n[[configuration]]\nid = \"{id}\"\nname = \"test_query\"\nconsole = 1\nconnection = \"{}\"\n",
        profile.id
    );
    let file = f.store.config_dir.join("run.toml");
    fs::write(&file, entry).unwrap();
    typed_console(cx, &f, "select 1");
    let l = only(cx, &f);
    press(cx, &f, &l, 1);
    assert!(sees(cx, &f, "test_query cannot run"));
    assert!(sees(
        cx,
        &f,
        "It names no file to run. Choose a script for it."
    ));
    click(cx, &f, "run-config-repair-tab");
    click(cx, &f, "run-config-save");
    let l = only(cx, &f);
    let path = scratch(&f, "test_query.sql");
    assert_eq!((l.config.id, l.path, l.problem), (id, Some(path), None));
    assert!(!fs::read_to_string(&file).unwrap().contains("console"));
}

#[gpui_kit::test]
fn the_tab_in_front_is_offered_only_where_it_can_help(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let l = broken_report(cx, &f, source);
    let offered = |cx: &mut TestAppContext, l: &Listed| {
        press(cx, &f, l, 1);
        assert!(is_drawn(cx, &f, "run-config-repair-file"));
        let tab = is_drawn(cx, &f, "run-config-repair-tab");
        f.key(cx, "escape");
        assert!(!f.dialog(cx));
        tab
    };
    assert!(!offered(cx, &l), "no tab");
    typed_console(cx, &f, " ");
    assert!(!offered(cx, &l), "an empty console");
    // A file is used itself; one that is gone is copied.
    f.open_file(cx, &root(&dir).join("a.sql"));
    assert!(offered(cx, &l));
    let front = |cx: &mut TestAppContext| {
        f.main
            .read_with(cx, |m, cx| m.script_in_front(source, cx).unwrap().1)
    };
    assert_eq!(front(cx), TabScript::File(root(&dir).join("a.sql")));
    fs::remove_file(dir.path().join("a.sql")).unwrap();
    let copy = ScriptCopy {
        from: "a.sql".into(),
        text: "select 1;".into(),
    };
    assert_eq!(front(cx), TabScript::Copy(copy));
    // The tab is on this data source, and the configuration on another.
    let (stock, _) = add_source(cx, &f, "stock");
    let mut c = l.config.clone();
    c.source = SourceRef::Workspace(stock);
    configs(cx, &f)
        .update(cx, |all, cx| all.delete(Place::Workspace, c.id, cx))
        .unwrap();
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    assert!(!offered(cx, &l), "another data source");
}

#[gpui_kit::test]
fn other_reasons_offer_only_edit(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    typed_console(cx, &f, "select 1");
    let nowhere = SourceRef::Workspace(Uuid::new_v4());
    save(
        cx,
        &f,
        Place::Workspace,
        &config("Report", inside("a.sql"), nowhere),
    )
    .unwrap();
    let l = only(cx, &f);
    press(cx, &f, &l, 1);
    assert!(sees(cx, &f, "Its data source is not there any more."));
    assert!(is_drawn(cx, &f, "run-config-repair-edit"));
    assert!(!is_drawn(cx, &f, "run-config-repair-file"));
    assert!(!is_drawn(cx, &f, "run-config-repair-tab"));
}

#[gpui_kit::test]
fn the_dialog_offers_the_same_when_the_script_is_missing(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    f.open_file(cx, &root(&dir).join("a.sql"));
    // A new one has none yet.
    let d = open(cx, &f, Start::List);
    click(cx, &f, "run-config-use-tab");
    assert_eq!(
        d.read_with(cx, |d, _| d.form.script.clone()),
        Script::File(root(&dir).join("a.sql"))
    );
    assert_eq!(now(cx, &d).1.name, "a");
    assert!(!is_drawn(cx, &f, "run-config-use-tab"));
    click(cx, &f, "run-config-save");
    let whole = only(cx, &f);
    open(cx, &f, Start::Edit(whole.place, whole.config.id));
    assert!(!is_drawn(cx, &f, "run-config-use-tab"));
    f.key(cx, "escape");
    let gone = config("Gone", inside("gone.sql"), source);
    save(cx, &f, Place::Workspace, &gone).unwrap();
    open(cx, &f, Start::Edit(Place::Workspace, gone.id));
    assert!(is_drawn(cx, &f, "run-config-use-tab"));
}

#[gpui_kit::test]
fn the_trash_question_names_the_configurations(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let panel = f.main.read_with(cx, |m, _| m.files.clone());
    panel.update(cx, |p, _| {
        p.use_fake_trash_for_test(crate::files_ui_tests::fake_trash)
    });
    let said = |cx: &mut TestAppContext, path: &str, yes: bool| {
        let path = root(&dir).join(path);
        panel.update(cx, |p, cx| p.ask_to_delete(&path, cx));
        cx.run_until_parked();
        let all = shown(cx, &f);
        match yes {
            true => say_yes(cx, f.window),
            false => f.key(cx, "escape"),
        }
        let all = all.into_iter();
        all.filter(|t| t.contains("stop working"))
            .collect::<Vec<_>>()
    };
    assert!(said(cx, "a.sql", false).is_empty());
    save(
        cx,
        &f,
        Place::Workspace,
        &config("One", inside("a.sql"), source),
    )
    .unwrap();
    for n in 1..=5 {
        fs::write(dir.path().join(format!("sql/{n}.sql")), "select 1").unwrap();
        let c = config(&format!("C{n}"), inside(&format!("sql/{n}.sql")), source);
        save(cx, &f, Place::Workspace, &c).unwrap();
    }
    let one = said(cx, "a.sql", false);
    assert!(one[0].ends_with("The run configuration One uses it and will stop working."));
    let many = said(cx, "sql", false);
    let want = "These run configurations use it and will stop working: C1, C2, C3 and 2 more.";
    assert!(many[0].ends_with(want), "{many:?}");
    said(cx, "a.sql", true);
    assert_eq!(
        listed(cx, &f)[0].problem.as_deref(),
        Some("a.sql is not there any more.")
    );
}

#[gpui_kit::test]
fn save_and_run_does_both(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    f.open_file(cx, &root(&dir).join("b.sql"));
    from_tab(cx, &f);
    click(cx, &f, "run-config-save-run");
    let q = ran(cx, &f);
    assert_eq!(first_cell(cx, &q), "2");
    assert!(!f.dialog(cx));
    let last = configs(cx, &f).read_with(cx, |c, _| c.last().map(|l| l.config.name.clone()));
    assert_eq!(last.as_deref(), Some("b"));
}

#[gpui_kit::test]
fn the_names_in_the_list_line_up_on_the_left(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    for name in ["A", "A report with a longer name"] {
        let c = config(name, inside("a.sql"), source);
        save(cx, &f, Place::Workspace, &c).unwrap();
    }
    let new = config("New", inside("b.sql"), source);
    open(cx, &f, Start::New(Box::new(new), None));
    let mut cx = gpui_kit::VisualTestContext::from_window(f.window, cx);
    let name = [
        "run-config-name-0",
        "run-config-name-1",
        "run-config-name-new",
    ];
    let left = name.map(|n| cx.debug_bounds(n).unwrap().left());
    assert_eq!(left, [left[0]; 3]);
}

#[gpui_kit::test]
fn a_broken_one_can_be_edited_from_what_it_says(cx: &mut TestAppContext) {
    let dir = project();
    let (f, source) = at_shop(cx, &root(&dir));
    let c = config("Report", inside("gone.sql"), source);
    save(cx, &f, Place::Workspace, &c).unwrap();
    let l = only(cx, &f);
    press(cx, &f, &l, 1);
    assert!(sees(cx, &f, "Report cannot run"));
    say_yes(cx, f.window);
    assert!(sees(cx, &f, "Run configurations") && sees(cx, &f, "gone.sql"));
}

#[gpui_kit::test]
fn a_saved_tab_takes_the_values_its_script_asks_for_now(cx: &mut TestAppContext) {
    let mut f = files_app(cx, None);
    let profile = own_connection(cx, &f);
    new_console(cx, &f);
    let q = f.tab(cx);
    for (script, value) in [("select :old", "1"), ("select :kept", "2")] {
        set_text(cx, f.window, &q, script, 0);
        crate::query_ui_tests::run(cx, f.window, &q, RunScope::All);
        cx.update_window(f.window, |_, w, cx| {
            w.close_dialog(cx);
            q.update(cx, |q, cx| {
                q.confirm_params(vec![Some(value.into())], w, cx)
            });
        })
        .unwrap();
        finished(cx, &q);
    }
    let kept = with_values(&[("kept", Some("2"))]).values;
    let d = from_tab(cx, &f);
    assert_eq!(now(cx, &d).1.values, kept);
    f.key(cx, "escape");
    // The console remembers them over a restart, and so does this.
    restart(cx, &mut f, &profile);
    let d = from_tab(cx, &f);
    assert_eq!(now(cx, &d).1.values, kept);
}

#[gpui_kit::test]
fn a_shared_one_runs_on_a_second_machine_and_brings_no_secret(
    cx: &mut TestAppContext,
    other: &mut TestAppContext,
) {
    let dir = project();
    fs::write(dir.path().join("a.sql"), "select :n; select :api_token;").unwrap();
    // Machine A: run by hand, with a token, and save what ran.
    let (a, _) = at_shop(cx, &root(&dir));
    let q = a.open_file(cx, &root(&dir).join("a.sql"));
    crate::query_ui_tests::run(cx, a.window, &q, RunScope::All);
    let answer = |cx: &mut TestAppContext, f: &Files, q: &Entity<QueryTab>, values: [&str; 2]| {
        cx.update_window(f.window, |_, w, cx| {
            w.close_dialog(cx);
            q.update(cx, |q, cx| {
                q.confirm_params(values.map(|v| Some(v.to_string())).into(), w, cx)
            });
        })
        .unwrap();
        finished(cx, q);
    };
    answer(cx, &a, &q, ["7", "hunter2-secret"]);
    from_tab(cx, &a);
    click(cx, &a, "run-config-save");
    let on_a = only(cx, &a);
    assert_eq!(on_a.place, Place::Workspace);

    // Machine B: the same folder, its own settings.
    let mut b = files_app(other, Some(dir.path()));
    let on_b = only(other, &b);
    assert_eq!((&on_b.config, &on_b.problem), (&on_a.config, &None));
    connect_to(other, &mut b, on_b.profile.as_ref().unwrap());
    let l = only(other, &b);
    press(other, &b, &l, 1);
    let q = b.tab(other);
    let want = owned(&[("n", "7"), ("api_token", "")]);
    assert_eq!(asked(other, &q), want, "only the token is missing");
    answer(other, &b, &q, ["7", "other-secret"]);
    assert_eq!(titles(other, &q).len(), 2);
    assert_eq!(first_cell(other, &q), "7");

    let files = crate::workspace_two_machines_ui_tests::files_under(dir.path());
    assert!(files.iter().any(|f| f.ends_with(".saveslot/run.toml")));
    for file in files {
        let bytes = fs::read(&file).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("-secret"), "{}", file.display());
        // Not committed: what this computer keeps of the script's text.
        let local = file.starts_with(dir.path().join(".saveslot/local"));
        let shared = file.starts_with(dir.path().join(".saveslot")) && !local;
        assert!(!shared || !text.contains("api_token"), "{}", file.display());
    }
}
