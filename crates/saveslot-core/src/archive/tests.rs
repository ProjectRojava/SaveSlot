use proptest::prelude::*;

use super::*;
use crate::external_tool::ToolOutput;
use crate::{
    AuthSource, DdlSettings, EngineKind, EnvTag, OPT_MYSQL_ALLOW_RSA_EXCHANGE, SetOption,
    SqliteSettings, Transport,
};

fn file(path: &str) -> ConfigFile {
    ConfigFile::parse(path).unwrap()
}

/// Texts that are hard to write down.
fn any_text() -> impl Strategy<Value = String> {
    let parts = prop::collection::vec(
        prop_oneof![
            Just("'''".to_string()),
            Just("\"\"\"".to_string()),
            Just("\r\n".to_string()),
            Just("\n".to_string()),
            Just("\r".to_string()),
            Just("\u{7f}\u{0}\u{1b}".to_string()),
            Just("🦀 \\ é".to_string()),
            Just("[[connection]]".to_string()),
            any::<String>(),
        ],
        0..6,
    );
    parts.prop_map(|p| p.concat())
}

prop_compose! {
    fn any_connection()(
        name in any_text(), script in any_text(), user in any_text(), port in any::<u16>(),
        kind in 0..4, folder in prop::option::of("[a-z]{1,5}(/[a-z]{1,5})?"),
        value in any_text(), seconds in any::<u32>(),
    ) -> ConnectionProfile {
        let mut p = match kind {
            0 => ConnectionProfile::sqlite(name, SqliteSettings::new("/tmp/ä b.db")),
            1 => {
                let settings = DdlSettings { path: "/ddl".into(), schema: None, read_first: vec!["a/b.sql".into()] };
                let mut p = ConnectionProfile::ddl_folder(name, EngineKind::MySql, settings);
                p.folder = folder;
                return p;
            }
            _ => ConnectionProfile::new(name),
        };
        p.folder = folder;
        p.port = port;
        p.user = user;
        p.color = EnvTag::Custom([1, 2, 3]);
        p.session.startup_script = script;
        p.session.extra_sets.push(SetOption { key: "a.b".into(), value });
        p.connect_timeout = seconds.into();
        if kind == 3 {
            p.auth_source = AuthSource::EnvVar { name: "X".into() };
            p.transport = Transport::Socks5 { host: "h".into(), port: 1, user: None };
            p.tls.ca_path = Some("/ca".into());
            p.expected_flavor = Some(crate::ServerFlavor::Cockroach);
            p.options.insert("options".into(), "--cluster=x".into());
        }
        p
    }
}

prop_compose! {
    fn any_archive()(
        texts in prop::collection::vec(any_text(), 5),
        arguments in prop::collection::vec("[^$\\x00\r\n]{0,9}", 0..4),
        number in any::<i32>(),
        connections in prop::collection::vec(any_connection(), 0..4),
    ) -> Archive {
        let mut a = Archive { made_by: "0.10.0".into(), connections, ..Archive::default() };
        a.settings.insert("data.null_text".into(), texts[0].clone().into());
        a.settings.insert("data.page_size".into(), i64::from(number).into());
        a.settings.insert("guard.prod-ddl".into(), "block".into());
        a.settings.insert("editor.colors.dark.string".into(), "#010203".into());
        a.settings.insert("editor.ligatures".into(), true.into());
        for (path, text) in ["keymap.toml", "templates/a.toml", "extractors/Ä b.jinja", "themes/x.y.json"].iter().zip(&texts[1..]) {
            a.files.insert(file(path), text.clone());
        }
        a.tools.push(ExternalTool {
            name: "Lint".into(), program: "/bin/x".into(), arguments,
            folder: "$FILE_DIR".into(), output: ToolOutput::Console,
        });
        a.folders.push(FolderMeta { path: "a/b".into(), color: Some(EnvTag::Prod) });
        a
    }
}

