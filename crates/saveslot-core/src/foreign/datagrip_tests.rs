use std::path::Path;

use proptest::prelude::*;

use super::super::{Caution, Note, Refusal, State};
use super::*;
use crate::{EngineKind, ServerFlavor, SqliteOpenMode, TlsMode};

fn places() -> Places {
    Places {
        home: "/home/me".into(),
        project: None,
    }
}

/// A main file with one data source: more attributes, and the elements in it.
fn main(attributes: &str, inside: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<application>
  <component name="DataSourceManagerImpl" format="xml" multifile-model="true">
    <data-source source="LOCAL" name="Shop" uuid="u1" {attributes}>{inside}</data-source>
  </component>
</application>"#
    )
}

fn source(driver: &str, url: &str) -> String {
    main(
        "",
        &format!("<driver-ref>{driver}</driver-ref><jdbc-url>{url}</jdbc-url>"),
    )
}

fn local(inside: &str) -> String {
    format!(
        r#"<project version="4"><component name="dataSourceStorageLocal">
    <data-source name="Shop" uuid="other"><user-name>wrong</user-name></data-source>
    <data-source name="Shop" uuid="u1">{inside}</data-source>
  </component></project>"#
    )
}

fn read(main: &str, local: Option<&str>) -> Found {
    let mut all = read_datagrip(main, local, &places()).unwrap();
    assert_eq!(all.len(), 1);
    all.remove(0)
}

fn postgres() -> String {
    source("postgresql", "jdbc:postgresql://h:5432/d")
}

#[test]
fn each_supported_driver_becomes_its_engine() {
    for (driver, url, engine, address) in [
        (
            "postgresql",
            "jdbc:postgresql://h/d",
            EngineKind::Postgres,
            "h:5432/d",
        ),
        (
            "cockroach",
            "jdbc:postgresql://h/d",
            EngineKind::Postgres,
            "h:26257/d",
        ),
        ("mysql", "jdbc:mysql://h/d", EngineKind::MySql, "h:3306/d"),
        ("mysql.8", "jdbc:mysql://h/d", EngineKind::MySql, "h:3306/d"),
        (
            "mariadb",
            "jdbc:mariadb://h/d",
            EngineKind::MariaDb,
            "h:3306/d",
        ),
        (
            "sqlite.xerial",
            "jdbc:sqlite:/tmp/a.db",
            EngineKind::Sqlite,
            "/tmp/a.db",
        ),
    ] {
        let found = read(&source(driver, url), Some(&local("")));
        assert_eq!(
            (found.profile.engine, found.address.as_str()),
            (engine, address),
            "{driver}"
        );
        assert_eq!(found.state, State::Ready);
        let cockroach = (driver == "cockroach").then_some(ServerFlavor::Cockroach);
        assert_eq!(found.profile.expected_flavor, cockroach);
    }
}

#[test]
fn another_database_is_listed_not_imported() {
    for driver in ["oracle", "mongo", "redshift"] {
        let found = read(&source(driver, "jdbc:x://u:S3cret@h/d"), None);
        assert_eq!(found.state, State::Refused(Refusal::Engine(driver.into())));
        assert_eq!(found.profile.name, "Shop");
        assert!(!format!("{found:?}").contains("S3cret"));
    }
}

#[test]
fn both_forms_of_the_driver_are_read() {
    let by_attribute = main(
        "",
        r#"<driver-ref ref="postgresql"/><jdbc-url>jdbc:postgresql://h/d</jdbc-url>"#,
    );
    let found = read(&by_attribute, Some(&local("")));
    assert_eq!(found.state, State::Ready);
}

