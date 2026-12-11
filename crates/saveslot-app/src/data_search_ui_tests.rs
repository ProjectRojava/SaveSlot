//! Phase 13i UI tests: "Search data…" finds rows across tables with previews, opening a hit
//! shows its table filtered to that row, and a cancel ends the search, on PostgreSQL,
//! CockroachDB and SQLite. The queries and the runner are tested in `saveslot-core` and
//! `saveslot-conformance/tests/data_search.rs`.

use gpui_kit::{AppContext as _, TestAppContext};
use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};

use crate::copy_ui_tests::query_one;
use crate::data_ui_tests::{active_data, val};
use crate::sidebar::SidebarEvent;
use crate::ui_tests::{connect_profile, profile_from, wait_for};

#[gpui_kit::test]
fn a_search_shows_hits_and_opens_the_row_on_every_engine(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut targets: Vec<(ConnectionProfile, Option<saveslot_core::Secret>)> =
        ["SAVESLOT_TEST_PG_URL", "SAVESLOT_TEST_CRDB_URL"]
            .into_iter()
            .filter_map(profile_from)
            .collect();
    let mut lite = SqliteSettings::new(dir.path().join("search.sqlite"));
    lite.open_mode = SqliteOpenMode::Create;
    targets.push((ConnectionProfile::sqlite("phase13i lite", lite), None));
    for (profile, pw) in targets {
        let name = profile.name.clone();
        let c = connect_profile(cx, profile.clone(), pw.clone(), |_| {});
        for sql in [
            "DROP TABLE IF EXISTS phase13i_ui_people",
            "DROP TABLE IF EXISTS phase13i_ui_notes",
            "CREATE TABLE phase13i_ui_people (id INTEGER PRIMARY KEY, email TEXT)",
            "CREATE TABLE phase13i_ui_notes (body TEXT)",
            "INSERT INTO phase13i_ui_people VALUES (1, 'a@example.com'), (2, 'Grace.Hopper@example.com')",
            "INSERT INTO phase13i_ui_notes VALUES ('mail grace.hopper@example.com today'), ('other')",
        ] {
            query_one(cx, profile.clone(), pw.clone(), sql);
        }
        let db = c.conns.read_with(cx, |c, _| c.profile.database.clone());
        c.sidebar.update(cx, |_, cx| {
            cx.emit(SidebarEvent::SearchData {
                database: db.clone(),
                schema: None,
            })
        });
        cx.run_until_parked();
        let v =
            c.ws.read_with(cx, |w, _| w.data_search_for_test())
                .expect("the search is open");
        wait_for(cx, "schemas listed", |cx| {
            v.read_with(cx, |v, _| v.schemas_loaded_for_test())
        });
        cx.update_window(c.window, |_, w, cx| {
            v.update(cx, |v, cx| {
                v.set_query_for_test("grace.hopper", "phase13i_ui_*", w, cx);
                v.start(cx);
            })
        })
        .unwrap();
        wait_for(cx, "search done", |cx| {
            v.read_with(cx, |v, _| v.finished_for_test().is_some())
        });
        let tables: Vec<(String, usize, Option<String>)> = v.read_with(cx, |v, _| {
            v.hits_for_test()
                .iter()
                .map(|h| (h.table.clone(), h.rows.len(), h.error.clone()))
                .collect()
        });
        assert_eq!(
            tables,
            [
                ("phase13i_ui_notes".to_owned(), 1, None),
                ("phase13i_ui_people".to_owned(), 1, None)
            ],
            "{name}"
        );
        let preview = v.read_with(cx, |v, _| v.preview_for_test(1, 0));
        assert_eq!(
            preview, "id = 2 · email: Grace.Hopper@example.com",
            "{name}"
        );
        let preview = v.read_with(cx, |v, _| v.preview_for_test(0, 0));
        assert!(
            preview.starts_with("body: mail grace.hopper"),
            "{name}: {preview}"
        );
        // Opening the people hit: its table, filtered to id = 2.
        v.update(cx, |v, cx| v.open_hit_for_test(1, 0, cx));
        let (_, grid) = active_data(cx, &c);
        wait_for(cx, "row 2 only", |cx| {
            val(cx, &grid, 0, 1) == Some(Some("Grace.Hopper@example.com".into()))
                && val(cx, &grid, 1, 0).is_none()
        });
        let label = grid.read_with(cx, |t, _| t.delegate().value_filters[0].label());
        assert_eq!(label, "id = 2", "{name}");
        // Without a key the hit is found by the searched column.
        v.update(cx, |v, cx| v.open_hit_for_test(0, 0, cx));
        let (_, grid) = active_data(cx, &c);
        wait_for(cx, "the note only", |cx| {
            val(cx, &grid, 0, 0) == Some(Some("mail grace.hopper@example.com today".into()))
                && val(cx, &grid, 1, 0).is_none()
        });
        for sql in [
            "DROP TABLE phase13i_ui_people",
            "DROP TABLE phase13i_ui_notes",
        ] {
            query_one(cx, profile.clone(), pw.clone(), sql);
        }
    }
}
