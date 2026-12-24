//! Local history: deduplication, retention and folders.

use super::*;

fn history() -> FileHistory {
    let dir = tempfile::tempdir().expect("tempdir");
    let store = crate::Store::new(dir.path().join("cfg"), dir.path().join("data"));
    let (db, _) = store.open_db();
    // The database keeps its file open; the folder may go.
    std::mem::forget(dir);
    FileHistory::new(db)
}

fn add(h: &FileHistory, key: &str, text: &str) -> i64 {
    h.add(key, text, SnapshotReason::Save, None)
        .expect("stored")
        .expect("new")
}

fn blobs(h: &FileHistory) -> i64 {
    h.db.with(|c| c.query_row("SELECT count(*) FROM history_blob", [], |r| r.get(0)))
        .expect("counted")
}

const DAY: i64 = 86_400;

#[test]
fn the_same_text_is_stored_once() {
    let h = history();
    add(&h, "file:/p/a.sql", "select 1");
    add(&h, "file:/p/b.sql", "select 1");
    add(&h, "file:/p/a.sql", "select 2");
    add(&h, "file:/p/a.sql", "select 1");
    assert_eq!(blobs(&h), 2);
    assert_eq!(h.list("file:/p/a.sql").len(), 3);
}

#[test]
fn an_unchanged_text_adds_no_snapshot_unless_it_is_labelled() {
    let h = history();
    add(&h, "file:/p/a.sql", "select 1");
    let again = h.add("file:/p/a.sql", "select 1", SnapshotReason::Run, None);
    assert_eq!(again.expect("stored"), None);
    let labelled = h.add(
        "file:/p/a.sql",
        "select 1",
        SnapshotReason::Refactor,
        Some("before rename"),
    );
    assert!(labelled.expect("stored").is_some());
    let list = h.list("file:/p/a.sql");
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].label.as_deref(), Some("before rename"));
    assert_eq!(list[0].reason, SnapshotReason::Refactor);
    assert_eq!(list[1].reason, SnapshotReason::Save);
}

#[test]
fn pruning_drops_old_and_oversize_but_keeps_labelled() {
    let h = history();
    let old = add(&h, "file:/p/a.sql", "old");
    let kept = add(&h, "file:/p/a.sql", "old but named");
    h.set_label(kept, Some("keep")).expect("labelled");
    let new = add(&h, "file:/p/a.sql", "new");
    let now = h.list("file:/p/a.sql")[0].created;
    h.db.with(|c| {
        c.execute(
            "UPDATE file_history SET created = ?1 WHERE id IN (?2, ?3)",
            rusqlite::params![now - 40 * DAY, old, kept],
        )
        .map(|_| ())
    })
    .expect("aged");
    assert_eq!(h.prune(30, u64::MAX, now).expect("pruned"), 1);
    let ids: Vec<i64> = h.list("file:/p/a.sql").iter().map(|s| s.id).collect();
    assert_eq!(ids, [new, kept]);
    assert_eq!(blobs(&h), 2);

    // Over the size: the oldest unlabelled go first, labelled ones stay whatever their size.
    let big = "x".repeat(1000);
    let first = add(&h, "file:/p/b.sql", &big);
    let second = add(&h, "file:/p/b.sql", &format!("{big}y"));
    assert_eq!(h.prune(0, 1100, now).expect("pruned"), 2);
    let ids: Vec<i64> = h.list("file:/p").iter().map(|s| s.id).collect();
    assert!(!ids.contains(&new) && !ids.contains(&first));
    assert_eq!(ids, [second, kept]);
}

#[test]
fn a_folder_lists_files_that_are_gone() {
    let h = history();
    add(&h, "file:/p/sub/gone.sql", "select 1");
    add(&h, "file:/p/sub/deeper/also.sql", "select 2");
    add(&h, "file:/p/subway.sql", "not inside");
    let keys: Vec<String> = h.list("file:/p/sub").into_iter().map(|s| s.key).collect();
    assert_eq!(
        keys,
        ["file:/p/sub/deeper/also.sql", "file:/p/sub/gone.sql"]
    );
}

#[test]
fn a_restore_is_byte_for_byte() {
    let h = history();
    let text = "\u{feff}select 'é';\r\n\tselect 2;\n";
    let id = add(&h, "file:/p/a.sql", text);
    assert_eq!(h.text(id).as_deref(), Some(text));
    h.delete(id).expect("deleted");
    assert_eq!(h.text(id), None);
    assert_eq!(blobs(&h), 0);
}