proptest! {
    #[test]
    fn an_archive_round_trips(mut archive in any_archive()) {
        // One that looks like a password is not let in, which is another test.
        archive.tools.retain(|t| t.check(&[]).is_ok());
        let text = archive.to_text();
        let (back, notes) = read(&text).unwrap();
        prop_assert_eq!(notes, Vec::<String>::new());
        prop_assert_eq!(&back, &archive);
        prop_assert_eq!(back.to_text(), text);
    }

    #[test]
    fn any_text_can_be_read(text in any_text()) {
        let _ = read(&text);
        let _ = read(&format!("version = 1\nmade_by = \"0.10.0\"\n{text}"));
        let _ = ConfigFile::parse(&text);
    }
}

#[test]
fn a_name_must_be_plain() {
    for bad in [
        "themes/../x.json",
        "themes/a/b.json",
        "/x.json",
        "themes\\x.json",
        "themes/a\\x.json",
        "themes/CON.json",
        "themes/con.json",
        "themes/nul.x.json",
        "themes/COM1.json",
        "themes/lpt².json",
        "themes/CON .json",
        "themes/.x.json",
        "themes/.json",
        "themes/ x.json",
        "themes/x .json",
        "themes/x.txt",
        "themes/x.json.",
        "themes/x.json ",
        "themes/a:b.json",
        "themes/a\nb.json",
        "Themes/x.json",
        "connections.toml",
        "tools.toml",
        "",
        "themes",
        "templates/x.json",
    ] {
        assert!(ConfigFile::parse(bad).is_err(), "{bad:?}");
    }
    assert!(ConfigFile::parse(&format!("themes/{}.json", "x".repeat(200))).is_err());
    for (good, section) in [
        ("themes/Mein Thema.json", Section::Themes),
        ("themes/Contrast.json", Section::Themes),
        ("themes/com.json", Section::Themes),
        ("templates/a.toml", Section::Templates),
        ("extractors/Überblick (2).jinja", Section::Extractors),
        ("keymap.toml", Section::Keymap),
        ("code-style.toml", Section::CodeStyle),
        ("inspections.toml", Section::Inspections),
    ] {
        assert_eq!(file(good).section(), section);
    }
    assert!(file("themes/Mine.json").is_same(&file("themes/mine.json")));
}

#[test]
fn a_newer_archive_is_refused_with_its_version() {
    let newer = "version = 2\nneeds = \"0.12.0\"\nmade_by = \"0.12.1\"\nconnection = 7\ntool = 1";
    let needs = Some("0.12.0".to_string());
    assert_eq!(read(newer), Err(ArchiveError::Newer { needs }));
    let odd = "version = 2\nneeds = \"now, or call 555\"\nmade_by = \"x\"";
    assert_eq!(read(odd), Err(ArchiveError::Newer { needs: None }));
}

#[test]
fn another_toml_file_is_not_an_archive() {
    for text in [
        "",
        "a = 1",
        "version = 1\nneeds = \"0.10.0\"\n[[tool]]\nname = \"x\"",
    ] {
        assert_eq!(read(text), Err(ArchiveError::NotAnArchive), "{text}");
    }
    let Err(ArchiveError::Damaged(e)) = read("version = 1\nmade_by = \"0.10.0\n") else {
        panic!("it is not TOML");
    };
    assert_eq!(e.line, Some(2));
}

#[test]
fn one_damaged_connection_does_not_cost_the_others() {
    let mut archive = Archive {
        connections: vec![ConnectionProfile::new("a"), ConnectionProfile::new("b")],
        ..Archive::default()
    };
    archive.connections[0].port = 1111;
    let text = archive.to_text().replace("port = 1111", "port = \"x\"");
    let (back, notes) = read(&text).unwrap();
    assert_eq!(back.connections, archive.connections[1..]);
    assert_eq!(notes.len(), 1);
    assert!(notes[0].starts_with("a: left out, because "), "{notes:?}");
}

