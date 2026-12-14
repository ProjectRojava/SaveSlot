//! Matching the nodes of two plans (15l compare): by structure and relation.

use super::{Plan, PlanNode};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Matching {
    /// `(id in a, id in b)`.
    pub pairs: Vec<(usize, usize)>,
    pub removed: Vec<usize>,
    pub added: Vec<usize>,
}

/// What a node does, apart from how: every way of reading a table is a `scan`, every join a
/// `join`, so adding an index still matches the node it replaced.
fn family(n: &PlanNode) -> String {
    let op = n.op.to_ascii_lowercase();
    if op.contains("scan") || op == "search" {
        "scan".into()
    } else if op.contains("join") || op.contains("nested loop") {
        "join".into()
    } else {
        op
    }
}

fn compatible(a: &PlanNode, b: &PlanNode) -> bool {
    family(a) == family(b)
        && (a.relation.is_none() || b.relation.is_none() || a.relation == b.relation)
}

/// Matches `a` with `b`: first by tree position, then the rest by (family, relation).
pub fn match_plans(a: &Plan, b: &Plan) -> Matching {
    let (na, nb) = (a.nodes(), b.nodes());
    let (ka, kb) = (a.child_ids(), b.child_ids());
    let mut used_a = vec![false; na.len()];
    let mut used_b = vec![false; nb.len()];
    let mut pairs = Vec::new();
    if !na.is_empty() && !nb.is_empty() && compatible(na[0], nb[0]) {
        let mut stack = vec![(0usize, 0usize)];
        while let Some((i, j)) = stack.pop() {
            used_a[i] = true;
            used_b[j] = true;
            pairs.push((i, j));
            for &ci in &ka[i] {
                if let Some(&cj) = kb[j]
                    .iter()
                    .find(|&&cj| !used_b[cj] && compatible(na[ci], nb[cj]))
                {
                    used_b[cj] = true;
                    stack.push((ci, cj));
                }
            }
        }
    }
    // The rest, one to one by key, in order.
    for i in 0..na.len() {
        if used_a[i] {
            continue;
        }
        if let Some(j) = (0..nb.len()).find(|&j| {
            !used_b[j]
                && compatible(na[i], nb[j])
                && na[i].relation.is_some()
                && na[i].relation == nb[j].relation
        }) {
            used_a[i] = true;
            used_b[j] = true;
            pairs.push((i, j));
        }
    }
    pairs.sort_unstable();
    Matching {
        removed: (0..na.len()).filter(|&i| !used_a[i]).collect(),
        added: (0..nb.len()).filter(|&j| !used_b[j]).collect(),
        pairs,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeDelta {
    pub a: Option<usize>,
    pub b: Option<usize>,
    /// `b - a`, where both sides have the figure.
    pub rows: Option<f64>,
    pub self_ms: Option<f64>,
    pub total_ms: Option<f64>,
}

/// Matched, removed and added nodes with their deltas, in the order of `b` then the removed.
pub fn compare(a: &Plan, b: &Plan) -> Vec<NodeDelta> {
    let m = match_plans(a, b);
    let (na, nb) = (a.nodes(), b.nodes());
    let diff = |x: Option<f64>, y: Option<f64>| Some(y? - x?);
    let mut out: Vec<NodeDelta> = m
        .pairs
        .iter()
        .map(|&(i, j)| NodeDelta {
            a: Some(i),
            b: Some(j),
            rows: diff(
                na[i].actual_rows.or(na[i].est_rows),
                nb[j].actual_rows.or(nb[j].est_rows),
            ),
            self_ms: diff(na[i].self_ms(), nb[j].self_ms()),
            total_ms: diff(na[i].total_ms(), nb[j].total_ms()),
        })
        .collect();
    out.extend(m.added.iter().map(|&j| NodeDelta {
        a: None,
        b: Some(j),
        rows: None,
        self_ms: None,
        total_ms: None,
    }));
    out.extend(m.removed.iter().map(|&i| NodeDelta {
        a: Some(i),
        b: None,
        rows: None,
        self_ms: None,
        total_ms: None,
    }));
    out
}
