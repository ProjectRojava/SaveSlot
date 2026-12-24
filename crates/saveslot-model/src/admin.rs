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
    /// Rows whose query, user, application or database contain this (any case).
    pub text: String,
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
        .filter(|r| {
            let t = view.text.to_lowercase();
            t.is_empty()
                || [&r.query, &r.user, &r.application, &r.database]
                    .iter()
                    .any(|f| f.to_lowercase().contains(&t))
        })
        .collect();
    out.sort_by(|a, b| {
        b.duration_secs
            .unwrap_or(-1.0)
            .total_cmp(&a.duration_secs.unwrap_or(-1.0))
    });
    out
}

/// The distinct values of a column of the activity list, sorted (any case counts once).
pub fn distinct_values<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out: Vec<String> = Vec::new();
    for v in values.filter(|v| !v.is_empty()) {
        if seen.insert(v.to_lowercase()) {
            out.push(v.to_owned());
        }
    }
    out.sort_by_key(|v| v.to_lowercase());
    out
}

/// What a click on a filter button picks next: all → the first value → … → the last → all. A
/// current value that has left the list starts over at all.
pub fn next_choice(current: Option<&str>, options: &[String]) -> Option<String> {
    match current.and_then(|c| options.iter().position(|o| o.eq_ignore_ascii_case(c))) {
        None if current.is_some() => None,
        None => options.first().cloned(),
        Some(i) => options.get(i + 1).cloned(),
    }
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

/// The statements whose text or user contains `text` (any case); all of them when it is empty.
pub fn filter_statements(rows: &[StatementStat], text: &str) -> Vec<StatementStat> {
    let t = text.to_lowercase();
    rows.iter()
        .filter(|r| {
            t.is_empty()
                || r.query.to_lowercase().contains(&t)
                || r.user.to_lowercase().contains(&t)
        })
        .cloned()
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
    /// `query` is a digest with `?` where values were: it cannot be explained.
    pub placeholders: bool,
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
    /// MySQL and MariaDB: the `PROCESS` privilege.
    Process,
    /// `SELECT` on `performance_schema`.
    PerformanceSchema,
    /// The server runs with `performance_schema` off.
    PerformanceSchemaOff,
    ConnectionAdmin,
    /// `SELECT` on the `mysql` database.
    AccountTables,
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
        Needs::Process => {
            "You need the PROCESS privilege to see other users' sessions and their locks."
        }
        Needs::PerformanceSchema => {
            "You need SELECT on the performance_schema database to see this."
        }
        Needs::PerformanceSchemaOff => {
            "performance_schema is off, so the server keeps no statement statistics or lock waits. Set performance_schema=ON in the server's configuration file and restart it. SaveSlot never changes the server's configuration."
        }
        Needs::ConnectionAdmin => {
            "You need the CONNECTION_ADMIN privilege (CONNECTION ADMIN on MariaDB) to cancel or end another user's session."
        }
        Needs::AccountTables => "You need SELECT on the mysql database to list accounts and roles.",
        Needs::Other => "You do not have the privilege this view needs.",
    }
}

/// One line of the membership graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MembershipRow {
    pub role: String,
    pub depth: usize,
    pub admin_option: bool,
    /// The role is already shown above it on this path (a membership cycle); not expanded again.
    pub cycle: bool,
}