#[test]
fn unknown_keys_are_named() {
    let text = "version = 1\nmade_by = \"0.10.0\"\nextra = 1\n\
        [settings]\nloose = 1\n[settings.editor.colors]\ndark = 1\n\
        [files]\n\"themes/A.json\" = \"1\"\n\"themes/a.json\" = \"2\"\n\"../x\" = \"\"\n\
        \"keymap.toml\" = 5\n\
        [[tool]]\nname = \"T\"\nprogram = \"/x\"\ncolour = 1\n\
        [[tool]]\nname = \"t\"\nprogram = \"/x\"\n\
        [[folder]]\npath = \"a\"\nx = 1\n[[folder]]\npath = \"a\"\n[[folder]]\npath = \"/b/\"\n";
    let mut c = Archive::default();
    c.connections.push(ConnectionProfile::new("c"));
    let connection = c
        .to_text()
        .split("[[connection]]")
        .nth(1)
        .unwrap()
        .to_string();
    let text = format!("{text}[[connection]]\nodd = 1{connection}");
    let (archive, notes) = read(&text).unwrap();
    assert_eq!(archive.files.len(), 1);
    assert_eq!(archive.files[&file("themes/A.json")], "1");
    assert_eq!((archive.tools.len(), archive.folders.len()), (1, 1));
    assert_eq!(archive.connections, c.connections);
    let expected = [
        "extra: SaveSlot does not know this.",
        "editor.colors.dark: this is not a list of colours.",
        "loose: SaveSlot does not know this.",
        "themes/a.json: left out, because another file has this name, apart from capitals.",
        "../x: left out, because it is not a file SaveSlot imports.",
        "keymap.toml: left out, because it is not a text.",
        "T: SaveSlot does not know `colour`.",
        "t: left out, because another tool has this name.",
        "a: SaveSlot does not know `x`.",
        "a: this folder could not be read.",
        "/b/: this folder could not be read.",
        "c: SaveSlot does not know `odd`.",
    ];
    assert_eq!(notes, expected);
}

#[test]
fn unknown_keys_inside_a_connection_are_named() {
    let mut a = Archive::default();
    let mut p = ConnectionProfile::new("c");
    p.session.extra_sets.push(crate::SetOption {
        key: "a.b".into(),
        value: "c".into(),
    });
    p.options.insert("anything".into(), "x".into());
    p.auth_source = crate::AuthSource::EnvVar { name: "PW".into() };
    a.connections.push(p);
    let (_, notes) = read(&a.to_text()).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    let mut doc: toml::Table = toml::from_str(&a.to_text()).unwrap();
    let c = doc["connection"][0].as_table_mut().unwrap();
    let mut put = |path: &[&str], value: toml::Value| {
        let (last, tables) = path.split_last().unwrap();
        let mut at = &mut *c;
        for t in tables {
            let empty = || toml::Value::Table(toml::Table::new());
            at = at.entry(*t).or_insert_with(empty).as_table_mut().unwrap();
        }
        at.insert((*last).into(), value);
    };
    put(&["tls", "pin"], 1.into());
    put(
        &["session", "more"],
        toml::Table::from_iter([("x".into(), 1.into())]).into(),
    );
    put(&["auth_source", "vault"], "v".into());
    let set = c["session"]["extra_sets"][0].as_table_mut().unwrap();
    set.insert("odd".into(), true.into());
    let (archive, mut notes) = read(&doc.to_string()).unwrap();
    assert_eq!(archive.connections, a.connections);
    notes.sort();
    let expected = [
        "auth_source.vault",
        "session.extra_sets.odd",
        "session.more",
        "tls.pin",
    ]
    .map(|key| format!("c: SaveSlot does not know `{key}`."));
    assert_eq!(notes, expected);
}

#[test]
fn sections_are_counted() {
    let mut a = Archive::default();
    a.files.insert(file("themes/a.json"), String::new());
    a.files.insert(file("themes/b.json"), String::new());
    a.settings.insert("data.page_size".into(), 1.into());
    assert_eq!(a.count(Section::Themes), 2);
    assert_eq!(a.count(Section::Settings), 1);
    assert_eq!(a.count(Section::DataSources), 0);
}

/// What each kind of secret looks like, and the secret in it.
const SECRETS: [(&str, &str); 6] = [
    ("postgres://u:hunter2@host/db", "hunter2"),
    ("https://host/x?password=hunter2", "hunter2"),
    ("https://host/{z}/{x}/{y}.png?apikey=hunter2", "hunter2"),
    ("-----BEGIN RSA PRIVATE KEY-----", "BEGIN"),
    ("AKIAABCDEFGHIJKLMNOP", "ABCDEFGHIJ"),
    ("host=a password=hunter2", "hunter2"),
];

