//! DataGrip's `dataSources.xml`, and `dataSources.local.xml` next to it, which has the user name
//! and the TLS and SSH settings. Passwords are in DataGrip's own password store, not in either.

use std::path::PathBuf;

use roxmltree::{Document, Node};

use super::{Address, Caution, Found, Refusal, State, Target, TlsWanted, Unreadable};
use super::{jdbc, tls};
use crate::{EngineKind, TlsMode};

/// What the variables in paths stand for.
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub home: PathBuf,
    /// The folder of the project the file belongs to.
    pub project: Option<PathBuf>,
}

/// The data sources in `main`, in the order of the file. Without `local`, or when it cannot be
/// read, user names and the TLS and SSH settings are missing, so they are not ticked.
pub fn read_datagrip(
    main: &str,
    local: Option<&str>,
    places: &Places,
) -> Result<Vec<Found>, Unreadable> {
    let main = parse(main).ok_or(Unreadable::Damaged)?;
    let local = local.and_then(parse);
    let mut found = Vec::new();
    for source in sources(&main) {
        let own = local.as_ref().and_then(|local| {
            let uuid = source.attribute("uuid")?;
            sources(local).find(|s| s.attribute("uuid") == Some(uuid))
        });
        found.push(data_source(source, own, places));
    }
    if found.is_empty() {
        return Err(Unreadable::NotRecognised);
    }
    Ok(found)
}

/// `None` also for a file with a document type, which could pull in other files.
fn parse(text: &str) -> Option<Document<'_>> {
    Document::parse(text.trim_start_matches('\u{feff}')).ok()
}

fn sources<'a>(document: &'a Document<'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    document
        .descendants()
        .filter(|n| n.has_tag_name("data-source"))
}

fn child<'a>(of: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    of.children().find(|n| n.has_tag_name(name))
}

/// The text of the element `name`, when there is any.
fn text<'a>(of: Node<'a, 'a>, name: &str) -> Option<&'a str> {
    let text = child(of, name)?.text()?.trim();
    (!text.is_empty()).then_some(text)
}

fn is_on(of: Node<'_, '_>, name: &str) -> bool {
    text(of, name) == Some("true")
}

fn engine(driver: &str) -> Option<Target> {
    Some(Target::of(match driver {
        "postgresql" => EngineKind::Postgres,
        "cockroach" => EngineKind::Cockroach,
        "mysql" | "mysql.8" => EngineKind::MySql,
        "mariadb" => EngineKind::MariaDb,
        "sqlite.xerial" => EngineKind::Sqlite,
        _ => return None,
    }))
}

fn data_source(source: Node<'_, '_>, own: Option<Node<'_, '_>>, places: &Places) -> Found {
    let name = source.attribute("name").unwrap_or_default();
    // The address of a refused one is not shown: it is known only as a URL, which may have a
    // password in it.
    let refused = |why| Found::refused(name, String::new(), why);
    let driver = text(source, "driver-ref")
        .or_else(|| child(source, "driver-ref")?.attribute("ref"))
        .unwrap_or_default();
    let Some(target) = engine(driver) else {
        return refused(Refusal::Engine(driver.to_owned()));
    };
    let address = match address(source, own, target, places) {
        Ok(address) => address,
        Err(why) => return refused(why),
    };
    let mut found = Found::new(name, target, address);
    let tunnel = [Some(source), own]
        .into_iter()
        .flatten()
        .filter_map(|s| child(s, "ssh-properties"))
        .any(|ssh| is_on(ssh, "enabled"));
    if target.engine.is_networked() {
        if tunnel {
            found.state = State::Unticked(Caution::SshTunnel);
        } else if own.is_none() {
            found.state = State::Unticked(Caution::SettingsUnknown);
        }
    }
    found.put_in(source.attribute("group-name").unwrap_or_default());
    if source.attribute("read-only") == Some("true") || is_on(source, "read-only") {
        found.make_read_only();
    }
    found
}

fn address(
    source: Node<'_, '_>,
    own: Option<Node<'_, '_>>,
    target: Target,
    places: &Places,
) -> Result<Address, Refusal> {
    let url = text(source, "jdbc-url").ok_or(Refusal::NoAddress)?;
    let properties = child(source, "driver-properties")
        .into_iter()
        .flat_map(|p| p.children())
        .filter_map(|p| Some((p.attribute("name")?.into(), p.attribute("value")?.into())))
        .collect();
    let mut address = jdbc::parse(url, target.engine, properties)?;
    if let Some(file) = &address.file {
        address.file = Some(places.fill_in(&file.to_string_lossy())?);
        return Ok(address);
    }
    address.user = own
        .and_then(|own| text(own, "user-name"))
        .or_else(|| text(source, "user-name"))
        .map(str::to_owned)
        .or(address.user);
    for source in [Some(source), own].into_iter().flatten() {
        address.tls = address.tls.stricter(tls_settings(source)?);
    }
    for file in [
        &mut address.tls.ca,
        &mut address.tls.cert,
        &mut address.tls.key,
    ]
    .into_iter()
    .flatten()
    {
        *file = places.fill_in(&file.to_string_lossy())?;
    }
    Ok(address)
}

fn tls_settings(source: Node<'_, '_>) -> Result<TlsWanted, Refusal> {
    let Some(settings) = child(source, "ssl-config").filter(|s| is_on(*s, "enabled")) else {
        return Ok(TlsWanted::default());
    };
    let file = |name| text(settings, name).map(PathBuf::from);
    Ok(TlsWanted {
        mode: Some(match text(settings, "mode") {
            None => TlsMode::VerifyFull,
            Some(mode) => tls::mode(mode).ok_or(Refusal::UnknownTlsMode)?,
        }),
        ca: file("ca-cert"),
        cert: file("client-cert"),
        key: file("client-key"),
    })
}

impl Places {
    /// `path` with its variable filled in. One SaveSlot does not know is refused.
    fn fill_in(&self, path: &str) -> Result<PathBuf, Refusal> {
        for (variable, folder) in [
            ("$USER_HOME$", Some(&self.home)),
            ("$PROJECT_DIR$", self.project.as_ref()),
        ] {
            if let Some(rest) = path.strip_prefix(variable) {
                let folder = folder.ok_or(Refusal::Variable)?;
                return Ok(folder.join(rest.trim_start_matches(['/', '\\'])));
            }
        }
        let unknown = path
            .strip_prefix('$')
            .and_then(|rest| rest.split_once('$'))
            .is_some_and(|(name, _)| name.chars().all(|c| c.is_ascii_uppercase() || c == '_'));
        if unknown {
            return Err(Refusal::Variable);
        }
        Ok(path.into())
    }
}

#[cfg(test)]
#[path = "datagrip_tests.rs"]
mod tests;
