use proptest::prelude::*;
use serde_json::{Value, json};

use super::*;
use crate::{EnvTag, ServerFlavor, TlsMode, Transport};

/// A file with one connection: `driver`, and `configuration` over a plain address.
fn file(driver: &str, configuration: Value) -> Value {
    let mut all = json!({ "host": "h", "port": "5432", "database": "d" });
    for (key, value) in configuration.as_object().unwrap() {
        all[key] = value.clone();
    }
    json!({ "connections": { "c1": {
        "provider": "postgresql", "driver": driver, "name": "Shop", "configuration": all,
    }}})
}

fn read_all(file: &Value) -> Vec<Found> {
    read_dbeaver(&file.to_string()).unwrap()
}

fn read(file: &Value) -> Found {
    let mut all = read_all(file);
    assert_eq!(all.len(), 1);
    all.remove(0)
}

fn postgres(configuration: Value) -> Found {
    read(&file("postgres-jdbc", configuration))
}

#[test]
fn each_supported_driver_becomes_its_engine() {
    for (driver, engine, port) in [
        ("postgres-jdbc", EngineKind::Postgres, 5432),
        ("postgres-timescale-jdbc", EngineKind::Postgres, 5432),
        ("postgres-cockroach-jdbc", EngineKind::Postgres, 26257),
        ("mysql5", EngineKind::MySql, 3306),
        ("mysql8", EngineKind::MySql, 3306),
        ("mariaDB", EngineKind::MariaDb, 3306),
    ] {
        let found = read(&file(driver, json!({ "port": null })));
        assert_eq!(found.state, State::Ready, "{driver}");
        assert_eq!((found.profile.engine, found.profile.port), (engine, port));
        assert_eq!(found.address, format!("h:{port}/d"));
        let cockroach = driver
            .contains("cockroach")
            .then_some(ServerFlavor::Cockroach);
        assert_eq!(found.profile.expected_flavor, cockroach);
    }
    let sqlite = read(&file(
        "sqlite_jdbc",
        json!({ "host": null, "database": "/tmp/app.db" }),
    ));
    assert_eq!(sqlite.profile.engine, EngineKind::Sqlite);
    assert_eq!(
        sqlite.profile.sqlite.unwrap().path,
        PathBuf::from("/tmp/app.db")
    );
    assert_eq!(sqlite.address, "/tmp/app.db");
}

#[test]
fn another_driver_is_listed_not_imported() {
    for driver in ["postgres-redshift-jdbc", "oracle_thin"] {
        let found = read(&file(driver, json!({})));
        assert_eq!(found.state, State::Refused(Refusal::Engine(driver.into())));
        assert_eq!(
            (found.profile.name.as_str(), found.address.as_str()),
            ("Shop", "h:5432/d")
        );
    }
}

#[test]
fn the_url_counts_when_the_connection_is_set_up_by_url() {
    let url = "jdbc:postgresql://other:5433/shop";
    let by_url = postgres(json!({ "url": url, "configurationType": "URL" }));
    assert_eq!(by_url.address, "other:5433/shop");
    let no_host = postgres(json!({ "url": url, "host": null }));
    assert_eq!(no_host.address, "other:5433/shop");
    let by_fields = postgres(json!({ "url": url, "configurationType": "MANUAL" }));
    assert_eq!(by_fields.address, "h:5432/d");
}

#[test]
fn an_address_that_is_no_address_is_refused() {
    for (configuration, why) in [
        (json!({ "host": null, "url": null }), Refusal::NoAddress),
        (json!({ "host": "${env.host}" }), Refusal::Variable),
        (json!({ "host": "a,b" }), Refusal::SeveralHosts),
    ] {
        assert_eq!(postgres(configuration).state, State::Refused(why));
    }
}

#[test]
fn a_port_is_text_or_a_number() {
    assert_eq!(postgres(json!({ "port": "5433" })).profile.port, 5433);
    assert_eq!(postgres(json!({ "port": 5433 })).profile.port, 5433);
    assert_eq!(postgres(json!({ "port": "" })).profile.port, 5432);
    for port in [json!("abc"), json!(0), json!(70000), json!(-1)] {
        let found = postgres(json!({ "port": port }));
        assert_eq!(found.state, State::Refused(Refusal::BadPort), "{port}");
    }
}

