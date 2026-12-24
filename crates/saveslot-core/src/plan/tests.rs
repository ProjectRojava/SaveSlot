use super::*;
use crate::{Capabilities, EngineKind, GuardClass};

const PG_PLAIN: &str = include_str!("../../../../spikes/plans/pg18-explain.json");
const PG_ANALYZE: &str = include_str!("../../../../spikes/plans/pg18-explain-analyze.json");
const PG_GENERIC: &str = include_str!("../../../../spikes/plans/pg18-generic.json");
const PG_UPDATE: &str = include_str!("../../../../spikes/plans/pg18-update-analyze.json");
const CRDB_VERBOSE: &str = include_str!("../../../../spikes/plans/crdb26-explain-verbose.txt");
const CRDB_ANALYZE: &str =
    include_str!("../../../../spikes/plans/crdb26-explain-analyze-verbose.txt");
const CRDB_DISTSQL: &str = include_str!("../../../../spikes/plans/crdb26-distsql.txt");

fn ops(p: &Plan) -> Vec<String> {
    p.nodes().iter().map(|n| n.op.clone()).collect()
}

#[test]
fn every_postgres_fixture_parses_into_a_tree_and_keeps_its_raw_text() {
    for (name, raw) in [
        ("plain", PG_PLAIN),
        ("analyze", PG_ANALYZE),
        ("generic", PG_GENERIC),
        ("update", PG_UPDATE),
    ] {
        let p = parse_postgres(raw);
        assert!(p.root.is_some(), "{name}");
        assert_eq!(p.raw, raw);
        assert!(!p.nodes().is_empty());
    }
    let p = parse_postgres(PG_ANALYZE);
    assert!(p.analyzed);
    assert_eq!(p.planning_ms, Some(0.559));
    assert_eq!(p.execution_ms, Some(5.423));
    assert_eq!(ops(&p)[0], "Hash Join");
    assert!(!parse_postgres(PG_PLAIN).analyzed);
    let root = p.root.as_ref().unwrap();
    assert_eq!(root.op, "Hash Join");
    assert_eq!(root.actual_rows, Some(296.0));
    assert_eq!(root.est_rows, Some(248.0));
    assert!(root.buffers.is_some_and(|b| b.hit == 274.0));
    assert_eq!(root.extra("Hash Cond"), Some("(o.user_id = u.id)"));
}

#[test]
fn a_postgres_update_is_a_modify_table_node_with_its_relation() {
    let p = parse_postgres(PG_UPDATE);
    let root = p.root.as_ref().unwrap();
    assert_eq!(root.op, "ModifyTable");
    assert_eq!(root.relation.as_deref(), Some("spike_o"));
    assert_eq!(root.extra("Operation"), Some("Update"));
}

#[test]
fn cockroach_text_plans_parse_with_estimates_actuals_and_tables() {
    let p = parse_cockroach(CRDB_VERBOSE);
    assert!(!p.analyzed);
    assert_eq!(ops(&p), ["hash join (inner)", "scan", "filter", "scan"]);
    let nodes = p.nodes();
    assert_eq!(nodes[0].est_rows, Some(247.0));
    assert_eq!(nodes[1].relation.as_deref(), Some("spike_u"));
    assert_eq!(nodes[1].index.as_deref(), Some("spike_u_pkey"));
    assert_eq!(nodes[3].est_rows, Some(5000.0));
    assert!(
        p.header
            .iter()
            .any(|(k, v)| k == "distribution" && v == "local")
    );
    assert!(
        p.header.iter().any(|(k, _)| k == "index recommendations"),
        "notes after the tree stay with the plan"
    );

    let a = parse_cockroach(CRDB_ANALYZE);
    assert!(a.analyzed);
    assert_eq!(a.execution_ms, Some(2.0));
    assert!((a.planning_ms.unwrap() - 0.53).abs() < 1e-9);
    let root = a.root.as_ref().unwrap();
    assert_eq!(root.actual_rows, Some(296.0));
    assert!((root.actual_ms.unwrap() - 0.211).abs() < 1e-9);
    assert_eq!(root.children.len(), 2);
}

