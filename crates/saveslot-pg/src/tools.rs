//! Running the database's own client programs: `pg_dump`, `pg_restore` and `psql` (Phase 13g,
//! ADR-051), and `mysqldump`/`mysql` and `mariadb-dump`/`mariadb` (16i, ADR-086). Finding them,
//! asking their version, and running one with a profile's connection settings on the driver runtime
//! (`tokio::process`), its output streamed line by line.
//!
//! The password goes into a temporary pgpass file (`0600`, deleted when the process ends) named
//! by `PGPASSFILE`, never into the arguments or the environment, where other users could read
//! them (`/proc/<pid>/cmdline`). A connection through a proxy gets a local forwarder: the tool
//! connects to `127.0.0.1` (`PGHOSTADDR`) while TLS still checks the real host name.
//!
//! The MySQL and MariaDB programs get the account in a temporary option file, in a folder of its
//! own, named by `--defaults-file` (not `--defaults-extra-file`: the user's `~/.my.cnf` is read
//! after that one and would replace the profile's password).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use saveslot_core::mysql_tools::{self, MyTool};
use saveslot_core::pg_tools::{
    CLEARED_ENV, Found, Os, RestoreOptions, ScriptFilter, Tool, ToolConn, Version, known_locations,
    parse_version, pgpass_line, psql_args, restore_args, restore_script_args, search_dirs,
};
use saveslot_core::{
    ConnectionProfile, CoreError, EngineKind, MySqlFlavor, Secret, nothing_runs_here,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::runtime::DriverRuntime;
use crate::session::ProxyDial;

/// How long `--version` may take before a file is ignored.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// Every copy of `tool` found in the configured folder, on `PATH` and in the usual install
/// locations, with its version. Files that do not answer `--version` are left out.
pub async fn find_tools(rt: &DriverRuntime, tool: Tool, configured: Option<PathBuf>) -> Vec<Found> {
    let name = tool.file_name(cfg!(windows));
    let known = known_locations(Os::current());
    find(rt, name, known, configured, parse_version).await
}

/// [`find_tools`] for the MySQL or MariaDB programs. A program of the other one of the two, under
/// the same name, is left out.
pub async fn find_my_tools(
    rt: &DriverRuntime,
    flavor: MySqlFlavor,
    tool: MyTool,
    configured: Option<PathBuf>,
) -> Vec<Found> {
    let name = tool.file_name(flavor, cfg!(windows));
    let known = mysql_tools::known_locations(Os::current());
    find(rt, name, known, configured, move |text| {
        mysql_tools::parse_version(flavor, text)
    })
    .await
}

async fn find(
    rt: &DriverRuntime,
    name: String,
    known: &'static [&'static str],
    configured: Option<PathBuf>,
    parse: impl Fn(&str) -> Option<Version> + Send + Sync + 'static,
) -> Vec<Found> {
    let job = rt.spawn(async move {
        let dirs = tokio::task::spawn_blocking(move || {
            let path_env: Vec<PathBuf> = std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default();
            let known: Vec<PathBuf> = known.iter().flat_map(|p| expand(p)).collect();
            search_dirs(configured.as_deref(), &path_env, &known)
        })
        .await
        .unwrap_or_default();
        let mut out: Vec<Found> = Vec::new();
        for d in dirs {
            let path = d.join(&name);
            if !path.is_file() {
                continue;
            }
            // The same file reached through a link is listed once.
            let real = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if out
                .iter()
                .any(|f| std::fs::canonicalize(&f.path).unwrap_or_else(|_| f.path.clone()) == real)
            {
                continue;
            }
            if let Some(version) = version_of(&path, &parse).await {
                out.push(Found { path, version });
            }
        }
        out
    });
    job.await.unwrap_or_default()
}

/// A pattern with one `*` directory component, expanded by listing its parent.
fn expand(pattern: &str) -> Vec<PathBuf> {
    let Some(star) = pattern.find('*') else {
        return vec![PathBuf::from(pattern)];
    };
    let (head, tail) = pattern.split_at(star);
    let tail = &tail[1..];
    let sep = head.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let (dir, prefix) = head.split_at(sep);
    let (suffix, rest) = match tail.find(['/', '\\']) {
        Some(i) => (&tail[..i], &tail[i..]),
        None => (tail, ""),
    };
    let Ok(entries) = std::fs::read_dir(if dir.is_empty() { "." } else { dir }) else {
        return vec![];
    };
    let mut out: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            n.starts_with(prefix) && n.ends_with(suffix) && n.len() >= prefix.len() + suffix.len()
        })
        .map(|n| PathBuf::from(format!("{dir}{n}{rest}")))
        .collect();
    out.sort();
    out
}