#[test]
fn a_readable_user_is_used_and_a_missing_one_is_left_empty() {
    assert_eq!(postgres(json!({})).profile.user, "");
    let found = postgres(json!({ "user": "app", "password": "S3cret" }));
    assert_eq!(found.profile.user, "app");
    assert!(!format!("{found:?}").contains("S3cret"));
}

fn with_handler(driver: &str, id: &str, enabled: bool, properties: Value) -> Found {
    read(&file(
        driver,
        json!({ "handlers": { id: { "enabled": enabled, "properties": properties } } }),
    ))
}

#[test]
fn tls_follows_the_handler() {
    for (driver, id, enabled, properties, mode) in [
        (
            "postgres-jdbc",
            "postgre_ssl",
            true,
            json!({ "sslMode": "verify-ca" }),
            TlsMode::VerifyCa,
        ),
        (
            "postgres-jdbc",
            "postgre_ssl",
            true,
            json!({}),
            TlsMode::VerifyFull,
        ),
        (
            "postgres-jdbc",
            "postgre_ssl",
            false,
            json!({}),
            TlsMode::Prefer,
        ),
        (
            "mysql8",
            "mysql_ssl",
            true,
            json!({ "ssl.verify.server": "true" }),
            TlsMode::VerifyFull,
        ),
        (
            "mysql8",
            "mysql_ssl",
            true,
            json!({ "ssl.verify.server": true }),
            TlsMode::VerifyFull,
        ),
        (
            "mysql8",
            "mysql_ssl",
            true,
            json!({ "ssl.require": "false" }),
            TlsMode::Require,
        ),
    ] {
        let found = with_handler(driver, id, enabled, properties.clone());
        assert_eq!(found.profile.tls.mode, mode, "{id} {properties}");
        assert_eq!(found.state, State::Ready);
    }
    let unknown = with_handler(
        "postgres-jdbc",
        "postgre_ssl",
        true,
        json!({ "sslMode": "x" }),
    );
    assert_eq!(unknown.state, State::Refused(Refusal::UnknownTlsMode));

    let files = json!({
        "ssl.ca.cert": "/ca.pem", "ssl.client.cert": "/c.pem", "ssl.client.key": "/c.key",
    });
    let tls = with_handler("postgres-jdbc", "postgre_ssl", true, files)
        .profile
        .tls;
    assert_eq!(tls.ca_path, Some("/ca.pem".into()));
    assert_eq!(tls.client_cert, Some("/c.pem".into()));
    assert_eq!(tls.client_key, Some("/c.key".into()));
}

#[test]
fn a_key_store_is_not_carried_over() {
    for properties in [
        json!({ "ssl.keystore": "/k.jks" }),
        json!({ "ssl.ca.cert.value": "S3cret" }),
    ] {
        let found = with_handler("postgres-jdbc", "postgre_ssl", true, properties);
        assert_eq!(found.notes, [Note::CertificatesNotFiles]);
        assert_eq!(found.profile.tls.mode, TlsMode::VerifyFull);
        assert!(!format!("{found:?}").contains("S3cret"));
    }
}

#[test]
fn a_socks_proxy_comes_along_without_its_user() {
    let properties = json!({ "socks-host": "proxy", "socks-port": "1081" });
    let found = with_handler("postgres-jdbc", "socks_proxy", true, properties);
    let (host, port, user) = ("proxy".into(), 1081, None);
    assert_eq!(
        found.profile.transport,
        Transport::Socks5 { host, port, user }
    );
    assert_eq!(
        (found.notes, found.state),
        (vec![Note::ProxyUser], State::Ready)
    );
}

/// Without its proxy a connection would go another way than it did.
#[test]
fn a_proxy_without_an_address_leaves_the_row_unticked() {
    let found = with_handler("postgres-jdbc", "socks_proxy", true, json!({}));
    assert_eq!(found.state, State::Unticked(Caution::OtherTunnel));
}

#[test]
fn a_tunnel_leaves_the_row_unticked() {
    for (id, enabled, state) in [
        ("ssh_tunnel", true, State::Unticked(Caution::SshTunnel)),
        ("aws_ssm", true, State::Unticked(Caution::OtherTunnel)),
        ("ssh_tunnel", false, State::Ready),
    ] {
        assert_eq!(
            with_handler("postgres-jdbc", id, enabled, json!({})).state,
            state,
            "{id}"
        );
    }
}

