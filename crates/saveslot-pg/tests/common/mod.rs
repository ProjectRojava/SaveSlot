//! Shared integration-test helpers. Tests skip (with a message) when no database URL is set.

#![allow(dead_code)]

pub fn pg_url() -> Option<String> {
    url("SAVESLOT_TEST_PG_URL")
}

pub fn crdb_url() -> Option<String> {
    url("SAVESLOT_TEST_CRDB_URL")
}

pub fn mysql_url() -> Option<String> {
    url("SAVESLOT_TEST_MYSQL_URL")
}

pub fn mariadb_url() -> Option<String> {
    url("SAVESLOT_TEST_MARIADB_URL")
}

fn url(var: &str) -> Option<String> {
    match std::env::var(var) {
        Ok(v) if !v.is_empty() => Some(v),
        _ => {
            eprintln!("SKIP: {var} is not set (run `just db-up` and export it)");
            None
        }
    }
}

use saveslot_core::{ConnectionProfile, CoreError, Secret};
use saveslot_pg::{DriverRuntime, SessionHandle};

/// Connect with a `postgres://` URL (password taken from the URL).
pub async fn connect_url(rt: &DriverRuntime, url: &str) -> Result<SessionHandle, CoreError> {
    let (p, pw) = ConnectionProfile::from_url(url).expect("test URL parses");
    SessionHandle::connect(rt, &p, pw.map(Secret::new)).await
}

pub fn profile(url: &str) -> (ConnectionProfile, Option<Secret>) {
    let (p, pw) = ConnectionProfile::from_url(url).expect("test URL parses");
    (p, pw.map(Secret::new))
}

/// Minimal executor with no tokio reactor (proves the handle's futures are executor-agnostic).
pub fn block_on<F: std::future::Future>(f: F) -> F::Output {
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

pub fn pg_tls_url() -> Option<String> {
    url("SAVESLOT_TEST_PG_TLS_URL")
}

pub fn crdb_tls_url() -> Option<String> {
    url("SAVESLOT_TEST_CRDB_TLS_URL")
}

/// `dev/certs` (override with SAVESLOT_TEST_CERTS_DIR). None if certificates were not generated.
pub fn certs_dir() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("SAVESLOT_TEST_CERTS_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dev/certs")
        });
    if dir.join("ca.crt").is_file() {
        Some(dir)
    } else {
        eprintln!(
            "SKIP: no certificates in {} (run dev/certs/generate.sh)",
            dir.display()
        );
        None
    }
}
