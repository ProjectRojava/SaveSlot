//! `pg_dump`, `pg_restore` and `psql` (Phase 13g, IO-7): where to look for them, which one to
//! use for a server, and their command lines. Pure decisions only; `saveslot-pg::tools` finds the
//! files, asks them their version and runs them.
//!
//! The password never appears in an argument or in the environment: the driver writes it to a
//! temporary `0600` pgpass file named by `PGPASSFILE` (ADR-051). Host, port, user and database are
//! flags; TLS settings travel as `PGSSL*` variables, as libpq reads them.

use std::path::{Path, PathBuf};

use crate::CoreError;
use crate::profile::{ConnectionProfile, TlsMode};

/// A client program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    PgDump,
    PgRestore,
    Psql,
}

impl Tool {
    pub const ALL: [Tool; 3] = [Tool::PgDump, Tool::PgRestore, Tool::Psql];

    /// The file name (`pg_dump`, or `pg_dump.exe` on Windows).
    pub fn file_name(self, windows: bool) -> String {
        let base = match self {
            Tool::PgDump => "pg_dump",
            Tool::PgRestore => "pg_restore",
            Tool::Psql => "psql",
        };
        if windows {
            format!("{base}.exe")
        } else {
            base.to_owned()
        }
    }
}

/// Where tools are installed by the usual installers, as patterns whose `*` stands for one
/// directory name (a version): Postgres.app, Homebrew, the EDB installer, Debian/Ubuntu and
/// RHEL packages.
pub fn known_locations(os: Os) -> &'static [&'static str] {
    match os {
        Os::MacOs => &[
            "/Applications/Postgres.app/Contents/Versions/*/bin",
            "/opt/homebrew/opt/postgresql@*/bin",
            "/opt/homebrew/bin",
            "/usr/local/opt/postgresql@*/bin",
            "/usr/local/bin",
            "/Library/PostgreSQL/*/bin",
        ],
        Os::Linux => &[
            "/usr/lib/postgresql/*/bin",
            "/usr/pgsql-*/bin",
            "/usr/bin",
            "/usr/local/bin",
        ],
        Os::Windows => &[
            "C:\\Program Files\\PostgreSQL\\*\\bin",
            "C:\\Program Files (x86)\\PostgreSQL\\*\\bin",
        ],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    MacOs,
    Linux,
    Windows,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        }
    }
}

/// Directories to look in, in order: the configured directory, then `PATH`, then the known
/// locations (patterns already expanded by the caller, newest version first is not assumed: the
/// choice is made by version). Duplicates are dropped, keeping the first.
pub fn search_dirs(
    configured: Option<&Path>,
    path_env: &[PathBuf],
    known: &[PathBuf],
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for d in configured
        .map(Path::to_path_buf)
        .into_iter()
        .chain(path_env.iter().cloned())
        .chain(known.iter().cloned())
    {
        if !d.as_os_str().is_empty() && !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// A tool's or server's version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The version in `pg_dump --version` output (`pg_dump (PostgreSQL) 18.1 (Debian 18.1-1)`), or
/// in a server version string (`18.1`, `16.4 (Homebrew)`, `9.6.24`, `17beta2`).
pub fn parse_version(text: &str) -> Option<Version> {
    let word = text
        .split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))?;
    let mut parts = word.split(|c: char| !c.is_ascii_digit());
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next().and_then(|m| m.parse().ok()).unwrap_or(0);
    // Before 10 the major version had two parts (9.6); 9.6 is still major 9 for compatibility.
    Some(Version { major, minor })
}

/// A tool found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub version: Version,
}

/// The tool to use for a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub found: Found,
    /// Set when the tool is older than the server: say so before running.
    pub warning: Option<String>,
}

