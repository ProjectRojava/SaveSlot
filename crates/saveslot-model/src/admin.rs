//! Live administration data (Phase 15n–15p, ADR-076): who is connected, who blocks whom, server
//! settings, statement statistics and roles. Read now and never cached (like `JobInfo`); the
//! drivers fill these, the app shows them. Everything here is pure.

use std::collections::{BTreeMap, BTreeSet};

/// The administration views a data source can offer (each is a tab, ADR-076).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdminView {
    Activity,
    Locks,
    Settings,
    Statements,
    Roles,
}

impl AdminView {
    pub const ALL: [AdminView; 5] = [
        Self::Activity,
        Self::Locks,
        Self::Settings,
        Self::Statements,
        Self::Roles,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Activity => "Activity",
            Self::Locks => "Locks",
            Self::Settings => "Server settings",
            Self::Statements => "Top statements",
            Self::Roles => "Roles",
        }
    }
}

/// What a read returned, and what it could not read for lack of a privilege.
#[derive(Debug, Clone, PartialEq)]
pub struct AdminRead<T> {
    pub rows: Vec<T>,
    pub needs: Option<Needs>,
}

impl<T> Default for AdminRead<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            needs: None,
        }
    }
}

/// One session of the server.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ActivityRow {
    /// PID (PostgreSQL) or session id (CockroachDB): what cancel and terminate take.
    pub id: String,
    pub database: String,
    pub user: String,
    pub application: String,
    pub client: String,
    pub state: String,
    pub wait: String,
    pub transaction_start: String,
    pub query_start: String,
    pub duration_secs: Option<f64>,
    /// Other sessions' text is shown, never logged or written to history.
    pub query: String,
    /// One of SaveSlot's own sessions.
    pub own: bool,
    /// This is the session that read the list: it cannot be terminated from here.
    pub this_session: bool,
    /// The server hid the details (the role lacks `pg_read_all_stats`).
    pub hidden: bool,
}

/// What the Activity list hides and how it is ordered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityView {
    pub hide_idle: bool,
    pub hide_own: bool,
    pub user: Option<String>,
    pub database: Option<String>,
}

/// The rows to show, longest running first.
pub fn activity_view<'a>(rows: &'a [ActivityRow], view: &ActivityView) -> Vec<&'a ActivityRow> {
    let mut out: Vec<&ActivityRow> = rows
        .iter()
        .filter(|r| !(view.hide_idle && r.state.eq_ignore_ascii_case("idle")))
        .filter(|r| !(view.hide_own && r.own))
        .filter(|r| {
            view.user
                .as_ref()
                .is_none_or(|u| r.user.eq_ignore_ascii_case(u))
        })
        .filter(|r| {
            view.database
                .as_ref()
                .is_none_or(|d| r.database.eq_ignore_ascii_case(d))
        })
        .collect();
    out.sort_by(|a, b| {
        b.duration_secs
            .unwrap_or(-1.0)
            .total_cmp(&a.duration_secs.unwrap_or(-1.0))
    });
    out
}

/// `waiter` waits for a lock `holder` has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockPair {
    pub waiter: String,
    pub holder: String,
    pub relation: String,
    pub mode: String,
}

/// A row of the blocking tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockRow {
    pub id: String,
    pub depth: usize,
    /// What it waits for (empty for a root).
    pub relation: String,
    pub mode: String,
    /// The session is part of a cycle (a deadlock the server has not resolved yet), listed once.
    pub cycle: bool,
}

/// The blocking chains as a forest, blockers first. A session that blocks others and waits for
/// nobody is a root; a cycle has no such root, so its lowest id stands for it and is marked.
pub fn blocking_tree(pairs: &[BlockPair]) -> Vec<BlockRow> {
    let mut children: BTreeMap<&str, Vec<&BlockPair>> = BTreeMap::new();
    let mut waiting: BTreeSet<&str> = BTreeSet::new();
    let mut involved: BTreeSet<&str> = BTreeSet::new();
    for p in pairs {
        children.entry(p.holder.as_str()).or_default().push(p);
        waiting.insert(p.waiter.as_str());
        involved.insert(p.waiter.as_str());
        involved.insert(p.holder.as_str());
    }
    let mut out = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    fn walk<'a>(
        id: &'a str,
        depth: usize,
        wait: Option<&BlockPair>,
        children: &BTreeMap<&'a str, Vec<&'a BlockPair>>,
        seen: &mut BTreeSet<&'a str>,
        out: &mut Vec<BlockRow>,
    ) {
        let cycle = !seen.insert(id);
        out.push(BlockRow {
            id: id.to_owned(),
            depth,
            relation: wait.map(|p| p.relation.clone()).unwrap_or_default(),
            mode: wait.map(|p| p.mode.clone()).unwrap_or_default(),
            cycle,
        });
        if cycle {
            return;
        }
        for p in children.get(id).into_iter().flatten() {
            walk(p.waiter.as_str(), depth + 1, Some(p), children, seen, out);
        }
    }
    for id in involved.iter().copied().filter(|i| !waiting.contains(i)) {
        walk(id, 0, None, &children, &mut seen, &mut out);
    }
    // What no root reached is in a cycle: start each such group at its lowest id.
    for id in involved.iter().copied() {
        if !seen.contains(id) {
            walk(id, 0, None, &children, &mut seen, &mut out);
        }
    }
    out
}