/// A command for a program run behind the UI. On Windows a console program started by a desktop
/// app opens a console window of its own unless told not to.
fn background_command(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut command = tokio::process::Command::new(program);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    command
}

async fn version_of(path: &Path, parse: impl Fn(&str) -> Option<Version>) -> Option<Version> {
    let mut cmd = background_command(path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(VERSION_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    parse(&String::from_utf8_lossy(&out.stdout))
}

/// A tool to run.
#[derive(Debug, Clone)]
pub struct ToolCommand {
    pub program: PathBuf,
    /// The tool's own arguments (after the connection's).
    pub args: Vec<String>,
    /// Connect with this profile (and password); `None` for a tool that only reads a file
    /// (`pg_restore --list`).
    pub connection: Option<(ConnectionProfile, Option<Secret>)>,
    /// Keep standard output for the caller instead of streaming it as lines.
    pub capture_stdout: bool,
    /// SQL to send to the program's standard input (`psql -f -`); `None` gives it no input.
    pub script: Option<Script>,
}

/// SQL streamed into `psql`, without the statements an older server rejects ([`ScriptFilter`]).
#[derive(Debug, Clone)]
pub struct Script {
    pub source: ScriptSource,
    /// Send `BEGIN` first and `COMMIT` only once the whole script arrived. A script cut short
    /// (the source failed, the tool was stopped, SaveSlot quit) then never commits.
    pub single_transaction: bool,
}

#[derive(Debug, Clone)]
pub enum ScriptSource {
    File(PathBuf),
    /// A tool that writes the script on standard output (`pg_restore -f -`).
    Tool {
        program: PathBuf,
        args: Vec<String>,
    },
}

impl ToolCommand {
    /// Replace an argument (a placeholder for a file written when the run starts), wherever it
    /// is: the program's own arguments or those of the tool writing its script.
    pub fn replace_arg(&mut self, from: &str, to: &str) {
        let source = match &mut self.script {
            Some(Script {
                source: ScriptSource::Tool { args, .. },
                ..
            }) => Some(args),
            _ => None,
        };
        for a in self.args.iter_mut().chain(source.into_iter().flatten()) {
            if a == from {
                to.clone_into(a);
            }
        }
    }
}

type Connection = (ConnectionProfile, Option<Secret>);

/// Restore an archive: `pg_restore` connects and does it, or, with `through_psql` (see
/// [`saveslot_core::pg_tools::needs_script_restore`]), it writes SQL that `psql` runs.
pub fn restore_command(
    pg_restore: PathBuf,
    through_psql: Option<PathBuf>,
    options: &RestoreOptions,
    database: &str,
    connection: Connection,
) -> Result<ToolCommand, CoreError> {
    let Some(psql) = through_psql else {
        return Ok(ToolCommand {
            program: pg_restore,
            args: restore_args(options, database)?,
            connection: Some(connection),
            capture_stdout: false,
            script: None,
        });
    };
    Ok(ToolCommand {
        program: psql,
        args: psql_args(Path::new("-"), database, false),
        connection: Some(connection),
        capture_stdout: false,
        script: Some(Script {
            source: ScriptSource::Tool {
                program: pg_restore,
                args: restore_script_args(options)?,
            },
            single_transaction: options.single_transaction,
        }),
    })
}

/// Run a plain SQL file with `psql`. With `filter` (see
/// [`saveslot_core::pg_tools::needs_script_filter`]) SaveSlot reads the file and sends it, without
/// what the server would reject.
pub fn plain_restore_command(
    psql: PathBuf,
    input: &Path,
    filter: bool,
    single_transaction: bool,
    database: &str,
    connection: Connection,
) -> ToolCommand {
    let script = filter.then(|| Script {
        source: ScriptSource::File(input.to_path_buf()),
        single_transaction,
    });
    let args = if filter {
        psql_args(Path::new("-"), database, false)
    } else {
        psql_args(input, database, single_transaction)
    };
    ToolCommand {
        program: psql,
        args,
        connection: Some(connection),
        capture_stdout: false,
        script,
    }
}

/// What a running tool reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolEvent {
    /// A line of its output (standard error, or standard output when not captured).
    Line(String),
    Exit(ToolExit),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolExit {
    /// The exit code; `None` when it was killed or could not start.
    pub code: Option<i32>,
    /// Standard output, when captured.
    pub stdout: String,
    /// Why it could not run at all.
    pub error: Option<String>,
}

impl ToolExit {
    pub fn success(&self) -> bool {
        self.code == Some(0) && self.error.is_none()
    }
}

/// A running tool: read its events until `Exit`; `kill` stops it.
pub struct ToolProcess {
    events: mpsc::Receiver<ToolEvent>,
    kill: ToolKiller,
    pid: Option<u32>,
}

/// Stops a running tool from anywhere (a cancel button); cloneable and `Send`.
#[derive(Clone)]
pub struct ToolKiller(Arc<Mutex<Option<oneshot::Sender<()>>>>);

impl ToolKiller {
    pub fn kill(&self) {
        if let Some(k) = self.0.lock().ok().and_then(|mut k| k.take()) {
            let _ = k.send(());
        }
    }
}

impl ToolProcess {
    /// The next line or the exit; `None` after the exit.
    pub async fn next(&mut self) -> Option<ToolEvent> {
        self.events.recv().await
    }

    /// What has come already, without waiting.
    pub fn ready(&mut self) -> Option<ToolEvent> {
        self.events.try_recv().ok()
    }

    pub fn kill(&self) {
        self.kill.kill();
    }

    pub fn killer(&self) -> ToolKiller {
        self.kill.clone()
    }

    /// The operating system's process id, while it runs.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Drain the lines and return the exit.
    pub async fn wait(mut self) -> ToolExit {
        while let Some(e) = self.next().await {
            if let ToolEvent::Exit(x) = e {
                return x;
            }
        }
        ToolExit {
            code: None,
            stdout: String::new(),
            error: Some("the tool's runner stopped".into()),
        }
    }
}

/// How long the output of a program that has ended is still read. One it left running can hold
/// the output open for ever, or print for ever.
const LINGER: Duration = Duration::from_secs(2);

/// A program of the user's own (ADR-104). It gets no input and none of the variables a connection
/// could be made with.
#[derive(Debug, Clone)]
pub struct Program {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub folder: PathBuf,
    /// Keep standard output for the caller, up to this many bytes; one that writes more is
    /// stopped. `None` reports it as lines.
    pub keep: Option<usize>,
}

/// What [`run_program`] asks for beyond [`run_tool`].
#[derive(Default)]
struct Own {
    folder: Option<PathBuf>,
    linger: Option<Duration>,
    limit: Option<usize>,
}

/// Start `cmd` on the driver runtime.
pub async fn run_tool(rt: &DriverRuntime, cmd: ToolCommand) -> ToolProcess {
    start(rt, cmd, Own::default()).await
}

/// Start a program of the user's own on the driver runtime.
pub async fn run_program(rt: &DriverRuntime, p: Program) -> ToolProcess {
    let cmd = ToolCommand {
        program: p.program,
        args: p.args,
        connection: None,
        capture_stdout: p.keep.is_some(),
        script: None,
    };
    let own = Own {
        folder: Some(p.folder),
        linger: Some(LINGER),
        limit: p.keep,
    };
    start(rt, cmd, own).await
}

async fn start(rt: &DriverRuntime, cmd: ToolCommand, own: Own) -> ToolProcess {
    let (events_tx, events) = mpsc::channel(256);
    let (kill_tx, kill_rx) = oneshot::channel();
    let (pid_tx, pid_rx) = oneshot::channel();
    rt.spawn(supervise(cmd, own, events_tx, kill_rx, pid_tx));
    let pid = pid_rx.await.ok().flatten();
    ToolProcess {
        events,
        kill: ToolKiller(Arc::new(Mutex::new(Some(kill_tx)))),
        pid,
    }
}

async fn supervise(
    cmd: ToolCommand,
    own: Own,
    events: mpsc::Sender<ToolEvent>,
    kill: oneshot::Receiver<()>,
    pid: oneshot::Sender<Option<u32>>,
) {
    let fail = |e: String| ToolExit {
        code: None,
        stdout: String::new(),
        error: Some(e),
    };
    // A folder of DDL files has a host in its profile, but no server there.
    let folder = cmd.connection.as_ref().filter(|(p, _)| p.ddl.is_some());
    let prepared = match folder {
        Some((p, _)) => Err(nothing_runs_here(&p.name)),
        None => prepare(&cmd).await.map_err(|e| e.to_string()),
    };
    let prepared = match prepared {
        Ok(p) => p,
        Err(why) => {
            let _ = pid.send(None);
            let _ = events.send(ToolEvent::Exit(fail(why))).await;
            return;
        }
    };
    let mut command = background_command(&cmd.program);
    if let Some(folder) = &own.folder {
        // Asked here: the error of starting it would blame the program.
        if !tokio::fs::metadata(folder).await.is_ok_and(|m| m.is_dir()) {
            let _ = pid.send(None);
            let why = format!("the working folder {} does not exist", folder.display());
            let _ = events.send(ToolEvent::Exit(fail(why))).await;
            return;
        }
        command.current_dir(folder);
        for k in mysql_tools::CLEARED_ENV {
            command.env_remove(k);
        }
        if let Some(path) = longer_path(&cmd.program) {
            command.env("PATH", path);
        }
    }
    let stdin = if cmd.script.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    command
        .args(&prepared.args)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for k in prepared.cleared {
        command.env_remove(k);
    }
    command.envs(prepared.env.iter().map(|(k, v)| (k, v)));
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = pid.send(None);
            let msg = format!("{} could not be started: {e}", cmd.program.display());
            let _ = events.send(ToolEvent::Exit(fail(msg))).await;
            return;
        }
    };
    let _ = pid.send(child.id());
    let (full_tx, mut full) = oneshot::channel();
    let (reading, read_on) = watch::channel(ReadOn::Always);
    let stderr = child
        .stderr
        .take()
        .map(|e| tokio::spawn(lines(e, events.clone(), read_on.clone())));
    let stdout = child.stdout.take().map(|o| {
        if cmd.capture_stdout {
            tokio::spawn(collect(o, own.limit, full_tx, read_on))
        } else {
            let tx = events.clone();
            tokio::spawn(async move {
                lines(o, tx, read_on).await;
                Some(String::new())
            })
        }
    });
    let feeding = cmd
        .script
        .clone()
        .zip(child.stdin.take())
        .map(|(script, stdin)| tokio::spawn(feed(script, stdin, events.clone())));
    let mut kill = kill;
    let mut stopped = false;
    let mut failure = None;
    let mut unsent = false;
    if let Some(mut feeding) = feeding {
        tokio::select! {
            fed = &mut feeding => match fed {
                Ok(Fed::Complete) => {}
                // The program stopped reading: its exit code says why.
                Ok(Fed::Closed) => unsent = true,
                // Kill it before its input closes, so it never sees the end of a partial script.
                Ok(Fed::Failed(message, stdin)) => {
                    let _ = child.kill().await;
                    drop(stdin);
                    failure = Some(message);
                }
                Err(e) => {
                    let _ = child.kill().await;
                    failure = Some(format!("the script could not be sent: {e}"));
                }
            },
            _ = &mut kill => {
                let _ = child.kill().await;
                feeding.abort();
                stopped = true;
            }
        }
    }
    let status = if stopped || failure.is_some() {
        None
    } else {
        tokio::select! {
            s = child.wait() => s.ok(),
            _ = &mut kill => {
                let _ = child.kill().await;
                stopped = true;
                None
            }
            Ok(()) = &mut full => {
                let _ = child.kill().await;
                None
            }
        }
    };
    if unsent && status.is_some_and(|s| s.success()) {
        failure = Some("the program ended before the whole script was sent".into());
    }
    if let Some(linger) = own.linger {
        let _ = reading.send(ReadOn::Until(Instant::now() + linger));
    }
    let rest = async {
        if let Some(h) = stderr {
            let _ = h.await;
        }
        match stdout {
            Some(h) => h.await.unwrap_or_default(),
            None => Some(String::new()),
        }
    };
    tokio::pin!(rest);
    let out = tokio::select! {
        out = &mut rest => out,
        _ = &mut kill, if !stopped => {
            let _ = reading.send(ReadOn::No);
            rest.await
        }
    };
    if let (None, Some(limit)) = (&out, own.limit) {
        failure = Some(format!("it wrote more than {} of output", size(limit)));
    }
    // The pgpass file and the forwarder go now that nothing will connect any more.
    drop(prepared);
    let _ = events
        .send(ToolEvent::Exit(ToolExit {
            code: status.and_then(|s| s.code()),
            stdout: out.unwrap_or_default(),
            error: failure,
        }))
        .await;
}

