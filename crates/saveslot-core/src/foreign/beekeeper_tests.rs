use proptest::prelude::*;

use super::super::{Caution, Note, Refusal, State};
use super::*;
use crate::{EngineKind, EnvTag, ServerFlavor, SqliteOpenMode, TlsMode};

fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

fn row(kind: &str) -> BeekeeperRow {
    BeekeeperRow {
        id: 1,
        name: some("Shop"),
        kind: some(kind),
        host: some("h"),
        username: some("app"),
        database: some("d"),
        ..BeekeeperRow::default()
    }
}

fn read(row: BeekeeperRow) -> Found {
    let mut all = read_beekeeper(vec![row], &[]);
    assert_eq!(all.len(), 1);
    all.remove(0)
}

#[test]
fn each_kind_becomes_its_engine() {
    for (kind, engine, address) in [
        ("postgresql", EngineKind::Postgres, "h:5432/d"),
        ("psql", EngineKind::Postgres, "h:5432/d"),
        ("postgres", EngineKind::Postgres, "h:5432/d"),
        ("cockroachdb", EngineKind::Postgres, "h:26257/d"),
        ("mysql", EngineKind::MySql, "h:3306/d"),
        ("mariadb", EngineKind::MariaDb, "h:3306/d"),
        ("sqlite", EngineKind::Sqlite, "d"),
    ] {
        let found = read(row(kind));
        assert_eq!(
            (found.profile.engine, found.address.as_str()),
            (engine, address),
            "{kind}"
        );
        assert_eq!(found.state, State::Ready);
        assert_eq!(found.profile.name, "Shop");
        let cockroach = (kind == "cockroachdb").then_some(ServerFlavor::Cockroach);
        assert_eq!(found.profile.expected_flavor, cockroach);
        if engine != EngineKind::Sqlite {
            assert_eq!(found.profile.user, "app");
        }
    }
}

#[test]
fn another_kind_is_listed_not_imported() {
    for kind in ["sqlserver", "redis"] {
        let found = read(row(kind));
        assert_eq!(found.state, State::Refused(Refusal::Engine(kind.into())));
        assert_eq!(found.address, "h/d");
    }
}

#[test]
fn a_password_in_a_field_is_not_shown() {
    for kind in ["postgresql", "mysql", "redis"] {
        for (host, database) in [("u:S3cret@h", "d"), ("h", "d?password=S3cret")] {
            let found = read(BeekeeperRow {
                host: some(host),
                database: some(database),
                ..row(kind)
            });
            assert!(!format!("{found:?}").contains("S3cret"), "{found:?}");
        }
    }
}

#[test]
fn tls_without_files_is_not_checked_there_either() {
    let mode = |ssl, check_certificate| {
        read(BeekeeperRow {
            ssl,
            check_certificate,
            ..row("postgresql")
        })
        .profile
        .tls
        .mode
    };
    assert_eq!(mode(true, true), TlsMode::Require);
    assert_eq!(mode(false, true), TlsMode::Prefer);
}

#[test]
fn tls_with_files_is_checked() {
    let tls = |check_certificate| {
        let row = BeekeeperRow {
            ssl: true,
            check_certificate,
            ca: some("/ca.pem"),
            ..row("mysql")
        };
        read(row).profile.tls
    };
    assert_eq!(tls(true).mode, TlsMode::VerifyFull);
    assert_eq!(tls(true).ca_path, Some("/ca.pem".into()));
    assert_eq!(tls(false).mode, TlsMode::Require);
}

/// Files left over from when it was on.
#[test]
fn files_do_not_count_while_tls_is_off() {
    let found = read(BeekeeperRow {
        ca: some("/ca.pem"),
        cert: some("/c.pem"),
        ..row("mysql")
    });
    assert_eq!(found.profile.tls.ca_path, None);
    assert_eq!(found.notes, []);
}

fn folder(id: i64, name: &str, parent: Option<i64>) -> BeekeeperFolder {
    BeekeeperFolder {
        id,
        name: name.into(),
        parent,
    }
}

#[test]
fn nested_folders_become_a_path() {
    let folders = [
        folder(1, "Prod", None),
        folder(2, "EU / West", Some(1)),
        folder(3, "Lost", Some(9)),
    ];
    let path = |id| {
        let row = BeekeeperRow {
            folder: Some(id),
            ..row("mysql")
        };
        read_beekeeper(vec![row], &folders).remove(0).profile.folder
    };
    assert_eq!(path(1).as_deref(), Some("Prod"));
    // A slash in a name is not another folder.
    assert_eq!(path(2).as_deref(), Some("Prod/EU - West"));
    assert_eq!(path(3).as_deref(), Some("Lost"));
    assert_eq!(path(7), None);
}