/// The newest tool whose major version is at least the server's (`pg_dump` reads older servers
/// but refuses newer ones); without one, the newest found, with a warning.
pub fn choose(tool: Tool, found: &[Found], server: Option<Version>) -> Option<Chosen> {
    let newest = |it: &mut dyn Iterator<Item = &Found>| it.max_by_key(|f| f.version).cloned();
    let Some(server) = server else {
        return newest(&mut found.iter()).map(|found| Chosen {
            found,
            warning: None,
        });
    };
    if let Some(f) = newest(&mut found.iter().filter(|f| f.version.major >= server.major)) {
        return Some(Chosen {
            found: f,
            warning: None,
        });
    }
    newest(&mut found.iter()).map(|f| {
        let name = tool.file_name(false);
        let warning = format!(
            "{name} {} is older than the server ({}). It may refuse to run or leave objects out. \
             Install the PostgreSQL {} client tools, or choose their folder in Settings.",
            f.version, server.major, server.major
        );
        Chosen {
            found: f,
            warning: Some(warning),
        }
    })
}

/// How the tools reach the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolConn {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub database: String,
    /// Connect here instead of resolving `host` (a local forwarder for a proxied connection); TLS
    /// still verifies `host`.
    pub hostaddr: Option<String>,
    pub tls: crate::profile::TlsConfig,
    /// `options` (CockroachDB cluster routing, `-c` settings) and `application_name`.
    pub options: Option<String>,
}

impl ToolConn {
    pub fn of(p: &ConnectionProfile, database: &str) -> Self {
        Self {
            host: p.host.clone(),
            port: p.port,
            user: p.user.clone(),
            database: database.to_owned(),
            hostaddr: None,
            tls: p.tls.clone(),
            options: p.options.get("options").cloned(),
        }
    }

    /// `--host`, `--port`, `--username`, `--dbname`, and `--no-password` so a tool never waits
    /// for a prompt nobody can answer.
    pub fn args(&self) -> Vec<String> {
        vec![
            "--host".into(),
            self.host.clone(),
            "--port".into(),
            self.port.to_string(),
            "--username".into(),
            self.user.clone(),
            "--no-password".into(),
        ]
    }

    /// `PGSSLMODE` and the certificate paths, `PGHOSTADDR`, `PGOPTIONS`, `PGAPPNAME`.
    pub fn env(&self) -> Vec<(String, String)> {
        let mode = match self.tls.mode {
            TlsMode::Disable => "disable",
            TlsMode::Prefer => "prefer",
            TlsMode::Require => "require",
            TlsMode::VerifyCa => "verify-ca",
            TlsMode::VerifyFull => "verify-full",
        };
        let mut env = vec![
            ("PGSSLMODE".to_owned(), mode.to_owned()),
            ("PGAPPNAME".to_owned(), "SaveSlot".to_owned()),
        ];
        let path = |k: &str, p: &Option<PathBuf>| {
            p.as_ref()
                .map(|p| (k.to_owned(), p.to_string_lossy().into_owned()))
        };
        env.extend(path("PGSSLROOTCERT", &self.tls.ca_path));
        env.extend(path("PGSSLCERT", &self.tls.client_cert));
        env.extend(path("PGSSLKEY", &self.tls.client_key));
        if let Some(a) = &self.hostaddr {
            env.push(("PGHOSTADDR".into(), a.clone()));
        }
        if let Some(o) = &self.options {
            env.push(("PGOPTIONS".into(), o.clone()));
        }
        env
    }
}

/// Variables a tool must not inherit from SaveSlot's own environment: they would override the
/// connection's settings (or carry a password).
pub const CLEARED_ENV: &[&str] = &[
    "PGPASSWORD",
    "PGPASSFILE",
    "PGSERVICE",
    "PGSERVICEFILE",
    "PGHOST",
    "PGHOSTADDR",
    "PGPORT",
    "PGUSER",
    "PGDATABASE",
    "PGSSLMODE",
    "PGSSLROOTCERT",
    "PGSSLCERT",
    "PGSSLKEY",
    "PGOPTIONS",
];

