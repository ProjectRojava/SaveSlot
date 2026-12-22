//! `mysqldump`/`mysql` and `mariadb-dump`/`mariadb` (16i, ADR-086): which file to run, what it
//! says about itself, the option file that carries the account, and the command lines. Pure
//! decisions only; `saveslot-pg::tools` writes the file and runs the program.

use std::path::PathBuf;

use crate::mysql::is_socket_path;
use crate::pg_tools::{Chosen, Content, Found, Os, Version, words};
use crate::profile::{ConnectionProfile, TlsMode};
use crate::{CoreError, MySqlFlavor};

/// A client program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MyTool {
    Dump,
    Client,
}

impl MyTool {
    /// `mysqldump` or `mariadb-dump`, `mysql` or `mariadb`; `.exe` on Windows.
    pub fn file_name(self, flavor: MySqlFlavor, windows: bool) -> String {
        let base = match (self, flavor) {
            (MyTool::Dump, MySqlFlavor::MySql) => "mysqldump",
            (MyTool::Client, MySqlFlavor::MySql) => "mysql",
            (MyTool::Dump, MySqlFlavor::MariaDb) => "mariadb-dump",
            (MyTool::Client, MySqlFlavor::MariaDb) => "mariadb",
        };
        if windows {
            format!("{base}.exe")
        } else {
            base.to_owned()
        }
    }
}

/// Environment variables the tools must not inherit: they would override the connection (or carry
/// a password).
pub const CLEARED_ENV: &[&str] = &[
    "MYSQL_PWD",
    "MYSQL_HOST",
    "MYSQL_TCP_PORT",
    "MYSQL_UNIX_PORT",
    "MYSQL_HOME",
    "USER_MYSQL_PWD",
];
/// Where the tools look for a saved login path; pointed at nothing so none is read.
pub const LOGIN_FILE_ENV: &str = "MYSQL_TEST_LOGIN_FILE";

/// The version in `--version` output (after `Distrib`, else `from`, else `Ver`), when the program
/// is `flavor`'s.
pub fn parse_version(flavor: MySqlFlavor, text: &str) -> Option<Version> {
    if text.contains("MariaDB") != (flavor == MySqlFlavor::MariaDb) {
        return None;
    }
    let after = |mark: &str| text.split_once(mark).map(|(_, rest)| rest.trim_start());
    let rest = after("Distrib ")
        .or_else(|| after(" from "))
        .or_else(|| after("Ver "))?;
    crate::pg_tools::parse_version(rest.split([',', ' ']).next()?)
}

/// Where installers put the programs, as patterns whose `*` stands for one directory name.
pub fn known_locations(os: Os) -> &'static [&'static str] {
    match os {
        Os::MacOs => &[
            "/opt/homebrew/opt/mysql*/bin",
            "/opt/homebrew/opt/mariadb*/bin",
            "/opt/homebrew/bin",
            "/usr/local/mysql/bin",
            "/usr/local/opt/mysql*/bin",
            "/usr/local/bin",
        ],
        Os::Linux => &["/usr/bin", "/usr/local/bin", "/usr/local/mysql/bin"],
        Os::Windows => &[
            "C:\\Program Files\\MySQL\\*\\bin",
            "C:\\Program Files\\MariaDB *\\bin",
        ],
    }
}

/// The tool to use: the newest one as new as the server, else the newest with a warning.
pub fn choose(
    flavor: MySqlFlavor,
    tool: MyTool,
    found: &[Found],
    server: Option<Version>,
) -> Option<Chosen> {
    let newest = |it: &mut dyn Iterator<Item = &Found>| it.max_by_key(|f| f.version).cloned();
    let fits = |f: &&Found| server.is_none_or(|s| f.version >= s);
    if let Some(found) = newest(&mut found.iter().filter(fits)) {
        return Some(Chosen {
            found,
            warning: None,
        });
    }
    newest(&mut found.iter()).map(|found| {
        let warning = server.map(|s| {
            format!(
                "{} {} is older than the server ({s}). It may refuse to run or leave objects out. \
                 Install newer client tools, or choose their folder in Settings.",
                tool.file_name(flavor, false),
                found.version
            )
        });
        Chosen { found, warning }
    })
}

/// A value of an option file, quoted and escaped as the client programs read it.
fn option_value(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 2);
    out.push('"');
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The temporary option file: the account, and nothing else.
pub fn option_file(user: &str, password: Option<&str>) -> String {
    let mut out = format!("[client]\nuser={}\n", option_value(user));
    if let Some(p) = password {
        out.push_str(&format!("password={}\n", option_value(p)));
    }
    out
}

