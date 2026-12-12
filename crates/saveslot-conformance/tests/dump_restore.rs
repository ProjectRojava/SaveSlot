//! Phase 13g: `pg_dump` and `pg_restore` driven with a profile's settings on PostgreSQL.
//! Criterion 7: the password is in neither the tool's arguments (`/proc/<pid>/cmdline`) nor its
//! environment, only in the temporary pgpass file, which is gone afterwards. Criterion 4 (second
//! half): a custom-format dump restores the selected items only. SQLite backup and restore
//! through the session run always.
//!
//! The PostgreSQL tests need `SAVESLOT_TEST_PG_URL` and client tools: `SAVESLOT_TEST_PG_BIN`
//! names their folder (otherwise `PATH` and the usual places are searched; without any the
//! tests skip). Objects are `phase13g_*`, dropped at the end.

use std::sync::Arc;

use saveslot_conformance::{Target, block_on, exec, ok, targets};
use saveslot_core::pg_tools::{
    DumpFormat, DumpOptions, Found, RestoreOptions, Tool, Version, choose, dump_args, list_args,
    needs_script_filter, needs_script_restore, parse_toc, parse_version, toc_list,
};
use saveslot_core::{EngineKind, Secret, StatementOutcome};
use saveslot_pg::tools::{
    ToolCommand, ToolEvent, find_tools, plain_restore_command, restore_command, run_tool,
};

fn postgres() -> Option<Target> {
    targets()
        .into_iter()
        .find(|t| t.engine == EngineKind::Postgres)
}

fn server_version(t: &Target) -> Option<Version> {
    parse_version(&t.connect().info().server_version)
}

fn tool(t: &Target, which: Tool) -> Option<Found> {
    let configured = std::env::var_os("SAVESLOT_TEST_PG_BIN").map(Into::into);
    let found = block_on(find_tools(&t.rt, which, configured));
    let chosen = choose(which, &found, server_version(t))?;
    if let Some(w) = chosen.warning {
        eprintln!("skipped: {w}");
        return None;
    }
    Some(chosen.found)
}

