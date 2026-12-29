//! Writes the part of the examples under `v0.10/` that SaveSlot itself writes; the files a user
//! writes by hand (`keymap.toml`, code style, inspections, live templates, extractors, themes)
//! are kept there as they are, and `export.toml` is the export of that config folder.
//! `upgrades.rs` and `saveslot-app/src/kept_files_tests.rs` open them all (ADR-107).
//!
//! It is not built with the crate, and the examples are not written again: they stand for what
//! people have on their computers. It says how they were made.
//!
//! ```bash
//! mkdir -p crates/saveslot-store/examples
//! cp crates/saveslot-store/tests/fixtures/write_v0_10.rs crates/saveslot-store/examples/
//! cargo run --locked -p saveslot-store --example write_v0_10 -- crates/saveslot-store/tests/fixtures/v0.10
//! ```

use std::collections::BTreeMap;
use std::path::PathBuf;

use saveslot_core::external_tool::{ExternalTool, ToolOutput};
use saveslot_core::run_config::{RunConfig, Script, SourceRef};
use saveslot_core::workspace::{Mapping, RelPath};
use saveslot_core::{
    AuthSource, ConnectionProfile, DdlSettings, EngineKind, EnvTag, FolderMeta, JournalMode,
    SetOption, SqliteOpenMode, SqliteSettings, TlsMode, Transport, TxMode, VirtualForeignKey,
    VirtualSchema,
};
use saveslot_store::{
    DiagramPosition, DiagramState, DiagramTable, Draft, DraftStore, FileHistory, FilterHistory,
    HistoryEntry, ParamStore, Rgb, RoutineVersions, SnapshotReason, SqlPart, Store, ThemeChoice,
    open_workspace,
};
use uuid::Uuid;

fn id(n: u32) -> Uuid {
    format!("6f1b0f9e-0000-4000-8000-{n:012}")
        .parse()
        .expect("a well-formed id")
}

fn profile(n: u32, name: &str, engine: EngineKind) -> ConnectionProfile {
    let mut p = ConnectionProfile::new(name);
    p.id = id(n);
    p.engine = engine;
    p.host = format!("{}.example", name.to_lowercase());
    p.port = 10_000 + n as u16;
    p.database = "shop".into();
    p.user = "app".into();
    p
}

fn settings(store: &Store) {
    let mut s = store.load_settings().settings;
    s.general.theme = ThemeChoice::System;
    s.general.light_theme = "Kept Light".into();
    s.general.dark_theme = "SaveSlot High Contrast Dark".into();
    s.general.pastel_hue = 120;
    s.general.ui_font_percent = 110;
    s.general.reduce_motion = true;
    s.general.regular_label_font = true;
    s.general.splash_screen = false;
    s.editor.font_family = "Menlo".into();
    s.editor.font_size = 15;
    s.editor.line_height_percent = 170;
    s.editor.ligatures = true;
    for (i, part) in SqlPart::ALL.into_iter().enumerate() {
        s.editor.colors.dark.insert(part, Rgb([200, 210, i as u8]));
        s.editor.colors.light.insert(part, Rgb([20, 30, i as u8]));
    }
    s.data.page_size = 250;
    s.data.max_result_rows = 2000;
    s.data.null_text = "(none)".into();
    s.data.timezone = "Europe/Berlin".into();
    s.data.fk_open_in_new_tab = true;
    s.map.tiles = true;
    s.map.tile_url = "https://tiles.example/{z}/{x}/{y}.png".into();
    s.map.tile_attribution = "Example".into();
    s.connections.max_sessions = 6;
    s.connections.statement_timeout_secs = 30;
    s.connections.idle_transaction_warning_minutes = 7;
    s.connections.schema_refresh_minutes = 10;
    s.history.max_entries = 5000;
    s.history.max_age_days = 90;
    s.history.snapshot_minutes = 10;
    s.history.snapshot_days = 60;
    s.history.snapshot_max_mb = 300;
    s.advanced.log_level = "warn".into();
    s.advanced.pg_tools_dir = "/opt/pg/bin".into();
    s.advanced.mysql_tools_dir = "/opt/mysql/bin".into();
    s.guard.insert("prod-ddl".into(), "allow".into());
    s.parameters.insert("sqlite-question-mark".into(), true);
    store.save_settings(&s).expect("settings are saved");
}

