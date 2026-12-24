//! Advice on a plan (VZ-5): each rule has an id, a message and the node it points at.

use super::{Plan, PlanNode};

#[derive(Debug, Clone, PartialEq)]
pub struct Advice {
    pub rule: &'static str,
    pub message: String,
    /// Pre-order id of the node.
    pub node: usize,
}

const LARGE_TABLE_ROWS: f64 = 10_000.0;
const MISESTIMATE: f64 = 10.0;
const LARGE_OUTER_ROWS: f64 = 10_000.0;
const FILTER_WASTE: f64 = 10.0;
const FILTER_MIN_REMOVED: f64 = 1_000.0;

fn is_scan_without_index(n: &PlanNode) -> bool {
    let op = n.op.to_ascii_lowercase();
    (op.contains("seq scan") || (op == "scan" && n.index.is_none()) && n.relation.is_some())
        || (op == "scan" && n.extra("spans").is_some_and(|s| s.contains("FULL SCAN")))
        || (op == "scan" && n.relation.is_some() && n.index.is_none())
        // MySQL and MariaDB.
        || (op.starts_with("table scan") && n.relation.is_some() && n.index.is_none())
}

/// The most rows any node of the subtree is estimated to return.
fn largest_estimate(n: &PlanNode) -> Option<f64> {
    n.children
        .iter()
        .filter_map(largest_estimate)
        .chain(n.est_rows)
        .reduce(f64::max)
}

fn removed_by_filter(n: &PlanNode) -> Option<f64> {
    n.extra("Rows Removed by Filter")
        .and_then(|v| v.parse::<f64>().ok())
}

fn rows_out(n: &PlanNode) -> Option<f64> {
    Some(n.actual_rows? * n.loops.unwrap_or(1.0))
}

/// Runs every rule over the plan.
pub fn advise(plan: &Plan) -> Vec<Advice> {
    let nodes = plan.nodes();
    let kids = plan.child_ids();
    let mut out = Vec::new();
    for (id, n) in nodes.iter().enumerate() {
        let op = n.op.to_ascii_lowercase();
        let filtered = n.extra("Filter").is_some()
            || n.extra("filter").is_some()
            || removed_by_filter(n).is_some();
        // 1. A large table read in full under a filter that keeps little.
        if is_scan_without_index(n) && filtered {
            let big = n.est_rows.is_some_and(|r| r >= LARGE_TABLE_ROWS);
            let selective = match (removed_by_filter(n), rows_out(n)) {
                (Some(removed), Some(kept)) => removed >= FILTER_WASTE * kept.max(1.0),
                _ => true,
            };
            if big && selective {
                out.push(Advice {
                    rule: "seq-scan-large",
                    message: format!("{} reads about {} rows of {} and filters them; an index on the filtered column may help.", n.op, fmt_rows(n.est_rows.unwrap_or(0.0)), n.relation.as_deref().unwrap_or("the table")),
                    node: id,
                });
            }
        }
        // 2. Estimates far from reality.
        if plan.analyzed
            && let Some(ratio) = n.misestimate()
            && ratio > MISESTIMATE
        {
            out.push(Advice {
                rule: "misestimate",
                message: format!("{} was estimated at {} rows and returned {} ({:.0}x off); the statistics may be stale.", n.op, fmt_rows(n.est_rows.unwrap_or(0.0)), fmt_rows(n.actual_rows.unwrap_or(0.0)), ratio),
                node: id,
            });
        }
        // MySQL and MariaDB sort what no index orders for them.
        // MariaDB names the sort by its key instead.
        let sorts = n.extra("using_filesort") == Some("true") || n.extra("sort_key").is_some();
        if sorts && largest_estimate(n).is_none_or(|r| r >= LARGE_TABLE_ROWS) {
            out.push(Advice {
                rule: "filesort",
                message: format!("{} sorts the rows because no index returns them in order; an index on the sort columns may help.", n.op),
                node: id,
            });
        }
        // 3. Spilling to disk.
        let spilled_sort = n
            .extra("Sort Space Type")
            .is_some_and(|t| t.eq_ignore_ascii_case("disk"))
            || n.extra("Sort Method")
                .is_some_and(|m| m.to_ascii_lowercase().contains("external"));
        let spilled_hash = n
            .extra("Hash Batches")
            .and_then(|b| b.parse::<f64>().ok())
            .is_some_and(|b| b > 1.0);
        let spilled_other = n.extra.iter().any(|(k, v)| {
            k.to_ascii_lowercase().contains("spill") && v != "0" && !v.is_empty() && v != "false"
        });
        if spilled_sort || spilled_hash || spilled_other {
            out.push(Advice { rule: "spill-to-disk", message: format!("{} spilled to disk; more memory (work_mem) or fewer rows would keep it in memory.", n.op), node: id });
        }
        // 4. A nested loop whose outer input is large.
        if op.contains("nested loop")
            && let Some(&outer) = kids[id].first()
        {
            let o = nodes[outer];
            let rows = if plan.analyzed {
                rows_out(o)
            } else {
                o.est_rows
            };
            if rows.is_some_and(|r| r >= LARGE_OUTER_ROWS) {
                out.push(Advice {
                    rule: "nested-loop-large-outer",
                    message: format!(
                        "The nested loop runs its inner side once per outer row, about {} times.",
                        fmt_rows(rows.unwrap_or(0.0))
                    ),
                    node: id,
                });
            }
        }
        // 5. Most rows read are thrown away.
        if let (Some(removed), Some(kept)) = (removed_by_filter(n), rows_out(n))
            && removed >= FILTER_MIN_REMOVED
            && removed >= FILTER_WASTE * kept.max(1.0)
            && !out
                .iter()
                .any(|a| a.node == id && a.rule == "seq-scan-large")
        {
            out.push(Advice {
                rule: "filter-discards-most",
                message: format!(
                    "The filter removed {} rows to return {}.",
                    fmt_rows(removed),
                    fmt_rows(kept)
                ),
                node: id,
            });
        }
    }
    out
}

fn fmt_rows(r: f64) -> String {
    let n = r.round() as i64;
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}
