//! Running an external tool (ADR-104): what it is given, what stops it from starting, and where
//! its output goes. The tools are small shell scripts.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::external_tool::{ExternalTool, ToolOutput};
use saveslot_core::tasks::{TaskKind, TaskRecord, TaskState};

use crate::files_ui_tests::{Files, files_app, project};
use crate::keymap_ui_tests::say_yes;
use crate::notify::{said_for_test, titles_for_test};
use crate::palette::{PaletteTab, Target};
use crate::run_config_ui_tests::{
    at_shop, click, dispatch, is_drawn, new_console, palette, root, sees,
};
use crate::task_manager::TaskManager;
use crate::ui_tests::{wait_for, wait_for_notice};

/// A tool that runs `script`, which gets `arguments` as `$1`, `$2`….
fn tool(dir: &Path, script: &str, arguments: &[&str]) -> ExternalTool {
    let file = dir.join("tool.sh");
    fs::write(&file, script).unwrap();
    let mut all = vec![file.to_str().unwrap().to_string()];
    all.extend(arguments.iter().map(|a| (*a).to_string()));
    ExternalTool {
        name: "Lint".into(),
        program: "/bin/sh".into(),
        arguments: all,
        ..ExternalTool::default()
    }
}

fn start(cx: &mut TestAppContext, f: &Files, tool: &ExternalTool) {
    cx.update_window(f.window, |_, w, cx| {
        f.main.update(cx, |m, cx| m.run_external_tool(tool, w, cx))
    })
    .unwrap();
    cx.run_until_parked();
}

fn tasks(cx: &mut TestAppContext) -> Vec<TaskRecord> {
    let manager = cx.update(TaskManager::global);
    manager.read_with(cx, |m, _| {
        let tools = m.tasks().iter().filter(|t| t.kind == TaskKind::Tool);
        tools.cloned().collect()
    })
}

/// Wait until every tool has ended; the last one.
fn ended(cx: &mut TestAppContext) -> TaskRecord {
    wait_for(cx, "the tool", |cx| {
        let all = tasks(cx);
        !all.is_empty() && all.iter().all(|t| !t.state.is_active())
    });
    cx.run_until_parked();
    tasks(cx).pop().unwrap()
}

fn said(cx: &mut TestAppContext) -> String {
    cx.update(said_for_test).join("\n")
}

fn close_dialogs(cx: &mut TestAppContext, f: &Files) {
    cx.update_window(f.window, |_, w, cx| w.close_all_dialogs(cx))
        .unwrap();
    cx.run_until_parked();
}

fn a_sql(dir: &tempfile::TempDir) -> PathBuf {
    root(dir).join("a.sql")
}

/// Everything after the first line of the log, which shows the command.
fn output(t: &TaskRecord) -> Vec<String> {
    t.log[1..].to_vec()
}

#[gpui_kit::test]
fn a_tool_runs_from_search_with_the_file_and_data_source(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    f.open_file(cx, &a_sql(&dir));
    // The word at the caret.
    f.tab(cx).update(cx, |q, cx| q.extend_selection(cx));
    let script = "for a in \"$@\"; do echo \"[$a]\"; done; pwd -P";
    let all = [
        "$FILE",
        "$FILE_DIR",
        "$SELECTION",
        "db=$DATASOURCE_DB",
        "$$x",
    ];
    let tool = tool(&root(&dir), script, &all);
    f.store.change_tools(|doc| doc.set(None, &tool)).unwrap();

    let found = palette(cx, &f, PaletteTab::All, "lint");
    assert_eq!(found[0].0, "Lint");
    assert!(sees(cx, &f, "External tool"));
    f.key(cx, "enter");
    let t = ended(cx);
    assert_eq!(
        (t.state.clone(), t.title.as_str()),
        (TaskState::Done, "Lint")
    );
    let at = root(&dir).display().to_string();
    let expected = [
        format!("[{at}/a.sql]"),
        format!("[{at}]"),
        "[select]".into(),
        format!("[db={at}/shop.sqlite]"),
        "[$x]".into(),
        at,
    ];
    assert_eq!(output(&t), expected);
    assert!(t.log[0].starts_with("/bin/sh "), "{}", t.log[0]);
}