/// How sending a script ended.
enum Fed {
    Complete,
    /// The receiving program closed its input.
    Closed,
    /// The script is incomplete; the input is still open so the receiver can be stopped first.
    Failed(String, ChildStdin),
}

async fn feed(script: Script, mut stdin: ChildStdin, events: mpsc::Sender<ToolEvent>) -> Fed {
    let mut source: Option<(String, Child)> = None;
    let mut reader: Box<dyn AsyncRead + Unpin + Send> = match &script.source {
        ScriptSource::File(path) => match tokio::fs::File::open(path).await {
            Ok(f) => Box::new(f),
            Err(e) => {
                let message = format!("{} could not be read: {e}", path.display());
                return Fed::Failed(message, stdin);
            }
        },
        ScriptSource::Tool { program, args } => {
            let mut command = background_command(program);
            command
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            for k in CLEARED_ENV {
                command.env_remove(k);
            }
            let name = program.file_name().map_or_else(
                || program.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            let mut child = match command.spawn() {
                Ok(c) => c,
                Err(e) => return Fed::Failed(format!("{name} could not be started: {e}"), stdin),
            };
            if let Some(err) = child.stderr.take() {
                let (reading, read_on) = watch::channel(ReadOn::Always);
                tokio::spawn(async move {
                    lines(err, events, read_on).await;
                    drop(reading);
                });
            }
            let Some(out) = child.stdout.take() else {
                return Fed::Failed(format!("{name} has no output"), stdin);
            };
            source = Some((name, child));
            Box::new(out)
        }
    };
    let mut reader = BufReader::with_capacity(64 * 1024, &mut reader);
    if script.single_transaction && stdin.write_all(b"BEGIN;\n").await.is_err() {
        return Fed::Closed;
    }
    let mut filter = ScriptFilter::default();
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => return Fed::Failed(format!("the script could not be read: {e}"), stdin),
        }
        if filter.keep(&line) && stdin.write_all(&line).await.is_err() {
            return Fed::Closed;
        }
    }
    if let Some((name, mut child)) = source {
        match child.wait().await {
            Ok(s) if s.success() => {}
            Ok(s) => {
                let code = s
                    .code()
                    .map_or_else(String::new, |c| format!(" (exit code {c})"));
                return Fed::Failed(
                    format!("{name} failed while writing the script{code}"),
                    stdin,
                );
            }
            Err(e) => return Fed::Failed(format!("{name} could not be waited for: {e}"), stdin),
        }
    }
    let end: &[u8] = if script.single_transaction {
        b"\nCOMMIT;\n"
    } else {
        b""
    };
    if stdin.write_all(end).await.is_err() || stdin.shutdown().await.is_err() {
        return Fed::Closed;
    }
    Fed::Complete
}

