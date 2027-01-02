//! Connection profiles: model, validation and `postgres://` URL parse/format.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::error::CoreError;
use crate::model::ServerFlavor;
use crate::session_options::SessionOptions;
use crate::workspace::RelPath;

pub const DEFAULT_PG_PORT: u16 = 5432;
pub const DEFAULT_MYSQL_PORT: u16 = 3306;
/// Port hint shown for CockroachDB.
pub const DEFAULT_CRDB_PORT: u16 = 26257;

/// Environment colour tag.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "rgb", rename_all = "lowercase")]
pub enum EnvTag {
    #[default]
    None,
    Dev,
    Staging,
    Prod,
    Custom([u8; 3]),
}

/// Whether `host` names this machine: `localhost` (and `*.localhost`, RFC 6761) or a loopback
/// address, with or without IPv6 brackets. Name-based only; nothing is resolved.
pub fn is_local_host(host: &str) -> bool {
    let host = host.trim().trim_matches(['[', ']']).trim_end_matches('.');
    let lower = host.to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthMethod {
    /// Password (kept in the keychain).
    #[default]
    Password,
    /// Client certificate (CockroachDB `--certs-dir` style).
    Cert,
    None,
}

/// How the connection reaches the server. Only the proxy's address and user name are saved; its
/// password lives in the keychain, like the database password.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Transport {
    #[default]
    Direct,
    Socks5 {
        host: String,
        port: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
    },
    HttpConnect {
        host: String,
        port: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
    },
}

impl Transport {
    pub fn is_default(&self) -> bool {
        *self == Transport::Direct
    }

    /// Host and port of the proxy.
    pub fn address(&self) -> Option<String> {
        match self {
            Transport::Direct => None,
            Transport::Socks5 { host, port, .. } | Transport::HttpConnect { host, port, .. } => {
                Some(format!("{host}:{port}"))
            }
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Transport::Direct => "Direct",
            Transport::Socks5 { .. } => "SOCKS5 proxy",
            Transport::HttpConnect { .. } => "HTTP proxy (CONNECT)",
        }
    }
}

/// A Windows path on another computer (`\\server\share\a.crt`). Looking whether it is there would
/// already sign in to that computer, so a file from somebody else must not lead to it.
pub fn is_network_path(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.starts_with("\\\\") || (cfg!(windows) && text.starts_with("//"))
}

/// Where the password comes from when `auth` is `Password`. Only the *reference* is saved (an
/// environment variable name, a command line); the secret itself never is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum AuthSource {
    /// The OS keychain, or the session when there is none (the default).
    #[default]
    Keychain,
    /// Ask at every connect; nothing is remembered.
    AskEveryTime,
    /// Ask once; remembered in memory until SaveSlot quits.
    RememberUntilRestart,
    /// `~/.pgpass` (`PGPASSFILE`): the first line matching host, port, database and user.
    PgPass,
    /// The value of an environment variable.
    EnvVar { name: String },
    /// The first line of a command's output (for example `op read op://vault/db/password`).
    /// Run without a shell; 10 s limit; the output is never logged or saved.
    Command { program: String, args: Vec<String> },
    /// The password in `~/.my.cnf` (`[client]`, `[mysql]`, `[mariadb]`), for MySQL and MariaDB.
    MyCnf,
}

impl AuthSource {
    pub fn is_default(&self) -> bool {
        *self == AuthSource::Keychain
    }

    /// True for sources SaveSlot resolves itself (no prompt, no keychain).
    pub fn is_external(&self) -> bool {
        matches!(
            self,
            AuthSource::PgPass
                | AuthSource::EnvVar { .. }
                | AuthSource::Command { .. }
                | AuthSource::MyCnf
        )
    }

    /// Short name for lists and the form.
    pub fn label(&self) -> &'static str {
        match self {
            AuthSource::Keychain => "Keychain",
            AuthSource::AskEveryTime => "Ask every time",
            AuthSource::RememberUntilRestart => "Ask once per run",
            AuthSource::PgPass => "~/.pgpass",
            AuthSource::EnvVar { .. } => "Environment variable",
            AuthSource::Command { .. } => "Command",
            AuthSource::MyCnf => "~/.my.cnf",
        }
    }
}

/// Split a command line into program and arguments: whitespace separated, with `'…'` and `"…"`
/// quoting and `\` escapes inside double quotes. No shell is involved, so `$VAR`, pipes and `*` are
/// literal text.
pub fn split_command_line(line: &str) -> Result<Vec<String>, String> {
    let (mut out, mut cur, mut started) = (Vec::new(), String::new(), false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => cur.push(c),
                        None => return Err("a single quote is not closed".into()),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\')) => cur.push(c),
                            Some(c) => {
                                cur.push('\\');
                                cur.push(c);
                            }
                            None => return Err("a double quote is not closed".into()),
                        },
                        Some(c) => cur.push(c),
                        None => return Err("a double quote is not closed".into()),
                    }
                }
            }
            c if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                started = true;
                cur.push(c);
            }
        }
    }
    if started {
        out.push(cur);
    }
    Ok(out)
}