fn connections(store: &Store) {
    let mut shop = profile(1, "Shop", EngineKind::Postgres);
    shop.folder = Some("Prod/EU".into());
    shop.color = EnvTag::Prod;
    shop.read_only = true;
    shop.connect_timeout = 20;
    shop.auth_source = AuthSource::Command {
        program: "op".into(),
        args: vec!["read".into(), "op://vault/shop".into()],
    };
    shop.tls.mode = TlsMode::VerifyFull;
    shop.tls.ca_path = Some("/certs/ca.crt".into());
    shop.tls.client_cert = Some("/certs/client.crt".into());
    shop.tls.client_key = Some("/certs/client.key".into());
    shop.transport = Transport::Socks5 {
        host: "proxy.example".into(),
        port: 1080,
        user: Some("app".into()),
    };
    shop.session.startup_script = "SET search_path TO sales;".into();
    shop.session.extra_sets.push(SetOption {
        key: "work_mem".into(),
        value: "64MB".into(),
    });
    shop.options
        .insert("saveslot.timezone".into(), "UTC".into());

    let mut ledger = profile(2, "Ledger", EngineKind::Cockroach);
    ledger.color = EnvTag::Custom([1, 2, 3]);
    ledger.auth_source = AuthSource::EnvVar {
        name: "LEDGER_ACCESS".into(),
    };
    let mut blog = profile(3, "Blog", EngineKind::MySql);
    blog.auth_source = AuthSource::MyCnf;
    blog.transport = Transport::HttpConnect {
        host: "proxy.example".into(),
        port: 3128,
        user: None,
    };
    let mut wiki = profile(4, "Wiki", EngineKind::MariaDb);
    wiki.auth_source = AuthSource::AskEveryTime;
    let mut file = SqliteSettings::new("/data/notes.db");
    file.open_mode = SqliteOpenMode::ReadOnly;
    file.journal_mode = JournalMode::Wal;
    let mut notes = ConnectionProfile::sqlite("Notes", file);
    notes.id = id(5);
    let mut ddl = ConnectionProfile::ddl_folder(
        "Schema files",
        EngineKind::Postgres,
        DdlSettings {
            path: "/work/schema".into(),
            schema: Some("sales".into()),
            read_first: vec!["types.sql".into()],
        },
    );
    ddl.id = id(6);
    let folders = [FolderMeta {
        path: "Prod".into(),
        color: Some(EnvTag::Prod),
    }];
    store
        .save_connections(&[shop, ledger, blog, wiki, notes, ddl], &folders)
        .expect("connections are saved");
}

fn run_config(n: u32, script: Script, source: SourceRef) -> RunConfig {
    RunConfig {
        id: id(n),
        name: "Monthly report".into(),
        script,
        source,
        workspace: None,
        database: Some("shop".into()),
        schema: Some("sales".into()),
        transactions: Some(TxMode::Manual),
        stop_on_error: true,
        values: BTreeMap::from([
            ("month".into(), Some("2026-01".into())),
            ("region".into(), None),
        ]),
    }
}

fn keys() -> VirtualSchema {
    VirtualSchema {
        foreign_keys: vec![VirtualForeignKey {
            database: "shop".into(),
            schema: "sales".into(),
            table: "orders".into(),
            columns: vec!["customer".into()],
            ref_schema: "sales".into(),
            ref_table: "customers".into(),
            ref_columns: vec!["id".into()],
        }],
        columns: Vec::new(),
    }
}

