//! Operation timings (ADR-079): every session command reaches the runtime's timing sink once, with
//! a kind, a target that is never more than a label or the first keyword, and success.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use saveslot_core::timing::{OpKind, OpRecord};
use saveslot_core::{ConnectionProfile, ExecOptions, SqliteOpenMode, SqliteSettings, StreamEvent};
use saveslot_pg::{DriverRuntime, SessionHandle};

type Seen = Arc<Mutex<Vec<OpRecord>>>;

struct Fixture {
    rt: Arc<DriverRuntime>,
    seen: Seen,
    s: SessionHandle,
    _dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let rt = Arc::new(DriverRuntime::new(1).expect("runtime"));
    let seen: Seen = Arc::default();
    let sink = seen.clone();
    rt.set_timing_sink(Arc::new(move |r| sink.lock().unwrap().push(r)));
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut settings = SqliteSettings::new(dir.path().join("timing.sqlite"));
    settings.open_mode = SqliteOpenMode::Create;
    let p = ConnectionProfile::sqlite("timing test", settings);
    let s = common::block_on(SessionHandle::connect(&rt, &p, None)).expect("connect");
    Fixture {
        rt,
        seen,
        s,
        _dir: dir,
    }
}

/// Records after the connect, once `pred` holds or a second has passed.
fn wait_for(seen: &Seen, pred: impl Fn(&[OpRecord]) -> bool) -> Vec<OpRecord> {
    for _ in 0..100 {
        let v: Vec<OpRecord> = seen.lock().unwrap().iter().skip(1).cloned().collect();
        if pred(&v) {
            return v;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    seen.lock().unwrap().iter().skip(1).cloned().collect()
}

#[test]
fn connecting_is_recorded() {
    let f = fixture();
    let v = f.seen.lock().unwrap().clone();
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0].kind, OpKind::Connect);
    assert!(v[0].ok);
    assert_eq!(&*v[0].connection, "timing test");
    let _ = &f.rt;
}

#[test]
fn a_query_is_recorded_with_its_first_keyword_and_no_values() {
    let f = fixture();
    common::block_on(f.s.query("SELECT 'hunter2'", 10)).expect("query");
    let v = wait_for(&f.seen, |v| !v.is_empty());
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0].kind, OpKind::Query);
    assert_eq!(v[0].target.as_deref(), Some("SELECT"));
    assert!(v[0].ok && !v[0].background);
    assert!(!format!("{v:?}").contains("hunter2"));
}

#[test]
fn a_failed_statement_is_recorded_as_failed() {
    let f = fixture();
    let _ = common::block_on(f.s.execute("select * from no_such_table", ExecOptions::default()));
    let v = wait_for(&f.seen, |v| !v.is_empty());
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(v[0].kind, OpKind::Statement);
    assert!(!v[0].ok);
}

#[test]
fn a_labelled_handle_records_its_label_and_background_flag() {
    let f = fixture();
    let s = f.s.background().labelled(OpKind::PageFetch, Some("main.t"));
    common::block_on(s.query("select 1", 10)).expect("query");
    let v = wait_for(&f.seen, |v| !v.is_empty());
    assert_eq!(v[0].kind, OpKind::PageFetch);
    assert_eq!(v[0].target.as_deref(), Some("main.t"));
    assert!(v[0].background);
}

#[test]
fn a_ping_is_background() {
    let f = fixture();
    common::block_on(f.s.ping()).expect("ping");
    let v = wait_for(&f.seen, |v| !v.is_empty());
    assert_eq!(v[0].kind, OpKind::Ping);
    assert!(v[0].background);
}

const MANY: &str = "with recursive n(i) as (select 1 union all select i + 1 from n where i < 100000) select i from n";

#[test]
fn a_stream_read_to_its_end_is_recorded_once() {
    let f = fixture();
    common::block_on(async {
        let mut st =
            f.s.stream("select 1 union all select 2", vec![], 10, false)
                .await?;
        loop {
            match st.next().await {
                StreamEvent::Done => break,
                StreamEvent::Failed(e) => return Err(e),
                _ => {}
            }
        }
        Ok(())
    })
    .expect("stream");
    let v = wait_for(&f.seen, |v| !v.is_empty());
    std::thread::sleep(Duration::from_millis(50));
    let v2 = wait_for(&f.seen, |_| true);
    assert_eq!(v2.len(), 1, "{v2:?}");
    assert_eq!(v[0].kind, OpKind::Stream);
    assert!(v[0].ok);
}

#[test]
fn a_stream_dropped_before_its_end_is_recorded_once_as_failed() {
    let f = fixture();
    common::block_on(async {
        let mut st = f.s.stream(MANY, vec![], 10, false).await.expect("stream");
        let _ = st.next().await;
        drop(st);
    });
    let v = wait_for(&f.seen, |v| !v.is_empty());
    std::thread::sleep(Duration::from_millis(50));
    let v2 = wait_for(&f.seen, |_| true);
    assert_eq!(v2.len(), 1, "{v2:?}");
    assert_eq!(v[0].kind, OpKind::Stream);
    assert!(!v[0].ok);
}

#[test]
fn a_labelled_schema_load_is_one_record_however_many_queries_it_runs() {
    let f = fixture();
    common::block_on(f.s.query("create table a (x int)", 0)).expect("create a");
    common::block_on(f.s.query("create table b (y int)", 0)).expect("create b");
    f.seen.lock().unwrap().truncate(1);
    let cancel = saveslot_pg::CancelFlag::default();
    common::block_on(f.s.introspect_database(
        "main",
        None,
        &saveslot_pg::PipelineOptions::default(),
        0,
        &cancel,
        &mut |_| {},
    ))
    .expect("introspect");
    let v = wait_for(&f.seen, |v| !v.is_empty());
    std::thread::sleep(Duration::from_millis(50));
    let v2 = wait_for(&f.seen, |_| true);
    assert_eq!(v2.len(), 1, "{v2:?}");
    assert_eq!(v[0].kind, OpKind::SchemaLoad);
    assert_eq!(v[0].target.as_deref(), Some("main"));
}