#[gpui_kit::test]
fn its_own_command_lists_only_the_tools(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    dispatch(cx, &f, crate::actions::RunExternalTool);
    assert!(sees(
        cx,
        &f,
        "No external tools yet. Add one in Settings → External tools."
    ));
    f.key(cx, "escape");
    let t = tool(&root(&dir), "", &[]);
    f.store.change_tools(|doc| doc.set(None, &t)).unwrap();
    let found = palette(cx, &f, PaletteTab::Tools, "");
    assert_eq!(found, [("Lint".into(), Target::ExternalTool(Box::new(t)))]);
    f.key(cx, "escape");
    // What is wrong with the file is said here too.
    fs::write(f.store.config_dir.join("tools.toml"), "[[tool]\n").unwrap();
    assert!(palette(cx, &f, PaletteTab::Tools, "").is_empty());
    let note = f.store.load_tools().notes.remove(0);
    assert!(sees(cx, &f, &note), "{note}");
    f.key(cx, "escape");
    dispatch(cx, &f, crate::actions::EditExternalTools);
    assert!(is_drawn(cx, &f, "tools-add"));
}

#[gpui_kit::test]
fn it_is_listed_before_actions_only_when_it_fits_better(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    for name in ["R", "Sales clean-up"] {
        let t = ExternalTool {
            name: name.into(),
            ..tool(&root(&dir), "", &[])
        };
        f.store.change_tools(|doc| doc.set(None, &t)).unwrap();
    }
    for (typed, tool_first) in [("run", false), ("sales", true)] {
        let found = palette(cx, &f, PaletteTab::Actions, typed);
        let first = matches!(found[0].1, Target::ExternalTool(_));
        assert_eq!(first, tool_first, "{typed}: {}", found[0].0);
        f.key(cx, "escape");
    }
}

#[gpui_kit::test]
fn the_second_click_of_a_double_click_runs_nothing(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let t = tool(&root(&dir), "echo once", &[]);
    f.store.change_tools(|doc| doc.set(None, &t)).unwrap();
    let p = cx
        .update_window(f.window, |_, w, cx| {
            f.main
                .update(cx, |m, cx| m.open_search(PaletteTab::Tools, w, cx))
        })
        .unwrap();
    p.update(cx, |p, cx| {
        p.choose_for_test(0, cx);
        p.choose_for_test(0, cx);
    });
    cx.run_until_parked();
    ended(cx);
    assert_eq!(tasks(cx).len(), 1);
}

#[gpui_kit::test]
fn unsaved_changes_ask_first(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let q = f.open_file(cx, &a_sql(&dir));
    f.type_text(cx, &q, "select 'new';");
    // One that does not read the file does not ask.
    start(cx, &f, &tool(&root(&dir), "echo free", &[]));
    assert_eq!(output(&ended(cx)), ["free"]);
    close_dialogs(cx, &f);

    let reads = tool(&root(&dir), "cat \"$1\"", &["$FILE"]);
    start(cx, &f, &reads);
    assert!(f.dialog(cx) && sees(cx, &f, "Save a.sql first?"));
    f.key(cx, "escape");
    assert!(!f.dialog(cx));
    assert_eq!(tasks(cx).len(), 1, "Cancel runs nothing");
    assert_eq!(fs::read_to_string(a_sql(&dir)).unwrap(), "select 1;");

    start(cx, &f, &reads);
    say_yes(cx, f.window);
    wait_for(cx, "the second tool", |cx| tasks(cx).len() == 2);
    assert_eq!(output(&ended(cx)), ["select 'new';"]);
}

