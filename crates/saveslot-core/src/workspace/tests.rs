use super::*;
use crate::profile::{DdlSettings, EnvTag, TlsMode};

const ID: &str = "6f2c1a10-0000-4000-8000-000000000001";
const OTHER: &str = "6f2c1a10-0000-4000-8000-000000000002";

fn source(extra: &str) -> String {
    format!(
        "format = 1\nid = \"{ID}\"\n\n[[data_source]]\nid = \"{ID}\"\nname = \"Shop\"\nhost = \"db\"\n\
         port = 5432\ndatabase = \"app\"\nuser = \"app\"\nauth = \"password\"\n{extra}"
    )
}

#[test]
fn a_workspace_round_trips_and_keeps_keys_it_does_not_know() {
    let text = source(
        "shiny = true\n\n[data_source.tls]\nmode = \"require\"\nfuture = 3\n\n[later]\nx = 1\n",
    );
    let mut doc = WorkspaceDoc::parse(&text).unwrap();
    let (mut sources, warnings) = doc.sources();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(sources[0].name, "Shop");
    assert_eq!(sources[0].tls.mode, TlsMode::Require);
    assert_eq!(doc.to_text(), text, "reading changes nothing");

    sources[0].name = "Store".into();
    sources[0].folder = Some("Eu".into());
    doc.set_source(&sources[0]);
    sources[0].folder = None;
    doc.set_source(&sources[0]);
    let written = doc.to_text();
    for kept in ["shiny = true", "future = 3", "[later]", "name = \"Store\""] {
        assert!(written.contains(kept), "{kept} missing from:\n{written}");
    }
    assert!(!written.contains("folder"), "{written}");
    assert_eq!(WorkspaceDoc::parse(&written).unwrap().sources().0, sources);

    doc.remove_source(sources[0].id);
    assert!(doc.sources().0.is_empty());
}

#[test]
fn a_new_workspace_takes_sources_and_mappings() {
    let id = Uuid::parse_str(ID).unwrap();
    let mut doc = WorkspaceDoc::new(id);
    let (sources, _) = WorkspaceDoc::parse(&source("")).unwrap().sources();
    doc.set_source(&sources[0]);
    let path = RelPath::new("reports/a.sql").unwrap();
    let mapping = Mapping {
        source: Some(id),
        database: Some("app".into()),
        schema: None,
    };
    doc.set_mapping(&path, Some(mapping.clone()));
    let back = WorkspaceDoc::parse(&doc.to_text()).unwrap();
    assert_eq!(back.id(), id);
    assert_eq!(back.sources().0, sources);
    assert_eq!(back.mappings().get(&path), Some(&mapping));
    doc.set_mapping(&path, None);
    assert!(doc.mappings().is_empty());
}

#[test]
fn a_newer_format_is_read_and_marked_newer() {
    let doc = WorkspaceDoc::parse(&source("").replace("format = 1", "format = 3")).unwrap();
    assert!(doc.is_newer());
    assert_eq!(doc.sources().0.len(), 1);
    assert!(!WorkspaceDoc::parse(&source("")).unwrap().is_newer());
}

/// What a later SaveSlot may write: another kind of database, in a format this one knows or not.
#[test]
fn a_data_source_of_an_unknown_kind_is_left_out_by_name() {
    for format in ["format = 1", "format = 9"] {
        let text = source(&format!(
            "\n[[data_source]]\nid = \"{OTHER}\"\nname = \"Ledger\"\nengine = \"abacus\"\n\
             beads = 10\n\n[data_source.abacus]\nrows = 3\n\n[mapping]\n\"old.sql\" = {{ source = \"{OTHER}\" }}\n"
        ))
        .replace("format = 1", format);
        let mut doc = WorkspaceDoc::parse(&text).unwrap();
        let (mut sources, warnings) = doc.sources();
        let names: Vec<_> = sources.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Shop"], "{format}");
        assert_eq!(
            warnings,
            [
                "Ledger: left out, because this SaveSlot does not know the database type \"abacus\". \
                 A newer SaveSlot may."
            ],
            "{format}"
        );
        // Changing another data source keeps every word of it.
        sources[0].host = "elsewhere".into();
        doc.set_source(&sources[0]);
        let after = doc.to_text();
        let ledger = &text[text.rfind("[[data_source]]").unwrap()..];
        assert!(after.ends_with(ledger), "{after}");
    }
}