/// Where and how to connect. `forwarder` is the local port of a proxied connection. The account
/// is never an argument: it travels in the option file.
pub fn connection_args(
    p: &ConnectionProfile,
    flavor: MySqlFlavor,
    forwarder: Option<u16>,
) -> Result<Vec<String>, CoreError> {
    if is_socket_path(&p.host) {
        return Ok(vec![
            "--protocol=SOCKET".into(),
            format!("--socket={}", p.host),
        ]);
    }
    let mode = p.tls.mode;
    if forwarder.is_some() && mode == TlsMode::VerifyFull {
        return Err(CoreError::Invalid(
            "these tools cannot check the server's name through a proxy: connect directly, or \
             use \"verify CA\""
                .into(),
        ));
    }
    let (host, port) = match forwarder {
        Some(port) => ("127.0.0.1", port),
        None => (p.host.as_str(), p.port),
    };
    let mut args = vec![
        "--protocol=TCP".to_owned(),
        format!("--host={host}"),
        format!("--port={port}"),
    ];
    let flags: &[&str] = match (flavor, mode) {
        (MySqlFlavor::MySql, TlsMode::Disable) => &["--ssl-mode=DISABLED"],
        (MySqlFlavor::MySql, TlsMode::Prefer) => &["--ssl-mode=PREFERRED"],
        (MySqlFlavor::MySql, TlsMode::Require) => &["--ssl-mode=REQUIRED"],
        (MySqlFlavor::MySql, TlsMode::VerifyCa) => &["--ssl-mode=VERIFY_CA"],
        (MySqlFlavor::MySql, TlsMode::VerifyFull) => &["--ssl-mode=VERIFY_IDENTITY"],
        (MySqlFlavor::MariaDb, TlsMode::Disable) => &["--skip-ssl"],
        (MySqlFlavor::MariaDb, TlsMode::Prefer) => &["--skip-ssl-verify-server-cert"],
        (MySqlFlavor::MariaDb, TlsMode::Require) => &["--ssl", "--skip-ssl-verify-server-cert"],
        // MariaDB has no "CA only" switch: it checks the name too, which is stricter.
        (MySqlFlavor::MariaDb, TlsMode::VerifyCa | TlsMode::VerifyFull) => {
            &["--ssl", "--ssl-verify-server-cert"]
        }
    };
    args.extend(flags.iter().map(|f| (*f).to_owned()));
    if mode != TlsMode::Disable {
        let paths = [
            ("--ssl-ca", &p.tls.ca_path),
            ("--ssl-cert", &p.tls.client_cert),
            ("--ssl-key", &p.tls.client_key),
        ];
        for (flag, path) in paths {
            if let Some(path) = path {
                args.push(format!("{flag}={}", path.display()));
            }
        }
    }
    Ok(args)
}

/// Options an extra argument may not set, since the connection and the dialog decide them.
const RESERVED: &[&str] = &[
    "password",
    "host",
    "port",
    "user",
    "socket",
    "protocol",
    "defaults-file",
    "defaults-extra-file",
    "defaults-group-suffix",
    "no-defaults",
    "login-path",
    "result-file",
];

/// The extra arguments of the dialog. Short options that take a value, and anything that could
/// name the account, the server or a file read or written, are refused; the programs accept
/// shortened and `--loose-` spellings, so those are too.
fn extra_args(text: &str) -> Result<Vec<String>, CoreError> {
    let out = words(text)?;
    for a in &out {
        let refused = if let Some(long) = a.strip_prefix("--") {
            let name = long.split('=').next().unwrap_or("").replace('_', "-");
            let name = name.strip_prefix("loose-").unwrap_or(&name);
            name.len() >= 3 && RESERVED.iter().any(|r| r.starts_with(name))
        } else if let Some(short) = a.strip_prefix('-') {
            short.len() > 1 || matches!(short, "p" | "h" | "u" | "P" | "S" | "r")
        } else {
            false
        };
        if refused {
            return Err(CoreError::Invalid(format!(
                "{} cannot be given as an extra argument: write options in their long form, and \
                 leave the connection and the file to SaveSlot",
                a.split('=').next().unwrap_or(a)
            )));
        }
    }
    Ok(out)
}

/// What to dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MyDumpOptions {
    pub path: PathBuf,
    pub content: Content,
    pub single_transaction: bool,
    pub routines: bool,
    pub triggers: bool,
    pub events: bool,
    /// Only these tables; all when empty.
    pub tables: Vec<String>,
    pub exclude_tables: Vec<String>,
    pub extra: String,
}

