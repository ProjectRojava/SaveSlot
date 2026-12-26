//! Files as each tagged release wrote them (`fixtures/write_fixture.rs`) open in this version with
//! nothing lost. 0.1 and 0.2 have no tag; the database format before 0.3 is covered by the
//! migration tests in `db.rs`.

use std::fs;
use std::path::Path;

use saveslot_core::ConnectionProfile;
use saveslot_core::keymap::{Catalogue, KeymapFile, Os};
use saveslot_store::{Draft, DraftStore, HistoryEntry, HistoryQuery, LocalDb, Store};

const RELEASES: [&str; 7] = [
    "0.3.0", "0.4.0", "0.5.0", "0.6.0", "0.7.0", "0.8.0", "0.9.0",
];
const PROFILE: &str = "6f1b0f9e-0000-4000-8000-000000000001";

static NO_COMMANDS: Catalogue = Catalogue {
    commands: &[],
    aliases: &[],
    meant: &[],
};

/// A store on a copy of what `release` wrote.
fn copy_of(release: &str) -> (tempfile::TempDir, Store) {
    let from = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/releases")
        .join(release);
    let dir = tempfile::tempdir().unwrap();
    for file in [
        "config/settings.toml",
        "config/connections.toml",
        "data/saveslot.db",
    ] {
        let to = dir.path().join(file);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(from.join(file), to).unwrap_or_else(|e| panic!("{release}/{file}: {e}"));
    }
    let store = Store::new(dir.path().join("config"), dir.path().join("data"));
    (dir, store)
}

fn names(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn files_of_every_release_open_with_nothing_lost() {
    let current = LocalDb::open_in_memory().schema_version();
    for release in RELEASES {
        let (_dir, store) = copy_of(release);

        // In the order of `main`. The themes are left out: 0.8 changed the default (ADR-081).
        let loaded = store.load_settings();
        assert_eq!(loaded.notice, None, "{release}");
        let data = &loaded.settings.data;
        assert_eq!(
            (
                data.page_size,
                data.null_text.as_str(),
                data.timezone.as_str()
            ),
            (250, "(none)", "Europe/Berlin"),
            "{release}"
        );

        assert!(loaded.settings.keybindings.is_empty(), "{release}");
        let keymap = store.load_keymap(Os::current(), &NO_COMMANDS);
        assert_eq!((keymap.file, keymap.notice), (KeymapFile::default(), None));

        let (db, note) = store.open_db();
        assert_eq!(note, None, "{release}");
        assert_eq!(db.schema_version(), current, "{release}");
        // Found through the search index, which has to survive too.
        let query = HistoryQuery {
            text: "orders".into(),
            ..HistoryQuery::default()
        };
        assert_eq!(
            store.history(db.clone(), 1000).find(&query),
            [HistoryEntry {
                ts: 1_700_000_000,
                profile_id: PROFILE.into(),
                database: "shop".into(),
                sql: "SELECT * FROM orders".into(),
                duration_ms: 12,
                outcome: "ok".into(),
                rows: Some(3),
                truncated: false,
            }],
            "{release}"
        );
        assert_eq!(
            DraftStore::new(db).load(PROFILE).unwrap(),
            [Draft {
                profile_id: PROFILE.into(),
                slot: 1,
                database: "shop".into(),
                title: "Console 1".into(),
                text: "SELECT 'draft';".into(),
                caret: 7,
            }],
            "{release}"
        );

        let loaded = store.load_connections();
        assert_eq!(loaded.notice, None, "{release}");
        let mut shop = ConnectionProfile::new("Shop");
        shop.id = PROFILE.parse().unwrap();
        shop.host = "db.example".into();
        shop.port = 5433;
        shop.database = "shop".into();
        shop.user = "app".into();
        shop.folder = Some("Prod/EU".into());
        assert_eq!(loaded.profiles, [shop], "{release}");

        for name in names(&store.config_dir)
            .into_iter()
            .chain(names(&store.data_dir))
        {
            assert!(
                !name.contains(".corrupt-"),
                "{release}: {name} was set aside"
            );
        }
    }
}