#[test]
fn a_folder_inside_itself_ends() {
    let folders = [folder(1, "A", Some(2)), folder(2, "B", Some(1))];
    let row = BeekeeperRow {
        folder: Some(1),
        ..row("mysql")
    };
    let found = read_beekeeper(vec![row], &folders).remove(0);
    assert_eq!(found.profile.folder.as_deref(), Some("B/A"));
}

#[test]
fn a_cluster_becomes_the_routing_option() {
    let options = |kind, options: &str| {
        read(BeekeeperRow {
            options: some(options),
            ..row(kind)
        })
        .profile
        .options
    };
    let cluster = r#"{"cluster":"x"}"#;
    let routed = options("cockroachdb", cluster);
    assert_eq!(
        routed.get("options").map(String::as_str),
        Some("--cluster=x")
    );
    assert!(options("postgresql", cluster).is_empty());
    assert!(options("cockroachdb", "{").is_empty());
    assert!(options("cockroachdb", r#"{"cluster":""}"#).is_empty());
}

#[test]
fn a_socket_works_for_mysql_only() {
    let socket = |kind| {
        read(BeekeeperRow {
            socket_on: true,
            socket: some("/run/my.sock"),
            ..row(kind)
        })
    };
    let found = socket("mysql");
    assert_eq!(
        (found.state, found.profile.host.as_str()),
        (State::Ready, "/run/my.sock")
    );
    assert_eq!(found.address, "/run/my.sock/d");
    assert_eq!(
        socket("postgresql").state,
        State::Refused(Refusal::SocketFile)
    );
    let missing = read(BeekeeperRow {
        socket_on: true,
        ..row("mysql")
    });
    assert_eq!(missing.state, State::Refused(Refusal::NoAddress));
}

#[test]
fn an_address_that_is_no_address_is_refused() {
    let with = |change: fn(&mut BeekeeperRow)| {
        let mut row = row("mysql");
        change(&mut row);
        read(row).state
    };
    assert_eq!(with(|r| r.host = None), State::Refused(Refusal::NoAddress));
    assert_eq!(
        with(|r| r.port = Some(70_000)),
        State::Refused(Refusal::BadPort)
    );
    assert_eq!(with(|r| r.port = Some(0)), State::Refused(Refusal::BadPort));
    let no_file = read(BeekeeperRow {
        database: None,
        ..row("sqlite")
    });
    assert_eq!(no_file.state, State::Refused(Refusal::NoAddress));
}

#[test]
fn ssh_leaves_the_row_unticked() {
    let ssh = |kind| {
        read(BeekeeperRow {
            ssh: true,
            ..row(kind)
        })
        .state
    };
    assert_eq!(ssh("mysql"), State::Unticked(Caution::SshTunnel));
    assert_eq!(ssh("sqlite"), State::Ready);
}

#[test]
fn a_cloud_workspace_is_refused() {
    let state = |workspace| {
        read(BeekeeperRow {
            workspace,
            ..row("mysql")
        })
        .state
    };
    assert_eq!(state(Some(5)), State::Refused(Refusal::CloudWorkspace));
    assert_eq!(state(Some(-1)), State::Ready);
    assert_eq!(state(None), State::Ready);
}

#[test]
fn colours_have_names() {
    let tag = |colour| {
        read(BeekeeperRow {
            colour: some(colour),
            ..row("mysql")
        })
        .profile
        .color
    };
    for colour in ["red", "orange", "yellow", "green", "blue", "purple", "pink"] {
        assert!(matches!(tag(colour), EnvTag::Custom(_)), "{colour}");
    }
    assert_eq!(tag("default"), EnvTag::None);
    assert_eq!(tag("other"), EnvTag::None);
}

#[test]
fn read_only_stays_read_only() {
    let profile = |kind| {
        read(BeekeeperRow {
            read_only: true,
            ..row(kind)
        })
        .profile
    };
    assert!(profile("mysql").read_only);
    assert_eq!(
        profile("sqlite").sqlite.unwrap().open_mode,
        SqliteOpenMode::ReadOnly
    );
}

#[test]
fn a_certificate_without_its_key_is_left_out() {
    let found = read(BeekeeperRow {
        ssl: true,
        cert: some("/c.pem"),
        ..row("mysql")
    });
    assert_eq!(found.notes, [Note::CertificateWithoutKey]);
}

proptest! {
    #[test]
    fn no_row_makes_the_reader_panic(
        kind in prop::sample::select(vec!["mysql", "cockroachdb", "sqlite", "x"]),
        text in "\\PC{0,40}", port in any::<Option<i64>>(), on in any::<bool>(), parent in 0i64..4,
    ) {
        let row = BeekeeperRow {
            port, socket_on: on, ssl: !on, host: Some(text.clone()), options: Some(text.clone()),
            socket: Some(text.clone()), folder: Some(1), name: None, database: Some(text.clone()),
            ..row(kind)
        };
        let _ = read_beekeeper(vec![row], &[folder(1, &text, Some(parent)), folder(2, "x", Some(1))]);
    }
}