/// A server setting.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingRow {
    pub name: String,
    /// `None` where the role may not read it.
    pub value: Option<String>,
    pub unit: String,
    pub source: String,
    pub category: String,
    pub description: String,
    pub pending_restart: bool,
    pub changed: bool,
}

pub fn settings_view<'a>(
    rows: &'a [SettingRow],
    changed_only: bool,
    category: Option<&str>,
    name: &str,
) -> Vec<&'a SettingRow> {
    let name = name.to_ascii_lowercase();
    rows.iter()
        .filter(|r| !changed_only || r.changed)
        .filter(|r| category.is_none_or(|c| r.category.eq_ignore_ascii_case(c)))
        .filter(|r| {
            name.is_empty()
                || r.name.to_ascii_lowercase().contains(&name)
                || r.description.to_ascii_lowercase().contains(&name)
        })
        .collect()
}

/// One normalised statement of the server's statistics.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatementStat {
    pub query: String,
    pub user: String,
    pub database: String,
    pub calls: f64,
    pub total_ms: f64,
    pub mean_ms: f64,
    pub rows: f64,
    /// The engine's extras (buffers, retries), in order.
    pub extra: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopSort {
    TotalTime,
    MeanTime,
    Calls,
    Rows,
}

pub fn sort_statements(rows: &mut [StatementStat], by: TopSort) {
    let key = |r: &StatementStat| match by {
        TopSort::TotalTime => r.total_ms,
        TopSort::MeanTime => r.mean_ms,
        TopSort::Calls => r.calls,
        TopSort::Rows => r.rows,
    };
    rows.sort_by(|a, b| key(b).total_cmp(&key(a)));
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleMembership {
    pub role: String,
    pub admin_option: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleInfo {
    pub name: String,
    pub login: bool,
    pub superuser: bool,
    pub create_role: bool,
    pub create_db: bool,
    pub replication: bool,
    pub bypass_rls: bool,
    pub connection_limit: Option<i64>,
    pub valid_until: Option<String>,
    /// The roles this one is a member of.
    pub member_of: Vec<RoleMembership>,
}

/// What a default privilege applies to (`ALTER DEFAULT PRIVILEGES … ON <kind>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DefaultKind {
    Tables,
    Sequences,
    Functions,
    Types,
    Schemas,
}

impl DefaultKind {
    /// The `pg_default_acl.defaclobjtype` letter.
    pub fn from_letter(c: &str) -> Option<Self> {
        Some(match c {
            "r" => Self::Tables,
            "S" => Self::Sequences,
            "f" => Self::Functions,
            "T" => Self::Types,
            "n" => Self::Schemas,
            _ => return None,
        })
    }

    pub fn keyword(self) -> &'static str {
        match self {
            Self::Tables => "TABLES",
            Self::Sequences => "SEQUENCES",
            Self::Functions => "FUNCTIONS",
            Self::Types => "TYPES",
            Self::Schemas => "SCHEMAS",
        }
    }
}

/// One privilege that objects created later by `role` start with.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DefaultPrivilege {
    /// The role whose future objects the rule covers (`FOR ROLE`).
    pub role: String,
    /// `None`: in every schema.
    pub schema: Option<String>,
    pub kind: DefaultKind,
    /// `PUBLIC` for everyone.
    pub grantee: String,
    pub privilege: String,
    pub grantable: bool,
}

/// What a view could not read because of a missing privilege.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    ReadAllStats,
    SignalBackend,
    ViewActivity,
    ViewClusterSetting,
    ReadAllSettings,
    StatementStatsExtension,
    Other,
}

