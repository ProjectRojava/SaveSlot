use std::fs;
use std::path::PathBuf;

use rusqlite::Connection;
use saveslot_core::foreign::{Refusal, State};
use tempfile::{TempDir, tempdir};

use super::*;

/// Put wherever a format has room for a password, and looked for in all that comes out.
const SECRET: &str = "S3cretMarker";

/// The table as Beekeeper Studio makes it, as far as it matters here.
const TABLES: &str = "
    CREATE TABLE saved_connection (
        id INTEGER PRIMARY KEY, name varchar, connectionType varchar, host varchar, port integer,
        username varchar, defaultDatabase varchar, password varchar, url varchar,
        socketPath varchar, socketPathEnabled boolean DEFAULT 0, ssl boolean DEFAULT 0,
        sslCaFile varchar, sslCertFile varchar, sslKeyFile varchar,
        sslRejectUnauthorized boolean DEFAULT 1, sshEnabled boolean DEFAULT 0,
        sshPassword varchar, sshKeyfilePassword varchar, sshBastionPassword varchar,
        sshBastionKeyfilePassword varchar, azureAuthOptions text, iamAuthOptions text,
        surrealDbOptions text, readOnlyMode boolean DEFAULT 0, labelColor varchar,
        options text DEFAULT '{}', connectionFolderId integer, workspaceId integer DEFAULT -1);
    CREATE TABLE connection_folder (id INTEGER PRIMARY KEY, name varchar, parentId integer);
    INSERT INTO connection_folder VALUES (1, 'Prod', NULL), (2, 'EU', 1);";

fn beekeeper(path: &Path) -> Connection {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(TABLES).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO saved_connection (name, connectionType, host, port, username, defaultDatabase,
             password, url, sshPassword, iamAuthOptions, connectionFolderId)
         VALUES ('Shop', 'postgresql', 'h', 5433, 'app', 'd',
             '{SECRET}', '{SECRET}', '{SECRET}', '{SECRET}', 2)"
    ))
    .unwrap();
    conn
}

fn read(path: &Path) -> Result<(Tool, Vec<Found>), ForeignError> {
    read_foreign(path, Path::new("/home/me"))
}

fn one(path: &Path) -> Found {
    let (_, mut found) = read(path).unwrap();
    assert_eq!(found.len(), 1);
    found.remove(0)
}

#[test]
fn a_beekeeper_database_is_read() {
    let d = tempdir().unwrap();
    let path = d.path().join("app.db");
    beekeeper(&path);
    let found = one(&path);
    assert_eq!(
        (found.address.as_str(), found.state),
        ("h:5433/d", State::Ready)
    );
    assert_eq!(found.profile.user, "app");
    assert_eq!(found.profile.folder.as_deref(), Some("Prod/EU"));
}

/// A view can run for ever.
#[test]
fn a_view_in_place_of_a_table_is_not_read() {
    let d = tempdir().unwrap();
    let path = d.path().join("app.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE VIEW saved_connection AS SELECT 1 AS id, 'a' AS name,
             'postgresql' AS connectionType, 'h' AS host",
    )
    .unwrap();
    assert!(matches!(read(&path), Err(ForeignError::NotRecognised)));

    let path = d.path().join("folders.db");
    let conn = beekeeper(&path);
    conn.execute_batch(
        "DROP TABLE connection_folder;
         CREATE VIEW connection_folder AS SELECT 2 AS id, 'View' AS name, NULL AS parentId",
    )
    .unwrap();
    assert_eq!(one(&path).profile.folder, None);
}

#[test]
fn encrypted_columns_are_not_asked_for() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(TABLES).unwrap();
    let mut statement = conn
        .prepare("SELECT name FROM pragma_table_info('saved_connection')")
        .unwrap();
    let columns: Vec<String> = statement
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let query = app_db::query(&columns);
    assert!(query.contains("\"defaultDatabase\""), "{query}");
    let lower = query.to_lowercase();
    for word in ["password", "url", "authoptions", "surrealdb", "*"] {
        assert!(!lower.contains(word), "{word}: {query}");
    }
}

#[test]
fn an_older_database_has_fewer_columns() {
    let d = tempdir().unwrap();
    let path = d.path().join("app.db");
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE saved_connection (id INTEGER PRIMARY KEY, name varchar,
                 connectionType varchar, host varchar, port integer, username varchar,
                 defaultDatabase varchar, ssl boolean);
             INSERT INTO saved_connection VALUES (1, 'Old', 'mysql', 'h', NULL, NULL, NULL, 1);",
        )
        .unwrap();
    let found = one(&path);
    assert_eq!(
        (found.address.as_str(), found.state),
        ("h:3306/", State::Ready)
    );
}