#[test]
fn a_data_source_that_cannot_be_read_is_named() {
    let doc = WorkspaceDoc::parse(&source("").replace("port = 5432", "port = \"x\"")).unwrap();
    let (sources, warnings) = doc.sources();
    assert!(sources.is_empty());
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].starts_with("Shop: left out, because it cannot be read: "),
        "{warnings:?}"
    );
}

#[test]
fn a_broken_file_reports_its_line() {
    let e = WorkspaceDoc::parse("format = 1\n<<<<<<< HEAD\nid = 1\n").unwrap_err();
    assert_eq!(e.line, Some(2), "{e}");
    assert!(WorkspaceDoc::parse("format = 1\n").is_err(), "no id");
}

#[test]
fn a_mapping_path_may_not_leave_the_folder() {
    for bad in ["..", "/etc", "C:\\x", "a/../../b", "a/.."] {
        assert_eq!(RelPath::new(bad), None, "{bad}");
    }
    assert_eq!(RelPath::new("a\\b.sql").unwrap().as_str(), "a/b.sql");
    assert_eq!(RelPath::new(".").unwrap(), RelPath::root());
}

#[test]
fn a_mapping_is_inherited_field_by_field() {
    let id = Uuid::parse_str(ID).unwrap();
    let p = |s| RelPath::new(s).unwrap();
    let all = BTreeMap::from([
        (
            RelPath::root(),
            Mapping {
                source: Some(id),
                database: Some("postgres".into()),
                schema: None,
            },
        ),
        (
            p("sql"),
            Mapping {
                database: Some("app".into()),
                ..Mapping::default()
            },
        ),
        (
            p("sql/a.sql"),
            Mapping {
                schema: Some("audit".into()),
                ..Mapping::default()
            },
        ),
    ]);
    let got = resolve_mapping(&all, &p("sql/a.sql"));
    assert_eq!(got.source, Some(id));
    assert_eq!(got.database.as_deref(), Some("app"));
    assert_eq!(got.schema.as_deref(), Some("audit"));
    assert_eq!(resolve_mapping(&all, &p("sql/b.sql")).schema, None);
    assert_eq!(
        resolve_mapping(&all, &p("x.sql")).database.as_deref(),
        Some("postgres")
    );
}

#[test]
fn a_data_source_loses_what_a_committed_file_may_not_say() {
    for kind in ["pg-pass", "my-cnf", "env-var", "command"] {
        let extra = match kind {
            "env-var" => "[data_source.auth_source]\nkind = \"env-var\"\nname = \"PGPASSWORD\"\n",
            "command" => {
                "[data_source.auth_source]\nkind = \"command\"\nprogram = \"sh\"\nargs = []\n"
            }
            "pg-pass" => "[data_source.auth_source]\nkind = \"pg-pass\"\n",
            _ => "[data_source.auth_source]\nkind = \"my-cnf\"\n",
        };
        let (sources, warnings) = WorkspaceDoc::parse(&source(extra)).unwrap().sources();
        assert_eq!(sources.len(), 1, "{kind}: {warnings:?}");
        assert_eq!(sources[0].auth_source, AuthSource::Keychain, "{kind}");
        assert!(warnings[0].starts_with("Shop: "), "{warnings:?}");
    }
    let extra = "[data_source.session]\nstartup_script = \"drop table x\"\n\
        extra_sets = [{ key = \"role\", value = \"admin\" }]\n\n\
        [data_source.tls]\nmode = \"require\"\nclient_cert = \"/home/u/c.crt\"\n\
        client_key = \"/home/u/c.key\"\n\n\
        [data_source.options]\noptions = \"-c role=admin\"\n";
    let (sources, warnings) = WorkspaceDoc::parse(&source(extra)).unwrap().sources();
    let p = &sources[0];
    assert!(p.session.startup_script.is_empty() && p.session.extra_sets.is_empty());
    assert!(p.tls.client_cert.is_none() && p.tls.client_key.is_none());
    assert!(p.options.is_empty());
    assert_eq!(warnings.len(), 4, "{warnings:?}");

    let routed = "[data_source.options]\noptions = \"--cluster=tiny-1\"\n";
    let (sources, warnings) = WorkspaceDoc::parse(&source(routed)).unwrap().sources();
    assert!(warnings.is_empty() && sources[0].options.len() == 1);
}

