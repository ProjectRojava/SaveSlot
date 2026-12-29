//! Running a program of the user's own (ADR-104): what it is given, and that nothing it prints
//! or leaves behind can hold SaveSlot up.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use saveslot_pg::DriverRuntime;
use saveslot_pg::tools::{Program, ToolEvent, ToolExit, ToolProcess, find_program, run_program};

/// `script` run by the shell with `args`.
fn shell(dir: &Path, script: &str, args: &[&str]) -> Program {
    let file = dir.join("tool.sh");
    std::fs::write(&file, script).unwrap();
    let mut all = vec![file.to_str().unwrap().to_string()];
    all.extend(args.iter().map(|a| (*a).to_string()));
    Program {
        program: "/bin/sh".into(),
        args: all,
        folder: dir.to_path_buf(),
        keep: None,
    }
}

fn block_on<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(work)
}

async fn finish(mut p: ToolProcess) -> (Vec<String>, ToolExit) {
    let mut lines = Vec::new();
    loop {
        match p.next().await.expect("an exit is always reported") {
            ToolEvent::Line(l) => lines.push(l),
            ToolEvent::Exit(x) => return (lines, x),
        }
    }
}

/// Runs it to the end, within ten seconds.
fn run(program: Program) -> (Vec<String>, ToolExit) {
    let rt = DriverRuntime::with_defaults().unwrap();
    block_on(async {
        let running = async { finish(run_program(&rt, program).await).await };
        tokio::time::timeout(Duration::from_secs(10), running)
            .await
            .expect("it did not end")
    })
}

#[test]
fn arguments_arrive_as_they_were_given() {
    let d = tempfile::tempdir().unwrap();
    let given = ["a b", "\"q\"", "it's", "*", "$HOME", "", "-x", "`id`;", "é"];
    let (lines, exit) = run(shell(
        d.path(),
        "for a in \"$@\"; do printf '[%s]\\n' \"$a\"; done",
        &given,
    ));
    assert!(exit.success(), "{exit:?}");
    assert_eq!(lines, given.map(|g| format!("[{g}]")));
    let (lines, _) = run(shell(d.path(), "echo $#; echo \"$1\"", &["a\nb"]));
    assert_eq!(lines, ["1", "a", "b"]);
}

#[test]
fn it_runs_in_the_folder_without_input() {
    let d = tempfile::tempdir().unwrap();
    let mut p = shell(d.path(), "pwd -P; cat; echo \"${PATH:+path}\"", &[]);
    p.folder = d.path().canonicalize().unwrap();
    let here = p.folder.to_str().unwrap().to_string();
    assert_eq!(run(p).0, [here, "path".into()]);
}

/// Runs itself again in a process that has the variables.
#[test]
fn it_gets_no_connection_variables() {
    const INSIDE: &str = "SAVESLOT_TEST_INSIDE";
    if std::env::var_os(INSIDE).is_none() {
        let done = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "it_gets_no_connection_variables"])
            .env(INSIDE, "1")
            .env("PGPASSWORD", "hunter2")
            .env("MYSQL_PWD", "hunter2")
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let script = format!("echo \"[$PGPASSWORD$MYSQL_PWD]${INSIDE}\"");
    assert_eq!(run(shell(d.path(), &script, &[])).0, ["[]1"]);
}

#[test]
fn a_folder_that_is_not_there_is_named() {
    let d = tempfile::tempdir().unwrap();
    let mut p = shell(d.path(), "echo no", &[]);
    p.folder = d.path().join("gone");
    let (lines, exit) = run(p);
    let why = exit.error.unwrap();
    assert!(why.contains("gone") && why.contains("folder"), "{why}");
    assert!(lines.is_empty());
}

#[test]
fn bytes_that_are_not_utf8_do_not_stop_it() {
    let d = tempfile::tempdir().unwrap();
    let script = "printf 'a\\377b\\n'; i=0; while [ $i -lt 4000 ]; do \
                  echo 0123456789012345678901234567890123456789012345678901234567890; i=$((i+1)); done; \
                  printf 'last'";
    let (lines, exit) = run(shell(d.path(), script, &[]));
    assert!(exit.success(), "{exit:?}");
    assert_eq!(lines.len(), 4002);
    assert_eq!(lines[0], "a\u{fffd}b");
    assert_eq!(lines[4001], "last");
}

#[test]
fn a_line_without_an_end_comes_in_pieces() {
    let d = tempfile::tempdir().unwrap();
    let text = "aé€".repeat(200_000);
    std::fs::write(d.path().join("long"), &text).unwrap();
    let (lines, _) = run(shell(d.path(), "cat long", &[]));
    assert!(lines.len() > 1);
    assert!(lines.iter().all(|l| l.len() <= 64 * 1024 + 4));
    assert!(lines.concat() == text, "nothing is lost at a cut");
}

#[test]
fn a_program_left_in_the_background_does_not_hold_it() {
    let d = tempfile::tempdir().unwrap();
    for keep in [None, Some(1000)] {
        let mut p = shell(d.path(), "echo started; sleep 8 & exit 3", &[]);
        p.keep = keep;
        let begun = Instant::now();
        let (lines, exit) = run(p);
        assert_eq!(exit.code, Some(3), "{exit:?}");
        assert!(begun.elapsed() < Duration::from_secs(5));
        match keep {
            None => assert_eq!(lines, ["started"]),
            Some(_) => assert_eq!(exit.stdout, "started\n"),
        }
    }
}