#[test]
fn the_local_file_adds_user_tls_and_ssh() {
    let local = local(
        "<user-name>app</user-name>
         <ssh-properties><enabled>true</enabled><ssh-config-id>S</ssh-config-id></ssh-properties>
         <ssl-config><ca-cert>$USER_HOME$/ca.pem</ca-cert><client-cert>/c.pem</client-cert>
         <client-key>/c.key</client-key><enabled>true</enabled><mode>VERIFY_CA</mode></ssl-config>",
    );
    let main = main(
        "",
        "<driver-ref>postgresql</driver-ref><jdbc-url>jdbc:postgresql://h/d</jdbc-url>
         <user-name>older</user-name>",
    );
    let found = read(&main, Some(&local));
    assert_eq!(found.profile.user, "app");
    assert_eq!(found.state, State::Unticked(Caution::SshTunnel));
    let tls = &found.profile.tls;
    assert_eq!(tls.mode, TlsMode::VerifyCa);
    assert_eq!(tls.ca_path, Some("/home/me/ca.pem".into()));
    assert_eq!(tls.client_cert, Some("/c.pem".into()));
    assert_eq!(tls.client_key, Some("/c.key".into()));
}

#[test]
fn without_the_local_file_the_rest_is_read() {
    let main = main(
        "",
        "<driver-ref>postgresql</driver-ref><jdbc-url>jdbc:postgresql://h/d</jdbc-url>
         <user-name>app</user-name>",
    );
    // Missing, damaged, or without this data source.
    for local in [None, Some("<project"), Some("<project/>")] {
        let found = read(&main, local);
        assert_eq!(found.profile.user, "app");
        // It may have a tunnel, and TLS that is checked. Nobody knows.
        assert_eq!(found.state, State::Unticked(Caution::SettingsUnknown));
    }
    let file = source("sqlite.xerial", "jdbc:sqlite:/tmp/app.db");
    assert_eq!(read(&file, None).state, State::Ready);
}

#[test]
fn url_and_properties_are_judged_together() {
    let main = main(
        "",
        "<driver-ref>mysql.8</driver-ref><jdbc-url>jdbc:mysql://h/d?useSSL=true</jdbc-url>
         <driver-properties><property name=\"verifyServerCertificate\" value=\"true\"/></driver-properties>",
    );
    let found = read(&main, Some(&local("")));
    assert_eq!(found.profile.tls.mode, TlsMode::VerifyFull);
}

#[test]
fn settings_that_are_off_do_not_count() {
    let local = local(
        "<ssh-properties><enabled>false</enabled></ssh-properties>
         <ssl-config><enabled>false</enabled><mode>VERIFY_FULL</mode></ssl-config>",
    );
    let found = read(&postgres(), Some(&local));
    assert_eq!(
        (found.profile.tls.mode, found.state),
        (TlsMode::Prefer, State::Ready)
    );
}

#[test]
fn tls_without_a_mode_checks_everything() {
    let on = |mode: &str| {
        local(&format!(
            "<ssl-config><enabled>true</enabled>{mode}</ssl-config>"
        ))
    };
    let found = |mode: &str| read(&postgres(), Some(&on(mode)));
    assert_eq!(found("").profile.tls.mode, TlsMode::VerifyFull);
    assert_eq!(
        found("<mode>REQUIRE</mode>").profile.tls.mode,
        TlsMode::Require
    );
    assert_eq!(
        found("<mode>X</mode>").state,
        State::Refused(Refusal::UnknownTlsMode)
    );
}

#[test]
fn the_stricter_of_url_and_settings_counts() {
    let on = local("<ssl-config><enabled>true</enabled><mode>REQUIRE</mode></ssl-config>");
    let main = source("postgresql", "jdbc:postgresql://h/d?sslmode=verify-full");
    assert_eq!(read(&main, Some(&on)).profile.tls.mode, TlsMode::VerifyFull);
}

#[test]
fn driver_properties_count_like_parameters_of_the_url() {
    let main = main(
        "",
        r#"<driver-ref>postgresql</driver-ref><jdbc-url>jdbc:postgresql://h/d</jdbc-url>
           <driver-properties><property name="sslmode" value="require"/>
           <property name="password" value="S3cret"/><property name="foo" value="S3cret"/>
           </driver-properties>"#,
    );
    let found = read(&main, None);
    assert_eq!(found.profile.tls.mode, TlsMode::Require);
    assert_eq!(found.notes, [Note::Parameters(vec!["foo".into()])]);
    assert!(!format!("{found:?}").contains("S3cret"));
}

