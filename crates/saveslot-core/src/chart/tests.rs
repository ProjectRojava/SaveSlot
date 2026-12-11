use proptest::prelude::*;

use super::*;
use crate::value::Scalar;

fn col(name: &str) -> ColumnMeta {
    ColumnMeta {
        name: name.into(),
        type_oid: 0,
        type_name: None,
        origin: None,
    }
}

fn cell(s: &str) -> Cell {
    if s == "NULL" {
        Cell::Null
    } else {
        Cell::text(s)
    }
}

/// A result from (name, scalar) columns and rows of texts ("NULL" is NULL).
struct Fixture {
    columns: Vec<ColumnMeta>,
    categories: Vec<TypeCategory>,
    rows: Vec<Vec<Cell>>,
}

fn fixture(columns: &[(&str, Scalar)], rows: &[&[&str]]) -> Fixture {
    Fixture {
        columns: columns.iter().map(|(n, _)| col(n)).collect(),
        categories: columns
            .iter()
            .map(|(_, s)| TypeCategory::Scalar(*s))
            .collect(),
        rows: rows
            .iter()
            .map(|r| r.iter().map(|c| cell(c)).collect())
            .collect(),
    }
}

impl Fixture {
    fn build(&self, settings: &ChartSettings) -> Result<ChartData, ChartError> {
        build(
            settings,
            &self.columns,
            &self.categories,
            &self.rows,
            EngineKind::Postgres,
        )
    }
}

fn settings(kind: ChartKind, x: Option<&str>, y: &[&str]) -> ChartSettings {
    ChartSettings {
        kind,
        x: x.map(Into::into),
        y: y.iter().map(|s| s.to_string()).collect(),
        split: None,
        aggregation: Aggregation::None,
        sort: ChartSort::Result,
    }
}

fn xy(s: &Series) -> Vec<(f64, f64)> {
    s.points.iter().map(|p| (p.x, p.y)).collect()
}

#[test]
fn a_time_column_is_a_time_axis_in_x_order_and_averages_per_time() {
    let f = fixture(
        &[("at", Scalar::Timestamp), ("v", Scalar::Numeric)],
        &[
            &["2026-01-02 00:00:00", "4"],
            &["2026-01-01 00:00:00", "1.5"],
            &["2026-01-02 00:00:00", "8"],
            &["NULL", "3"],
            &["2026-01-03 00:00:00", "NULL"],
        ],
    );
    let mut s = settings(ChartKind::Line, Some("at"), &["v"]);
    s.aggregation = Aggregation::Avg;
    let d = f.build(&s).unwrap();
    assert_eq!(d.x_axis, XAxis::Time);
    assert_eq!(d.skipped, 2, "a NULL x and a NULL value");
    let day = 86_400.0;
    let jan1 = 1_767_225_600.0;
    assert_eq!(xy(&d.series[0]), [(jan1, 1.5), (jan1 + day, 6.0)]);
    // The aggregated point keeps the first row of its group.
    assert_eq!(d.series[0].points[1].row, 0);
}

#[test]
fn a_timestamptz_plots_by_its_wall_clock_time() {
    let f = fixture(
        &[("at", Scalar::TimestampTz), ("v", Scalar::Int)],
        &[&["2026-01-01 10:00:00+05:30", "1"]],
    );
    let d = f
        .build(&settings(ChartKind::Scatter, Some("at"), &["v"]))
        .unwrap();
    assert_eq!(d.series[0].points[0].x, 1_767_225_600.0 + 36_000.0);
}

#[test]
fn bars_take_text_categories_and_split_into_series() {
    let f = fixture(
        &[
            ("region", Scalar::Text),
            ("year", Scalar::Int),
            ("sales", Scalar::Int),
        ],
        &[
            &["north", "2025", "10"],
            &["south", "2025", "7"],
            &["north", "2026", "12"],
            &["south", "2026", "NULL"],
        ],
    );
    let mut s = settings(ChartKind::Bar, Some("region"), &["sales"]);
    s.split = Some("year".into());
    let d = f.build(&s).unwrap();
    assert_eq!(
        d.x_axis,
        XAxis::Category(vec!["north".into(), "south".into()])
    );
    let names: Vec<&str> = d.series.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["2025", "2026"]);
    assert_eq!(xy(&d.series[0]), [(0.0, 10.0), (1.0, 7.0)]);
    assert_eq!(xy(&d.series[1]), [(0.0, 12.0)]);
    assert_eq!(d.skipped, 1);
}

