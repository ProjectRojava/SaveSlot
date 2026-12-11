//! Maps of a result (Phase 12m, VZ-2, ADR-036 §5–6 and ADR-048): geometry decoded from the
//! hex EWKB that PostGIS and CockroachDB print, or points from latitude/longitude columns; the
//! map's coordinate space and reprojection (EPSG:4326 → 3857 only); the view (fit, pan, zoom); the
//! pixel layout the app paints and hit-tests; and the opt-in tile grid. Pure and synchronous: the
//! UI decodes off the main thread and only paints what [`GeoLayout`] computed.

mod layout;
mod project;
mod tiles;
mod view;

use geo_traits::{
    GeometryCollectionTrait as _, GeometryTrait, GeometryType, LineStringTrait as _,
    LineTrait as _, MultiLineStringTrait as _, MultiPointTrait as _, MultiPolygonTrait as _,
    PointTrait as _, PolygonTrait, RectTrait as _, TriangleTrait as _,
};
use geo_types::{Coord, Rect};
use thiserror::Error;

use crate::chart::is_number;
use crate::model::{Cell, ColumnMeta};
use crate::value::{Scalar, TypeCategory, Value, parse};

pub use layout::{GeoLayout, MapShape, feature_on_screen};
pub use project::{lonlat_to_mercator, mercator_to_lonlat};
pub use tiles::{TILE_SIZE, Tile, tile_url, tiles, valid_tile_template};
pub use view::MapView;

/// EPSG code of longitude/latitude on WGS 84, what GPS and `geography` use.
pub const WGS84: u32 = 4326;
/// EPSG code of Web Mercator, what web map tiles use.
pub const WEB_MERCATOR: u32 = 3857;

/// Where a row's location comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeoSource {
    /// A `geometry` or `geography` column.
    Column(String),
    /// Numeric latitude and longitude columns (degrees, WGS 84).
    LatLon { lat: String, lon: String },
}

/// The coordinate space features are drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    /// Web Mercator metres: the data was EPSG:4326 (reprojected) or 3857. Tiles fit this space.
    WebMercator,
    /// Plain x/y as stored, for another SRID (or none): no reprojection, no tiles.
    Planar(Option<u32>),
}

/// One drawable part, in the map's space.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Point(Coord<f64>),
    Line(Vec<Coord<f64>>),
    /// The exterior ring, then holes.
    Polygon(Vec<Vec<Coord<f64>>>),
}

/// A row's geometry: multi-geometries and collections are flattened into their parts.
#[derive(Debug, Clone, PartialEq)]
pub struct Feature {
    /// Index into the result's rows.
    pub row: usize,
    pub shapes: Vec<Shape>,
    pub bbox: Rect<f64>,
}