/// The one line of the temporary pgpass file: any host, port, database and user, this password
/// (`\` and `:` escaped as libpq expects).
pub fn pgpass_line(password: &str) -> String {
    let mut escaped = String::with_capacity(password.len() + 2);
    for c in password.chars() {
        if c == '\\' || c == ':' {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    format!("*:*:*:*:{escaped}\n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpFormat {
    Plain,
    Custom,
    Directory,
    Tar,
}

impl DumpFormat {
    pub const ALL: [DumpFormat; 4] = [
        DumpFormat::Custom,
        DumpFormat::Plain,
        DumpFormat::Directory,
        DumpFormat::Tar,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DumpFormat::Plain => "Plain SQL",
            DumpFormat::Custom => "Custom (pg_restore)",
            DumpFormat::Directory => "Directory (parallel)",
            DumpFormat::Tar => "Tar",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            DumpFormat::Plain => "p",
            DumpFormat::Custom => "c",
            DumpFormat::Directory => "d",
            DumpFormat::Tar => "t",
        }
    }

    /// The usual file extension (a directory has none).
    pub fn extension(self) -> &'static str {
        match self {
            DumpFormat::Plain => "sql",
            DumpFormat::Custom => "dump",
            DumpFormat::Directory => "",
            DumpFormat::Tar => "tar",
        }
    }
}

/// What a dump or restore contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Content {
    #[default]
    All,
    SchemaOnly,
    DataOnly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpOptions {
    pub output: PathBuf,
    pub format: DumpFormat,
    pub schemas: Vec<String>,
    pub exclude_schemas: Vec<String>,
    pub tables: Vec<String>,
    pub exclude_tables: Vec<String>,
    pub content: Content,
    pub no_owner: bool,
    pub no_privileges: bool,
    /// Parallel jobs (directory format only).
    pub jobs: Option<u32>,
    /// Compression level 0–9 (not for tar).
    pub compress: Option<u32>,
    /// Extra arguments, as typed (split like a shell would, without expansion).
    pub extra: String,
}

impl DumpOptions {
    pub fn new(output: PathBuf, format: DumpFormat) -> Self {
        Self {
            output,
            format,
            schemas: vec![],
            exclude_schemas: vec![],
            tables: vec![],
            exclude_tables: vec![],
            content: Content::All,
            no_owner: false,
            no_privileges: false,
            jobs: None,
            compress: None,
            extra: String::new(),
        }
    }
}

/// `pg_dump`'s arguments after the connection's.
pub fn dump_args(o: &DumpOptions, database: &str) -> Result<Vec<String>, CoreError> {
    let mut a = vec![
        format!("--format={}", o.format.flag()),
        "--file".into(),
        o.output.to_string_lossy().into_owned(),
        "--verbose".into(),
    ];
    for s in &o.schemas {
        a.push(format!("--schema={s}"));
    }
    for s in &o.exclude_schemas {
        a.push(format!("--exclude-schema={s}"));
    }
    for t in &o.tables {
        a.push(format!("--table={t}"));
    }
    for t in &o.exclude_tables {
        a.push(format!("--exclude-table={t}"));
    }
    push_content(&mut a, o.content);
    if o.no_owner {
        a.push("--no-owner".into());
    }
    if o.no_privileges {
        a.push("--no-privileges".into());
    }
    if let Some(j) = o.jobs {
        if o.format != DumpFormat::Directory {
            return Err(CoreError::Invalid(
                "parallel jobs need the directory format".into(),
            ));
        }
        a.push(format!("--jobs={}", j.max(1)));
    }
    if let Some(c) = o.compress {
        if o.format == DumpFormat::Tar {
            return Err(CoreError::Invalid(
                "the tar format cannot be compressed".into(),
            ));
        }
        a.push(format!("--compress={}", c.min(9)));
    }
    a.extend(split_extra(&o.extra)?);
    a.push("--dbname".into());
    a.push(database.to_owned());
    Ok(a)
}

fn push_content(a: &mut Vec<String>, c: Content) {
    match c {
        Content::All => {}
        Content::SchemaOnly => a.push("--schema-only".into()),
        Content::DataOnly => a.push("--data-only".into()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOptions {
    pub input: PathBuf,
    pub clean: bool,
    pub if_exists: bool,
    pub single_transaction: bool,
    pub jobs: Option<u32>,
    pub content: Content,
    pub no_owner: bool,
    pub no_privileges: bool,
    /// A `pg_restore -L` list of the selected items.
    pub list_file: Option<PathBuf>,
    pub extra: String,
}

impl RestoreOptions {
    pub fn new(input: PathBuf) -> Self {
        Self {
            input,
            clean: false,
            if_exists: false,
            single_transaction: false,
            jobs: None,
            content: Content::All,
            no_owner: false,
            no_privileges: false,
            list_file: None,
            extra: String::new(),
        }
    }
}

/// The server's major version from which `SET transaction_timeout` is known. `pg_dump` and
/// `pg_restore` of this major and later write it into every script, and older servers reject it.
const TRANSACTION_TIMEOUT_MAJOR: u32 = 17;

/// The first server version that accepts what `restore_tool` writes. `false` means the tool can
/// connect and restore by itself; `true` means its SQL has to be filtered and run through `psql`
/// ([`ScriptFilter`]). An unknown server version is left to the tool.
pub fn needs_script_restore(server: Option<Version>, restore_tool: Version) -> bool {
    server.is_some_and(|s| s.major < TRANSACTION_TIMEOUT_MAJOR)
        && restore_tool.major >= TRANSACTION_TIMEOUT_MAJOR
}

/// Whether a plain SQL script (which may have been written by a newer `pg_dump`) must be filtered
/// for `server`.
pub fn needs_script_filter(server: Option<Version>) -> bool {
    server.is_some_and(|s| s.major < TRANSACTION_TIMEOUT_MAJOR)
}

/// Drops the statement old servers reject from a `pg_dump`/`pg_restore` script, line by line.
///
/// Only the settings preamble is touched: the run of comments, blank lines, `SET`s and the like
/// that starts a script (and starts again after `\connect`). Everything after it, including data
/// that happens to contain the same text, is passed through untouched.
#[derive(Debug)]
pub struct ScriptFilter {
    preamble: bool,
}

impl Default for ScriptFilter {
    fn default() -> Self {
        Self { preamble: true }
    }
}

impl ScriptFilter {
    /// Whether `line` (with or without its line ending) goes to the server.
    pub fn keep(&mut self, line: &[u8]) -> bool {
        let line = line.trim_ascii_end();
        if line.starts_with(b"\\connect ") {
            self.preamble = true;
            return true;
        }
        if !self.preamble {
            return true;
        }
        if line == b"SET transaction_timeout = 0;" {
            return false;
        }
        self.preamble = line.is_empty()
            || [&b"--"[..], b"SET ", b"\\", b"SELECT pg_catalog.set_config("]
                .iter()
                .any(|start| line.starts_with(start));
        true
    }
}

/// `pg_restore`'s arguments after the connection's.
pub fn restore_args(o: &RestoreOptions, database: &str) -> Result<Vec<String>, CoreError> {
    let mut a = restore_options(o)?;
    if o.single_transaction {
        a.push("--single-transaction".into());
    }
    if let Some(j) = o.jobs {
        a.push(format!("--jobs={}", j.max(1)));
    }
    a.push("--dbname".into());
    a.push(database.to_owned());
    a.push(o.input.to_string_lossy().into_owned());
    Ok(a)
}

/// `pg_restore`'s arguments to write the restore as SQL on standard output, for `psql` to run.
/// The transaction is the caller's (see [`ScriptFilter`]), and parallel jobs need a connection.
pub fn restore_script_args(o: &RestoreOptions) -> Result<Vec<String>, CoreError> {
    if o.jobs.is_some_and(|j| j > 1) {
        return Err(CoreError::Invalid(
            "parallel jobs need a server of PostgreSQL 17 or newer with this pg_restore: clear the \
             Jobs box"
                .into(),
        ));
    }
    let mut a = restore_options(o)?;
    a.extend(["--file".into(), "-".into()]);
    a.push(o.input.to_string_lossy().into_owned());
    Ok(a)
}

/// The options both forms of `pg_restore` take, with their combinations checked.
fn restore_options(o: &RestoreOptions) -> Result<Vec<String>, CoreError> {
    if o.single_transaction && o.jobs.is_some_and(|j| j > 1) {
        return Err(CoreError::Invalid(
            "a single transaction cannot use parallel jobs".into(),
        ));
    }
    if o.if_exists && !o.clean {
        return Err(CoreError::Invalid(
            "\"if exists\" only applies with \"clean\"".into(),
        ));
    }
    let mut a = vec!["--verbose".into(), "--exit-on-error".into()];
    if o.clean {
        a.push("--clean".into());
    }
    if o.if_exists {
        a.push("--if-exists".into());
    }
    push_content(&mut a, o.content);
    if o.no_owner {
        a.push("--no-owner".into());
    }
    if o.no_privileges {
        a.push("--no-privileges".into());
    }
    if let Some(l) = &o.list_file {
        a.push("--use-list".into());
        a.push(l.to_string_lossy().into_owned());
    }
    a.extend(split_extra(&o.extra)?);
    Ok(a)
}

/// `pg_restore --list <file>`: the archive's contents.
pub fn list_args(input: &Path) -> Vec<String> {
    vec!["--list".into(), input.to_string_lossy().into_owned()]
}

/// `psql -f <file>`: a plain SQL dump, stopping at the first error.
pub fn psql_args(input: &Path, database: &str, single_transaction: bool) -> Vec<String> {
    let mut a = vec![
        "--no-psqlrc".into(),
        "--set".into(),
        "ON_ERROR_STOP=1".into(),
        "--echo-errors".into(),
    ];
    if single_transaction {
        a.push("--single-transaction".into());
    }
    a.extend([
        "--file".into(),
        input.to_string_lossy().into_owned(),
        "--dbname".into(),
        database.to_owned(),
    ]);
    a
}

/// Extra arguments typed by the user, split on spaces with `'…'` and `"…"` quoting. Arguments
/// that would carry a password or change the connection are refused: those come from the profile.
pub fn split_extra(text: &str) -> Result<Vec<String>, CoreError> {
    let out = words(text)?;
    for a in &out {
        let name = a.split('=').next().unwrap_or("");
        if matches!(
            name,
            "-W" | "--password"
                | "-h"
                | "--host"
                | "-p"
                | "--port"
                | "-U"
                | "--username"
                | "-d"
                | "--dbname"
        ) {
            return Err(CoreError::Invalid(format!(
                "{name} comes from the connection and cannot be given as an extra argument"
            )));
        }
    }
    Ok(out)
}

/// The words of `text`, with `'…'` and `"…"` keeping spaces in a word.
pub(crate) fn words(text: &str) -> Result<Vec<String>, CoreError> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in text.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            (None, c) => {
                cur.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        return Err(CoreError::Invalid(
            "a quote in the extra arguments is not closed".into(),
        ));
    }
    if started {
        out.push(cur);
    }
    Ok(out)
}

/// What a file to restore is, which decides the tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    /// A `pg_dump` archive (custom, directory or tar): `pg_restore`, with a table of contents.
    Archive,
    /// SQL text: `psql -f`.
    Plain,
}

/// The kind from the file's first 512 bytes (a directory archive is recognised by its
/// `toc.dat`, which starts like a custom archive).
pub fn archive_kind(head: &[u8]) -> ArchiveKind {
    let tar = head.get(257..262) == Some(b"ustar".as_slice());
    if head.starts_with(b"PGDMP") || tar {
        ArchiveKind::Archive
    } else {
        ArchiveKind::Plain
    }
}

/// One entry of a `pg_restore --list` table of contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocItem {
    /// The line as printed, written back to the `-L` file.
    pub line: String,
    pub id: u32,
    /// `TABLE`, `TABLE DATA`, `INDEX`, `FK CONSTRAINT`, …
    pub kind: String,
    /// `-` when the object has none.
    pub schema: String,
    pub name: String,
    pub owner: String,
}

/// Object kinds of more than one word, longest first, so `TABLE DATA` is not read as `TABLE`.
const MULTI_WORD_KINDS: &[&str] = &[
    "MATERIALIZED VIEW DATA",
    "DEFAULT ACL",
    "FK CONSTRAINT",
    "LARGE OBJECT",
    "MATERIALIZED VIEW",
    "OPERATOR CLASS",
    "OPERATOR FAMILY",
    "SEQUENCE OWNED BY",
    "SEQUENCE SET",
    "TABLE ATTACH",
    "TABLE DATA",
    "TEXT SEARCH CONFIGURATION",
    "TEXT SEARCH DICTIONARY",
    "TEXT SEARCH PARSER",
    "TEXT SEARCH TEMPLATE",
    "USER MAPPING",
    "FOREIGN TABLE",
    "FOREIGN DATA WRAPPER",
    "EVENT TRIGGER",
    "INDEX ATTACH",
    "POLICY",
    "PUBLICATION TABLE",
    "STATISTICS DATA",
    "BLOB METADATA",
];

/// The items of a `pg_restore --list` output; comments and blank lines are skipped.
pub fn parse_toc(text: &str) -> Vec<TocItem> {
    text.lines().filter_map(parse_toc_line).collect()
}

fn parse_toc_line(line: &str) -> Option<TocItem> {
    let t = line.trim();
    if t.is_empty() || t.starts_with(';') {
        return None;
    }
    let (id, rest) = t.split_once(';')?;
    let id: u32 = id.trim().parse().ok()?;
    // `<catalog oid> <object oid> <kind> <schema> <name> <owner>`
    let mut words = rest.split_whitespace();
    words.next()?;
    words.next()?;
    let rest: Vec<&str> = words.collect();
    let joined = rest.join(" ");
    let kind = MULTI_WORD_KINDS
        .iter()
        .filter(|k| joined.starts_with(&format!("{k} ")))
        .max_by_key(|k| k.len())
        .map(|k| (*k).to_owned())
        .or_else(|| rest.first().map(|w| (*w).to_owned()))?;
    let after: Vec<&str> = rest
        .iter()
        .skip(kind.split_whitespace().count())
        .copied()
        .collect();
    let (schema, name, owner) = match after.as_slice() {
        [] => ("-".to_owned(), String::new(), String::new()),
        [s] => ((*s).to_owned(), String::new(), String::new()),
        [s, name @ .., owner] => ((*s).to_owned(), name.join(" "), (*owner).to_owned()),
    };
    Some(TocItem {
        line: line.to_owned(),
        id,
        kind,
        schema,
        name,
        owner,
    })
}

/// The `-L` file restoring only `selected` (by id): every other item is commented out.
pub fn toc_list(items: &[TocItem], selected: &[u32]) -> String {
    let mut out = String::new();
    for i in items {
        if !selected.contains(&i.id) {
            out.push(';');
        }
        out.push_str(&i.line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_from_tools_and_servers() {
        let v = |s| parse_version(s).unwrap();
        assert_eq!(
            v("pg_dump (PostgreSQL) 18.1 (Debian 18.1-1.pgdg13+1)"),
            Version {
                major: 18,
                minor: 1
            }
        );
        assert_eq!(v("psql (PostgreSQL) 16.4 (Homebrew)").major, 16);
        assert_eq!(
            v("17beta2"),
            Version {
                major: 17,
                minor: 0
            }
        );
        assert_eq!(v("9.6.24"), Version { major: 9, minor: 6 });
        assert_eq!(parse_version("no version here"), None);
    }

    fn found(path: &str, major: u32) -> Found {
        Found {
            path: path.into(),
            version: Version { major, minor: 2 },
        }
    }

    #[test]
    fn the_newest_compatible_tool_wins_and_an_older_one_warns() {
        let all = [found("/a/16", 16), found("/b/18", 18), found("/c/17", 17)];
        let server = Some(Version {
            major: 17,
            minor: 0,
        });
        let c = choose(Tool::PgDump, &all, server).unwrap();
        assert_eq!(c.found.path, PathBuf::from("/b/18"));
        assert!(c.warning.is_none());
        let old = [found("/a/15", 15), found("/a/16", 16)];
        let c = choose(
            Tool::PgDump,
            &old,
            Some(Version {
                major: 18,
                minor: 1,
            }),
        )
        .unwrap();
        assert_eq!(c.found.version.major, 16, "the newest of the old ones");
        let w = c.warning.unwrap();
        assert!(
            w.contains("pg_dump 16.2 is older than the server (18)"),
            "{w}"
        );
        assert_eq!(choose(Tool::Psql, &[], server), None);
    }

    #[test]
    fn the_configured_folder_comes_first_then_path_then_known_places() {
        let dirs = search_dirs(
            Some(Path::new("/mine")),
            &["/usr/bin".into(), "/mine".into()],
            &["/usr/lib/postgresql/18/bin".into(), "/usr/bin".into()],
        );
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/mine"),
                "/usr/bin".into(),
                "/usr/lib/postgresql/18/bin".into()
            ]
        );
        assert!(known_locations(Os::MacOs)[0].contains("Postgres.app"));
        assert_eq!(Tool::PgRestore.file_name(true), "pg_restore.exe");
    }

    #[test]
    fn dump_arguments_follow_the_options_and_never_carry_a_password() {
        let mut o = DumpOptions::new("/tmp/out".into(), DumpFormat::Directory);
        o.schemas = vec!["sales".into()];
        o.exclude_tables = vec!["sales.audit*".into()];
        o.content = Content::SchemaOnly;
        o.no_owner = true;
        o.jobs = Some(4);
        o.compress = Some(12);
        o.extra = "--lock-wait-timeout='30 s' --quote-all-identifiers".into();
        let a = dump_args(&o, "shop").unwrap();
        assert_eq!(
            a,
            [
                "--format=d",
                "--file",
                "/tmp/out",
                "--verbose",
                "--schema=sales",
                "--exclude-table=sales.audit*",
                "--schema-only",
                "--no-owner",
                "--jobs=4",
                "--compress=9",
                "--lock-wait-timeout=30 s",
                "--quote-all-identifiers",
                "--dbname",
                "shop"
            ]
        );
        o.format = DumpFormat::Custom;
        assert!(
            dump_args(&o, "shop").is_err(),
            "jobs need the directory format"
        );
        o.jobs = None;
        o.extra = "--password".into();
        assert!(dump_args(&o, "shop").is_err());
        o.extra = "--username=x".into();
        assert!(dump_args(&o, "shop").is_err());
        o.extra = "'unclosed".into();
        assert!(dump_args(&o, "shop").is_err());
    }

    #[test]
    fn restore_and_psql_arguments() {
        let mut o = RestoreOptions::new("/tmp/x.dump".into());
        o.clean = true;
        o.if_exists = true;
        o.single_transaction = true;
        o.list_file = Some("/tmp/list".into());
        let a = restore_args(&o, "shop").unwrap();
        assert_eq!(
            a,
            [
                "--verbose",
                "--exit-on-error",
                "--clean",
                "--if-exists",
                "--use-list",
                "/tmp/list",
                "--single-transaction",
                "--dbname",
                "shop",
                "/tmp/x.dump"
            ]
        );
        o.jobs = Some(4);
        assert!(restore_args(&o, "shop").is_err());
        o.jobs = None;
        o.clean = false;
        assert!(restore_args(&o, "shop").is_err(), "if-exists needs clean");
        let p = psql_args(Path::new("/tmp/x.sql"), "shop", true);
        assert!(p.contains(&"ON_ERROR_STOP=1".to_owned()));
        assert!(p.contains(&"--single-transaction".to_owned()));
    }

    #[test]
    fn a_newer_pg_restore_writes_sql_for_an_older_server() {
        let v = |major| Some(Version { major, minor: 0 });
        let tool = |major| Version { major, minor: 0 };
        assert!(needs_script_restore(v(15), tool(17)));
        assert!(needs_script_restore(v(16), tool(18)));
        assert!(!needs_script_restore(v(17), tool(18)));
        assert!(!needs_script_restore(v(15), tool(16)));
        assert!(!needs_script_restore(None, tool(18)));
        assert!(needs_script_filter(v(16)));
        assert!(!needs_script_filter(v(17)));
        let mut o = RestoreOptions::new("/tmp/x.dump".into());
        o.single_transaction = true;
        o.clean = true;
        let a = restore_script_args(&o).unwrap();
        assert_eq!(
            a,
            [
                "--verbose",
                "--exit-on-error",
                "--clean",
                "--file",
                "-",
                "/tmp/x.dump"
            ]
        );
        o.jobs = Some(2);
        o.single_transaction = false;
        assert!(restore_script_args(&o).is_err());
    }

    #[test]
    fn only_the_preamble_loses_the_setting_old_servers_reject() {
        let script = "--\n-- PostgreSQL database dump\n--\n\n\\restrict abc\n\
                      SET lock_timeout = 0;\nSET transaction_timeout = 0;\r\n\
                      SELECT pg_catalog.set_config('search_path', '', false);\n\
                      CREATE TABLE t (v text);\nCOPY t FROM stdin;\nSET transaction_timeout = 0;\n\\.\n";
        let mut f = ScriptFilter::default();
        let kept: String = script
            .split_inclusive('\n')
            .filter(|l| f.keep(l.as_bytes()))
            .collect();
        assert_eq!(kept.matches("SET transaction_timeout = 0;").count(), 1);
        assert!(kept.contains("COPY t FROM stdin;\nSET transaction_timeout = 0;\n"));
        // A new connection starts a new preamble.
        assert!(f.keep(b"\\connect other"));
        assert!(!f.keep(b"SET transaction_timeout = 0;"));
    }

    #[test]
    fn the_connection_maps_to_flags_and_environment() {
        let mut p = ConnectionProfile::new("x");
        p.host = "db.example.com".into();
        p.port = 5433;
        p.user = "app".into();
        p.tls.mode = TlsMode::VerifyFull;
        p.tls.ca_path = Some("/certs/ca.pem".into());
        p.options.insert("options".into(), "--cluster=blue".into());
        let mut c = ToolConn::of(&p, "shop");
        c.hostaddr = Some("127.0.0.1".into());
        assert_eq!(
            c.args(),
            [
                "--host",
                "db.example.com",
                "--port",
                "5433",
                "--username",
                "app",
                "--no-password"
            ]
        );
        let env = c.env();
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("PGSSLMODE"), Some("verify-full"));
        assert_eq!(get("PGSSLROOTCERT"), Some("/certs/ca.pem"));
        assert_eq!(get("PGHOSTADDR"), Some("127.0.0.1"));
        assert_eq!(get("PGOPTIONS"), Some("--cluster=blue"));
        assert!(CLEARED_ENV.contains(&"PGPASSWORD"));
    }

    #[test]
    fn archives_are_told_from_sql_text() {
        assert_eq!(archive_kind(b"PGDMP\x01\x10"), ArchiveKind::Archive);
        let mut tar = vec![0u8; 512];
        tar[257..262].copy_from_slice(b"ustar");
        assert_eq!(archive_kind(&tar), ArchiveKind::Archive);
        assert_eq!(
            archive_kind(b"--\n-- PostgreSQL database dump\n"),
            ArchiveKind::Plain
        );
        assert_eq!(archive_kind(b""), ArchiveKind::Plain);
    }

    #[test]
    fn pgpass_escapes_backslashes_and_colons() {
        assert_eq!(pgpass_line("a:b\\c"), "*:*:*:*:a\\:b\\\\c\n");
    }

    const TOC: &str = "\
;
; Archive created at 2026-12-11 10:00:00 UTC
;     dbname: shop
;
; Selected TOC Entries:
;
5; 2615 2200 SCHEMA - public pg_database_owner
215; 1259 16385 TABLE public orders app
216; 1259 16390 TABLE public order lines app
3345; 0 16385 TABLE DATA public orders app
3346; 0 16390 TABLE DATA public order lines app
3200; 2606 16400 FK CONSTRAINT public order lines order_lines_order_fkey app
3201; 1259 16401 INDEX public orders_placed_idx app
";

    #[test]
    fn the_table_of_contents_is_parsed_and_a_selection_is_written_back() {
        let items = parse_toc(TOC);
        assert_eq!(items.len(), 7);
        assert_eq!(items[0].kind, "SCHEMA");
        assert_eq!(items[0].schema, "-");
        assert_eq!(items[3].kind, "TABLE DATA");
        assert_eq!(items[3].name, "orders");
        assert_eq!(items[4].name, "order lines", "names may have spaces");
        assert_eq!(items[5].kind, "FK CONSTRAINT");
        assert_eq!(items[5].owner, "app");
        let list = toc_list(&items, &[215, 3345]);
        assert!(list.contains("\n215; 1259 16385 TABLE public orders app\n"));
        assert!(list.contains(";216; 1259"));
        assert!(list.contains("\n3345; 0 16385 TABLE DATA"));
        assert_eq!(list.lines().filter(|l| !l.starts_with(';')).count(), 2);
    }
}
