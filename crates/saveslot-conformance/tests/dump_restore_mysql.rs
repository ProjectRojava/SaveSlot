//! Dump and restore on MySQL and MariaDB with their own programs (16i). The programs are found
//! in `SAVESLOT_TEST_MYSQL_BIN` or on `PATH`; `scripts/test-mysql-tools` runs them from the
//! database images.

use std::path::PathBuf;

use saveslot_conformance::{MYSQL_FAMILY, Target, block_on, exec, ok, targets};
use saveslot_core::mysql_tools::{MyDumpOptions, MyTool, choose, dump_args, restore_args};
use saveslot_core::pg_tools::parse_version;
use saveslot_core::{Cell, ConnectionProfile, MySqlFlavor, Secret, StatementOutcome};
use saveslot_pg::SessionHandle;
use saveslot_pg::tools::{Script, ScriptSource, ToolCommand, ToolEvent, find_my_tools, run_tool};

const SOURCE: &str = "phase16i_dump_src";
const COPY: &str = "phase16i_dump_dst";
const USER: &str = "phase16i_dump";
/// Quotes, a backslash, a space and a `#`: what an option file must keep.
const PASSWORD: &str = "p16i \"q\" \\b#'";
const PASSWORD_SQL: &str = "p16i \"q\" \\\\b#''";

fn flavor(t: &Target) -> MySqlFlavor {
    if t.engine == saveslot_core::EngineKind::MariaDb {
        MySqlFlavor::MariaDb
    } else {
        MySqlFlavor::MySql
    }
}

fn program(t: &Target, tool: MyTool, server: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("SAVESLOT_TEST_MYSQL_BIN").map(PathBuf::from);
    // A relative folder is relative to the workspace, not to the crate the test runs in.
    let dir = dir.map(|d| {
        if d.is_absolute() {
            d
        } else {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(d)
        }
    });
    let found = block_on(find_my_tools(&t.rt, flavor(t), tool, dir));
    let chosen = choose(flavor(t), tool, &found, parse_version(server))?;
    Some(chosen.found.path)
}

fn query(t: &Target, s: &SessionHandle, sql: &str) -> Vec<Vec<Cell>> {
    let r = exec(s, sql);
    match r.outcome {
        StatementOutcome::Rows(set) => set.rows.clone(),
        other => panic!("{}: `{sql}` returned {other:?}", t.name()),
    }
}