#[test]
fn folders_come_from_the_group() {
    let main = main(
        r#"group-name="Prod/EU" read-only="true""#,
        "<driver-ref>sqlite.xerial</driver-ref><jdbc-url>jdbc:sqlite:/a.db</jdbc-url>",
    );
    let profile = read(&main, None).profile;
    assert_eq!(profile.folder.as_deref(), Some("Prod/EU"));
    assert!(profile.read_only);
    assert_eq!(profile.sqlite.unwrap().open_mode, SqliteOpenMode::ReadOnly);
}

#[test]
fn read_only_is_an_element_too() {
    let main = main(
        "",
        "<driver-ref>postgresql</driver-ref><read-only>true</read-only>
         <jdbc-url>jdbc:postgresql://h/d</jdbc-url>",
    );
    assert!(read(&main, None).profile.read_only);
}

#[test]
fn paths_with_a_variable_are_filled_in() {
    let file = |url: &str, places: &Places| {
        read_datagrip(&source("sqlite.xerial", url), None, places)
            .unwrap()
            .remove(0)
    };
    let home = file("jdbc:sqlite:$USER_HOME$/a.db", &places());
    // As paths: Windows puts its own separator between the folder and the rest.
    assert_eq!(Path::new(&home.address), Path::new("/home/me/a.db"));
    let in_project = "jdbc:sqlite:$PROJECT_DIR$/a.db";
    assert_eq!(
        file(in_project, &places()).state,
        State::Refused(Refusal::Variable)
    );
    let project = Places {
        project: Some("/code/shop".into()),
        ..places()
    };
    let in_project = file(in_project, &project).address;
    assert_eq!(Path::new(&in_project), Path::new("/code/shop/a.db"));
    let other = file("jdbc:sqlite:$APPLICATION_HOME_DIR$/a.db", &project);
    assert_eq!(other.state, State::Refused(Refusal::Variable));
}

#[test]
fn a_data_source_without_a_url_is_refused() {
    let found = read(&main("", "<driver-ref>postgresql</driver-ref>"), None);
    assert_eq!(found.state, State::Refused(Refusal::NoAddress));
}

#[test]
fn two_entries_with_one_uuid_are_both_listed() {
    let one = r#"<data-source name="A" uuid="u"><driver-ref>oracle</driver-ref></data-source>"#;
    let file = format!("<project>{one}{one}</project>");
    assert_eq!(read_datagrip(&file, None, &places()).unwrap().len(), 2);
}

#[test]
fn a_file_that_cannot_be_read_says_so() {
    let error = |text: &str| read_datagrip(text, None, &places()).unwrap_err();
    assert_eq!(error("<project><data-source"), Unreadable::Damaged);
    assert_eq!(error("<project/>"), Unreadable::NotRecognised);
    // A document type can pull in other files or grow without end.
    let entity = r#"<!DOCTYPE a [<!ENTITY x "y">]><project><data-source name="&x;"/></project>"#;
    assert_eq!(error(entity), Unreadable::Damaged);
}

#[test]
fn a_file_nested_without_end_does_not_bring_the_app_down() {
    let deep = format!("<project>{}", "<a>".repeat(200_000));
    assert!(read_datagrip(&deep, None, &places()).is_err());
}

#[test]
fn the_user_of_the_file_counts_over_the_one_in_the_url() {
    let main = main(
        "",
        "<driver-ref>postgresql</driver-ref><user-name>app</user-name>
         <jdbc-url>jdbc:postgresql://h/d?user=other</jdbc-url>",
    );
    assert_eq!(read(&main, None).profile.user, "app");
}

proptest! {
    #[test]
    fn no_text_makes_the_reader_panic(text in "\\PC{0,80}", inside in "[a-z<>/=\"& -]{0,60}") {
        let _ = read_datagrip(&text, Some(&text), &places());
        let _ = read_datagrip(&main("", &inside), Some(&local(&inside)), &places());
    }
}
