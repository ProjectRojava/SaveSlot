//! Phase 15r: backup/restore and export/import round trips on CockroachDB with `nodelocal`
//! storage, driven by the statements `saveslot_schema::cockroach_jobs` builds. Tables are
//! `phase15_job_*`.

use std::time::{Duration, Instant};

use saveslot_conformance::{block_on, exec, ok, targets};
use saveslot_core::EngineKind;
use saveslot_pg::SessionHandle;
use saveslot_schema::{BackupOptions, ExportFormat, ImportFormat, JobScope, RestoreOptions};

/// Run a `DETACHED` statement and wait for the job it started.
fn run_job(s: &SessionHandle, sql: &str) -> String {
    let rs = block_on(s.query(sql, 1)).unwrap_or_else(|e| panic!("`{sql}`: {e}"));
    let id = rs.rows[0][0].as_str().expect("a job id").to_owned();
    let start = Instant::now();
    loop {
        let st = block_on(s.query(&format!("SELECT status FROM [SHOW JOB {id}]"), 1)).unwrap();
        match st.rows[0][0].as_str() {
            Some("succeeded") => return id,
            Some("failed" | "canceled") => panic!("job {id} for `{sql}` ended {:?}", st.rows[0][0]),
            _ => {}
        }
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "job {id} did not finish"
        );
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn rows(s: &SessionHandle, table: &str) -> Vec<String> {
    let rs = block_on(s.query(
        &format!("SELECT id::text || ':' || v FROM {table} ORDER BY id"),
        100,
    ))
    .unwrap();
    rs.rows
        .iter()
        .map(|r| r[0].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_table_survives_a_backup_drop_and_restore_and_an_export_and_import() {
    for t in targets()
        .into_iter()
        .filter(|t| t.engine == EngineKind::Cockroach)
    {
        let s = t.connect();
        let unique = std::process::id();
        for sql in [
            "DROP TABLE IF EXISTS phase15_job_src".to_owned(),
            "DROP TABLE IF EXISTS phase15_job_copy".to_owned(),
            "CREATE TABLE phase15_job_src (id INT PRIMARY KEY, v TEXT)".to_owned(),
            "INSERT INTO phase15_job_src VALUES (1, 'a'), (2, 'b'), (3, 'c')".to_owned(),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }
        let before = rows(&s, "phase15_job_src");
        let scope = JobScope::Table {
            schema: "public".into(),
            name: "phase15_job_src".into(),
        };
        // Backup, drop, restore.
        let uri = format!("nodelocal://1/phase15_bk_{unique}");
        let b = saveslot_schema::backup(
            &scope,
            &BackupOptions {
                uri: uri.clone(),
                ..Default::default()
            },
        )
        .unwrap();
        run_job(&s, &b.run);
        ok(&t, &exec(&s, "DROP TABLE phase15_job_src"), "drop");
        let r = saveslot_schema::restore(
            &scope,
            &RestoreOptions {
                uri,
                ..Default::default()
            },
        )
        .unwrap();
        run_job(&s, &r.run);
        assert_eq!(rows(&s, "phase15_job_src"), before);
        // Export to CSV and import into a second table.
        let dir = format!("nodelocal://1/phase15_exp_{unique}");
        let e = saveslot_schema::export(
            Some(("public", "phase15_job_src")),
            None,
            ExportFormat::Csv,
            &dir,
        )
        .unwrap();
        let exported = block_on(s.query(&e.run, 10)).unwrap();
        let file = exported.rows[0][0]
            .as_str()
            .expect("the exported file name")
            .to_owned();
        ok(
            &t,
            &exec(
                &s,
                "CREATE TABLE phase15_job_copy (id INT PRIMARY KEY, v TEXT)",
            ),
            "create copy",
        );
        let i = saveslot_schema::import_into(
            ("public", "phase15_job_copy"),
            &["id".into(), "v".into()],
            ImportFormat::Csv,
            &[format!("{dir}/{file}")],
        )
        .unwrap();
        run_job(&s, &i.run);
        assert_eq!(rows(&s, "phase15_job_copy"), before);
        for sql in ["DROP TABLE phase15_job_src", "DROP TABLE phase15_job_copy"] {
            ok(&t, &exec(&s, sql), sql);
        }
    }
}

/// `IMPORT INTO … DELIMITED DATA` reads a file an export wrote: each line lands in the one text
/// column, because the file has no tabs (the format's default separator).
#[test]
fn a_delimited_import_reads_the_lines_of_an_exported_file() {
    for t in targets()
        .into_iter()
        .filter(|t| t.engine == EngineKind::Cockroach)
    {
        let s = t.connect();
        let unique = std::process::id();
        for sql in [
            "DROP TABLE IF EXISTS phase15_job_dsrc".to_owned(),
            "DROP TABLE IF EXISTS phase15_job_dlines".to_owned(),
            "CREATE TABLE phase15_job_dsrc (id INT PRIMARY KEY, v TEXT)".to_owned(),
            "INSERT INTO phase15_job_dsrc VALUES (1, 'a'), (2, 'b')".to_owned(),
            "CREATE TABLE phase15_job_dlines (line TEXT)".to_owned(),
        ] {
            ok(&t, &exec(&s, &sql), &sql);
        }
        let dir = format!("nodelocal://1/phase15_dl_{unique}");
        let e = saveslot_schema::export(
            Some(("public", "phase15_job_dsrc")),
            None,
            ExportFormat::Csv,
            &dir,
        )
        .unwrap();
        let exported = block_on(s.query(&e.run, 10)).unwrap();
        let file = exported.rows[0][0].as_str().expect("file name").to_owned();
        let i = saveslot_schema::import_into(
            ("public", "phase15_job_dlines"),
            &["line".into()],
            ImportFormat::Delimited,
            &[format!("{dir}/{file}")],
        )
        .unwrap();
        assert!(i.run.contains("DELIMITED DATA"), "{}", i.run);
        run_job(&s, &i.run);
        let rs =
            block_on(s.query("SELECT line FROM phase15_job_dlines ORDER BY line", 10)).unwrap();
        let lines: Vec<&str> = rs.rows.iter().filter_map(|r| r[0].as_str()).collect();
        assert_eq!(lines, ["1,a", "2,b"]);
        for sql in [
            "DROP TABLE phase15_job_dsrc",
            "DROP TABLE phase15_job_dlines",
        ] {
            ok(&t, &exec(&s, sql), sql);
        }
    }
}