/// Read `/proc/<pid>/<name>`. Right after a spawn it can still be empty (the kernel fills it in a
/// moment after the parent resumes), so wait for it.
fn proc_file(pid: u32, name: &str) -> Vec<u8> {
    for _ in 0..200 {
        let bytes = std::fs::read(format!("/proc/{pid}/{name}")).unwrap_or_default();
        if !bytes.is_empty() {
            return bytes;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Vec::new()
}

fn run(t: &Target, command: ToolCommand) -> saveslot_pg::tools::ToolExit {
    block_on(async { run_tool(&t.rt, command).await.wait().await })
}

fn scalar(t: &Target, s: &saveslot_pg::SessionHandle, sql: &str) -> String {
    let r = exec(s, sql);
    ok(t, &r, sql);
    match r.outcome {
        StatementOutcome::Rows(rs) => rs.rows[0][0].as_str().unwrap_or("").to_owned(),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn a_dump_keeps_the_password_out_of_sight_and_restores_selected_items() {
    let Some(t) = postgres() else { return };
    let (Some(pg_dump), Some(pg_restore), Some(psql)) = (
        tool(&t, Tool::PgDump),
        tool(&t, Tool::PgRestore),
        tool(&t, Tool::Psql),
    ) else {
        eprintln!("no pg_dump/pg_restore/psql found: skipped");
        return;
    };
    let server = server_version(&t);
    let s = t.connect();
    // A role of its own, so its password cannot be mistaken for the user name in the arguments.
    let password = format!("pw-{}", std::process::id()) + "-phase13g-secret";
    for sql in [
        "DROP TABLE IF EXISTS phase13g_a, phase13g_b".to_owned(),
        "DROP ROLE IF EXISTS phase13g_dumper".to_owned(),
        format!("CREATE ROLE phase13g_dumper LOGIN PASSWORD '{password}'"),
        "CREATE TABLE phase13g_a (id int PRIMARY KEY, v text)".to_owned(),
        "CREATE TABLE phase13g_b (id int PRIMARY KEY)".to_owned(),
        "INSERT INTO phase13g_a SELECT g, repeat('x', 200) FROM generate_series(1, 300000) g"
            .to_owned(),
        "INSERT INTO phase13g_b VALUES (1), (2)".to_owned(),
        "GRANT SELECT ON phase13g_a, phase13g_b TO phase13g_dumper".to_owned(),
    ] {
        ok(&t, &exec(&s, &sql), &sql);
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("x.dump");
    let mut opts = DumpOptions::new(out.clone(), DumpFormat::Custom);
    opts.tables = vec!["public.phase13g_a".into(), "public.phase13g_b".into()];
    opts.no_owner = true;
    opts.no_privileges = true;
    let mut dumper = t.profile.clone();
    dumper.user = "phase13g_dumper".into();
    let args = dump_args(&opts, &dumper.database).unwrap();
    let mut proc = block_on(run_tool(
        &t.rt,
        ToolCommand {
            program: pg_dump.path.clone(),
            args,
            connection: Some((dumper, Some(Secret::new(password.clone())))),
            capture_stdout: false,
            script: None,
        },
    ));
    // Criterion 7: look at the running process.
    let pid = proc.pid().expect("pg_dump started");
    let cmdline = proc_file(pid, "cmdline");
    let environ = proc_file(pid, "environ");
    assert!(
        !cmdline.is_empty(),
        "pg_dump was still running when it was looked at"
    );
    let has = |bytes: &[u8]| {
        bytes
            .windows(password.len())
            .any(|w| w == password.as_bytes())
    };
    assert!(!has(&cmdline), "the password is in the arguments");
    assert!(!has(&environ), "the password is in the environment");
    let env = String::from_utf8_lossy(&environ);
    let passfile = env
        .split('\0')
        .find_map(|v| v.strip_prefix("PGPASSFILE="))
        .map(std::path::PathBuf::from)
        .expect("PGPASSFILE is set");
    assert!(!env.contains("PGPASSWORD="));
    let mut log = Vec::new();
    let exit = block_on(async {
        loop {
            match proc.next().await {
                Some(ToolEvent::Line(l)) => log.push(l),
                Some(ToolEvent::Exit(x)) => break x,
                None => panic!("no exit"),
            }
        }
    });
    assert!(exit.success(), "pg_dump: {exit:?}\n{}", log.join("\n"));
    assert!(
        log.iter().any(|l| l.contains("dumping contents of table")),
        "{log:?}"
    );
    assert!(!passfile.exists(), "the pgpass file is deleted afterwards");
    // Criterion 4: restore only phase13g_a (its table and its data).
    let listing = block_on(async {
        run_tool(
            &t.rt,
            ToolCommand {
                program: pg_restore.path.clone(),
                args: list_args(&out),
                connection: None,
                capture_stdout: true,
                script: None,
            },
        )
        .await
        .wait()
        .await
    });
    assert!(listing.success(), "{listing:?}");
    let items = parse_toc(&listing.stdout);
    let selected: Vec<u32> = items
        .iter()
        .filter(|i| i.name == "phase13g_a" && (i.kind == "TABLE" || i.kind == "TABLE DATA"))
        .map(|i| i.id)
        .collect();
    assert_eq!(selected.len(), 2, "{items:#?}");
    assert!(items.iter().any(|i| i.name == "phase13g_b"));
    let list = dir.path().join("list");
    std::fs::write(&list, toc_list(&items, &selected)).unwrap();
    ok(&t, &exec(&s, "DROP TABLE phase13g_a, phase13g_b"), "drop");
    let mut r = RestoreOptions::new(out);
    r.single_transaction = true;
    r.no_owner = true;
    r.list_file = Some(list);
    // A server older than pg_restore is restored through psql (PostgreSQL 15 and 16).
    let through_psql = needs_script_restore(server, pg_restore.version).then(|| psql.path.clone());
    let connection = (t.profile.clone(), t.password.clone());
    let restore = restore_command(
        pg_restore.path.clone(),
        through_psql,
        &r,
        &t.profile.database,
        connection.clone(),
    )
    .unwrap();
    let exit = run(&t, restore);
    assert!(exit.success(), "pg_restore: {exit:?}");
    assert_eq!(scalar(&t, &s, "SELECT count(*) FROM phase13g_a"), "300000");
    assert_eq!(
        scalar(
            &t,
            &s,
            "SELECT count(*) FROM pg_tables WHERE tablename = 'phase13g_b'"
        ),
        "0",
        "an item that was not selected is not restored"
    );
    // A plain SQL dump restores into the same server.
    let sql_file = dir.path().join("x.sql");
    let mut plain = DumpOptions::new(sql_file.clone(), DumpFormat::Plain);
    plain.tables = vec!["public.phase13g_a".into()];
    plain.no_owner = true;
    plain.no_privileges = true;
    let exit = run(
        &t,
        ToolCommand {
            program: pg_dump.path,
            args: dump_args(&plain, &t.profile.database).unwrap(),
            connection: Some(connection.clone()),
            capture_stdout: false,
            script: None,
        },
    );
    assert!(exit.success(), "pg_dump: {exit:?}");
    ok(&t, &exec(&s, "DROP TABLE phase13g_a"), "drop");
    let restore = plain_restore_command(
        psql.path,
        &sql_file,
        needs_script_filter(server),
        true,
        &t.profile.database,
        connection,
    );
    let exit = run(&t, restore);
    assert!(exit.success(), "psql: {exit:?}");
    assert_eq!(scalar(&t, &s, "SELECT count(*) FROM phase13g_a"), "300000");
    for sql in [
        "DROP TABLE IF EXISTS phase13g_a, phase13g_b",
        "DROP ROLE IF EXISTS phase13g_dumper",
    ] {
        ok(&t, &exec(&s, sql), sql);
    }
}

#[test]
fn a_sqlite_database_backs_up_and_restores_through_the_session() {
    let t = targets()
        .into_iter()
        .find(|t| t.engine == EngineKind::Sqlite)
        .unwrap();
    let s = t.connect();
    for sql in [
        "CREATE TABLE phase13g_lite (id INTEGER PRIMARY KEY, v TEXT)",
        "INSERT INTO phase13g_lite VALUES (1, 'kept'), (2, 'kept')",
    ] {
        ok(&t, &exec(&s, sql), sql);
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("backup.sqlite");
    let progress: Arc<saveslot_pg::BackupProgress> = Arc::default();
    block_on(s.sqlite_backup(file.clone(), progress.clone())).unwrap();
    let (done, all) = (
        progress.done.load(std::sync::atomic::Ordering::Relaxed),
        progress.total.load(std::sync::atomic::Ordering::Relaxed),
    );
    assert!(all > 0 && done == all);
    ok(
        &t,
        &exec(&s, "UPDATE phase13g_lite SET v = 'changed'"),
        "update",
    );
    let report = block_on(s.sqlite_restore(file.clone())).unwrap();
    assert_eq!(report.rows, 2);
    assert_eq!(
        scalar(&t, &s, "SELECT group_concat(v) FROM phase13g_lite"),
        "kept,kept"
    );
    let ro = t.connect_read_only();
    assert!(
        block_on(ro.sqlite_restore(file)).is_err(),
        "read-only refuses"
    );
    ok(&t, &exec(&s, "DROP TABLE phase13g_lite"), "drop");
}
