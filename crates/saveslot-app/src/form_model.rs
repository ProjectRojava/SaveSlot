//! Plain-data model of the connection form (no GPUI): conversion to/from profiles and URL paste.

use std::path::{Path, PathBuf};

use saveslot_core::{
    AuthMethod, AuthSource, Capabilities, ConnectionProfile, CoreError, DEFAULT_CRDB_PORT,
    DEFAULT_MYSQL_PORT, DEFAULT_PG_PORT, DdlSettings, DuckDbOpenMode, DuckDbSettings, EngineKind,
    EnvTag, SqliteOpenMode, SqliteSettings, TlsMode, dialect_for, is_local_host, is_socket_path,
};

/// How a database file is opened, in the order the form lists them. The last is for an engine that
/// can also hold a database in memory.
pub const OPEN_MODES: [&str; 4] = [
    "Read and write",
    "Read only",
    "Create the file if missing",
    "In memory",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileMode {
    #[default]
    ReadWrite,
    ReadOnly,
    Create,
    Memory,
}

impl From<SqliteOpenMode> for FileMode {
    fn from(m: SqliteOpenMode) -> Self {
        match m {
            SqliteOpenMode::ReadWrite => Self::ReadWrite,
            SqliteOpenMode::ReadOnly => Self::ReadOnly,
            SqliteOpenMode::Create => Self::Create,
        }
    }
}

impl From<FileMode> for SqliteOpenMode {
    /// The form offers SQLite no database in memory.
    fn from(m: FileMode) -> Self {
        match m {
            FileMode::ReadWrite | FileMode::Memory => Self::ReadWrite,
            FileMode::ReadOnly => Self::ReadOnly,
            FileMode::Create => Self::Create,
        }
    }
}

impl From<DuckDbOpenMode> for FileMode {
    fn from(m: DuckDbOpenMode) -> Self {
        match m {
            DuckDbOpenMode::ReadWrite => Self::ReadWrite,
            DuckDbOpenMode::ReadOnly => Self::ReadOnly,
            DuckDbOpenMode::Create => Self::Create,
            DuckDbOpenMode::Memory => Self::Memory,
        }
    }
}

impl From<FileMode> for DuckDbOpenMode {
    fn from(m: FileMode) -> Self {
        match m {
            FileMode::ReadWrite => Self::ReadWrite,
            FileMode::ReadOnly => Self::ReadOnly,
            FileMode::Create => Self::Create,
            FileMode::Memory => Self::Memory,
        }
    }
}

pub fn open_mode_name(m: FileMode) -> &'static str {
    let [read_write, read_only, create, memory] = OPEN_MODES;
    match m {
        FileMode::ReadWrite => read_write,
        FileMode::ReadOnly => read_only,
        FileMode::Create => create,
        FileMode::Memory => memory,
    }
}

pub fn open_mode_from_name(name: &str) -> FileMode {
    match OPEN_MODES.iter().position(|n| *n == name) {
        Some(1) => FileMode::ReadOnly,
        Some(2) => FileMode::Create,
        Some(3) => FileMode::Memory,
        _ => FileMode::ReadWrite,
    }
}

/// The recent files an engine's form offers. The engines share one list, so it goes by the name:
/// `.duckdb` and `.ddb` files are DuckDB's, and `.db` is used by both.
pub fn recent_files_for(engine: EngineKind, files: &[PathBuf]) -> Vec<PathBuf> {
    files
        .iter()
        .filter(|path| {
            let extension = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let duck = extension == "duckdb" || extension == "ddb";
            if engine == EngineKind::DuckDb {
                duck || extension == "db"
            } else {
                !duck
            }
        })
        .cloned()
        .collect()
}

/// The password source choices, in the order the form lists them.
pub const AUTH_SOURCES: [&str; 6] = [
    "Keychain / password field",
    "Ask every time",
    "Ask once per run",
    "~/.pgpass",
    "Environment variable",
    "Command",
];

/// The source for MySQL and MariaDB profiles: not in [`AUTH_SOURCES`] because that list is what
/// every engine's form offers; the connection form adds it by capability.
pub const MY_CNF_SOURCE: &str = "~/.my.cnf";

pub fn auth_source_name(s: &AuthSource) -> &'static str {
    match s {
        AuthSource::Keychain => AUTH_SOURCES[0],
        AuthSource::AskEveryTime => AUTH_SOURCES[1],
        AuthSource::RememberUntilRestart => AUTH_SOURCES[2],
        AuthSource::PgPass => AUTH_SOURCES[3],
        AuthSource::EnvVar { .. } => AUTH_SOURCES[4],
        AuthSource::Command { .. } => AUTH_SOURCES[5],
        AuthSource::MyCnf => MY_CNF_SOURCE,
    }
}

/// The second field of the form for sources that need one: a variable name or a command line.
pub fn auth_source_detail(s: &AuthSource) -> String {
    match s {
        AuthSource::EnvVar { name } => name.clone(),
        AuthSource::Command { program, args } => {
            let mut parts = vec![program.clone()];
            parts.extend(args.iter().cloned());
            saveslot_core::join_command_line(&parts)
        }
        _ => String::new(),
    }
}

pub fn auth_source_from_form(name: &str, detail: &str) -> Result<AuthSource, CoreError> {
    Ok(match name {
        n if n == AUTH_SOURCES[1] => AuthSource::AskEveryTime,
        n if n == AUTH_SOURCES[2] => AuthSource::RememberUntilRestart,
        n if n == AUTH_SOURCES[3] => AuthSource::PgPass,
        n if n == MY_CNF_SOURCE => AuthSource::MyCnf,
        n if n == AUTH_SOURCES[4] => AuthSource::EnvVar {
            name: detail.trim().to_owned(),
        },
        n if n == AUTH_SOURCES[5] => {
            let mut parts = saveslot_core::split_command_line(detail)
                .map_err(|e| CoreError::Invalid(format!("password command: {e}")))?;
            if parts.is_empty() {
                return Err(CoreError::Invalid(
                    "the password command must name a program".into(),
                ));
            }
            let program = parts.remove(0);
            AuthSource::Command {
                program,
                args: parts,
            }
        }
        _ => AuthSource::Keychain,
    })
}

/// How the connection is routed, in the order the form lists them.
pub const ROUTES: [&str; 3] = ["Direct", "SOCKS5 proxy", "HTTP proxy (CONNECT)"];

/// `host:port` or `[v6]:port`.
pub fn parse_host_port(s: &str) -> Result<(String, u16), CoreError> {
    let bad = || CoreError::Invalid("the proxy address must look like host:port".into());
    let s = s.trim();
    let (host, port) = s.rsplit_once(':').ok_or_else(bad)?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port: u16 = port.parse().map_err(|_| bad())?;
    if host.is_empty() || port == 0 {
        return Err(bad());
    }
    Ok((host.to_owned(), port))
}

pub fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub fn route_name(t: &saveslot_core::Transport) -> &'static str {
    match t {
        saveslot_core::Transport::Direct => ROUTES[0],
        saveslot_core::Transport::Socks5 { .. } => ROUTES[1],
        saveslot_core::Transport::HttpConnect { .. } => ROUTES[2],
    }
}