fn is_found(archive: &Archive, section: Section, item: &str, secret: &str) {
    let found = archive.check().expect_err(item);
    assert_eq!(found.section, section, "{found:?}");
    assert!(found.item.contains(item), "{found:?}");
    assert!(!format!("{found:?}").contains(secret), "{found:?}");
}

#[test]
fn each_kind_of_secret_is_found_in_each_section() {
    for (text, secret) in SECRETS {
        let conninfo = text.starts_with("host=");
        let mut a = Archive::default();
        a.settings.insert("map.tile_url".into(), text.into());
        is_found(&a, Section::Settings, "map.tile_url", secret);

        for path in [
            "keymap.toml",
            "code-style.toml",
            "inspections.toml",
            "templates/t.toml",
            "extractors/e.jinja",
            "themes/t.json",
        ] {
            // Only a line of its own form can be told in a text of any kind.
            if conninfo {
                continue;
            }
            let mut a = Archive::default();
            a.files.insert(file(path), format!("a\n# {text}\n"));
            is_found(&a, file(path).section(), &format!("{path}, line 2"), secret);
        }

        let mut a = Archive::default();
        let tool = |arguments: &[&str]| ExternalTool {
            name: "Lint".into(),
            program: "x".into(),
            arguments: arguments.iter().map(|s| s.to_string()).collect(),
            ..ExternalTool::default()
        };
        a.tools = vec![tool(&["-v", text])];
        is_found(&a, Section::Tools, "Lint, argument 2", secret);
        a.tools = vec![tool(&["--token", "hunter2"])];
        is_found(&a, Section::Tools, "Lint", "hunter2");
        a.tools = vec![ExternalTool {
            folder: text.into(),
            ..tool(&[])
        }];
        if !conninfo {
            is_found(&a, Section::Tools, "", secret);
        }

        type Put = fn(&mut ConnectionProfile, &str);
        let places: [(&str, Put); 6] = [
            ("Shop, host", |p, s| p.host = s.into()),
            ("Shop, options.options", |p, s| {
                p.options.insert("options".into(), s.into());
            }),
            ("Shop, session.startup_script", |p, s| {
                p.session.startup_script = format!("select 1;\n-- {s}");
            }),
            ("Shop, session.extra_sets.value", |p, s| {
                p.session.extra_sets.push(SetOption {
                    key: "a".into(),
                    value: s.into(),
                });
            }),
            ("Shop, auth_source.args", |p, s| {
                p.auth_source = AuthSource::Command {
                    program: "echo".into(),
                    args: vec![s.into()],
                };
            }),
            // Its name is the secret, so its place says which one it is.
            ("Data source 1, name", |p, s| p.name = s.into()),
        ];
        for (item, put) in places {
            let mut p = ConnectionProfile::new("Shop");
            put(&mut p, text);
            let mut a = Archive::default();
            a.connections.push(p);
            is_found(&a, Section::DataSources, item, secret);
        }
        if !conninfo {
            let mut a = Archive::default();
            a.folders.push(FolderMeta {
                path: text.into(),
                color: None,
            });
            is_found(&a, Section::DataSources, "", secret);
        }
    }
}

fn with_script(engine: EngineKind, script: &str) -> Archive {
    let mut p = ConnectionProfile::new("Shop");
    p.engine = engine;
    p.session.startup_script = script.into();
    Archive {
        connections: vec![p],
        ..Archive::default()
    }
}

#[test]
fn a_startup_script_that_sets_a_password_is_found() {
    for script in [
        "ALTER ROLE a PASSWORD 'hunter2'",
        "select 1; alter role a encrypted\n  password\n 'hunter2';",
        "ALTER ROLE a PASSWORD /* x */ $$hunter2$$",
        "ALTER ROLE a PASSWORD E'hunter2'",
        "SET app.api_token = 'hunter2'",
        "set app.api_token to 'hunter2'",
        "select set_config('app.api_token', 'hunter2', false)",
        "DO $x$ BEGIN ALTER ROLE a PASSWORD 'hunter2'; END $x$",
        "SET my.pwd = 'hunter2'",
        "SELECT dblink_connect('host=b password = hunter2')",
        "SELECT dblink_connect('host=b application_token=hunter2')",
    ] {
        let a = with_script(EngineKind::Postgres, script);
        is_found(&a, Section::DataSources, "Shop, startup script", "hunter2");
    }
    for script in [
        "CREATE USER a IDENTIFIED BY 'hunter2'",
        "create user a identified\nwith mysql_native_password as 'hunter2'",
        "ALTER USER a IDENTIFIED BY \"hunter2\"",
        "SET PASSWORD FOR 'a'@'%' = 'hunter2'",
        "SET PASSWORD = PASSWORD('hunter2')",
    ] {
        let a = with_script(EngineKind::MySql, script);
        is_found(&a, Section::DataSources, "Shop, startup script", "hunter2");
    }
}

