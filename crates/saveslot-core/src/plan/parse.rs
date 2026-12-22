//! Plan parsers. Tolerant: every field that is not understood is kept in `extra`.

use serde_json::Value;

use super::{Buffers, Plan, PlanNode, parse_mysql_json, parse_mysql_tree};
use crate::EngineKind;

const MAX_DEPTH: usize = 200;

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// PostgreSQL `EXPLAIN (FORMAT JSON)`, plain or with `ANALYZE, BUFFERS`. On any failure the plan
/// has no root and keeps the raw text.
pub fn parse_postgres(raw: &str) -> Plan {
    let mut plan = Plan {
        engine: EngineKind::Postgres,
        analyzed: false,
        planning_ms: None,
        execution_ms: None,
        root: None,
        raw: raw.to_owned(),
        header: Vec::new(),
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return plan;
    };
    let top = match &value {
        Value::Array(a) => a.first(),
        other => Some(other),
    };
    let Some(top) = top.and_then(Value::as_object) else {
        return plan;
    };
    plan.planning_ms = top.get("Planning Time").and_then(num);
    plan.execution_ms = top.get("Execution Time").and_then(num);
    plan.analyzed = plan.execution_ms.is_some();
    for (k, v) in top {
        if !matches!(k.as_str(), "Plan" | "Planning Time" | "Execution Time") {
            plan.header.push((k.clone(), text(v)));
        }
    }
    plan.root = top.get("Plan").and_then(|p| pg_node(p, 0));
    plan
}

fn pg_node(v: &Value, depth: usize) -> Option<PlanNode> {
    let o = v.as_object()?;
    if depth > MAX_DEPTH {
        return None;
    }
    let mut n = PlanNode {
        op: o.get("Node Type").map(text).unwrap_or_else(|| "?".into()),
        ..PlanNode::default()
    };
    let mut b = Buffers::default();
    let mut has_buffers = false;
    for (k, v) in o {
        match k.as_str() {
            "Node Type" => {}
            "Relation Name" => n.relation = Some(text(v)),
            "Index Name" => n.index = Some(text(v)),
            "Plan Rows" => n.est_rows = num(v),
            "Actual Rows" | "Actual Rows (avg)" => n.actual_rows = num(v),
            "Actual Loops" => n.loops = num(v),
            "Total Cost" => n.est_cost = num(v),
            "Actual Total Time" => n.actual_ms = num(v),
            "Plans" => {
                if let Some(a) = v.as_array() {
                    for c in a {
                        if let Some(c) = pg_node(c, depth + 1) {
                            n.children.push(c);
                        }
                    }
                }
            }
            "Shared Hit Blocks" | "Local Hit Blocks" => {
                b.hit += num(v).unwrap_or(0.0);
                has_buffers = true;
            }
            "Shared Read Blocks" | "Local Read Blocks" => {
                b.read += num(v).unwrap_or(0.0);
                has_buffers = true;
            }
            "Shared Written Blocks" | "Local Written Blocks" => {
                b.written += num(v).unwrap_or(0.0);
                has_buffers = true;
            }
            "Temp Read Blocks" | "Temp Written Blocks" => {
                b.temp += num(v).unwrap_or(0.0);
                has_buffers = true;
            }
            _ => n.extra.push((k.clone(), text(v))),
        }
    }
    if has_buffers {
        n.buffers = Some(b);
    }
    Some(n)
}

/// A result of the engine's `EXPLAIN` statement (see `explain_request`) as a plan: the rows as
/// text cells. PostgreSQL returns the JSON in one cell (split over rows when long), CockroachDB
/// one text line per row, SQLite `(id, parent, notused, detail)`.
pub fn parse_rows(engine: EngineKind, rows: &[Vec<Option<&str>>]) -> Plan {
    fn cell<'a>(r: &[Option<&'a str>], i: usize) -> &'a str {
        r.get(i).copied().flatten().unwrap_or("")
    }
    match engine {
        EngineKind::Sqlite => {
            let rows: Vec<(i64, i64, String)> = rows
                .iter()
                .map(|r| {
                    (
                        cell(r, 0).parse().unwrap_or(0),
                        cell(r, 1).parse().unwrap_or(0),
                        cell(r, 3).to_owned(),
                    )
                })
                .collect();
            parse_sqlite(&rows)
        }
        EngineKind::Cockroach => parse_cockroach(
            &rows
                .iter()
                .map(|r| cell(r, 0))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        // JSON (`{`) or MySQL's tree of `->` lines.
        EngineKind::MySql | EngineKind::MariaDb => {
            let raw = rows
                .iter()
                .map(|r| cell(r, 0))
                .collect::<Vec<_>>()
                .join("\n");
            if raw.trim_start().starts_with('{') {
                parse_mysql_json(&raw, engine)
            } else {
                parse_mysql_tree(&raw)
            }
        }
        _ => parse_postgres(&rows.iter().map(|r| cell(r, 0)).collect::<Vec<_>>().join("")),
    }
}

