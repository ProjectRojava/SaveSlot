use super::*;
use crate::TlsMode;
use proptest::prelude::*;

const PG: EngineKind = EngineKind::Postgres;
const MY: EngineKind = EngineKind::MySql;
const MARIA: EngineKind = EngineKind::MariaDb;

fn parse(url: &str, engine: EngineKind) -> Result<Address, Refusal> {
    jdbc::parse(url, engine, Vec::new())
}

#[test]
fn a_driver_of_another_tool_is_called_by_its_database() {
    for (driver, name) in [
        ("oracle_thin", "Oracle"),
        ("oracle", "Oracle"),
        ("postgres-redshift-jdbc", "Amazon Redshift"),
        ("sqlserver", "SQL Server"),
        ("mssql_jdbc_ms_new", "SQL Server"),
        ("mongo", "MongoDB"),
        ("redis", "Redis"),
        ("h2_embedded", "H2"),
        // One that is not known keeps its name.
        ("acme_thin", "acme_thin"),
    ] {
        assert_eq!(database_name(driver), name);
    }
}

#[test]
fn a_jdbc_url_is_read() {
    for (engine, url, host, port, database) in [
        (
            PG,
            "jdbc:postgresql://db.example.com:5433/shop",
            "db.example.com",
            Some(5433),
            "shop",
        ),
        (
            PG,
            "jdbc:postgresql://localhost/app",
            "localhost",
            None,
            "app",
        ),
        (PG, "jdbc:postgresql://[::1]:5432/a", "::1", Some(5432), "a"),
        (PG, "jdbc:postgresql:///a", "localhost", None, "a"),
        (MY, "jdbc:mysql://h/a%20b", "h", None, "a b"),
        (MARIA, "jdbc:mariadb://h:3307/", "h", Some(3307), ""),
    ] {
        let p = parse(url, engine).expect(url);
        assert_eq!(
            (p.host.as_str(), p.port, p.database.as_str()),
            (host, port, database),
            "{url}"
        );
    }
    let file = parse("jdbc:sqlite:/tmp/app.db", EngineKind::Sqlite).unwrap();
    assert_eq!(file.file, Some("/tmp/app.db".into()));
}

#[test]
fn a_url_that_cannot_be_one_connection_is_refused() {
    for (engine, url, why) in [
        (PG, "jdbc:postgresql://a,b/db", Refusal::SeveralHosts),
        (MY, "jdbc:mysql://a:1,b:2/db", Refusal::SeveralHosts),
        (PG, "jdbc:postgresql://${host}/db", Refusal::Variable),
        (PG, "jdbc:postgresql://h:99999/db", Refusal::BadPort),
        (PG, "jdbc:postgresql://h:0/db", Refusal::BadPort),
        (PG, "jdbc:oracle:thin:@h", Refusal::NoAddress),
        (PG, "jdbc:mysql://h/db", Refusal::NoAddress),
        (PG, "", Refusal::NoAddress),
        (
            EngineKind::Sqlite,
            "jdbc:sqlite::memory:",
            Refusal::NoAddress,
        ),
        (EngineKind::Sqlite, "jdbc:sqlite:", Refusal::NoAddress),
    ] {
        assert_eq!(parse(url, engine).unwrap_err(), why, "{url}");
    }
}

/// The TLS mode and notes a profile gets from the parameters of a URL.
fn tls(engine: EngineKind, query: &str) -> Result<(TlsMode, Vec<Note>), Refusal> {
    let scheme = if engine == PG { "postgresql" } else { "mysql" };
    let parts = parse(&format!("jdbc:{scheme}://h/d?{query}"), engine)?;
    let mut p = ConnectionProfile::new("x");
    p.engine = engine;
    let mut notes = parts.notes;
    parts.tls.apply(&mut p, &mut notes);
    Ok((p.tls.mode, notes))
}

