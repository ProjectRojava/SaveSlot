//! MySQL and MariaDB plans (16j). Three shapes arrive: the `query_block` JSON of MySQL 8 and
//! MariaDB (with `r_` figures after `ANALYZE FORMAT=JSON`), the `query_plan` JSON MySQL 9
//! writes, and the tree of `->` lines of MySQL's `EXPLAIN ANALYZE`.

use serde_json::{Map, Value};

use super::{Plan, PlanNode};
use crate::EngineKind;

const MAX_DEPTH: usize = 200;
/// What MySQL answers for a statement its plan reader cannot run.
const NOT_EXECUTABLE: &str = "<not executable by iterator executor>";

fn num(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(text).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn empty(engine: EngineKind, raw: &str) -> Plan {
    Plan {
        engine,
        analyzed: false,
        planning_ms: None,
        execution_ms: None,
        root: None,
        raw: raw.to_owned(),
        header: Vec::new(),
    }
}

fn no_plan(plan: &mut Plan) {
    plan.root = None;
    plan.header.push((
        "note".into(),
        "The server gives no plan of this kind for this statement; try Explain.".into(),
    ));
}

/// `EXPLAIN FORMAT=JSON` of either server, and MariaDB's `ANALYZE FORMAT=JSON`.
pub fn parse_mysql_json(raw: &str, engine: EngineKind) -> Plan {
    let mut plan = empty(engine, raw);
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return plan;
    };
    if let Some(tree) = value.get("query_plan") {
        plan.root = v2_node(tree, 0);
        if plan.root.as_ref().is_some_and(|r| r.op == NOT_EXECUTABLE) {
            no_plan(&mut plan);
        }
        return plan;
    }
    let Some(block) = value.get("query_block") else {
        return plan;
    };
    plan.planning_ms = value
        .get("query_optimization")
        .and_then(|o| o.get("r_total_time_ms"))
        .and_then(num);
    plan.execution_ms = block.get("r_total_time_ms").and_then(num);
    let cost = block
        .get("cost_info")
        .and_then(|c| c.get("query_cost"))
        .or_else(|| block.get("cost"))
        .and_then(num);
    let mut nodes = walk(block, 0);
    let mut root = match nodes.len() {
        0 => return plan,
        1 => nodes.remove(0),
        _ => PlanNode {
            op: "Query".into(),
            children: nodes,
            ..PlanNode::default()
        },
    };
    if root.est_cost.is_none() {
        root.est_cost = cost;
    }
    plan.analyzed = plan.execution_ms.is_some();
    plan.root = Some(root);
    plan
}

/// The operators of the `query_block` format, by the key that holds them.
fn operator(key: &str) -> Option<&'static str> {
    Some(match key {
        "nested_loop" => "Nested loop",
        "ordering_operation" | "filesort" => "Sort",
        "grouping_operation" => "Group",
        "duplicates_removal" => "Remove duplicates",
        "windowing" => "Window",
        "union_result" => "Union",
        "temporary_table" => "Temporary table",
        "block-nl-join" => "Block nested loop join",
        _ => return None,
    })
}

/// The nodes found in `v`: tables and operators, through any container that is neither.
fn walk(v: &Value, depth: usize) -> Vec<PlanNode> {
    if depth > MAX_DEPTH {
        return Vec::new();
    }
    let mut out = Vec::new();
    match v {
        Value::Array(items) => {
            for item in items {
                out.extend(walk(item, depth + 1));
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                if key == "table" && value.is_object() {
                    if let Some(o) = value.as_object() {
                        out.push(table_node(o, depth + 1));
                    }
                } else if let Some(op) = operator(key) {
                    let mut children = walk(value, depth + 1);
                    // A join of one table is that table.
                    if key == "nested_loop" && children.len() < 2 {
                        out.append(&mut children);
                        continue;
                    }
                    let mut node = PlanNode {
                        op: op.into(),
                        children,
                        ..PlanNode::default()
                    };
                    if let Some(o) = value.as_object() {
                        for (k, v) in o {
                            if !v.is_object() && !v.is_array() {
                                node.extra.push((k.clone(), text(v)));
                            }
                        }
                    }
                    out.push(node);
                } else if (value.is_object() || value.is_array())
                    && key != "cost_info"
                    && key != "r_engine_stats"
                {
                    out.extend(walk(value, depth + 1));
                }
            }
        }
        _ => {}
    }
    out
}