#[test]
fn cockroach_distsql_text_parses_too() {
    let p = parse_cockroach(CRDB_DISTSQL);
    assert_eq!(ops(&p)[0], "hash join");
    assert_eq!(p.nodes().len(), 4);
    assert!(
        p.nodes()[3]
            .extra("spans")
            .is_some_and(|s| s == "FULL SCAN")
    );
}

#[test]
fn sqlite_rows_become_a_tree_with_relations_and_indexes() {
    let rows = vec![
        (
            3,
            0,
            "SEARCH u USING INTEGER PRIMARY KEY (rowid=?)".to_owned(),
        ),
        (5, 0, "SCAN o".to_owned()),
        (9, 5, "USE TEMP B-TREE FOR ORDER BY".to_owned()),
        (
            11,
            0,
            "SEARCH t USING COVERING INDEX t_idx (a=?)".to_owned(),
        ),
    ];
    let p = parse_sqlite(&rows);
    let root = p.root.as_ref().unwrap();
    assert_eq!(root.op, "QUERY PLAN");
    assert_eq!(root.children.len(), 3);
    assert_eq!(root.children[0].relation.as_deref(), Some("u"));
    assert_eq!(root.children[0].index.as_deref(), Some("primary key"));
    assert_eq!(root.children[1].children.len(), 1);
    assert_eq!(root.children[2].index.as_deref(), Some("t_idx"));
    // One row is that row, not a wrapper.
    assert_eq!(parse_sqlite(&rows[..1]).root.unwrap().op, "SEARCH");
}

#[test]
fn anything_that_does_not_parse_keeps_its_text_and_never_panics() {
    for raw in [
        "",
        "not json",
        "[]",
        "[{}]",
        "{\"Plan\": 5}",
        "[{\"Plan\": {\"Node Type\": 7, \"Plans\": \"x\"}}]",
    ] {
        let p = parse_postgres(raw);
        assert_eq!(p.raw, raw);
    }
    for raw in ["", "• \n•\n", "│ x: y\n", "\n\n• a\n          • b\n  • c"] {
        let _ = parse_cockroach(raw);
    }
    let p = parse_sqlite(&[(1, 1, "SCAN a".into()), (2, 99, "SCAN b".into())]);
    assert_eq!(
        p.nodes().len(),
        3,
        "a row pointing at itself or at nothing is still shown"
    );
}

#[test]
fn mutated_fixtures_never_panic() {
    for raw in [PG_ANALYZE, PG_UPDATE, CRDB_ANALYZE, CRDB_VERBOSE] {
        for end in (0..raw.len())
            .step_by(7)
            .filter(|i| raw.is_char_boundary(*i))
        {
            let _ = parse_postgres(&raw[..end]);
            let _ = parse_cockroach(&raw[..end]);
        }
    }
    let deep = format!(
        "[{{\"Plan\": {}{}}}]",
        "{\"Node Type\":\"A\",\"Plans\":[".repeat(150) + "{\"Node Type\":\"Z\"}",
        "]}".repeat(150)
    );
    let _ = parse_postgres(&deep);
}

#[test]
fn self_time_is_never_negative_and_shares_add_up() {
    let p = parse_postgres(PG_ANALYZE);
    for n in p.nodes() {
        assert!(n.self_ms().is_none_or(|s| s >= 0.0));
    }
    let total: f64 = (0..p.nodes().len()).filter_map(|i| p.share(i)).sum();
    assert!(total <= 1.05, "{total}");
    let c = parse_cockroach(CRDB_ANALYZE);
    for n in c.nodes() {
        assert!(n.self_ms().is_none_or(|s| s >= 0.0));
    }
}

fn node(op: &str) -> PlanNode {
    PlanNode {
        op: op.into(),
        ..PlanNode::default()
    }
}

fn plan(root: PlanNode, analyzed: bool) -> Plan {
    Plan {
        engine: EngineKind::Postgres,
        analyzed,
        planning_ms: None,
        execution_ms: None,
        root: Some(root),
        raw: String::new(),
        header: Vec::new(),
    }
}

fn rules(p: &Plan) -> Vec<&'static str> {
    advise(p).into_iter().map(|a| a.rule).collect()
}

