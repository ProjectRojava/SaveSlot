//! Phase 12m: geometry and geography values as the servers send them (hex EWKB in the text
//! protocol) become map features. PostGIS needs `SAVESLOT_TEST_POSTGIS_URL`; CockroachDB's built-in
//! spatial types run on `SAVESLOT_TEST_CRDB_URL`.

mod common;

use saveslot_core::geo::{GeoSource, Shape, Space, build};
use saveslot_core::value::TypeCategory;
use saveslot_core::{ExecOptions, ResultSet, StatementOutcome, dialect_for};
use saveslot_pg::{DriverRuntime, SessionHandle};
use std::sync::Arc;

struct Env {
    _rt: DriverRuntime,
    s: SessionHandle,
}

fn env(url: &str) -> Env {
    let rt = DriverRuntime::with_defaults().unwrap();
    let s = common::block_on(common::connect_url(&rt, url)).unwrap();
    Env { _rt: rt, s }
}

fn run(e: &Env, sql: &str) -> Option<Arc<ResultSet>> {
    let r = common::block_on(e.s.execute(sql, ExecOptions::default())).unwrap();
    match r.outcome {
        StatementOutcome::Rows(rs) => Some(rs),
        StatementOutcome::Error(err) => panic!("{sql}: {err:?}"),
        _ => None,
    }
}

fn map(e: &Env, sql: &str, column: &str) -> saveslot_core::geo::GeoData {
    let rs = run(e, sql).expect("rows");
    let dialect = dialect_for(e.s.info().engine);
    let categories: Vec<TypeCategory> = rs
        .columns
        .iter()
        .map(|c| TypeCategory::of_column(dialect, c))
        .collect();
    build(
        &GeoSource::Column(column.into()),
        &rs.columns,
        &categories,
        &rs.rows,
    )
    .expect("a geometry column")
}

const SHAPES: &str = "INSERT INTO {t} VALUES\n\
    (1, ST_GeomFromText('POINT(-0.1276 51.5072)', 4326)),\n\
    (2, ST_GeomFromText('LINESTRING(-0.2 51.4, 2.35 48.85)', 4326)),\n\
    (3, ST_GeomFromText('POLYGON((0 50, 2 50, 2 52, 0 52, 0 50), (0.5 50.5, 1 50.5, 1 51, 0.5 50.5))', 4326)),\n\
    (4, ST_GeomFromText('MULTIPOINT((1 1), (2 2))', 4326)),\n\
    (5, ST_GeomFromText('GEOMETRYCOLLECTION(POINT(3 3), LINESTRING(0 0, 1 1))', 4326)),\n\
    (6, ST_GeomFromText('POINT EMPTY', 4326)),\n\
    (7, NULL)";

/// The same fixture on both servers: every kind of shape, an empty geometry and a NULL.
fn check_shapes(e: &Env, t: &str) {
    run(e, &format!("DROP TABLE IF EXISTS {t}"));
    run(
        e,
        &format!("CREATE TABLE {t} (id int PRIMARY KEY, geom geometry(Geometry, 4326))"),
    );
    run(e, &SHAPES.replace("{t}", t));
    let d = map(e, &format!("SELECT id, geom FROM {t} ORDER BY id"), "geom");
    assert_eq!(d.space, Space::WebMercator);
    assert_eq!(
        d.features.iter().map(|f| f.row).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4]
    );
    assert_eq!((d.empty, d.skipped, d.other_srid), (1, 1, 0));
    assert!(matches!(d.features[0].shapes[..], [Shape::Point(_)]));
    assert!(matches!(&d.features[1].shapes[..], [Shape::Line(l)] if l.len() == 2));
    assert!(matches!(&d.features[2].shapes[..], [Shape::Polygon(r)] if r.len() == 2));
    assert_eq!(d.features[3].shapes.len(), 2, "multipoint parts");
    assert!(matches!(
        &d.features[4].shapes[..],
        [Shape::Point(_), Shape::Line(_)]
    ));
    // London lands where Web Mercator puts it.
    let Shape::Point(london) = d.features[0].shapes[0] else {
        unreachable!()
    };
    assert!((london.x - -14_204.367).abs() < 0.01, "{london:?}");
    assert!((london.y - 6_711_506.705).abs() < 0.01, "{london:?}");
    run(e, &format!("DROP TABLE {t}"));
}

fn check_geography_and_planar(e: &Env, t: &str) {
    run(e, &format!("DROP TABLE IF EXISTS {t}"));
    run(
        e,
        &format!("CREATE TABLE {t} (id int PRIMARY KEY, place geography, plan geometry)"),
    );
    run(
        e,
        &format!(
            "INSERT INTO {t} VALUES \
             (1, ST_GeogFromText('POINT(2.3522 48.8566)'), ST_GeomFromText('POINT(652000 6862000)', 2154)), \
             (2, ST_GeogFromText('POINT(13.405 52.52)'), ST_GeomFromText('POINT(653000 6863000)', 2154))"
        ),
    );
    let sql = format!("SELECT id, place, plan FROM {t} ORDER BY id");
    let geog = map(e, &sql, "place");
    assert_eq!(geog.space, Space::WebMercator, "geography is EPSG:4326");
    assert_eq!(geog.features.len(), 2);
    let plan = map(e, &sql, "plan");
    assert_eq!(plan.space, Space::Planar(Some(2154)));
    assert!(matches!(
        plan.features[0].shapes[..],
        [Shape::Point(c)] if c.x == 652_000.0 && c.y == 6_862_000.0
    ));
    run(e, &format!("DROP TABLE {t}"));
}

#[test]
fn postgis_values_become_map_features() {
    let Some(url) = std::env::var("SAVESLOT_TEST_POSTGIS_URL")
        .ok()
        .filter(|u| !u.is_empty())
    else {
        eprintln!("SKIP: SAVESLOT_TEST_POSTGIS_URL is not set");
        return;
    };
    let e = env(&url);
    run(&e, "CREATE EXTENSION IF NOT EXISTS postgis");
    check_shapes(&e, "phase12m_pg_shapes");
    check_geography_and_planar(&e, "phase12m_pg_places");
}

#[test]
fn cockroach_spatial_values_become_map_features() {
    let Some(url) = common::crdb_url() else {
        return;
    };
    let e = env(&url);
    check_shapes(&e, "phase12m_crdb_shapes");
    check_geography_and_planar(&e, "phase12m_crdb_places");
}
