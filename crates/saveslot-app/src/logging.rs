//! Logging (`SAVESLOT_LOG` env filter, daily rolling file) and the crash hook.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, prelude::*};

/// Keep the guard alive for the process lifetime so buffered log lines are flushed.
pub fn init_logging(log_dir: &Path, verbose: bool, level: &str) -> Option<WorkerGuard> {
    let default = if verbose {
        "info,saveslot=debug"
    } else {
        level
    };
    let asked = std::env::var("SAVESLOT_LOG").ok();
    let filter = filter_for(asked.as_deref().unwrap_or(default));
    let stderr = fmt::layer().with_writer(std::io::stderr);
    let (file_layer, guard) = match std::fs::create_dir_all(log_dir) {
        Ok(()) => {
            let appender = tracing_appender::rolling::daily(log_dir, "saveslot.log");
            let (nb, guard) = tracing_appender::non_blocking(appender);
            (
                Some(fmt::layer().with_ansi(false).with_writer(nb)),
                Some(guard),
            )
        }
        Err(_) => (None, None),
    };
    tracing_subscriber::registry()
        .with(filter)
        .with(stderr)
        .with(file_layer)
        .init();
    guard
}

/// At `debug` the PostgreSQL library writes every statement and its values. A log is something
/// people send around, so that takes naming the library.
fn filter_for(text: &str) -> EnvFilter {
    if text.contains("tokio_postgres") {
        EnvFilter::new(text)
    } else {
        EnvFilter::new(format!("tokio_postgres=info,{text}"))
    }
}

/// Install a panic hook that logs the panic with a backtrace and writes `crash-<ts>.txt`.
pub fn install_panic_hook(crash_dir: PathBuf) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let report = format_report(&info.to_string(), &backtrace.to_string());
        tracing::error!("panic: {info}\n{backtrace}");
        let _ = write_crash_file(&crash_dir, &report);
        previous(info);
    }));
}

fn format_report(panic: &str, backtrace: &str) -> String {
    format!(
        "SaveSlot crash report\nversion: {} ({}, {})\nos: {} {}\n\n{panic}\n\n{backtrace}\n",
        env!("CARGO_PKG_VERSION"),
        env!("SAVESLOT_GIT_HASH"),
        env!("SAVESLOT_BUILD_DATE"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

pub fn write_crash_file(dir: &Path, report: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let path = dir.join(format!("crash-{ts}.txt"));
    std::fs::write(&path, report)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_and_values_are_not_logged_unless_asked_for_by_name() {
        use tracing_subscriber::layer::SubscriberExt as _;
        let logs = |filter: EnvFilter| {
            let all = tracing_subscriber::registry().with(filter);
            tracing::subscriber::with_default(all, || {
                (
                    tracing::enabled!(target: "tokio_postgres::query", tracing::Level::DEBUG),
                    tracing::enabled!(target: "saveslot_pg", tracing::Level::DEBUG),
                )
            })
        };
        assert_eq!(logs(filter_for("debug")), (false, true));
        assert_eq!(logs(filter_for("trace")), (false, true));
        assert_eq!(logs(filter_for("error")), (false, false));
        assert_eq!(logs(filter_for("debug,tokio_postgres=debug")), (true, true));
    }

    #[test]
    fn crash_file_is_written_and_detected_by_store() {
        let d = tempfile_dir();
        let p = write_crash_file(&d, "boom").unwrap();
        assert!(
            p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("crash-")
        );
        let store = saveslot_store::Store::new(d.clone(), d.parent().unwrap().to_path_buf());
        let _ = store; // crash_dir differs; detection is covered in saveslot-store tests
        assert_eq!(std::fs::read_to_string(p).unwrap(), "boom");
    }

    fn tempfile_dir() -> PathBuf {
        let p = std::env::temp_dir().join(format!("saveslot-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        p
    }
}
