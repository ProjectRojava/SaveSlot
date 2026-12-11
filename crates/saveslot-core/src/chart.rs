//! Charts of a result (Phase 12l, VZ-1, ADR-036 and ADR-047): the user's settings, the series
//! built from typed values, their downsampling, the pixel layout both the screen and the exports
//! draw, and the SVG writer. Pure and synchronous; the UI builds series off the main thread and
//! only paints what [`ChartLayout`] computed.
//!
//! Values come from the cell text through [`crate::value::parse`]; nothing here is written back.
//! Numbers become `f64` (a chart's precision); a value that is not a finite number is skipped and
//! counted, never guessed. Dates and timestamps plot by their wall-clock time as the server printed
//! it (a `timestamptz` in the session's zone), so the axis reads like the grid.

mod layout;
mod scale;
mod svg;
mod view;

use std::cmp::Ordering;
use std::collections::HashMap;

use chrono::{NaiveDateTime, NaiveTime};
use rust_decimal::prelude::ToPrimitive as _;
use thiserror::Error;

use crate::EngineKind;
use crate::model::{Cell, ColumnMeta};
use crate::value::{Scalar, TypeCategory, Value, compare_cells, parse};

pub use layout::{ChartLayout, LayoutShape, PlotRect, Target, Tick};
pub use svg::{SvgPalette, to_svg};
pub use view::{XView, downsample};

/// Series a chart shows at most; the rest are left out and counted.
pub const MAX_SERIES: usize = 24;
/// Slices a pie shows; the rest are summed into one "Other" slice.
pub const MAX_SLICES: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChartKind {
    Line,
    Area,
    Bar,
    Scatter,
    Pie,
}

impl ChartKind {
    pub const ALL: [ChartKind; 5] = [
        ChartKind::Line,
        ChartKind::Area,
        ChartKind::Bar,
        ChartKind::Scatter,
        ChartKind::Pie,
    ];

    /// Whether a numeric or time x column is placed by value (otherwise its texts are categories).
    fn continuous_x(self) -> bool {
        matches!(self, ChartKind::Line | ChartKind::Area | ChartKind::Scatter)
    }
}

/// How the values of rows that share an x value (and series) are combined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Aggregation {
    /// One point per row.
    None,
    Sum,
    Avg,
    /// Rows with a non-NULL value (any type), or rows when no value column is chosen.
    Count,
    Min,
    Max,
}

impl Aggregation {
    pub const ALL: [Aggregation; 6] = [
        Aggregation::None,
        Aggregation::Sum,
        Aggregation::Avg,
        Aggregation::Count,
        Aggregation::Min,
        Aggregation::Max,
    ];
}

/// The order of categories (bar, pie, and line/area over text). A numeric or time axis is always
/// in x order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChartSort {
    /// As the rows came.
    Result,
    XAscending,
    XDescending,
    /// By the first series' value.
    ValueAscending,
    ValueDescending,
}

impl ChartSort {
    pub const ALL: [ChartSort; 5] = [
        ChartSort::Result,
        ChartSort::XAscending,
        ChartSort::XDescending,
        ChartSort::ValueAscending,
        ChartSort::ValueDescending,
    ];
}

/// What the user chose. Columns are kept by name, so the settings stay meaningful for a result
/// of another shape (a missing column is reported, not silently dropped).
#[derive(Debug, Clone, PartialEq)]
pub struct ChartSettings {
    pub kind: ChartKind,
    /// `None` plots against the row number.
    pub x: Option<String>,
    /// Value columns, one series each (times the split values).
    pub y: Vec<String>,
    /// A column whose values split every value column into one series per value.
    pub split: Option<String>,
    pub aggregation: Aggregation,
    pub sort: ChartSort,
}