#[gpui_kit::test]
fn a_file_changed_on_disk_asks_before_it_is_overwritten(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let q = f.open_file(cx, &a_sql(&dir));
    let reads = tool(&root(&dir), "cat \"$1\"", &["$FILE"]);
    f.type_text(cx, &q, "select 'mine';");
    fs::write(a_sql(&dir), "select 'theirs';").unwrap();
    for yes in [false, true] {
        start(cx, &f, &reads);
        say_yes(cx, f.window);
        wait_for(cx, "the question", |cx| {
            sees(cx, &f, "Replace a.sql on disk?")
        });
        if yes {
            say_yes(cx, f.window);
            assert_eq!(output(&ended(cx)), ["select 'mine';"]);
        } else {
            f.key(cx, "escape");
            // An ordinary save later does not bring the tool back.
            assert_eq!(fs::read_to_string(a_sql(&dir)).unwrap(), "select 'theirs';");
            assert!(tasks(cx).is_empty());
        }
    }
}

#[gpui_kit::test]
fn a_run_given_up_does_not_come_back_with_a_later_save(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let q = f.open_file(cx, &a_sql(&dir));
    f.type_text(cx, &q, "select 'mine';");
    fs::write(a_sql(&dir), "select 'theirs';").unwrap();
    start(cx, &f, &tool(&root(&dir), "", &["$FILE"]));
    say_yes(cx, f.window);
    wait_for(cx, "the question", |cx| {
        sees(cx, &f, "Replace a.sql on disk?")
    });
    f.key(cx, "escape");
    f.save(cx, &q);
    say_yes(cx, f.window);
    wait_for(cx, "the save", |_| {
        fs::read_to_string(a_sql(&dir)).unwrap() == "select 'mine';"
    });
    cx.run_until_parked();
    assert!(tasks(cx).is_empty());
}

#[gpui_kit::test]
fn each_missing_value_is_named(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    new_console(cx, &f);
    for (argument, why) in [
        (
            "$FILE",
            "It uses $FILE, but the tab in front is not a saved file.",
        ),
        (
            "$FILE_DIR",
            "It uses $FILE_DIR, but the tab in front is not a saved file.",
        ),
        ("$SELECTION", "It uses $SELECTION, but nothing is selected."),
        (
            "$DATASOURCE_HOST",
            "It uses $DATASOURCE_HOST, but shop has no host.",
        ),
        (
            "$DATASOURCE_PORT",
            "It uses $DATASOURCE_PORT, but shop has no port.",
        ),
        (
            "$DATASOURCE_USER",
            "It uses $DATASOURCE_USER, but shop has no user.",
        ),
    ] {
        start(cx, &f, &tool(&root(&dir), "", &[argument]));
        assert_eq!(said(cx).lines().last(), Some(why));
    }
    f.open_file(cx, &a_sql(&dir));
    fs::remove_file(a_sql(&dir)).unwrap();
    start(cx, &f, &tool(&root(&dir), "", &["$FILE"]));
    let why = "It uses $FILE, but a.sql is not there any more.";
    assert_eq!(said(cx).lines().last(), Some(why));
    assert!(tasks(cx).is_empty());
}

/// The names can come from a file somebody else shared.
#[gpui_kit::test]
fn a_name_the_program_could_take_for_an_option_stops_the_run(cx: &mut TestAppContext) {
    let dir = project();
    let f = files_app(cx, Some(&root(&dir)));
    f.main
        .read_with(cx, |m, _| m.conns.clone())
        .update(cx, |c, _| c.profile.host = "-h".into());
    new_console(cx, &f);
    f.tab(cx)
        .update(cx, |q, _| q.database = "x host=evil".into());
    for (argument, value) in [
        ("$DATASOURCE_HOST", "-h"),
        ("$DATASOURCE_DB", "x host=evil"),
    ] {
        start(cx, &f, &tool(&root(&dir), "", &[argument]));
        let why = format!(
            "It uses {argument}, but \u{201c}{value}\u{201d} could be read as an option by the program."
        );
        assert_eq!(said(cx).lines().last(), Some(&*why));
    }
    assert!(tasks(cx).is_empty());
}