#[test]
fn a_network_profile_is_followed() {
    let mut all = file("postgres-jdbc", json!({ "config-profile": "Office" }));
    assert_eq!(read(&all).state, State::Refused(Refusal::MissingProfile));
    all["network-profiles"] = json!({ "Office": { "handlers": {
        "ssh_tunnel": { "enabled": true, "properties": {} },
        "postgre_ssl": { "enabled": true, "properties": { "sslMode": "require" } },
    }}});
    let found = read(&all);
    assert_eq!(found.state, State::Unticked(Caution::SshTunnel));
    assert_eq!(found.profile.tls.mode, TlsMode::Require);
}

/// DBeaver adds what is on in the profile to what the connection has itself.
#[test]
fn a_network_profile_does_not_hide_the_handlers_of_the_connection() {
    let on = |properties: Value| json!({ "enabled": true, "properties": properties });
    let mut all = file(
        "postgres-jdbc",
        json!({ "config-profile": "Office", "handlers": {
            "ssh_tunnel": on(json!({})),
            "postgre_ssl": on(json!({ "sslMode": "verify-full" })),
        }}),
    );
    let socks = on(json!({ "socks-host": "p", "socks-port": "1080" }));
    let off = json!({ "enabled": false, "properties": {} });
    for handlers in [
        json!(null),
        json!({ "socks_proxy": socks, "ssh_tunnel": off }),
    ] {
        all["network-profiles"] = json!({ "Office": { "handlers": handlers } });
        let found = read(&all);
        assert_eq!(found.state, State::Unticked(Caution::SshTunnel));
        assert_eq!(found.profile.tls.mode, TlsMode::VerifyFull);
    }
}

#[test]
fn driver_properties_count() {
    let pg = postgres(json!({ "properties": {
        "sslmode": "verify-full", "sslrootcert": "/ca.pem", "ApplicationName": "me",
        "password": "S3cret", "user": "app",
    }}));
    assert_eq!(pg.profile.tls.mode, TlsMode::VerifyFull);
    assert_eq!(pg.profile.tls.ca_path, Some("/ca.pem".into()));
    assert_eq!(pg.profile.user, "app");
    assert_eq!(pg.notes, [Note::Parameters(vec!["ApplicationName".into()])]);

    // Half in the URL, half here: the driver sees both.
    let mysql = read(&file(
        "mysql8",
        json!({
            "configurationType": "URL",
            "url": "jdbc:mysql://h/d?useSSL=true",
            "properties": { "verifyServerCertificate": true, "connectTimeout": 20 },
        }),
    ));
    assert_eq!(mysql.profile.tls.mode, TlsMode::VerifyFull);

    let cloud = postgres(json!({ "properties": { "socketFactory": "x" } }));
    assert_eq!(cloud.state, State::Unticked(Caution::OtherTunnel));
}

/// DBeaver puts the database into the URL as it is, so parameters after it work there.
#[test]
fn parameters_after_the_database_count() {
    let found = postgres(json!({ "database": "shop?sslmode=verify-full&password=S3cret" }));
    assert_eq!(found.state, State::Ready);
    assert_eq!(found.address, "h:5432/shop");
    assert_eq!(found.profile.database, "shop");
    assert_eq!(found.profile.tls.mode, TlsMode::VerifyFull);
}

#[test]
fn a_password_in_a_field_is_not_shown() {
    for driver in ["postgres-jdbc", "mysql8", "oracle_thin"] {
        for more in [
            json!({ "host": "u:S3cret@h" }),
            json!({ "host": "u:S3cret" }),
            json!({ "database": "d&password=S3cret" }),
            json!({ "database": "d?x=1&password=S3cret" }),
            json!({ "host": "", "database": "d?password=S3cret" }),
        ] {
            let found = read(&file(driver, more));
            assert!(!format!("{found:?}").contains("S3cret"), "{found:?}");
        }
    }
}