#[test]
fn each_advice_rule_fires_on_its_case_and_stays_quiet_otherwise() {
    // Sequential scan of a large table under a selective filter.
    let mut scan = node("Seq Scan");
    scan.relation = Some("big".into());
    scan.est_rows = Some(2_000_000.0);
    scan.extra.push(("Filter".into(), "(a = 1)".into()));
    assert_eq!(rules(&plan(scan.clone(), false)), ["seq-scan-large"]);
    scan.est_rows = Some(500.0);
    assert!(
        rules(&plan(scan.clone(), false)).is_empty(),
        "a small table is fine"
    );
    scan.est_rows = Some(2_000_000.0);
    scan.extra.clear();
    assert!(rules(&plan(scan, false)).is_empty(), "no filter, no advice");

    // Misestimate, only when the plan ran.
    let mut m = node("Index Scan");
    m.est_rows = Some(10.0);
    m.actual_rows = Some(5000.0);
    assert_eq!(rules(&plan(m.clone(), true)), ["misestimate"]);
    assert!(rules(&plan(m.clone(), false)).is_empty());
    m.actual_rows = Some(50.0);
    assert!(rules(&plan(m, true)).is_empty(), "5x is not enough");

    // Spilling.
    let mut s = node("Sort");
    s.extra.push(("Sort Space Type".into(), "Disk".into()));
    assert_eq!(rules(&plan(s, true)), ["spill-to-disk"]);
    let mut h = node("Hash");
    h.extra.push(("Hash Batches".into(), "8".into()));
    assert_eq!(rules(&plan(h.clone(), true)), ["spill-to-disk"]);
    h.extra[0].1 = "1".into();
    assert!(rules(&plan(h, true)).is_empty());

    // Nested loop with a large outer input.
    let mut outer = node("Seq Scan");
    outer.est_rows = Some(50_000.0);
    let mut nl = node("Nested Loop");
    nl.children = vec![outer.clone(), node("Index Scan")];
    assert_eq!(rules(&plan(nl.clone(), false)), ["nested-loop-large-outer"]);
    nl.children[0].est_rows = Some(20.0);
    assert!(rules(&plan(nl, false)).is_empty());

    // Rows removed by a filter compared with rows returned.
    let mut f = node("Index Scan");
    f.actual_rows = Some(10.0);
    f.est_rows = Some(10.0);
    f.extra
        .push(("Rows Removed by Filter".into(), "90000".into()));
    assert_eq!(rules(&plan(f.clone(), true)), ["filter-discards-most"]);
    f.extra[0].1 = "50".into();
    assert!(rules(&plan(f, true)).is_empty());
}

#[test]
fn a_real_plan_with_a_seq_scan_and_no_filter_has_no_advice() {
    assert!(
        advise(&parse_postgres(PG_ANALYZE))
            .iter()
            .all(|a| a.rule != "seq-scan-large")
    );
}

#[test]
fn a_plan_matches_itself_node_for_node() {
    for p in [
        parse_postgres(PG_ANALYZE),
        parse_cockroach(CRDB_ANALYZE),
        parse_postgres(PG_UPDATE),
    ] {
        let m = match_plans(&p, &p);
        assert_eq!(m.pairs.len(), p.nodes().len());
        assert!(m.added.is_empty() && m.removed.is_empty());
        assert!(m.pairs.iter().all(|(a, b)| a == b));
    }
}

#[test]
fn adding_an_index_matches_the_scan_it_replaced_and_reports_the_delta() {
    let mut before_scan = node("Seq Scan");
    before_scan.relation = Some("orders".into());
    before_scan.actual_rows = Some(50_000.0);
    before_scan.actual_ms = Some(30.0);
    before_scan.loops = Some(1.0);
    let mut sort = node("Sort");
    sort.actual_ms = Some(35.0);
    sort.loops = Some(1.0);
    sort.children = vec![before_scan];
    let before = plan(sort, true);

    let mut after_scan = node("Index Scan");
    after_scan.relation = Some("orders".into());
    after_scan.index = Some("orders_user".into());
    after_scan.actual_rows = Some(10.0);
    after_scan.actual_ms = Some(0.05);
    after_scan.loops = Some(1.0);
    let after = plan(after_scan, true);

    let m = match_plans(&before, &after);
    assert_eq!(m.pairs, [(1, 0)], "the two scans are the same step");
    assert_eq!(m.removed, [0], "the sort went away");
    assert!(m.added.is_empty());
    let deltas = compare(&before, &after);
    let d = deltas.iter().find(|d| d.a == Some(1)).unwrap();
    assert_eq!(d.rows, Some(10.0 - 50_000.0));
    assert!(d.total_ms.unwrap() < -29.0);
}