#[test]
fn count_needs_no_value_column_and_counts_any_type() {
    let f = fixture(
        &[("kind", Scalar::Text), ("note", Scalar::Text)],
        &[&["a", "x"], &["b", "NULL"], &["a", "y"]],
    );
    let mut s = settings(ChartKind::Bar, Some("kind"), &[]);
    s.aggregation = Aggregation::Count;
    let d = f.build(&s).unwrap();
    assert_eq!(d.series[0].name, "count");
    assert_eq!(xy(&d.series[0]), [(0.0, 2.0), (1.0, 1.0)]);
    // Counting a text column counts its non-NULL values.
    s.y = vec!["note".into()];
    let d = f.build(&s).unwrap();
    assert_eq!(xy(&d.series[0]), [(0.0, 2.0)]);
}

#[test]
fn categories_sort_by_typed_x_or_by_value() {
    let f = fixture(
        &[("n", Scalar::Int), ("v", Scalar::Int)],
        &[&["10", "1"], &["2", "5"], &["33", "3"]],
    );
    let mut s = settings(ChartKind::Bar, Some("n"), &["v"]);
    s.sort = ChartSort::XAscending;
    let d = f.build(&s).unwrap();
    // Numerically, not as text.
    assert_eq!(
        d.x_axis,
        XAxis::Category(vec!["2".into(), "10".into(), "33".into()])
    );
    assert_eq!(xy(&d.series[0]), [(0.0, 5.0), (1.0, 1.0), (2.0, 3.0)]);
    s.sort = ChartSort::ValueDescending;
    let d = f.build(&s).unwrap();
    assert_eq!(
        d.x_axis,
        XAxis::Category(vec!["2".into(), "33".into(), "10".into()])
    );
    s.sort = ChartSort::XDescending;
    let d = f.build(&s).unwrap();
    assert_eq!(
        d.x_axis,
        XAxis::Category(vec!["33".into(), "10".into(), "2".into()])
    );
}

#[test]
fn without_an_x_column_values_plot_against_the_row_number() {
    let f = fixture(&[("v", Scalar::Float64)], &[&["1.5"], &["NaN"], &["2"]]);
    let d = f.build(&settings(ChartKind::Line, None, &["v"])).unwrap();
    assert_eq!(d.x_axis, XAxis::Number);
    assert_eq!(xy(&d.series[0]), [(1.0, 1.5), (3.0, 2.0)]);
    assert_eq!(d.skipped, 1, "NaN is not drawn");
    let d = f.build(&settings(ChartKind::Bar, None, &["v"])).unwrap();
    assert_eq!(
        d.x_axis,
        XAxis::Category(vec!["1".into(), "2".into(), "3".into()])
    );
}

#[test]
fn settings_that_do_not_fit_say_why() {
    let f = fixture(&[("t", Scalar::Text), ("v", Scalar::Int)], &[&["a", "1"]]);
    assert_eq!(
        f.build(&settings(ChartKind::Bar, Some("t"), &["t"])),
        Err(ChartError::NotNumeric("t".into()))
    );
    assert_eq!(
        f.build(&settings(ChartKind::Bar, Some("gone"), &["v"])),
        Err(ChartError::UnknownColumn("gone".into()))
    );
    assert_eq!(
        f.build(&settings(ChartKind::Bar, Some("t"), &[])),
        Err(ChartError::NoValue)
    );
}

