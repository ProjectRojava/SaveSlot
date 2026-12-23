//! Operation timings (ADR-079, ADR-080) on every engine. The status bar and its Recent actions
//! panel only read these records, so an engine that passes here works there with no app change.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use saveslot_conformance::{MYSQL_FAMILY, block_on, targets, targets_skipping};
use saveslot_core::timing::{ActionTag, OpKind, OpRecord};
use saveslot_core::{Dir, EngineKind, PageRequest, RelationKind, RelationRef};
use saveslot_pg::SessionHandle;

type Seen = Arc<Mutex<Vec<OpRecord>>>;

/// Records once `pred` holds, or after five seconds (records are filed from the driver threads).
fn wait_for(seen: &Seen, pred: impl Fn(&[OpRecord]) -> bool) -> Vec<OpRecord> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let v = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if pred(&v) || Instant::now() > until {
            return v;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn every_engine_reports_an_actions_steps_with_their_names() {
    const TABLE: &str = "phase16_conf_timing";
    for t in targets_skipping(
        &MYSQL_FAMILY,
        "the paged reads this test times arrive in 16e",
    ) {
        let seen: Seen = Arc::default();
        let sink = seen.clone();
        t.rt.set_timing_sink(Arc::new(move |r| {
            sink.lock().unwrap_or_else(|e| e.into_inner()).push(r)
        }));
        let setup = t.connect();
        t.create_fixture(&setup, TABLE);

        let tag = ActionTag::new("Open the fixture");
        let s = block_on(SessionHandle::connect_in(
            &t.rt,
            &t.profile,
            t.password.clone(),
            Some(&tag),
        ))
        .unwrap_or_else(|e| panic!("{}: connect failed: {e}", t.name()));
        let s = s.in_action(&tag);
        let meta = block_on(s.step("Read columns").table_columns(t.schema(), TABLE))
            .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        block_on(s.describe_table(t.database(), t.schema(), TABLE))
            .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        let req = PageRequest {
            computed: Vec::new(),
            table: RelationRef {
                database: t.database().to_owned(),
                schema: t.schema().to_owned(),
                name: TABLE.to_owned(),
                kind: RelationKind::Table,
            },
            columns: vec!["id".into()],
            order: vec![("id".into(), Dir::Asc)],
            default_order: vec!["id".into()],
            filter: None,
            value_filters: vec![],
            limit: 10,
            offset: 0,
        };
        block_on(s.step("Rows 1–10").fetch_page(&req, &meta))
            .unwrap_or_else(|e| panic!("{}: {e}", t.name()));

        let mine = |v: &[OpRecord]| -> Vec<OpRecord> {
            v.iter()
                .filter(|r| r.action.as_ref().map(|a| a.id) == Some(tag.id))
                .cloned()
                .collect()
        };
        let steps = mine(&wait_for(&seen, |v| {
            mine(v).iter().any(|r| r.kind == OpKind::PageFetch)
        }));
        let kinds: Vec<OpKind> = steps.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds.first(),
            Some(&OpKind::Connect),
            "{}: {steps:?}",
            t.name()
        );
        assert!(
            kinds.contains(&OpKind::PageFetch),
            "{}: {steps:?}",
            t.name()
        );
        assert!(steps.iter().all(|r| r.ok), "{}: {steps:?}", t.name());
        assert!(
            steps
                .iter()
                .all(|r| &*r.connection == t.profile.name.as_str()),
            "{}: {steps:?}",
            t.name()
        );
        let named: Vec<&str> = steps.iter().filter_map(|r| r.step.as_deref()).collect();
        assert!(named.contains(&"Read columns"), "{}: {named:?}", t.name());
        assert!(named.contains(&"Rows 1–10"), "{}: {named:?}", t.name());
        // Untagged work on another handle stays out of the action.
        assert!(
            seen.lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|r| r.action.is_none()),
            "{}: the setup session's work is recorded on its own",
            t.name()
        );
        t.drop_table(&setup, TABLE);
    }
}

#[test]
fn every_engine_times_a_queued_command_from_when_it_starts() {
    for t in targets() {
        let seen: Seen = Arc::default();
        let sink = seen.clone();
        t.rt.set_timing_sink(Arc::new(move |r| {
            sink.lock().unwrap_or_else(|e| e.into_inner()).push(r)
        }));
        let s = t.connect();
        // A few hundred milliseconds of work or more, finite on every engine.
        let slow = match t.engine {
            EngineKind::Sqlite => {
                "with recursive n(i) as (select 1 union all select i + 1 from n \
                 where i < 10000000) select count(*) from n"
            }
            EngineKind::MySql | EngineKind::MariaDb => "select sleep(1)",
            _ => "select pg_sleep(1)",
        };
        let first = s.clone();
        let slow_run = std::thread::spawn(move || block_on(first.query(slow, 1)));
        // Give the slow statement time to reach the session first.
        std::thread::sleep(Duration::from_millis(100));
        block_on(s.query("select 2", 1)).unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        slow_run
            .join()
            .expect("the slow query's thread ends")
            .unwrap_or_else(|e| panic!("{}: {e}", t.name()));
        let v = wait_for(&seen, |v| {
            v.iter().filter(|r| r.kind == OpKind::Query).count() >= 2
        });
        let queries: Vec<&OpRecord> = v.iter().filter(|r| r.kind == OpKind::Query).collect();
        let slowest = queries.iter().map(|r| r.elapsed).max().unwrap_or_default();
        let quickest = queries.iter().map(|r| r.elapsed).min().unwrap_or_default();
        assert!(
            slowest >= Duration::from_millis(200),
            "{}: {queries:?}",
            t.name()
        );
        // Timed from the moment the session took it, not from when it was queued behind the
        // slow one: a step's time is its own work, so an action's steps add up honestly.
        assert!(
            quickest < slowest / 2,
            "{}: the queued query was timed with its wait: {queries:?}",
            t.name()
        );
    }
}
