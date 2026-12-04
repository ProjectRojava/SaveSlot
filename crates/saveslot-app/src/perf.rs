//! Lightweight timing for the performance targets (design §14). Always cheap (a mutex and a push);
//! `saveslot --perf` prints a summary on exit. Numbers are wall-clock times of the operation as the
//! user would feel it (request to result), not CPU time.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static ENABLED: AtomicBool = AtomicBool::new(false);
static SAMPLES: Mutex<BTreeMap<&'static str, Vec<u64>>> = Mutex::new(BTreeMap::new());

pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Record one sample (microseconds are kept so sub-millisecond operations still show).
pub fn record(name: &'static str, d: Duration) {
    tracing::debug!(target: "saveslot::perf", name, ms = d.as_secs_f64() * 1000.0);
    if !enabled() {
        return;
    }
    let mut m = SAMPLES.lock().unwrap_or_else(|e| e.into_inner());
    m.entry(name).or_default().push(d.as_micros() as u64);
}

/// Time `since` → now.
pub fn since(name: &'static str, since: Instant) {
    record(name, since.elapsed());
}

fn pct(sorted: &[u64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[i] as f64 / 1000.0
}

/// A table of count / median / 95th percentile / max in milliseconds.
pub fn summary() -> String {
    let m = SAMPLES.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = String::from("operation              count     p50 ms     p95 ms     max ms\n");
    for (name, v) in m.iter() {
        let mut s = v.clone();
        s.sort_unstable();
        out.push_str(&format!(
            "{name:<20} {:>7} {:>10.1} {:>10.1} {:>10.1}\n",
            s.len(),
            pct(&s, 0.5),
            pct(&s, 0.95),
            pct(&s, 1.0)
        ));
    }
    out
}

#[cfg(test)]
pub fn reset_for_test() {
    SAMPLES.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_has_percentiles_per_operation() {
        reset_for_test();
        enable();
        for ms in 1..=100u64 {
            record("t_op", Duration::from_millis(ms));
        }
        let s = summary();
        let line = s.lines().find(|l| l.starts_with("t_op")).unwrap();
        let nums: Vec<f64> = line
            .split_whitespace()
            .skip(1)
            .map(|n| n.parse().unwrap())
            .collect();
        assert_eq!(nums[0], 100.0);
        assert!((nums[1] - 50.0).abs() <= 1.0, "p50 {}", nums[1]);
        assert!((nums[2] - 95.0).abs() <= 1.0, "p95 {}", nums[2]);
        assert_eq!(nums[3], 100.0);
    }
}