/// Prints for about eight seconds.
const CHATTER: &str = "(i=0; while [ $i -lt 40 ]; do echo tick; sleep 0.2; i=$((i+1)); done)";

#[test]
fn one_that_prints_on_in_the_background_does_not_hold_it() {
    let d = tempfile::tempdir().unwrap();
    for keep in [None, Some(1000)] {
        let mut p = shell(d.path(), &format!("{CHATTER} & echo started; exit 3"), &[]);
        p.keep = keep;
        let begun = Instant::now();
        let (lines, exit) = run(p);
        assert_eq!(exit.code, Some(3), "{exit:?}");
        assert!(begun.elapsed() < Duration::from_secs(5));
        let all = lines.join("\n") + &exit.stdout;
        assert!(all.contains("started") && all.contains("tick"), "{all}");
    }
}

#[test]
fn it_can_be_stopped_while_another_it_started_prints() {
    let d = tempfile::tempdir().unwrap();
    let rt = DriverRuntime::with_defaults().unwrap();
    let begun = Instant::now();
    let exit = block_on(async {
        let mut p = run_program(&rt, shell(d.path(), &format!("{CHATTER}; exit 3"), &[])).await;
        assert_eq!(p.next().await, Some(ToolEvent::Line("tick".into())));
        p.kill();
        finish(p).await.1
    });
    assert_eq!(exit.code, None);
    assert!(begun.elapsed() < Duration::from_secs(5));
}

/// An app started from the Dock has a short `PATH`.
#[test]
fn it_finds_what_lies_beside_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let d = tempfile::tempdir().unwrap();
    let put = |name: &str, text: &str| {
        let file = d.path().join(name);
        std::fs::write(&file, text).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        file
    };
    put("saveslot-test-node", "#!/bin/sh\necho \"ran $1\"\n");
    let mut p = shell(d.path(), "", &[]);
    p.program = put("tidy", "#!/usr/bin/env saveslot-test-node\n");
    p.args = Vec::new();
    let (lines, exit) = run(p);
    assert!(exit.success(), "{exit:?} {lines:?}");
    assert!(lines[0].ends_with("/tidy"), "{lines:?}");
}

#[test]
fn kept_output_has_a_limit() {
    let d = tempfile::tempdir().unwrap();
    let mut p = shell(d.path(), "echo note >&2; printf 12345678", &[]);
    p.keep = Some(8);
    let (lines, exit) = run(p.clone());
    assert_eq!((exit.stdout.as_str(), exit.success()), ("12345678", true));
    assert_eq!(lines, ["note"], "errors are still shown");
    p.keep = Some(7);
    let (_, exit) = run(p);
    assert!(!exit.success() && exit.stdout.is_empty());
    // One that never stops by itself.
    let mut p = shell(d.path(), "while :; do echo 0123456789; done", &[]);
    p.keep = Some(1 << 20);
    let (_, exit) = run(p);
    let why = exit.error.unwrap();
    assert!(why.contains("more than 1 MiB"), "{why}");
}

#[test]
fn an_argument_that_is_too_large_says_so() {
    let d = tempfile::tempdir().unwrap();
    let (_, exit) = run(shell(d.path(), "echo no", &[&"x".repeat(8 << 20)]));
    let why = exit.error.unwrap();
    assert!(why.contains("could not be started"), "{why}");
}

#[test]
fn it_can_be_stopped_at_any_time() {
    let d = tempfile::tempdir().unwrap();
    for script in ["echo go; exec sleep 9", "echo go; sleep 9 & exit 0"] {
        let rt = DriverRuntime::with_defaults().unwrap();
        let begun = Instant::now();
        let exit = block_on(async {
            let mut p = run_program(&rt, shell(d.path(), script, &[])).await;
            assert_eq!(p.next().await, Some(ToolEvent::Line("go".into())));
            p.kill();
            finish(p).await.1
        });
        assert!(begun.elapsed() < Duration::from_secs(5), "{script}");
        assert!(exit.code.is_none() || script.contains('&'), "{exit:?}");
    }
}

fn file(path: PathBuf, mode: u32) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path
}

#[test]
fn a_program_is_found_by_path_or_name() {
    let d = tempfile::tempdir().unwrap();
    let tool = file(d.path().join("bin/tidy"), 0o755);
    let text = file(d.path().join("bin/readme"), 0o644);
    let path = [PathBuf::from("."), PathBuf::new(), d.path().join("bin")];
    let find = |name: &str| find_program(name, &path);
    assert_eq!(find(tool.to_str().unwrap()), Some(tool.clone()));
    assert_eq!(find("tidy"), Some(tool));
    assert_eq!(find(" tidy "), find("tidy"));
    for not in [
        "readme",
        text.to_str().unwrap(),
        "bin/tidy",
        "./tidy",
        "..",
        "",
        d.path().to_str().unwrap(),
        // In the folder the tests run in: `.` in `PATH` is not used.
        "Cargo.toml",
    ] {
        assert_eq!(find(not), None, "{not}");
    }
    // In a usual place that is not in `PATH`.
    assert_eq!(find_program("env", &[]), Some("/usr/bin/env".into()));
}