#[test]
fn certificates_of_older_versions_are_read() {
    let found = with_handler(
        "postgres-jdbc",
        "postgre_ssl",
        true,
        json!({ "sslMode": "verify-ca", "rootCert": "/ca.pem",
            "clientCert": "/c.crt", "clientKey": "/c.key" }),
    );
    let tls = found.profile.tls;
    assert_eq!(tls.ca_path, Some("/ca.pem".into()));
    assert_eq!(tls.client_cert, Some("/c.crt".into()));
    assert_eq!(tls.client_key, Some("/c.key".into()));
}

#[test]
fn types_and_colours_become_tags() {
    for (configuration, tag) in [
        (
            json!({ "type": "prod", "color": "200,30,30" }),
            EnvTag::Prod,
        ),
        (json!({ "type": "test" }), EnvTag::Staging),
        (json!({ "type": "dev" }), EnvTag::None),
        (
            json!({ "type": "dev", "color": "200,30,30" }),
            EnvTag::Custom([200, 30, 30]),
        ),
        (json!({ "color": "200,30" }), EnvTag::None),
        (json!({ "color": "red" }), EnvTag::None),
    ] {
        assert_eq!(
            postgres(configuration.clone()).profile.color,
            tag,
            "{configuration}"
        );
    }
}

#[test]
fn folder_and_read_only_stay() {
    let mut all = file("postgres-jdbc", json!({}));
    all["connections"]["c1"]["folder"] = json!("Prod/EU");
    all["connections"]["c1"]["read-only"] = json!(true);
    let found = read(&all);
    assert_eq!(found.profile.folder.as_deref(), Some("Prod/EU"));
    assert!(found.profile.read_only);
    all["connections"]["c1"]["folder"] = json!("1/2/3/4/5/6/7/8/9");
    assert_eq!(read(&all).notes, [Note::FolderShortened]);
}

#[test]
fn a_read_only_sqlite_file_is_opened_read_only() {
    let mut all = file("sqlite_jdbc", json!({ "database": "/tmp/app.db" }));
    all["connections"]["c1"]["read-only"] = json!(true);
    let settings = read(&all).profile.sqlite.unwrap();
    assert_eq!(settings.open_mode, crate::SqliteOpenMode::ReadOnly);
}

#[test]
fn what_is_never_carried_over_is_named() {
    for (configuration, note) in [
        (
            json!({ "bootstrap": { "query": ["SET x = 'S3cret'"] } }),
            Note::StartupSql,
        ),
        (
            json!({ "events": { "BEFORE_CONNECT": { "enabled": true, "command": "S3cret" } } }),
            Note::ShellCommands,
        ),
        (json!({ "auth-model": "aws_iam" }), Note::SignInMethod),
    ] {
        let found = postgres(configuration);
        assert_eq!(found.notes, [note]);
        assert!(!format!("{found:?}").contains("S3cret"));
    }
    let quiet = json!({
        "auth-model": "native",
        "bootstrap": { "autocommit": true },
        "events": { "BEFORE_CONNECT": { "enabled": false, "command": "x" } },
    });
    assert_eq!(postgres(quiet).notes, []);
}

#[test]
fn an_encrypted_or_broken_file_says_so() {
    let error = |text: &str| read_dbeaver(text).unwrap_err();
    assert_eq!(error("k\u{1}\u{fffd}x"), Unreadable::Encrypted);
    assert_eq!(error("{ \"connections\": {"), Unreadable::Damaged);
    assert_eq!(error("{}"), Unreadable::NotRecognised);
}

#[test]
fn a_broken_entry_does_not_lose_the_others() {
    let mut all = file("postgres-jdbc", json!({}));
    all["connections"]["c0"] = json!("nonsense");
    all["connections"]["c2"] = json!({ "driver": 5, "configuration": [] });
    let found = read_all(&all);
    assert!(
        found
            .iter()
            .any(|f| f.profile.name == "Shop" && f.state == State::Ready)
    );
}

proptest! {
    #[test]
    fn no_text_makes_the_reader_panic(text in "\\PC{0,80}", key in "[a-z-]{1,12}", value in "\\PC{0,20}") {
        let _ = read_dbeaver(&text);
        let _ = read_dbeaver(&file("postgres-jdbc", json!({ key.clone(): value.clone() })).to_string());
        let _ = read_dbeaver(&file("mysql8", json!({ key: { "enabled": true, "properties": value } })).to_string());
    }
}