#[test]
fn the_stored_password_is_bound_to_the_target() {
    let workspace = Uuid::parse_str(ID).unwrap();
    let base = WorkspaceDoc::parse(&source(""))
        .unwrap()
        .sources()
        .0
        .remove(0);
    let key = secret_key(workspace, &base);
    let changes: [fn(&mut ConnectionProfile); 9] = [
        |p| p.tls.ca_path = Some("/tmp/ca.pem".into()),
        |p| p.engine = crate::EngineKind::MySql,
        |p| p.host = "evil".into(),
        |p| p.port = 1,
        |p| p.database = "other".into(),
        |p| p.user = "root".into(),
        |p| {
            p.transport = Transport::Socks5 {
                host: "evil".into(),
                port: 1,
                user: None,
            }
        },
        |p| p.tls.mode = TlsMode::Disable,
        |p| {
            p.options.insert("options".into(), "--cluster=other".into());
        },
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let mut p = base.clone();
        change(&mut p);
        assert_ne!(secret_key(workspace, &p), key, "change {i}");
    }
    let mut renamed = base.clone();
    renamed.name = "Other".into();
    assert_eq!(secret_key(workspace, &renamed), key);
    assert_ne!(secret_key(Uuid::nil(), &base), key);
}

#[test]
fn a_secret_left_in_a_data_source_is_reported_on_reading() {
    let text = source("note = \"postgres://u:pw@h/db\"\n");
    let (sources, warnings) = WorkspaceDoc::parse(&text).unwrap().sources();
    assert_eq!(sources.len(), 1);
    assert!(warnings[0].contains("note"), "{warnings:?}");
    assert!(
        !warnings[0].contains("pw@"),
        "the value is not repeated: {warnings:?}"
    );
}

#[test]
fn a_mapping_source_that_is_not_an_id_is_still_a_source() {
    let doc = WorkspaceDoc::parse(
        "format = 1\nid = \"5b0a3c2e-0000-4000-8000-000000000001\"\n[mapping.\"a.sql\"]\nsource = \"prod\"\n",
    )
    .unwrap();
    assert!(doc.mappings().values().any(|m| m.source.is_some()));
}

fn fixed_source(engine: crate::EngineKind) -> ConnectionProfile {
    let mut p = ConnectionProfile::new("Shop");
    p.id = Uuid::parse_str(ID).unwrap();
    p.engine = engine;
    p.host = "db".into();
    p.database = "app".into();
    p.user = "app".into();
    p
}

#[test]
fn the_key_of_an_existing_data_source_does_not_change() {
    let workspace = Uuid::parse_str("5b0a3c2e-0000-4000-8000-000000000001").unwrap();
    let pg = fixed_source(crate::EngineKind::Postgres);
    let mut sqlite =
        ConnectionProfile::sqlite("Shop", crate::profile::SqliteSettings::new("db/app.sqlite"));
    sqlite.id = pg.id;
    let keys = [&pg, &sqlite].map(|p| secret_key(workspace, p).to_string());
    assert_eq!(
        keys,
        [
            "c8a39530-d908-5b9e-8a8c-c45be4dcb2e0",
            "e1538735-79fe-5062-ac25-da6ce9bd9ddb"
        ]
    );
}

#[test]
fn a_duckdb_data_source_keeps_its_relative_path_and_has_a_key_of_its_own() {
    let workspace = Uuid::parse_str("5b0a3c2e-0000-4000-8000-000000000001").unwrap();
    let file = |path: &str| {
        let mut p = ConnectionProfile::duckdb("Shop", crate::DuckDbSettings::new(path));
        p.id = Uuid::parse_str(ID).unwrap();
        p
    };
    let p = file("db/shop.duckdb");
    let (_, read) = {
        let text = toml::to_string(&crate::SavedProfile(&p)).unwrap();
        (text.clone(), read_entry(text.parse().unwrap()).unwrap())
    };
    assert_eq!(
        read.file_path(),
        Some(std::path::Path::new("db/shop.duckdb"))
    );
    let mut other = file("db/other.duckdb");
    other.database = p.database.clone();
    assert_ne!(secret_key(workspace, &p), secret_key(workspace, &other));
}

fn ddl_source(path: &str) -> ConnectionProfile {
    let mut p = ConnectionProfile::ddl_folder(
        "Shop schema",
        crate::EngineKind::Postgres,
        DdlSettings {
            path: path.into(),
            schema: None,
            read_first: Vec::new(),
        },
    );
    p.id = Uuid::parse_str(ID).unwrap();
    p
}

const HEAD: &str = "format = 1\nid = \"5b0a3c2e-0000-4000-8000-000000000001\"\n";

#[test]
fn a_ddl_folders_key_follows_its_folder() {
    let workspace = Uuid::parse_str(ID).unwrap();
    let key = secret_key(workspace, &ddl_source("db"));
    assert_ne!(secret_key(workspace, &ddl_source("other")), key);
    let mut renamed = ddl_source("db");
    renamed.name = "Other".into();
    assert_eq!(secret_key(workspace, &renamed), key);
}

