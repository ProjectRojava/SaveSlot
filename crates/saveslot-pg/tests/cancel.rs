mod common;

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use saveslot_core::CoreError;
use saveslot_pg::{DriverRuntime, SessionHandle};

struct Unpark(std::thread::Thread);
impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}
fn block_on<F: Future>(f: F) -> F::Output {
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::park();
    }
}

/// S7: cancel issued from a foreign (UI-like) thread stops a running query.
fn cancel_stops_pg_sleep(url: Option<String>) {
    let Some(url) = url else { return };
    let rt = Arc::new(DriverRuntime::with_defaults().unwrap());
    let s = block_on(SessionHandle::connect(&rt, &url)).unwrap();
    let s2 = s.clone();
    let started = Instant::now();
    let q = std::thread::spawn(move || block_on(s2.query("select pg_sleep(30)", 10)));
    std::thread::sleep(Duration::from_millis(500));
    block_on(s.cancel(&rt)).unwrap();
    let res = q.join().unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "cancel too slow: {:?}",
        started.elapsed()
    );
    match res {
        Err(CoreError::Db(e)) => assert_eq!(e.sqlstate, "57014"),
        other => panic!("expected query_canceled, got {other:?}"),
    }
    // The session stays usable after a cancel.
    let rs = block_on(s.query("select 1", 10)).unwrap();
    assert_eq!(rs.rows[0][0].as_str(), Some("1"));
}

#[test]
fn postgres_cancel() {
    cancel_stops_pg_sleep(common::pg_url());
}

#[test]
fn cockroach_cancel() {
    cancel_stops_pg_sleep(common::crdb_url());
}