#[test]
fn tls_in_a_url_is_never_weakened() {
    let plain = |mode| Ok((mode, Vec::new()));
    let full = || Ok((TlsMode::VerifyFull, vec![Note::TlsVerifiesHostToo]));
    for (engine, query, expected) in [
        (PG, "", plain(TlsMode::Prefer)),
        (PG, "sslmode=disable", plain(TlsMode::Prefer)),
        (PG, "sslmode=allow", plain(TlsMode::Prefer)),
        (PG, "ssl=true", plain(TlsMode::VerifyFull)),
        (PG, "ssl=false", plain(TlsMode::Prefer)),
        (PG, "sslmode=require", plain(TlsMode::Require)),
        (PG, "sslmode=verify-ca", plain(TlsMode::VerifyCa)),
        (PG, "sslmode=nonsense", Err(Refusal::UnknownTlsMode)),
        (MY, "sslMode=REQUIRED", plain(TlsMode::Require)),
        (MY, "sslMode=VERIFY_CA", full()),
        (MY, "sslMode=VERIFY_IDENTITY", plain(TlsMode::VerifyFull)),
        (MY, "useSSL=false", plain(TlsMode::Prefer)),
        (MY, "useSSL=true&requireSSL=true", plain(TlsMode::Require)),
        (
            MY,
            "useSSL=true&verifyServerCertificate=true",
            plain(TlsMode::VerifyFull),
        ),
        (
            MY,
            "verifyServerCertificate=true",
            plain(TlsMode::VerifyFull),
        ),
        (
            MY,
            "useSSL=false&verifyServerCertificate=true",
            plain(TlsMode::Prefer),
        ),
        (
            PG,
            "sslmode=verify-full&sslmode=disable",
            plain(TlsMode::VerifyFull),
        ),
        (MARIA, "sslMode=trust", plain(TlsMode::Require)),
        (MARIA, "useSsl=true", plain(TlsMode::VerifyFull)),
        (
            MARIA,
            "useSsl=true&trustServerCertificate=true",
            plain(TlsMode::Require),
        ),
    ] {
        assert_eq!(tls(engine, query), expected, "{engine:?} {query}");
    }
}

#[test]
fn the_stricter_tls_setting_counts() {
    let wanted = |mode| TlsWanted {
        mode,
        ..TlsWanted::default()
    };
    let (weak, strong) = (Some(TlsMode::Require), Some(TlsMode::VerifyFull));
    assert_eq!(wanted(weak).stricter(wanted(strong)).mode, strong);
    assert_eq!(wanted(strong).stricter(wanted(weak)).mode, strong);
    assert_eq!(wanted(None).stricter(wanted(weak)).mode, weak);
}

#[test]
fn a_password_in_a_url_goes_nowhere() {
    let query = "foo=S3cret&password=S3cret&sslpassword=S3cret";
    let good = parse(&format!("jdbc:postgresql://u:S3cret@h/db?{query}"), PG);
    let bad = parse(&format!("jdbc:postgresql://u:S3cret@h:x/db?{query}"), PG);
    assert_eq!(bad.as_ref().unwrap_err(), &Refusal::BadPort);
    for result in [&good, &bad] {
        assert!(!format!("{result:?}").contains("S3cret"), "{result:?}");
    }
    let good = good.unwrap();
    assert_eq!(good.user.as_deref(), Some("u"));
    assert_eq!(good.notes, [Note::Parameters(vec!["foo".into()])]);
}

/// Read as it stands, such a URL has the user as its host, and pieces of the password as its port,
/// database and parameters.
#[test]
fn a_password_that_cuts_the_url_short_is_refused() {
    for url in [
        "jdbc:postgresql://u:12?S3cret@h/db",
        "jdbc:postgresql://u:12?a&S3cret@h/db",
        "jdbc:postgresql://u:12?a=S3cret@h/db",
        "jdbc:postgresql://u:12#S3cret@h/db",
        "jdbc:postgresql://u:12/S3cret@h/db",
    ] {
        assert_eq!(parse(url, PG).unwrap_err(), Refusal::NoAddress, "{url}");
    }
    let azure = "jdbc:postgresql://h/db?user=me@corp&sslrootcert=/ca.pem";
    assert_eq!(parse(azure, PG).unwrap().user.as_deref(), Some("me@corp"));
}

#[test]
fn a_url_with_a_piece_of_a_password_elsewhere_is_refused() {
    for url in [
        "u:p@ss/w0rd@h/db",
        "u:p@ss?w0rd@h/db",
        "root:12/abc@h",
        "root:12?abc@h",
        "u:12#abc@h",
        "h/db&password=S3cret",
        "h/db;password=S3cret",
        "address=(host=h)(port=1)(user=u)(password=S3cret)/db",
        "(host=h,password=S3cret)/db",
        "h/db?currentSchema=a@b",
    ] {
        for (engine, scheme) in [(PG, "postgresql"), (MY, "mysql"), (MARIA, "mariadb")] {
            let result = parse(&format!("jdbc:{scheme}://{url}"), engine);
            assert!(result.is_err(), "{url}: {result:?}");
        }
    }
}

/// `ab&cd` as a password that was not escaped looks like a parameter `cd`.
#[test]
fn a_parameter_that_may_be_part_of_a_password_is_not_named() {
    for query in ["password=ab&cd", "password=ab&cd=ef", "c%20d=1", "cd"] {
        let found = parse(&format!("jdbc:postgresql://h/db?user=u&{query}"), PG).unwrap();
        assert_eq!(found.notes, [Note::OtherParameters], "{query}");
    }
    let both = parse("jdbc:postgresql://h/db?foo=1&password=a&bar=2", PG).unwrap();
    let foo = Note::Parameters(vec!["foo".into()]);
    assert_eq!(both.notes, [foo, Note::OtherParameters]);
}