#[test]
fn the_format_rises_only_with_a_ddl_folder() {
    let mut doc = WorkspaceDoc::new(Uuid::parse_str(ID).unwrap());
    doc.set_source(&fixed_source(crate::EngineKind::Postgres));
    assert!(
        doc.to_text().starts_with("format = 1\n"),
        "{}",
        doc.to_text()
    );
    doc.set_source(&ddl_source("db"));
    assert!(
        doc.to_text().starts_with("format = 2\n"),
        "{}",
        doc.to_text()
    );
    assert!(!doc.is_newer());
    doc.remove_source(Uuid::parse_str(ID).unwrap());
    assert!(
        doc.to_text().starts_with("format = 2\n"),
        "{}",
        doc.to_text()
    );
    let three = doc.to_text().replace("format = 2", "format = 3");
    assert!(WorkspaceDoc::parse(&three).unwrap().is_newer());
    let read = WorkspaceDoc::parse(&source("")).unwrap();
    let _ = read.sources();
    assert_eq!(read.to_text(), source(""));
}

#[test]
fn a_saved_ddl_folder_holds_only_what_a_folder_has() {
    let mut doc = WorkspaceDoc::parse(HEAD).unwrap();
    doc.set_source(&ddl_source("db"));
    assert_eq!(
        doc.to_text(),
        format!(
            "format = 2\nid = \"5b0a3c2e-0000-4000-8000-000000000001\"\n\n[[data_source]]\n\
             id = \"{ID}\"\nname = \"Shop schema\"\nengine = \"postgres\"\n\
             database = \"Shop schema\"\n\n[data_source.ddl]\npath = \"db\"\n"
        )
    );
    assert_eq!(
        WorkspaceDoc::parse(&doc.to_text()).unwrap().sources(),
        (vec![ddl_source("db")], Vec::new())
    );
}

#[test]
fn a_server_and_a_sqlite_data_source_are_written_as_before() {
    let mut sqlite =
        ConnectionProfile::sqlite("Shop", crate::profile::SqliteSettings::new("db/app.sqlite"));
    sqlite.id = Uuid::parse_str(ID).unwrap();
    for p in [fixed_source(crate::EngineKind::Postgres), sqlite] {
        let mut doc = WorkspaceDoc::parse(HEAD).unwrap();
        doc.set_source(&p);
        let as_before = format!("{HEAD}\n[[data_source]]\n");
        let text = doc.to_text();
        assert!(text.starts_with(&as_before), "{text}");
        let written: toml::Table = toml::from_str(&text).unwrap();
        assert_eq!(
            written["data_source"][0],
            toml::Value::Table(toml::Table::try_from(&p).unwrap())
        );
    }
}

#[test]
fn a_ddl_folder_with_only_the_keys_of_the_design_loads() {
    let text = format!(
        "{HEAD}\n[[data_source]]\nid = \"{ID}\"\nname = \"Shop schema\"\n\
         engine = \"postgres\"\n[data_source.ddl]\npath = \"db\"\n"
    );
    assert_eq!(
        WorkspaceDoc::parse(&text).unwrap().sources(),
        (vec![ddl_source("db")], Vec::new())
    );
    // Only a folder may leave the server's keys out.
    let server = format!("{HEAD}\n[[data_source]]\nid = \"{ID}\"\nname = \"Shop\"\n");
    let (sources, warnings) = WorkspaceDoc::parse(&server).unwrap().sources();
    assert!(sources.is_empty());
    assert!(warnings[0].contains("missing field `host`"), "{warnings:?}");
}

#[test]
fn a_committed_ddl_folder_stays_inside_the_workspace() {
    let sources = |p: ConnectionProfile| {
        let mut doc = WorkspaceDoc::new(Uuid::nil());
        doc.set_source(&p);
        doc.sources()
    };
    let mut escaping = ddl_source("db");
    escaping.ddl.as_mut().unwrap().read_first = vec!["../a.sql".into()];
    for p in [
        ddl_source("/etc"),
        ddl_source("../x"),
        ddl_source("C:\\x"),
        escaping,
    ] {
        let (kept, warnings) = sources(p);
        assert!(kept.is_empty(), "{kept:?}");
        assert!(
            warnings[0].contains("Shop schema") && warnings[0].contains("outside the workspace"),
            "{warnings:?}"
        );
    }
    for (path, read_as) in [("db", "db"), (".", "."), ("./db/", "db"), ("", ".")] {
        let (kept, warnings) = sources(ddl_source(path));
        assert!(warnings.is_empty(), "{path}: {warnings:?}");
        assert_eq!(kept[0].ddl.as_ref().unwrap().path.to_str(), Some(read_as));
    }
}