/// Whether a program's output is still read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadOn {
    /// To its end.
    Always,
    /// The program has ended.
    Until(Instant),
    No,
}

/// The next part of the output; `None` at its end, or when it is not read any further.
async fn part<'a, R: AsyncRead + Unpin>(
    r: &mut R,
    buffer: &'a mut [u8],
    read_on: &mut watch::Receiver<ReadOn>,
) -> Option<&'a [u8]> {
    loop {
        let now = *read_on.borrow_and_update();
        let end = match now {
            ReadOn::Always => None,
            ReadOn::Until(end) if Instant::now() < end => Some(end),
            ReadOn::Until(_) | ReadOn::No => return None,
        };
        tokio::select! {
            n = r.read(buffer) => {
                let n = n.ok().filter(|n| *n > 0)?;
                return buffer.get(..n);
            }
            changed = read_on.changed() => changed.ok()?,
            () = async {
                match end {
                    Some(end) => tokio::time::sleep_until(end).await,
                    None => std::future::pending().await,
                }
            } => return None,
        }
    }
}

/// A line longer than this is reported in pieces.
const LONGEST_LINE: usize = 64 * 1024;

/// Reports the output line by line. Bytes that are not UTF-8 are replaced: stopping at them would
/// leave the program waiting for somebody to read on.
async fn lines<R: AsyncRead + Unpin>(
    mut r: R,
    tx: mpsc::Sender<ToolEvent>,
    mut read_on: watch::Receiver<ReadOn>,
) {
    let mut buffer = vec![0; 16 * 1024];
    let mut line: Vec<u8> = Vec::new();
    while let Some(bytes) = part(&mut r, &mut buffer, &mut read_on).await {
        for piece in bytes.split_inclusive(|b| *b == b'\n') {
            line.extend_from_slice(piece);
            let end = match line.as_slice() {
                [.., b'\n'] => line.len(),
                whole if whole.len() >= LONGEST_LINE => char_end(whole),
                _ => continue,
            };
            let rest = line.split_off(end);
            // Nobody may listen any more: reading on keeps the tool from waiting on a full pipe.
            let _ = tx.send(ToolEvent::Line(line_text(&line))).await;
            line = rest;
        }
    }
    if !line.is_empty() {
        let _ = tx.send(ToolEvent::Line(line_text(&line))).await;
    }
}

