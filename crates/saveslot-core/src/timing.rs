//! Timings of database operations (ADR-079): what one operation was, how long it took from being
//! queued to its answer, and a bounded log of the recent ones. The driver fills records; the app
//! keeps the log and shows it. A record never carries statement text beyond its first keyword, so
//! no value or bind parameter can reach the log.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::sql::{TokenKind, tokenize};

/// How many records the log keeps.
pub const KEEP: usize = 200;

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
    SqliteJob,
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
    /// Work nobody asked for just now (pings, schema re-checks, prefetches): logged, but never the
    /// operation the status bar shows.
    pub background: bool,
}

/// The most recent [`KEEP`] records.
#[derive(Debug, Default)]
pub struct OpLog {
    records: VecDeque<OpRecord>,
}

impl OpLog {
    pub fn push(&mut self, r: OpRecord) {
        self.records.push_back(r);
        while self.records.len() > KEEP {
            self.records.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.records.clear();
    }

    pub fn newest_first(&self) -> impl Iterator<Item = &OpRecord> {
        self.records.iter().rev()
    }

    pub fn latest_foreground(&self) -> Option<&OpRecord> {
        self.newest_first().find(|r| !r.background)
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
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
        }
    }

    #[test]
    fn the_log_keeps_the_newest_two_hundred() {
        let mut log = OpLog::default();
        for ms in 0..205 {
            log.push(rec(ms, false));
        }
        assert_eq!(log.len(), 200);
        let v: Vec<_> = log.newest_first().map(|r| r.elapsed).collect();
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
            log.latest_foreground().map(|r| r.elapsed),
            Some(Duration::from_millis(7))
        );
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