#[test]
fn names_that_mean_a_secret_are_found() {
    let mut p = ConnectionProfile::new("Shop");
    p.options.insert("sslpassword".into(), "hunter2".into());
    let mut a = Archive::default();
    a.connections.push(p);
    is_found(
        &a,
        Section::DataSources,
        "Shop, options.sslpassword",
        "hunter2",
    );

    let mut p = ConnectionProfile::new("Shop");
    let options = "-c a=b -c app.token=hunter2";
    p.options.insert("options".into(), options.into());
    a.connections = vec![p];
    is_found(&a, Section::DataSources, "Shop, options.options", "hunter2");
    a.connections.clear();
    a.tools = vec![ExternalTool {
        name: "Lint".into(),
        program: "env".into(),
        arguments: vec!["MYSQL_PWD=hunter2".into(), "mysql".into()],
        ..ExternalTool::default()
    }];
    is_found(&a, Section::Tools, "Lint, argument 1", "hunter2");
    a.tools.clear();

    let mut p = ConnectionProfile::new("Shop");
    p.session.extra_sets.push(SetOption {
        key: "app.api_key".into(),
        value: "hunter2".into(),
    });
    a.connections = vec![p];
    is_found(&a, Section::DataSources, "Shop, SET line 1", "hunter2");

    let mut p = ConnectionProfile::new("Shop");
    p.auth_source = AuthSource::Command {
        program: "vault".into(),
        args: vec!["--token".into(), "hunter2".into()],
    };
    a.connections = vec![p];
    is_found(
        &a,
        Section::DataSources,
        "Shop, the password command",
        "hunter2",
    );

    let mut a = Archive::default();
    a.settings.insert("x.password".into(), "hunter2".into());
    is_found(&a, Section::Settings, "x.password", "hunter2");
}

#[test]
fn what_only_sounds_like_a_secret_passes() {
    let mut p = ConnectionProfile::new("Password server");
    p.options
        .insert(OPT_MYSQL_ALLOW_RSA_EXCHANGE.into(), "true".into());
    p.auth_source = AuthSource::Command {
        program: "op".into(),
        args: vec!["read".into(), "op://work/reports/password".into()],
    };
    p.tls.client_key = Some("/certs/client.key".into());
    let options = "-c password_encryption=scram-sha-256 -c x.token=off --cluster=a-1";
    p.options.insert("options".into(), options.into());
    let mut a = Archive {
        connections: vec![p],
        ..Archive::default()
    };
    a.files.insert(
        file("keymap.toml"),
        "[macos.editor]\nShowToken = \"cmd-k\"\npassword = \"f2\"".into(),
    );
    a.files
        .insert(file("themes/t.json"), "{\"token\": \"#fff\"}".into());
    assert_eq!(a.check(), Ok(()));
    for script in [
        "ALTER ROLE a PASSWORD NULL",
        "-- the password is asked for\nSET role 'x';",
        "SELECT 'password'; SELECT 'x'",
        "SET password_encryption = scram",
        "SELECT * FROM password WHERE a = 1",
        "SELECT dblink('a', 'select 1 from t where token = $1')",
        "DO $$ BEGIN PERFORM 1; END $$",
    ] {
        let a = with_script(EngineKind::Postgres, script);
        assert_eq!(a.check(), Ok(()), "{script}");
    }
    let random = "ALTER USER a IDENTIFIED BY RANDOM PASSWORD";
    assert_eq!(with_script(EngineKind::MySql, random).check(), Ok(()));
}