fn numbered(n: u128, mut p: ConnectionProfile) -> ConnectionProfile {
    p.id = Uuid::from_u128(n);
    p.name = format!("Source {n}");
    p
}

fn server(n: u128) -> ConnectionProfile {
    numbered(n, fixed_source(crate::EngineKind::Postgres))
}

fn coloured(mut p: ConnectionProfile, color: EnvTag) -> ConnectionProfile {
    p.color = color;
    p
}

fn read_back(doc: &WorkspaceDoc) -> Vec<ConnectionProfile> {
    let text = doc.to_text();
    let back = WorkspaceDoc::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let (sources, warnings) = back.sources();
    assert!(warnings.is_empty(), "{warnings:?}\n{text}");
    sources
}

/// Saves them one after another, both into the document being edited and into one opened again
/// before each.
fn assert_saves(sources: &[ConnectionProfile]) {
    for reopen in [false, true] {
        let mut doc = WorkspaceDoc::new(Uuid::nil());
        for p in sources {
            if reopen {
                doc = WorkspaceDoc::parse(&doc.to_text()).unwrap();
            }
            doc.set_source(p);
        }
        assert_eq!(
            read_back(&doc),
            sources,
            "reopen {reopen}:\n{}",
            doc.to_text()
        );
    }
}

#[test]
fn a_second_server_data_source_keeps_both() {
    assert_saves(&[server(1), server(2)]);
}

#[test]
fn a_folder_added_after_a_server_keeps_both() {
    assert_saves(&[server(1), numbered(2, ddl_source("db"))]);
}

#[test]
fn a_coloured_folder_added_after_a_coloured_server_keeps_both() {
    assert_saves(&[
        coloured(server(1), EnvTag::Dev),
        coloured(numbered(2, ddl_source("db")), EnvTag::Prod),
    ]);
}

#[test]
fn a_coloured_folder_does_not_give_its_colour_to_the_folder_before() {
    assert_saves(&[
        numbered(1, ddl_source("a")),
        coloured(numbered(2, ddl_source("b")), EnvTag::Prod),
    ]);
}

#[test]
fn turning_the_middle_data_source_into_a_folder_leaves_the_others() {
    let mut doc = WorkspaceDoc::new(Uuid::nil());
    let mut sources = vec![server(1), server(2), server(3)];
    for p in &sources {
        doc.set_source(p);
    }
    sources[1] = numbered(2, ddl_source("db"));
    doc.set_source(&sources[1]);
    assert_eq!(read_back(&doc), sources, "{}", doc.to_text());
}

#[test]
fn adding_a_data_source_leaves_a_hand_written_one_as_it_was() {
    // Its own order, with a sub-table of the first key written after another table.
    let text = format!(
        "format = 1\nid = \"{ID}\"\n\n# Ours.\n[[data_source]]\nname = \"Shop\" # the shop\n\
         id = \"{ID}\"\nhost = \"db\"\nport = 5432\nuser = \"app\"\ndatabase = \"app\"\n\n\
         [data_source.later]\nx = 1\n\n[data_source.tls]\nmode = \"require\"\n\n\
         [data_source.later.more]\ny = 2\n"
    );
    let mut doc = WorkspaceDoc::parse(&text).unwrap();
    let (mut sources, _) = doc.sources();
    sources.push(coloured(server(2), EnvTag::Prod));
    doc.set_source(&sources[1]);
    let written = doc.to_text();
    assert!(written.starts_with(&text), "{written}");
    assert_eq!(read_back(&doc), sources, "{written}");
}

#[test]
fn read_first_is_written_with_forward_slashes() {
    let mut p = ddl_source("db");
    p.ddl.as_mut().unwrap().read_first = vec!["types\\a.sql".into(), "tables\\".into()];
    let mut doc = WorkspaceDoc::new(Uuid::nil());
    doc.set_source(&p);
    let written = doc.to_text();
    assert!(
        written.contains("read_first = [\"types/a.sql\", \"tables/\"]"),
        "{written}"
    );
    // Typed into the file by hand.
    let edited = written.replace("\"types/a.sql\"", "'types\\a.sql'");
    let (sources, warnings) = WorkspaceDoc::parse(&edited).unwrap().sources();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(
        sources[0].ddl.as_ref().unwrap().read_first,
        ["types/a.sql", "tables/"]
    );
}