/// What the form shows for an engine's capabilities, so a field appears because the engine has the
/// capability and not because of which engine it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormLayout {
    /// Host, port, user and password, plus the Security and Proxy tabs.
    pub server_fields: bool,
    /// The database file and its open mode.
    pub file_field: bool,
    /// The open modes, in the order the form lists them.
    pub open_modes: Vec<&'static str>,
    pub socket_field: bool,
    /// Lock and idle-in-transaction timeouts, application name, `SET` lines, startup script.
    pub pg_session_fields: bool,
    pub statement_timeout: bool,
    /// The password sources, in the order the form lists them.
    pub auth_sources: Vec<&'static str>,
    /// The TLS modes the engine can honour.
    pub tls_modes: Vec<TlsMode>,
    /// The folder, dialect, schema and "read first" of a DDL folder, which has nothing else.
    pub ddl_fields: bool,
}

impl FormLayout {
    pub fn for_capabilities(caps: Capabilities) -> Self {
        let server_fields = caps.contains(Capabilities::NETWORK);
        let mut auth_sources = AUTH_SOURCES.to_vec();
        if !caps.contains(Capabilities::PGPASS_FILE) {
            auth_sources.retain(|s| *s != AUTH_SOURCES[3]);
        }
        if caps.contains(Capabilities::MY_CNF_FILE) {
            // After the sources every engine has, before the two that need a detail field.
            auth_sources.insert(auth_sources.len() - 2, MY_CNF_SOURCE);
        }
        let mut open_modes = OPEN_MODES.to_vec();
        if !caps.contains(Capabilities::IN_MEMORY) {
            open_modes.truncate(3);
        }
        Self {
            server_fields,
            file_field: caps.contains(Capabilities::LOCAL_FILE),
            open_modes,
            socket_field: caps.contains(Capabilities::LOCAL_SOCKET),
            pg_session_fields: caps.contains(Capabilities::PG_SESSION_SETTINGS),
            statement_timeout: server_fields && caps.contains(Capabilities::STATEMENT_TIMEOUT),
            auth_sources,
            tls_modes: TlsMode::ALL
                .into_iter()
                .filter(|m| *m != TlsMode::VerifyCa || caps.contains(Capabilities::TLS_VERIFY_CA))
                .collect(),
            ddl_fields: false,
        }
    }

    /// A DDL folder's dialect is one of the engines, so no capability tells it apart.
    pub fn for_ddl_folder() -> Self {
        Self {
            server_fields: false,
            file_field: false,
            open_modes: Vec::new(),
            socket_field: false,
            pg_session_fields: false,
            statement_timeout: false,
            auth_sources: Vec::new(),
            tls_modes: Vec::new(),
            ddl_fields: true,
        }
    }
}

/// What the connection test adds when the password came from `~/.my.cnf`: the options in the file
/// that SaveSlot does not use, by name only (their values may be secrets).
pub fn my_cnf_ignored_note(ignored: &[String]) -> Option<String> {
    (!ignored.is_empty()).then(|| {
        format!(
            "~/.my.cnf also sets {}, which SaveSlot does not use. Set them on the connection instead.",
            ignored.join(", ")
        )
    })
}

/// The port a server engine listens on unless told otherwise.
fn default_port(engine: EngineKind) -> Option<u16> {
    match engine {
        EngineKind::Postgres => Some(DEFAULT_PG_PORT),
        EngineKind::MySql | EngineKind::MariaDb => Some(DEFAULT_MYSQL_PORT),
        EngineKind::Cockroach | EngineKind::Sqlite | EngineKind::DuckDb => None,
    }
}

/// The engines a folder of DDL files can be written for. SaveSlot does not write DuckDB's DDL yet.
pub(crate) fn ddl_dialects() -> impl Iterator<Item = EngineKind> {
    EngineKind::ALL
        .into_iter()
        .filter(|e| *e != EngineKind::DuckDb)
}

/// The port to show after the engine choice changes: a port that is still the old engine's default
/// follows the new engine, a port the user typed stays.
pub fn port_after_engine_change(from: EngineKind, to: EngineKind, port: &str) -> String {
    let (Some(old), Some(new)) = (default_port(from), default_port(to)) else {
        return port.to_owned();
    };
    let port = port.trim();
    if port.is_empty() || port.parse() == Ok(old) {
        new.to_string()
    } else {
        port.to_owned()
    }
}

/// The environment tags the form offers, in the order it shows them.
pub const ENV_CHOICES: [EnvTag; 4] = [EnvTag::None, EnvTag::Dev, EnvTag::Staging, EnvTag::Prod];

/// Which of the form's optional tabs differ from a new connection's defaults, so the tab can say
/// so without being opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Customised {
    pub security: bool,
    pub proxy: bool,
    pub session: bool,
}

/// The schema to show after the dialect choice changes: the old dialect's own follows to the new
/// one's, a schema the user typed stays.
pub fn schema_after_dialect_change(from: EngineKind, to: EngineKind, schema: &str) -> String {
    if schema.trim().is_empty() || schema.trim() == dialect_for(from).default_schema() {
        dialect_for(to).default_schema().to_owned()
    } else {
        schema.to_owned()
    }
}

/// `path` with a leading `~` as the home folder. `~name` is left alone: whose home that is, only
/// a shell knows.
fn expand_home(path: &str) -> PathBuf {
    let typed = Path::new(path);
    match (typed.strip_prefix("~"), std::env::home_dir()) {
        (Ok(rest), Some(home)) if rest.as_os_str().is_empty() => home,
        (Ok(rest), Some(home)) => home.join(rest),
        _ => typed.to_owned(),
    }
}

/// What the form holds for a DDL folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DdlForm {
    pub path: String,
    pub dialect: EngineKind,
    /// The schema of names written without one.
    pub schema: String,
    /// Files and subfolders to read first, one per line.
    pub read_first: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormValues {
    /// Set when the type is DDL folder. The fields of the other types are then not used.
    pub ddl: Option<DdlForm>,
    /// Postgres stands for both PostgreSQL-wire engines (CockroachDB is detected on connect) and
    /// MySql for MySQL and MariaDB (the flavour is read from the server's version).
    pub engine: EngineKind,
    /// SQLite and DuckDB: the database file and how to open it.
    pub file_path: String,
    pub open_mode: FileMode,
    /// MySQL and MariaDB: a socket file or named pipe on this computer, instead of host and port.
    pub socket: String,
    pub name: String,
    /// Folder path as typed (`Prod/EU`); empty is the root.
    pub folder: String,
    pub host: String,
    pub port: String,
    pub database: String,
    pub user: String,
    pub password: String,
    /// One of [`AUTH_SOURCES`].
    pub auth_source: String,
    /// Variable name or command line, for the sources that need one.
    pub auth_detail: String,
    pub save_password: bool,
    /// The connection signs in without a password (a connection string that had none), so an
    /// empty password field is not something to ask about at connect.
    pub passwordless: bool,
    pub read_only: bool,
    pub color: EnvTag,
    pub tls_mode: TlsMode,
    pub ca_path: String,
    pub client_cert: String,
    pub client_key: String,
    /// Session options as typed: seconds ("" = leave alone), settings text and a SQL script.
    pub statement_timeout: String,
    pub lock_timeout: String,
    pub idle_tx_timeout: String,
    pub app_suffix: String,
    pub keepalive: String,
    /// One of [`ROUTES`], and for the proxy routes `host:port`, user and password. A blank password
    /// keeps the saved one.
    pub route: String,
    pub proxy_addr: String,
    pub proxy_user: String,
    pub proxy_password: String,
    pub extra_sets: String,
    pub startup_script: String,
}

