//! Spike S7 checks that need no database: the handle's futures are executor-agnostic
//! (polled here by a tokio-free executor), dropping a request mid-flight is harmless,
//! and shutdown is fast.

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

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

#[test]
fn awaiting_from_a_non_tokio_executor_works() {
    let rt = DriverRuntime::with_defaults().unwrap();
    let s = SessionHandle::fake(&rt);
    let rs = block_on(s.sleep(Duration::from_millis(20))).unwrap();
    assert_eq!(rs.rows[0][0].as_str(), Some("fake"));
}

#[test]
fn dropping_a_request_mid_flight_does_not_poison_the_actor() {
    let rt = DriverRuntime::with_defaults().unwrap();
    let s = SessionHandle::fake(&rt);
    // Poll once so the request is sent, then drop it (what dropping a GPUI Task does).
    {
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let mut fut = pin!(s.sleep(Duration::from_millis(200)));
        let _ = fut.as_mut().poll(&mut cx);
    }
    // The actor must still serve the next request.
    let rs = block_on(s.sleep(Duration::from_millis(10))).unwrap();
    assert_eq!(rs.rows.len(), 1);
}

#[test]
fn cancel_from_a_non_tokio_thread_is_ok() {
    let rt = DriverRuntime::with_defaults().unwrap();
    let s = SessionHandle::fake(&rt);
    block_on(s.cancel(&rt)).unwrap();
}

#[test]
fn shutdown_completes_within_two_seconds_even_with_work_in_flight() {
    let rt = DriverRuntime::with_defaults().unwrap();
    let s = SessionHandle::fake(&rt);
    let s2 = s.clone();
    std::thread::spawn(move || {
        let _ = block_on(s2.sleep(Duration::from_secs(60)));
    });
    std::thread::sleep(Duration::from_millis(100));
    let t = Instant::now();
    rt.shutdown(Duration::from_secs(2));
    assert!(
        t.elapsed() < Duration::from_millis(2500),
        "shutdown took {:?}",
        t.elapsed()
    );
    // After shutdown, requests fail cleanly instead of panicking.
    assert!(block_on(s.sleep(Duration::from_millis(1))).is_err());
}