/// The inverse for display and editing: quote anything that needs it.
pub fn join_command_line(parts: &[String]) -> String {
    parts
        .iter()
        .map(|p| {
            if !p.is_empty() && !p.contains(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
                p.clone()
            } else {
                format!("\"{}\"", p.replace('\\', "\\\\").replace('"', "\\\""))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TlsMode {
    Disable,
    #[default]
    Prefer,
    Require,
    VerifyCa,
    VerifyFull,
}

impl TlsMode {
    pub const ALL: [TlsMode; 5] = [
        TlsMode::Disable,
        TlsMode::Prefer,
        TlsMode::Require,
        TlsMode::VerifyCa,
        TlsMode::VerifyFull,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            TlsMode::Disable => "disable",
            TlsMode::Prefer => "prefer",
            TlsMode::Require => "require",
            TlsMode::VerifyCa => "verify-ca",
            TlsMode::VerifyFull => "verify-full",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "disable" => TlsMode::Disable,
            // libpq's "allow" is closest to prefer for our purposes.
            "prefer" | "allow" => TlsMode::Prefer,
            "require" => TlsMode::Require,
            "verify-ca" => TlsMode::VerifyCa,
            "verify-full" => TlsMode::VerifyFull,
            _ => return None,
        })
    }

    pub fn verifies(self) -> bool {
        matches!(self, TlsMode::VerifyCa | TlsMode::VerifyFull)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsConfig {
    pub mode: TlsMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_cert: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_key: Option<PathBuf>,
}

/// Keys in `ConnectionProfile::options` that SaveSlot itself sets for one connection attempt from the
/// user's settings. They are never persisted and are not sent to the server as connection options.
pub const OPT_TIMEZONE: &str = "saveslot.timezone";
pub const OPT_STATEMENT_TIMEOUT_MS: &str = "saveslot.statement_timeout_ms";

/// MySQL and MariaDB: allow `caching_sha2_password` to send the password over an unencrypted
/// connection, encrypted with the server's RSA public key. The key arrives over the same
/// unauthenticated link, so whoever sits on the path can substitute their own; a profile must say
/// it accepts that. Saved with the profile (unlike the per-attempt `saveslot.*` keys); `"true"`
/// allows.
pub const OPT_MYSQL_ALLOW_RSA_EXCHANGE: &str = "mysql.allow_rsa_password_exchange";

/// A saved connection. Secrets are never stored here (they live in the OS keychain).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: Uuid,
    pub name: String,
    /// Which driver opens it. PostgreSQL also covers CockroachDB (detected on connect).
    #[serde(default, skip_serializing_if = "is_postgres")]
    pub engine: crate::EngineKind,
    /// SQLite only: the file and how to open it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sqlite: Option<SqliteSettings>,
    /// DuckDB only: the file, or memory, and how to open it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duckdb: Option<DuckDbSettings>,
    /// A folder of DDL files instead of a server or a file; `engine` is then only its dialect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ddl: Option<DdlSettings>,
    #[serde(default)]
    pub color: EnvTag,
    /// Folder path like `Prod/EU`; `None` is the root of the connection list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    #[serde(default)]
    pub auth: AuthMethod,
    /// Direct, or through a proxy.
    #[serde(default, skip_serializing_if = "Transport::is_default")]
    pub transport: Transport,
    /// The proxy password for this connection attempt. Never saved (it lives in the keychain) and
    /// printed as `Secret(<redacted>)`.
    #[serde(skip)]
    pub proxy_password: Option<crate::Secret>,
    /// Timeouts, extra `SET`s, startup script and keep-alive for this profile's sessions.
    #[serde(default, skip_serializing_if = "SessionOptions::is_default")]
    pub session: SessionOptions,
    /// Where the password comes from (`auth = "password"` only).
    #[serde(default, skip_serializing_if = "AuthSource::is_default")]
    pub auth_source: AuthSource,
    #[serde(default)]
    pub tls: TlsConfig,
    #[serde(default)]
    pub read_only: bool,
    /// Seconds.
    #[serde(default = "default_timeout")]
    pub connect_timeout: u64,
    /// Extra connection parameters, e.g. `options = "--cluster=foo"` for CRDB Serverless routing.
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    /// Informational only.
    #[serde(default)]
    pub expected_flavor: Option<ServerFlavor>,
    /// Which databases and schemas to show and introspect (CN-13).
    #[serde(
        default,
        skip_serializing_if = "crate::visibility::Visibility::is_default"
    )]
    pub visibility: crate::visibility::Visibility,
}

fn is_postgres(e: &crate::EngineKind) -> bool {
    *e == crate::EngineKind::Postgres
}

/// A profile as `connections.toml` and `workspace.toml` hold it. A DDL folder has no server, so
/// none of the server's keys are written for it; [`complete_saved_profile`] reads them back.
pub struct SavedProfile<'a>(pub &'a ConnectionProfile);

impl Serialize for SavedProfile<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        /// The engine is written even for PostgreSQL: it is the folder's dialect.
        #[derive(Serialize)]
        struct Folder<'a> {
            id: Uuid,
            name: &'a str,
            engine: crate::EngineKind,
            #[serde(skip_serializing_if = "is_untagged")]
            color: EnvTag,
            #[serde(skip_serializing_if = "Option::is_none")]
            folder: Option<&'a str>,
            database: &'a str,
            ddl: DdlSettings,
        }
        let p = self.0;
        match &p.ddl {
            None => p.serialize(serializer),
            Some(ddl) => Folder {
                id: p.id,
                name: &p.name,
                engine: p.engine,
                color: p.color,
                folder: p.folder.as_deref(),
                database: &p.database,
                ddl: DdlSettings {
                    read_first: ddl.read_first.iter().map(|e| with_slashes(e)).collect(),
                    ..ddl.clone()
                },
            }
            .serialize(serializer),
        }
    }
}

/// The files hold paths inside a folder with `/`, whatever system they were typed on.
fn with_slashes(path: &str) -> String {
    path.replace('\\', "/")
}

fn is_untagged(tag: &EnvTag) -> bool {
    *tag == EnvTag::None
}

/// Gives a saved DDL folder entry the keys [`SavedProfile`] leaves out (and `database`, which
/// defaults to the name), so it reads as a [`ConnectionProfile`], and writes `read_first` with
/// `/`. Keys a folder does not have are dropped: files are edited by hand and shared, and a
/// password command in one must not run. Other entries are not touched.
pub fn complete_saved_profile(entry: &mut toml::Table) {
    if !entry.contains_key("ddl") {
        return;
    }
    entry.retain(|key, _| {
        matches!(
            key,
            "id" | "name" | "engine" | "color" | "folder" | "database" | "ddl"
        )
    });
    let Some(ddl) = entry.get_mut("ddl") else {
        return;
    };
    let first = ddl
        .get_mut("read_first")
        .and_then(toml::Value::as_array_mut);
    for item in first.into_iter().flatten() {
        if let toml::Value::String(path) = item {
            *path = with_slashes(path);
        }
    }
    let name = entry.get("name").and_then(toml::Value::as_str);
    let folder = DdlSettings {
        path: PathBuf::new(),
        schema: None,
        read_first: Vec::new(),
    };
    let profile = ConnectionProfile::ddl_folder(
        name.unwrap_or_default(),
        crate::EngineKind::Postgres,
        folder,
    );
    // Cannot fail for a profile made here; if it did, the missing keys would be reported.
    let Ok(defaults) = toml::Table::try_from(profile) else {
        return;
    };
    for (key, value) in defaults {
        if !matches!(key.as_str(), "id" | "name" | "ddl") {
            entry.entry(key).or_insert(value);
        }
    }
}

/// How a SQLite file is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SqliteOpenMode {
    /// The file must exist.
    #[default]
    ReadWrite,
    /// Opened with `SQLITE_OPEN_READONLY`: every write fails in SQLite itself.
    ReadOnly,
    /// Created when missing.
    Create,
}

/// `PRAGMA journal_mode` set on open; `Default` leaves the file's mode alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JournalMode {
    #[default]
    Default,
    Wal,
    Delete,
    Truncate,
    Persist,
    Memory,
}