/// Seconds typed in a form field: empty is "not set".
fn parse_secs(label: &str, s: &str) -> Result<Option<u64>, CoreError> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    s.parse()
        .map(Some)
        .map_err(|_| CoreError::Invalid(format!("{label} must be a whole number of seconds")))
}

impl FormValues {
    #[cfg(test)]
    pub fn blank() -> Self {
        Self::from_profile(&ConnectionProfile::new(""))
    }

    pub fn from_profile(p: &ConnectionProfile) -> Self {
        let Some(d) = &p.ddl else {
            return Self::from_connection(p);
        };
        // A folder has nothing for the other types' fields: they start as a new connection's.
        Self {
            ddl: Some(DdlForm {
                path: d.path.to_string_lossy().into_owned(),
                dialect: p.engine,
                schema: d.default_schema(p.engine),
                read_first: d.read_first.join("\n"),
            }),
            name: p.name.clone(),
            folder: p.folder.clone().unwrap_or_default(),
            color: p.color,
            ..Self::from_connection(&ConnectionProfile::new(""))
        }
    }

    /// The fields of a server or file connection.
    fn from_connection(p: &ConnectionProfile) -> Self {
        let s = |o: &Option<PathBuf>| {
            o.as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        Self {
            ddl: None,
            engine: match p.engine {
                EngineKind::Postgres | EngineKind::Cockroach => EngineKind::Postgres,
                EngineKind::MySql | EngineKind::MariaDb => EngineKind::MySql,
                engine @ (EngineKind::Sqlite | EngineKind::DuckDb) => engine,
            },
            file_path: p
                .file_path()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            open_mode: match (&p.sqlite, &p.duckdb) {
                (Some(s), _) => s.open_mode.into(),
                (None, Some(d)) => d.open_mode.into(),
                (None, None) => FileMode::default(),
            },
            socket: if is_socket_path(&p.host) {
                p.host.clone()
            } else {
                String::new()
            },
            name: p.name.clone(),
            folder: p.folder.clone().unwrap_or_default(),
            // A socket path is shown in its own field, not as a host name.
            host: if is_socket_path(&p.host) {
                String::new()
            } else {
                p.host.clone()
            },
            port: p.port.to_string(),
            database: p.database.clone(),
            user: p.user.clone(),
            password: String::new(),
            auth_source: auth_source_name(&p.auth_source).to_owned(),
            auth_detail: auth_source_detail(&p.auth_source),
            save_password: true,
            passwordless: p.auth == AuthMethod::None,
            read_only: p.read_only,
            color: p.color,
            tls_mode: p.tls.mode,
            ca_path: s(&p.tls.ca_path),
            client_cert: s(&p.tls.client_cert),
            client_key: s(&p.tls.client_key),
            statement_timeout: opt_secs(p.session.statement_timeout_secs),
            lock_timeout: opt_secs(p.session.lock_timeout_secs),
            idle_tx_timeout: opt_secs(p.session.idle_in_transaction_timeout_secs),
            route: route_name(&p.transport).to_owned(),
            proxy_addr: match &p.transport {
                saveslot_core::Transport::Direct => String::new(),
                saveslot_core::Transport::Socks5 { host, port, .. }
                | saveslot_core::Transport::HttpConnect { host, port, .. } => {
                    format_host_port(host, *port)
                }
            },
            proxy_user: match &p.transport {
                saveslot_core::Transport::Socks5 { user, .. }
                | saveslot_core::Transport::HttpConnect { user, .. } => {
                    user.clone().unwrap_or_default()
                }
                saveslot_core::Transport::Direct => String::new(),
            },
            proxy_password: String::new(),
            app_suffix: p.session.app_name_suffix.clone(),
            keepalive: if p.session.keepalive_secs == 0 {
                String::new()
            } else {
                p.session.keepalive_secs.to_string()
            },
            extra_sets: saveslot_core::format_extra_sets(&p.session.extra_sets),
            startup_script: p.session.startup_script.clone(),
        }
    }

    /// What the Security, Proxy and Session tabs hold beyond a new connection's defaults.
    pub fn customised(&self) -> Customised {
        let d = Self::from_profile(&ConnectionProfile::new(""));
        Customised {
            security: self.tls_mode != d.tls_mode
                || [&self.ca_path, &self.client_cert, &self.client_key]
                    .iter()
                    .any(|s| !s.trim().is_empty()),
            proxy: self.route != d.route,
            session: [
                &self.statement_timeout,
                &self.lock_timeout,
                &self.idle_tx_timeout,
                &self.app_suffix,
                &self.keepalive,
                &self.extra_sets,
                &self.startup_script,
            ]
            .iter()
            .any(|s| !s.trim().is_empty()),
        }
    }

    /// Apply a pasted `postgres://` URL. The password moves into the password field. A URL for
    /// this machine marks a connection with no environment yet as Dev; a chosen one is kept.
    pub fn apply_url(&mut self, url: &str) -> Result<(), CoreError> {
        let (p, pw) = ConnectionProfile::from_url(url)?;
        let keep_name = std::mem::take(&mut self.name);
        let keep_folder = std::mem::take(&mut self.folder);
        let keep_save = self.save_password;
        let keep_ro = self.read_only;
        let keep_color = self.color;
        *self = Self::from_profile(&p);
        // Left as it was, empty or not: an empty name is filled with the host on save, and the
        // form shows that in the placeholder instead of repeating the host in the field.
        self.name = keep_name;
        self.folder = keep_folder;
        self.save_password = keep_save;
        self.read_only = keep_ro;
        self.color = match keep_color {
            EnvTag::None if is_local_host(&p.host) => EnvTag::Dev,
            kept => kept,
        };
        self.passwordless = pw.is_none();
        self.password = pw.unwrap_or_default();
        Ok(())
    }

    /// Build a profile, starting from `base` (keeps id, options, timeout, ...).
    pub fn to_profile(&self, base: &ConnectionProfile) -> Result<ConnectionProfile, CoreError> {
        if let Some(ddl) = &self.ddl {
            return self.to_ddl_profile(ddl, base);
        }
        if !self.engine.is_networked() {
            return self.to_file_profile(base);
        }
        let port: u16 =
            self.port.trim().parse().map_err(|_| {
                CoreError::Invalid("port must be a number between 1 and 65535".into())
            })?;
        let opt = |s: &str| (!s.trim().is_empty()).then(|| PathBuf::from(s.trim()));
        let mut p = base.clone();
        let socket = self.socket.trim();
        let local_socket = FormLayout::for_capabilities(self.engine.capabilities()).socket_field
            && !socket.is_empty();
        p.host = if local_socket {
            socket.to_owned()
        } else {
            self.host.trim().to_owned()
        };
        // An unnamed server connection is named after its host, as a pasted URL is.
        p.name = match self.name.trim() {
            "" => p.host.clone(),
            n => n.to_owned(),
        };
        p.folder =
            saveslot_core::folders::normalize_path(&self.folder).map_err(CoreError::Invalid)?;
        p.port = port;
        p.database = self.database.trim().to_owned();
        p.user = self.user.trim().to_owned();
        p.read_only = self.read_only;
        p.color = self.color;
        p.tls.mode = self.tls_mode;
        p.tls.ca_path = opt(&self.ca_path);
        p.tls.client_cert = opt(&self.client_cert);
        p.tls.client_key = opt(&self.client_key);
        p.session = saveslot_core::SessionOptions {
            statement_timeout_secs: parse_secs("Statement timeout", &self.statement_timeout)?,
            lock_timeout_secs: parse_secs("Lock timeout", &self.lock_timeout)?,
            idle_in_transaction_timeout_secs: parse_secs(
                "Idle-in-transaction timeout",
                &self.idle_tx_timeout,
            )?,
            app_name_suffix: self.app_suffix.trim().to_owned(),
            extra_sets: saveslot_core::parse_extra_sets(&self.extra_sets)?,
            startup_script: self.startup_script.trim_end().to_owned(),
            keepalive_secs: parse_secs("Keep-alive interval", &self.keepalive)?.unwrap_or(0),
        };
        p.transport = if self.route == ROUTES[0] || local_socket {
            // A socket is on this computer, so there is nothing for a proxy to reach.
            saveslot_core::Transport::Direct
        } else {
            let (host, port) = parse_host_port(&self.proxy_addr)?;
            let user =
                (!self.proxy_user.trim().is_empty()).then(|| self.proxy_user.trim().to_owned());
            if self.route == ROUTES[1] {
                saveslot_core::Transport::Socks5 { host, port, user }
            } else {
                saveslot_core::Transport::HttpConnect { host, port, user }
            }
        };
        // A typed proxy password rides on the profile to its owner, which moves it to the keychain.
        p.proxy_password = (!self.proxy_password.is_empty()
            && p.transport != saveslot_core::Transport::Direct)
            .then(|| saveslot_core::Secret::new(self.proxy_password.clone()));
        p.auth_source = auth_source_from_form(&self.auth_source, &self.auth_detail)?;
        p.auth = if p.tls.client_cert.is_some() && self.password.is_empty() {
            AuthMethod::Cert
        } else if p.auth_source != AuthSource::Keychain {
            AuthMethod::Password
        } else if self.password.is_empty() && (self.passwordless || !self.save_password) {
            AuthMethod::None
        } else {
            AuthMethod::Password
        };
        p.engine = match (self.engine, base.engine) {
            // The flavour a MySQL-family profile already has is the server's to confirm.
            (EngineKind::MySql, EngineKind::MariaDb) => EngineKind::MariaDb,
            (engine, _) => engine,
        };
        if p.engine == EngineKind::Postgres
            && p.port == DEFAULT_CRDB_PORT
            && p.expected_flavor.is_none()
        {
            p.expected_flavor = Some(saveslot_core::ServerFlavor::Cockroach);
        }
        p.sqlite = None;
        p.duckdb = None;
        p.ddl = None;
        p.validate()?;
        Ok(p)
    }

    /// A database in memory has no file to name.
    pub fn shows_file_path(&self) -> bool {
        self.open_mode != FileMode::Memory
            || !self.engine.capabilities().contains(Capabilities::IN_MEMORY)
    }

    /// A DDL folder: the folder and how to read it, with name, folder in the list and colour.
    fn to_ddl_profile(
        &self,
        ddl: &DdlForm,
        base: &ConnectionProfile,
    ) -> Result<ConnectionProfile, CoreError> {
        let path = expand_home(ddl.path.trim());
        let name = match self.name.trim() {
            // `.` and `/` have no last part, and the refusal must be about the path.
            "" => path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            n => n.to_owned(),
        };
        // The dialect's own schema is left out, unless the profile already spelled it out.
        let schema = ddl.schema.trim();
        let spelled_out = base.ddl.as_ref().and_then(|d| d.schema.as_deref()) == Some(schema);
        let settings = DdlSettings {
            path,
            schema: (!schema.is_empty()
                && (schema != dialect_for(ddl.dialect).default_schema() || spelled_out))
                .then(|| schema.to_owned()),
            read_first: ddl
                .read_first
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        let mut p = if base.ddl.is_some() {
            base.clone()
        } else {
            // Nothing of a server or file connection comes along.
            let mut p = ConnectionProfile::ddl_folder(&name, ddl.dialect, settings.clone());
            p.id = base.id;
            p
        };
        // Set once: virtual keys, mappings and drafts are stored under it.
        if p.database.is_empty() {
            p.database = name.clone();
        }
        p.name = name;
        p.engine = ddl.dialect;
        p.ddl = Some(settings);
        p.folder =
            saveslot_core::folders::normalize_path(&self.folder).map_err(CoreError::Invalid)?;
        p.color = self.color;
        p.validate()?;
        Ok(p)
    }

    /// A SQLite or DuckDB profile: the file, open mode and the fields that still apply (name,
    /// folder, colour, read-only, startup script). Server, TLS, route and password fields are
    /// ignored.
    fn to_file_profile(&self, base: &ConnectionProfile) -> Result<ConnectionProfile, CoreError> {
        // A path typed before "In memory" was chosen is not saved.
        let path = if self.shows_file_path() {
            PathBuf::from(self.file_path.trim())
        } else {
            PathBuf::new()
        };
        let mut p = base.clone();
        p.name = match self.name.trim() {
            "" if !self.shows_file_path() => "In memory".into(),
            // An unnamed file connection is named after the file.
            "" => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            n => n.to_owned(),
        };
        p.folder =
            saveslot_core::folders::normalize_path(&self.folder).map_err(CoreError::Invalid)?;
        p.engine = self.engine;
        if self.engine == EngineKind::DuckDb {
            p.sqlite = None;
            let settings = DuckDbSettings {
                path,
                open_mode: self.open_mode.into(),
            };
            p.database = settings.database_name();
            p.read_only = self.read_only || self.open_mode == FileMode::ReadOnly;
            p.duckdb = Some(settings);
        } else {
            p.duckdb = None;
            let settings = p.sqlite.get_or_insert_with(|| SqliteSettings::new(""));
            settings.path = path;
            settings.open_mode = self.open_mode.into();
            p.database = "main".into();
            p.read_only = self.read_only || self.open_mode == FileMode::ReadOnly;
        }
        p.ddl = None;
        p.auth = AuthMethod::None;
        p.color = self.color;
        p.transport = saveslot_core::Transport::Direct;
        p.proxy_password = None;
        p.expected_flavor = None;
        p.session.startup_script = self.startup_script.trim_end().to_owned();
        p.validate()?;
        Ok(p)
    }
}

fn opt_secs(v: Option<u64>) -> String {
    v.map(|n| n.to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_url_for_this_machine_marks_an_unset_environment_as_dev() {
        let mut f = FormValues::blank();
        f.apply_url("postgresql://u@localhost:26258/cas").unwrap();
        assert_eq!(f.color, EnvTag::Dev);
        f.apply_url("postgres://u@[::1]/db").unwrap();
        assert_eq!(f.color, EnvTag::Dev);

        let mut remote = FormValues::blank();
        remote
            .apply_url("postgresql://u@db.example.com/app")
            .unwrap();
        assert_eq!(remote.color, EnvTag::None);

        let mut chosen = FormValues::blank();
        chosen.color = EnvTag::Prod;
        chosen.apply_url("postgresql://u@127.0.0.1/app").unwrap();
        assert_eq!(chosen.color, EnvTag::Prod, "a chosen environment is kept");
    }

    #[test]
    fn a_pasted_url_without_a_password_signs_in_without_asking_for_one() {
        for url in ["mysql://app@h/d", "postgresql://u@h/d"] {
            let mut f = FormValues::blank();
            f.apply_url(url).unwrap();
            let p = f.to_profile(&ConnectionProfile::new("")).unwrap();
            assert_eq!(p.auth, AuthMethod::None, "{url}");
            // Opening and saving the profile again must not bring the prompt back.
            let again = FormValues::from_profile(&p).to_profile(&p).unwrap();
            assert_eq!(again.auth, AuthMethod::None, "{url}");
        }
    }

    #[test]
    fn a_password_in_the_url_or_typed_after_it_is_still_used() {
        let base = ConnectionProfile::new("");
        let mut f = FormValues::blank();
        f.apply_url("postgresql://u:pw@h/d").unwrap();
        assert_eq!(f.to_profile(&base).unwrap().auth, AuthMethod::Password);
        f.apply_url("postgresql://u@h/d").unwrap();
        f.password = "typed".into();
        assert_eq!(f.to_profile(&base).unwrap().auth, AuthMethod::Password);
        assert!(f.save_password, "a typed password is still saved");
        // Another source for the password was chosen on purpose.
        f.password.clear();
        f.auth_source = AUTH_SOURCES[1].into();
        assert_eq!(f.to_profile(&base).unwrap().auth, AuthMethod::Password);
    }

    #[test]
    fn pasted_url_fills_the_form_and_moves_the_password() {
        let mut f = FormValues::blank();
        f.name = "Keep me".into();
        f.read_only = true;
        f.apply_url(
            "postgresql://user:pw@host:26257/db?sslmode=verify-full&sslrootcert=/path/ca.crt",
        )
        .unwrap();
        assert_eq!(
            (
                f.user.as_str(),
                f.password.as_str(),
                f.host.as_str(),
                f.port.as_str(),
                f.database.as_str()
            ),
            ("user", "pw", "host", "26257", "db")
        );
        assert_eq!(f.tls_mode, TlsMode::VerifyFull);
        assert_eq!(f.ca_path, "/path/ca.crt");
        assert_eq!(f.name, "Keep me");
        assert!(f.read_only);
    }

    #[test]
    fn a_pasted_url_leaves_an_empty_name_empty() {
        let mut f = FormValues::blank();
        f.apply_url("postgres://u@db.example.com/x").unwrap();
        assert_eq!(f.name, "");
        let base = ConnectionProfile::new("");
        assert_eq!(f.to_profile(&base).unwrap().name, "db.example.com");
    }

    #[test]
    fn an_unnamed_server_connection_is_named_after_its_host() {
        let base = ConnectionProfile::new("");
        let mut f = FormValues::from_profile(&base);
        f.host = " db.example.com ".into();
        f.user = "me".into();
        assert_eq!(f.to_profile(&base).unwrap().name, "db.example.com");
        f.name = "Reports".into();
        assert_eq!(f.to_profile(&base).unwrap().name, "Reports");
        f.name = "  ".into();
        f.host = "".into();
        assert!(f.to_profile(&base).is_err(), "no host, no name");
    }

    #[test]
    fn only_tabs_that_differ_from_the_defaults_count_as_customised() {
        let mut f = FormValues::blank();
        assert_eq!(f.customised(), Customised::default());
        // The Connection tab's fields never mark the optional tabs.
        f.host = "db".into();
        f.password = "pw".into();
        f.color = EnvTag::Prod;
        assert_eq!(f.customised(), Customised::default());
        f.ca_path = "/ca.pem".into();
        assert!(f.customised().security);
        f.ca_path.clear();
        f.tls_mode = TlsMode::VerifyFull;
        assert!(f.customised().security);
        f.route = ROUTES[1].into();
        assert!(f.customised().proxy);
        f.startup_script = "set role x;".into();
        assert_eq!(
            f.customised(),
            Customised {
                security: true,
                proxy: true,
                session: true
            }
        );
    }

    #[test]
    fn to_profile_keeps_identity_and_validates() {
        let base = ConnectionProfile::new("a");
        let mut f = FormValues::from_profile(&base);
        f.name = "  New ".into();
        f.port = "26257".into();
        let p = f.to_profile(&base).unwrap();
        assert_eq!((p.id, p.name.as_str(), p.port), (base.id, "New", 26257));
        assert_eq!(
            p.expected_flavor,
            Some(saveslot_core::ServerFlavor::Cockroach)
        );
        f.port = "abc".into();
        assert!(f.to_profile(&base).is_err());
        f.port = "5432".into();
        f.host = "".into();
        assert!(f.to_profile(&base).is_err());
    }

    #[test]
    fn password_sources_round_trip_through_the_form() {
        let base = ConnectionProfile::new("a");
        let mut f = FormValues::from_profile(&base);
        assert_eq!(f.auth_source, AUTH_SOURCES[0]);
        for (name, detail, want) in [
            (AUTH_SOURCES[1], "", AuthSource::AskEveryTime),
            (AUTH_SOURCES[3], "", AuthSource::PgPass),
            (
                AUTH_SOURCES[4],
                " DB_PW ",
                AuthSource::EnvVar {
                    name: "DB_PW".into(),
                },
            ),
            (
                AUTH_SOURCES[5],
                r#"op read "op://my vault/db/password""#,
                AuthSource::Command {
                    program: "op".into(),
                    args: vec!["read".into(), "op://my vault/db/password".into()],
                },
            ),
        ] {
            f.auth_source = name.into();
            f.auth_detail = detail.into();
            let p = f.to_profile(&base).unwrap();
            assert_eq!(p.auth_source, want);
            assert_eq!(
                p.auth,
                AuthMethod::Password,
                "an external source is a password login"
            );
            let back = FormValues::from_profile(&p);
            assert_eq!(
                (back.auth_source.as_str(), back.auth_detail.as_str()),
                (name, back.auth_detail.as_str())
            );
            assert_eq!(back.to_profile(&base).unwrap().auth_source, want);
        }
        f.auth_source = AUTH_SOURCES[5].into();
        f.auth_detail = "  ".into();
        assert!(f.to_profile(&base).is_err());
        f.auth_detail = "x 'unclosed".into();
        assert!(f.to_profile(&base).is_err());
        f.auth_source = AUTH_SOURCES[4].into();
        f.auth_detail = "BAD NAME".into();
        assert!(f.to_profile(&base).is_err());
    }

    #[test]
    fn session_options_round_trip_and_bad_input_is_explained() {
        let base = ConnectionProfile::new("a");
        let mut f = FormValues::from_profile(&base);
        f.statement_timeout = "30".into();
        f.lock_timeout = "0".into();
        f.app_suffix = " reports ".into();
        f.keepalive = "20".into();
        f.extra_sets = "# c\nsearch_path = app, public\n".into();
        f.startup_script = "set role analyst;\n\n".into();
        let p = f.to_profile(&base).unwrap();
        assert_eq!(p.session.statement_timeout_secs, Some(30));
        assert_eq!(p.session.lock_timeout_secs, Some(0));
        assert_eq!(p.session.idle_in_transaction_timeout_secs, None);
        assert_eq!(p.session.app_name_suffix, "reports");
        assert_eq!(p.session.extra_sets.len(), 1);
        assert_eq!(p.session.startup_script, "set role analyst;");
        let back = FormValues::from_profile(&p);
        assert_eq!(back.to_profile(&base).unwrap().session, p.session);
        assert!(
            FormValues::from_profile(&base)
                .to_profile(&base)
                .unwrap()
                .session
                .is_default()
        );
        f.statement_timeout = "soon".into();
        assert!(
            f.to_profile(&base)
                .unwrap_err()
                .to_string()
                .contains("Statement timeout")
        );
        f.statement_timeout = "".into();
        f.extra_sets = "x y = 1".into();
        assert!(f.to_profile(&base).is_err());
    }

    #[test]
    fn proxy_routes_round_trip_and_the_password_is_only_transient() {
        let base = ConnectionProfile::new("a");
        let mut f = FormValues::from_profile(&base);
        assert_eq!(f.route, ROUTES[0]);
        f.route = ROUTES[1].into();
        f.proxy_addr = "bastion.example.com:1080".into();
        f.proxy_user = "alice".into();
        f.proxy_password = "ProxyPw".into();
        let p = f.to_profile(&base).unwrap();
        assert_eq!(
            p.transport,
            saveslot_core::Transport::Socks5 {
                host: "bastion.example.com".into(),
                port: 1080,
                user: Some("alice".into())
            }
        );
        assert_eq!(
            p.proxy_password.as_ref().map(|s| s.expose()),
            Some("ProxyPw")
        );
        assert!(!format!("{p:?}").contains("ProxyPw"), "never printed");
        assert!(
            !serde_json::to_string(&p).unwrap().contains("ProxyPw"),
            "never serialized"
        );
        let back = FormValues::from_profile(&p);
        assert_eq!(
            (
                back.route.as_str(),
                back.proxy_addr.as_str(),
                back.proxy_user.as_str()
            ),
            (ROUTES[1], "bastion.example.com:1080", "alice")
        );
        assert_eq!(back.proxy_password, "", "the saved password is never shown");
        f.route = ROUTES[2].into();
        f.proxy_addr = "[::1]:3128".into();
        let p = f.to_profile(&base).unwrap();
        assert!(
            matches!(&p.transport, saveslot_core::Transport::HttpConnect { host, port: 3128, .. } if host == "::1")
        );
        f.route = ROUTES[0].into();
        let p = f.to_profile(&base).unwrap();
        assert!(
            p.proxy_password.is_none(),
            "direct routes carry no proxy password"
        );
        f.route = ROUTES[1].into();
        for bad in ["", "nohost", "host:0", "host:99999", ":1080"] {
            f.proxy_addr = bad.into();
            assert!(f.to_profile(&base).is_err(), "{bad}");
        }
    }

    #[test]
    fn password_never_lands_in_the_profile() {
        let base = ConnectionProfile::new("a");
        let mut f = FormValues::from_profile(&base);
        f.password = "TopSecret".into();
        let p = f.to_profile(&base).unwrap();
        assert!(!format!("{p:?}").contains("TopSecret"));
    }

    #[test]
    fn a_sqlite_form_builds_a_file_profile_and_ignores_the_server_fields() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("app.db");
        let base = ConnectionProfile::new("");
        let mut f = FormValues::from_profile(&base);
        f.engine = EngineKind::Sqlite;
        f.file_path = file.to_string_lossy().into_owned();
        f.port = "not a port".into();
        // The file does not exist yet: only the create mode accepts that.
        assert!(f.to_profile(&base).is_err());
        f.open_mode = FileMode::Create;
        let p = f.to_profile(&base).unwrap();
        assert_eq!(p.engine, EngineKind::Sqlite);
        assert_eq!(
            p.name, "app.db",
            "an unnamed file connection is named after the file"
        );
        assert_eq!(p.auth, AuthMethod::None);
        assert_eq!(
            p.sqlite.as_ref().map(|s| s.path.clone()),
            Some(file.clone())
        );
        let back = FormValues::from_profile(&p);
        assert_eq!(back.engine, EngineKind::Sqlite);
        assert_eq!(back.open_mode, FileMode::Create);
        assert_eq!(back.file_path, f.file_path);

        f.read_only = true;
        assert!(
            f.to_profile(&base).is_err(),
            "read-only cannot create the file"
        );
        std::fs::write(&file, b"").unwrap();
        f.open_mode = FileMode::ReadOnly;
        f.read_only = false;
        assert!(f.to_profile(&base).unwrap().read_only);
    }

    #[test]
    fn switching_a_file_profile_back_to_a_server_drops_the_file_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.db");
        std::fs::write(&file, b"").unwrap();
        let base = ConnectionProfile::sqlite("x", SqliteSettings::new(file));
        let mut f = FormValues::from_profile(&base);
        f.engine = EngineKind::Postgres;
        f.host = "db".into();
        f.port = "5432".into();
        f.database = "app".into();
        f.user = "me".into();
        let p = f.to_profile(&base).unwrap();
        assert_eq!(p.engine, EngineKind::Postgres);
        assert!(p.sqlite.is_none());
        assert_eq!(p.database, "app");
    }

    #[test]
    fn open_mode_names_round_trip() {
        for m in [
            FileMode::ReadWrite,
            FileMode::ReadOnly,
            FileMode::Create,
            FileMode::Memory,
        ] {
            assert_eq!(open_mode_from_name(open_mode_name(m)), m);
        }
    }

    fn layout(e: EngineKind) -> FormLayout {
        FormLayout::for_capabilities(e.capabilities())
    }

    #[test]
    fn mysql_form_offers_host_port_and_tls_but_no_file_field() {
        for e in [EngineKind::MySql, EngineKind::MariaDb] {
            let l = layout(e);
            assert!(l.server_fields, "{e:?}");
            assert!(!l.file_field, "{e:?}");
        }
        assert!(layout(EngineKind::Sqlite).file_field);
        assert!(!layout(EngineKind::Sqlite).server_fields);
        assert!(layout(EngineKind::Postgres).server_fields);
    }

    #[test]
    fn socket_field_shows_only_when_the_local_socket_capability_is_set() {
        assert!(layout(EngineKind::MySql).socket_field);
        assert!(layout(EngineKind::MariaDb).socket_field);
        for e in [
            EngineKind::Postgres,
            EngineKind::Cockroach,
            EngineKind::Sqlite,
        ] {
            assert!(!layout(e).socket_field, "{e:?}");
        }
    }

    #[test]
    fn my_cnf_password_source_is_listed_for_mysql_and_mariadb() {
        for e in [EngineKind::MySql, EngineKind::MariaDb] {
            let sources = layout(e).auth_sources;
            assert!(sources.contains(&MY_CNF_SOURCE), "{e:?}");
            assert!(
                !sources.contains(&AUTH_SOURCES[3]),
                "{e:?}: .pgpass is PostgreSQL's"
            );
            assert_eq!(sources[0], AUTH_SOURCES[0], "the keychain stays first");
        }
        for e in [EngineKind::Postgres, EngineKind::Cockroach] {
            let sources = layout(e).auth_sources;
            assert!(!sources.contains(&MY_CNF_SOURCE), "{e:?}");
            assert_eq!(
                sources,
                AUTH_SOURCES.to_vec(),
                "{e:?}: the list is unchanged"
            );
        }
    }

    #[test]
    fn the_connection_test_lists_my_cnf_options_it_does_not_use_by_name() {
        assert_eq!(my_cnf_ignored_note(&[]), None);
        let note = my_cnf_ignored_note(&["ssl-ca".into(), "default-character-set".into()])
            .expect("a note");
        assert!(
            note.contains("ssl-ca") && note.contains("default-character-set"),
            "{note}"
        );
        assert!(note.contains("~/.my.cnf"), "{note}");
    }

    #[test]
    fn verify_ca_is_offered_only_where_the_engine_can_do_it() {
        assert!(
            layout(EngineKind::Postgres)
                .tls_modes
                .contains(&TlsMode::VerifyCa)
        );
        assert!(
            !layout(EngineKind::MySql)
                .tls_modes
                .contains(&TlsMode::VerifyCa)
        );
        assert!(
            layout(EngineKind::MySql)
                .tls_modes
                .contains(&TlsMode::VerifyFull)
        );
    }

    #[test]
    fn only_the_postgres_wire_has_set_style_session_options() {
        assert!(layout(EngineKind::Postgres).pg_session_fields);
        assert!(layout(EngineKind::Cockroach).pg_session_fields);
        assert!(!layout(EngineKind::MySql).pg_session_fields);
        assert!(layout(EngineKind::MySql).statement_timeout);
        assert!(!layout(EngineKind::Sqlite).statement_timeout);
    }

    #[test]
    fn a_mysql_profile_survives_the_form_with_its_flavour() {
        let (p, _) = ConnectionProfile::from_url("mariadb://app@db.example.com:3307/shop").unwrap();
        let f = FormValues::from_profile(&p);
        assert_eq!(
            f.engine,
            EngineKind::MySql,
            "MySQL and MariaDB are one choice"
        );
        assert_eq!(
            (f.host.as_str(), f.port.as_str()),
            ("db.example.com", "3307")
        );
        let back = f.to_profile(&p).unwrap();
        assert_eq!(
            back.engine,
            EngineKind::MariaDb,
            "the flavour the profile had is kept"
        );
        assert_eq!((back.port, back.database.as_str()), (3307, "shop"));
        let (mysql, _) = ConnectionProfile::from_url("mysql://app@h/d").unwrap();
        let mut g = FormValues::from_profile(&mysql);
        assert_eq!(g.to_profile(&mysql).unwrap().engine, EngineKind::MySql);
        // A profile that was PostgreSQL and is switched to MySQL becomes MySQL.
        let pg = ConnectionProfile::new("a");
        g = FormValues::from_profile(&pg);
        g.engine = EngineKind::MySql;
        g.port = "3306".into();
        assert_eq!(g.to_profile(&pg).unwrap().engine, EngineKind::MySql);
    }

    #[test]
    fn mysql_never_gets_the_cockroach_flavour_from_a_port() {
        let (p, _) = ConnectionProfile::from_url("mysql://app@h:26257/d").unwrap();
        let f = FormValues::from_profile(&p);
        assert_eq!(f.to_profile(&p).unwrap().expected_flavor, None);
    }

    #[test]
    fn a_socket_path_is_shown_in_the_socket_field_and_saved_as_the_host() {
        let (p, _) = ConnectionProfile::from_url("mysql://app@h/d").unwrap();
        let mut f = FormValues::from_profile(&p);
        assert_eq!(f.socket, "");
        f.socket = " /run/mysqld/mysqld.sock ".into();
        f.route = ROUTES[1].into();
        f.proxy_addr = "127.0.0.1:1080".into();
        let saved = f.to_profile(&p).unwrap();
        assert_eq!(saved.host, "/run/mysqld/mysqld.sock");
        assert_eq!(
            saved.transport,
            saveslot_core::Transport::Direct,
            "a socket is on this computer, so no proxy"
        );
        let again = FormValues::from_profile(&saved);
        assert_eq!(again.socket, "/run/mysqld/mysqld.sock");
        assert_eq!(again.host, "", "the path is not also a host name");
    }

    #[test]
    fn a_socket_is_ignored_for_an_engine_without_the_capability() {
        let base = ConnectionProfile::new("a");
        let mut f = FormValues::from_profile(&base);
        f.socket = "/tmp/x.sock".into();
        assert_eq!(f.to_profile(&base).unwrap().host, "localhost");
    }

    #[test]
    fn a_default_port_follows_the_engine_but_a_typed_port_stays() {
        use EngineKind::{MySql, Postgres};
        assert_eq!(port_after_engine_change(Postgres, MySql, "5432"), "3306");
        assert_eq!(port_after_engine_change(MySql, Postgres, "3306"), "5432");
        assert_eq!(port_after_engine_change(Postgres, MySql, "6000"), "6000");
        assert_eq!(port_after_engine_change(Postgres, MySql, ""), "3306");
        assert_eq!(
            port_after_engine_change(Postgres, EngineKind::Sqlite, "5432"),
            "5432"
        );
    }
    /// A DDL folder as it is loaded from a file.
    fn ddl_profile(dir: &std::path::Path, schema: Option<&str>) -> ConnectionProfile {
        let mut p = ConnectionProfile::ddl_folder(
            "Shop schema",
            EngineKind::Postgres,
            DdlSettings {
                path: dir.to_owned(),
                schema: schema.map(str::to_owned),
                read_first: vec!["types.sql".into(), "tables/".into()],
            },
        );
        p.folder = Some("Work/Shop".into());
        p.color = EnvTag::Dev;
        p
    }

    #[test]
    fn a_ddl_folder_goes_through_the_form_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        // The dialect's own schema is left out, unless the file already spelled it out.
        for schema in [None, Some("public"), Some("shop")] {
            let p = ddl_profile(dir.path(), schema);
            let mut f = FormValues::from_profile(&p);
            let ddl = f.ddl.as_mut().expect("a DDL folder");
            assert_eq!(ddl.schema, schema.unwrap_or("public"));
            assert_eq!(ddl.read_first, "types.sql\ntables/");
            ddl.read_first = "\n types.sql \n\n\ntables/\n".into();
            assert_eq!(f.to_profile(&p).unwrap(), p, "{schema:?}");
        }
        let p = ddl_profile(dir.path(), None);
        let mut f = FormValues::from_profile(&p);
        f.ddl.as_mut().unwrap().schema = " ".into();
        assert_eq!(f.to_profile(&p).unwrap(), p);
        // MySQL has no schema of its own to fall back on.
        f.ddl.as_mut().unwrap().dialect = EngineKind::MySql;
        assert!(f.to_profile(&p).is_err());
    }