#[test]
fn a_pie_keeps_positive_values_and_sums_the_smallest_into_other() {
    let rows: Vec<Vec<String>> = (0..20)
        .map(|i| vec![format!("k{i}"), format!("{}", 20 - i)])
        .chain([vec!["neg".to_string(), "-4".to_string()]])
        .collect();
    let refs: Vec<Vec<&str>> = rows
        .iter()
        .map(|r| r.iter().map(String::as_str).collect())
        .collect();
    let slices: Vec<&[&str]> = refs.iter().map(Vec::as_slice).collect();
    let f = fixture(&[("k", Scalar::Text), ("v", Scalar::Int)], &slices);
    let mut s = settings(ChartKind::Pie, Some("k"), &["v"]);
    s.sort = ChartSort::ValueDescending;
    let d = f.build(&s).unwrap();
    let XAxis::Category(labels) = &d.x_axis else {
        panic!("categories")
    };
    assert_eq!(labels.len(), MAX_SLICES);
    assert_eq!(labels[0], "k0");
    assert_eq!(labels[MAX_SLICES - 1], OTHER_SLICE);
    let total: f64 = d.series[0].points.iter().map(|p| p.y).sum();
    assert_eq!(total, (1..=20).sum::<i32>() as f64);
    assert_eq!(d.skipped, 1, "the negative value");
}

#[test]
fn series_beyond_the_limit_are_counted_not_drawn() {
    let rows: Vec<Vec<String>> = (0..MAX_SERIES + 3)
        .map(|i| vec!["a".into(), format!("s{i}"), "1".into()])
        .collect();
    let refs: Vec<Vec<&str>> = rows
        .iter()
        .map(|r| r.iter().map(String::as_str).collect())
        .collect();
    let slices: Vec<&[&str]> = refs.iter().map(Vec::as_slice).collect();
    let f = fixture(
        &[("x", Scalar::Text), ("s", Scalar::Text), ("v", Scalar::Int)],
        &slices,
    );
    let mut s = settings(ChartKind::Bar, Some("x"), &["v"]);
    s.split = Some("s".into());
    let d = f.build(&s).unwrap();
    assert_eq!(d.series.len(), MAX_SERIES);
    assert_eq!(d.dropped_series, 3);
}

#[test]
fn the_suggestion_plots_the_first_number_over_the_first_time() {
    let f = fixture(
        &[
            ("id", Scalar::Int),
            ("name", Scalar::Text),
            ("at", Scalar::Date),
            ("amount", Scalar::Numeric),
        ],
        &[],
    );
    let s = ChartSettings::suggest(&f.columns, &f.categories);
    assert_eq!(s.kind, ChartKind::Line);
    assert_eq!(s.x.as_deref(), Some("at"));
    assert_eq!(s.y, ["id"]);
    let f = fixture(&[("name", Scalar::Text), ("n", Scalar::Int)], &[]);
    let s = ChartSettings::suggest(&f.columns, &f.categories);
    assert_eq!((s.kind, s.x.as_deref()), (ChartKind::Bar, Some("name")));
    assert_eq!(s.y, ["n"]);
}

proptest! {
    #[test]
    fn summing_per_x_keeps_the_total(values in prop::collection::vec((0u8..20, -1000i32..1000), 1..200)) {
        let rows: Vec<Vec<Cell>> = values
            .iter()
            .map(|(x, v)| vec![Cell::text(x.to_string()), Cell::text(v.to_string())])
            .collect();
        let columns = [col("x"), col("v")];
        let categories = [TypeCategory::Scalar(Scalar::Int); 2];
        let mut s = settings(ChartKind::Line, Some("x"), &["v"]);
        s.aggregation = Aggregation::Sum;
        let d = build(&s, &columns, &categories, &rows, EngineKind::Postgres).unwrap();
        let total: f64 = d.series[0].points.iter().map(|p| p.y).sum();
        prop_assert_eq!(total, values.iter().map(|(_, v)| *v as f64).sum::<f64>());
        // One point per distinct x, in x order, each pointing at a row with that x.
        prop_assert!(d.series[0].points.windows(2).all(|w| w[0].x < w[1].x));
        for p in &d.series[0].points {
            prop_assert_eq!(values[p.row].0 as f64, p.x);
        }
    }
}
