//! JDBC URLs, which DBeaver and DataGrip keep addresses in.

use std::path::PathBuf;

use percent_encoding::percent_decode_str;
use url::Url;

use super::{Address, Caution, Note, Refusal, TlsWanted, tls};
use crate::profile::is_secret_key;
use crate::{EngineKind, TlsMode};

/// Reads the URL of a connection to `engine`, and the `properties` its driver gets beside it. A
/// refusal never says what the URL is.
pub(super) fn parse(
    url: &str,
    engine: EngineKind,
    properties: Vec<(String, String)>,
) -> Result<Address, Refusal> {
    let url = url.trim();
    let rest = url.strip_prefix("jdbc:").ok_or(Refusal::NoAddress)?;
    let (address, query) = rest.split_once('?').unwrap_or((rest, ""));
    if address.contains("${") {
        return Err(Refusal::Variable);
    }
    if engine == EngineKind::Sqlite {
        let file = address.strip_prefix("sqlite:").unwrap_or_default();
        if file.is_empty() || file.starts_with(':') {
            return Err(Refusal::NoAddress);
        }
        return Ok(Address {
            file: Some(file.into()),
            ..Address::default()
        });
    }
    let (scheme, server) = address.split_once("://").ok_or(Refusal::NoAddress)?;
    let known = match engine {
        EngineKind::MySql | EngineKind::MariaDb => matches!(scheme, "mysql" | "mariadb"),
        _ => scheme == "postgresql",
    };
    if !known {
        return Err(Refusal::NoAddress);
    }
    let (authority, database) = server.split_once('/').unwrap_or((server, ""));
    // A password with `/`, `?` or `#` in it that was not escaped ends the authority too early.
    // Its pieces are then in the database or the parameters, and the `@` with them.
    if server.contains('#') || database.contains(['@', '&', ';', '=']) {
        return Err(Refusal::NoAddress);
    }
    // Looked for before the URL is parsed, which would take `a,b` for one name. A password in
    // front of the `@` may have a comma.
    if authority
        .rsplit('@')
        .next()
        .is_some_and(|h| h.contains(','))
    {
        return Err(Refusal::SeveralHosts);
    }
    let parsed = Url::parse(&format!("{scheme}://{server}")).map_err(|e| match e {
        url::ParseError::InvalidPort => Refusal::BadPort,
        _ => Refusal::NoAddress,
    })?;
    if parsed.port() == Some(0) {
        return Err(Refusal::BadPort);
    }
    let decoded = |s: &str| percent_decode_str(s).decode_utf8_lossy().into_owned();
    let host = decoded(parsed.host_str().unwrap_or_default());
    let host = host.trim_matches(['[', ']']);
    let mut parts = Address {
        host: if host.is_empty() { "localhost" } else { host }.to_owned(),
        port: parsed.port(),
        database: decoded(parsed.path().trim_start_matches('/')),
        user: Some(decoded(parsed.username())).filter(|u| !u.is_empty()),
        ..Address::default()
    };
    parts.check()?;
    parameters(query, properties, engine, &mut parts)?;
    Ok(parts)
}

/// A setting of a driver.
struct Parameter {
    name: String,
    value: String,
    /// Whether the name is surely one, and not a piece of a password.
    sure: bool,
}

fn is_secret(name: &str) -> bool {
    is_secret_key(name) || name.contains("pass") || name.contains("pwd")
}

/// The parameters in `query`. An `@` is refused where no value has one: the query is then the rest
/// of a password, with the host after it.
fn split(query: &str) -> Result<Vec<Parameter>, Refusal> {
    let decoded = |s: &str| {
        let s = s.replace('+', " ");
        percent_decode_str(&s).decode_utf8_lossy().into_owned()
    };
    let mut all = Vec::new();
    let mut after_secret = false;
    for part in query.split('&').filter(|p| !p.is_empty()) {
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        let name = decoded(name);
        let key = name.to_ascii_lowercase();
        let may_have_at = is_secret(&key)
            || matches!(
                key.as_str(),
                "user" | "sslrootcert" | "serversslcert" | "sslcert" | "sslkey"
            );
        if part.contains('@') && !may_have_at {
            return Err(Refusal::NoAddress);
        }
        let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
        all.push(Parameter {
            sure: part.contains('=') && !after_secret && name.chars().all(is_name),
            name,
            value: decoded(value),
        });
        // `password=ab&cd=ef` may be one password.
        after_secret |= is_secret(&key);
    }
    Ok(all)
}