#[test]
fn a_running_beekeeper_is_read_and_left_alone() {
    let d = tempdir().unwrap();
    let path = d.path().join("app.db");
    let open = beekeeper(&path);
    open.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
         INSERT INTO saved_connection (name, connectionType, host) VALUES ('New', 'mysql', 'n');",
    )
    .unwrap();
    let log = d.path().join("app.db-wal");
    let bytes = || (fs::read(&path).unwrap(), fs::read(&log).unwrap());
    let before = bytes();
    assert!(!before.1.is_empty());
    let (_, found) = read(&path).unwrap();
    assert!(found.iter().any(|f| f.profile.name == "New"));
    assert_eq!(bytes(), before);
    drop(open);
}

#[test]
fn another_sqlite_file_is_not_recognised() {
    let d = tempdir().unwrap();
    let path = d.path().join("x.db");
    Connection::open(&path)
        .unwrap()
        .execute_batch("CREATE TABLE t (a)")
        .unwrap();
    assert!(matches!(read(&path), Err(ForeignError::NotRecognised)));
}

#[test]
fn a_damaged_database_says_so() {
    let d = tempdir().unwrap();
    let path = d.path().join("app.db");
    fs::write(
        &path,
        [b"SQLite format 3\0".as_slice(), &[7; 5000]].concat(),
    )
    .unwrap();
    assert!(matches!(read(&path), Err(ForeignError::Damaged)));
}

#[test]
fn a_file_that_is_too_large_is_refused() {
    let d = tempdir().unwrap();
    for (start, size) in [
        (b"SQLite format 3\0".as_slice(), app_db::MAX_DATABASE + 1),
        (b"{", crate::MAX_TEXT_FILE + 1),
    ] {
        let path = d.path().join("large");
        fs::write(&path, start).unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(size)
            .unwrap();
        assert!(matches!(read(&path), Err(ForeignError::TooLarge)));
    }
}

const DBEAVER: &str = r#"{"connections":{"a":{"driver":"postgres-jdbc","name":"Shop",
    "configuration":{"host":"h","database":"d"}}}}"#;
const DATAGRIP: &str = r#"<project><data-source name="Shop" uuid="u"><driver-ref>postgresql</driver-ref>
    <jdbc-url>jdbc:postgresql://h/d</jdbc-url></data-source></project>"#;
const DATAGRIP_LOCAL: &str =
    r#"<project><data-source uuid="u"><user-name>app</user-name></data-source></project>"#;

#[test]
fn the_content_says_which_tool() {
    let d = tempdir().unwrap();
    let write = |name: &str, text: &[u8]| {
        let path = d.path().join(name);
        fs::write(&path, text).unwrap();
        path
    };
    let tool = |path: &Path| read(path).unwrap().0;
    assert_eq!(tool(&write("a.txt", DBEAVER.as_bytes())), Tool::DBeaver);
    let marked = [b"\xef\xbb\xbf\n ".as_slice(), DBEAVER.as_bytes()].concat();
    assert_eq!(tool(&write("b.txt", &marked)), Tool::DBeaver);
    assert_eq!(tool(&write("c.txt", DATAGRIP.as_bytes())), Tool::DataGrip);
    let database = d.path().join("d.txt");
    beekeeper(&database);
    assert_eq!(tool(&database), Tool::BeekeeperStudio);
    for text in ["", "hello", "\0\u{1}"] {
        assert!(matches!(
            read(&write("e", text.as_bytes())),
            Err(ForeignError::NotRecognised)
        ));
    }
    // DBeaver encrypts the whole file of a protected project, under its own name.
    let encrypted = write("data-sources.json", &[0x9c, 0x01, 0xff, 0x7b]);
    assert!(matches!(read(&encrypted), Err(ForeignError::Encrypted)));
}

#[test]
fn picking_the_local_file_reads_the_one_beside_it() {
    let d = tempdir().unwrap();
    let local = d.path().join("dataSources.local.xml");
    fs::write(&local, DATAGRIP_LOCAL).unwrap();
    assert!(matches!(read(&local), Err(ForeignError::NotRecognised)));
    let main = d.path().join("dataSources.xml");
    fs::write(&main, DATAGRIP).unwrap();
    for path in [&local, &main] {
        assert_eq!(one(path).profile.user, "app");
    }
}