/// A result's features, ready for [`GeoLayout`].
#[derive(Debug, Clone, PartialEq)]
pub struct GeoData {
    pub features: Vec<Feature>,
    pub space: Space,
    /// Everything, or `None` when there is nothing to draw.
    pub bounds: Option<Rect<f64>>,
    /// Rows with NULL, unreadable or out-of-range locations.
    pub skipped: usize,
    /// Rows with an empty geometry (`POINT EMPTY`, …).
    pub empty: usize,
    /// Rows left out because their SRID differs from the first row's.
    pub other_srid: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GeoError {
    #[error("the column {0} is not in this result")]
    UnknownColumn(String),
    #[error("the column {0} is not a geometry or geography column")]
    NotGeometry(String),
    #[error("the column {0} is not numeric")]
    NotNumeric(String),
}

/// Result columns of type `geometry` or `geography`.
pub fn geometry_columns(categories: &[TypeCategory]) -> Vec<usize> {
    categories
        .iter()
        .enumerate()
        .filter(|(_, c)| **c == TypeCategory::Scalar(Scalar::Geometry))
        .map(|(i, _)| i)
        .collect()
}

/// Numeric result columns, the candidates for latitude and longitude.
pub fn numeric_columns(categories: &[TypeCategory]) -> Vec<usize> {
    categories
        .iter()
        .enumerate()
        .filter(|(_, c)| matches!(c, TypeCategory::Scalar(s) if is_number(*s)))
        .map(|(i, _)| i)
        .collect()
}

/// The first geometry column; otherwise numeric columns named like latitude and longitude.
pub fn suggest(columns: &[ColumnMeta], categories: &[TypeCategory]) -> Option<GeoSource> {
    if let Some(&g) = geometry_columns(categories).first() {
        return columns.get(g).map(|c| GeoSource::Column(c.name.clone()));
    }
    let numeric = numeric_columns(categories);
    let named = |names: &[&str]| {
        numeric
            .iter()
            .filter_map(|i| columns.get(*i))
            .find(|c| names.contains(&c.name.to_ascii_lowercase().as_str()))
            .map(|c| c.name.clone())
    };
    Some(GeoSource::LatLon {
        lat: named(&["lat", "latitude", "y"])?,
        lon: named(&["lon", "lng", "long", "longitude", "x"])?,
    })
}

/// Decode every row's location from `source`.
pub fn build(
    source: &GeoSource,
    columns: &[ColumnMeta],
    categories: &[TypeCategory],
    rows: &[Vec<Cell>],
) -> Result<GeoData, GeoError> {
    let find = |name: &str| {
        columns
            .iter()
            .position(|c| c.name == name)
            .ok_or_else(|| GeoError::UnknownColumn(name.to_string()))
    };
    let category = |i: usize| categories.get(i).copied();
    let mut data = GeoData {
        features: Vec::new(),
        space: Space::WebMercator,
        bounds: None,
        skipped: 0,
        empty: 0,
        other_srid: 0,
    };
    match source {
        GeoSource::LatLon { lat, lon } => {
            let (lat_i, lon_i) = (find(lat)?, find(lon)?);
            for (i, name) in [(lat_i, lat), (lon_i, lon)] {
                if !matches!(category(i), Some(TypeCategory::Scalar(s)) if is_number(s)) {
                    return Err(GeoError::NotNumeric(name.clone()));
                }
            }
            for (r, row) in rows.iter().enumerate() {
                let num = |i: usize| -> Option<f64> {
                    let text = row.get(i)?.as_str()?;
                    let v = match parse(category(i)?, text) {
                        Value::Int(v) => v as f64,
                        Value::Decimal(d) => rust_decimal::prelude::ToPrimitive::to_f64(&d)?,
                        Value::Float(f) => f,
                        _ => return None,
                    };
                    v.is_finite().then_some(v)
                };
                match (num(lat_i), num(lon_i)) {
                    (Some(la), Some(lo)) if la.abs() <= 90.0 && lo.abs() <= 180.0 => {
                        let c = lonlat_to_mercator(Coord { x: lo, y: la });
                        data.push(r, vec![Shape::Point(c)]);
                    }
                    _ => data.skipped += 1,
                }
            }
        }
        GeoSource::Column(name) => {
            let g = find(name)?;
            if category(g) != Some(TypeCategory::Scalar(Scalar::Geometry)) {
                return Err(GeoError::NotGeometry(name.clone()));
            }
            // The first SRID seen decides the space; rows in another SRID would land in the wrong
            // place, so they are counted and left out.
            let mut first_srid: Option<Option<u32>> = None;
            for (r, row) in rows.iter().enumerate() {
                let Some(Value::Geometry(view)) = row
                    .get(g)
                    .and_then(Cell::as_str)
                    .map(|t| parse(TypeCategory::Scalar(Scalar::Geometry), t))
                else {
                    data.skipped += 1;
                    continue;
                };
                let Ok(wkb) = wkb::reader::read_wkb(&view.bytes) else {
                    data.skipped += 1;
                    continue;
                };
                let srid = view.srid.filter(|s| *s != 0);
                match first_srid {
                    None => {
                        first_srid = Some(srid);
                        data.space = match srid {
                            Some(WGS84) | Some(WEB_MERCATOR) => Space::WebMercator,
                            other => Space::Planar(other),
                        };
                    }
                    Some(s) if s != srid => {
                        data.other_srid += 1;
                        continue;
                    }
                    Some(_) => {}
                }
                let mut shapes = Vec::new();
                walk(&wkb, &mut shapes);
                if srid == Some(WGS84) {
                    for s in &mut shapes {
                        reproject(s);
                    }
                }
                if shapes.is_empty() {
                    data.empty += 1;
                } else {
                    data.push(r, shapes);
                }
            }
        }
    }
    Ok(data)
}

impl GeoData {
    fn push(&mut self, row: usize, shapes: Vec<Shape>) {
        let Some(bbox) = bbox(&shapes) else {
            self.empty += 1;
            return;
        };
        self.bounds = Some(match self.bounds {
            None => bbox,
            Some(b) => Rect::new(
                Coord {
                    x: b.min().x.min(bbox.min().x),
                    y: b.min().y.min(bbox.min().y),
                },
                Coord {
                    x: b.max().x.max(bbox.max().x),
                    y: b.max().y.max(bbox.max().y),
                },
            ),
        });
        self.features.push(Feature { row, shapes, bbox });
    }