impl MyDumpOptions {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            content: Content::All,
            single_transaction: true,
            routines: true,
            triggers: true,
            events: true,
            tables: Vec::new(),
            exclude_tables: Vec::new(),
            extra: String::new(),
        }
    }
}

/// A name given as a positional argument; `--` before it keeps it from being read as an option.
fn name(n: &str) -> Result<String, CoreError> {
    if n.is_empty() || n.contains('\0') {
        return Err(CoreError::Invalid(
            "a database or table needs a name".into(),
        ));
    }
    Ok(n.to_owned())
}

/// The arguments of a dump of `database`, after the connection's.
pub fn dump_args(
    o: &MyDumpOptions,
    flavor: MySqlFlavor,
    database: &str,
) -> Result<Vec<String>, CoreError> {
    let mut args = vec![
        format!("--result-file={}", o.path.display()),
        // Binary values as hex, so the file survives any editor and character set.
        "--hex-blob".to_owned(),
    ];
    if flavor == MySqlFlavor::MySql {
        // Both need privileges an ordinary account lacks, and belong to the server, not the data.
        args.push("--set-gtid-purged=OFF".into());
        args.push("--no-tablespaces".into());
    }
    if o.single_transaction {
        args.push("--single-transaction".into());
    }
    match o.content {
        Content::All => {}
        Content::SchemaOnly => args.push("--no-data".into()),
        Content::DataOnly => args.push("--no-create-info".into()),
    }
    if o.routines {
        args.push("--routines".into());
    }
    args.push(if o.triggers {
        "--triggers".into()
    } else {
        "--skip-triggers".into()
    });
    if o.events {
        args.push("--events".into());
    }
    for t in &o.exclude_tables {
        args.push(format!("--ignore-table={database}.{}", name(t)?));
    }
    args.extend(extra_args(&o.extra)?);
    args.push("--".into());
    args.push(name(database)?);
    for t in &o.tables {
        args.push(name(t)?);
    }
    Ok(args)
}

