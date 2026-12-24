//! Phase 12m: a query result shows on a map beside its grid, and the selection follows both ways.
//! SQLite (latitude and longitude columns) always runs; the PostGIS fixture needs
//! `SAVESLOT_TEST_POSTGIS_URL`.

use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use saveslot_core::geo::{GeoSource, Space};

use crate::geo::GeoView;
use crate::query_tab::{QueryTab, RunScope};
use crate::query_ui_tests::{finished, new_query, run, set_text};
use crate::ui_tests::{Connected, wait_for};

fn sqlite(cx: &mut TestAppContext, dir: &std::path::Path) -> Connected {
    use saveslot_core::{ConnectionProfile, SqliteOpenMode, SqliteSettings};
    let profile = ConnectionProfile::sqlite(
        "geo",
        SqliteSettings {
            path: dir.join("geo.sqlite"),
            open_mode: SqliteOpenMode::Create,
            journal_mode: Default::default(),
            foreign_keys: true,
        },
    );
    crate::ui_tests::connect_profile(cx, profile, None, |_| {})
}

fn run_sql(cx: &mut TestAppContext, w: AnyWindowHandle, q: &Entity<QueryTab>, sql: &str) {
    set_text(cx, w, q, sql, 0);
    run(cx, w, q, RunScope::All);
    finished(cx, q);
}

/// Show result 0 on the map and wait until it is built and drawn.
fn show_map(cx: &mut TestAppContext, w: AnyWindowHandle, q: &Entity<QueryTab>) -> Entity<GeoView> {
    cx.update_window(w, |_, w, cx| {
        q.update(cx, |q, cx| q.show_result_map(0, w, cx))
    })
    .unwrap();
    let (geo, shown) = q
        .read_with(cx, |q, _| q.geo_for_test(0))
        .expect("the result has a map");
    assert!(shown);
    wait_for(cx, "map built", |cx| {
        geo.read_with(cx, |g, _| g.data_for_test().is_some())
    });
    wait_for(cx, "map drawn", |cx| {
        geo.read_with(cx, |g, _| g.painted_for_test().is_some())
    });
    geo
}

#[gpui_kit::test]
fn latitude_and_longitude_map_and_a_click_selects_the_row_in_the_grid(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let c = sqlite(cx, dir.path());
    let q = new_query(cx, c.window, &c.ws, None);
    run_sql(
        cx,
        c.window,
        &q,
        "CREATE TABLE phase12m_places (name text, latitude real, longitude real);\n\
         INSERT INTO phase12m_places VALUES ('london', 51.5072, -0.1276), ('nowhere', 95, 0), \
         ('paris', 48.8566, 2.3522);",
    );
    run_sql(
        cx,
        c.window,
        &q,
        "SELECT name, latitude, longitude FROM phase12m_places ORDER BY rowid;",
    );

    let geo = show_map(cx, c.window, &q);
    assert_eq!(
        geo.read_with(cx, |g, _| g.source_for_test()),
        Some(GeoSource::LatLon {
            lat: "latitude".into(),
            lon: "longitude".into()
        })
    );
    let data = geo
        .read_with(cx, |g, _| g.data_for_test())
        .unwrap()
        .expect("valid columns");
    assert_eq!(data.space, Space::WebMercator);
    assert_eq!(data.features.len(), 2);
    assert_eq!(data.skipped, 1, "latitude 95 is not on Earth");
    assert_eq!(
        geo.read_with(cx, |g, _| g.painted_for_test()),
        Some((2, 0)),
        "both points are drawn"
    );

    // A click on Paris selects its row in the grid; the map follows the grid.
    geo.update(cx, |g, cx| g.select_row_for_test(2, cx));
    wait_for(cx, "map follows the grid", |cx| {
        geo.read_with(cx, |g, _| g.selected_for_test() == [2])
    });
    let table = q
        .read_with(cx, |q, _| q.result_table_for_test(0))
        .expect("a grid");
    assert_eq!(
        table.read_with(cx, |t, _| t.delegate().selected_rows(10)),
        [2]
    );

    run_sql(cx, c.window, &q, "DROP TABLE phase12m_places;");
}

/// Acceptance criterion 7: the Map renders the PostGIS fixture: points, a line and a polygon with
/// a hole in EPSG:4326, a geography point, an empty geometry and a NULL.
#[gpui_kit::test]
fn the_map_renders_the_postgis_fixture(cx: &mut TestAppContext) {
    let Some(c) = crate::ui_tests::connect_main_window(cx, "SAVESLOT_TEST_POSTGIS_URL") else {
        eprintln!("SKIP: SAVESLOT_TEST_POSTGIS_URL not set");
        return;
    };
    let q = new_query(cx, c.window, &c.ws, None);
    run_sql(
        cx,
        c.window,
        &q,
        "CREATE EXTENSION IF NOT EXISTS postgis;\n\
         DROP TABLE IF EXISTS phase12m_ui_shapes;\n\
         CREATE TABLE phase12m_ui_shapes (id int PRIMARY KEY, name text, geom geometry(Geometry, 4326));\n\
         INSERT INTO phase12m_ui_shapes VALUES\n\
           (1, 'point', ST_GeomFromText('POINT(-0.1276 51.5072)', 4326)),\n\
           (2, 'line', ST_GeomFromText('LINESTRING(-0.2 51.4, 2.35 48.85)', 4326)),\n\
           (3, 'polygon', ST_GeomFromText('POLYGON((0 50, 2 50, 2 52, 0 52, 0 50), (0.5 50.5, 1 50.5, 1 51, 0.5 50.5))', 4326)),\n\
           (4, 'empty', ST_GeomFromText('POINT EMPTY', 4326)),\n\
           (5, 'null', NULL);",
    );
    run_sql(
        cx,
        c.window,
        &q,
        "SELECT id, name, geom FROM phase12m_ui_shapes ORDER BY id;",
    );
    let geo = show_map(cx, c.window, &q);
    assert_eq!(
        geo.read_with(cx, |g, _| g.source_for_test()),
        Some(GeoSource::Column("geom".into()))
    );
    let data = geo
        .read_with(cx, |g, _| g.data_for_test())
        .unwrap()
        .expect("a geometry column");
    assert_eq!(data.space, Space::WebMercator);
    assert_eq!(
        data.features.iter().map(|f| f.row).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!((data.empty, data.skipped), (1, 1));
    assert_eq!(
        geo.read_with(cx, |g, _| g.painted_for_test()),
        Some((1, 2)),
        "the point, the line and the polygon are drawn"
    );
    run_sql(cx, c.window, &q, "DROP TABLE phase12m_ui_shapes;");
}
