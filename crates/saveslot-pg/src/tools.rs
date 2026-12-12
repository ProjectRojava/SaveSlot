//! Running `pg_dump`, `pg_restore` and `psql` (Phase 13g, ADR-051): finding them, asking their
//! version, and running one with a profile's connection settings on the driver runtime
//! (`tokio::process`), its output streamed line by line.
//!
//! The password goes into a temporary pgpass file (`0600`, deleted when the process ends) named
//! by `PGPASSFILE`, never into the arguments or the environment, where other users could read
//! them (`/proc/<pid>/cmdline`). A connection through a proxy gets a local forwarder: the tool
//! connects to `127.0.0.1` (`PGHOSTADDR`) while TLS still checks the real host name.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use saveslot_core::pg_tools::{
    CLEARED_ENV, Found, Os, Tool, ToolConn, known_locations, parse_version, pgpass_line,
    search_dirs,
};
use saveslot_core::{ConnectionProfile, CoreError, Secret};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::{mpsc, oneshot};

use crate::runtime::DriverRuntime;
use crate::session::ProxyDial;

/// How long `--version` may take before a file is ignored.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// Every copy of `tool` found in the configured folder, on `PATH` and in the usual install
/// locations, with its version. Files that do not answer `--version` are left out.
pub async fn find_tools(rt: &DriverRuntime, tool: Tool, configured: Option<PathBuf>) -> Vec<Found> {
    let job = rt.spawn(async move {
        let dirs = tokio::task::spawn_blocking(move || {
            let path_env: Vec<PathBuf> = std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect())
                .unwrap_or_default();
            let known: Vec<PathBuf> = known_locations(Os::current())
                .iter()
                .flat_map(|p| expand(p))
                .collect();
            search_dirs(configured.as_deref(), &path_env, &known)
        })
        .await
        .unwrap_or_default();
        let name = tool.file_name(cfg!(windows));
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
            if let Some(version) = version_of(&path).await {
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

async fn version_of(path: &Path) -> Option<saveslot_core::pg_tools::Version> {
    let mut cmd = tokio::process::Command::new(path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(VERSION_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    parse_version(&String::from_utf8_lossy(&out.stdout))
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

/// Start `cmd` on the driver runtime.
pub async fn run_tool(rt: &DriverRuntime, cmd: ToolCommand) -> ToolProcess {
    let (events_tx, events) = mpsc::channel(256);
    let (kill_tx, kill_rx) = oneshot::channel();
    let (pid_tx, pid_rx) = oneshot::channel();
    rt.spawn(supervise(cmd, events_tx, kill_rx, pid_tx));
    let pid = pid_rx.await.ok().flatten();
    ToolProcess {
        events,
        kill: ToolKiller(Arc::new(Mutex::new(Some(kill_tx)))),
        pid,
    }
}

async fn supervise(
    cmd: ToolCommand,
    events: mpsc::Sender<ToolEvent>,
    kill: oneshot::Receiver<()>,
    pid: oneshot::Sender<Option<u32>>,
) {
    let fail = |e: String| ToolExit {
        code: None,
        stdout: String::new(),
        error: Some(e),
    };
    let prepared = match prepare(&cmd).await {
        Ok(p) => p,
        Err(e) => {
            let _ = pid.send(None);
            let _ = events.send(ToolEvent::Exit(fail(e.to_string()))).await;
            return;
        }
    };
    let mut command = tokio::process::Command::new(&cmd.program);
    command
        .args(&prepared.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for k in CLEARED_ENV {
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
    let stderr = child
        .stderr
        .take()
        .map(|e| tokio::spawn(lines(e, events.clone())));
    let stdout = child.stdout.take().map(|o| {
        if cmd.capture_stdout {
            tokio::spawn(collect(o))
        } else {
            let tx = events.clone();
            tokio::spawn(async move {
                lines(o, tx).await;
                String::new()
            })
        }
    });
    let status = tokio::select! {
        s = child.wait() => s.ok(),
        _ = kill => {
            let _ = child.kill().await;
            None
        }
    };
    if let Some(h) = stderr {
        let _ = h.await;
    }
    let out = match stdout {
        Some(h) => h.await.unwrap_or_default(),
        None => String::new(),
    };
    // The pgpass file and the forwarder go now that nothing will connect any more.
    drop(prepared);
    let _ = events
        .send(ToolEvent::Exit(ToolExit {
            code: status.and_then(|s| s.code()),
            stdout: out,
            error: None,
        }))
        .await;
}

async fn lines<R: AsyncRead + Unpin>(r: R, tx: mpsc::Sender<ToolEvent>) {
    let mut lines = BufReader::new(r).lines();
    while let Ok(Some(l)) = lines.next_line().await {
        if tx.send(ToolEvent::Line(l)).await.is_err() {
            // Nobody listens any more: keep reading so the tool is not blocked on a full pipe.
            continue;
        }
    }
}

async fn collect<R: AsyncRead + Unpin>(r: R) -> String {
    use tokio::io::AsyncReadExt;
    let mut out = Vec::new();
    let mut r = r;
    let _ = r.read_to_end(&mut out).await;
    String::from_utf8_lossy(&out).into_owned()
}

/// The arguments and environment of one run, and what must live as long as it does.
struct Prepared {
    args: Vec<String>,
    env: Vec<(String, String)>,
    /// Deleted on drop.
    _pgpass: Option<tempfile::NamedTempFile>,
    /// The local forwarder of a proxied connection; stops on drop.
    _forwarder: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if let Some(f) = &self._forwarder {
            f.abort();
        }
    }
}

async fn prepare(cmd: &ToolCommand) -> Result<Prepared, CoreError> {
    let Some((profile, password)) = &cmd.connection else {
        return Ok(Prepared {
            args: cmd.args.clone(),
            env: vec![],
            _pgpass: None,
            _forwarder: None,
        });
    };
    let mut conn = ToolConn::of(profile, &profile.database);
    let mut forwarder = None;
    if let Some(dial) = ProxyDial::from_profile(profile) {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| CoreError::Invalid(format!("a local port for the proxy: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| CoreError::Invalid(format!("a local port for the proxy: {e}")))?
            .port();
        conn.hostaddr = Some("127.0.0.1".into());
        conn.port = port;
        forwarder = Some(tokio::spawn(forward(listener, dial)));
    }
    let mut env = conn.env();
    let pgpass = match password {
        Some(p) => {
            let file = pgpass_file(p)?;
            env.push((
                "PGPASSFILE".into(),
                file.path().to_string_lossy().into_owned(),
            ));
            Some(file)
        }
        None => None,
    };
    let mut args = conn.args();
    args.extend(cmd.args.iter().cloned());
    Ok(Prepared {
        args,
        env,
        _pgpass: pgpass,
        _forwarder: forwarder,
    })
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
        use std::os::unix::fs::PermissionsExt;
        let rt = DriverRuntime::new(1).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("pg_dump");
        std::fs::write(
            &tool,
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'pg_dump (PostgreSQL) 16.4'; exit 0; fi\n\
             echo \"args: $*\" >&2\necho \"pass: $(cat \"$PGPASSFILE\")\" >&2\necho out\nexit 3\n",
        )
        .unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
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

    /// The tests' executor: the futures above only wait on the driver runtime's channels.
    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(f)
    }
}
