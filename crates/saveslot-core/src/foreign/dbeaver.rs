//! DBeaver's `data-sources.json`. User names and passwords are in another file, encrypted
//! together, which SaveSlot never opens; only older and shared projects have the user in this one.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::Value;

use super::{Address, Caution, Found, Note, Refusal, State, Target, TlsWanted, Unreadable};
use super::{jdbc, shown, tls};
use crate::{EngineKind, EnvTag, TlsMode, Transport};

/// The connections in the text of a `data-sources.json`, in the order of their names.
pub fn read_dbeaver(text: &str) -> Result<Vec<Found>, Unreadable> {
    if !text.trim_start().starts_with('{') {
        return Err(Unreadable::Encrypted);
    }
    let file: Value = serde_json::from_str(text).map_err(|_| Unreadable::Damaged)?;
    let connections = file
        .get("connections")
        .and_then(Value::as_object)
        .ok_or(Unreadable::NotRecognised)?;
    let mut found: Vec<Found> = connections
        .values()
        .map(|c| connection(c, &file["network-profiles"]))
        .collect();
    found.sort_by_key(|f| f.profile.name.to_lowercase());
    Ok(found)
}

fn text<'a>(of: &'a Value, key: &str) -> &'a str {
    of[key].as_str().unwrap_or_default()
}

/// A switch, which handlers keep as text.
fn is_on(value: &Value) -> bool {
    value.as_bool() == Some(true) || value.as_str().is_some_and(|s| s == "true")
}

fn engine(driver: &str) -> Option<Target> {
    Some(Target::of(match driver {
        "postgres-jdbc" | "postgres-timescale-jdbc" => EngineKind::Postgres,
        "postgres-cockroach-jdbc" => EngineKind::Cockroach,
        "mysql5" | "mysql8" => EngineKind::MySql,
        "mariaDB" => EngineKind::MariaDb,
        "sqlite_jdbc" => EngineKind::Sqlite,
        _ => return None,
    }))
}

fn connection(entry: &Value, profiles: &Value) -> Found {
    let (name, driver) = (text(entry, "name"), text(entry, "driver"));
    let configuration = &entry["configuration"];
    let port = match &configuration["port"] {
        Value::Number(n) => n.to_string(),
        other => other.as_str().unwrap_or_default().trim().to_owned(),
    };
    let (host, database) = (text(configuration, "host"), text(configuration, "database"));
    let refused = |why| Found::refused(name, shown(host, &port, database), why);
    let Some(target) = engine(driver) else {
        return refused(Refusal::Engine(driver.to_owned()));
    };
    let address = match address(configuration, target, &port) {
        Ok(address) => address,
        Err(why) => return refused(why),
    };
    let profile = text(configuration, "config-profile");
    let shared = match profiles.get(profile) {
        Some(profile) => &profile["handlers"],
        None if profile.is_empty() => &Value::Null,
        None => return refused(Refusal::MissingProfile),
    };
    let network = match network([&configuration["handlers"], shared]) {
        Ok(network) => network,
        Err(why) => return refused(why),
    };

    let mut found = Found::new(
        name,
        target,
        Address {
            tls: address.tls.stricter(network.tls),
            ..address
        },
    );
    found.notes.extend(network.notes);
    if target.engine.is_networked() {
        if let Some(why) = network.tunnel {
            found.state = State::Unticked(why);
        }
        found.profile.transport = network.proxy;
    }
    found.profile.color = tag(configuration);
    found.put_in(text(entry, "folder"));
    if is_on(&entry["read-only"]) {
        found.make_read_only();
    }
    left_behind(configuration, &mut found.notes);
    found
}

/// What the driver gets beside the URL.
fn driver_properties(configuration: &Value) -> Vec<(String, String)> {
    let text = |value: &Value| match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let properties = configuration["properties"].as_object();
    properties
        .into_iter()
        .flatten()
        .filter(|(_, value)| !value.is_null())
        .map(|(name, value)| (name.clone(), text(value)))
        .collect()
}

fn address(configuration: &Value, target: Target, port: &str) -> Result<Address, Refusal> {
    let url = text(configuration, "url");
    let (host, database) = (text(configuration, "host"), text(configuration, "database"));
    let user = Some(text(configuration, "user").to_owned()).filter(|u| !u.is_empty());
    let by_url = text(configuration, "configurationType") == "URL";
    let file = target.engine == EngineKind::Sqlite;
    let has_parts = if file {
        !database.is_empty()
    } else {
        !host.is_empty()
    };
    if by_url || !has_parts {
        let address = jdbc::parse(url, target.engine, driver_properties(configuration))?;
        return Ok(Address {
            user: user.or(address.user),
            ..address
        });
    }
    if file {
        if database.contains("${") {
            return Err(Refusal::Variable);
        }
        return Ok(Address {
            file: Some(database.into()),
            ..Address::default()
        });
    }
    // DBeaver puts the database into the URL as it is, so there can be parameters after it.
    let (database, query) = database.split_once('?').unwrap_or((database, ""));
    let mut address = Address {
        host: host.to_owned(),
        port: match port {
            "" => None,
            port => match port.parse() {
                Ok(0) | Err(_) => return Err(Refusal::BadPort),
                Ok(port) => Some(port),
            },
        },
        database: database.to_owned(),
        user,
        ..Address::default()
    };
    address.check()?;
    let properties = driver_properties(configuration);
    jdbc::parameters(query, properties, target.engine, &mut address)?;
    Ok(address)
}

