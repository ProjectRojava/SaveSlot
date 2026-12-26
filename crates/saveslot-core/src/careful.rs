//! The parts of a connection that run SQL, start a program, read a secret or sign for the user. A
//! file somebody else may have written does not decide them: a workspace leaves them out (ADR-085),
//! and an import asks about each (ADR-105).

use crate::external_tool::command_line;
use crate::{AuthSource, ConnectionProfile, format_extra_sets};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CarefulPart {
    StartupScript,
    SessionSets,
    PasswordSource,
    /// It signs for whoever the file says to connect to.
    ClientCertificate,
    /// The server's `options` parameter can SET anything; only CockroachDB's routing is harmless.
    Options,
}

fn is_routing(key: &str, value: &str) -> bool {
    key == "options"
        && value
            .split_whitespace()
            .all(|t| t.starts_with("--cluster="))
}

impl CarefulPart {
    pub const ALL: [Self; 5] = [
        Self::StartupScript,
        Self::SessionSets,
        Self::PasswordSource,
        Self::ClientCertificate,
        Self::Options,
    ];

    pub fn is_in(self, p: &ConnectionProfile) -> bool {
        match self {
            Self::StartupScript => !p.session.startup_script.is_empty(),
            Self::SessionSets => !p.session.extra_sets.is_empty(),
            Self::PasswordSource => p.auth_source.is_external(),
            Self::ClientCertificate => p.tls.client_cert.is_some() || p.tls.client_key.is_some(),
            Self::Options => p.options.iter().any(|(k, v)| !is_routing(k, v)),
        }
    }

    /// Puts what SaveSlot has by itself in its place.
    pub fn take_out(self, p: &mut ConnectionProfile) {
        match self {
            Self::StartupScript => p.session.startup_script.clear(),
            Self::SessionSets => p.session.extra_sets.clear(),
            Self::PasswordSource => p.auth_source = AuthSource::Keychain,
            Self::ClientCertificate => {
                p.tls.client_cert = None;
                p.tls.client_key = None;
            }
            Self::Options => p.options.retain(|k, v| is_routing(k, v)),
        }
    }

    /// The part as it is in `p`, whole: the user decides by it.
    pub fn shown(self, p: &ConnectionProfile) -> String {
        match self {
            Self::StartupScript => p.session.startup_script.clone(),
            Self::SessionSets => format_extra_sets(&p.session.extra_sets),
            Self::PasswordSource => match &p.auth_source {
                AuthSource::Command { program, args } => command_line(program, args),
                AuthSource::EnvVar { name } => name.clone(),
                other => other.label().to_string(),
            },
            Self::ClientCertificate => [&p.tls.client_cert, &p.tls.client_key]
                .into_iter()
                .flatten()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Options => p
                .options
                .iter()
                .filter(|(k, v)| !is_routing(k, v))
                .map(|(k, v)| format!("{k} = {v}"))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}