#[gpui_kit::test]
fn a_program_that_is_not_there_is_named(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let missing = ExternalTool {
        program: "phase17k-nothing".into(),
        ..tool(&root(&dir), "", &[])
    };
    start(cx, &f, &missing);
    let why = "phase17k-nothing was not found. Give its full path in Settings → External tools.";
    wait_for(cx, "the notice", |cx| said(cx).contains(why));
    assert!(tasks(cx).is_empty());
}

#[gpui_kit::test]
fn the_folder_is_the_tools_then_the_files_then_the_workspaces(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let mut t = tool(&root(&dir), "pwd -P", &[]);
    start(cx, &f, &t);
    assert_eq!(output(&ended(cx)), [root(&dir).to_str().unwrap()]);
    close_dialogs(cx, &f);
    let sub = root(&dir).join("sql");
    fs::write(sub.join("c.sql"), "").unwrap();
    f.open_file(cx, &sub.join("c.sql"));
    start(cx, &f, &t);
    assert_eq!(output(&ended(cx)), [sub.to_str().unwrap()]);
    close_dialogs(cx, &f);
    t.folder = "/".into();
    start(cx, &f, &t);
    assert_eq!(output(&ended(cx)), ["/"]);
}

#[gpui_kit::test]
fn the_tasks_window_opens_with_the_log(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    start(cx, &f, &tool(&root(&dir), "echo hello; echo oh >&2", &[]));
    assert!(f.dialog(cx));
    let t = ended(cx);
    assert_eq!(output(&t).len(), 2, "errors are shown too: {:?}", t.log);
    assert!(sees(cx, &f, &t.log.join("\n")));
}

#[gpui_kit::test]
fn output_goes_to_a_new_console_and_nothing_runs(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    f.open_file(cx, &a_sql(&dir));
    let to_console = ExternalTool {
        output: ToolOutput::Console,
        ..tool(&root(&dir), "echo 'drop table x;'; echo note >&2", &[])
    };
    start(cx, &f, &to_console);
    let t = ended(cx);
    assert_eq!(t.state, TaskState::Done);
    assert_eq!(output(&t), ["note"]);
    assert_eq!(f.tabs(cx), 2);
    let q = f.tab(cx);
    q.read_with(cx, |q, cx| {
        assert_eq!(q.text(cx), "drop table x;\n");
        assert!(q.file().is_none() && q.results.is_empty() && !q.is_running());
    });
    assert!(!f.dialog(cx), "nothing lies over the console");
}

#[gpui_kit::test]
fn a_tool_without_output_opens_no_empty_console(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let quiet = ExternalTool {
        output: ToolOutput::Console,
        ..tool(&root(&dir), "true", &[])
    };
    let before = f.tabs(cx);
    start(cx, &f, &quiet);
    assert_eq!(ended(cx).state, TaskState::Done);
    assert_eq!(f.tabs(cx), before);
    assert!(said(cx).contains("It wrote nothing"), "{}", said(cx));
}

#[gpui_kit::test]
fn a_failed_program_opens_no_console_and_says_so(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let before = f.tabs(cx);
    let fails = ExternalTool {
        output: ToolOutput::Console,
        ..tool(&root(&dir), "echo half; echo why >&2; exit 3", &[])
    };
    start(cx, &f, &fails);
    let t = ended(cx);
    assert_eq!(t.state, TaskState::Failed("exit code 3".into()));
    assert_eq!(f.tabs(cx), before);
    let titles = cx.update(titles_for_test);
    assert_eq!(titles.last().unwrap(), "Lint failed with exit code 3");
    wait_for_notice(cx, f.window);
    click(cx, &f, "notice-action");
    assert!(f.dialog(cx));
    assert!(sees(cx, &f, &t.log.join("\n")));
}

