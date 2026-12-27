//! Connections other tools keep: DBeaver, DataGrip and Beekeeper Studio (ADR-102).
//!
//! Pure: the text of a file, or rows of a database, become a list of [`Found`] connections. No
//! password is kept, and what did not come along is a [`Note`] or a [`Refusal`], never text of the
//! file, so nothing secret can reach a message. Finding and reading files is `saveslot-store`'s.

mod beekeeper;
mod datagrip;
mod dbeaver;
mod jdbc;
mod review;
mod tls;

use std::net::Ipv6Addr;
use std::path::PathBuf;

use crate::folders::{MAX_FOLDER_DEPTH, MAX_FOLDER_NAME};
use crate::profile::{DEFAULT_CRDB_PORT, DEFAULT_MYSQL_PORT, DEFAULT_PG_PORT};
use crate::{ConnectionProfile, EngineKind, ServerFlavor, SqliteOpenMode, SqliteSettings, mysql};

pub use beekeeper::{BeekeeperFolder, BeekeeperRow, read_beekeeper};
pub use datagrip::{Places, read_datagrip};
pub use dbeaver::read_dbeaver;
pub(crate) use review::free_name;
pub use review::{Choice, Verdict, chosen, first_choices, review};
use tls::TlsWanted;

/// A program connections can be imported from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    DBeaver,
    DataGrip,
    BeekeeperStudio,
}

/// Something that did not come along, or came along changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    ProxyUser,
    /// Only the certificate authority was checked; the host name is now, too.
    TlsVerifiesHostToo,
    /// Certificates in a key store or pasted into the tool.
    CertificatesNotFiles,
    /// The client key is not a PEM file.
    ClientKeyFormat,
    CertificateWithoutKey,
    SignInMethod,
    StartupSql,
    ShellCommands,
    FolderShortened,
    /// Parameters of the URL, by name only: a value may be a secret.
    Parameters(Vec<String>),
    /// Parameters whose names may be a piece of a password.
    OtherParameters,
}

/// Why a connection is not ticked at first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caution {
    /// Without the tunnel the same address may be another database, on the user's own computer.
    SshTunnel,
    OtherTunnel,
    /// The file with its tunnel and TLS settings is missing or cannot be read.
    SettingsUnknown,
}

/// Why a connection cannot be imported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The name of a driver SaveSlot has no engine for.
    Engine(String),
    NoAddress,
    BadPort,
    SeveralHosts,
    /// The address has a variable only the other tool can fill in.
    Variable,
    /// A socket file for an engine SaveSlot reaches over the network only.
    SocketFile,
    UnknownTlsMode,
    /// It takes its tunnel or proxy from a profile that is not in the file.
    MissingProfile,
    CloudWorkspace,
    MissingFile(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Ready,
    Unticked(Caution),
    Refused(Refusal),
}

/// A connection another tool keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// What it becomes, with its folder and colour. The user is empty when it is not known.
    pub profile: ConnectionProfile,
    /// Where it goes to, without user and parameters.
    pub address: String,
    pub notes: Vec<Note>,
    pub state: State,
}

/// Why nothing could be read from a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    NotRecognised,
    Encrypted,
    Damaged,
}

/// What people call the database of a driver that SaveSlot has no engine for. The other tools name
/// their drivers for themselves, such as `oracle_thin`.
pub fn database_name(driver: &str) -> String {
    const KNOWN: [(&str, &str); 24] = [
        ("redshift", "Amazon Redshift"),
        ("oracle", "Oracle"),
        ("sqlserver", "SQL Server"),
        ("mssql", "SQL Server"),
        ("azure", "Azure SQL"),
        ("mongo", "MongoDB"),
        ("redis", "Redis"),
        ("cassandra", "Cassandra"),
        ("clickhouse", "ClickHouse"),
        ("snowflake", "Snowflake"),
        ("bigquery", "BigQuery"),
        ("db2", "Db2"),
        ("duckdb", "DuckDB"),
        ("firebird", "Firebird"),
        ("greenplum", "Greenplum"),
        ("vertica", "Vertica"),
        ("teradata", "Teradata"),
        ("sybase", "Sybase"),
        ("trino", "Trino"),
        ("presto", "Presto"),
        ("hive", "Apache Hive"),
        ("libsql", "libSQL"),
        ("dynamo", "DynamoDB"),
        ("h2", "H2"),
    ];
    let small = driver.to_ascii_lowercase();
    let known = KNOWN.iter().find(|(part, _)| small.contains(part));
    known.map_or_else(|| driver.to_owned(), |(_, name)| (*name).to_owned())
}

/// What a driver of another tool connects to. CockroachDB is reached as PostgreSQL.
#[derive(Debug, Clone, Copy)]
struct Target {
    engine: EngineKind,
    cockroach: bool,
}

impl Target {
    fn of(engine: EngineKind) -> Self {
        Self {
            engine: match engine {
                EngineKind::Cockroach => EngineKind::Postgres,
                other => other,
            },
            cockroach: engine == EngineKind::Cockroach,
        }
    }

    fn default_port(self) -> u16 {
        match self.engine {
            EngineKind::MySql | EngineKind::MariaDb => DEFAULT_MYSQL_PORT,
            _ if self.cockroach => DEFAULT_CRDB_PORT,
            _ => DEFAULT_PG_PORT,
        }
    }
}