/// Runs a tool to its end, checking that the password is in neither its arguments nor its
/// environment, and that the option file is private while it exists and gone afterwards.
fn run(t: &Target, command: ToolCommand) {
    let mut process = block_on(run_tool(&t.rt, command));
    let Some(pid) = process.pid() else {
        panic!("{}: not started: {:?}", t.name(), block_on(process.next()));
    };
    let read = |file: &str| {
        let bytes = std::fs::read(format!("/proc/{pid}/{file}")).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    // Empty for a moment while a wrapper script replaces itself with the program.
    let mut cmdline = String::new();
    for _ in 0..200 {
        cmdline = read("cmdline");
        if cmdline.contains("--defaults-file=") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let environ = read("environ");
    assert!(!cmdline.contains("p16i"), "a password in the arguments");
    assert!(!environ.contains("p16i"), "a password in the environment");
    let option_file = cmdline
        .split('\0')
        .find_map(|a| a.strip_prefix("--defaults-file="))
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("pid {pid}: no option file in {cmdline:?}"));
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(&option_file) {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    }
    let mut lines = Vec::new();
    let exit = loop {
        match block_on(process.next()).expect("an exit") {
            ToolEvent::Line(l) => lines.push(l),
            ToolEvent::Exit(x) => break x,
        }
    };
    assert!(exit.success(), "{}: {exit:?} {lines:?}", t.name());
    assert!(!option_file.exists(), "the option file is left behind");
}

#[test]
fn a_dump_restores_tables_views_routines_and_triggers_without_exposing_the_password() {
    if !cfg!(target_os = "linux") {
        return;
    }
    for t in targets() {
        if !MYSQL_FAMILY.contains(&t.engine) {
            continue;
        }
        let server = t.connect().info().server_version.clone();
        let (Some(dump), Some(client)) = (
            program(&t, MyTool::Dump, &server),
            program(&t, MyTool::Client, &server),
        ) else {
            eprintln!(
                "SKIP {}: no client programs (set SAVESLOT_TEST_MYSQL_BIN)",
                t.name()
            );
            continue;
        };
        let admin = t.create_private_database(SOURCE);
        let copy = t.create_private_database(COPY);
        let root = t.root_session();
        for sql in [
            format!("DROP USER IF EXISTS '{USER}'@'%'"),
            format!("CREATE USER '{USER}'@'%' IDENTIFIED BY '{PASSWORD_SQL}'"),
            format!("GRANT ALL ON {SOURCE}.* TO '{USER}'@'%'"),
            format!("GRANT ALL ON {COPY}.* TO '{USER}'@'%'"),
        ] {
            ok(&t, &exec(&root, &sql), "setting up the test user");
        }
        let mut profile: ConnectionProfile = t.profile.clone();
        profile.user = USER.into();
        profile.database = SOURCE.into();
        let password = Some(Secret::new(PASSWORD));
        let owner = block_on(SessionHandle::connect(&t.rt, &profile, password.clone()))
            .unwrap_or_else(|e| panic!("{}: the test user: {e}", t.name()));
        for sql in [
            "CREATE TABLE phase16i_dump_t (id int primary key, name varchar(50), raw varbinary(8))",
            "INSERT INTO phase16i_dump_t VALUES (1, 'a;b ''c'' \\\\d', X'00FF0A'), (2, 'héllo', NULL)",
            "CREATE VIEW phase16i_dump_v AS SELECT id, name FROM phase16i_dump_t",
            "CREATE PROCEDURE phase16i_dump_p() BEGIN SELECT 1; SELECT 2; END",
            "CREATE TRIGGER phase16i_dump_g BEFORE INSERT ON phase16i_dump_t \
             FOR EACH ROW BEGIN SET NEW.name = UPPER(NEW.name); END",
        ] {
            ok(&t, &exec(&owner, sql), sql);
        }

        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("dump file.sql");
        let o = MyDumpOptions::new(path.clone());
        run(
            &t,
            ToolCommand {
                program: dump,
                args: dump_args(&o, flavor(&t), SOURCE).expect("dump arguments"),
                connection: Some((profile.clone(), password.clone())),
                capture_stdout: false,
                script: None,
            },
        );
        run(
            &t,
            ToolCommand {
                program: client,
                args: restore_args(COPY).expect("restore arguments"),
                connection: Some((profile.clone(), password.clone())),
                capture_stdout: false,
                script: Some(Script {
                    source: ScriptSource::File(path),
                    single_transaction: false,
                }),
            },
        );

        let rows = "SELECT id, name, HEX(raw) FROM phase16i_dump_t ORDER BY id";
        let expected = query(&t, &admin, rows);
        assert_eq!(query(&t, &copy, rows), expected, "{}", t.name());
        assert_eq!(expected.len(), 2);
        assert_eq!(query(&t, &copy, "SELECT * FROM phase16i_dump_v").len(), 2);
        let objects = format!(
            "SELECT routine_name FROM information_schema.routines WHERE routine_schema = '{COPY}' \
             UNION ALL SELECT trigger_name FROM information_schema.triggers \
             WHERE trigger_schema = '{COPY}' ORDER BY 1"
        );
        let found = format!("{:?}", query(&t, &root, &objects));
        assert!(
            found.contains("phase16i_dump_g") && found.contains("phase16i_dump_p"),
            "{}: {found}",
            t.name()
        );

        drop(owner);
        t.drop_private_database(SOURCE);
        t.drop_private_database(COPY);
        let sql = format!("DROP USER IF EXISTS '{USER}'@'%'");
        ok(&t, &exec(&root, &sql), &sql);
    }
}
