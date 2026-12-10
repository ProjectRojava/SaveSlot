//! Plain-data model of the connection form (no GPUI): conversion to/from profiles and URL paste.

use std::path::PathBuf;

use saveslot_core::{
    AuthMethod, AuthSource, ConnectionProfile, CoreError, DEFAULT_CRDB_PORT, EngineKind, EnvTag,
    SqliteOpenMode, SqliteSettings, TlsMode, is_local_host,
};

/// How a SQLite file is opened, in the order the form lists them.
pub const OPEN_MODES: [&str; 3] = ["Read and write", "Read only", "Create the file if missing"];

pub fn open_mode_name(m: SqliteOpenMode) -> &'static str {
    match m {
        SqliteOpenMode::ReadWrite => OPEN_MODES[0],
        SqliteOpenMode::ReadOnly => OPEN_MODES[1],
        SqliteOpenMode::Create => OPEN_MODES[2],
    }
}

pub fn open_mode_from_name(name: &str) -> SqliteOpenMode {
    match OPEN_MODES.iter().position(|n| *n == name) {
        Some(1) => SqliteOpenMode::ReadOnly,
        Some(2) => SqliteOpenMode::Create,
        _ => SqliteOpenMode::ReadWrite,
    }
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

pub fn auth_source_name(s: &AuthSource) -> &'static str {
    match s {
        AuthSource::Keychain => AUTH_SOURCES[0],
        AuthSource::AskEveryTime => AUTH_SOURCES[1],
        AuthSource::RememberUntilRestart => AUTH_SOURCES[2],
        AuthSource::PgPass => AUTH_SOURCES[3],
        AuthSource::EnvVar { .. } => AUTH_SOURCES[4],
        AuthSource::Command { .. } => AUTH_SOURCES[5],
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormValues {
    /// Postgres stands for both wire engines (CockroachDB is detected on connect).
    pub engine: EngineKind,
    /// SQLite: the database file and how to open it.
    pub file_path: String,
    pub open_mode: SqliteOpenMode,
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
        let s = |o: &Option<PathBuf>| {
            o.as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        Self {
            engine: if p.engine.is_networked() {
                EngineKind::Postgres
            } else {
                p.engine
            },
            file_path: p
                .sqlite
                .as_ref()
                .map(|s| s.path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            open_mode: p.sqlite.as_ref().map(|s| s.open_mode).unwrap_or_default(),
            name: p.name.clone(),
            folder: p.folder.clone().unwrap_or_default(),
            host: p.host.clone(),
            port: p.port.to_string(),
            database: p.database.clone(),
            user: p.user.clone(),
            password: String::new(),
            auth_source: auth_source_name(&p.auth_source).to_owned(),
            auth_detail: auth_source_detail(&p.auth_source),
            save_password: true,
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
        self.password = pw.unwrap_or_default();
        Ok(())
    }

    /// Build a profile, starting from `base` (keeps id, options, timeout, ...).
    pub fn to_profile(&self, base: &ConnectionProfile) -> Result<ConnectionProfile, CoreError> {
        if !self.engine.is_networked() {
            return self.to_file_profile(base);
        }
        let port: u16 =
            self.port.trim().parse().map_err(|_| {
                CoreError::Invalid("port must be a number between 1 and 65535".into())
            })?;
        let opt = |s: &str| (!s.trim().is_empty()).then(|| PathBuf::from(s.trim()));
        let mut p = base.clone();
        p.host = self.host.trim().to_owned();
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
        p.transport = if self.route == ROUTES[0] {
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
        } else if self.password.is_empty() && !self.save_password {
            AuthMethod::None
        } else {
            AuthMethod::Password
        };
        if p.port == DEFAULT_CRDB_PORT && p.expected_flavor.is_none() {
            p.expected_flavor = Some(saveslot_core::ServerFlavor::Cockroach);
        }
        p.engine = EngineKind::Postgres;
        p.sqlite = None;
        p.validate()?;
        Ok(p)
    }

    /// A SQLite profile: the file, open mode and the fields that still apply (name, folder,
    /// colour, read-only, startup script). Server, TLS, route and password fields are ignored.
    fn to_file_profile(&self, base: &ConnectionProfile) -> Result<ConnectionProfile, CoreError> {
        let path = PathBuf::from(self.file_path.trim());
        let mut settings = base
            .sqlite
            .clone()
            .unwrap_or_else(|| SqliteSettings::new(PathBuf::new()));
        settings.path = path.clone();
        settings.open_mode = self.open_mode;
        let mut p = base.clone();
        p.name = match self.name.trim() {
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
        p.sqlite = Some(settings);
        p.database = "main".into();
        p.auth = AuthMethod::None;
        p.read_only = self.read_only || self.open_mode == SqliteOpenMode::ReadOnly;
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
        f.open_mode = SqliteOpenMode::Create;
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
        assert_eq!(back.open_mode, SqliteOpenMode::Create);
        assert_eq!(back.file_path, f.file_path);

        f.read_only = true;
        assert!(
            f.to_profile(&base).is_err(),
            "read-only cannot create the file"
        );
        std::fs::write(&file, b"").unwrap();
        f.open_mode = SqliteOpenMode::ReadOnly;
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
            SqliteOpenMode::ReadWrite,
            SqliteOpenMode::ReadOnly,
            SqliteOpenMode::Create,
        ] {
            assert_eq!(open_mode_from_name(open_mode_name(m)), m);
        }
    }
}