/// The text a view shows instead of an error (S31).
pub fn needs_message(n: Needs) -> &'static str {
    match n {
        Needs::ReadAllStats => {
            "Some columns are hidden: you need the pg_read_all_stats role to see other users' sessions."
        }
        Needs::SignalBackend => {
            "You need the pg_signal_backend role (or to be a superuser) to cancel or end another user's session."
        }
        Needs::ViewActivity => "You need the VIEWACTIVITY privilege to see other users' sessions.",
        Needs::ViewClusterSetting => {
            "You need the VIEWCLUSTERSETTING (or MODIFYCLUSTERSETTING) privilege to list cluster settings."
        }
        Needs::ReadAllSettings => "Some values are hidden: you need the pg_read_all_settings role.",
        Needs::StatementStatsExtension => {
            "pg_stat_statements is not available. Add it to shared_preload_libraries in postgresql.conf, restart the server, then run CREATE EXTENSION pg_stat_statements in this database. SaveSlot never changes the server's configuration."
        }
        Needs::Other => "You do not have the privilege this view needs.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(w: &str, h: &str) -> BlockPair {
        BlockPair {
            waiter: w.into(),
            holder: h.into(),
            relation: "t".into(),
            mode: "RowExclusiveLock".into(),
        }
    }

    fn ids(rows: &[BlockRow]) -> Vec<(String, usize, bool)> {
        rows.iter()
            .map(|r| (r.id.clone(), r.depth, r.cycle))
            .collect()
    }

    #[test]
    fn a_chain_is_a_tree_with_the_root_blocker_first() {
        // 3 waits for 2, 2 waits for 1, 4 waits for 1.
        let t = blocking_tree(&[pair("3", "2"), pair("2", "1"), pair("4", "1")]);
        assert_eq!(
            ids(&t),
            [
                ("1".into(), 0, false),
                ("2".into(), 1, false),
                ("3".into(), 2, false),
                ("4".into(), 1, false)
            ]
        );
        assert_eq!(t[0].relation, "");
        assert_eq!(t[1].relation, "t");
    }

    #[test]
    fn a_deadlock_is_reported_once_and_marked() {
        let t = blocking_tree(&[pair("1", "2"), pair("2", "1")]);
        let cycles = t.iter().filter(|r| r.cycle).count();
        assert_eq!(cycles, 1, "{t:?}");
        assert_eq!(t.iter().filter(|r| r.depth == 0).count(), 1);
        // A cycle next to an ordinary chain.
        let t = blocking_tree(&[pair("1", "2"), pair("2", "1"), pair("9", "8")]);
        assert!(t.iter().any(|r| r.id == "8" && r.depth == 0) && t.iter().any(|r| r.cycle));
    }

    #[test]
    fn nothing_blocked_is_an_empty_tree_and_a_self_wait_does_not_loop() {
        assert!(blocking_tree(&[]).is_empty());
        let t = blocking_tree(&[pair("1", "1")]);
        assert!(t.len() <= 2 && t.iter().any(|r| r.cycle));
    }

    #[test]
    fn the_activity_view_filters_and_orders_by_duration() {
        let row = |id: &str, state: &str, user: &str, own: bool, d: Option<f64>| ActivityRow {
            id: id.into(),
            state: state.into(),
            user: user.into(),
            own,
            duration_secs: d,
            ..Default::default()
        };
        let rows = [
            row("1", "idle", "a", false, Some(5.0)),
            row("2", "active", "a", true, Some(1.0)),
            row("3", "active", "b", false, Some(9.0)),
            row("4", "active", "b", false, None),
        ];
        let all: Vec<_> = activity_view(&rows, &ActivityView::default())
            .iter()
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(all, ["3", "1", "2", "4"]);
        let v = ActivityView {
            hide_idle: true,
            hide_own: true,
            user: Some("B".into()),
            database: None,
        };
        assert_eq!(
            activity_view(&rows, &v)
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["3", "4"]
        );
    }

    #[test]
    fn settings_and_statements_filter_and_sort() {
        let s = |n: &str, c: &str, ch: bool| SettingRow {
            name: n.into(),
            category: c.into(),
            changed: ch,
            description: "d".into(),
            ..Default::default()
        };
        let rows = [
            s("work_mem", "Resource", true),
            s("port", "Connections", false),
            s("max_connections", "Connections", true),
        ];
        assert_eq!(settings_view(&rows, true, None, "").len(), 2);
        assert_eq!(
            settings_view(&rows, false, Some("connections"), "max").len(),
            1
        );
        let mut st = vec![
            StatementStat {
                query: "a".into(),
                calls: 1.0,
                total_ms: 9.0,
                mean_ms: 9.0,
                rows: 1.0,
                ..Default::default()
            },
            StatementStat {
                query: "b".into(),
                calls: 100.0,
                total_ms: 50.0,
                mean_ms: 0.5,
                rows: 5.0,
                ..Default::default()
            },
        ];
        sort_statements(&mut st, TopSort::TotalTime);
        assert_eq!(st[0].query, "b");
        sort_statements(&mut st, TopSort::MeanTime);
        assert_eq!(st[0].query, "a");
        for n in [
            Needs::ReadAllStats,
            Needs::SignalBackend,
            Needs::ViewActivity,
            Needs::ViewClusterSetting,
            Needs::ReadAllSettings,
            Needs::StatementStatsExtension,
            Needs::Other,
        ] {
            assert!(!needs_message(n).is_empty());
        }
    }
}
