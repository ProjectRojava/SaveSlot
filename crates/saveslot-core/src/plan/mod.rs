//! Query plans (Phase 15j, ADR-075): one model for every engine, tolerant parsers, derived
//! values, advice, node matching and the decision how to run `EXPLAIN` safely.
//!
//! Everything here is pure. A parser never rejects what it does not know: unknown fields go to
//! [`PlanNode::extra`] and a plan that does not parse keeps its raw text.

mod advice;
mod layout;
mod matching;
mod mysql;
mod parse;
mod run;

pub use advice::{Advice, advise};
pub use layout::{Bar, Placed, flame, tree_layout};
pub use matching::{Matching, NodeDelta, compare, match_plans};
pub use mysql::{parse_mysql_json, parse_mysql_tree};
pub use parse::{parse_cockroach, parse_postgres, parse_rows, parse_sqlite};
pub use run::{
    ExplainOn, ExplainPlan, ExplainRefusal, distsql_request, distsql_url, explain_request,
    transactional_check_sql,
};

use crate::EngineKind;

/// Buffer counts of one node (PostgreSQL `BUFFERS`), in blocks.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Buffers {
    pub hit: f64,
    pub read: f64,
    pub written: f64,
    pub temp: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanNode {
    /// `Hash Join`, `scan`, `SEARCH`.
    pub op: String,
    pub relation: Option<String>,
    pub index: Option<String>,
    pub est_rows: Option<f64>,
    /// Rows per loop, as the engines report them.
    pub actual_rows: Option<f64>,
    pub loops: Option<f64>,
    pub est_cost: Option<f64>,
    /// Milliseconds per loop, including the children.
    pub actual_ms: Option<f64>,
    pub buffers: Option<Buffers>,
    pub children: Vec<PlanNode>,
    /// Everything else, in the order the server gave it.
    pub extra: Vec<(String, String)>,
}

impl PlanNode {
    pub fn extra(&self, key: &str) -> Option<&str> {
        self.extra
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    /// Time over all loops, milliseconds.
    pub fn total_ms(&self) -> Option<f64> {
        Some(self.actual_ms? * self.loops.unwrap_or(1.0))
    }

    /// Time spent in the node itself: its total minus its children's, never negative.
    pub fn self_ms(&self) -> Option<f64> {
        let total = self.total_ms()?;
        let kids: f64 = self.children.iter().filter_map(PlanNode::total_ms).sum();
        Some((total - kids).max(0.0))
    }

    /// Estimated against actual rows, as a factor of at least 1 (`None` without both).
    pub fn misestimate(&self) -> Option<f64> {
        let (e, a) = (self.est_rows?, self.actual_rows?);
        let (e, a) = (e.max(1.0), a.max(1.0));
        Some(e.max(a) / e.min(a))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub engine: EngineKind,
    pub analyzed: bool,
    pub planning_ms: Option<f64>,
    pub execution_ms: Option<f64>,
    pub root: Option<PlanNode>,
    /// The text the server returned, kept for the raw view and for plans that did not parse.
    pub raw: String,
    /// Facts about the whole plan (`distribution`, `vectorized`, notes).
    pub header: Vec<(String, String)>,
}

impl Plan {
    /// Nodes in pre-order; the index is the node's id everywhere (advice, matching, layout).
    pub fn nodes(&self) -> Vec<&PlanNode> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            collect(root, &mut out);
        }
        out
    }

    /// The pre-order ids of each node's children.
    pub fn child_ids(&self) -> Vec<Vec<usize>> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            ids(root, &mut out);
        }
        out
    }

    /// The share of the plan's total time a node's own time takes (`None` without timings).
    pub fn share(&self, id: usize) -> Option<f64> {
        let nodes = self.nodes();
        let total = self
            .execution_ms
            .or_else(|| nodes.first().and_then(|n| n.total_ms()))?;
        if total <= 0.0 {
            return None;
        }
        Some(nodes.get(id)?.self_ms()? / total)
    }
}

fn collect<'a>(n: &'a PlanNode, out: &mut Vec<&'a PlanNode>) {
    out.push(n);
    for c in &n.children {
        collect(c, out);
    }
}

fn ids(n: &PlanNode, out: &mut Vec<Vec<usize>>) -> usize {
    let me = out.len();
    out.push(Vec::new());
    let mut kids = Vec::new();
    for c in &n.children {
        kids.push(ids(c, out));
    }
    out[me] = kids;
    me
}

#[cfg(test)]
mod tests;