#[test]
fn a_parameter_that_leads_elsewhere_leaves_the_row_unticked() {
    for (engine, url) in [
        (
            PG,
            "postgresql:///shop?cloudSqlInstance=p:r:i&socketFactory=x.SocketFactory",
        ),
        (PG, "postgresql://?service=shop"),
        (MY, "mysql://h/d?socksProxyHost=p"),
        (MY, "mysql://h/d?socketFactory=x"),
        (MARIA, "mariadb://h/d?localSocket=/tmp/m.sock"),
        (MARIA, "mariadb://h/d?pipe=x"),
    ] {
        let address = parse(&format!("jdbc:{url}"), engine).unwrap();
        assert!(!address.notes.is_empty(), "{url}");
        let found = Found::new("x", Target::of(engine), address);
        assert_eq!(found.state, State::Unticked(Caution::OtherTunnel), "{url}");
    }
}

#[test]
fn a_host_is_a_name_an_address_or_a_socket() {
    for host in [
        "db.example.com",
        "my_host-1",
        "10.0.0.8",
        "::1",
        "fe80::1%en0",
        "bücher.example",
        "/var/run/postgresql",
    ] {
        assert!(is_host(host), "{host}");
    }
    for host in [
        "u:S3cret",
        "u:S3cret@h",
        "S3cret@h",
        "h?a",
        "a=b",
        "(host",
        "a b",
        "/tmp/s?password=x",
        "",
    ] {
        assert!(!is_host(host), "{host}");
    }
}

/// The certificate paths a profile gets, and the notes.
fn certificates(cert: Option<&str>, key: Option<&str>) -> (bool, bool, Vec<Note>) {
    let mut p = ConnectionProfile::new("x");
    let mut notes = Vec::new();
    TlsWanted {
        mode: Some(TlsMode::Require),
        ca: None,
        cert: cert.map(Into::into),
        key: key.map(Into::into),
    }
    .apply(&mut p, &mut notes);
    (
        p.tls.client_cert.is_some(),
        p.tls.client_key.is_some(),
        notes,
    )
}

#[test]
fn keys_that_are_not_pem_are_left_out() {
    assert_eq!(
        certificates(Some("/c.crt"), Some("/c.key")),
        (true, true, vec![])
    );
    for key in ["/c.pk8", "/c.DER", "/c.p12", "/c.pfx"] {
        assert_eq!(
            certificates(Some("/c.crt"), Some(key)),
            (false, false, vec![Note::ClientKeyFormat]),
            "{key}"
        );
    }
}

#[test]
fn a_certificate_needs_its_key() {
    let left_out = (false, false, vec![Note::CertificateWithoutKey]);
    assert_eq!(certificates(Some("/c.crt"), None), left_out);
    assert_eq!(certificates(None, Some("/c.key")), left_out);
}

#[test]
fn a_folder_is_cut_to_what_fits() {
    assert_eq!(fit_folder(" Prod / EU "), (Some("Prod/EU".into()), false));
    assert_eq!(fit_folder("/"), (None, false));
    let (deep, cut) = fit_folder("1/2/3/4/5/6/7/8/9");
    assert_eq!((deep.as_deref(), cut), (Some("1/2/3/4/5/6/7/8"), true));
    let (long, cut) = fit_folder(&"é".repeat(70));
    assert_eq!((long, cut), (Some("é".repeat(64)), true));
    let (odd, cut) = fit_folder("a\u{7}b");
    assert_eq!((odd.as_deref(), cut), (Some("ab"), true));
}

proptest! {
    /// Whatever the password is, the URL goes to `h` or is refused.
    #[test]
    fn a_password_never_becomes_the_address(password in "[a-z0-9/?#@:,&;%.]{1,12}") {
        for (engine, scheme) in [(PG, "postgresql"), (MY, "mysql")] {
            for end in ["/db", "", "/db?ssl=true"] {
                let url = format!("jdbc:{scheme}://root:{password}@h{end}");
                if let Ok(found) = parse(&url, engine) {
                    prop_assert_eq!((found.host.as_str(), found.notes.len()), ("h", 0), "{}", url);
                }
            }
        }
    }

    #[test]
    fn no_url_makes_the_reader_panic(rest in "\\PC{0,60}", engine in 0usize..3) {
        let (engine, scheme) = [(PG, "postgresql"), (MY, "mysql"), (EngineKind::Sqlite, "sqlite")][engine];
        let _ = parse(&format!("jdbc:{scheme}:{rest}"), engine);
        let _ = parse(&format!("jdbc:{scheme}://{rest}"), engine);
        let _ = parse(&rest, engine);
    }

    #[test]
    fn a_folder_is_always_one_saveslot_takes(path in "\\PC{0,200}") {
        let (folder, _) = fit_folder(&path);
        prop_assert_eq!(crate::folders::normalize_path(folder.as_deref().unwrap_or("")), Ok(folder));
    }
}