/// A duration such as `211µs`, `2ms`, `1.5s`, `3m` in milliseconds.
pub(crate) fn duration_ms(s: &str) -> Option<f64> {
    let s = s.trim();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(s.len());
    let n: f64 = s[..split].replace(',', "").parse().ok()?;
    Some(match s[split..].trim() {
        "ns" => n / 1_000_000.0,
        "µs" | "us" => n / 1000.0,
        "ms" | "" => n,
        "s" => n * 1000.0,
        "m" => n * 60_000.0,
        "h" => n * 3_600_000.0,
        _ => return None,
    })
}

/// The leading number of `5,000 (100% of the table)`.
fn leading_number(s: &str) -> Option<f64> {
    let s = s.trim();
    let end = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(s.len());
    s[..end].replace(',', "").parse().ok()
}

/// CockroachDB `EXPLAIN (VERBOSE)` and `EXPLAIN ANALYZE (VERBOSE)` as text (S22).
pub fn parse_cockroach(raw: &str) -> Plan {
    let mut plan = Plan {
        engine: EngineKind::Cockroach,
        analyzed: false,
        planning_ms: None,
        execution_ms: None,
        root: None,
        raw: raw.to_owned(),
        header: Vec::new(),
    };
    // (depth, node), flat, joined into a tree afterwards.
    let mut flat: Vec<(usize, PlanNode)> = Vec::new();
    let mut in_tree = false;
    let mut after_tree = false;
    for line in raw.lines() {
        let chars: Vec<char> = line.chars().collect();
        let bullet = chars.iter().position(|&c| c == '•');
        if let Some(col) = bullet.filter(|_| !after_tree) {
            in_tree = true;
            let op: String = chars[col + 1..]
                .iter()
                .collect::<String>()
                .trim()
                .to_owned();
            flat.push((
                col / 4,
                PlanNode {
                    op,
                    ..PlanNode::default()
                },
            ));
            continue;
        }
        if line.trim().is_empty() {
            if in_tree {
                after_tree = true;
            }
            continue;
        }
        if after_tree || !in_tree {
            if let Some((k, v)) = line.split_once(':') {
                let (k, v) = (k.trim().to_owned(), v.trim().to_owned());
                match k.as_str() {
                    "planning time" => plan.planning_ms = duration_ms(&v),
                    "execution time" => {
                        plan.execution_ms = duration_ms(&v);
                        plan.analyzed = true;
                    }
                    _ => {}
                }
                plan.header.push((k, v));
            } else if !line.trim().is_empty() {
                plan.header.push((line.trim().to_owned(), String::new()));
            }
            continue;
        }
        // An attribute of the last node: strip the tree glyphs.
        let body: String = line
            .trim_start_matches(['│', '├', '└', '─', ' '])
            .to_owned();
        let Some((_, node)) = flat.last_mut() else {
            continue;
        };
        let (k, v) = match body.split_once(':') {
            Some((k, v)) => (k.trim().to_owned(), v.trim().to_owned()),
            None => (body.trim().to_owned(), String::new()),
        };
        match k.as_str() {
            "estimated row count" => node.est_rows = leading_number(&v),
            "actual row count" => node.actual_rows = leading_number(&v),
            "execution time" => node.actual_ms = duration_ms(&v),
            "table" => match v.split_once('@') {
                Some((t, i)) => {
                    node.relation = Some(t.to_owned());
                    node.index = Some(i.to_owned());
                }
                None => node.relation = Some(v),
            },
            _ => node.extra.push((k, v)),
        }
    }
    if plan.header.iter().any(|(k, _)| k == "execution time")
        || flat.iter().any(|(_, n)| n.actual_ms.is_some())
    {
        plan.analyzed = true;
    }
    plan.root = assemble(flat);
    plan
}

