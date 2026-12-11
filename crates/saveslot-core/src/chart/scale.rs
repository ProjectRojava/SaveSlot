//! Axis ticks and their labels: "nice" numbers (1, 2 or 5 × 10ⁿ) for values, and calendar steps
//! (seconds to years) for time axes.

use chrono::{DateTime, Datelike as _, NaiveDate, NaiveDateTime, Timelike as _};

/// Nice tick positions covering `lo..=hi` with at most about `max` ticks, and the step. The first
/// and last tick enclose the range (a value axis widens to them).
pub(super) fn number_ticks(lo: f64, hi: f64, max: usize) -> (Vec<f64>, f64) {
    let (lo, hi) = if lo == hi {
        (lo - 1.0, hi + 1.0)
    } else {
        (lo, hi)
    };
    let step = nice_step((hi - lo) / max.max(1) as f64);
    let first = (lo / step).floor();
    let last = (hi / step).ceil();
    let n = ((last - first) as usize).min(1_000);
    // Multiplying (not adding) keeps 0.1-steps free of drift.
    let ticks = (0..=n).map(|i| (first + i as f64) * step).collect();
    (ticks, step)
}

/// Inner ticks only: nice positions inside `lo..=hi` (for an x axis that does not widen).
pub(super) fn inner_number_ticks(lo: f64, hi: f64, max: usize) -> (Vec<f64>, f64) {
    let (ticks, step) = number_ticks(lo, hi, max);
    let eps = step * 1e-9;
    (
        ticks
            .into_iter()
            .filter(|t| *t >= lo - eps && *t <= hi + eps)
            .collect(),
        step,
    )
}

fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let mag = 10f64.powf(raw.log10().floor());
    let f = raw / mag;
    let nice = if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * mag
}

/// A tick label on an axis stepping by `step`: compact units (k, M, B, T) for large values, just
/// enough decimals to tell ticks apart.
pub(super) fn number_label(v: f64, step: f64) -> String {
    const UNITS: [(f64, &str); 4] = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "k")];
    // `-0` reads oddly on an axis.
    let v = if v.abs() < step * 1e-9 { 0.0 } else { v };
    let (div, unit) = UNITS
        .iter()
        .find(|(u, _)| v.abs() >= *u)
        .copied()
        .unwrap_or((1.0, ""));
    let s = step / div;
    let decimals = if s >= 1.0 {
        0
    } else {
        ((-s.log10().floor()) as usize).min(12)
    };
    let text = format!("{:.decimals$}", v / div);
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    format!("{text}{unit}")
}