/// What the network handlers of a connection come to.
#[derive(Default)]
struct Network {
    tls: TlsWanted,
    proxy: Transport,
    tunnel: Option<Caution>,
    notes: Vec<Note>,
}

/// `sources` are the handlers of the connection and those of its network profile. As in DBeaver, one
/// that is on in the profile takes the place of the connection's own, and the others stay.
fn network(sources: [&Value; 2]) -> Result<Network, Refusal> {
    let mut out = Network::default();
    let enabled: BTreeMap<&String, &Value> = sources
        .into_iter()
        .filter_map(Value::as_object)
        .flatten()
        .filter(|(_, h)| is_on(&h["enabled"]))
        .collect();
    for (id, handler) in enabled {
        let properties = &handler["properties"];
        match id.as_str() {
            "postgre_ssl" => {
                let mode = match text(properties, "sslMode") {
                    // The driver's own choice when TLS is on.
                    "" => TlsMode::VerifyFull,
                    mode => tls::mode(mode).ok_or(Refusal::UnknownTlsMode)?,
                };
                certificates(mode, properties, &mut out);
            }
            "mysql_ssl" => {
                let mode = if is_on(&properties["ssl.verify.server"]) {
                    TlsMode::VerifyFull
                } else {
                    TlsMode::Require
                };
                certificates(mode, properties, &mut out);
            }
            "socks_proxy" => {
                let port = match &properties["socks-port"] {
                    Value::Number(n) => n.to_string(),
                    other => other.as_str().unwrap_or("1080").to_owned(),
                };
                match (text(properties, "socks-host"), port.parse()) {
                    (host, Ok(port)) if !host.is_empty() && port != 0 => {
                        out.proxy = Transport::Socks5 {
                            host: host.to_owned(),
                            port,
                            user: None,
                        };
                        out.notes.push(Note::ProxyUser);
                    }
                    // Without its proxy the connection would go another way than it did.
                    _ => out.tunnel = out.tunnel.or(Some(Caution::OtherTunnel)),
                }
            }
            "ssh_tunnel" => out.tunnel = Some(Caution::SshTunnel),
            _ => out.tunnel = out.tunnel.or(Some(Caution::OtherTunnel)),
        }
    }
    Ok(out)
}

fn certificates(mode: TlsMode, properties: &Value, out: &mut Network) {
    // The second is the name older versions wrote.
    let file = |key: &str, older: &str| {
        [key, older]
            .map(|key| text(properties, key))
            .into_iter()
            .find(|p| !p.is_empty())
            .map(PathBuf::from)
    };
    out.tls = TlsWanted {
        mode: Some(mode),
        ca: file("ssl.ca.cert", "rootCert"),
        cert: file("ssl.client.cert", "clientCert"),
        key: file("ssl.client.key", "clientKey"),
    };
    let elsewhere = [
        "ssl.keystore",
        "ssl.ca.cert.value",
        "ssl.client.cert.value",
        "ssl.client.key.value",
    ];
    if elsewhere
        .iter()
        .any(|key| !text(properties, key).is_empty())
    {
        out.notes.push(Note::CertificatesNotFiles);
    }
}

fn tag(configuration: &Value) -> EnvTag {
    match text(configuration, "type") {
        "prod" => return EnvTag::Prod,
        "test" => return EnvTag::Staging,
        // `dev` is what every connection has at first, so it says nothing.
        _ => {}
    }
    let parts: Result<Vec<u8>, _> = text(configuration, "color")
        .split(',')
        .map(|part| part.trim().parse())
        .collect();
    match parts.as_deref() {
        Ok([r, g, b]) => EnvTag::Custom([*r, *g, *b]),
        _ => EnvTag::None,
    }
}

/// Names what is never carried over.
fn left_behind(configuration: &Value, notes: &mut Vec<Note>) {
    if configuration["bootstrap"]["query"]
        .as_array()
        .is_some_and(|q| !q.is_empty())
    {
        notes.push(Note::StartupSql);
    }
    if configuration["events"]
        .as_object()
        .is_some_and(|events| events.values().any(|e| is_on(&e["enabled"])))
    {
        notes.push(Note::ShellCommands);
    }
    if !matches!(text(configuration, "auth-model"), "" | "native") {
        notes.push(Note::SignInMethod);
    }
}

#[cfg(test)]
#[path = "dbeaver_tests.rs"]
mod tests;
