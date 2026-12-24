//! Resolving a profile's password from where it is kept: `~/.pgpass`, `~/.my.cnf`, an environment
//! variable or a command. The secret is returned and nothing else: no value, command output or file content is
//! ever logged or put in an error message.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use saveslot_core::{
    AuthSource, ConnectionProfile, MyCnf, Secret, find_password, parse_my_cnf, parse_pgpass,
};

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

/// Where the MySQL and MariaDB clients keep per-user options: `.my.cnf` in the home directory.
pub fn my_cnf_path(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let home = env(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(|| directories::BaseDirs::new().map(|d| d.home_dir().to_owned()))?;
    Some(home.join(".my.cnf"))
}

/// More than this is not an option file.
const MAX_OPTION_FILE: u64 = 1024 * 1024;

/// An option file from disk, or for a directory the names of the files in it. A file every user
/// may write is not read, as the `mysql` client does not: anyone could point it at their own host.
fn read_option_file(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if world_writable(&meta) {
        return None;
    }
    if meta.is_dir() {
        let names: Vec<String> = std::fs::read_dir(path)
            .ok()?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        return Some(names.join("\n"));
    }
    if meta.len() > MAX_OPTION_FILE {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

#[cfg(unix)]
fn world_writable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    meta.permissions().mode() & 0o002 != 0
}

#[cfg(not(unix))]
fn world_writable(_: &std::fs::Metadata) -> bool {
    false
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
    resolve_with_files(p, env, &read_option_file)
}

/// [`resolve_with`] with an injectable reader for option files (tests).
fn resolve_with_files(
    p: &ConnectionProfile,
    env: &dyn Fn(&str) -> Option<String>,
    files: &dyn Fn(&Path) -> Option<String>,
) -> Result<Secret, AuthError> {
    match &p.auth_source {
        AuthSource::MyCnf => from_my_cnf(p, env, files),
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

/// The options `~/.my.cnf` gives (and what it includes), for the connection test to list what
/// SaveSlot ignores. `Ok` only when the file exists.
pub fn read_my_cnf(env: &dyn Fn(&str) -> Option<String>) -> Result<MyCnf, AuthError> {
    read_my_cnf_with(env, &read_option_file)
}

fn read_my_cnf_with(
    env: &dyn Fn(&str) -> Option<String>,
    files: &dyn Fn(&Path) -> Option<String>,
) -> Result<MyCnf, AuthError> {
    let path = my_cnf_path(env)
        .ok_or_else(|| AuthError::Failed("cannot work out where ~/.my.cnf is".into()))?;
    #[cfg(unix)]
    if let Ok(meta) = std::fs::metadata(&path)
        && world_writable(&meta)
    {
        return Err(AuthError::Failed(format!(
            "{} is writable by every user, so it is not used. Run: chmod go-w {}",
            path.display(),
            path.display()
        )));
    }
    if files(&path).is_none() {
        return Err(AuthError::NotFound(format!(
            "the option file {} does not exist or cannot be read",
            path.display()
        )));
    }
    Ok(parse_my_cnf(files, &path))
}

/// The password `~/.my.cnf` gives this profile. A file that names another user or host is not
/// this profile's: its password would go to a server it was not meant for.
fn from_my_cnf(
    p: &ConnectionProfile,
    env: &dyn Fn(&str) -> Option<String>,
    files: &dyn Fn(&Path) -> Option<String>,
) -> Result<Secret, AuthError> {
    let cnf = read_my_cnf_with(env, files)?;
    if let Some(user) = cnf.user.as_deref().filter(|u| *u != p.user) {
        return Err(AuthError::NotFound(format!(
            "~/.my.cnf is for the user {user}, and this profile uses {}",
            p.user
        )));
    }
    if let Some(host) = cnf
        .host
        .as_deref()
        .filter(|h| !h.eq_ignore_ascii_case(&p.host))
    {
        return Err(AuthError::NotFound(format!(
            "~/.my.cnf is for the host {host}, and this profile uses {}",
            p.host
        )));
    }
    cnf.password
        .filter(|pw| !pw.is_empty())
        .map(Secret::new)
        .ok_or_else(|| AuthError::NotFound("there is no password in ~/.my.cnf".into()))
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

    /// An in-memory option-file system for the `~/.my.cnf` tests.
    fn cnf_files<'a>(
        files: &'a [(&'a str, &'a str)],
    ) -> impl Fn(&std::path::Path) -> Option<String> + 'a {
        move |p| {
            files
                .iter()
                .find(|(path, _)| std::path::Path::new(path) == p)
                .map(|(_, text)| (*text).to_owned())
        }
    }

    fn home(k: &str) -> Option<String> {
        (k == "HOME" || k == "USERPROFILE").then(|| "/home/alice".to_owned())
    }

    fn mysql_profile(user: &str, host: &str) -> ConnectionProfile {
        let mut p = profile(AuthSource::MyCnf);
        p.engine = saveslot_core::EngineKind::MySql;
        p.user = user.into();
        p.host = host.into();
        p.port = 3306;
        p
    }

    #[test]
    fn my_cnf_gives_the_password_of_the_profiles_user() {
        let files = [(
            "/home/alice/.my.cnf",
            "[client]\nuser=alice\npassword=cnf-pw\n",
        )];
        let p = mysql_profile("alice", "db.example.com");
        let got = resolve_with_files(&p, &home, &cnf_files(&files)).unwrap();
        assert_eq!(got.expose(), "cnf-pw");
        // Without a `user` line the password is the profile's to use, whoever it is.
        let files = [("/home/alice/.my.cnf", "[client]\npassword=anon-pw\n")];
        let got = resolve_with_files(&mysql_profile("bob", "h"), &home, &cnf_files(&files));
        assert_eq!(got.unwrap().expose(), "anon-pw");
    }

    #[test]
    fn my_cnf_for_another_user_or_host_is_not_used_and_its_password_is_not_shown() {
        let files = [(
            "/home/alice/.my.cnf",
            "[client]\nuser=alice\npassword=cnf-secret\nhost=localhost\n",
        )];
        for p in [
            mysql_profile("mallory", "localhost"),
            mysql_profile("alice", "db.example.com"),
        ] {
            let e = resolve_with_files(&p, &home, &cnf_files(&files)).unwrap_err();
            assert!(matches!(e, AuthError::NotFound(_)), "{e}");
            assert!(!format!("{e} {e:?}").contains("cnf-secret"), "{e}");
        }
        // The host compares without regard to case.
        let ok = mysql_profile("alice", "LocalHost");
        assert!(resolve_with_files(&ok, &home, &cnf_files(&files)).is_ok());
    }

    #[test]
    fn my_cnf_without_a_password_or_a_file_says_so() {
        let no_pw = [("/home/alice/.my.cnf", "[client]\nuser=alice\n")];
        let p = mysql_profile("alice", "h");
        let e = resolve_with_files(&p, &home, &cnf_files(&no_pw)).unwrap_err();
        assert!(
            matches!(&e, AuthError::NotFound(m) if m.contains("no password")),
            "{e}"
        );
        let e = resolve_with_files(&p, &home, &cnf_files(&[])).unwrap_err();
        assert!(
            matches!(&e, AuthError::NotFound(m) if m.contains(".my.cnf")),
            "{e}"
        );
    }

    #[test]
    fn keychain_beats_my_cnf() {
        // A profile that keeps its password in the keychain never reads the option file: the
        // source is the profile's own choice, and `~/.my.cnf` is only the one it names.
        let files = [("/home/alice/.my.cnf", "[client]\npassword=cnf-pw\n")];
        let reads = std::cell::Cell::new(0);
        let counting = |p: &std::path::Path| {
            reads.set(reads.get() + 1);
            cnf_files(&files)(p)
        };
        for src in [
            AuthSource::Keychain,
            AuthSource::AskEveryTime,
            AuthSource::RememberUntilRestart,
        ] {
            let mut p = mysql_profile("alice", "h");
            p.auth_source = src;
            assert!(resolve_with_files(&p, &home, &counting).is_err());
        }
        assert_eq!(
            reads.get(),
            0,
            "the option file was read for a keychain profile"
        );
    }

    #[test]
    fn my_cnf_lives_in_the_home_directory() {
        assert_eq!(
            my_cnf_path(&home),
            Some(PathBuf::from("/home/alice/.my.cnf"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_world_writable_option_file_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(".my.cnf");
        std::fs::write(&f, "[client]\npassword=real-pw\n").unwrap();
        let dir = d.path().to_string_lossy().into_owned();
        let env = move |k: &str| (k == "HOME").then(|| dir.clone());
        let p = mysql_profile("alice", "h");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o666)).unwrap();
        let e = resolve_with(&p, &env).unwrap_err();
        assert!(e.to_string().contains("writable"), "{e}");
        // Readable by others is common for this file and what the mysql client accepts.
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(resolve_with(&p, &env).unwrap().expose(), "real-pw");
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
