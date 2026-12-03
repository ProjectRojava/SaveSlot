//! Plain-data model of the connection form (no GPUI): conversion to/from profiles and URL paste.

use std::path::PathBuf;

use saveslot_core::{
    AuthMethod, ConnectionProfile, CoreError, DEFAULT_CRDB_PORT, DEFAULT_PG_PORT, EnvTag, TlsMode,
};

pub const COLOR_CHOICES: [&str; 4] = ["none", "dev", "staging", "prod"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormValues {
    pub name: String,
    pub host: String,
    pub port: String,
    pub database: String,
    pub user: String,
    pub password: String,
    pub save_password: bool,
    pub read_only: bool,
    pub color: EnvTag,
    pub tls_mode: TlsMode,
    pub ca_path: String,
    pub client_cert: String,
    pub client_key: String,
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
            name: p.name.clone(),
            host: p.host.clone(),
            port: p.port.to_string(),
            database: p.database.clone(),
            user: p.user.clone(),
            password: String::new(),
            save_password: true,
            read_only: p.read_only,
            color: p.color,
            tls_mode: p.tls.mode,
            ca_path: s(&p.tls.ca_path),
            client_cert: s(&p.tls.client_cert),
            client_key: s(&p.tls.client_key),
        }
    }

    /// Apply a pasted `postgres://` URL. The password moves into the password field.
    pub fn apply_url(&mut self, url: &str) -> Result<(), CoreError> {
        let (p, pw) = ConnectionProfile::from_url(url)?;
        let keep_name = std::mem::take(&mut self.name);
        let keep_save = self.save_password;
        let keep_ro = self.read_only;
        let keep_color = self.color;
        *self = Self::from_profile(&p);
        self.name = if keep_name.trim().is_empty() {
            p.host.clone()
        } else {
            keep_name
        };
        self.save_password = keep_save;
        self.read_only = keep_ro;
        self.color = keep_color;
        self.password = pw.unwrap_or_default();
        Ok(())
    }

    /// Build a profile, starting from `base` (keeps id, options, timeout, ...).
    pub fn to_profile(&self, base: &ConnectionProfile) -> Result<ConnectionProfile, CoreError> {
        let port: u16 =
            self.port.trim().parse().map_err(|_| {
                CoreError::Invalid("port must be a number between 1 and 65535".into())
            })?;
        let opt = |s: &str| (!s.trim().is_empty()).then(|| PathBuf::from(s.trim()));
        let mut p = base.clone();
        p.name = self.name.trim().to_owned();
        p.host = self.host.trim().to_owned();
        p.port = port;
        p.database = self.database.trim().to_owned();
        p.user = self.user.trim().to_owned();
        p.read_only = self.read_only;
        p.color = self.color;
        p.tls.mode = self.tls_mode;
        p.tls.ca_path = opt(&self.ca_path);
        p.tls.client_cert = opt(&self.client_cert);
        p.tls.client_key = opt(&self.client_key);
        p.auth = if p.tls.client_cert.is_some() && self.password.is_empty() {
            AuthMethod::Cert
        } else if self.password.is_empty() && !self.save_password {
            AuthMethod::None
        } else {
            AuthMethod::Password
        };
        if p.port == DEFAULT_CRDB_PORT && p.expected_flavor.is_none() {
            p.expected_flavor = Some(saveslot_core::ServerFlavor::Cockroach);
        }
        p.validate()?;
        Ok(p)
    }
}

/// Port hint text for the port field.
pub fn port_hint() -> String {
    format!("{DEFAULT_PG_PORT} (PostgreSQL) / {DEFAULT_CRDB_PORT} (CockroachDB)")
}

pub fn color_index(c: EnvTag) -> usize {
    match c {
        EnvTag::None | EnvTag::Custom(_) => 0,
        EnvTag::Dev => 1,
        EnvTag::Staging => 2,
        EnvTag::Prod => 3,
    }
}

pub fn color_from_name(n: &str) -> EnvTag {
    match n {
        "dev" => EnvTag::Dev,
        "staging" => EnvTag::Staging,
        "prod" => EnvTag::Prod,
        _ => EnvTag::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn empty_name_defaults_to_the_host() {
        let mut f = FormValues::blank();
        f.apply_url("postgres://u@db.example.com/x").unwrap();
        assert_eq!(f.name, "db.example.com");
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
    fn password_never_lands_in_the_profile() {
        let base = ConnectionProfile::new("a");
        let mut f = FormValues::from_profile(&base);
        f.password = "TopSecret".into();
        let p = f.to_profile(&base).unwrap();
        assert!(!format!("{p:?}").contains("TopSecret"));
    }
}
