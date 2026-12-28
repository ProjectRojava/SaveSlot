mod common;

use std::future::Future;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use saveslot_core::{CoreError, ExecOptions, ExecResult, TlsMode};
use saveslot_pg::{DriverRuntime, SessionHandle, SessionState};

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
    let s = block_on(common::connect_url(&rt, &url)).unwrap();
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

/// How long after closing the cancel connection the relay delivers the request.
const LATE: Duration = Duration::from_millis(200);

/// A relay that does to a cancel what CockroachDB does on a busy server, only slower: it closes
/// the cancel connection at once and lets the request take effect afterwards. Everything else
/// passes through.
fn late_cancel_relay(server: (String, u16)) -> u16 {
    const CANCEL_REQUEST: u32 = 80877102;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let (mut client, server) = (client.unwrap(), server.clone());
            std::thread::spawn(move || {
                let mut head = [0; 8];
                client.read_exact(&mut head).unwrap();
                let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
                let code = u32::from_be_bytes(head[4..].try_into().unwrap());
                let mut first = head.to_vec();
                first.resize(len, 0);
                client.read_exact(&mut first[8..]).unwrap();
                if code == CANCEL_REQUEST {
                    drop(client);
                    std::thread::sleep(LATE);
                    TcpStream::connect(server)
                        .unwrap()
                        .write_all(&first)
                        .unwrap();
                    return;
                }
                let mut upstream = TcpStream::connect(server).unwrap();
                upstream.set_nodelay(true).unwrap();
                client.set_nodelay(true).unwrap();
                upstream.write_all(&first).unwrap();
                let (mut from, mut to) =
                    (upstream.try_clone().unwrap(), client.try_clone().unwrap());
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut from, &mut to);
                    let _ = to.shutdown(Shutdown::Both);
                });
                let _ = std::io::copy(&mut client, &mut upstream);
                let _ = upstream.shutdown(Shutdown::Both);
            });
        }
    });
    port
}

/// A CockroachDB session whose cancels arrive [`LATE`].
fn late_cancel_session() -> Option<(DriverRuntime, SessionHandle)> {
    let (mut p, pw) = common::profile(&common::crdb_url()?);
    p.port = late_cancel_relay((p.host.clone(), p.port));
    p.host = "127.0.0.1".into();
    p.tls.mode = TlsMode::Disable;
    let rt = DriverRuntime::with_defaults().unwrap();
    // CockroachDB can give sessions opened at the same instant the same cancel key (ADR-099), and
    // then the cancel of one test stops the statement of another.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let s = block_on(SessionHandle::connect(&rt, &p, pw)).unwrap();
    Some((rt, s))
}

fn sleep_for(s: &SessionHandle, seconds: f32, opts: ExecOptions) -> ExecResult {
    block_on(s.execute(&format!("SELECT pg_sleep({seconds})"), opts)).unwrap()
}

/// Runs a statement of 200 ms and returns while it is running.
fn start_short_statement(s: &SessionHandle) -> std::thread::JoinHandle<ExecResult> {
    let runner = s.clone();
    let running = std::thread::spawn(move || sleep_for(&runner, 0.2, ExecOptions::default()));
    while s.state() != SessionState::Busy {
        std::thread::sleep(Duration::from_millis(1));
    }
    std::thread::sleep(Duration::from_millis(50));
    running
}

/// Long enough for the late cancel to land in it.
fn assert_next_statement_survives(s: &SessionHandle) {
    let r = sleep_for(s, 0.5, ExecOptions::default());
    assert!(!r.is_cancelled(), "the cancel hit the next statement");
}

#[test]
fn a_late_cancel_of_an_idle_session_does_not_hit_the_next_statement() {
    let Some((rt, s)) = late_cancel_session() else {
        return;
    };
    s.cancel_in_background(&rt, Duration::from_secs(5));
    assert_next_statement_survives(&s);
    block_on(s.cancel(&rt)).unwrap();
    assert_next_statement_survives(&s);
}

#[test]
fn a_late_cancel_of_a_statement_that_ended_by_itself_does_not_hit_the_next_one() {
    let Some((rt, s)) = late_cancel_session() else {
        return;
    };
    let running = start_short_statement(&s);
    s.cancel_in_background(&rt, Duration::from_secs(5));
    assert_next_statement_survives(&s);
    running.join().unwrap();

    let running = start_short_statement(&s);
    block_on(s.cancel(&rt)).unwrap();
    assert_next_statement_survives(&s);
    running.join().unwrap();
}

#[test]
fn a_late_cancel_from_a_statement_timeout_does_not_hit_the_next_statement() {
    let Some((_rt, s)) = late_cancel_session() else {
        return;
    };
    let opts = ExecOptions {
        statement_timeout: Some(Duration::from_millis(100)),
        ..Default::default()
    };
    sleep_for(&s, 0.2, opts);
    assert_next_statement_survives(&s);
}

#[test]
fn a_late_cancel_still_stops_the_running_statement() {
    let Some((rt, s)) = late_cancel_session() else {
        return;
    };
    // The first one also leaves a cancel behind, so the second is stopped while it waits for that.
    let running = start_short_statement(&s);
    block_on(s.cancel(&rt)).unwrap();
    running.join().unwrap();
    let runner = s.clone();
    let running = std::thread::spawn(move || sleep_for(&runner, 30.0, ExecOptions::default()));
    while s.state() != SessionState::Busy {
        std::thread::sleep(Duration::from_millis(1));
    }
    s.cancel_in_background(&rt, Duration::from_secs(10));
    assert_next_statement_survives(&s);
    assert!(running.join().unwrap().is_cancelled());
}

/// After a client-side timeout the session is idle while the server still runs the statement.
#[test]
fn a_query_that_timed_out_can_still_be_cancelled() {
    for url in [common::pg_url(), common::crdb_url()].into_iter().flatten() {
        let rt = DriverRuntime::with_defaults().unwrap();
        let s = block_on(common::connect_url(&rt, &url)).unwrap();
        let r = block_on(s.query_timeout("select pg_sleep(20)", 1, Some(LATE)));
        assert!(matches!(r, Err(CoreError::Timeout)), "{r:?}");
        block_on(s.cancel(&rt)).unwrap();
        let started = Instant::now();
        block_on(s.query("select 1", 1)).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
