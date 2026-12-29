//! The parts of a connection that run SQL, start a program, read a secret or sign for the user. A
//! file somebody else may have written does not decide them: a workspace leaves them out (ADR-085),
//! and an import asks about each (ADR-105).

use crate::external_tool::command_line;
use crate::{AuthSource, ConnectionProfile};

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

/// A character that is not seen, or that changes how the ones beside it are seen: line ends,
/// control characters, spaces that are none, and marks that turn the direction of the text.
pub(crate) fn is_hidden(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(c,
            '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}

/// `text` on one line, with the characters that would not be seen written out: `\n`, `\u{202e}`.
pub fn with_hidden_shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if is_hidden(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// The same for a script, which keeps its lines and tabs.
fn script_with_hidden_shown(text: &str) -> String {
    let lines = text.split_inclusive('\n').map(|line| {
        let end = line.trim_end_matches('\n').trim_end_matches('\r').len();
        let (line, end) = line.split_at(end);
        let parts: Vec<String> = line.split('\t').map(with_hidden_shown).collect();
        parts.join("\t") + end
    });
    lines.collect()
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

    /// The part as it is in `p`, whole and with nothing hidden: the user decides by it.
    pub fn shown(self, p: &ConnectionProfile) -> String {
        match self {
            Self::StartupScript => script_with_hidden_shown(&p.session.startup_script),
            Self::SessionSets => p
                .session
                .extra_sets
                .iter()
                .map(|s| with_hidden_shown(&format!("{} = {}", s.key, s.value)))
                .collect::<Vec<_>>()
                .join("\n"),
            Self::PasswordSource => match &p.auth_source {
                AuthSource::Command { program, args } => command_line(program, args),
                AuthSource::EnvVar { name } => with_hidden_shown(name),
                other => other.label().to_string(),
            },
            Self::ClientCertificate => [&p.tls.client_cert, &p.tls.client_key]
                .into_iter()
                .flatten()
                .map(|path| with_hidden_shown(&path.display().to_string()))
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Options => p
                .options
                .iter()
                .filter(|(k, v)| !is_routing(k, v))
                .map(|(k, v)| with_hidden_shown(&format!("{k} = {v}")))
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }
}