impl ChartSettings {
    /// A first guess: x is the first date/time column, else the first non-numeric one; the value is
    /// the first numeric column that is not x. A time or numeric x draws lines, text draws bars.
    pub fn suggest(columns: &[ColumnMeta], categories: &[TypeCategory]) -> Self {
        let scalar = |i: usize| match categories.get(i) {
            Some(TypeCategory::Scalar(s)) => Some(*s),
            _ => None,
        };
        let n = columns.len();
        let x = (0..n)
            .find(|i| scalar(*i).is_some_and(is_time))
            .or_else(|| (0..n).find(|i| !scalar(*i).is_some_and(is_number)));
        let y = (0..n).find(|i| Some(*i) != x && scalar(*i).is_some_and(is_number));
        let kind = match x.and_then(scalar) {
            Some(s) if is_time(s) || is_number(s) => ChartKind::Line,
            Some(_) => ChartKind::Bar,
            None => ChartKind::Line,
        };
        ChartSettings {
            kind,
            x: x.and_then(|i| columns.get(i)).map(|c| c.name.clone()),
            y: y.and_then(|i| columns.get(i))
                .map(|c| c.name.clone())
                .into_iter()
                .collect(),
            split: None,
            aggregation: Aggregation::None,
            sort: ChartSort::Result,
        }
    }
}

/// How x values are placed.
#[derive(Debug, Clone, PartialEq)]
pub enum XAxis {
    /// Evenly spaced labels; a point's `x` is the label's index.
    Category(Vec<String>),
    Number,
    /// Seconds since 1970-01-01 00:00 of the wall-clock time (see the module docs).
    Time,
}

/// One drawn value: where it sits and which result row it came from (for an aggregated point,
/// the first row of its group), so a hovered point is always a real row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartPoint {
    pub x: f64,
    pub y: f64,
    pub row: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub name: String,
    /// In x order.
    pub points: Vec<ChartPoint>,
}

/// A result turned into series, ready for [`ChartLayout`].
#[derive(Debug, Clone, PartialEq)]
pub struct ChartData {
    pub kind: ChartKind,
    pub x_axis: XAxis,
    /// The x column's name, or empty for row numbers.
    pub x_label: String,
    pub series: Vec<Series>,
    /// Rows left out because x or a value was NULL or not a number/time (for a pie, also values
    /// that are not positive).
    pub skipped: usize,
    /// Series left out beyond [`MAX_SERIES`].
    pub dropped_series: usize,
}