/// The end of the last whole character of `bytes`.
fn char_end(bytes: &[u8]) -> usize {
    match std::str::from_utf8(bytes) {
        Err(e) if e.error_len().is_none() && e.valid_up_to() > 0 => e.valid_up_to(),
        _ => bytes.len(),
    }
}

fn line_text(line: &[u8]) -> String {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    String::from_utf8_lossy(line).into_owned()
}

/// Keeps the output; `None` when it is more than `limit`, which `full` tells at once.
async fn collect<R: AsyncRead + Unpin>(
    mut r: R,
    limit: Option<usize>,
    full: oneshot::Sender<()>,
    mut read_on: watch::Receiver<ReadOn>,
) -> Option<String> {
    let mut buffer = vec![0; 64 * 1024];
    let mut out = Vec::new();
    while let Some(bytes) = part(&mut r, &mut buffer, &mut read_on).await {
        out.extend_from_slice(bytes);
        if limit.is_some_and(|limit| out.len() > limit) {
            let _ = full.send(());
            return None;
        }
    }
    Some(String::from_utf8_lossy(&out).into_owned())
}

fn size(bytes: usize) -> String {
    match bytes >> 20 {
        0 => format!("{bytes} bytes"),
        mib => format!("{mib} MiB"),
    }
}

/// Where a program is: `program` is a full path, or a name looked for in `path` and then in the
/// usual places, since an app started from the desktop often has a short `PATH`. Entries that are
/// not full paths are left out, so nothing in the current folder is ever taken for a program.
/// Looks at files.
pub fn find_program(program: &str, path: &[PathBuf]) -> Option<PathBuf> {
    let program = Path::new(program.trim());
    if program.is_absolute() {
        return is_program(program).then(|| program.to_path_buf());
    }
    let name = program.file_name().filter(|n| *n == program.as_os_str())?;
    let usual = USUAL_PLACES.map(PathBuf::from);
    let endings = endings(program, cfg!(windows));
    search_dirs(None, path, &usual)
        .into_iter()
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| {
            endings.iter().map(move |ending| {
                let mut file = name.to_os_string();
                file.push(ending);
                dir.join(file)
            })
        })
        .find(|file| is_program(file))
}