    #[test]
    fn an_unnamed_ddl_folder_is_named_after_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("db");
        std::fs::create_dir(&folder).unwrap();
        let base = ConnectionProfile::new("");
        let mut f = FormValues::from_profile(&base);
        // What was typed for a server must not come along.
        f.host = "db.example.com".into();
        f.password = "pw".into();
        f.route = ROUTES[1].into();
        f.ddl = Some(DdlForm {
            path: format!(" {} ", folder.display()),
            dialect: EngineKind::Sqlite,
            schema: "main".into(),
            read_first: String::new(),
        });
        let p = f.to_profile(&base).unwrap();
        assert_eq!(
            (p.id, p.name.as_str(), p.database.as_str()),
            (base.id, "db", "db")
        );
        assert_eq!(p.engine, EngineKind::Sqlite);
        let ddl = p.ddl.as_ref().unwrap();
        assert_eq!((&ddl.path, &ddl.schema), (&folder, &None));
        assert!(p.sqlite.is_none() && p.read_only && p.auth == AuthMethod::None);
        assert_eq!(p.host, ConnectionProfile::new("").host);
        assert!(p.transport.is_default());
    }

    #[test]
    fn renaming_a_ddl_folder_keeps_its_database_name() {
        let dir = tempfile::tempdir().unwrap();
        let p = ddl_profile(dir.path(), None);
        let mut f = FormValues::from_profile(&p);
        f.name = "Shop".into();
        let renamed = f.to_profile(&p).unwrap();
        assert_eq!(
            (renamed.name.as_str(), renamed.database.as_str()),
            ("Shop", "Shop schema")
        );
        // A copy has no database name yet, so it gets its own.
        let mut copy = p.clone();
        copy.database.clear();
        assert_eq!(f.to_profile(&copy).unwrap().database, "Shop");
    }

    /// A new DDL folder typed as `path`.
    fn typed_folder(path: &str) -> Result<ConnectionProfile, String> {
        let base = ConnectionProfile::new("");
        let mut f = FormValues::from_profile(&base);
        f.ddl = Some(DdlForm {
            path: path.into(),
            dialect: EngineKind::Postgres,
            schema: String::new(),
            read_first: String::new(),
        });
        f.to_profile(&base).map_err(|e| e.to_string())
    }

    #[test]
    fn a_leading_tilde_in_a_ddl_folder_is_the_home_folder() {
        let home = std::env::home_dir().expect("a home folder");
        for typed in ["~", " ~/ "] {
            let p = typed_folder(typed).unwrap();
            assert_eq!(p.ddl.unwrap().path, home, "{typed}");
        }
        // Not there, and the refusal shows where it was looked for.
        let why = typed_folder("~/saveslot-no-such-folder").unwrap_err();
        let there = home.join("saveslot-no-such-folder");
        assert!(why.contains(&there.display().to_string()), "{why}");
    }

    #[test]
    fn editing_a_duckdb_connection_keeps_how_it_is_opened() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sales.duckdb");
        std::fs::write(&file, "").unwrap();
        let mut settings = DuckDbSettings::new(&file);
        settings.open_mode = DuckDbOpenMode::ReadOnly;
        for settings in [settings, DuckDbSettings::in_memory()] {
            let p = ConnectionProfile::duckdb("Sales", settings);
            let mut form = FormValues::from_profile(&p);
            assert_eq!(form.to_profile(&p).unwrap(), p);
            // Another engine takes nothing of it along.
            form.engine = EngineKind::Sqlite;
            form.file_path = file.to_string_lossy().into_owned();
            let lite = form.to_profile(&p).unwrap();
            assert!(lite.duckdb.is_none() && lite.sqlite.is_some());
        }
    }

    #[test]
    fn a_duckdb_form_builds_a_file_profile_and_ignores_the_server_fields() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sales.duckdb");
        let base = ConnectionProfile::new("");
        let mut f = FormValues::from_profile(&base);
        f.engine = EngineKind::DuckDb;
        f.file_path = file.to_string_lossy().into_owned();
        f.port = "not a port".into();
        // The file does not exist yet: only the create mode accepts that.
        assert!(f.to_profile(&base).is_err());
        f.open_mode = FileMode::Create;
        let p = f.to_profile(&base).unwrap();
        assert_eq!(p.engine, EngineKind::DuckDb);
        assert_eq!(
            p.name, "sales.duckdb",
            "an unnamed file connection is named after the file"
        );
        assert_eq!(p.auth, AuthMethod::None);
        assert_eq!(p.database, "sales");
        assert_eq!(p.file_path(), Some(file.as_path()));
        assert!(p.sqlite.is_none());
    }

    #[test]
    fn a_duckdb_database_in_memory_has_no_file_and_saves_no_path() {
        let base = ConnectionProfile::new("");
        let mut f = FormValues::from_profile(&base);
        f.engine = EngineKind::DuckDb;
        f.file_path = "/typed/before/choosing.duckdb".into();
        assert!(f.shows_file_path());
        f.open_mode = FileMode::Memory;
        assert!(!f.shows_file_path());
        let p = f.to_profile(&base).unwrap();
        assert_eq!(p.name, "In memory");
        assert_eq!(p.duckdb, Some(DuckDbSettings::in_memory()));
        assert_eq!(p.database, "memory");
        assert_eq!(FormValues::from_profile(&p).open_mode, FileMode::Memory);
    }

    #[test]
    fn the_duckdb_open_modes_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sales.duckdb");
        std::fs::write(&file, "").unwrap();
        let base = ConnectionProfile::new("x");
        let mut f = FormValues::from_profile(&base);
        f.engine = EngineKind::DuckDb;
        f.file_path = file.to_string_lossy().into_owned();
        for (mode, saved) in [
            (FileMode::ReadWrite, DuckDbOpenMode::ReadWrite),
            (FileMode::ReadOnly, DuckDbOpenMode::ReadOnly),
            (FileMode::Create, DuckDbOpenMode::Create),
            (FileMode::Memory, DuckDbOpenMode::Memory),
        ] {
            f.open_mode = mode;
            let p = f.to_profile(&base).unwrap();
            assert_eq!(p.duckdb.as_ref().map(|s| s.open_mode), Some(saved));
            assert_eq!(p.read_only, saved == DuckDbOpenMode::ReadOnly, "{mode:?}");
            assert_eq!(FormValues::from_profile(&p).open_mode, mode);
        }
    }

    #[test]
    fn only_an_engine_with_a_memory_database_offers_in_memory() {
        assert_eq!(layout(EngineKind::DuckDb).open_modes, OPEN_MODES);
        assert_eq!(layout(EngineKind::Sqlite).open_modes, OPEN_MODES[..3]);
        let duck = layout(EngineKind::DuckDb);
        assert!(duck.file_field && !duck.server_fields && !duck.socket_field);
        assert!(!duck.pg_session_fields && !duck.statement_timeout);
    }

    #[test]
    fn recent_files_are_offered_to_the_engine_that_can_open_them() {
        let all = ["/a.duckdb", "/b.DDB", "/c.db", "/d.sqlite", "/e"].map(PathBuf::from);
        let names = |engine| {
            recent_files_for(engine, &all)
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(EngineKind::Sqlite), ["/c.db", "/d.sqlite", "/e"]);
        assert_eq!(names(EngineKind::DuckDb), ["/a.duckdb", "/b.DDB", "/c.db"]);
    }

    #[test]
    fn a_ddl_folder_needs_a_full_path() {
        for typed in [".", "db", "src", "~someone/db"] {
            let why = typed_folder(typed).unwrap_err();
            assert!(why.contains("full path"), "{typed}: {why}");
        }
    }

    #[test]
    fn a_ddl_folder_has_no_server_fields() {
        let l = FormLayout::for_ddl_folder();
        assert!(l.ddl_fields);
        assert!(!l.server_fields && !l.file_field && !l.socket_field);
        assert!(!l.pg_session_fields && !l.statement_timeout);
        assert!(l.auth_sources.is_empty() && l.tls_modes.is_empty());
        for e in EngineKind::ALL {
            assert!(!FormLayout::for_capabilities(e.capabilities()).ddl_fields);
        }
    }

    #[test]
    fn a_ddl_folder_becomes_a_server_or_a_url_without_a_mix() {
        let dir = tempfile::tempdir().unwrap();
        let p = ddl_profile(dir.path(), None);
        let mut f = FormValues::from_profile(&p);
        // The type is switched: nothing of the folder stays in the profile.
        f.ddl = None;
        let server = f.to_profile(&p).unwrap();
        assert!(server.ddl.is_none() && !server.read_only);
        assert_eq!(server.database, "postgres");

        let mut pasted = FormValues::from_profile(&p);
        pasted.apply_url("mysql://app@h/d").unwrap();
        assert_eq!(
            (pasted.ddl.as_ref(), pasted.engine),
            (None, EngineKind::MySql)
        );
        assert_eq!(pasted.name, "Shop schema");
    }
}