/// How MySQL's access types read in a plan.
fn access(kind: &str) -> &str {
    match kind {
        "ALL" => "Table scan",
        "index" => "Index scan",
        "range" => "Index range scan",
        "ref" | "ref_or_null" => "Index lookup",
        "eq_ref" | "const" | "system" => "Single-row lookup",
        "fulltext" => "Full-text lookup",
        "index_merge" => "Index merge",
        "unique_subquery" | "index_subquery" => "Index subquery",
        other => other,
    }
}

fn table_node(o: &Map<String, Value>, depth: usize) -> PlanNode {
    let mut n = PlanNode {
        op: o
            .get("access_type")
            .and_then(Value::as_str)
            .map_or_else(|| "Table".to_owned(), |a| access(a).to_owned()),
        ..PlanNode::default()
    };
    if o.get("update").is_some() {
        n.op = format!("Update: {}", n.op);
    }
    if o.get("delete").is_some() {
        n.op = format!("Delete: {}", n.op);
    }
    n.loops = o.get("r_loops").and_then(num);
    // MariaDB gives time over all loops; the model keeps it per loop.
    let time = ["r_table_time_ms", "r_other_time_ms"]
        .iter()
        .filter_map(|k| o.get(*k).and_then(num))
        .reduce(|a, b| a + b);
    n.actual_ms = time.map(|t| t / n.loops.unwrap_or(1.0).max(1.0));
    for (k, v) in o {
        match k.as_str() {
            "table_name" => n.relation = Some(text(v)),
            "key" => n.index = Some(text(v)),
            "rows_examined_per_scan" | "rows" => n.est_rows = num(v),
            "r_rows" => n.actual_rows = num(v),
            "attached_condition" => n.extra.push(("Filter".into(), text(v))),
            "access_type" | "r_loops" | "r_table_time_ms" | "r_other_time_ms" | "cost_info"
            | "r_engine_stats" | "used_columns" => {}
            _ if v.is_object() => {}
            _ if v.is_array() && v.as_array().is_some_and(|a| a.iter().any(Value::is_object)) => {}
            _ => n.extra.push((k.clone(), text(v))),
        }
    }
    n.est_cost = o
        .get("cost_info")
        .and_then(|c| c.get("prefix_cost"))
        .or_else(|| o.get("cost"))
        .and_then(num);
    // Subqueries materialized for this table.
    for (k, v) in o {
        if k != "cost_info" && k != "r_engine_stats" && (v.is_object() || v.is_array()) {
            n.children.extend(walk(v, depth + 1));
        }
    }
    n
}

/// MySQL 9's `query_plan` tree.
fn v2_node(v: &Value, depth: usize) -> Option<PlanNode> {
    let o = v.as_object()?;
    if depth > MAX_DEPTH {
        return None;
    }
    let mut n = PlanNode {
        op: o.get("operation").map(text).unwrap_or_else(|| "?".into()),
        ..PlanNode::default()
    };
    for (k, v) in o {
        match k.as_str() {
            "operation" => {}
            "table_name" => n.relation = Some(text(v)),
            "alias" => n.extra.push((k.clone(), text(v))),
            "index_name" => n.index = Some(text(v)),
            "estimated_rows" => n.est_rows = num(v),
            "estimated_total_cost" => n.est_cost = num(v),
            "actual_rows" => n.actual_rows = num(v),
            "actual_loops" => n.loops = num(v),
            "actual_last_row_ms" => n.actual_ms = num(v),
            "condition" => n.extra.push(("Filter".into(), text(v))),
            "inputs" | "inputs_from_select_list" => {
                if let Some(a) = v.as_array() {
                    n.children
                        .extend(a.iter().filter_map(|c| v2_node(c, depth + 1)));
                }
            }
            _ => n.extra.push((k.clone(), text(v))),
        }
    }
    // The alias is what the statement calls the table, as the other formats report it.
    if n.relation.is_some()
        && let Some(alias) = o.get("alias")
    {
        n.relation = Some(text(alias));
    }
    filter_to_scan(&mut n);
    Some(n)
}

/// A filter right above a full scan is that scan's filter.
fn filter_to_scan(n: &mut PlanNode) {
    if !n.op.starts_with("Filter:") {
        return;
    }
    let condition = n.op.trim_start_matches("Filter:").trim().to_owned();
    if let [child] = n.children.as_mut_slice()
        && child.op.starts_with("Table scan")
        && child.extra("Filter").is_none()
    {
        child.extra.push(("Filter".into(), condition));
    }
}