/// What a name can have after it on disk. Windows runs files by their ending, and people leave it
/// out: also of a name with a dot in it, such as `python3.11`.
fn endings(program: &Path, windows: bool) -> &'static [&'static str] {
    let ending = program.extension().and_then(|e| e.to_str());
    let runs = |e: &str| {
        ["exe", "com", "cmd", "bat"]
            .iter()
            .any(|r| e.eq_ignore_ascii_case(r))
    };
    match ending {
        _ if !windows => &[""],
        Some(e) if runs(e) => &[""],
        _ => &[".exe", ".cmd", ".bat"],
    }
}

#[cfg(windows)]
const USUAL_PLACES: [&str; 0] = [];
#[cfg(not(windows))]
const USUAL_PLACES: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"];

/// `PATH` with the folder of `program` and the usual places at its end: a script that was found
/// there often needs its neighbours, such as `node`.
fn longer_path(program: &Path) -> Option<OsString> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let more = program.parent().map(Path::to_path_buf);
    for dir in more.into_iter().chain(USUAL_PLACES.map(PathBuf::from)) {
        if dir.is_absolute() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).ok()
}

fn is_program(file: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(file) else {
        return false;
    };
    #[cfg(unix)]
    let runs = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
    #[cfg(not(unix))]
    let runs = true;
    meta.is_file() && runs
}

/// The arguments and environment of one run, and what must live as long as it does.
struct Prepared {
    args: Vec<String>,
    env: Vec<(String, String)>,
    /// Variables the program must not inherit.
    cleared: &'static [&'static str],
    /// Deleted on drop.
    _pgpass: Option<tempfile::NamedTempFile>,
    /// The folder of the MySQL option file; deleted on drop.
    _option_dir: Option<tempfile::TempDir>,
    /// The local forwarder of a proxied connection; stops on drop.
    forwarder: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(f) = &self.forwarder {
            f.abort();
        }
    }
}

async fn prepare(cmd: &ToolCommand) -> Result<Prepared, CoreError> {
    let mut prepared = Prepared {
        args: Vec::new(),
        env: Vec::new(),
        cleared: CLEARED_ENV,
        _pgpass: None,
        _option_dir: None,
        forwarder: None,
    };
    let Some((profile, password)) = &cmd.connection else {
        prepared.args = cmd.args.clone();
        return Ok(prepared);
    };
    let local_port = match ProxyDial::from_profile(profile) {
        Some(dial) => {
            let io = |e| CoreError::Invalid(format!("a local port for the proxy: {e}"));
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                .await
                .map_err(io)?;
            let port = listener.local_addr().map_err(io)?.port();
            prepared.forwarder = Some(tokio::spawn(forward(listener, dial)));
            Some(port)
        }
        None => None,
    };
    let flavor = match profile.engine {
        EngineKind::MySql => Some(MySqlFlavor::MySql),
        EngineKind::MariaDb => Some(MySqlFlavor::MariaDb),
        _ => None,
    };
    if let Some(flavor) = flavor {
        let (dir, file) = option_file(&profile.user, password.as_ref())?;
        prepared
            .args
            .push(format!("--defaults-file={}", file.display()));
        prepared
            .args
            .extend(mysql_tools::connection_args(profile, flavor, local_port)?);
        prepared.args.extend(cmd.args.iter().cloned());
        // A saved `mysql_config_editor` login would replace the profile's account.
        let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
        prepared
            .env
            .push((mysql_tools::LOGIN_FILE_ENV.into(), nowhere.into()));
        prepared.cleared = mysql_tools::CLEARED_ENV;
        prepared._option_dir = Some(dir);
        return Ok(prepared);
    }
    let mut conn = ToolConn::of(profile, &profile.database);
    if let Some(port) = local_port {
        conn.hostaddr = Some("127.0.0.1".into());
        conn.port = port;
    }
    prepared.env = conn.env();
    if let Some(p) = password {
        let file = pgpass_file(p)?;
        prepared.env.push((
            "PGPASSFILE".into(),
            file.path().to_string_lossy().into_owned(),
        ));
        prepared._pgpass = Some(file);
    }
    prepared.args = conn.args();
    prepared.args.extend(cmd.args.iter().cloned());
    Ok(prepared)
}