/// Takes over what SaveSlot has for the parameters of a driver, and notes the names of the rest.
/// `query` and `properties` are judged together, as the driver does.
pub(super) fn parameters(
    query: &str,
    properties: Vec<(String, String)>,
    engine: EngineKind,
    parts: &mut Address,
) -> Result<(), Refusal> {
    let mut all = split(query)?;
    all.extend(properties.into_iter().map(|(name, value)| Parameter {
        name,
        value,
        sure: true,
    }));
    let (mut left_out, mut others) = (Vec::new(), false);
    let (mut switched_on, mut required, mut checked, mut trusted) = (None, false, false, None);
    for Parameter { name, value, sure } in all {
        let file = || Some(PathBuf::from(&value)).filter(|p| !p.as_os_str().is_empty());
        // As the drivers do for a switch without a value.
        let on = value.is_empty() || value.eq_ignore_ascii_case("true");
        let key = name.to_ascii_lowercase();
        // Given twice, the stricter one counts, and the first file.
        match key.as_str() {
            "" => {}
            "user" => {
                let user = Some(value.clone()).filter(|u| !u.is_empty());
                parts.user = parts.user.take().or(user);
            }
            "sslmode" => {
                let mode = Some(tls::mode(&value).ok_or(Refusal::UnknownTlsMode)?);
                let wanted = TlsWanted {
                    mode,
                    ..TlsWanted::default()
                };
                parts.tls = std::mem::take(&mut parts.tls).stricter(wanted);
            }
            "ssl" | "usessl" => switched_on = Some(on || switched_on == Some(true)),
            "requiressl" => required |= on,
            "verifyservercertificate" => checked |= on,
            "trustservercertificate" => trusted = Some(on && trusted != Some(false)),
            "sslrootcert" | "serversslcert" => parts.tls.ca = parts.tls.ca.take().or_else(file),
            "sslcert" => parts.tls.cert = parts.tls.cert.take().or_else(file),
            "sslkey" => parts.tls.key = parts.tls.key.take().or_else(file),
            // Dropped without a word: SaveSlot asks for the password.
            other if is_secret(other) => {}
            other => {
                if LEADS_ELSEWHERE.contains(&other) {
                    parts.caution = Some(Caution::OtherTunnel);
                }
                if !sure {
                    others = true;
                } else if !left_out.contains(&name) {
                    left_out.push(name);
                }
            }
        }
    }
    // MySQL's driver uses TLS unless told not to, and checks the certificate only when told to.
    // The others are the other way round.
    let mysql = engine == EngineKind::MySql;
    let checks = if mysql {
        checked
    } else {
        trusted != Some(true)
    };
    let on = switched_on == Some(true) || required || (mysql && checked && switched_on.is_none());
    // The older switches count only where the mode is not given.
    if parts.tls.mode.is_none() && on {
        parts.tls.mode = Some(if checks {
            TlsMode::VerifyFull
        } else {
            TlsMode::Require
        });
    }
    if !left_out.is_empty() {
        parts.notes.push(Note::Parameters(left_out));
    }
    if others {
        parts.notes.push(Note::OtherParameters);
    }
    Ok(())
}

/// Parameters with which a driver does not connect to the host of the URL, in lower case. Without
/// them the same address may be another database.
const LEADS_ELSEWHERE: [&str; 9] = [
    "cloudsqlinstance",
    "dnssrv",
    "localsocket",
    "namedpipepath",
    "pipe",
    "service",
    "socketfactory",
    "socksproxyhost",
    "unixsocketpath",
];