/// Where a connection goes to and how, whatever form it was kept in. Never holds a password.
#[derive(Debug, Default, PartialEq, Eq)]
struct Address {
    host: String,
    port: Option<u16>,
    database: String,
    user: Option<String>,
    /// SQLite: the file.
    file: Option<PathBuf>,
    tls: TlsWanted,
    notes: Vec<Note>,
    /// It is reached in a way SaveSlot does not have.
    caution: Option<Caution>,
}

impl Address {
    /// Refuses what is no single host. A field can hold more than its name says, even a password.
    fn check(&self) -> Result<(), Refusal> {
        if self.host.contains("${") || self.database.contains("${") {
            return Err(Refusal::Variable);
        }
        if self.host.contains(',') {
            return Err(Refusal::SeveralHosts);
        }
        if !is_host(self.host.trim()) || !is_database(&self.database) {
            return Err(Refusal::NoAddress);
        }
        Ok(())
    }
}

impl Found {
    fn new(name: &str, target: Target, address: Address) -> Self {
        if let Some(file) = address.file {
            return Self {
                address: file.display().to_string(),
                profile: ConnectionProfile::sqlite(
                    named(name, &file.display().to_string()),
                    SqliteSettings::new(file),
                ),
                notes: address.notes,
                state: State::Ready,
            };
        }
        let mut notes = address.notes;
        let mut p = ConnectionProfile::new(named(name, &address.host));
        p.engine = target.engine;
        p.expected_flavor = target.cockroach.then_some(ServerFlavor::Cockroach);
        p.host = address.host.trim().to_owned();
        p.port = address.port.unwrap_or(target.default_port());
        p.user = address.user.unwrap_or_default();
        p.database = address.database;
        if p.database.is_empty() && target.engine == EngineKind::Postgres {
            p.database = if target.cockroach {
                "defaultdb"
            } else {
                "postgres"
            }
            .into();
        }
        address.tls.apply(&mut p, &mut notes);
        Self {
            address: if mysql::is_socket_path(&p.host) {
                goes_to(&p.host, "", &p.database)
            } else {
                goes_to(&p.host, &p.port.to_string(), &p.database)
            },
            profile: p,
            notes,
            state: address.caution.map_or(State::Ready, State::Unticked),
        }
    }

    fn refused(name: &str, address: String, why: Refusal) -> Self {
        Self {
            profile: ConnectionProfile::new(named(name, &address)),
            address,
            notes: Vec::new(),
            state: State::Refused(why),
        }
    }

    /// A folder with more in it than SaveSlot takes is cut, and that is said.
    fn put_in(&mut self, folder: &str) {
        let (folder, cut) = fit_folder(folder);
        self.profile.folder = folder;
        if cut {
            self.notes.push(Note::FolderShortened);
        }
    }

    fn make_read_only(&mut self) {
        self.profile.read_only = true;
        if let Some(file) = &mut self.profile.sqlite {
            file.open_mode = SqliteOpenMode::ReadOnly;
        }
    }
}

/// Whether `text` is a host by its form: a name, an address or a socket. Anything else may be a
/// piece of a URL with a password in it, and is neither shown nor saved.
fn is_host(text: &str) -> bool {
    if mysql::is_socket_path(text) {
        return !text.contains(['(', ')', '=', '@', '?', '&', ';', '#']);
    }
    let address = text.split_once('%').map_or(text, |(address, _)| address);
    address.parse::<Ipv6Addr>().is_ok()
        || (!text.is_empty()
            && text
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '.' | '_')))
}

/// Whether `text` is no more than a name, without parameters after it.
fn is_database(text: &str) -> bool {
    !text.contains('=')
}

/// The address of a refused connection, from the fields a tool keeps. Empty when one of them has
/// more in it than its name says.
fn shown(host: &str, port: &str, database: &str) -> String {
    let database = database.split('?').next().unwrap_or_default();
    if !is_database(database) || !(host.is_empty() || is_host(host.trim())) {
        String::new()
    } else if host.is_empty() {
        database.to_owned()
    } else {
        goes_to(host, port, database)
    }
}

fn named<'a>(name: &'a str, otherwise: &'a str) -> &'a str {
    if name.trim().is_empty() {
        otherwise
    } else {
        name.trim()
    }
}

fn goes_to(host: &str, port: &str, database: &str) -> String {
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let port = if port.is_empty() {
        String::new()
    } else {
        format!(":{port}")
    };
    format!("{host}{port}/{database}")
}

/// `path` as a folder SaveSlot takes, and whether anything of it was cut.
fn fit_folder(path: &str) -> (Option<String>, bool) {
    let mut cut = false;
    let mut names = Vec::new();
    for part in path.split('/').map(str::trim).filter(|p| !p.is_empty()) {
        let name: String = part
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_FOLDER_NAME)
            .collect();
        cut |= name != part;
        // Cutting can leave a space at the end, or nothing.
        let name = name.trim();
        if !name.is_empty() {
            names.push(name.to_owned());
        }
    }
    cut |= names.len() > MAX_FOLDER_DEPTH;
    names.truncate(MAX_FOLDER_DEPTH);
    ((!names.is_empty()).then(|| names.join("/")), cut)
}

#[cfg(test)]
mod tests;