/// The account in an option file readable by this user only, in a new folder of its own.
fn option_file(
    user: &str,
    password: Option<&Secret>,
) -> Result<(tempfile::TempDir, PathBuf), CoreError> {
    use std::io::Write;
    let io = |e: std::io::Error| CoreError::Invalid(format!("the temporary option file: {e}"));
    let dir = tempfile::Builder::new()
        .prefix("saveslot-my-")
        .tempdir()
        .map_err(io)?;
    let path = dir.path().join("client.cnf");
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).map_err(io)?;
        open.mode(0o600);
    }
    let mut f = open.open(&path).map_err(io)?;
    f.write_all(mysql_tools::option_file(user, password.map(Secret::expose)).as_bytes())
        .map_err(io)?;
    f.flush().map_err(io)?;
    Ok((dir, path))
}

/// A temporary pgpass file holding `password`, readable by this user only.
fn pgpass_file(password: &Secret) -> Result<tempfile::NamedTempFile, CoreError> {
    use std::io::Write;
    let io = |e: std::io::Error| CoreError::Invalid(format!("the temporary password file: {e}"));
    let mut f = tempfile::Builder::new()
        .prefix("saveslot-pgpass-")
        .tempfile()
        .map_err(io)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // tempfile already creates 0600; libpq refuses a group- or world-readable file, so make
        // sure of it.
        std::fs::set_permissions(f.path(), std::fs::Permissions::from_mode(0o600)).map_err(io)?;
    }
    f.write_all(pgpass_line(password.expose()).as_bytes())
        .map_err(io)?;
    f.flush().map_err(io)?;
    Ok(f)
}

