//! TLS settings of another tool, as SaveSlot's. Never weaker than they were.

use std::path::{Path, PathBuf};

use super::Note;
use crate::{ConnectionProfile, EngineKind, TlsMode};

/// What a tool's settings ask for. `mode` is `None` when they say nothing about TLS.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct TlsWanted {
    pub mode: Option<TlsMode>,
    pub ca: Option<PathBuf>,
    pub cert: Option<PathBuf>,
    pub key: Option<PathBuf>,
}

/// The mode the drivers of the tools write as `text`. Off becomes `Prefer`: SaveSlot then uses
/// TLS where the server has it, and connects without it where it does not.
pub(super) fn mode(text: &str) -> Option<TlsMode> {
    Some(
        match text.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "disable" | "disabled" | "allow" | "prefer" | "preferred" => TlsMode::Prefer,
            "require" | "required" | "trust" => TlsMode::Require,
            "verify-ca" => TlsMode::VerifyCa,
            "verify-full" | "verify-identity" => TlsMode::VerifyFull,
            _ => return None,
        },
    )
}

fn strength(mode: Option<TlsMode>) -> Option<usize> {
    mode.and_then(|m| TlsMode::ALL.iter().position(|other| *other == m))
}

fn has_ending(path: &Path, endings: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| endings.iter().any(|other| e.eq_ignore_ascii_case(other)))
}

impl TlsWanted {
    /// Two places say something about one connection: the stricter mode, and any file named.
    pub fn stricter(self, other: Self) -> Self {
        let mode = if strength(self.mode) >= strength(other.mode) {
            self.mode
        } else {
            other.mode
        };
        Self {
            mode,
            ca: self.ca.or(other.ca),
            cert: self.cert.or(other.cert),
            key: self.key.or(other.key),
        }
    }

    pub fn apply(self, p: &mut ConnectionProfile, notes: &mut Vec<Note>) {
        p.tls.mode = self.mode.unwrap_or(TlsMode::Prefer);
        if p.tls.mode == TlsMode::VerifyCa && p.engine != EngineKind::Postgres {
            // The MySQL driver cannot check the authority without the name.
            p.tls.mode = TlsMode::VerifyFull;
            notes.push(Note::TlsVerifiesHostToo);
        }
        p.tls.ca_path = self.ca;
        if let Some(ca) = &p.tls.ca_path
            && has_ending(ca, &["jks", "p12", "pfx"])
        {
            p.tls.ca_path = None;
            notes.push(Note::CertificatesNotFiles);
        }
        // A profile with only one of the two is refused when it is saved.
        match (self.cert, self.key) {
            (Some(_), Some(key)) if has_ending(&key, &["pk8", "der", "p12", "pfx"]) => {
                notes.push(Note::ClientKeyFormat);
            }
            (Some(cert), Some(key)) => {
                p.tls.client_cert = Some(cert);
                p.tls.client_key = Some(key);
            }
            (None, None) => {}
            _ => notes.push(Note::CertificateWithoutKey),
        }
    }
}
