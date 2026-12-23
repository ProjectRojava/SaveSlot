//! Administration on MySQL and MariaDB (16k): who is connected, who blocks whom, cancel and
//! terminate, settings, statement digests, and the notes a limited user gets instead of errors.

use std::time::{Duration, Instant};

use saveslot_conformance::{MYSQL_FAMILY, block_on, exec, ok, targets};
use saveslot_core::Cell;
use saveslot_model::Needs;
use saveslot_pg::SessionHandle;

fn value(s: &SessionHandle, sql: &str) -> String {
    block_on(s.query(sql, 10))
        .unwrap_or_else(|e| panic!("`{sql}` failed: {e}"))
        .rows
        .first()
        .and_then(|r| r.first())
        .and_then(Cell::as_str)
        .unwrap_or("")
        .to_owned()
}

fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out: {what}"
        );
        // MariaDB caches its lock tables and refreshes them only when nobody has read them for
        // 100 ms: polling faster than that shows the first answer forever.
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[test]
fn activity_locks_signals_settings_and_digests_work_and_say_what_they_need() {
    for t in targets() {
        if !MYSQL_FAMILY.contains(&t.engine) {
            continue;
        }
        let name = t.name();
        let root = t.root_session();
        let holder = t.connect();
        let waiter = t.connect();
        for sql in [
            "DROP TABLE IF EXISTS phase16k_lock",
            "CREATE TABLE phase16k_lock (id int primary key, v int) ENGINE=InnoDB",
            "INSERT INTO phase16k_lock VALUES (1, 0)",
        ] {
            ok(&t, &exec(&holder, sql), sql);
        }
        let holder_id = value(&holder, "SELECT CONNECTION_ID()");
        let waiter_id = value(&waiter, "SELECT CONNECTION_ID()");
        let p_s = value(&root, "SELECT @@performance_schema") == "1";
        for sql in ["BEGIN", "UPDATE phase16k_lock SET v = 1 WHERE id = 1"] {
            ok(&t, &exec(&holder, sql), sql);
        }
        let blocked = {
            let waiter = waiter.clone();
            std::thread::spawn(move || exec(&waiter, "UPDATE phase16k_lock SET v = 2 WHERE id = 1"))
        };

        let pair = until("the blocking pair", || {
            let read = block_on(root.list_blocking()).expect("locks");
            assert_eq!(read.needs, None, "{name}");
            read.rows.into_iter().find(|p| p.waiter == waiter_id)
        });
        assert_eq!(pair.holder, holder_id, "{name}");
        assert!(pair.relation.contains("phase16k_lock"), "{name}: {pair:?}");
        assert!(!pair.mode.is_empty(), "{name}: {pair:?}");

        let activity = block_on(root.list_activity()).expect("activity");
        assert_eq!(activity.needs, None, "{name}");
        let find = |id: &str| {
            activity
                .rows
                .iter()
                .find(|r| r.id == id)
                .unwrap_or_else(|| panic!("{name}: {id} is listed"))
        };
        assert_eq!(find(&holder_id).state, "idle", "{name}");
        assert_eq!(find(&waiter_id).state, "active", "{name}");
        assert!(find(&waiter_id).query.contains("phase16k_lock"), "{name}");
        assert!(find(&value(&root, "SELECT CONNECTION_ID()")).this_session);

        // The limited user sees its own account's sessions, SaveSlot's marked as such, and is
        // told why it does not see the rest.
        let limited = block_on(holder.list_activity()).expect("activity");
        assert_eq!(limited.needs, Some(Needs::Process), "{name}");
        let other = limited
            .rows
            .iter()
            .find(|r| r.id == waiter_id)
            .expect("the same account is listed");
        assert!(other.own, "{name}: {other:?}");
        let locks = block_on(t.connect().list_blocking()).expect("locks");
        assert!(
            matches!(locks.needs, Some(Needs::Process | Needs::PerformanceSchema)),
            "{name}: {locks:?}"
        );

        assert!(block_on(root.signal_session("1; DROP TABLE x", false)).is_err());
        assert!(
            block_on(root.signal_session("4294000000", false)).is_err(),
            "{name}: no such session"
        );
        assert!(
            block_on(root.signal_session(&holder_id, true)).expect("terminate"),
            "{name}"
        );
        let done = blocked.join().expect("the waiter thread");
        ok(&t, &done, "the blocked update");

        // Cancel stops the statement and keeps the session.
        let running = {
            let waiter = waiter.clone();
            let sql = t.endless_query();
            std::thread::spawn(move || exec(&waiter, sql))
        };
        until("the statement to run", || {
            let read = block_on(root.list_activity()).expect("activity");
            read.rows
                .iter()
                .find(|r| r.id == waiter_id && r.state == "active")
                .map(|_| ())
        });
        assert!(
            block_on(root.signal_session(&waiter_id, false)).expect("cancel"),
            "{name}"
        );
        assert!(running.join().expect("the thread").is_cancelled(), "{name}");
        assert_eq!(value(&waiter, "SELECT 1"), "1", "{name}");

        let settings = block_on(root.list_settings()).expect("settings");
        assert_eq!(settings.needs, None, "{name}");
        let max = settings
            .rows
            .iter()
            .find(|r| r.name == "max_connections")
            .unwrap_or_else(|| panic!("{name}: max_connections"));
        assert!(
            max.value
                .as_deref()
                .is_some_and(|v| v.parse::<u32>().is_ok())
        );
        assert!(settings.rows.iter().any(|r| r.changed), "{name}");
        assert!(settings.rows.iter().any(|r| !r.changed), "{name}");
        // Readable without any privilege.
        let limited = block_on(waiter.list_settings()).expect("settings");
        assert_eq!(limited.needs, None, "{name}");
        assert!(
            limited
                .rows
                .iter()
                .any(|r| r.name == "max_connections" && r.value.is_some())
        );

        let top = block_on(root.top_statements()).expect("digests");
        let limited = block_on(waiter.top_statements()).expect("digests");
        if p_s {
            assert_eq!(top.needs, None, "{name}");
            assert!(!top.rows.is_empty(), "{name}");
            assert!(top.rows.iter().any(|r| r.placeholders), "{name}");
            assert_eq!(limited.needs, Some(Needs::PerformanceSchema), "{name}");
        } else {
            assert_eq!(top.needs, Some(Needs::PerformanceSchemaOff), "{name}");
            assert_eq!(limited.needs, Some(Needs::PerformanceSchemaOff), "{name}");
        }
        let drop = "DROP TABLE phase16k_lock";
        ok(&t, &exec(&waiter, drop), drop);
    }
}
