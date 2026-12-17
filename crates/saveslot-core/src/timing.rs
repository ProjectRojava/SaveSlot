//! Timings of database operations (ADR-079, ADR-080): what one operation was, how long the
//! database worked on it, which user action it belonged to, and a bounded log of recent entries.
//! The driver fills records; the app tags them with actions, keeps the log and shows it. A record
//! never carries statement text beyond its first keyword, so no value or bind parameter can reach
//! the log.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use crate::sql::{TokenKind, tokenize};

/// How many entries (actions and single operations) the log keeps.
pub const KEEP: usize = 200;

/// How many steps one action keeps; later ones still count towards its total.
pub const STEP_KEEP: usize = 100;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A fresh id for an action or a log entry. Ids grow with time, so they order the log.
pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// One thing the user did (open a table, apply changes): every operation run on its behalf
/// carries the tag, and the log adds them up as one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionTag {
    pub id: u64,
    /// What the user sees: `Open public.orders`.
    pub name: Arc<str>,
}

impl ActionTag {
    pub fn new(name: impl Into<Arc<str>>) -> Self {
        Self {
            id: next_id(),
            name: name.into(),
        }
    }
}

/// From this long on an operation counts as slow.
pub const SLOW: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpKind {
    Connect,
    Ping,
    Statement,
    Query,
    PageFetch,
    ApplyChanges,
    SchemaChange,
    SchemaLoad,
    Stream,
    Load,
    /// Work an engine runs in-process through its own command (SQLite's engine thread today):
    /// one kind for every engine, so the panel needs nothing new for a new one.
    EngineCall,
}

#[derive(Debug, Clone)]
pub struct OpRecord {
    pub kind: OpKind,
    /// The profile's name.
    pub connection: Arc<str>,
    /// A table or schema name, or the statement's first keyword.
    pub target: Option<Arc<str>>,
    pub finished: SystemTime,
    pub elapsed: Duration,
    pub ok: bool,
    /// Work nobody asked for just now (pings, schema re-checks): logged, but never the entry the
    /// status bar shows.
    pub background: bool,
    /// The user action this operation was run for, if any.
    pub action: Option<ActionTag>,
    /// What this step did, in words (*Read columns*); `None` reads as its kind.
    pub step: Option<Arc<str>>,
}

/// One line of the log: the steps of one action, or a single operation run outside any action.
#[derive(Debug, Clone)]
pub struct LogEntry {
    pub id: u64,
    /// The action's name; `None` for a single operation.
    pub action: Option<Arc<str>>,
    /// The first [`STEP_KEEP`] steps, oldest first; never empty.
    pub steps: Vec<OpRecord>,
    /// Steps past [`STEP_KEEP`], counted in `total` but not kept.
    pub more: usize,
    /// The sum of every step's time.
    pub total: Duration,
    /// Every step succeeded.
    pub ok: bool,
    /// A single background operation: never the entry the status bar shows.
    pub background: bool,
}

impl LogEntry {
    fn new(id: u64, r: OpRecord) -> Self {
        Self {
            id,
            action: r.action.as_ref().map(|a| a.name.clone()),
            more: 0,
            total: r.elapsed,
            ok: r.ok,
            background: r.action.is_none() && r.background,
            steps: vec![r],
        }
    }

    fn add(&mut self, r: OpRecord) {
        self.total += r.elapsed;
        self.ok &= r.ok;
        if self.steps.len() < STEP_KEEP {
            self.steps.push(r);
        } else {
            self.more += 1;
        }
    }

    /// The first step: the operation itself for a single entry.
    pub fn first(&self) -> &OpRecord {
        self.steps
            .first()
            .expect("an entry is made with its first step and steps are never removed")
    }

    /// When the latest kept step finished.
    pub fn finished(&self) -> SystemTime {
        self.steps
            .iter()
            .map(|s| s.finished)
            .max()
            .unwrap_or(SystemTime::UNIX_EPOCH)
    }
}

/// How one kept step of an entry is drawn: its bar and whether it is the action's slowest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Split {
    /// The step's share of the entry's total, 0.0 to 1.0. Steps past [`STEP_KEEP`] count in the
    /// total but get no split, so the shares can add up to less than 1.
    pub share: f32,
    /// The longest step of an action with two or more steps (the first, on a tie).
    pub slowest: bool,
}

/// One [`Split`] per kept step of `e`, in step order.
pub fn splits(e: &LogEntry) -> Vec<Split> {
    let total = e.total.as_secs_f64();
    let slowest = (e.steps.len() > 1 && total > 0.0)
        .then(|| {
            e.steps
                .iter()
                .enumerate()
                .rev()
                .max_by_key(|(_, s)| s.elapsed)
                .map(|(i, _)| i)
        })
        .flatten();
    e.steps
        .iter()
        .enumerate()
        .map(|(i, s)| Split {
            share: if total > 0.0 {
                (s.elapsed.as_secs_f64() / total) as f32
            } else {
                0.0
            },
            slowest: slowest == Some(i),
        })
        .collect()
}