    /// The feature drawn for result row `row`, if any.
    pub fn feature_of_row(&self, row: usize) -> Option<usize> {
        // Features are in row order.
        self.features.binary_search_by_key(&row, |f| f.row).ok()
    }
}

fn bbox(shapes: &[Shape]) -> Option<Rect<f64>> {
    let mut coords = shapes
        .iter()
        .flat_map(|s| -> Box<dyn Iterator<Item = &Coord<f64>>> {
            match s {
                Shape::Point(c) => Box::new(std::iter::once(c)),
                Shape::Line(l) => Box::new(l.iter()),
                Shape::Polygon(rings) => Box::new(rings.iter().flatten()),
            }
        });
    let first = *coords.next()?;
    let (lo, hi) = coords.fold((first, first), |(lo, hi), c| {
        (
            Coord {
                x: lo.x.min(c.x),
                y: lo.y.min(c.y),
            },
            Coord {
                x: hi.x.max(c.x),
                y: hi.y.max(c.y),
            },
        )
    });
    Some(Rect::new(lo, hi))
}

fn reproject(shape: &mut Shape) {
    match shape {
        Shape::Point(c) => *c = lonlat_to_mercator(*c),
        Shape::Line(l) => l.iter_mut().for_each(|c| *c = lonlat_to_mercator(*c)),
        Shape::Polygon(rings) => rings
            .iter_mut()
            .flatten()
            .for_each(|c| *c = lonlat_to_mercator(*c)),
    }
}

fn coord(c: impl geo_traits::CoordTrait<T = f64>) -> Option<Coord<f64>> {
    let (x, y) = (c.x(), c.y());
    (x.is_finite() && y.is_finite()).then_some(Coord { x, y })
}

fn line(coords: impl Iterator<Item = Option<Coord<f64>>>) -> Option<Vec<Coord<f64>>> {
    let v: Vec<Coord<f64>> = coords.flatten().collect();
    (!v.is_empty()).then_some(v)
}

fn polygon(p: &impl PolygonTrait<T = f64>) -> Option<Shape> {
    let mut rings: Vec<Vec<Coord<f64>>> = Vec::new();
    rings.extend(p.exterior().and_then(|e| line(e.coords().map(coord))));
    rings.extend(p.interiors().filter_map(|i| line(i.coords().map(coord))));
    (!rings.is_empty()).then_some(Shape::Polygon(rings))
}

/// Flatten a geometry into drawable parts (x/y only: Z and M are dropped). Empty parts, and
/// points with non-finite coordinates, are skipped one by one rather than dropping the whole value.
fn walk<G: GeometryTrait<T = f64>>(g: &G, out: &mut Vec<Shape>) {
    match g.as_type() {
        GeometryType::Point(p) => out.extend(p.coord().and_then(coord).map(Shape::Point)),
        GeometryType::LineString(l) => out.extend(line(l.coords().map(coord)).map(Shape::Line)),
        GeometryType::Polygon(p) => out.extend(polygon(p)),
        GeometryType::MultiPoint(m) => out.extend(
            m.points()
                .filter_map(|p| p.coord().and_then(coord))
                .map(Shape::Point),
        ),
        GeometryType::MultiLineString(m) => out.extend(
            m.line_strings()
                .filter_map(|l| line(l.coords().map(coord)))
                .map(Shape::Line),
        ),
        GeometryType::MultiPolygon(m) => {
            out.extend(m.polygons().filter_map(|p| polygon(&p)));
        }
        GeometryType::GeometryCollection(c) => {
            for g in c.geometries() {
                walk(&g, out);
            }
        }
        GeometryType::Rect(r) => {
            if let (Some(a), Some(b)) = (coord(r.min()), coord(r.max())) {
                out.push(Shape::Polygon(vec![vec![
                    a,
                    Coord { x: b.x, y: a.y },
                    b,
                    Coord { x: a.x, y: b.y },
                ]]));
            }
        }
        GeometryType::Triangle(t) => {
            out.extend(
                line([t.first(), t.second(), t.third()].into_iter().map(coord))
                    .map(|r| Shape::Polygon(vec![r])),
            );
        }
        GeometryType::Line(l) => {
            out.extend(line([l.start(), l.end()].into_iter().map(coord)).map(Shape::Line));
        }
    }
}

#[cfg(test)]
mod tests;
