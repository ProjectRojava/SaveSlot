//! Beekeeper Studio's saved connections, as rows of its `app.db`. The columns it encrypts, among
//! them every password, are never asked for, so there is no place for them here.

use serde_json::Value;

use super::{Address, Caution, Found, Refusal, State, Target, TlsWanted, shown};
use crate::{EngineKind, EnvTag, TlsMode, mysql};

/// A row of `saved_connection`. A column an older version does not have is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BeekeeperRow {
    pub id: i64,
    pub name: Option<String>,
    pub kind: Option<String>,
    pub host: Option<String>,
    pub username: Option<String>,
    pub database: Option<String>,
    pub socket: Option<String>,
    pub ca: Option<String>,
    pub cert: Option<String>,
    pub key: Option<String>,
    pub colour: Option<String>,
    /// JSON, for settings of one kind only.
    pub options: Option<String>,
    pub port: Option<i64>,
    pub folder: Option<i64>,
    /// `None` and −1 are this computer; anything else is a workspace in its cloud.
    pub workspace: Option<i64>,
    pub socket_on: bool,
    pub ssl: bool,
    pub check_certificate: bool,
    pub ssh: bool,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BeekeeperFolder {
    pub id: i64,
    pub name: String,
    pub parent: Option<i64>,
}

/// The connections in `rows`, in their order.
pub fn read_beekeeper(rows: Vec<BeekeeperRow>, folders: &[BeekeeperFolder]) -> Vec<Found> {
    rows.into_iter()
        .map(|row| connection(row, folders))
        .collect()
}

fn engine(kind: &str) -> Option<Target> {
    Some(Target::of(match kind {
        "postgresql" | "psql" | "postgres" => EngineKind::Postgres,
        "cockroachdb" => EngineKind::Cockroach,
        "mysql" => EngineKind::MySql,
        "mariadb" => EngineKind::MariaDb,
        "sqlite" => EngineKind::Sqlite,
        _ => return None,
    }))
}

fn connection(row: BeekeeperRow, folders: &[BeekeeperFolder]) -> Found {
    let name = row.name.as_deref().unwrap_or_default();
    let kind = row.kind.as_deref().unwrap_or_default();
    let refused = |why| {
        let port = row.port.map(|p| p.to_string()).unwrap_or_default();
        let database = row.database.as_deref().unwrap_or_default();
        let host = row.host.as_deref().filter(|_| kind != "sqlite");
        Found::refused(name, shown(host.unwrap_or_default(), &port, database), why)
    };
    if !matches!(row.workspace, None | Some(-1)) {
        return refused(Refusal::CloudWorkspace);
    }
    let Some(target) = engine(kind) else {
        return refused(Refusal::Engine(kind.to_owned()));
    };
    let address = match address(&row, target) {
        Ok(address) => address,
        Err(why) => return refused(why),
    };
    let mut found = Found::new(name, target, address);
    if row.ssh && target.engine.is_networked() {
        found.state = State::Unticked(Caution::SshTunnel);
    }
    if target.cockroach
        && let Some(cluster) = cluster(row.options.as_deref())
    {
        let route = format!("--cluster={cluster}");
        found.profile.options.insert("options".into(), route);
    }
    found.profile.color = tag(row.colour.as_deref().unwrap_or_default());
    found.put_in(&folder_path(row.folder, folders));
    if row.read_only {
        found.make_read_only();
    }
    found
}

fn address(row: &BeekeeperRow, target: Target) -> Result<Address, Refusal> {
    let database = row.database.clone().unwrap_or_default();
    if target.engine == EngineKind::Sqlite {
        if database.is_empty() {
            return Err(Refusal::NoAddress);
        }
        return Ok(Address {
            file: Some(database.into()),
            ..Address::default()
        });
    }
    let host = if row.socket_on {
        if target.engine == EngineKind::Postgres {
            return Err(Refusal::SocketFile);
        }
        let socket = row.socket.clone().unwrap_or_default();
        if !mysql::is_socket_path(&socket) {
            return Err(Refusal::NoAddress);
        }
        socket
    } else {
        row.host.clone().unwrap_or_default()
    };
    let port = match row.port {
        None => None,
        Some(port) => match u16::try_from(port) {
            Ok(0) | Err(_) => return Err(Refusal::BadPort),
            Ok(port) => Some(port),
        },
    };
    let address = Address {
        host,
        port,
        database,
        user: row.username.clone(),
        tls: tls(row),
        ..Address::default()
    };
    address.check()?;
    Ok(address)
}

/// Beekeeper Studio checks the certificate only when it was given files, whatever its switch says.
fn tls(row: &BeekeeperRow) -> TlsWanted {
    if !row.ssl {
        return TlsWanted::default();
    }
    let file = |path: &Option<String>| path.clone().filter(|p| !p.is_empty()).map(Into::into);
    let (ca, cert, key) = (file(&row.ca), file(&row.cert), file(&row.key));
    let has_files = ca.is_some() || cert.is_some() || key.is_some();
    TlsWanted {
        mode: Some(if has_files && row.check_certificate {
            TlsMode::VerifyFull
        } else {
            TlsMode::Require
        }),
        ca,
        cert,
        key,
    }
}

fn cluster(options: Option<&str>) -> Option<String> {
    let options: Value = serde_json::from_str(options?).ok()?;
    let cluster = options.get("cluster")?.as_str()?.trim();
    (!cluster.is_empty()).then(|| cluster.to_owned())
}

/// The names of the folder `id` and those around it. A damaged file may have a folder inside
/// itself, so there are never more steps than folders.
fn folder_path(id: Option<i64>, folders: &[BeekeeperFolder]) -> String {
    let mut names = Vec::new();
    let mut next = id;
    while let Some(folder) = next.and_then(|id| folders.iter().find(|f| f.id == id))
        && names.len() < folders.len()
    {
        names.push(folder.name.replace('/', "-"));
        next = folder.parent;
    }
    names.reverse();
    names.join("/")
}

fn tag(colour: &str) -> EnvTag {
    EnvTag::Custom(match colour {
        "red" => [0xe5, 0x48, 0x4d],
        "orange" => [0xf7, 0x6b, 0x15],
        "yellow" => [0xf5, 0xd9, 0x0a],
        "green" => [0x30, 0xa4, 0x6c],
        "blue" => [0x00, 0x90, 0xff],
        "purple" => [0x8e, 0x4e, 0xc6],
        "pink" => [0xd6, 0x40, 0x9f],
        _ => return EnvTag::None,
    })
}

#[cfg(test)]
#[path = "beekeeper_tests.rs"]
mod tests;
