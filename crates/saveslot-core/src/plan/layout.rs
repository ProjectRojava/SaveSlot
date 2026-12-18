//! Geometry of the plan views (15l): a top-down tree and a flame graph. Pure; the app paints.

use super::Plan;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub id: usize,
    /// Column of the node's centre, in units of one box width plus the gap.
    pub x: f64,
    /// Row.
    pub y: usize,
}

/// Leaves get consecutive columns; a parent sits over the middle of its children.
pub fn tree_layout(plan: &Plan) -> Vec<Placed> {
    let kids = plan.child_ids();
    let mut out = vec![
        Placed {
            id: 0,
            x: 0.0,
            y: 0
        };
        kids.len()
    ];
    let mut next = 0.0;
    fn go(id: usize, depth: usize, kids: &[Vec<usize>], out: &mut [Placed], next: &mut f64) {
        let x = if kids[id].is_empty() {
            let x = *next;
            *next += 1.0;
            x
        } else {
            for &c in &kids[id] {
                go(c, depth + 1, kids, out, next);
            }
            let first = out[kids[id][0]].x;
            let last = out[kids[id][kids[id].len() - 1]].x;
            (first + last) / 2.0
        };
        out[id] = Placed { id, x, y: depth };
    }
    if !kids.is_empty() {
        go(0, 0, &kids, &mut out, &mut next);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    pub id: usize,
    pub depth: usize,
    /// Start and end as fractions of the root's width.
    pub from: f64,
    pub to: f64,
    /// The node's own time as a fraction of the root.
    pub self_share: f64,
}

/// Width by total time (estimated cost when the plan was not run), children inside their parent
/// in plan order. A child never extends past its parent, whatever the timings say.
pub fn flame(plan: &Plan) -> Vec<Bar> {
    let nodes = plan.nodes();
    let kids = plan.child_ids();
    let weight = |i: usize| -> f64 {
        nodes[i]
            .total_ms()
            .or(nodes[i].est_cost)
            .unwrap_or(0.0)
            .max(0.0)
    };
    let mut out = Vec::new();
    if nodes.is_empty() {
        return out;
    }
    let total = weight(0);
    if total <= 0.0 {
        return out;
    }
    struct Ctx<'a> {
        kids: &'a [Vec<usize>],
        weight: &'a dyn Fn(usize) -> f64,
        own: &'a dyn Fn(usize) -> f64,
        total: f64,
    }
    fn go(c: &Ctx<'_>, id: usize, depth: usize, span: (f64, f64), out: &mut Vec<Bar>) {
        let (from, to) = span;
        out.push(Bar {
            id,
            depth,
            from,
            to,
            self_share: (c.own)(id) / c.total,
        });
        let w: Vec<f64> = c.kids[id].iter().map(|&k| (c.weight)(k)).collect();
        let sum: f64 = w.iter().sum();
        // Children that add up to more than the parent (parallel work) are scaled to fit.
        let scale = if sum > (c.weight)(id) && sum > 0.0 {
            (c.weight)(id) / sum
        } else {
            1.0
        };
        let mut at = from;
        for (&k, wk) in c.kids[id].iter().zip(w) {
            let end = (at + wk * scale / c.total).min(to);
            go(c, k, depth + 1, (at, end), out);
            at = end;
        }
    }
    let own = |i: usize| -> f64 { nodes[i].self_ms().unwrap_or(0.0) };
    let ctx = Ctx {
        kids: &kids,
        weight: &weight,
        own: &own,
        total,
    };
    go(&ctx, 0, 0, (0.0, 1.0), &mut out);
    out
}