impl ChartData {
    pub fn point_count(&self) -> usize {
        self.series.iter().map(|s| s.points.len()).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ChartError {
    #[error("choose a value column")]
    NoValue,
    #[error("the column {0} is not in this result")]
    UnknownColumn(String),
    #[error("the column {0} is not numeric; choose Count, or another column")]
    NotNumeric(String),
}

/// Build the series for `settings` from a result's rows. `categories` are the columns' typed
/// categories; `engine` orders text and typed x values the way the server would.
pub fn build(
    settings: &ChartSettings,
    columns: &[ColumnMeta],
    categories: &[TypeCategory],
    rows: &[Vec<Cell>],
    engine: EngineKind,
) -> Result<ChartData, ChartError> {
    let find = |name: &str| {
        columns
            .iter()
            .position(|c| c.name == name)
            .ok_or_else(|| ChartError::UnknownColumn(name.to_string()))
    };
    let category = |i: usize| {
        categories
            .get(i)
            .copied()
            .unwrap_or(TypeCategory::Scalar(Scalar::Other))
    };
    let x_col = settings.x.as_deref().map(find).transpose()?;
    let split_col = settings.split.as_deref().map(find).transpose()?;
    let y_cols = settings
        .y
        .iter()
        .map(|n| find(n))
        .collect::<Result<Vec<_>, _>>()?;
    let count = settings.aggregation == Aggregation::Count;
    if y_cols.is_empty() && !count {
        return Err(ChartError::NoValue);
    }
    if !count
        && let Some(&bad) = y_cols
            .iter()
            .find(|i| !matches!(category(**i), TypeCategory::Scalar(s) if is_number(s)))
    {
        return Err(ChartError::NotNumeric(columns[bad].name.clone()));
    }

    let x_scalar = x_col.map(category);
    let x_axis_kind = match x_scalar {
        None => AxisKind::RowNumber,
        Some(TypeCategory::Scalar(s)) if settings.kind.continuous_x() && is_time(s) => {
            AxisKind::Time(s)
        }
        Some(TypeCategory::Scalar(s)) if settings.kind.continuous_x() && is_number(s) => {
            AxisKind::Number(s)
        }
        Some(_) => AxisKind::Category,
    };
    // Bars and pies have no use for a row-number axis: each row is its own category.
    let x_axis_kind = match (x_axis_kind, settings.kind) {
        (AxisKind::RowNumber, ChartKind::Bar | ChartKind::Pie) => AxisKind::Category,
        (k, _) => k,
    };

    let mut skipped = 0usize;
    let mut labels: Vec<String> = Vec::new();
    // First row of each label, to order labels by their typed x value.
    let mut label_rows: Vec<usize> = Vec::new();
    let mut label_index: HashMap<String, usize> = HashMap::new();
    let mut series_index: HashMap<(usize, Option<String>), usize> = HashMap::new();
    let mut series: Vec<Builder> = Vec::new();
    let mut dropped: std::collections::HashSet<(usize, Option<String>)> = Default::default();

    // `None` stands for "rows" when Count has no value column.
    let value_cols: Vec<Option<usize>> = if y_cols.is_empty() {
        vec![None]
    } else {
        y_cols.iter().copied().map(Some).collect()
    };

    for (r, row) in rows.iter().enumerate() {
        let x_text = x_col.map(|i| row.get(i).and_then(Cell::as_str));
        let x = match (&x_axis_kind, x_text) {
            (AxisKind::RowNumber, _) => Some((r + 1) as f64),
            (AxisKind::Category, None) => {
                let label = (r + 1).to_string();
                Some(intern(
                    &mut labels,
                    &mut label_rows,
                    &mut label_index,
                    label,
                    r,
                ))
            }
            // NULL x (a numeric or time axis always has an x column).
            (_, None | Some(None)) => None,
            (AxisKind::Category, Some(Some(t))) => Some(intern(
                &mut labels,
                &mut label_rows,
                &mut label_index,
                t.to_string(),
                r,
            )),
            (AxisKind::Number(s), Some(Some(t))) => number(TypeCategory::Scalar(*s), t),
            (AxisKind::Time(s), Some(Some(t))) => time(TypeCategory::Scalar(*s), t),
        };
        let Some(x) = x else {
            skipped += 1;
            continue;
        };
        let split = split_col.map(|i| {
            row.get(i)
                .and_then(Cell::as_str)
                .unwrap_or("NULL")
                .to_string()
        });
        let mut row_skipped = false;
        for (k, col) in value_cols.iter().enumerate() {
            let y = match col {
                None => Some(1.0),
                Some(c) => {
                    let text = row.get(*c).and_then(Cell::as_str);
                    match (count, text) {
                        (_, None) => None,
                        (true, Some(_)) => Some(1.0),
                        (false, Some(t)) => number(category(*c), t),
                    }
                }
            };
            let Some(y) = y else {
                row_skipped = true;
                continue;
            };
            let key = (k, split.clone());
            let s = match series_index.get(&key) {
                Some(s) => *s,
                None if series.len() >= MAX_SERIES => {
                    dropped.insert(key);
                    continue;
                }
                None => {
                    let name = series_name(
                        col.map_or("count", |c| columns[c].name.as_str()),
                        split.as_deref(),
                        value_cols.len(),
                    );
                    series.push(Builder::new(name));
                    series_index.insert(key, series.len() - 1);
                    series.len() - 1
                }
            };
            series[s].add(x, y, r, settings.aggregation);
        }
        if row_skipped {
            skipped += 1;
        }
    }

    let mut series: Vec<Series> = series
        .into_iter()
        .map(|b| b.finish(settings.aggregation))
        .collect();
    let x_axis = match x_axis_kind {
        AxisKind::Category => {
            let order = category_order(
                &labels,
                &label_rows,
                settings.sort,
                series.first(),
                |a, b| {
                    let text = |r: usize| x_col.and_then(|i| rows.get(r)?.get(i)?.as_str());
                    match x_col {
                        Some(i) => compare_cells(engine, category(i), text(a), text(b)),
                        None => a.cmp(&b),
                    }
                },
            );
            // `rank[old index]` is the new position.
            let mut rank = vec![0usize; order.len()];
            for (pos, old) in order.iter().enumerate() {
                rank[*old] = pos;
            }
            for s in &mut series {
                for p in &mut s.points {
                    p.x = rank.get(p.x as usize).copied().unwrap_or(0) as f64;
                }
            }
            let labels = order.iter().map(|i| labels[*i].clone()).collect();
            XAxis::Category(labels)
        }
        AxisKind::Number(_) | AxisKind::RowNumber => XAxis::Number,
        AxisKind::Time(_) => XAxis::Time,
    };
    for s in &mut series {
        // Stable: rows sharing an x keep their order.
        s.points.sort_by(|a, b| a.x.total_cmp(&b.x));
    }
    let mut data = ChartData {
        kind: settings.kind,
        x_axis,
        x_label: settings.x.clone().unwrap_or_default(),
        series,
        skipped,
        dropped_series: dropped.len(),
    };
    if settings.kind == ChartKind::Pie {
        pie_slices(&mut data);
    }
    Ok(data)
}

#[derive(Debug, Clone, Copy)]
enum AxisKind {
    RowNumber,
    Category,
    Number(Scalar),
    Time(Scalar),
}

fn intern(
    labels: &mut Vec<String>,
    label_rows: &mut Vec<usize>,
    index: &mut HashMap<String, usize>,
    label: String,
    row: usize,
) -> f64 {
    let i = *index.entry(label).or_insert_with_key(|l| {
        labels.push(l.clone());
        label_rows.push(row);
        labels.len() - 1
    });
    i as f64
}

fn series_name(value: &str, split: Option<&str>, values: usize) -> String {
    match split {
        None => value.to_string(),
        Some(s) if values == 1 => s.to_string(),
        Some(s) => format!("{value} · {s}"),
    }
}

/// The new order of `labels` (indices into it).
fn category_order(
    labels: &[String],
    label_rows: &[usize],
    sort: ChartSort,
    first: Option<&Series>,
    compare_rows: impl Fn(usize, usize) -> Ordering,
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..labels.len()).collect();
    match sort {
        ChartSort::Result => {}
        ChartSort::XAscending | ChartSort::XDescending => {
            order.sort_by(|a, b| compare_rows(label_rows[*a], label_rows[*b]));
            if sort == ChartSort::XDescending {
                order.reverse();
            }
        }
        ChartSort::ValueAscending | ChartSort::ValueDescending => {
            let mut total = vec![None::<f64>; labels.len()];
            for p in first.map_or(&[][..], |s| s.points.as_slice()) {
                if let Some(t) = total.get_mut(p.x as usize) {
                    *t = Some(t.unwrap_or(0.0) + p.y);
                }
            }
            let desc = sort == ChartSort::ValueDescending;
            // Labels without a value go last either way.
            order.sort_by(|a, b| match (total[*a], total[*b]) {
                (Some(x), Some(y)) if desc => y.total_cmp(&x),
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            });
        }
    }
    order
}

/// A pie draws its first series: negative and zero values are left out, and slices past
/// [`MAX_SLICES`] are summed into "Other".
fn pie_slices(data: &mut ChartData) {
    let XAxis::Category(labels) = &data.x_axis else {
        return;
    };
    let Some(first) = data.series.first() else {
        return;
    };
    let mut kept: Vec<(String, ChartPoint)> = first
        .points
        .iter()
        .filter(|p| p.y > 0.0)
        .map(|p| {
            let label = labels.get(p.x as usize).cloned().unwrap_or_default();
            (label, *p)
        })
        .collect();
    data.skipped += first.points.len() - kept.len();
    if kept.len() > MAX_SLICES {
        let rest = kept.split_off(MAX_SLICES - 1);
        let total = rest.iter().map(|(_, p)| p.y).sum();
        let row = rest.first().map_or(0, |(_, p)| p.row);
        kept.push((
            OTHER_SLICE.to_string(),
            ChartPoint {
                x: 0.0,
                y: total,
                row,
            },
        ));
    }
    let name = first.name.clone();
    let mut slices = Vec::with_capacity(kept.len());
    let mut names = Vec::with_capacity(kept.len());
    for (i, (label, p)) in kept.into_iter().enumerate() {
        names.push(label);
        slices.push(ChartPoint { x: i as f64, ..p });
    }
    data.dropped_series += data.series.len() - 1;
    data.series = vec![Series {
        name,
        points: slices,
    }];
    data.x_axis = XAxis::Category(names);
}

/// The label of the slice that sums the smallest ones.
pub const OTHER_SLICE: &str = "Other";

struct Builder {
    name: String,
    points: Vec<ChartPoint>,
    /// Aggregated: group per x (by its bits; x values are finite).
    groups: HashMap<u64, usize>,
    acc: Vec<Acc>,
}

struct Acc {
    x: f64,
    row: usize,
    sum: f64,
    count: usize,
    min: f64,
    max: f64,
}

impl Builder {
    fn new(name: String) -> Self {
        Builder {
            name,
            points: Vec::new(),
            groups: HashMap::new(),
            acc: Vec::new(),
        }
    }

