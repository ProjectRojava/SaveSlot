use super::*;

/// Hex EWKB as PostGIS prints it (little-endian, SRID flag when `srid` is set).
struct Ewkb {
    bytes: Vec<u8>,
}

const Z: u32 = 0x8000_0000;

impl Ewkb {
    fn new(kind: u32, srid: Option<u32>) -> Self {
        let mut bytes = vec![1u8];
        let flagged = kind | if srid.is_some() { 0x2000_0000 } else { 0 };
        bytes.extend(flagged.to_le_bytes());
        if let Some(s) = srid {
            bytes.extend(s.to_le_bytes());
        }
        Ewkb { bytes }
    }
    fn n(mut self, v: u32) -> Self {
        self.bytes.extend(v.to_le_bytes());
        self
    }
    fn xy(mut self, x: f64, y: f64) -> Self {
        self.bytes.extend(x.to_le_bytes());
        self.bytes.extend(y.to_le_bytes());
        self
    }
    fn f(mut self, v: f64) -> Self {
        self.bytes.extend(v.to_le_bytes());
        self
    }
    /// A nested geometry (no SRID inside, as PostGIS writes them).
    fn sub(mut self, g: Ewkb) -> Self {
        self.bytes.extend(g.bytes);
        self
    }
    fn hex(&self) -> String {
        self.bytes.iter().map(|b| format!("{b:02X}")).collect()
    }
}

fn point(srid: Option<u32>, x: f64, y: f64) -> Ewkb {
    Ewkb::new(1, srid).xy(x, y)
}

fn col(name: &str) -> ColumnMeta {
    ColumnMeta {
        name: name.into(),
        type_oid: 0,
        type_name: None,
        origin: None,
    }
}

const GEOM: TypeCategory = TypeCategory::Scalar(Scalar::Geometry);

fn one_column(cells: &[Option<String>]) -> (Vec<ColumnMeta>, Vec<TypeCategory>, Vec<Vec<Cell>>) {
    let rows = cells
        .iter()
        .map(|c| vec![c.as_ref().map_or(Cell::Null, |t| Cell::text(t.as_str()))])
        .collect();
    (vec![col("g")], vec![GEOM], rows)
}

fn build_geom(cells: &[Option<String>]) -> GeoData {
    let (c, k, r) = one_column(cells);
    build(&GeoSource::Column("g".into()), &c, &k, &r).unwrap()
}

#[test]
fn wgs84_points_are_reprojected_to_web_mercator() {
    let d = build_geom(&[
        Some(point(Some(WGS84), -0.1276, 51.5072).hex()),
        None,
        Some("not hex".into()),
        Some(point(Some(WGS84), 2.3522, 48.8566).hex()),
    ]);
    assert_eq!(d.space, Space::WebMercator);
    assert_eq!(d.skipped, 2, "a NULL and an unreadable value");
    assert_eq!(d.features.iter().map(|f| f.row).collect::<Vec<_>>(), [0, 3]);
    let Shape::Point(london) = d.features[0].shapes[0] else {
        panic!("a point")
    };
    let expected = lonlat_to_mercator(Coord {
        x: -0.1276,
        y: 51.5072,
    });
    assert!((london.x - expected.x).abs() < 1e-6 && (london.y - expected.y).abs() < 1e-6);
    let b = d.bounds.expect("bounds");
    assert!(b.min().x < b.max().x && b.min().y < b.max().y);
    assert_eq!(d.feature_of_row(3), Some(1));
    assert_eq!(d.feature_of_row(1), None);
}

#[test]
fn a_web_mercator_polygon_with_a_hole_is_kept_as_is() {
    let ring = |r: f64| {
        Ewkb::new(0, None)
            .n(5)
            .xy(-r, -r)
            .xy(r, -r)
            .xy(r, r)
            .xy(-r, r)
            .xy(-r, -r)
    };
    let mut poly = Ewkb::new(3, Some(WEB_MERCATOR)).n(2);
    for r in [ring(100.0), ring(10.0)] {
        // Rings carry no byte-order or type header: append the points only.
        poly.bytes.extend(&r.bytes[5..]);
    }
    let d = build_geom(&[Some(poly.hex())]);
    assert_eq!(d.space, Space::WebMercator);
    let Shape::Polygon(rings) = &d.features[0].shapes[0] else {
        panic!("a polygon")
    };
    assert_eq!(rings.len(), 2);
    assert_eq!(rings[0][2], Coord { x: 100.0, y: 100.0 });
}

#[test]
fn another_srid_is_planar_and_rows_in_a_different_srid_are_left_out() {
    let d = build_geom(&[
        Some(point(Some(2154), 652_000.0, 6_862_000.0).hex()),
        Some(point(Some(WGS84), 2.0, 48.0).hex()),
        Some(point(Some(2154), 653_000.0, 6_863_000.0).hex()),
    ]);
    assert_eq!(d.space, Space::Planar(Some(2154)));
    assert_eq!(d.features.len(), 2);
    assert_eq!(d.other_srid, 1);
    let Shape::Point(p) = d.features[0].shapes[0] else {
        panic!("a point")
    };
    assert_eq!(
        p,
        Coord {
            x: 652_000.0,
            y: 6_862_000.0
        }
    );
    // No SRID at all: plain coordinates too.
    let d = build_geom(&[Some(point(None, 1.0, 2.0).hex())]);
    assert_eq!(d.space, Space::Planar(None));
}

