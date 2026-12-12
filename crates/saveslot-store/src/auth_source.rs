//! Resolving a profile's password from where it is kept: `~/.pgpass`, an environment variable or
//! a command. The secret is returned and nothing else: no value, command output or file content is
//! ever logged or put in an error message.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use saveslot_core::{AuthSource, ConnectionProfile, Secret, find_password, parse_pgpass};

/// How long a password command may run.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
/// More output than this is not a password.
const MAX_OUTPUT: u64 = 64 * 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuthError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Failed(String),
}

/// Where libpq looks for the password file: `PGPASSFILE`, else `~/.pgpass` (`%APPDATA%\postgresql\pgpass.conf` on Windows).
pub fn pgpass_path(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(p) = env("PGPASSFILE").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let dirs = directories::BaseDirs::new()?;
    if cfg!(windows) {
        Some(dirs.data_dir().join("postgresql").join("pgpass.conf"))
    } else {
        Some(dirs.home_dir().join(".pgpass"))
    }
}

/// Resolve with the process environment.
pub fn resolve_external(p: &ConnectionProfile) -> Result<Secret, AuthError> {
    resolve_with(p, &|k| std::env::var(k).ok())
}

/// Resolve with an injectable environment (tests). Only `PgPass`, `EnvVar` and `Command` are
/// resolved here; the other sources are interactive or keychain based.
pub fn resolve_with(
    p: &ConnectionProfile,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Secret, AuthError> {
    match &p.auth_source {
        AuthSource::PgPass => from_pgpass(p, env),
        AuthSource::EnvVar { name } => match env(name) {
            Some(v) if !v.is_empty() => Ok(Secret::new(v)),
            Some(_) => Err(AuthError::NotFound(format!(
                "the environment variable {name} is empty"
            ))),
            None => Err(AuthError::NotFound(format!(
                "the environment variable {name} is not set"
            ))),
        },
        AuthSource::Command { program, args } => run_command(program, args, COMMAND_TIMEOUT),
        other => Err(AuthError::Failed(format!(
            "“{}” is not resolved automatically",
            other.label()
        ))),
    }
}

fn from_pgpass(
    p: &ConnectionProfile,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Secret, AuthError> {
    let path = pgpass_path(env)
        .ok_or_else(|| AuthError::Failed("cannot work out where the password file is".into()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.permissions().mode() & 0o077 != 0
        {
            // libpq ignores such a file too; a password file other users can read is not secret.
            return Err(AuthError::Failed(format!(
                "{} is readable by other users. Run: chmod 0600 {}",
                path.display(),
                path.display()
            )));
        }
    }
    let text = std::fs::read_to_string(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AuthError::NotFound(format!(
                "the password file {} does not exist",
                path.display()
            ))
        } else {
            AuthError::Failed(format!("cannot read {}: {e}", path.display()))
        }
    })?;
    let entries = parse_pgpass(&text);
    find_password(&entries, &p.host, p.port, &p.database, &p.user)
        .map(Secret::new)
        .ok_or_else(|| {
            AuthError::NotFound(format!(
                "no line in {} matches {}:{}:{}:{}",
                path.display(),
                p.host,
                p.port,
                p.database,
                p.user
            ))
        })
}

/// Run `program args…` without a shell; the trimmed single-line stdout is the password.
/// stderr is discarded and the output never appears in an error.
pub fn run_command(program: &str, args: &[String], timeout: Duration) -> Result<Secret, AuthError> {
    let mut command = Command::new(program);
    // A desktop app has no console, so Windows would open one for the command.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AuthError::Failed(format!("could not start `{program}`: {e}")))?;
    let mut out = child.stdout.take().expect("stdout was piped");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.by_ref().take(MAX_OUTPUT).read_to_end(&mut buf);
        buf
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AuthError::Failed(format!(
                    "`{program}` did not finish within {} s",
                    timeout.as_secs()
                )));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(AuthError::Failed(format!("waiting for `{program}`: {e}"))),
        }
    };
    let bytes = reader.join().unwrap_or_default();
    if !status.success() {
        return Err(AuthError::Failed(format!(
            "`{program}` failed ({status}); its output is not shown"
        )));
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim();
    if text.is_empty() {
        return Err(AuthError::Failed(format!("`{program}` printed nothing")));
    }
    if text.contains('\n') {
        return Err(AuthError::Failed(format!(
            "`{program}` printed several lines; expected just the password"
        )));
    }
    Ok(Secret::new(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(src: AuthSource) -> ConnectionProfile {
        let mut p = ConnectionProfile::new("t");
        p.host = "db.example.com".into();
        p.port = 5432;
        p.database = "app".into();
        p.user = "alice".into();
        p.auth_source = src;
        p
    }

    #[test]
    fn environment_variable() {
        let p = profile(AuthSource::EnvVar {
            name: "DB_PW".into(),
        });
        let env = |k: &str| (k == "DB_PW").then(|| "from-env".to_owned());
        assert_eq!(resolve_with(&p, &env).unwrap().expose(), "from-env");
        let none = |_: &str| None;
        assert!(
            matches!(resolve_with(&p, &none), Err(AuthError::NotFound(m)) if m.contains("DB_PW"))
        );
        let empty = |_: &str| Some(String::new());
        assert!(resolve_with(&p, &empty).is_err());
    }

    #[test]
    fn interactive_sources_are_not_resolved_here() {
        let none = |_: &str| None;
        for s in [
            AuthSource::Keychain,
            AuthSource::AskEveryTime,
            AuthSource::RememberUntilRestart,
        ] {
            assert!(matches!(
                resolve_with(&profile(s), &none),
                Err(AuthError::Failed(_))
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn pgpass_honours_the_environment_and_file_permissions() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("pgpass");
        std::fs::write(&f, "# c\n*:*:app:alice:the-pw\nother:*:*:*:no\n").unwrap();
        let path = f.to_string_lossy().into_owned();
        let env = move |k: &str| (k == "PGPASSFILE").then(|| path.clone());
        let p = profile(AuthSource::PgPass);
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = resolve_with(&p, &env).unwrap_err();
        assert!(e.to_string().contains("chmod 0600"), "{e}");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(resolve_with(&p, &env).unwrap().expose(), "the-pw");
        let mut other = p.clone();
        other.user = "mallory".into();
        assert!(
            matches!(resolve_with(&other, &env), Err(AuthError::NotFound(m)) if m.contains("no line"))
        );
        let missing = |k: &str| (k == "PGPASSFILE").then(|| "/nonexistent/pgpass".to_owned());
        assert!(matches!(
            resolve_with(&p, &missing),
            Err(AuthError::NotFound(_))
        ));
    }

    #[cfg(unix)]
    fn sh(script: &str) -> (String, Vec<String>) {
        ("sh".into(), vec!["-c".into(), script.into()])
    }

    #[cfg(unix)]
    #[test]
    fn a_command_prints_the_password() {
        let (program, args) = sh("echo '  hunter2  '");
        let p = profile(AuthSource::Command { program, args });
        assert_eq!(resolve_with(&p, &|_| None).unwrap().expose(), "hunter2");
    }

    #[cfg(unix)]
    #[test]
    fn command_output_never_appears_in_errors() {
        let secret = "TOPSECRET-VALUE";
        for script in [
            format!("echo {secret}; exit 3"),
            format!("echo {secret}; echo {secret}"),
            format!("echo {secret} >&2; exit 1"),
        ] {
            let (program, args) = sh(&script);
            let e = run_command(&program, &args, COMMAND_TIMEOUT);
            if let Err(e) = e {
                assert!(!format!("{e} {e:?}").contains(secret), "{script}: {e}");
            } else {
                panic!("{script} should fail");
            }
        }
        let (program, args) = sh("true");
        assert!(
            run_command(&program, &args, COMMAND_TIMEOUT)
                .unwrap_err()
                .to_string()
                .contains("nothing")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_command_is_killed_at_the_timeout() {
        let (program, args) = sh("sleep 30; echo late");
        let t = Instant::now();
        let e = run_command(&program, &args, Duration::from_millis(300)).unwrap_err();
        assert!(e.to_string().contains("did not finish"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_missing_program_is_a_clear_error_and_no_shell_is_involved() {
        let e = run_command("saveslot-no-such-program-xyz", &[], COMMAND_TIMEOUT).unwrap_err();
        assert!(e.to_string().contains("could not start"), "{e}");
        // Shell syntax is just text: this looks for a program literally named `a;b`.
        assert!(run_command("a;b", &[], COMMAND_TIMEOUT).is_err());
    }
}