#[test]
fn the_tree_layout_centres_parents_over_children_and_the_flame_stays_inside_its_parent() {
    let p = parse_postgres(PG_ANALYZE);
    let placed = tree_layout(&p);
    let kids = p.child_ids();
    for (i, c) in kids.iter().enumerate() {
        for &k in c {
            assert_eq!(placed[k].y, placed[i].y + 1);
        }
        if !c.is_empty() {
            let (lo, hi) = (placed[c[0]].x, placed[*c.last().unwrap()].x);
            assert!((placed[i].x - (lo + hi) / 2.0).abs() < 1e-9);
        }
    }
    let bars = flame(&p);
    assert_eq!(bars.len(), p.nodes().len());
    assert_eq!((bars[0].from, bars[0].to), (0.0, 1.0));
    for b in &bars {
        assert!(b.from <= b.to && b.to <= 1.0 + 1e-9);
        for &k in &kids[b.id] {
            let kb = bars.iter().find(|x| x.id == k).unwrap();
            assert!(
                kb.from >= b.from - 1e-9 && kb.to <= b.to + 1e-9,
                "{kb:?} in {b:?}"
            );
        }
    }
}

fn on(engine: EngineKind, tx: bool, caps: Capabilities, ro: bool) -> ExplainOn<'static> {
    ExplainOn {
        engine,
        caps,
        server_version: "8.4.3",
        in_transaction: tx,
        read_only: ro,
        transactional: true,
    }
}

fn run(
    class: GuardClass,
    analyze: bool,
    tx: bool,
    engine: EngineKind,
    caps: Capabilities,
    ro: bool,
) -> Result<ExplainPlan, ExplainRefusal> {
    explain_request(
        "UPDATE t SET a = 1 WHERE id = 2;",
        class,
        analyze,
        &on(engine, tx, caps, ro),
    )
}

#[test]
fn explain_analyze_of_a_write_is_wrapped_outside_and_inside_a_transaction() {
    let caps = Capabilities::SAVEPOINTS;
    let outside = run(
        GuardClass::WriteBounded,
        true,
        false,
        EngineKind::Postgres,
        caps,
        false,
    )
    .unwrap();
    assert_eq!(outside.before, ["BEGIN"]);
    assert_eq!(outside.after, ["ROLLBACK"]);
    assert!(outside.wrapped);
    assert_eq!(
        outside.explain,
        "EXPLAIN (ANALYZE, BUFFERS, FORMAT JSON) UPDATE t SET a = 1 WHERE id = 2"
    );
    let inside = run(
        GuardClass::WriteUnbounded,
        true,
        true,
        EngineKind::Cockroach,
        caps,
        false,
    )
    .unwrap();
    assert_eq!(inside.before, ["SAVEPOINT saveslot_explain"]);
    assert_eq!(
        inside.after,
        [
            "ROLLBACK TO SAVEPOINT saveslot_explain",
            "RELEASE SAVEPOINT saveslot_explain"
        ]
    );
    assert!(inside.explain.starts_with("EXPLAIN ANALYZE (VERBOSE) "));
    // Without savepoints a write in the user's transaction is refused.
    assert!(
        run(
            GuardClass::WriteBounded,
            true,
            true,
            EngineKind::Postgres,
            Capabilities::NONE,
            false
        )
        .is_err()
    );
}