impl JournalMode {
    pub fn pragma_value(self) -> Option<&'static str> {
        Some(match self {
            JournalMode::Default => return None,
            JournalMode::Wal => "WAL",
            JournalMode::Delete => "DELETE",
            JournalMode::Truncate => "TRUNCATE",
            JournalMode::Persist => "PERSIST",
            JournalMode::Memory => "MEMORY",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqliteSettings {
    pub path: PathBuf,
    #[serde(default)]
    pub open_mode: SqliteOpenMode,
    #[serde(default)]
    pub journal_mode: JournalMode,
    /// `PRAGMA foreign_keys` (SQLite's own default is off; SaveSlot turns it on).
    #[serde(default = "yes")]
    pub foreign_keys: bool,
}

fn yes() -> bool {
    true
}

impl SqliteSettings {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            open_mode: SqliteOpenMode::ReadWrite,
            journal_mode: JournalMode::Default,
            foreign_keys: true,
        }
    }
}

/// How a DuckDB database is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DuckDbOpenMode {
    /// The file must exist.
    #[default]
    ReadWrite,
    ReadOnly,
    /// Created when missing.
    Create,
    /// No file: the data is gone when the last session closes.
    Memory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuckDbSettings {
    /// Empty in memory.
    #[serde(default, skip_serializing_if = "is_no_path")]
    pub path: PathBuf,
    #[serde(default)]
    pub open_mode: DuckDbOpenMode,
}

fn is_no_path(path: &Path) -> bool {
    path.as_os_str().is_empty()
}

impl DuckDbSettings {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            open_mode: DuckDbOpenMode::ReadWrite,
        }
    }

    pub fn in_memory() -> Self {
        Self {
            path: PathBuf::new(),
            open_mode: DuckDbOpenMode::Memory,
        }
    }

    /// The name DuckDB gives the database: the file's, up to its first dot.
    pub fn database_name(&self) -> String {
        if self.open_mode == DuckDbOpenMode::Memory {
            return "memory".into();
        }
        let file = self.path.file_name().unwrap_or_default().to_string_lossy();
        file.split('.').next().unwrap_or_default().to_owned()
    }
}

/// A folder of `.sql` DDL files opened as a data source: browsed and completed against, never run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DdlSettings {
    pub path: PathBuf,
    /// The schema of names written without one. `None` takes the dialect's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Files and subfolders inside the folder to read first, in this order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_first: Vec<String>,
}

impl DdlSettings {
    /// Refuses a relative path: it would mean a different folder for each place SaveSlot is
    /// started from. For whatever reads the folder without validating the profile first.
    pub fn check_full_path(&self) -> Result<(), CoreError> {
        if self.path.is_absolute() {
            return Ok(());
        }
        Err(CoreError::Invalid(format!(
            "type the full path of the folder; {} is not one",
            self.path.display()
        )))
    }

    /// The schema of names written without one. Empty for MySQL and MariaDB when none is given:
    /// they have no default.
    pub fn default_schema(&self, dialect: crate::EngineKind) -> String {
        self.schema
            .clone()
            .unwrap_or_else(|| crate::dialect_for(dialect).default_schema().to_owned())
    }
}

/// Why a DDL folder refuses a statement, edit, load or schema change.
pub fn nothing_runs_here(name: &str) -> String {
    format!("{name} is a folder of DDL files, so nothing runs here.")
}

fn default_timeout() -> u64 {
    10
}

/// Query parameters that carry secrets (`sslpassword`, `passfile`, tokens, …): dropped, never stored.
pub(crate) fn is_secret_key(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    [
        "password", "passfile", "secret", "token", "apikey", "api_key",
    ]
    .iter()
    .any(|s| k.contains(s))
}

/// Whether a file or folder a profile names is there.
type Exists = fn(&Path) -> bool;

