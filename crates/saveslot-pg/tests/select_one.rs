mod common;

use saveslot_pg::{DriverRuntime, SessionHandle};

fn select_one(url: Option<String>) {
    let Some(url) = url else { return };
    let rt = DriverRuntime::with_defaults().unwrap();
    // Poll the handle's futures WITHOUT a tokio reactor to prove executor-agnosticism.
    let rs = futures_lite_block_on(async {
        let s = SessionHandle::connect(&rt, &url).await.unwrap();
        s.query("select 1", 10).await.unwrap()
    });
    assert_eq!(rs.rows[0][0].as_str(), Some("1"));
}

#[test]
fn postgres_select_one() {
    select_one(common::pg_url());
}

#[test]
fn cockroach_select_one() {
    select_one(common::crdb_url());
}

/// Tiny executor with no tokio reactor.
fn futures_lite_block_on<F: std::future::Future>(f: F) -> F::Output {
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    struct T(std::thread::Thread);
    impl Wake for T {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(T(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::park(),
        }
    }
}
