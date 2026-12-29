//! Running a program of the user's own on Windows (ADR-104), where most of them are `.cmd` files.
//! What does not depend on the system is tested in `external_tool.rs`.
#![cfg(windows)]

use std::path::Path;
use std::time::{Duration, Instant};

use saveslot_pg::DriverRuntime;
use saveslot_pg::tools::{Program, ToolEvent, ToolExit, ToolProcess, find_program, run_program};

/// `script` as a file that is found by its name without the ending.
fn command(dir: &Path, script: &str, args: &[&str]) -> Program {
    std::fs::write(dir.join("tidy1.2.cmd"), script.replace('\n', "\r\n")).unwrap();
    Program {
        program: find_program("tidy1.2", &[dir.to_path_buf()]).expect("it is found"),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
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

#[test]
fn a_command_file_runs_in_its_folder_with_its_arguments() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("here.txt"), "in the folder\r\n").unwrap();
    let script = "@echo off\necho [%~1]\nif \"%~2\"==\"x&y\" echo same\ntype here.txt\nexit /b 3\n";
    let p = command(d.path(), script, &["a b", "x&y"]);
    let rt = DriverRuntime::with_defaults().unwrap();
    let (lines, exit) = block_on(async { finish(run_program(&rt, p).await).await });
    assert_eq!(lines, ["[a b]", "same", "in the folder"], "{exit:?}");
    assert_eq!(exit.code, Some(3), "{exit:?}");
}

#[test]
fn a_command_file_can_be_stopped() {
    let d = tempfile::tempdir().unwrap();
    // Waits for about nine seconds.
    let script = "@echo off\necho go\nping -n 10 127.0.0.1 >nul\necho no\n";
    let p = command(d.path(), script, &[]);
    let rt = DriverRuntime::with_defaults().unwrap();
    let begun = Instant::now();
    let lines = block_on(async {
        let mut p = run_program(&rt, p).await;
        assert_eq!(p.next().await, Some(ToolEvent::Line("go".into())));
        p.kill();
        finish(p).await.0
    });
    assert!(lines.is_empty(), "{lines:?}");
    assert!(begun.elapsed() < Duration::from_secs(7));
}