#[test]
fn a_project_file_knows_its_project() {
    let d = tempdir().unwrap();
    fs::create_dir(d.path().join(".idea")).unwrap();
    fs::write(d.path().join("a.db"), "").unwrap();
    let path = d.path().join(".idea/dataSources.xml");
    let text = r#"<project><data-source name="A"><driver-ref>sqlite.xerial</driver-ref>
        <jdbc-url>jdbc:sqlite:$PROJECT_DIR$/a.db</jdbc-url></data-source></project>"#;
    fs::write(&path, text).unwrap();
    let found = one(&path);
    assert_eq!(found.state, State::Ready);
    assert_eq!(found.address, d.path().join("a.db").display().to_string());
}

/// A folder of that name cannot be read as a file, so an attempt would show as another error.
#[test]
fn the_credentials_file_is_never_opened() {
    let d = tempdir().unwrap();
    for name in ["credentials-config.json", "Credentials-Config.JSON", ".key"] {
        let path = d.path().join(name);
        let _ = fs::create_dir(&path);
        assert!(
            matches!(read(&path), Err(ForeignError::Credentials)),
            "{name}"
        );
    }
}

#[test]
fn missing_files_refuse_their_row() {
    let d = tempdir().unwrap();
    let there = d.path().join("there");
    fs::write(&there, "x").unwrap();
    let missing = d.path().join("missing");
    let state = |driver: &str, database: &Path, ca: &Path, key: &Path| {
        let file = serde_json::json!({ "connections": { "a": {
            "name": "A", "driver": driver,
            "configuration": { "host": "h", "database": database, "handlers": { "postgre_ssl": {
                "enabled": true, "properties": {
                    "ssl.ca.cert": ca, "ssl.client.cert": there, "ssl.client.key": key,
                } } } },
        } } });
        let path = d.path().join("f.json");
        fs::write(&path, file.to_string()).unwrap();
        one(&path).state
    };
    let gone = |path: &Path| State::Refused(Refusal::MissingFile(path.to_owned()));
    assert_eq!(
        state("postgres-jdbc", Path::new("d"), &there, &there),
        State::Ready
    );
    assert_eq!(
        state("postgres-jdbc", Path::new("d"), &missing, &there),
        gone(&missing)
    );
    assert_eq!(
        state("postgres-jdbc", Path::new("d"), &there, &missing),
        gone(&missing)
    );
    assert_eq!(state("sqlite_jdbc", &there, &there, &there), State::Ready);
    assert_eq!(
        state("sqlite_jdbc", &missing, &there, &there),
        gone(&missing)
    );
    // Relative to a folder only the other tool knows.
    let relative = Path::new("Cargo.toml");
    assert!(relative.exists());
    assert_eq!(
        state("sqlite_jdbc", relative, &there, &there),
        gone(relative)
    );
}

#[test]
fn a_marker_password_is_nowhere() {
    let d = tempdir().unwrap();
    let url = format!("jdbc:postgresql://u:{SECRET}@h/d?password={SECRET}&amp;x={SECRET}");
    let dbeaver = format!(
        r#"{{"connections":{{"a":{{"driver":"postgres-jdbc","name":"A","configuration":{{
            "url":"{url}","configurationType":"URL","password":"{SECRET}",
            "properties":{{"password":"{SECRET}"}},
            "handlers":{{"socks_proxy":{{"enabled":true,"password":"{SECRET}","properties":{{
                "socks-host":"p","socks-port":"1","socks-password":"{SECRET}"}}}}}}
        }}}}}}}}"#
    );
    let datagrip = format!(
        r#"<project><data-source name="A" uuid="u"><driver-ref>postgresql</driver-ref>
            <jdbc-url>{url}</jdbc-url><driver-properties>
            <property name="password" value="{SECRET}"/></driver-properties></data-source></project>"#
    );
    let broken = dbeaver.replace("@h/d", "@h:x/d");
    let cut = &dbeaver[..dbeaver.len() - 3];
    for text in [
        dbeaver.as_str(),
        &datagrip,
        &broken,
        cut,
        &datagrip[..datagrip.len() - 3],
    ] {
        let path = d.path().join("f");
        fs::write(&path, text).unwrap();
        let result = read(&path);
        assert!(!format!("{result:?}").contains(SECRET), "{result:?}");
        if let Err(e) = result {
            assert!(!e.to_string().contains(SECRET));
        }
    }
    let path = d.path().join("app.db");
    beekeeper(&path);
    assert!(!format!("{:?}", read(&path)).contains(SECRET));
}