    fn add(&mut self, x: f64, y: f64, row: usize, aggregation: Aggregation) {
        if aggregation == Aggregation::None {
            self.points.push(ChartPoint { x, y, row });
            return;
        }
        let acc = &mut self.acc;
        let g = *self.groups.entry(x.to_bits()).or_insert_with(|| {
            acc.push(Acc {
                x,
                row,
                sum: 0.0,
                count: 0,
                min: f64::INFINITY,
                max: f64::NEG_INFINITY,
            });
            acc.len() - 1
        });
        let a = &mut self.acc[g];
        a.sum += y;
        a.count += 1;
        a.min = a.min.min(y);
        a.max = a.max.max(y);
    }

    fn finish(self, aggregation: Aggregation) -> Series {
        let combine = |a: &Acc| match aggregation {
            Aggregation::Sum => Some(a.sum),
            Aggregation::Avg => Some(a.sum / a.count as f64),
            Aggregation::Count => Some(a.count as f64),
            Aggregation::Min => Some(a.min),
            Aggregation::Max => Some(a.max),
            Aggregation::None => None,
        };
        let mut points = self.points;
        points.extend(self.acc.iter().filter_map(|a| {
            Some(ChartPoint {
                x: a.x,
                y: combine(a)?,
                row: a.row,
            })
        }));
        Series {
            name: self.name,
            points,
        }
    }
}

pub fn is_number(s: Scalar) -> bool {
    matches!(
        s,
        Scalar::Int | Scalar::Numeric | Scalar::Float32 | Scalar::Float64
    )
}

pub(crate) fn is_time(s: Scalar) -> bool {
    matches!(s, Scalar::Date | Scalar::Timestamp | Scalar::TimestampTz)
}

/// A finite number from a numeric cell's text.
fn number(category: TypeCategory, text: &str) -> Option<f64> {
    let v = match parse(category, text) {
        Value::Int(i) => i as f64,
        Value::Decimal(d) => d.to_f64()?,
        Value::Float(f) => f,
        // Beyond `Decimal`: still a number for a chart, if it is finite.
        Value::BigInt(t) => t.parse().ok()?,
        _ => return None,
    };
    v.is_finite().then_some(v)
}

/// Wall-clock seconds since the epoch of a date or timestamp cell; `±infinity` is skipped.
fn time(category: TypeCategory, text: &str) -> Option<f64> {
    let wall: NaiveDateTime = match parse(category, text) {
        Value::Date(d) => d.and_time(NaiveTime::MIN),
        Value::Timestamp(t) => t,
        Value::TimestampTz(t) => t.naive_local(),
        _ => return None,
    };
    Some(wall.and_utc().timestamp_millis() as f64 / 1000.0)
}

#[cfg(test)]
mod tests;