/// The arguments of the client restoring a SQL file, sent on its input, into `database`.
/// `--binary-mode` also turns off the client's own commands, `\!` (run a program) among them.
pub fn restore_args(database: &str) -> Result<Vec<String>, CoreError> {
    Ok(vec!["--binary-mode".into(), "--".into(), name(database)?])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::ConnectionProfile;

    #[test]
    fn each_server_flavor_has_its_own_programs_and_versions() {
        use MySqlFlavor::{MariaDb, MySql};
        assert_eq!(MyTool::Dump.file_name(MySql, false), "mysqldump");
        assert_eq!(MyTool::Client.file_name(MySql, true), "mysql.exe");
        assert_eq!(MyTool::Dump.file_name(MariaDb, false), "mariadb-dump");
        assert_eq!(MyTool::Client.file_name(MariaDb, false), "mariadb");
        let v = |major, minor| Some(Version { major, minor });
        let oracle = "mysqldump  Ver 8.4.3 for Linux on x86_64 (MySQL Community Server - GPL)";
        let debian = "mariadb-dump from 11.8.2-MariaDB, client 10.19 for debian-linux-gnu";
        let older = "mysqldump  Ver 10.19 Distrib 10.11.6-MariaDB, for debian-linux-gnu";
        assert_eq!(parse_version(MySql, oracle), v(8, 4));
        assert_eq!(parse_version(MariaDb, debian), v(11, 8));
        assert_eq!(parse_version(MariaDb, older), v(10, 11));
        // MariaDB installs its programs under MySQL's names too; they take other options.
        assert_eq!(parse_version(MySql, older), None);
        assert_eq!(parse_version(MySql, "not a version"), None);
    }

    #[test]
    fn the_newest_tool_as_new_as_the_server_is_chosen_and_an_older_one_is_warned_about() {
        let found = |major, minor| Found {
            path: format!("/t/{major}.{minor}/mysqldump").into(),
            version: Version { major, minor },
        };
        let server = Some(Version { major: 8, minor: 4 });
        let all = [found(8, 0), found(8, 4), found(9, 0)];
        let chosen = choose(MySqlFlavor::MySql, MyTool::Dump, &all, server).unwrap();
        assert_eq!(chosen.found.version, Version { major: 9, minor: 0 });
        assert_eq!(chosen.warning, None);
        let chosen = choose(MySqlFlavor::MySql, MyTool::Dump, &all[..1], server).unwrap();
        assert!(
            chosen
                .warning
                .is_some_and(|w| w.contains("older than the server"))
        );
        assert_eq!(choose(MySqlFlavor::MySql, MyTool::Dump, &[], server), None);
    }

    #[test]
    fn the_option_file_keeps_quotes_backslashes_and_line_breaks_in_their_value() {
        assert_eq!(
            option_file("app", Some("a\"b\\c\nd#e")),
            "[client]\nuser=\"app\"\npassword=\"a\\\"b\\\\c\\nd#e\"\n"
        );
        assert_eq!(option_file("app", None), "[client]\nuser=\"app\"\n");
    }

    fn profile(url: &str, tls: TlsMode) -> ConnectionProfile {
        let (mut p, _) = ConnectionProfile::from_url(url).unwrap();
        p.tls.mode = tls;
        p
    }

    #[test]
    fn connection_arguments_never_carry_the_account_and_keep_the_tls_promise() {
        let p = profile(
            "mysql://app:pw@db.example.com:3307/shop",
            TlsMode::VerifyFull,
        );
        let my = connection_args(&p, MySqlFlavor::MySql, None).unwrap();
        assert_eq!(
            my,
            [
                "--protocol=TCP",
                "--host=db.example.com",
                "--port=3307",
                "--ssl-mode=VERIFY_IDENTITY"
            ]
        );
        let maria = connection_args(&p, MySqlFlavor::MariaDb, None).unwrap();
        assert_eq!(&maria[3..], ["--ssl", "--ssl-verify-server-cert"]);
        let p = profile("mysql://app@localhost/shop", TlsMode::Require);
        let maria = connection_args(&p, MySqlFlavor::MariaDb, None).unwrap();
        assert_eq!(&maria[3..], ["--ssl", "--skip-ssl-verify-server-cert"]);
        // Through a local forwarder the name on the certificate cannot be checked.
        let p = profile("mysql://app@db/shop", TlsMode::VerifyFull);
        assert!(connection_args(&p, MySqlFlavor::MySql, Some(4000)).is_err());
        let p = profile("mysql://app@db/shop", TlsMode::Disable);
        assert_eq!(
            connection_args(&p, MySqlFlavor::MySql, Some(4000)).unwrap(),
            [
                "--protocol=TCP",
                "--host=127.0.0.1",
                "--port=4000",
                "--ssl-mode=DISABLED"
            ]
        );
    }

    #[test]
    fn dump_arguments_name_the_file_the_content_and_the_database_last() {
        let mut o = MyDumpOptions::new("/tmp/out.sql".into());
        assert_eq!(
            dump_args(&o, MySqlFlavor::MySql, "shop").unwrap(),
            [
                "--result-file=/tmp/out.sql",
                "--hex-blob",
                "--set-gtid-purged=OFF",
                "--no-tablespaces",
                "--single-transaction",
                "--routines",
                "--triggers",
                "--events",
                "--",
                "shop"
            ]
        );
        o.content = Content::DataOnly;
        o.single_transaction = false;
        o.routines = false;
        o.triggers = false;
        o.events = false;
        o.tables = vec!["orders".into()];
        o.exclude_tables = vec!["log".into()];
        o.extra = "--add-drop-table".into();
        assert_eq!(
            dump_args(&o, MySqlFlavor::MariaDb, "shop").unwrap(),
            [
                "--result-file=/tmp/out.sql",
                "--hex-blob",
                "--no-create-info",
                "--skip-triggers",
                "--ignore-table=shop.log",
                "--add-drop-table",
                "--",
                "shop",
                "orders"
            ]
        );
        assert_eq!(
            restore_args("shop").unwrap(),
            ["--binary-mode", "--", "shop"]
        );
    }

    #[test]
    fn extra_arguments_cannot_replace_the_connection_or_carry_a_password() {
        for bad in [
            "--password=x",
            "--password",
            "-px",
            "--passw=x",
            "--loose-password=x",
            "-h other",
            "--host=other",
            "-u root",
            "-P 1",
            "--socket=/s",
            "--defaults-extra-file=/e",
            "--defaults_file=/e",
            "--no-defaults",
            "--result-file=/elsewhere",
            "-fpx",
        ] {
            let mut o = MyDumpOptions::new("/tmp/out.sql".into());
            o.extra = bad.into();
            assert!(dump_args(&o, MySqlFlavor::MySql, "shop").is_err(), "{bad}");
        }
        let mut o = MyDumpOptions::new("/tmp/out.sql".into());
        o.extra = "--skip-comments --where=\"id > 1\" -f".into();
        assert!(dump_args(&o, MySqlFlavor::MySql, "shop").is_ok());
    }
}