/// Accept the tool's connections on `listener` and tunnel each through the proxy.
async fn forward(listener: tokio::net::TcpListener, dial: ProxyDial) {
    while let Ok((mut inbound, _)) = listener.accept().await {
        let dial = dial.clone();
        tokio::spawn(async move {
            if let Ok(mut outbound) = dial.dial().await {
                let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_finds_a_name_without_its_ending() {
        const ANY: &[&str] = &[".exe", ".cmd", ".bat"];
        for (name, expected) in [
            ("tidy", ANY),
            ("python3.11", ANY),
            ("tidy.exe", &[""]),
            ("Tidy.CMD", &[""]),
        ] {
            assert_eq!(endings(Path::new(name), true), expected, "{name}");
            assert_eq!(endings(Path::new(name), false), [""], "{name}");
        }
    }

    #[test]
    fn a_star_matches_one_directory_level() {
        let dir = tempfile::tempdir().unwrap();
        for v in ["16", "18", "x"] {
            std::fs::create_dir_all(dir.path().join(format!("pg-{v}/bin"))).unwrap();
        }
        std::fs::create_dir_all(dir.path().join("other")).unwrap();
        let pattern = format!("{}/pg-*/bin", dir.path().display());
        let got = expand(&pattern);
        assert_eq!(got.len(), 3);
        assert!(got[0].ends_with("pg-16/bin"));
        assert_eq!(expand("/no/star"), vec![PathBuf::from("/no/star")]);
    }

    #[cfg(unix)]
    #[test]
    fn the_password_file_is_private_and_escaped() {
        use std::os::unix::fs::PermissionsExt;
        let f = pgpass_file(&Secret::new("p:w")).unwrap();
        let mode = std::fs::metadata(f.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(
            std::fs::read_to_string(f.path()).unwrap(),
            "*:*:*:*:p\\:w\n"
        );
        let path = f.path().to_owned();
        drop(f);
        assert!(!path.exists(), "deleted when dropped");
    }

    #[cfg(unix)]
    #[test]
    fn a_fake_tool_is_found_run_and_killed() {
        let rt = DriverRuntime::new(1).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("pg_dump");
        write_script(
            &tool,
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'pg_dump (PostgreSQL) 16.4'; exit 0; fi\n\
             echo \"args: $*\" >&2\necho \"pass: $(cat \"$PGPASSFILE\")\" >&2\necho out\nexit 3\n",
        );
        let found = block_on(find_tools(&rt, Tool::PgDump, Some(dir.path().to_owned())));
        assert_eq!(found[0].path, tool);
        assert_eq!(found[0].version.major, 16);
        let mut p = ConnectionProfile::new("t");
        p.host = "db".into();
        p.user = "u".into();
        let exit = block_on(async {
            run_tool(
                &rt,
                ToolCommand {
                    program: tool.clone(),
                    args: vec!["--schema-only".into()],
                    connection: Some((p.clone(), Some(Secret::new("s3cret")))),
                    capture_stdout: false,
                    script: None,
                },
            )
            .await
            .wait()
            .await
        });
        assert_eq!(exit.code, Some(3));
        let mut proc = block_on(run_tool(
            &rt,
            ToolCommand {
                program: tool.clone(),
                args: vec![],
                connection: Some((p, Some(Secret::new("s3cret")))),
                capture_stdout: false,
                script: None,
            },
        ));
        let mut lines = Vec::new();
        block_on(async {
            while let Some(e) = proc.next().await {
                match e {
                    ToolEvent::Line(l) => lines.push(l),
                    ToolEvent::Exit(_) => break,
                }
            }
        });
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("args: --host db --port 5432 --username u --no-password")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l == "pass: *:*:*:*:s3cret"),
            "{lines:?}"
        );
        assert!(
            !lines
                .iter()
                .any(|l| l.starts_with("args") && l.contains("s3cret"))
        );
        assert!(lines.contains(&"out".to_owned()));
        // A tool that is not there fails with a message.
        let exit = block_on(async {
            run_tool(
                &rt,
                ToolCommand {
                    program: dir.path().join("missing"),
                    args: vec![],
                    connection: None,
                    capture_stdout: true,
                    script: None,
                },
            )
            .await
            .wait()
            .await
        });
        assert!(
            exit.error
                .is_some_and(|e| e.contains("could not be started"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_script_is_committed_only_when_all_of_it_arrived() {
        let rt = DriverRuntime::new(1).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let path = dir.path().join(name);
            write_script(&path, &format!("#!/bin/sh\n{body}\n"));
            path
        };
        let received = dir.path().join("received");
        let psql = script("psql", &format!("cat > {}", received.display()));
        let run = |source: PathBuf| {
            block_on(async {
                run_tool(
                    &rt,
                    ToolCommand {
                        program: psql.clone(),
                        args: vec![],
                        connection: None,
                        capture_stdout: false,
                        script: Some(Script {
                            source: ScriptSource::Tool {
                                program: source,
                                args: vec![],
                            },
                            single_transaction: true,
                        }),
                    },
                )
                .await
                .wait()
                .await
            })
        };
        let good = script(
            "good",
            "echo 'SET transaction_timeout = 0;'; echo 'CREATE TABLE t();'",
        );
        let exit = run(good);
        assert!(exit.success(), "{exit:?}");
        assert_eq!(
            std::fs::read_to_string(&received).unwrap(),
            "BEGIN;\nCREATE TABLE t();\n\nCOMMIT;\n"
        );
        std::fs::remove_file(&received).unwrap();
        let cut = script("cut", "echo 'CREATE TABLE half();'; sleep 0.3; exit 1");
        let exit = run(cut);
        assert!(!exit.success(), "{exit:?}");
        assert!(
            exit.error
                .as_deref()
                .is_some_and(|e| e.contains("cut failed")),
            "{exit:?}"
        );
        let got = std::fs::read_to_string(&received).unwrap_or_default();
        assert!(!got.contains("COMMIT"), "{got}");
    }

    /// Write an executable script from a child process. Were this process to open the file for
    /// writing, a program started by another test at that moment would inherit the handle until
    /// its `exec`, and Linux refuses to run a file that is open for writing (`ETXTBSY`).
    #[cfg(unix)]
    fn write_script(path: &Path, text: &str) {
        let status = std::process::Command::new("/bin/sh")
            .args(["-c", r#"printf '%s' "$1" > "$0" && chmod 755 "$0""#])
            .arg(path)
            .arg(text)
            .status()
            .unwrap();
        assert!(status.success(), "{} was not written", path.display());
    }

    /// The tests' executor: the futures above only wait on the driver runtime's channels.
    #[cfg(unix)]
    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(f)
    }
}