/// A value in a tooltip: up to six decimals, trailing zeros dropped.
pub fn value_label(v: f64) -> String {
    if v.abs() >= 1e15 || (v != 0.0 && v.abs() < 1e-6) {
        return format!("{v:e}");
    }
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum TimeStep {
    Seconds(i64),
    Months(i32),
}

const SECOND_STEPS: [i64; 20] = [
    1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1_800, 3_600, 7_200, 10_800, 21_600, 43_200,
    86_400, 172_800, 604_800,
];
const MONTH_STEPS: [i32; 13] = [
    1, 3, 6, 12, 24, 60, 120, 240, 600, 1_200, 2_400, 6_000, 12_000,
];

pub(super) fn wall(secs: f64) -> Option<NaiveDateTime> {
    let whole = secs.floor();
    let nanos = ((secs - whole) * 1e9).round().clamp(0.0, 999_999_999.0) as u32;
    DateTime::from_timestamp(whole as i64, nanos).map(|d| d.naive_utc())
}

fn secs_of(t: NaiveDateTime) -> f64 {
    t.and_utc().timestamp_millis() as f64 / 1000.0
}

/// Calendar ticks inside `lo..=hi` (wall-clock seconds), at most about `max`, with labels.
pub(super) fn time_ticks(lo: f64, hi: f64, max: usize) -> Vec<(f64, String)> {
    let span = (hi - lo).max(1.0);
    let max = max.max(1) as f64;
    let step = SECOND_STEPS
        .iter()
        .find(|s| span / **s as f64 <= max)
        .map(|s| TimeStep::Seconds(*s))
        .or_else(|| {
            MONTH_STEPS
                .iter()
                .find(|m| span / (**m as f64 * 30.44 * 86_400.0) <= max)
                .map(|m| TimeStep::Months(*m))
        })
        .unwrap_or(TimeStep::Months(12_000));
    let (Some(start), Some(end)) = (wall(lo), wall(hi)) else {
        return Vec::new();
    };
    let several_days = end.date() != start.date();
    let mut out = Vec::new();
    match step {
        TimeStep::Seconds(s) => {
            let fmt = if s < 60 {
                "%H:%M:%S"
            } else if s < 86_400 && several_days {
                "%m-%d %H:%M"
            } else if s < 86_400 {
                "%H:%M"
            } else {
                "%Y-%m-%d"
            };
            let mut t = (lo / s as f64).ceil() * s as f64;
            while t <= hi && out.len() < 1_000 {
                if let Some(w) = wall(t) {
                    out.push((t, w.format(fmt).to_string()));
                }
                t += s as f64;
            }
        }
        TimeStep::Months(m) => {
            let fmt = if m < 12 { "%Y-%m" } else { "%Y" };
            // Months since year 0, rounded up to a multiple of the step.
            let first = start.year() * 12 + start.month0() as i32;
            let on_month_start = start.day() == 1 && start.time().num_seconds_from_midnight() == 0;
            let first = if on_month_start { first } else { first + 1 };
            let mut k = first.div_euclid(m) * m;
            if k < first {
                k += m;
            }
            while out.len() < 1_000 {
                let Some(d) =
                    NaiveDate::from_ymd_opt(k.div_euclid(12), k.rem_euclid(12) as u32 + 1, 1)
                else {
                    break;
                };
                let t = secs_of(d.and_hms_opt(0, 0, 0).unwrap_or_default());
                if t > hi {
                    break;
                }
                out.push((t, d.format(fmt).to_string()));
                k += m;
            }
        }
    }
    out
}

/// A time in a tooltip: the date, and the time of day unless it is midnight.
pub fn time_label(secs: f64) -> String {
    match wall(secs) {
        Some(w) if w.time() == chrono::NaiveTime::MIN => w.format("%Y-%m-%d").to_string(),
        Some(w) if w.nanosecond() == 0 => w.format("%Y-%m-%d %H:%M:%S").to_string(),
        Some(w) => w.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        None => value_label(secs),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_ticks_are_nice_and_enclose_the_range() {
        let (t, step) = number_ticks(3.0, 97.0, 5);
        assert_eq!(step, 20.0);
        assert_eq!(t, vec![0.0, 20.0, 40.0, 60.0, 80.0, 100.0]);
        let (t, step) = number_ticks(0.0, 1.0, 5);
        assert_eq!(step, 0.2);
        assert_eq!(t.len(), 6);
        assert_eq!(number_label(t[3], step), "0.6");
        let (t, _) = inner_number_ticks(3.0, 97.0, 5);
        assert_eq!(t, vec![20.0, 40.0, 60.0, 80.0]);
    }

    #[test]
    fn large_values_use_compact_units() {
        assert_eq!(number_label(1_500_000.0, 500_000.0), "1.5M");
        assert_eq!(number_label(500_000.0, 500_000.0), "500k");
        assert_eq!(number_label(1_000_000.0, 500_000.0), "1M");
        assert_eq!(number_label(2_000.0, 1_000.0), "2k");
        assert_eq!(number_label(-0.0, 1.0), "0");
        assert_eq!(value_label(12.5), "12.5");
        assert_eq!(value_label(3.0), "3");
        assert_eq!(value_label(-0.0), "0");
    }

    fn secs(s: &str) -> f64 {
        let t = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();
        secs_of(t)
    }

    #[test]
    fn time_ticks_pick_a_calendar_step() {
        let t = time_ticks(secs("2026-01-01 00:00:00"), secs("2026-01-01 06:00:00"), 3);
        let labels: Vec<&str> = t.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, ["00:00", "02:00", "04:00", "06:00"]);

        let t = time_ticks(secs("2026-01-15 00:00:00"), secs("2026-12-20 00:00:00"), 6);
        let labels: Vec<&str> = t.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, ["2026-04", "2026-07", "2026-10"]);

        let t = time_ticks(secs("2001-03-01 00:00:00"), secs("2026-01-01 00:00:00"), 6);
        let labels: Vec<&str> = t.iter().map(|(_, l)| l.as_str()).collect();
        assert_eq!(labels, ["2005", "2010", "2015", "2020", "2025"]);

        let t = time_ticks(secs("2026-01-01 23:00:00"), secs("2026-01-02 01:00:00"), 3);
        assert_eq!(t[1].1, "01-02 00:00");
    }

    #[test]
    fn time_labels_drop_midnight() {
        assert_eq!(time_label(secs("2026-02-03 00:00:00")), "2026-02-03");
        assert_eq!(
            time_label(secs("2026-02-03 10:20:30")),
            "2026-02-03 10:20:30"
        );
    }
}
