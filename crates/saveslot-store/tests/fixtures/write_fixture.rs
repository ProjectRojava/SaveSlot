//! Writes the fixtures under `releases/`, which `tests/upgrades.rs` opens. It is not built with
//! the crate: it was run inside a checkout of each release, so that the files are what that
//! release really wrote. For a new release `vX.Y.Z`:
//!
//! ```bash
//! git worktree add <folder> refs/tags/vX.Y.Z
//! mkdir -p <folder>/crates/saveslot-store/examples
//! cp crates/saveslot-store/tests/fixtures/write_fixture.rs <folder>/crates/saveslot-store/examples/
//! cd <folder> && cargo run --locked -p saveslot-store --example write_fixture -- \
//!     <repository>/crates/saveslot-store/tests/fixtures/releases/X.Y.Z
//! ```

use saveslot_core::ConnectionProfile;
use saveslot_store::{Draft, DraftStore, HistoryEntry, Store};

fn main() {
    let out = std::path::PathBuf::from(std::env::args().nth(1).expect("the output folder"));
    let store = Store::new(out.join("config"), out.join("data"));

    let mut settings = store.load_settings().settings;
    settings.data.page_size = 250;
    settings.data.null_text = "(none)".into();
    settings.data.timezone = "Europe/Berlin".into();
    store.save_settings(&settings).expect("settings are saved");

    let mut profile = ConnectionProfile::new("Shop");
    profile.id = "6f1b0f9e-0000-4000-8000-000000000001"
        .parse()
        .expect("a well-formed id");
    profile.host = "db.example".into();
    profile.port = 5433;
    profile.database = "shop".into();
    profile.user = "app".into();
    profile.folder = Some("Prod/EU".into());
    let id = profile.id.to_string();
    store
        .save_connections(&[profile], &[])
        .expect("connections are saved");

    let (db, note) = store.open_db();
    assert_eq!(note, None);
    store
        .history(db.clone(), 1000)
        .append(HistoryEntry {
            ts: 1_700_000_000,
            profile_id: id.clone(),
            database: "shop".into(),
            sql: "SELECT * FROM orders".into(),
            duration_ms: 12,
            outcome: "ok".into(),
            rows: Some(3),
            truncated: false,
        })
        .expect("history is saved");
    DraftStore::new(db.clone())
        .save(&Draft {
            profile_id: id,
            slot: 1,
            database: "shop".into(),
            title: "Console 1".into(),
            text: "SELECT 'draft';".into(),
            caret: 7,
        })
        .expect("the draft is saved");
    // Everything in the one file, nothing left in its write-ahead log.
    db.with(|c| c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())))
        .expect("the log is written back");
}