/// Joins `(depth, node)` pairs in pre-order into a tree. A node deeper than its parent allows is
/// attached to the nearest shallower one, so odd indentation never loses a node.
fn assemble(flat: Vec<(usize, PlanNode)>) -> Option<PlanNode> {
    let mut stack: Vec<(usize, PlanNode)> = Vec::new();
    let mut root: Option<PlanNode> = None;
    fn close(stack: &mut Vec<(usize, PlanNode)>, root: &mut Option<PlanNode>, to: usize) {
        while stack.last().is_some_and(|(d, _)| *d >= to) {
            let Some((_, n)) = stack.pop() else { break };
            match stack.last_mut() {
                Some((_, parent)) => parent.children.push(n),
                None => {
                    if root.is_none() {
                        *root = Some(n);
                    } else if let Some(r) = root.as_mut() {
                        r.children.push(n);
                    }
                }
            }
        }
    }
    for (depth, node) in flat {
        close(&mut stack, &mut root, depth);
        stack.push((depth, node));
    }
    close(&mut stack, &mut root, 0);
    root
}

/// `EXPLAIN QUERY PLAN` rows: `(id, parent, detail)`.
pub fn parse_sqlite(rows: &[(i64, i64, String)]) -> Plan {
    let raw = rows
        .iter()
        .map(|(_, _, d)| d.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut plan = Plan {
        engine: EngineKind::Sqlite,
        analyzed: false,
        planning_ms: None,
        execution_ms: None,
        root: None,
        raw,
        header: Vec::new(),
    };
    let nodes: Vec<(i64, i64, PlanNode)> = rows
        .iter()
        .map(|(id, parent, d)| (*id, *parent, sqlite_node(d)))
        .collect();
    let mut root = PlanNode {
        op: "QUERY PLAN".into(),
        ..PlanNode::default()
    };
    // Attach by walking the parent ids from the root, bounded.
    fn attach(
        nodes: &[(i64, i64, PlanNode)],
        parent: i64,
        depth: usize,
        seen: &mut Vec<bool>,
        out: &mut Vec<PlanNode>,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        for (k, (id, p, n)) in nodes.iter().enumerate() {
            if *p == parent && *id != parent && !seen[k] {
                seen[k] = true;
                let mut n = n.clone();
                attach(nodes, *id, depth + 1, seen, &mut n.children);
                out.push(n);
            }
        }
    }
    let mut seen = vec![false; nodes.len()];
    attach(&nodes, 0, 0, &mut seen, &mut root.children);
    // Rows that no chain of parents reaches (a row naming itself, or a missing parent) are shown too.
    for (k, (_, _, n)) in nodes.iter().enumerate() {
        if !seen[k] {
            root.children.push(n.clone());
        }
    }
    plan.root = Some(match root.children.len() {
        1 => root.children.remove(0),
        _ => root,
    });
    plan
}

fn sqlite_node(detail: &str) -> PlanNode {
    let mut n = PlanNode {
        op: detail.to_owned(),
        ..PlanNode::default()
    };
    let words: Vec<&str> = detail.split_whitespace().collect();
    let kind = words.first().copied().unwrap_or("");
    if matches!(kind, "SCAN" | "SEARCH") {
        n.op = kind.to_owned();
        let mut rest = &words[1..];
        if rest.first() == Some(&"TABLE") {
            rest = &rest[1..];
        }
        n.relation = rest
            .first()
            .filter(|w| **w != "USING" && !w.starts_with('('))
            .map(|w| (*w).to_owned());
        if let Some(i) = detail.find("USING ") {
            let using = &detail[i + 6..];
            let using = using.strip_prefix("COVERING ").unwrap_or(using);
            if let Some(idx) = using.strip_prefix("INDEX ") {
                n.index = idx.split_whitespace().next().map(str::to_owned);
            } else if using.starts_with("INTEGER PRIMARY KEY") || using.starts_with("PRIMARY KEY") {
                n.index = Some("primary key".into());
            }
            n.extra.push(("using".into(), using.to_owned()));
        }
    } else if detail.starts_with("USE TEMP B-TREE") {
        n.op = "USE TEMP B-TREE".into();
        n.extra.push((
            "for".into(),
            detail
                .trim_start_matches("USE TEMP B-TREE")
                .trim()
                .to_owned(),
        ));
    }
    n
}