/// The most recent [`KEEP`] entries, ordered by id: an action sits where the user started it,
/// however late its steps arrive.
#[derive(Debug, Default)]
pub struct OpLog {
    entries: VecDeque<LogEntry>,
}

impl OpLog {
    pub fn push(&mut self, r: OpRecord) {
        match r.action.as_ref().map(|a| a.id) {
            Some(id) => {
                // Steps arrive for recent actions: look from the newest end.
                if let Some(e) = self.entries.iter_mut().rev().find(|e| e.id == id) {
                    e.add(r);
                    return;
                }
                let at = self.entries.partition_point(|e| e.id < id);
                self.entries.insert(at, LogEntry::new(id, r));
            }
            None => self.entries.push_back(LogEntry::new(next_id(), r)),
        }
        // The oldest background entry goes first: a steady auto-refresh must not push out a long
        // import whose last step has yet to arrive.
        while self.entries.len() > KEEP {
            match self.entries.iter().position(|e| e.background) {
                Some(at) => self.entries.remove(at),
                None => self.entries.pop_front(),
            };
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn newest_first(&self) -> impl Iterator<Item = &LogEntry> {
        self.entries.iter().rev()
    }

    pub fn latest_foreground(&self) -> Option<&LogEntry> {
        self.newest_first().find(|e| !e.background)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The first keyword of `sql`, upper-cased: comments are skipped, and a statement that starts with
/// anything else (a literal, a parenthesis) has none, so no value can leak through it.
pub fn first_keyword(sql: &str) -> Option<String> {
    let t = tokenize(sql).into_iter().find(|t| !t.kind.is_trivia())?;
    if t.kind != TokenKind::Word {
        return None;
    }
    sql.get(t.range).map(str::to_ascii_uppercase)
}

/// `<1 ms`, `38 ms`, `1.3 s`.
pub fn duration_label(d: Duration) -> String {
    let ms = d.as_millis();
    match ms {
        0 => "<1 ms".into(),
        1..1000 => format!("{ms} ms"),
        _ => format!("{:.1} s", d.as_secs_f64()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(ms: u64, background: bool) -> OpRecord {
        OpRecord {
            kind: OpKind::Query,
            connection: "c".into(),
            target: None,
            finished: SystemTime::UNIX_EPOCH,
            elapsed: Duration::from_millis(ms),
            ok: true,
            background,
            action: None,
            step: None,
        }
    }

    fn step(tag: &ActionTag, ms: u64) -> OpRecord {
        OpRecord {
            action: Some(tag.clone()),
            ..rec(ms, false)
        }
    }

    #[test]
    fn the_log_keeps_the_newest_two_hundred_entries() {
        let mut log = OpLog::default();
        for ms in 0..205 {
            log.push(rec(ms, false));
        }
        assert_eq!(log.len(), 200);
        let v: Vec<_> = log.newest_first().map(|e| e.total).collect();
        assert_eq!(v.first(), Some(&Duration::from_millis(204)));
        assert_eq!(v.last(), Some(&Duration::from_millis(5)));
    }

    #[test]
    fn background_records_never_become_the_latest_foreground() {
        let mut log = OpLog::default();
        log.push(rec(7, false));
        log.push(rec(1, true));
        log.push(rec(2, true));
        assert_eq!(
            log.latest_foreground().map(|e| e.total),
            Some(Duration::from_millis(7))
        );
    }

    #[test]
    fn steps_of_one_action_add_up_in_one_entry() {
        let mut log = OpLog::default();
        let tag = ActionTag::new("Open public.t");
        for ms in [10, 20, 30] {
            log.push(step(&tag, ms));
        }
        assert_eq!(log.len(), 1);
        let e = log.latest_foreground().expect("one entry");
        assert_eq!(e.action.as_deref(), Some("Open public.t"));
        assert_eq!(e.total, Duration::from_millis(60));
        assert_eq!(e.steps.len(), 3);
        assert!(e.ok);
    }

    #[test]
    fn unmarked_records_are_entries_of_their_own() {
        let mut log = OpLog::default();
        log.push(rec(1, false));
        log.push(rec(2, false));
        assert_eq!(log.len(), 2);
        assert!(log.newest_first().all(|e| e.action.is_none()));
    }

    #[test]
    fn a_late_step_joins_its_action_even_after_newer_entries() {
        let mut log = OpLog::default();
        let tag = ActionTag::new("Apply changes");
        log.push(step(&tag, 5));
        log.push(rec(1, false));
        log.push(step(&tag, 7));
        let v: Vec<_> = log.newest_first().collect();
        assert_eq!(v.len(), 2);
        assert!(v[0].action.is_none());
        assert_eq!(v[1].total, Duration::from_millis(12));
    }

    #[test]
    fn a_step_of_an_older_action_lands_in_id_order() {
        let mut log = OpLog::default();
        let older = ActionTag::new("Old");
        let newer = ActionTag::new("New");
        log.push(step(&newer, 1));
        log.push(step(&older, 1));
        let names: Vec<_> = log
            .newest_first()
            .map(|e| e.action.as_deref().unwrap_or("").to_owned())
            .collect();
        assert_eq!(names, ["New", "Old"]);
    }

    #[test]
    fn an_action_keeps_its_first_hundred_steps_and_counts_the_rest() {
        let mut log = OpLog::default();
        let tag = ActionTag::new("Run script");
        for _ in 0..150 {
            log.push(step(&tag, 2));
        }
        let e = log.latest_foreground().expect("one entry");
        assert_eq!(e.steps.len(), STEP_KEEP);
        assert_eq!(e.more, 50);
        assert_eq!(e.total, Duration::from_millis(300));
    }

    #[test]
    fn a_failed_step_fails_the_action() {
        let mut log = OpLog::default();
        let tag = ActionTag::new("Open public.t");
        log.push(step(&tag, 1));
        log.push(OpRecord {
            ok: false,
            ..step(&tag, 1)
        });
        assert!(!log.latest_foreground().expect("one entry").ok);
    }

    #[test]
    fn actions_are_never_background_and_background_singles_never_lead() {
        let mut log = OpLog::default();
        let tag = ActionTag::new("Scroll public.t");
        log.push(OpRecord {
            background: true,
            ..step(&tag, 3)
        });
        log.push(rec(1, true));
        let e = log.latest_foreground().expect("the action");
        assert_eq!(e.action.as_deref(), Some("Scroll public.t"));
    }

    #[test]
    fn a_late_step_of_an_evicted_action_is_dropped() {
        let mut log = OpLog::default();
        let tag = ActionTag::new("Gone");
        log.push(step(&tag, 1));
        for _ in 0..KEEP {
            log.push(rec(1, false));
        }
        log.push(step(&tag, 1));
        assert_eq!(log.len(), KEEP);
        assert!(log.newest_first().all(|e| e.action.is_none()));
    }

    #[test]
    fn background_work_is_evicted_before_a_long_action() {
        let mut log = OpLog::default();
        let tag = ActionTag::new("Import");
        log.push(step(&tag, 1));
        for _ in 0..KEEP {
            log.push(rec(1, true));
        }
        log.push(step(&tag, 5));
        assert_eq!(log.len(), KEEP);
        let import = log
            .newest_first()
            .find(|e| e.action.as_deref() == Some("Import"))
            .expect("the action outlives the background entries");
        assert_eq!(import.steps.len(), 2);
        assert_eq!(import.total, Duration::from_millis(6));
    }

    fn action_of(ms: &[u64]) -> LogEntry {
        let mut log = OpLog::default();
        let tag = ActionTag::new("A");
        for m in ms {
            log.push(step(&tag, *m));
        }
        log.newest_first().next().expect("one entry").clone()
    }

    #[test]
    fn splits_share_the_total_and_mark_the_slowest() {
        let s = splits(&action_of(&[1, 3, 6]));
        let shares: Vec<f32> = s.iter().map(|s| s.share).collect();
        for (got, want) in shares.iter().zip([0.1, 0.3, 0.6]) {
            assert!((got - want).abs() < 1e-6, "{shares:?}");
        }
        let slowest: Vec<bool> = s.iter().map(|s| s.slowest).collect();
        assert_eq!(slowest, [false, false, true]);
    }

    #[test]
    fn a_single_step_is_never_marked_slowest() {
        let s = splits(&action_of(&[5]));
        assert_eq!(s.len(), 1);
        assert!(!s[0].slowest);
        assert!((s[0].share - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_zero_total_gives_zero_shares() {
        let s = splits(&action_of(&[0, 0]));
        assert!(s.iter().all(|s| s.share == 0.0 && !s.slowest), "{s:?}");
    }

    #[test]
    fn clearing_empties_the_log() {
        let mut log = OpLog::default();
        log.push(rec(1, false));
        log.clear();
        assert!(log.is_empty());
        assert!(log.latest_foreground().is_none());
    }

    #[test]
    fn the_first_keyword_skips_comments_and_ignores_literals() {
        assert_eq!(
            first_keyword("/* x */ select 'a'").as_deref(),
            Some("SELECT")
        );
        assert_eq!(
            first_keyword("-- c\nupdate t set a=1").as_deref(),
            Some("UPDATE")
        );
        assert_eq!(first_keyword("  "), None);
        assert_eq!(first_keyword("-- only"), None);
        assert_eq!(first_keyword("'hunter2'"), None);
    }

    #[test]
    fn durations_read_in_milliseconds_then_seconds() {
        assert_eq!(duration_label(Duration::from_micros(300)), "<1 ms");
        assert_eq!(duration_label(Duration::from_millis(38)), "38 ms");
        assert_eq!(duration_label(Duration::from_millis(1260)), "1.3 s");
    }
}