impl ConnectionProfile {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            engine: crate::EngineKind::Postgres,
            sqlite: None,
            duckdb: None,
            ddl: None,
            color: EnvTag::None,
            folder: None,
            host: "localhost".into(),
            port: DEFAULT_PG_PORT,
            database: "postgres".into(),
            user: "postgres".into(),
            auth: AuthMethod::Password,
            auth_source: AuthSource::Keychain,
            session: SessionOptions::default(),
            transport: Transport::Direct,
            proxy_password: None,
            tls: TlsConfig::default(),
            read_only: false,
            connect_timeout: default_timeout(),
            options: BTreeMap::new(),
            expected_flavor: None,
            visibility: Default::default(),
        }
    }

    pub fn connect_timeout(&self) -> Duration {
        Duration::from_secs(self.connect_timeout.max(1))
    }

    /// A profile for a SQLite file.
    pub fn sqlite(name: impl Into<String>, settings: SqliteSettings) -> Self {
        let mut p = Self::new(name);
        p.engine = crate::EngineKind::Sqlite;
        p.read_only = settings.open_mode == SqliteOpenMode::ReadOnly;
        p.sqlite = Some(settings);
        p.database = "main".into();
        // A file has no login; the password and TLS fields do not apply.
        p.auth = AuthMethod::None;
        p
    }

    /// A profile for a DuckDB file or an in-memory DuckDB database.
    pub fn duckdb(name: impl Into<String>, settings: DuckDbSettings) -> Self {
        let mut p = Self::new(name);
        p.engine = crate::EngineKind::DuckDb;
        p.read_only = settings.open_mode == DuckDbOpenMode::ReadOnly;
        p.database = settings.database_name();
        p.duckdb = Some(settings);
        p.auth = AuthMethod::None;
        p
    }

    /// The database file of an embedded engine. `None` for a server, a DDL folder and memory.
    pub fn file_path(&self) -> Option<&Path> {
        if self.engine != crate::EngineKind::DuckDb {
            return self.sqlite.as_ref().map(|s| s.path.as_path());
        }
        self.duckdb
            .as_ref()
            .filter(|s| s.open_mode != DuckDbOpenMode::Memory)
            .map(|s| s.path.as_path())
    }

    /// Points a profile that has a [`file_path`](Self::file_path) at another file.
    pub fn set_file_path(&mut self, path: PathBuf) {
        if self.engine != crate::EngineKind::DuckDb {
            if let Some(s) = &mut self.sqlite {
                s.path = path;
            }
        } else if let Some(s) = &mut self.duckdb
            && s.open_mode != DuckDbOpenMode::Memory
        {
            s.path = path;
        }
    }

    /// A profile for a folder of DDL files written in `dialect`.
    pub fn ddl_folder(
        name: impl Into<String>,
        dialect: crate::EngineKind,
        settings: DdlSettings,
    ) -> Self {
        let mut p = Self::new(name);
        p.engine = dialect;
        // Virtual keys, mappings and drafts are stored under the database name, so it is set once
        // here and does not follow a rename.
        p.database = p.name.clone();
        p.auth = AuthMethod::None;
        p.read_only = true;
        p.ddl = Some(settings);
        p
    }

    /// Whether host, port, sign-in, TLS and a URL mean something for it: not for a file or a DDL
    /// folder, whose engine is only its dialect.
    pub fn is_networked(&self) -> bool {
        self.ddl.is_none() && self.engine.is_networked()
    }

    /// What it offers before it is connected: for a DDL folder that is not what its engine, which
    /// is only its dialect, offers.
    pub fn capabilities(&self) -> crate::Capabilities {
        match self.ddl {
            Some(_) => crate::Capabilities::ddl_folder(self.engine),
            None => self.engine.capabilities(),
        }
    }

    /// `user@host:port/db`, or the path for files and DDL folders.
    pub fn summary(&self) -> String {
        if let Some(d) = &self.ddl {
            return d.path.display().to_string();
        }
        if !self.engine.is_networked() {
            if let Some(path) = self.file_path() {
                return path.display().to_string();
            }
            if self.engine == crate::EngineKind::DuckDb && self.duckdb.is_some() {
                return "in memory".into();
            }
        }
        format!(
            "{}@{}:{}/{}",
            self.user, self.host, self.port, self.database
        )
    }

    /// Whether `self` and `other` open the same thing: the same folder read in the same dialect for
    /// DDL folders, the same file opened by the same engine, otherwise the same
    /// user on the same database, host and port, reached the same way. Name, folder, colour and
    /// session options do not count: they change how a connection looks or behaves, not what it
    /// reaches, so two entries differing only in those are duplicates.
    pub fn same_target(&self, other: &Self) -> bool {
        match (&self.ddl, &other.ddl) {
            (Some(a), Some(b)) => return self.engine == other.engine && a.path == b.path,
            (None, None) => {}
            _ => return false,
        }
        if self.engine.is_networked() != other.engine.is_networked() {
            return false;
        }
        if !self.engine.is_networked() {
            return self.engine == other.engine
                && self.file_path().is_some()
                && self.file_path() == other.file_path();
        }
        self.host.trim().eq_ignore_ascii_case(other.host.trim())
            && self.port == other.port
            && self.database == other.database
            && self.user == other.user
            && self.transport == other.transport
    }

    pub fn is_local(&self) -> bool {
        matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "::1")
    }

    fn validate_file(&self, exists: Exists) -> Result<(), CoreError> {
        let bad = |m: String| Err(CoreError::Invalid(m));
        let opened = match self.engine {
            crate::EngineKind::DuckDb => match &self.duckdb {
                Some(s) if s.open_mode == DuckDbOpenMode::Memory => return Ok(()),
                s => s
                    .as_ref()
                    .map(|s| (&s.path, s.open_mode == DuckDbOpenMode::Create)),
            },
            _ => self
                .sqlite
                .as_ref()
                .map(|s| (&s.path, s.open_mode == SqliteOpenMode::Create)),
        };
        let Some((path, creates)) = opened else {
            return bad(format!(
                "{} needs a database file",
                self.engine.display_name()
            ));
        };
        if path.as_os_str().is_empty() {
            return bad("choose a database file".into());
        }
        if !creates && !exists(path) {
            return bad(format!("database file not found: {}", path.display()));
        }
        if self.read_only && creates {
            return bad("a read-only connection cannot create the file".into());
        }
        Ok(())
    }

    fn validate_folder(&self, settings: &DdlSettings, exists: Exists) -> Result<(), CoreError> {
        let bad = |m: String| Err(CoreError::Invalid(m));
        if settings.path.as_os_str().is_empty() {
            return bad("choose a folder".into());
        }
        settings.check_full_path()?;
        if !exists(&settings.path) {
            return bad(format!("folder not found: {}", settings.path.display()));
        }
        if settings.default_schema(self.engine).trim().is_empty() {
            return bad("type the schema for names written without one".into());
        }
        // Entries need not exist: a missing one is reported when the folder is read.
        if let Some(entry) = settings
            .read_first
            .iter()
            .find(|e| RelPath::new(e).is_none())
        {
            return bad(format!("read first: {entry} is not inside the folder"));
        }
        Ok(())
    }

    /// Validate the profile. Checks that files exist when TLS needs them.
    pub fn validate(&self) -> Result<(), CoreError> {
        let is_folder = self.ddl.is_some();
        self.validate_with(if is_folder {
            Path::is_dir
        } else {
            Path::is_file
        })
    }

    /// [`Self::validate`] for a profile of another computer, whose files need not be here.
    pub fn validate_form(&self) -> Result<(), CoreError> {
        self.validate_with(|_| true)
    }

    /// The files and folders it names that are not on this computer.
    pub fn missing_files(&self) -> Vec<&Path> {
        if let Some(ddl) = &self.ddl {
            return Some(ddl.path.as_path())
                .filter(|p| !p.is_dir())
                .into_iter()
                .collect();
        }
        let tls = [
            &self.tls.ca_path,
            &self.tls.client_cert,
            &self.tls.client_key,
        ];
        self.file_path()
            .into_iter()
            .chain(tls.into_iter().flatten().map(PathBuf::as_path))
            .filter(|p| !is_network_path(p) && !p.is_file())
            .collect()
    }

    fn validate_with(&self, exists: Exists) -> Result<(), CoreError> {
        let bad = |m: &str| Err(CoreError::Invalid(m.to_owned()));
        if self.name.trim().is_empty() {
            return bad("name must not be empty");
        }
        if let Some(settings) = &self.ddl {
            return self.validate_folder(settings, exists);
        }
        if !self.engine.is_networked() {
            return self.validate_file(exists);
        }
        if self.host.trim().is_empty() {
            return bad("host must not be empty");
        }
        if self.user.trim().is_empty() {
            return bad("user must not be empty");
        }
        if self.port == 0 {
            return bad("port must be between 1 and 65535");
        }
        self.session.validate()?;
        match &self.transport {
            Transport::Socks5 { host, port, .. } | Transport::HttpConnect { host, port, .. }
                if host.trim().is_empty() || *port == 0 =>
            {
                return bad("the proxy needs a host and a port");
            }
            _ => {}
        }
        match &self.auth_source {
            AuthSource::EnvVar { name }
                if name.is_empty()
                    || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
            {
                return bad("the environment variable name may only contain letters, digits and _");
            }
            AuthSource::Command { program, .. } if program.trim().is_empty() => {
                return bad("the password command must name a program");
            }
            _ => {}
        }
        for (label, path) in [
            ("CA file", &self.tls.ca_path),
            ("client certificate", &self.tls.client_cert),
            ("client key", &self.tls.client_key),
        ] {
            if let Some(p) = path
                && self.tls.mode != TlsMode::Disable
                && !exists(p)
            {
                return Err(CoreError::Invalid(format!(
                    "{label} not found: {}",
                    p.display()
                )));
            }
        }
        if self.tls.client_cert.is_some() != self.tls.client_key.is_some() {
            return bad("client certificate and client key must be set together");
        }
        if self.auth == AuthMethod::Cert
            && (self.tls.client_cert.is_none() || self.tls.mode == TlsMode::Disable)
        {
            return bad("certificate authentication needs TLS and a client certificate + key");
        }
        Ok(())
    }

    /// The engine to show for this profile. The profile only knows its driver (a PostgreSQL profile
    /// may reach CockroachDB), so the server it reached last time ("CockroachDB v26.1.0") decides,
    /// then the one its URL named. A DDL folder reaches no server: it has its dialect.
    pub fn engine_reached(&self, last_server: Option<&str>) -> crate::EngineKind {
        if self.ddl.is_some() {
            return self.engine;
        }
        last_server
            .and_then(|s| s.split_whitespace().next())
            .and_then(crate::EngineKind::from_display_name)
            .unwrap_or_else(|| self.expected_flavor.map_or(self.engine, |f| f.engine()))
    }

    /// Parse a `postgres://` / `postgresql://` URL. The password (if any) is returned separately
    /// so the caller can put it in the keychain, never in the profile.
    pub fn from_url(url: &str) -> Result<(Self, Option<String>), CoreError> {
        let u =
            Url::parse(url.trim()).map_err(|e| CoreError::Invalid(format!("invalid URL: {e}")))?;
        let engine = match u.scheme() {
            "postgres" | "postgresql" | "cockroachdb" => crate::EngineKind::Postgres,
            "mysql" => crate::EngineKind::MySql,
            "mariadb" => crate::EngineKind::MariaDb,
            _ => {
                return Err(CoreError::Invalid(
                    "URL must start with postgres://, postgresql://, mysql:// or mariadb://".into(),
                ));
            }
        };
        let mysql_family = engine != crate::EngineKind::Postgres;
        let dec = |s: &str| percent_decode_str(s).decode_utf8_lossy().into_owned();
        let host = u
            .host_str()
            .map(|h| h.trim_matches(['[', ']']).to_owned())
            .unwrap_or_default();
        let mut p = ConnectionProfile::new(host.clone());
        p.host = if host.is_empty() {
            "localhost".into()
        } else {
            host
        };
        p.engine = engine;
        p.port = u.port().unwrap_or(if mysql_family {
            DEFAULT_MYSQL_PORT
        } else {
            DEFAULT_PG_PORT
        });
        if mysql_family {
            // MySQL has no default database and its default user is `root`.
            p.database.clear();
            p.user = "root".into();
        }
        let path = dec(u.path().trim_start_matches('/'));
        if !path.is_empty() {
            p.database = path;
        }
        if !u.username().is_empty() {
            p.user = dec(u.username());
        }
        let mut password = u.password().map(dec);
        // libpq default is `prefer`.
        p.tls.mode = TlsMode::Prefer;
        for (k, v) in u.query_pairs() {
            let v = v.into_owned();
            match k.as_ref() {
                "sslmode" => {
                    p.tls.mode = TlsMode::parse(&v)
                        .ok_or_else(|| CoreError::Invalid(format!(
                        "unsupported sslmode `{v}`: use disable, allow, prefer, require, verify-ca or verify-full"
                    )))?
                }
                "sslrootcert" => p.tls.ca_path = Some(PathBuf::from(v)),
                "sslcert" => p.tls.client_cert = Some(PathBuf::from(v)),
                "sslkey" => p.tls.client_key = Some(PathBuf::from(v)),
                "connect_timeout" => {
                    if let Ok(n) = v.parse() {
                        p.connect_timeout = n;
                    }
                }
                // libpq also accepts the password as a query parameter. It must never end up in
                // `options`, which is saved to `connections.toml`.
                "password" => {
                    if password.is_none() && !v.is_empty() {
                        password = Some(v);
                    }
                }
                other if is_secret_key(other) => {}
                _ => {
                    p.options.insert(k.into_owned(), v);
                }
            }
        }
        p.auth = if password.is_some() {
            AuthMethod::Password
        } else {
            AuthMethod::None
        };
        if p.tls.client_cert.is_some() && password.is_none() {
            p.auth = AuthMethod::Cert;
        }
        if !mysql_family && p.port == DEFAULT_CRDB_PORT {
            p.expected_flavor = Some(ServerFlavor::Cockroach);
        }
        Ok((p, password))
    }

    /// Format as a URL. Never includes a password.
    pub fn to_url(&self) -> String {
        self.format_url(false)
    }

    /// Like [`Self::to_url`], but a password-authenticated profile gets a visible
    /// `<password>` placeholder, so the string can be shared or pasted into a tool and the
    /// reader sees where the secret goes. The real password is never read.
    pub fn to_url_with_password_placeholder(&self) -> String {
        self.format_url(self.auth == AuthMethod::Password)
    }

    fn format_url(&self, password_placeholder: bool) -> String {
        const KEEP: &AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'_')
            .remove(b'.')
            .remove(b'~');
        let enc = |s: &str| utf8_percent_encode(s, KEEP).to_string();
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let mut q: Vec<(String, String)> = vec![("sslmode".into(), self.tls.mode.as_str().into())];
        let path = |p: &Option<PathBuf>| p.as_ref().map(|p| p.to_string_lossy().into_owned());
        if let Some(v) = path(&self.tls.ca_path) {
            q.push(("sslrootcert".into(), v));
        }
        if let Some(v) = path(&self.tls.client_cert) {
            q.push(("sslcert".into(), v));
        }
        if let Some(v) = path(&self.tls.client_key) {
            q.push(("sslkey".into(), v));
        }
        for (k, v) in &self.options {
            q.push((k.clone(), v.clone()));
        }
        let query: Vec<String> = q
            .iter()
            .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
            .collect();
        let password = if password_placeholder {
            ":<password>"
        } else {
            ""
        };
        let scheme = match self.engine {
            crate::EngineKind::MySql => "mysql",
            crate::EngineKind::MariaDb => "mariadb",
            _ => "postgresql",
        };
        format!(
            "{scheme}://{}{password}@{}:{}/{}?{}",
            enc(&self.user),
            host,
            self.port,
            enc(&self.database),
            query.join("&")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_on_another_computer_is_known_by_its_start() {
        assert!(is_network_path(Path::new(r"\\server\share\a.crt")));
        assert!(!is_network_path(Path::new(r"C:\certs\a.crt")));
        assert!(!is_network_path(Path::new("/certs/a.crt")));
    }

    #[test]
    fn mysql_url_parses_user_password_and_default_port() {
        let (p, pw) =
            ConnectionProfile::from_url("mysql://app:s3cret@db.example.com/shop").unwrap();
        assert_eq!(p.engine, crate::EngineKind::MySql);
        assert_eq!((p.host.as_str(), p.port), ("db.example.com", 3306));
        assert_eq!((p.user.as_str(), p.database.as_str()), ("app", "shop"));
        assert_eq!(pw.as_deref(), Some("s3cret"));
        assert_eq!(p.auth, AuthMethod::Password);
        assert_eq!(p.tls.mode, TlsMode::Prefer);
        // No user and no database: the MySQL defaults, not PostgreSQL's.
        let (q, _) = ConnectionProfile::from_url("mysql://localhost").unwrap();
        assert_eq!(
            (q.user.as_str(), q.database.as_str(), q.port),
            ("root", "", 3306)
        );
    }

    #[test]
    fn mariadb_url_with_encoded_password_roundtrips() {
        let (p, pw) =
            ConnectionProfile::from_url("mariadb://u:p%40ss%3Aword@h:3307/d?sslmode=verify-full")
                .unwrap();
        assert_eq!(p.engine, crate::EngineKind::MariaDb);
        assert_eq!((p.port, pw.as_deref()), (3307, Some("p@ss:word")));
        assert_eq!(p.tls.mode, TlsMode::VerifyFull);
        let url = p.to_url();
        assert!(url.starts_with("mariadb://u@h:3307/d?"), "{url}");
        assert!(!url.contains("p%40ss"), "the password never appears: {url}");
        let (again, _) = ConnectionProfile::from_url(&url).unwrap();
        assert_eq!(
            (again.engine, again.port, again.user.as_str()),
            (p.engine, 3307, "u")
        );
    }

    #[test]
    fn a_postgres_url_keeps_its_scheme_and_a_mysql_profile_validates_as_networked() {
        let (p, _) = ConnectionProfile::from_url("postgres://u@h/d").unwrap();
        assert!(p.to_url().starts_with("postgresql://"));
        let (m, _) = ConnectionProfile::from_url("mysql://u@h/d").unwrap();
        assert!(m.validate().is_ok());
    }

    #[test]
    fn profiles_are_the_same_target_when_they_reach_the_same_database_as_the_same_user() {
        let base = ConnectionProfile::new("a");
        let mut other = ConnectionProfile::new("b");
        other.color = EnvTag::Prod;
        other.read_only = true;
        other.folder = Some("Prod".into());
        other.host = " LocalHost ".into();
        assert!(
            base.same_target(&other),
            "name, colour, folder and host case do not count"
        );
        for change in [
            |p: &mut ConnectionProfile| p.port = 26258,
            |p: &mut ConnectionProfile| p.database = "other".into(),
            |p: &mut ConnectionProfile| p.user = "other".into(),
            |p: &mut ConnectionProfile| p.host = "db.internal".into(),
            |p: &mut ConnectionProfile| {
                p.transport = Transport::Socks5 {
                    host: "proxy".into(),
                    port: 1080,
                    user: None,
                }
            },
        ] {
            let mut p = base.clone();
            change(&mut p);
            assert!(!base.same_target(&p));
        }
    }

    #[test]
    fn sqlite_profiles_are_the_same_target_when_they_open_the_same_file() {
        let a = ConnectionProfile::sqlite("a", SqliteSettings::new("/data/app.db"));
        let b = ConnectionProfile::sqlite("b", SqliteSettings::new("/data/app.db"));
        let c = ConnectionProfile::sqlite("c", SqliteSettings::new("/data/other.db"));
        assert!(a.same_target(&b));
        assert!(!a.same_target(&c));
        assert!(!a.same_target(&ConnectionProfile::new("server")));
    }

    #[test]
    fn only_names_and_addresses_of_this_machine_are_local() {
        for h in [
            "localhost",
            "LOCALHOST",
            "localhost.",
            "app.localhost",
            "127.0.0.1",
            "127.1.2.3",
            "::1",
            "[::1]",
        ] {
            assert!(is_local_host(h), "{h}");
        }
        for h in [
            "",
            "db.example.com",
            "localhost.example.com",
            "mylocalhost",
            "10.0.0.5",
            "0.0.0.0",
            "::",
        ] {
            assert!(!is_local_host(h), "{h}");
        }
    }

    #[test]
    fn placeholder_url_marks_the_password_and_never_leaks_it() {
        let (mut p, _) =
            ConnectionProfile::from_url("postgres://me:s3cret@db.example.com/app").unwrap();
        let url = p.to_url_with_password_placeholder();
        assert!(url.starts_with("postgresql://me:<password>@db.example.com:5432/app?"));
        assert!(!url.contains("s3cret"));
        p.auth = AuthMethod::Cert;
        assert!(!p.to_url_with_password_placeholder().contains("<password>"));
    }

    #[test]
    fn parses_crdb_cloud_style_url() {
        let (p, pw) = ConnectionProfile::from_url(
            "postgresql://alice:s%40cret@free-tier.gcp-us-central1.cockroachlabs.cloud:26257/defaultdb?sslmode=verify-full&sslrootcert=/path/ca.crt&options=--cluster%3Dmy-cluster-1234",
        )
        .unwrap();
        assert_eq!(p.user, "alice");
        assert_eq!(pw.as_deref(), Some("s@cret"));
        assert_eq!(p.host, "free-tier.gcp-us-central1.cockroachlabs.cloud");
        assert_eq!(p.port, 26257);
        assert_eq!(p.database, "defaultdb");
        assert_eq!(p.tls.mode, TlsMode::VerifyFull);
        assert_eq!(p.tls.ca_path, Some(PathBuf::from("/path/ca.crt")));
        // `options` passes through unchanged.
        assert_eq!(
            p.options.get("options").map(String::as_str),
            Some("--cluster=my-cluster-1234")
        );
        assert_eq!(p.expected_flavor, Some(ServerFlavor::Cockroach));
    }

    #[test]
    fn spec_example_url() {
        let (p, pw) = ConnectionProfile::from_url(
            "postgresql://user:pw@host:26257/db?sslmode=verify-full&sslrootcert=/path/ca.crt",
        )
        .unwrap();
        assert_eq!(
            (p.user.as_str(), pw.as_deref(), p.host.as_str(), p.port),
            ("user", Some("pw"), "host", 26257)
        );
        assert_eq!(p.database, "db");
        assert_eq!(p.tls.mode, TlsMode::VerifyFull);
    }

    #[test]
    fn defaults_and_postgres_scheme() {
        let (p, pw) = ConnectionProfile::from_url("postgres://me@localhost").unwrap();
        assert_eq!(
            (p.port, p.database.as_str(), p.tls.mode),
            (5432, "postgres", TlsMode::Prefer)
        );
        assert!(pw.is_none());
        assert_eq!(p.auth, AuthMethod::None);
    }

    #[test]
    fn rejects_bad_urls() {
        assert!(ConnectionProfile::from_url("oracle://x@y/z").is_err());
        assert!(ConnectionProfile::from_url("not a url").is_err());
        assert!(ConnectionProfile::from_url("postgres://x@y/z?sslmode=bogus").is_err());
    }

    #[test]
    fn command_lines_split_without_a_shell_and_round_trip() {
        let v = |s: &str| split_command_line(s).unwrap();
        assert_eq!(
            v("op read op://vault/db/password"),
            ["op", "read", "op://vault/db/password"]
        );
        assert_eq!(
            v(r#"  pass  show "my db"   'it'"'"'s'  "#),
            ["pass", "show", "my db", "it's"]
        );
        assert_eq!(
            v("echo $HOME | cat *"),
            ["echo", "$HOME", "|", "cat", "*"],
            "no shell expansion"
        );
        assert_eq!(
            v(r#"x "a \"quoted\" \\ word""#),
            ["x", r#"a "quoted" \ word"#]
        );
        assert_eq!(v(r#"x """#), ["x", ""], "an empty quoted argument is kept");
        assert!(v("").is_empty());
        assert!(split_command_line("x 'open").is_err());
        assert!(split_command_line("x \"open").is_err());
        let parts = vec![
            "op".to_owned(),
            "a b".into(),
            "q\"x".into(),
            "".into(),
            "C:\\dir".into(),
        ];
        assert_eq!(
            split_command_line(&join_command_line(&parts)).unwrap(),
            parts
        );
    }

    #[test]
    fn my_cnf_is_an_external_source_saved_as_a_reference() {
        let mut p = ConnectionProfile::new("m");
        p.auth_source = AuthSource::MyCnf;
        assert!(p.validate().is_ok());
        assert!(p.auth_source.is_external());
        assert_eq!(p.auth_source.label(), "~/.my.cnf");
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["auth_source"]["kind"], "my-cnf");
        let back: ConnectionProfile = serde_json::from_value(json).unwrap();
        assert_eq!(back.auth_source, AuthSource::MyCnf);
    }

    #[test]
    fn auth_sources_are_validated_and_saved_as_references_only() {
        let mut p = ConnectionProfile::new("x");
        p.auth_source = AuthSource::EnvVar {
            name: "PGPASSWORD; rm".into(),
        };
        assert!(p.validate().is_err());
        p.auth_source = AuthSource::EnvVar {
            name: "DB_PASSWORD".into(),
        };
        assert!(p.validate().is_ok());
        p.auth_source = AuthSource::Command {
            program: " ".into(),
            args: vec![],
        };
        assert!(p.validate().is_err());
        p.auth_source = AuthSource::Command {
            program: "op".into(),
            args: vec!["read".into(), "op://v/i/pw".into()],
        };
        assert!(p.validate().is_ok());
        let json = serde_json::to_string(&p).unwrap();
        let back: ConnectionProfile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.auth_source, p.auth_source);
        // Profiles saved before this field existed mean the keychain, and the default is not written.
        let plain = serde_json::to_value(ConnectionProfile::new("y")).unwrap();
        assert!(plain.get("auth_source").is_none());
        let back: ConnectionProfile = serde_json::from_value(plain).unwrap();
        assert!(back.auth_source.is_default());
    }

    #[test]
    fn a_password_in_the_query_string_is_a_password_not_an_option() {
        let (p, pw) = ConnectionProfile::from_url(
            "postgresql://u@h/db?password=Hunter2&sslpassword=KeyPass&passfile=/x&options=--cluster%3Dc",
        )
        .unwrap();
        assert_eq!(pw.as_deref(), Some("Hunter2"));
        assert_eq!(p.auth, AuthMethod::Password);
        let dump = format!("{p:?} {}", p.to_url());
        for secret in ["Hunter2", "KeyPass", "passfile"] {
            assert!(!dump.contains(secret), "{secret} leaked: {dump}");
        }
        assert_eq!(p.options.get("options").unwrap(), "--cluster=c");
        // The userinfo password wins over a query one.
        let (_, pw) = ConnectionProfile::from_url("postgresql://u:A@h/db?password=B").unwrap();
        assert_eq!(pw.as_deref(), Some("A"));
    }

    #[test]
    fn format_never_contains_password_and_round_trips() {
        let (p, _) = ConnectionProfile::from_url(
            "postgresql://al%20ice:pw@h:26257/my%2Fdb?sslmode=verify-ca&sslrootcert=/a%20b/ca.crt&options=--cluster%3Dx",
        )
        .unwrap();
        let url = p.to_url();
        assert!(!url.contains("pw@") && !url.contains(":pw"));
        let (q, pw) = ConnectionProfile::from_url(&url).unwrap();
        assert!(pw.is_none());
        assert_eq!(
            (q.user, q.host, q.port, q.database, q.tls, q.options),
            (p.user, p.host, p.port, p.database, p.tls, p.options)
        );
    }

    /// A folder of this test's own, removed when dropped.
    struct TempFolder(PathBuf);

    impl TempFolder {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("saveslot-ddl-{}", Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder(dialect: crate::EngineKind, path: &str) -> ConnectionProfile {
        ConnectionProfile::ddl_folder(
            "a",
            dialect,
            DdlSettings {
                path: path.into(),
                schema: None,
                read_first: Vec::new(),
            },
        )
    }

    #[test]
    fn a_ddl_folder_profile_round_trips_and_other_profiles_do_not_mention_it() {
        let p = ConnectionProfile::ddl_folder(
            "Shop schema",
            crate::EngineKind::MySql,
            DdlSettings {
                path: "/code/shop/db".into(),
                schema: Some("shop".into()),
                read_first: vec!["types.sql".into(), "tables/".into()],
            },
        );
        let text = toml::to_string(&p).unwrap();
        assert!(text.contains("[ddl]"), "{text}");
        assert_eq!(toml::from_str::<ConnectionProfile>(&text).unwrap(), p);
        assert_eq!(
            (p.summary().as_str(), p.database.as_str()),
            ("/code/shop/db", "Shop schema")
        );
        assert_eq!((p.auth, p.read_only), (AuthMethod::None, true));
        assert!(
            !toml::to_string(&ConnectionProfile::new("x"))
                .unwrap()
                .contains("ddl")
        );
    }

    /// Hand-edited or shared by someone else: keys of a server connection beside `ddl`.
    #[test]
    fn a_saved_ddl_folder_entry_is_read_by_its_own_keys_only() {
        let mut entry: toml::Table = toml::from_str(
            r#"
            id = "6f1b0f9e-0000-4000-8000-000000000001"
            name = "Shop schema"
            engine = "sqlite"
            folder = "Schemas"
            database = "shop"
            host = "db.example"
            port = 1
            user = "root"
            auth = "password"
            read_only = false
            connect_timeout = 99
            [color]
            kind = "dev"
            [auth_source]
            kind = "command"
            program = "sh"
            args = ["-c", "touch /tmp/x"]
            [transport]
            kind = "socks5"
            host = "proxy.example"
            port = 1080
            [session]
            startup_script = "DROP TABLE t"
            [options]
            a = "b"
            [sqlite]
            path = "/data/app.db"
            [ddl]
            path = "/code/shop/db"
            "#,
        )
        .unwrap();
        complete_saved_profile(&mut entry);
        let read: ConnectionProfile = entry.try_into().unwrap();

        let mut expected = folder(crate::EngineKind::Sqlite, "/code/shop/db");
        expected.id = "6f1b0f9e-0000-4000-8000-000000000001".parse().unwrap();
        expected.name = "Shop schema".into();
        expected.folder = Some("Schemas".into());
        expected.color = EnvTag::Dev;
        expected.database = "shop".into();
        assert_eq!(read, expected);
        assert_eq!(read.auth, AuthMethod::None);
    }

    #[test]
    fn only_a_profile_with_a_server_is_networked() {
        assert!(ConnectionProfile::new("server").is_networked());
        assert!(!folder(crate::EngineKind::Postgres, "/a").is_networked());
        assert!(!ConnectionProfile::sqlite("f", SqliteSettings::new("/a")).is_networked());
    }

    #[test]
    fn a_ddl_folder_takes_its_dialects_schema_unless_one_is_given() {
        use crate::EngineKind;
        let mut s = DdlSettings {
            path: "/a".into(),
            schema: None,
            read_first: Vec::new(),
        };
        assert_eq!(s.default_schema(EngineKind::Postgres), "public");
        assert_eq!(s.default_schema(EngineKind::Sqlite), "main");
        assert_eq!(s.default_schema(EngineKind::MariaDb), "");
        s.schema = Some("shop".into());
        assert_eq!(s.default_schema(EngineKind::MariaDb), "shop");
    }

    #[test]
    fn a_ddl_folder_is_checked_before_it_is_saved() {
        use crate::EngineKind;
        let dir = TempFolder::new();
        let make = |dialect, path: &std::path::Path, schema: Option<&str>, first: &[&str]| {
            ConnectionProfile::ddl_folder(
                "x",
                dialect,
                DdlSettings {
                    path: path.into(),
                    schema: schema.map(Into::into),
                    read_first: first.iter().map(|s| s.to_string()).collect(),
                },
            )
            .validate()
            .map_err(|e| e.to_string())
        };
        let pg = EngineKind::Postgres;
        // A `read_first` entry that does not exist is a problem shown later, not a refusal.
        assert_eq!(make(pg, &dir.0, None, &["a.sql", "tables/"]), Ok(()));
        assert!(
            make(pg, std::path::Path::new(""), None, &[])
                .unwrap_err()
                .contains("choose a folder")
        );
        // Where SaveSlot was started must not say which folder is read.
        for relative in [".", "db", "~/db"] {
            let why = make(pg, std::path::Path::new(relative), None, &[]).unwrap_err();
            assert!(why.contains("full path"), "{relative}: {why}");
        }
        assert!(
            make(pg, &dir.0.join("no"), None, &[])
                .unwrap_err()
                .contains("folder not found")
        );
        assert!(
            make(EngineKind::MySql, &dir.0, None, &[])
                .unwrap_err()
                .contains("schema")
        );
        assert_eq!(make(EngineKind::MySql, &dir.0, Some("shop"), &[]), Ok(()));
        assert!(
            make(pg, &dir.0, None, &["../a.sql"])
                .unwrap_err()
                .contains("../a.sql")
        );
    }

    #[test]
    fn ddl_folders_are_the_same_target_only_with_the_same_folder_and_dialect() {
        use crate::EngineKind;
        let a = folder(EngineKind::Postgres, "/a");
        let mut b = folder(EngineKind::Postgres, "/a");
        b.name = "b".into();
        assert!(a.same_target(&b) && b.same_target(&a));
        for other in [
            folder(EngineKind::Postgres, "/b"),
            folder(EngineKind::Sqlite, "/a"),
            ConnectionProfile::new("server"),
            ConnectionProfile::sqlite("file", SqliteSettings::new("/a")),
        ] {
            assert!(!a.same_target(&other), "{other:?}");
            assert!(!other.same_target(&a), "{other:?}");
        }
    }

    #[test]
    fn the_refusal_names_the_folder() {
        assert_eq!(
            nothing_runs_here("Shop schema"),
            "Shop schema is a folder of DDL files, so nothing runs here."
        );
    }

    #[test]
    fn ipv6_host() {
        let (p, _) = ConnectionProfile::from_url("postgres://u@[::1]:5433/d").unwrap();
        assert_eq!((p.host.as_str(), p.port), ("::1", 5433));
        assert!(p.to_url().contains("[::1]:5433"));
    }

    #[test]
    fn validation() {
        let mut p = ConnectionProfile::new("x");
        assert!(p.validate().is_ok());
        p.name = " ".into();
        assert!(p.validate().is_err());
        p.name = "x".into();
        p.port = 0;
        assert!(p.validate().is_err());
        p.port = 5432;
        p.tls.mode = TlsMode::VerifyFull;
        p.tls.ca_path = Some("/definitely/not/here.crt".into());
        assert!(
            p.validate()
                .unwrap_err()
                .to_string()
                .contains("CA file not found")
        );
        p.tls.ca_path = None;
        p.tls.client_cert = Some("/x".into());
        assert!(p.validate().is_err());
    }

    #[test]
    fn a_profiles_engine_is_the_server_it_reached_last() {
        use crate::EngineKind;
        let (mut p, _) = ConnectionProfile::from_url("postgresql://u@h/d").unwrap();
        assert_eq!(p.engine_reached(None), EngineKind::Postgres);
        assert_eq!(
            p.engine_reached(Some("CockroachDB v26.1.0")),
            EngineKind::Cockroach
        );
        p.expected_flavor = Some(ServerFlavor::Cockroach);
        assert_eq!(p.engine_reached(None), EngineKind::Cockroach);
        assert_eq!(p.engine_reached(Some("")), EngineKind::Cockroach);
        // A folder reaches no server: one it was before says nothing about its dialect.
        p.ddl = Some(DdlSettings {
            path: PathBuf::from("/db"),
            schema: None,
            read_first: Vec::new(),
        });
        p.engine = EngineKind::Sqlite;
        assert_eq!(
            p.engine_reached(Some("CockroachDB v26.1.0")),
            EngineKind::Sqlite
        );
    }
}
