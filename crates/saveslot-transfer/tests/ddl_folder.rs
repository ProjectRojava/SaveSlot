//! A folder of DDL files has no server: a script and test data are refused in its own words, not
//! as a read-only connection.

use saveslot_conformance::block_on;
use saveslot_core::{ConnectionProfile, DdlSettings, EngineKind};
use saveslot_pg::{DriverRuntime, SessionHandle};
use saveslot_transfer::Control;
use saveslot_transfer::generate::generate;
use saveslot_transfer::script::{ScriptControl, ScriptOptions, run_script};

const WHY: &str = "Shop schema is a folder of DDL files, so nothing runs here.";

#[test]
fn a_ddl_folder_says_that_nothing_runs_there() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("a.sql");
    std::fs::write(&script, "SELECT 1;").unwrap();
    let settings = DdlSettings {
        path: dir.path().to_owned(),
        schema: None,
        read_first: Vec::new(),
    };
    let profile = ConnectionProfile::ddl_folder("Shop schema", EngineKind::Postgres, settings);
    let rt = DriverRuntime::new(1).unwrap();
    let session = block_on(SessionHandle::connect(&rt, &profile, None)).unwrap();

    let options = ScriptOptions {
        stop_on_error: true,
        single_transaction: false,
    };
    let ran = block_on(run_script(
        &session,
        &script,
        options,
        &ScriptControl::default(),
    ));
    let why = ran.expect_err("a script").to_string();
    assert!(why.contains(WHY), "{why}");

    let made = block_on(generate(&session, Vec::new(), &Control::default()));
    let why = made.expect_err("test data").to_string();
    assert!(why.contains(WHY), "{why}");
}