#[test]
fn reads_are_explained_as_they_are_and_everything_unsafe_is_refused_with_a_reason() {
    let caps = Capabilities::SAVEPOINTS;
    let read = run(
        GuardClass::Read,
        true,
        true,
        EngineKind::Postgres,
        caps,
        true,
    )
    .unwrap();
    assert!(read.before.is_empty() && read.after.is_empty() && !read.wrapped);
    // Read-only profiles refuse a write before BEGIN, but plain EXPLAIN is a read.
    assert!(
        run(
            GuardClass::WriteBounded,
            true,
            false,
            EngineKind::Postgres,
            caps,
            true
        )
        .unwrap_err()
        .0
        .contains("read-only")
    );
    let plain = run(
        GuardClass::WriteBounded,
        false,
        false,
        EngineKind::Postgres,
        caps,
        true,
    )
    .unwrap();
    assert!(!plain.wrapped && plain.explain.starts_with("EXPLAIN (FORMAT JSON)"));
    for class in [
        GuardClass::Ddl,
        GuardClass::Truncate,
        GuardClass::Drop,
        GuardClass::Unknown,
    ] {
        assert!(
            run(class, true, false, EngineKind::Postgres, caps, false).is_err(),
            "{class:?}"
        );
    }
    for class in [GuardClass::Transaction, GuardClass::Session] {
        assert!(run(class, false, false, EngineKind::Postgres, caps, false).is_err());
    }
    assert!(
        explain_request(
            "  ;",
            GuardClass::Read,
            false,
            &on(EngineKind::Postgres, false, caps, false)
        )
        .is_err()
    );
}

#[test]
fn sqlite_explains_the_query_plan_and_says_it_did_not_analyse() {
    let p = run(
        GuardClass::WriteBounded,
        true,
        false,
        EngineKind::Sqlite,
        Capabilities::SAVEPOINTS,
        false,
    )
    .unwrap();
    assert_eq!(
        p.explain,
        "EXPLAIN QUERY PLAN UPDATE t SET a = 1 WHERE id = 2"
    );
    assert!(!p.wrapped && p.before.is_empty());
    assert!(p.note.is_some());
    assert!(
        run(
            GuardClass::Read,
            false,
            false,
            EngineKind::Sqlite,
            Capabilities::NONE,
            false
        )
        .unwrap()
        .note
        .is_none()
    );
}