fn workspace(root: PathBuf) {
    let mut open = open_workspace(&root).expect("the folder is there");
    let mut team = profile(7, "Team", EngineKind::Postgres);
    team.color = EnvTag::Staging;
    let mut ddl = ConnectionProfile::ddl_folder(
        "Team schema",
        EngineKind::MySql,
        DdlSettings {
            path: "schema".into(),
            schema: None,
            read_first: Vec::new(),
        },
    );
    ddl.id = id(8);
    open.doc.set_source(&team);
    open.doc.set_source(&ddl);
    let path = |p: &str| RelPath::new(p).expect("inside");
    open.doc.set_mapping(
        &path("reports"),
        Some(Mapping {
            source: Some(id(7)),
            database: Some("shop".into()),
            schema: Some("sales".into()),
        }),
    );
    open.save().expect("the workspace is saved");
    open.save_virtual(id(7), &keys()).expect("keys are saved");
    let shared = run_config(
        9,
        Script::Inside(path("reports/monthly.sql")),
        SourceRef::Workspace(id(7)),
    );
    open.change_run_configs(|doc| doc.set(&shared))
        .expect("shared run configurations are saved");
}

fn database(store: &Store) {
    let (db, note) = store.open_db();
    assert_eq!(note, None);
    let shop = id(1).to_string();
    store
        .history(db.clone(), 1000)
        .append(HistoryEntry {
            ts: 1_700_000_000,
            profile_id: shop.clone(),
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
            profile_id: shop.clone(),
            slot: 1,
            database: "shop".into(),
            title: "Console 1".into(),
            text: "SELECT 'draft';".into(),
            caret: 7,
        })
        .expect("the draft is saved");
    ParamStore::new(db.clone())
        .remember(&shop, 1, "month", Some("2026-01"))
        .expect("the value is saved");
    FilterHistory::new(db.clone())
        .remember("shop/sales.orders", "total > 10")
        .expect("the filter is saved");
    RoutineVersions::new(db.clone())
        .add("shop/sales.total()", "CREATE FUNCTION total()")
        .expect("the version is saved");
    FileHistory::new(db.clone())
        .add(
            "file:/work/a.sql",
            "SELECT 1;",
            SnapshotReason::Manual,
            Some("Before the change"),
        )
        .expect("the snapshot is saved");
    // Everything in the one file, nothing left in its write-ahead log.
    db.with(|c| c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())))
        .expect("the log is written back");
}

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("the output folder"));
    let store = Store::new(out.join("config"), out.join("data"));
    settings(&store);
    connections(&store);
    let tools = [
        ExternalTool {
            name: "Format".into(),
            program: "pg_format".into(),
            arguments: vec!["$FILE".into(), "--host=$DATASOURCE_HOST".into()],
            folder: "$FILE_DIR".into(),
            output: ToolOutput::Console,
        },
        ExternalTool {
            name: "Lint".into(),
            program: "/usr/bin/lint".into(),
            ..ExternalTool::default()
        },
    ];
    store
        .change_tools(|doc| tools.iter().for_each(|t| doc.set(None, t)))
        .expect("tools are saved");
    let own = run_config(
        10,
        Script::File("/work/monthly.sql".into()),
        SourceRef::Computer(id(1)),
    );
    store
        .change_run_configs(|doc| doc.set(&own))
        .expect("run configurations are saved");
    store.save_virtual(id(1), &keys()).expect("keys are saved");
    let orders = DiagramTable {
        schema: "sales".into(),
        name: "orders".into(),
    };
    let diagram = DiagramState {
        detail: "keys".into(),
        depth: Some(2),
        added: vec![orders.clone()],
        removed: Vec::new(),
        positions: vec![DiagramPosition {
            schema: "sales".into(),
            name: "orders".into(),
            x: 10.0,
            y: 20.0,
        }],
    };
    store
        .save_diagram(id(1), "shop/sales", &diagram)
        .expect("the diagram is saved");
    database(&store);
    workspace(out.join("workspace"));
}