/// Its log is on screen, and says how it ended.
#[gpui_kit::test]
fn a_failure_is_not_said_again_while_its_log_is_open(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let fails = tool(&root(&dir), "exit 3", &[]);
    start(cx, &f, &fails);
    ended(cx);
    assert!(sees(cx, &f, "Failed: exit code 3"));
    let failed = |cx: &mut TestAppContext| {
        let titles = cx.update(titles_for_test);
        titles.iter().filter(|t| t.contains("failed with")).count()
    };
    assert_eq!(failed(cx), 0);

    // Closed before it ended.
    let slow = tool(&root(&dir), "sleep 0.3; exit 3", &[]);
    start(cx, &f, &slow);
    close_dialogs(cx, &f);
    ended(cx);
    assert_eq!(failed(cx), 1);
}

#[gpui_kit::test]
fn cancel_stops_the_program(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let before = said(cx);
    start(cx, &f, &tool(&root(&dir), "echo go; exec sleep 30", &[]));
    wait_for(cx, "its first line", |cx| {
        tasks(cx).first().is_some_and(|t| t.log.len() == 2)
    });
    let manager = cx.update(TaskManager::global);
    let titles = manager.read_with(cx, |m, _| m.active_titles());
    assert_eq!(titles, ["Tool: Lint"], "quitting names it");
    let id = tasks(cx)[0].id;
    manager.update(cx, |m, cx| m.cancel(id, cx));
    assert_eq!(ended(cx).state, TaskState::Cancelled);
    assert_eq!(said(cx), before);
}

#[gpui_kit::test]
fn a_file_the_tool_changed_shows_its_new_text(cx: &mut TestAppContext) {
    let dir = project();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("o.sql"), "old").unwrap();
    let (f, _) = at_shop(cx, &root(&dir));
    for file in [a_sql(&dir), root(&outside).join("o.sql")] {
        let q = f.open_file(cx, &file);
        let t = tool(&root(&dir), "echo 'select 9;' > \"$1\"", &["$FILE"]);
        start(cx, &f, &t);
        ended(cx);
        wait_for(cx, "the new text", |cx| {
            q.read_with(cx, |q, cx| q.text(cx)) == "select 9;\n"
        });
        close_dialogs(cx, &f);
    }
}

#[gpui_kit::test]
fn a_flood_of_output_ends(cx: &mut TestAppContext) {
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let script = "i=0; while [ $i -lt 20000 ]; do echo line $i; i=$((i+1)); done; \
                  head -c 300000 /dev/zero | tr '\\0' x";
    start(cx, &f, &tool(&root(&dir), script, &[]));
    let t = ended(cx);
    assert_eq!(t.state, TaskState::Done);
    assert!(t.log.iter().any(|l| l == "line 19999"));
    // Drawn in the tasks window, where a line of megabytes would hold everything up.
    assert!(t.log.iter().all(|l| l.len() < 5_000));
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Runs itself again in a process of its own: who logs what is decided for the whole process, by
/// the tests that run beside it too.
#[gpui_kit::test]
fn the_log_file_has_no_arguments(cx: &mut TestAppContext) {
    const INSIDE: &str = "SAVESLOT_TEST_LOG_ALONE";
    if std::env::var_os(INSIDE).is_none() {
        let done = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "external_tool_ui_tests::the_log_file_has_no_arguments",
            ])
            .env(INSIDE, "1")
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&done.stdout);
        assert!(done.status.success() && said.contains("1 passed"), "{said}");
        return;
    }
    let dir = project();
    let (f, _) = at_shop(cx, &root(&dir));
    let log = Log::default();
    let writer = log.clone();
    let lines = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(lines, || {
        let t = tool(&root(&dir), "echo printed; exit 4", &["argued"]);
        start(cx, &f, &t);
        ended(cx);
    });
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("Lint") && text.contains('4'), "{text}");
    assert!(
        !text.contains("argued") && !text.contains("printed"),
        "{text}"
    );
}