/// MySQL's `EXPLAIN ANALYZE`: one `->` line per node, indented four spaces a level.
pub fn parse_mysql_tree(raw: &str) -> Plan {
    let mut plan = empty(EngineKind::MySql, raw);
    let mut flat: Vec<(usize, PlanNode)> = Vec::new();
    for line in raw.lines() {
        let body = line.trim_start();
        let Some(body) = body.strip_prefix("->") else {
            // A condition with a line break in it continues the node above.
            if let Some((_, last)) = flat.last_mut()
                && !line.trim().is_empty()
            {
                last.extra.push(("more".into(), line.trim().to_owned()));
            }
            continue;
        };
        let depth = (line.len() - line.trim_start().len()) / 4;
        flat.push((depth.min(MAX_DEPTH), tree_node(body.trim())));
    }
    if flat.len() == 1 && flat.first().is_some_and(|(_, n)| n.op == NOT_EXECUTABLE) {
        no_plan(&mut plan);
        return plan;
    }
    plan.analyzed = flat.iter().any(|(_, n)| n.loops.is_some());
    plan.root = assemble(flat);
    plan
}

/// The value after `key=` in a `(cost=… rows=…)` group; the last of a `a..b` range.
fn figure(group: &str, key: &str) -> Option<f64> {
    let at = group.find(key)? + key.len();
    let word = group.get(at..)?.split([' ', ')']).next()?;
    word.rsplit("..").next()?.parse().ok()
}

fn tree_node(line: &str) -> PlanNode {
    let end = [
        "  (cost=",
        "  (actual time=",
        "  (never executed)",
        " (cost=",
    ]
    .iter()
    .filter_map(|m| line.find(m))
    .min()
    .unwrap_or(line.len());
    let (op, figures) = line.split_at(end);
    let op = op.trim();
    let mut n = PlanNode {
        op: op.to_owned(),
        ..PlanNode::default()
    };
    if let Some(at) = figures.find("(cost=") {
        let group = &figures[at..];
        let group = group.split(')').next().unwrap_or(group);
        n.est_cost = figure(group, "cost=");
        n.est_rows = figure(group, "rows=");
    }
    if let Some(at) = figures.find("(actual time=") {
        let group = &figures[at..];
        n.actual_ms = figure(group, "actual time=");
        n.actual_rows = figure(group, "rows=");
        n.loops = figure(group, "loops=");
    } else if figures.contains("(never executed)") {
        n.loops = Some(0.0);
    }
    // `… on t using i (…)`.
    let lower = op.to_ascii_lowercase();
    if (lower.contains("scan") || lower.contains("lookup"))
        && let Some(at) = op.find(" on ")
    {
        let rest = &op[at + 4..];
        n.relation = rest.split_whitespace().next().map(str::to_owned);
        if let Some(using) = rest.split_once(" using ") {
            n.index = using.1.split_whitespace().next().map(str::to_owned);
        }
    }
    if let Some(condition) = op.strip_prefix("Filter: ") {
        n.extra.push(("Filter".into(), condition.to_owned()));
    }
    n
}

/// Joins `(depth, node)` pairs in pre-order into a tree; several top lines get a common root.
fn assemble(flat: Vec<(usize, PlanNode)>) -> Option<PlanNode> {
    fn close(stack: &mut Vec<(usize, PlanNode)>, tops: &mut Vec<PlanNode>, to: usize) {
        while stack.last().is_some_and(|(d, _)| *d >= to) {
            let Some((_, mut n)) = stack.pop() else { break };
            filter_to_scan(&mut n);
            match stack.last_mut() {
                Some((_, parent)) => parent.children.push(n),
                None => tops.push(n),
            }
        }
    }
    let mut stack = Vec::new();
    let mut tops = Vec::new();
    for (depth, node) in flat {
        close(&mut stack, &mut tops, depth);
        stack.push((depth, node));
    }
    close(&mut stack, &mut tops, 0);
    match tops.len() {
        0 => None,
        1 => tops.pop(),
        _ => {
            // MySQL lists a subquery of the select list beside the main tree.
            let mut first = tops.remove(0);
            first.children.append(&mut tops);
            Some(first)
        }
    }
}