/// Who belongs to whom, as a forest with group roles first. A root is a role that has members
/// and belongs to no other role; a cycle has no root, so the first role by name stands for it.
/// Roles with no membership edge are left out.
pub fn membership_tree(roles: &[RoleInfo]) -> Vec<MembershipRow> {
    let mut members: BTreeMap<&str, Vec<(&str, bool)>> = BTreeMap::new();
    let mut belongs: BTreeSet<&str> = BTreeSet::new();
    for r in roles {
        for m in &r.member_of {
            members
                .entry(m.role.as_str())
                .or_default()
                .push((r.name.as_str(), m.admin_option));
            belongs.insert(r.name.as_str());
        }
    }
    for v in members.values_mut() {
        v.sort();
    }
    fn walk<'a>(
        name: &'a str,
        depth: usize,
        admin_option: bool,
        members: &BTreeMap<&'a str, Vec<(&'a str, bool)>>,
        path: &mut Vec<&'a str>,
        out: &mut Vec<MembershipRow>,
    ) {
        let cycle = path.contains(&name);
        out.push(MembershipRow {
            role: name.to_owned(),
            depth,
            admin_option,
            cycle,
        });
        if cycle {
            return;
        }
        path.push(name);
        for (child, admin) in members.get(name).into_iter().flatten() {
            walk(child, depth + 1, *admin, members, path, out);
        }
        path.pop();
    }
    let mut out = Vec::new();
    let mut shown: BTreeSet<&str> = BTreeSet::new();
    let roots: Vec<&str> = members
        .keys()
        .copied()
        .filter(|g| !belongs.contains(g))
        .collect();
    for root in roots {
        walk(root, 0, false, &members, &mut Vec::new(), &mut out);
    }
    shown.extend(out.iter().map(|r| r.role.as_str()));
    // Whatever no root reaches is on a cycle.
    let rest: Vec<&str> = members
        .keys()
        .copied()
        .filter(|g| !shown.contains(g))
        .collect();
    for g in rest {
        if !out.iter().any(|r| r.role == g) {
            walk(g, 0, false, &members, &mut Vec::new(), &mut out);
        }
    }
    out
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
            text: String::new(),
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
            Needs::Process,
            Needs::PerformanceSchema,
            Needs::PerformanceSchemaOff,
            Needs::ConnectionAdmin,
            Needs::AccountTables,
            Needs::Other,
        ] {
            assert!(!needs_message(n).is_empty());
        }
    }
}

#[cfg(test)]
mod membership_tests {
    use super::*;

    fn role(name: &str, of: &[(&str, bool)]) -> RoleInfo {
        RoleInfo {
            name: name.into(),
            member_of: of
                .iter()
                .map(|(r, a)| RoleMembership {
                    role: (*r).into(),
                    admin_option: *a,
                })
                .collect(),
            ..RoleInfo::default()
        }
    }

    fn lines(rows: &[MembershipRow]) -> Vec<String> {
        rows.iter()
            .map(|r| {
                format!(
                    "{}{}{}{}",
                    "  ".repeat(r.depth),
                    r.role,
                    if r.admin_option { " (admin)" } else { "" },
                    if r.cycle { " (cycle)" } else { "" }
                )
            })
            .collect()
    }

    #[test]
    fn the_text_filters_match_any_case_and_an_empty_one_keeps_everything() {
        let row = |q: &str, u: &str| ActivityRow {
            query: q.into(),
            user: u.into(),
            ..ActivityRow::default()
        };
        let rows = [row("SELECT 1", "alice"), row("update t", "bob")];
        let mut v = ActivityView {
            text: "UPDATE".into(),
            ..ActivityView::default()
        };
        assert_eq!(activity_view(&rows, &v).len(), 1);
        v.text = "ALI".into();
        assert_eq!(activity_view(&rows, &v)[0].user, "alice");
        v.text.clear();
        assert_eq!(activity_view(&rows, &v).len(), 2);
        let stats = [StatementStat {
            query: "SELECT x".into(),
            user: "u".into(),
            ..Default::default()
        }];
        assert_eq!(filter_statements(&stats, "select").len(), 1);
        assert!(filter_statements(&stats, "zzz").is_empty());
    }

    #[test]
    fn a_filter_button_cycles_through_the_values_and_back_to_all() {
        let opts = distinct_values(["bob", "Alice", "alice", "", "carol"].into_iter());
        assert_eq!(opts, ["Alice", "bob", "carol"]);
        let a = next_choice(None, &opts);
        assert_eq!(a.as_deref(), Some("Alice"));
        let b = next_choice(a.as_deref(), &opts);
        assert_eq!(b.as_deref(), Some("bob"));
        assert_eq!(next_choice(Some("carol"), &opts), None);
        assert_eq!(next_choice(Some("gone"), &opts), None);
        assert_eq!(next_choice(None, &[]), None);
    }

    #[test]
    fn groups_come_first_with_their_members_below_and_loners_are_left_out() {
        let roles = [
            role("alice", &[("staff", true)]),
            role("staff", &[("readers", false)]),
            role("readers", &[]),
            role("bob", &[("readers", false)]),
            role("loner", &[]),
        ];
        assert_eq!(
            lines(&membership_tree(&roles)),
            ["readers", "  bob", "  staff", "    alice (admin)"]
        );
    }

    #[test]
    fn a_cycle_is_shown_once_and_marked() {
        let roles = [role("a", &[("b", false)]), role("b", &[("a", false)])];
        assert_eq!(
            lines(&membership_tree(&roles)),
            ["a", "  b", "    a (cycle)"]
        );
        assert!(membership_tree(&[]).is_empty());
    }
}
