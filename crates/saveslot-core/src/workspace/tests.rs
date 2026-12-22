use super::*;
use crate::profile::TlsMode;

const ID: &str = "6f2c1a10-0000-4000-8000-000000000001";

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
    let doc = WorkspaceDoc::parse(&source("").replace("format = 1", "format = 2")).unwrap();
    assert!(doc.is_newer());
    assert_eq!(doc.sources().0.len(), 1);
    assert!(!WorkspaceDoc::parse(&source("")).unwrap().is_newer());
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