#[test]
fn a_500_node_plan_parses_and_lays_out_well_inside_the_render_budget() {
    let mut text = String::from("• root\n");
    for i in 1..500 {
        text.push_str(&format!(
            "{}• n{i}\n{}  estimated row count: {i}\n",
            " ".repeat(((i % 20) + 1) * 4 - 4 + 4),
            " ".repeat(((i % 20) + 1) * 4 + 2)
        ));
    }
    let start = std::time::Instant::now();
    let p = parse_cockroach(&text);
    let _ = tree_layout(&p);
    let _ = flame(&p);
    let _ = advise(&p);
    assert!(p.nodes().len() >= 400);
    assert!(
        start.elapsed() < std::time::Duration::from_millis(300),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn a_distsql_request_never_analyzes_and_its_link_is_the_web_address_in_the_result() {
    assert_eq!(
        distsql_request("SELECT 1;", GuardClass::Read).unwrap(),
        "EXPLAIN (DISTSQL) SELECT 1"
    );
    // A write is explained, not run: nothing to wrap.
    assert!(distsql_request("DELETE FROM t", GuardClass::WriteUnbounded).is_ok());
    assert!(distsql_request("COMMIT", GuardClass::Transaction).is_err());
    assert!(distsql_request("  ; ", GuardClass::Read).is_err());
    let rs = crate::ResultSet {
        columns: Vec::new(),
        rows: vec![vec![
            crate::Cell::text("true"),
            crate::Cell::Null,
            crate::Cell::text("https://cockroachdb.github.io/distsqlplan/decode.html#abc"),
        ]],
        truncated: false,
        command_tag: None,
    };
    assert_eq!(
        distsql_url(&rs).as_deref(),
        Some("https://cockroachdb.github.io/distsqlplan/decode.html#abc")
    );
    let line = crate::ResultSet {
        rows: vec![vec![crate::Cell::text("Diagram: https://x.test/d#abc")]],
        ..rs.clone()
    };
    assert_eq!(distsql_url(&line).as_deref(), Some("https://x.test/d#abc"));
    assert_eq!(
        distsql_url(&crate::ResultSet {
            rows: Vec::new(),
            ..rs
        }),
        None
    );
    assert!(
        EngineKind::Cockroach
            .capabilities()
            .contains(Capabilities::DISTSQL_PLAN)
    );
    assert!(
        !EngineKind::Postgres
            .capabilities()
            .contains(Capabilities::DISTSQL_PLAN)
    );
}

macro_rules! fixtures {
    ($($server:literal $name:literal $file:literal),* $(,)?) => {
        [$(($server, $name, include_str!(concat!("fixtures/", $server, "/", $file)))),*]
    };
}

const MYSQL_JSON: [(&str, &str, &str); 30] = fixtures!(
    "mysql80" "join" "join.json", "mysql80" "filter" "filter.json",
    "mysql80" "subquery" "subquery.json", "mysql80" "aggregate" "aggregate.json",
    "mysql80" "union" "union.json", "mysql80" "update" "update.json",
    "mysql84" "join" "join.json", "mysql84" "filter" "filter.json",
    "mysql84" "subquery" "subquery.json", "mysql84" "aggregate" "aggregate.json",
    "mysql84" "union" "union.json", "mysql84" "update" "update.json",
    "mysql9" "join" "join.json", "mysql9" "filter" "filter.json",
    "mysql9" "subquery" "subquery.json", "mysql9" "aggregate" "aggregate.json",
    "mysql9" "union" "union.json", "mysql9" "update" "update.json",
    "mariadb1011" "join" "join.json", "mariadb1011" "filter" "filter.json",
    "mariadb1011" "subquery" "subquery.json", "mariadb1011" "aggregate" "aggregate.json",
    "mariadb1011" "union" "union.json", "mariadb1011" "update" "update.json",
    "mariadb118" "join" "join.json", "mariadb118" "filter" "filter.json",
    "mariadb118" "subquery" "subquery.json", "mariadb118" "aggregate" "aggregate.json",
    "mariadb118" "union" "union.json", "mariadb118" "update" "update.json",
);

const MYSQL_ANALYZED: [(&str, &str, &str); 25] = fixtures!(
    "mysql80" "join" "join.analyze.txt", "mysql80" "filter" "filter.analyze.txt",
    "mysql80" "subquery" "subquery.analyze.txt", "mysql80" "aggregate" "aggregate.analyze.txt",
    "mysql80" "union" "union.analyze.txt",
    "mysql84" "join" "join.analyze.txt", "mysql84" "filter" "filter.analyze.txt",
    "mysql84" "subquery" "subquery.analyze.txt", "mysql84" "aggregate" "aggregate.analyze.txt",
    "mysql84" "union" "union.analyze.txt",
    "mysql9" "join" "join.analyze.txt", "mysql9" "filter" "filter.analyze.txt",
    "mysql9" "subquery" "subquery.analyze.txt", "mysql9" "aggregate" "aggregate.analyze.txt",
    "mysql9" "union" "union.analyze.txt",
    "mariadb1011" "join" "join.analyze.json", "mariadb1011" "filter" "filter.analyze.json",
    "mariadb1011" "subquery" "subquery.analyze.json", "mariadb1011" "aggregate" "aggregate.analyze.json",
    "mariadb1011" "union" "union.analyze.json",
    "mariadb118" "join" "join.analyze.json", "mariadb118" "filter" "filter.analyze.json",
    "mariadb118" "subquery" "subquery.analyze.json", "mariadb118" "aggregate" "aggregate.analyze.json",
    "mariadb118" "union" "union.analyze.json",
);

fn mysql_engine(server: &str) -> EngineKind {
    if server.starts_with("maria") {
        EngineKind::MariaDb
    } else {
        EngineKind::MySql
    }
}

fn parse_one(server: &str, raw: &str) -> Plan {
    let rows: Vec<Vec<Option<&str>>> = vec![vec![Some(raw)]];
    parse_rows(mysql_engine(server), &rows)
}

fn relations(p: &Plan) -> Vec<String> {
    p.nodes()
        .iter()
        .filter_map(|n| n.relation.clone())
        .collect()
}

#[test]
fn every_mysql_and_mariadb_plan_parses_into_a_tree_that_names_its_tables() {
    for (server, name, raw) in MYSQL_JSON {
        let p = parse_one(server, raw);
        assert_eq!(p.raw, raw);
        assert_eq!(p.engine, mysql_engine(server));
        assert!(!p.analyzed, "{server} {name}");
        // MySQL 9 gives no JSON plan for a single-table update; the note says so.
        if server == "mysql9" && name == "update" {
            assert!(p.root.is_none() && !p.header.is_empty(), "{p:?}");
            continue;
        }
        let tables = relations(&p);
        let expected: &[&str] = match name {
            "join" => &["c", "o"],
            "filter" | "aggregate" | "update" => &["orders"],
            "subquery" => &["c", "o", "orders"],
            _ => &["customers", "orders"],
        };
        for table in expected {
            assert!(
                tables.iter().any(|t| t == table),
                "{server} {name}: {table} in {tables:?}"
            );
        }
    }
}

#[test]
fn analyzed_mysql_and_mariadb_plans_carry_actual_rows_and_milliseconds() {
    for (server, name, raw) in MYSQL_ANALYZED {
        let p = parse_one(server, raw);
        assert!(p.analyzed, "{server} {name}");
        let nodes = p.nodes();
        assert!(!relations(&p).is_empty(), "{server} {name}");
        assert!(
            nodes.iter().any(|n| n.actual_rows.is_some()),
            "{server} {name}"
        );
        assert!(
            nodes.iter().any(|n| n.actual_ms.is_some()),
            "{server} {name}"
        );
    }
}

#[test]
fn a_tree_plan_keeps_its_shape_estimates_and_loops() {
    let raw = include_str!("fixtures/mysql84/subquery.analyze.txt");
    let p = parse_one("mysql84", raw);
    let root = p.root.as_ref().unwrap();
    assert_eq!(root.op, "Nested loop inner join");
    assert_eq!(root.est_rows, Some(16.7e6));
    assert_eq!(root.actual_rows, Some(47.0));
    assert_eq!(root.actual_ms, Some(9.17));
    let lookup = p
        .nodes()
        .into_iter()
        .find(|n| n.relation.as_deref() == Some("<subquery3>"))
        .cloned()
        .unwrap();
    assert_eq!(lookup.index.as_deref(), Some("<auto_distinct_key>"));
    assert_eq!(lookup.loops, Some(1000.0));
    assert_eq!(lookup.actual_rows, Some(0.047));
}

#[test]
fn a_mariadb_time_is_per_loop_and_a_filter_stays_with_its_table() {
    let p = parse_one(
        "mariadb1011",
        include_str!("fixtures/mariadb1011/subquery.analyze.json"),
    );
    assert!(p.execution_ms.is_some() && p.planning_ms.is_some());
    let o = p
        .nodes()
        .into_iter()
        .find(|n| n.relation.as_deref() == Some("o"))
        .cloned()
        .unwrap();
    assert_eq!(o.loops, Some(47.0));
    assert_eq!(o.actual_rows, Some(50.0));
    assert!(
        (o.total_ms().unwrap() - 0.420_413_705).abs() < 1e-6,
        "{o:?}"
    );
    let orders = p
        .nodes()
        .into_iter()
        .find(|n| n.relation.as_deref() == Some("orders"))
        .cloned()
        .unwrap();
    assert_eq!(orders.extra("Filter"), Some("orders.total > 999"));
    assert_eq!(orders.index, None);
}

#[test]
fn mutated_mysql_plans_never_panic() {
    for (server, _, raw) in MYSQL_JSON.iter().chain(MYSQL_ANALYZED.iter()) {
        for end in (0..raw.len())
            .step_by(11)
            .filter(|i| raw.is_char_boundary(*i))
        {
            let _ = parse_one(server, &raw[..end]);
            let _ = parse_one(server, &raw[end..]);
        }
    }
    for raw in [
        "->",
        "-> x (cost=",
        "-> a (actual time=.. rows= loops=)",
        "{",
        "{}",
        "",
    ] {
        let _ = parse_one("mysql84", raw);
    }
    let deep = format!(
        "{{\"query_block\":{}{}}}",
        "{\"nested_loop\":[".repeat(300),
        "]}".repeat(300)
    );
    let _ = parse_one("mysql84", &deep);
}

#[test]
fn a_full_scan_and_a_sort_without_an_index_are_pointed_out() {
    for (server, raw) in [
        ("mysql84", include_str!("fixtures/mysql84/filter.json")),
        ("mysql9", include_str!("fixtures/mysql9/filter.json")),
        (
            "mariadb118",
            include_str!("fixtures/mariadb118/filter.json"),
        ),
        (
            "mysql84",
            include_str!("fixtures/mysql84/filter.analyze.txt"),
        ),
    ] {
        let p = parse_one(server, raw);
        assert!(rules(&p).contains(&"seq-scan-large"), "{server}: {p:?}");
    }
    for (server, raw) in [
        ("mysql84", include_str!("fixtures/mysql84/aggregate.json")),
        (
            "mariadb118",
            include_str!("fixtures/mariadb118/aggregate.json"),
        ),
    ] {
        let p = parse_one(server, raw);
        assert!(rules(&p).contains(&"filesort"), "{server}: {p:?}");
    }
    // A scan through an index is not a full scan.
    let p = parse_one("mysql84", include_str!("fixtures/mysql84/join.json"));
    assert!(!rules(&p).contains(&"seq-scan-large"), "{p:?}");
}

#[test]
fn mysql_and_mariadb_explain_in_their_own_words_and_refuse_what_they_cannot_undo() {
    let caps = Capabilities::SAVEPOINTS;
    let request = |engine, version: &'static str, class, analyze, transactional| {
        explain_request(
            "SELECT 1;",
            class,
            analyze,
            &ExplainOn {
                server_version: version,
                transactional,
                ..on(engine, false, caps, false)
            },
        )
    };
    let read = GuardClass::Read;
    for (engine, analyze, expected) in [
        (EngineKind::MySql, false, "EXPLAIN FORMAT=JSON SELECT 1"),
        (EngineKind::MySql, true, "EXPLAIN ANALYZE SELECT 1"),
        (EngineKind::MariaDb, false, "EXPLAIN FORMAT=JSON SELECT 1"),
        (EngineKind::MariaDb, true, "ANALYZE FORMAT=JSON SELECT 1"),
    ] {
        let p = request(engine, "11.8.2", read, analyze, true).unwrap();
        assert_eq!(p.explain, expected);
    }
    // EXPLAIN ANALYZE arrived in MySQL 8.0.18.
    assert!(
        request(EngineKind::MySql, "8.0.17", read, true, true)
            .unwrap_err()
            .0
            .contains("8.0.18")
    );
    assert!(request(EngineKind::MySql, "8.0.18", read, true, true).is_ok());
    assert!(request(EngineKind::MySql, "8.0.17", read, false, true).is_ok());
    let write = GuardClass::WriteBounded;
    for engine in [EngineKind::MySql, EngineKind::MariaDb] {
        let refused = request(engine, "11.8.2", write, true, false).unwrap_err();
        assert!(refused.0.contains("InnoDB"), "{refused}");
        let wrapped = request(engine, "11.8.2", write, true, true).unwrap();
        assert!(wrapped.wrapped && wrapped.before == ["BEGIN"]);
    }
}

#[test]
fn the_check_before_explaining_a_write_asks_about_every_named_table() {
    let (sql, params) =
        transactional_check_sql(&[(None, "o'r".into()), (Some("s".into()), "t".into())]).unwrap();
    assert!(sql.contains("t.table_schema = DATABASE() AND t.table_name = $1 "));
    assert!(sql.contains("t.table_schema = $2 AND t.table_name = $3 "));
    assert_eq!(params, ["o'r", "s", "t"]);
    assert_eq!(sql.matches("UNION ALL SELECT").count(), 1);
    assert_eq!(transactional_check_sql(&[]), None);
}