#[test]
fn reading_changes_nothing() {
    let d = tempdir().unwrap();
    fs::write(d.path().join("a.json"), DBEAVER).unwrap();
    fs::write(d.path().join("dataSources.xml"), DATAGRIP).unwrap();
    beekeeper(&d.path().join("app.db"))
        .execute_batch("PRAGMA journal_mode = WAL")
        .unwrap();
    let state = || {
        let mut files: Vec<_> = fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .map(|p| {
                (
                    fs::read(&p).unwrap(),
                    fs::metadata(&p).unwrap().modified().unwrap(),
                    p,
                )
            })
            .collect();
        files.sort_by(|a, b| a.2.cmp(&b.2));
        files
    };
    let before = state();
    assert_eq!(before.len(), 3);
    for (_, _, path) in &before {
        read(path).unwrap();
    }
    assert_eq!(state(), before);
}

/// A made-up home, with everything below one folder.
fn home() -> (TempDir, ForeignRoots) {
    let d = tempdir().unwrap();
    let roots = ForeignRoots {
        home: d.path().to_owned(),
        config: d.path().join("config"),
        data: d.path().join("data"),
    };
    (d, roots)
}

fn put(path: PathBuf) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "x").unwrap();
    path
}

#[test]
fn the_usual_places_are_found() {
    let (_d, roots) = home();
    let beekeeper = put(roots.config.join("beekeeper-studio/app.db"));
    let grip = roots.config.join("JetBrains/DataGrip2025.2");
    let global = put(grip.join("options/dataSources.xml"));
    let project = put(grip.join("projects/shop/.idea/dataSources.xml"));
    let workspace = roots.data.join("DBeaverData/workspace6");
    let general = put(workspace.join("General/.dbeaver/data-sources.json"));
    let second = put(workspace.join("General/.dbeaver/data-sources-2.json"));
    put(workspace.join("General/.dbeaver/credentials-config.json"));
    put(workspace.join(".metadata/x"));
    let found: Vec<_> = find_foreign(&roots)
        .into_iter()
        .map(|f| (f.tool, f.label, f.path))
        .collect();
    let expected = [
        (Tool::DBeaver, "General", second),
        (Tool::DBeaver, "General", general),
        (Tool::DataGrip, "2025.2", global),
        (Tool::DataGrip, "shop", project),
        (Tool::BeekeeperStudio, "", beekeeper),
    ];
    assert_eq!(found, expected.map(|(t, l, p)| (t, l.to_owned(), p)));
}

#[test]
fn the_newest_datagrip_is_used() {
    let (_d, roots) = home();
    for version in [
        "DataGrip2025.2",
        "DataGrip2025.10",
        "DataGrip2024.3",
        "DataGripX",
        "PyCharm2026.1",
    ] {
        put(roots
            .config
            .join("JetBrains")
            .join(version)
            .join("options/dataSources.xml"));
    }
    let labels: Vec<_> = find_foreign(&roots).into_iter().map(|f| f.label).collect();
    assert_eq!(labels, ["2025.10"]);
}

#[test]
fn nothing_installed_finds_nothing() {
    let (_d, roots) = home();
    assert_eq!(find_foreign(&roots), []);
}

#[cfg(target_os = "linux")]
#[test]
fn flatpak_and_snap_are_found() {
    let (_d, roots) = home();
    let app = roots.home.join(".var/app");
    let project = "DBeaverData/workspace6/General/.dbeaver/data-sources.json";
    let expected = [
        put(app.join("io.dbeaver.DBeaverCommunity/data").join(project)),
        put(app.join(
            "com.jetbrains.DataGrip/config/JetBrains/DataGrip2025.2/options/dataSources.xml",
        )),
        put(app.join("io.beekeeperstudio.Studio/config/beekeeper-studio/app.db")),
        put(roots
            .home
            .join("snap/beekeeper-studio/current/.config/beekeeper-studio/app.db")),
    ];
    let found: Vec<_> = find_foreign(&roots).into_iter().map(|f| f.path).collect();
    assert_eq!(found, expected);
}