#[test]
fn empty_geometries_are_counted_and_empty_parts_skipped() {
    let empty = point(Some(WGS84), f64::NAN, f64::NAN);
    let multi = Ewkb::new(4, Some(WGS84))
        .n(2)
        .sub(point(None, f64::NAN, f64::NAN))
        .sub(point(None, 10.0, 20.0));
    let d = build_geom(&[Some(empty.hex()), Some(multi.hex())]);
    assert_eq!(d.empty, 1);
    assert_eq!(d.features.len(), 1);
    assert_eq!(d.features[0].shapes.len(), 1, "the empty part is skipped");
}

#[test]
fn collections_are_flattened_and_z_is_dropped() {
    let line = Ewkb::new(2, None).n(2).xy(0.0, 0.0).xy(1.0, 1.0);
    let point_z = Ewkb::new(1 | Z, None).xy(5.0, 6.0).f(99.0);
    let collection = Ewkb::new(7, Some(3857)).n(2).sub(line).sub(point_z);
    let d = build_geom(&[Some(collection.hex())]);
    let shapes = &d.features[0].shapes;
    assert_eq!(shapes.len(), 2);
    assert!(matches!(&shapes[0], Shape::Line(l) if l.len() == 2));
    assert_eq!(shapes[1], Shape::Point(Coord { x: 5.0, y: 6.0 }));
}

#[test]
fn latitude_and_longitude_columns_make_points() {
    let columns = vec![col("name"), col("latitude"), col("lng")];
    let categories = vec![
        TypeCategory::Scalar(Scalar::Text),
        TypeCategory::Scalar(Scalar::Numeric),
        TypeCategory::Scalar(Scalar::Float64),
    ];
    let source = suggest(&columns, &categories).expect("found by name");
    assert_eq!(
        source,
        GeoSource::LatLon {
            lat: "latitude".into(),
            lon: "lng".into()
        }
    );
    let rows: Vec<Vec<Cell>> = [("a", "51.5", "-0.12"), ("b", "95", "0"), ("c", "NULL", "1")]
        .iter()
        .map(|(n, la, lo)| {
            [*n, *la, *lo]
                .iter()
                .map(|t| {
                    if *t == "NULL" {
                        Cell::Null
                    } else {
                        Cell::text(*t)
                    }
                })
                .collect()
        })
        .collect();
    let d = build(&source, &columns, &categories, &rows).unwrap();
    assert_eq!(d.space, Space::WebMercator);
    assert_eq!(d.features.len(), 1);
    assert_eq!(d.skipped, 2, "latitude 95 and a NULL");
}

#[test]
fn a_geometry_column_is_suggested_first_and_wrong_columns_are_refused() {
    let columns = vec![col("lat"), col("lon"), col("geom")];
    let categories = vec![
        TypeCategory::Scalar(Scalar::Float64),
        TypeCategory::Scalar(Scalar::Float64),
        GEOM,
    ];
    assert_eq!(
        suggest(&columns, &categories),
        Some(GeoSource::Column("geom".into()))
    );
    assert_eq!(
        build(&GeoSource::Column("lat".into()), &columns, &categories, &[]),
        Err(GeoError::NotGeometry("lat".into()))
    );
    assert_eq!(
        build(
            &GeoSource::LatLon {
                lat: "geom".into(),
                lon: "lon".into()
            },
            &columns,
            &categories,
            &[]
        ),
        Err(GeoError::NotNumeric("geom".into()))
    );
    assert_eq!(
        build(
            &GeoSource::Column("nope".into()),
            &columns,
            &categories,
            &[]
        ),
        Err(GeoError::UnknownColumn("nope".into()))
    );
    assert_eq!(
        suggest(&[col("a")], &[TypeCategory::Scalar(Scalar::Int)]),
        None
    );
}

#[test]
fn fitting_the_data_and_laying_it_out_puts_every_point_on_screen() {
    let d = build_geom(
        &(0..50)
            .map(|i| Some(point(Some(WGS84), -10.0 + i as f64, 40.0 + (i % 7) as f64).hex()))
            .collect::<Vec<_>>(),
    );
    let v = MapView::fit(d.bounds.unwrap(), 800.0, 600.0, 1_000.0);
    let l = GeoLayout::new(&d, &v, 800.0, 600.0);
    assert_eq!(l.dots.len(), 50);
    assert!(
        l.dots
            .iter()
            .all(|(x, y, _)| *x >= 0.0 && *x <= 800.0 && *y >= 0.0 && *y <= 600.0)
    );
}
