//! Inspections about how a query is put together: unused names, redundant ordering, joins without
//! a condition, grouping.

use std::collections::{BTreeMap, BTreeSet};

use saveslot_model::{Body, ConstraintKind, ObjectId};
use saveslot_sql::ast::{
    AstNode, ColumnRef, DeleteStmt, FuncCall, TableRef, UpdateStmt, ident_text,
};
use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode};

use super::util::{child_nodes, clause, has_word, non_trivia_tokens, normalized, range};
use super::{Check, Finding, FixId, Inspection};
use crate::Severity;
use crate::scope::{ColumnOwner, RefKind, Resolved, SourceKind};

pub(super) struct UnusedCte;

impl Inspection for UnusedCte {
    fn id(&self) -> &'static str {
        "unused-cte"
    }
    fn title(&self) -> &'static str {
        "Unused WITH query"
    }
    fn description(&self) -> &'static str {
        "A WITH query that nothing reads is dead code. A WITH query that changes data (INSERT, UPDATE, DELETE) is not reported: it runs even when unused."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        let a = c.analysis;
        for scope in a.scopes() {
            for cte in &scope.ctes {
                if !crate::inspect::util::range(&c.node).contains(&cte.decl.start) {
                    continue;
                }
                let Some(node) = c
                    .node
                    .descendants()
                    .filter(|n| n.kind() == SyntaxKind::CTE)
                    .find(|n| {
                        range(n).contains(&cte.decl.start) && range(n).start <= cte.decl.start
                    })
                else {
                    continue;
                };
                let writes = node.descendants().any(|n| {
                    matches!(
                        n.kind(),
                        SyntaxKind::INSERT_STMT
                            | SyntaxKind::UPDATE_STMT
                            | SyntaxKind::DELETE_STMT
                            | SyntaxKind::MERGE_STMT
                    )
                });
                let body = range(&node);
                let used = a.references().iter().any(|r| {
                    r.kind == RefKind::Relation
                        && !(body.start <= r.range.start && r.range.end <= body.end)
                        && c.statement.range.start <= r.range.start
                        && r.range.end <= c.statement.range.end
                        && matches!(&r.resolved, Resolved::Cte { name } if name.eq_ignore_ascii_case(&cte.name))
                });
                if !used && !writes {
                    out.push(Finding::new(
                        self.id(),
                        cte.decl.clone(),
                        format!("The WITH query {} is never used.", cte.name),
                        Severity::Warning,
                    ));
                }
            }
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "WITH w AS (SELECT id FROM users) SELECT 1",
            "WITH w AS (SELECT id FROM users), x AS (SELECT * FROM w) SELECT * FROM users",
            "WITH a AS (SELECT 1), b AS (SELECT 2) SELECT * FROM a",
            "WITH w AS (SELECT id FROM users) SELECT id FROM orders",
            "WITH RECURSIVE r AS (SELECT 1 UNION ALL SELECT 1 FROM r) SELECT 1",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "WITH w AS (SELECT id FROM users) SELECT * FROM w",
            "WITH w AS (SELECT id FROM users), x AS (SELECT id FROM w) SELECT * FROM x",
            "WITH d AS (DELETE FROM users WHERE id = 1 RETURNING id) SELECT 1",
            "SELECT 1",
            "WITH w AS (SELECT id FROM users) SELECT * FROM w w2 JOIN w ON true",
        ]
    }
}

pub(super) struct UnusedAlias;

impl Inspection for UnusedAlias {
    fn id(&self) -> &'static str {
        "unused-alias"
    }
    fn title(&self) -> &'static str {
        "Unused table alias"
    }
    fn description(&self) -> &'static str {
        "A table alias that no column is qualified with only adds noise. Aliases that SQL requires (on a derived table or a function in FROM) are not reported."
    }
    fn default_severity(&self) -> Severity {
        Severity::WeakWarning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        let words: Vec<(String, std::ops::Range<usize>)> = non_trivia_tokens(&c.node)
            .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
            .map(|t| {
                (
                    ident_text(&t).to_lowercase(),
                    usize::from(t.text_range().start())..usize::from(t.text_range().end()),
                )
            })
            .collect();
        // The target of an UPDATE or DELETE carries its alias in the statement, not in a scope.
        for n in c.node.descendants() {
            let alias = match n.kind() {
                SyntaxKind::UPDATE_STMT => UpdateStmt::cast(n).and_then(|s| s.alias()),
                SyntaxKind::DELETE_STMT => DeleteStmt::cast(n).and_then(|s| s.alias()),
                _ => None,
            };
            let Some(token) = alias.and_then(|a| a.name()) else {
                continue;
            };
            let at = usize::from(token.text_range().start())..usize::from(token.text_range().end());
            let key = ident_text(&token).to_lowercase();
            if !words.iter().any(|(w, r)| *w == key && *r != at) {
                out.push(Finding::new(
                    self.id(),
                    at,
                    format!("The alias {} is never used.", token.text()),
                    Severity::WeakWarning,
                ));
            }
        }
        for (source, decl) in c.analysis.aliased_sources() {
            if !(c.statement.range.start <= decl.start && decl.end <= c.statement.range.end) {
                continue;
            }
            if matches!(
                source.kind,
                SourceKind::Derived | SourceKind::Function(_) | SourceKind::Unknown
            ) {
                continue;
            }
            let Some(name) = c.analysis.text().get(decl.clone()) else {
                continue;
            };
            let key = name.trim_matches('"').to_lowercase();
            if words.iter().any(|(w, r)| *w == key && *r != decl) {
                continue;
            }
            out.push(Finding::new(
                self.id(),
                decl,
                format!("The alias {name} is never used."),
                Severity::WeakWarning,
            ));
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT id FROM users u",
            "SELECT o.id FROM users u JOIN orders o ON true",
            "SELECT 1 FROM orders o WHERE total > 1",
            "UPDATE users u SET name = 'x' WHERE id = 1",
            "DELETE FROM users u WHERE id = 1",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT u.id FROM users u",
            "SELECT * FROM (SELECT 1 AS a) d",
            "SELECT u.id, o.id FROM users u JOIN orders o ON o.user_id = u.id",
            "SELECT id FROM users",
            "SELECT * FROM generate_series(1, 3) g",
        ]
    }
}

pub(super) struct OrderByInSubquery;

/// `ARRAY(SELECT …)` keeps the query's order in the array it builds.
fn is_array_constructor(subquery: &SyntaxNode) -> bool {
    has_word(subquery, "array")
        || subquery
            .parent()
            .is_some_and(|p| p.kind() == SyntaxKind::ARRAY_EXPR)
}

impl Inspection for OrderByInSubquery {
    fn id(&self) -> &'static str {
        "order-by-in-subquery"
    }
    fn title(&self) -> &'static str {
        "ORDER BY in a subquery without LIMIT"
    }
    fn description(&self) -> &'static str {
        "The order of a subquery or WITH query is not kept unless the query has LIMIT, OFFSET or FETCH, so the ORDER BY costs a sort for nothing. `DISTINCT ON` and `ARRAY(…)` need it and are not reported."
    }
    fn default_severity(&self) -> Severity {
        Severity::WeakWarning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        for select in c
            .node
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::SELECT_STMT)
        {
            let Some(parent) = select.parent() else {
                continue;
            };
            if !matches!(
                parent.kind(),
                SyntaxKind::CTE
                    | SyntaxKind::SUBQUERY_EXPR
                    | SyntaxKind::SUBQUERY_REF
                    | SyntaxKind::EXISTS_EXPR
            ) {
                continue;
            }
            if parent.kind() == SyntaxKind::SUBQUERY_EXPR && is_array_constructor(&parent) {
                continue;
            }
            let Some(order) = clause(&select, SyntaxKind::ORDER_BY_CLAUSE) else {
                continue;
            };
            if [
                SyntaxKind::LIMIT_CLAUSE,
                SyntaxKind::OFFSET_CLAUSE,
                SyntaxKind::FETCH_CLAUSE,
            ]
            .into_iter()
            .any(|k| clause(&select, k).is_some())
            {
                continue;
            }
            let text = select.text().to_string().to_ascii_lowercase();
            if text.contains("distinct on") || text.contains("limit") || text.contains("fetch ") {
                continue;
            }
            out.push(Finding::new(
                self.id(),
                range(&order),
                "This ORDER BY has no effect: the order of a subquery is not kept without LIMIT.",
                Severity::WeakWarning,
            ));
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM (SELECT id FROM users ORDER BY id) t",
            "WITH w AS (SELECT id FROM users ORDER BY id) SELECT * FROM w",
            "SELECT * FROM orders WHERE user_id IN (SELECT id FROM users ORDER BY name)",
            "SELECT EXISTS (SELECT 1 FROM users ORDER BY id)",
            "SELECT * FROM (SELECT id, email FROM users ORDER BY email DESC) t WHERE id > 1",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT id FROM users ORDER BY id",
            "SELECT * FROM (SELECT id FROM users ORDER BY id LIMIT 5) t",
            "SELECT ARRAY(SELECT id FROM users ORDER BY id)",
            "SELECT * FROM (SELECT DISTINCT ON (user_id) user_id, id FROM orders ORDER BY user_id, id) t",
            "WITH w AS (SELECT id FROM users ORDER BY id OFFSET 1) SELECT * FROM w",
            "SELECT (SELECT id FROM users ORDER BY id LIMIT 1)",
        ]
    }
}

pub(super) struct ImplicitCrossJoin;

/// The names a `FROM` item answers to: the alias of each table inside it, or the table's name.
fn item_names(item: &SyntaxNode) -> Option<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    let refs: Vec<SyntaxNode> = std::iter::once(item.clone())
        .chain(item.descendants())
        .filter(|n| n.kind() == SyntaxKind::TABLE_REF)
        .collect();
    if refs.is_empty()
        || item.descendants().any(|n| {
            matches!(
                n.kind(),
                SyntaxKind::SUBQUERY_REF | SyntaxKind::FUNC_TABLE_REF | SyntaxKind::PAREN_TABLE_REF
            )
        })
    {
        return None;
    }
    for r in refs {
        let t = TableRef::cast(r)?;
        let alias = t
            .alias()
            .and_then(|a| a.name())
            .map(|n| ident_text(&n).to_lowercase());
        let last = t.name_parts().last().map(|n| ident_text(n).to_lowercase());
        names.insert(alias.or(last)?);
    }
    Some(names)
}

fn conjuncts(expr: &SyntaxNode, out: &mut Vec<SyntaxNode>) {
    if expr.kind() == SyntaxKind::BIN_EXPR
        && crate::classify::operator_of(expr).is_some_and(|o| o.eq_ignore_ascii_case("and"))
    {
        for c in expr.children() {
            conjuncts(&c, out);
        }
    } else if expr.kind() == SyntaxKind::PAREN_EXPR {
        match expr.children().next() {
            Some(inner) => conjuncts(&inner, out),
            None => out.push(expr.clone()),
        }
    } else {
        out.push(expr.clone());
    }
}

impl Inspection for ImplicitCrossJoin {
    fn id(&self) -> &'static str {
        "implicit-cross-join"
    }
    fn title(&self) -> &'static str {
        "Tables joined without a condition"
    }
    fn description(&self) -> &'static str {
        "Tables listed with commas in FROM and not tied together by a condition in WHERE produce every combination of their rows."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        for core in c
            .node
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::SELECT_CORE)
        {
            let Some(from) = core
                .children()
                .find(|n| n.kind() == SyntaxKind::FROM_CLAUSE)
            else {
                continue;
            };
            let items: Vec<SyntaxNode> = from
                .children()
                .filter(|n| matches!(n.kind(), SyntaxKind::TABLE_REF | SyntaxKind::JOIN_CLAUSE))
                .collect();
            if items.len() < 2 || items.len() != from.children().count() {
                continue;
            }
            let Some(names) = items.iter().map(item_names).collect::<Option<Vec<_>>>() else {
                continue;
            };
            // Union-find over the items, joined by every WHERE conjunct that names two of them.
            let mut group: Vec<usize> = (0..items.len()).collect();
            fn root(g: &[usize], mut i: usize) -> usize {
                while g[i] != i {
                    i = g[i];
                }
                i
            }
            let mut unknown = false;
            let mut conds = Vec::new();
            if let Some(w) = core
                .children()
                .find(|n| n.kind() == SyntaxKind::WHERE_CLAUSE)
                && let Some(e) = w.children().next()
            {
                conjuncts(&e, &mut conds);
            }
            for cond in &conds {
                let mut touched = BTreeSet::new();
                for r in cond
                    .descendants()
                    .filter(|n| n.kind() == SyntaxKind::COLUMN_REF)
                {
                    let Some(col) = ColumnRef::cast(r) else {
                        continue;
                    };
                    let qualifier = col.qualifier();
                    match qualifier.last() {
                        Some(q) => {
                            let q = ident_text(q).to_lowercase();
                            if let Some(i) = names.iter().position(|n| n.contains(&q)) {
                                touched.insert(i);
                            }
                        }
                        // An unqualified column could belong to any item: it may be the link.
                        None => unknown = true,
                    }
                }
                // A subquery or a function on the other side may relate the tables in ways the
                // names do not show.
                if cond
                    .descendants()
                    .any(|n| n.kind() == SyntaxKind::SELECT_STMT)
                {
                    unknown = true;
                }
                let mut it = touched.into_iter();
                if let Some(first) = it.next() {
                    for other in it {
                        let (a, b) = (root(&group, first), root(&group, other));
                        group[a] = b;
                    }
                }
            }
            if unknown {
                continue;
            }
            let first = root(&group, 0);
            if let Some(stray) = (1..items.len()).find(|&i| root(&group, i) != first) {
                let shown = names[stray].iter().next().cloned().unwrap_or_default();
                out.push(Finding::new(
                    self.id(),
                    range(&items[stray]),
                    format!("{shown} is not joined to the other tables: every row of it is paired with every other row."),
                    Severity::Warning,
                ));
            }
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users, orders",
            "SELECT * FROM users u, orders o WHERE u.id = 1",
            "SELECT * FROM users u, orders o, order_items i WHERE u.id = o.user_id",
            "SELECT u.id FROM users u, orders o WHERE u.id = 1 AND o.id = 2",
            "SELECT * FROM users u, orders o, order_items i WHERE o.id = i.order_id",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users u, orders o WHERE u.id = o.user_id",
            "SELECT * FROM users u JOIN orders o ON o.user_id = u.id",
            "SELECT * FROM users",
            "SELECT * FROM users u, orders o, order_items i WHERE u.id = o.user_id AND o.id = i.order_id",
            "SELECT * FROM users u, generate_series(1, 3) g",
            "SELECT * FROM users, orders WHERE id = user_id",
        ]
    }
}

pub(super) struct GroupByMissing;

const AGGREGATES: &[&str] = &[
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "array_agg",
    "string_agg",
    "bool_and",
    "bool_or",
    "every",
    "json_agg",
    "jsonb_agg",
    "json_object_agg",
    "jsonb_object_agg",
    "bit_and",
    "bit_or",
    "stddev",
    "variance",
    "mode",
    "percentile_cont",
    "percentile_disc",
    "any_value",
    "xmlagg",
    "stddev_pop",
    "stddev_samp",
    "var_pop",
    "var_samp",
    "corr",
    "covar_pop",
    "covar_samp",
];

fn call_name(call: &SyntaxNode) -> Option<String> {
    let f = FuncCall::cast(call.clone())?;
    let name = f.name()?;
    name.parts().last().map(|t| ident_text(t).to_lowercase())
}

/// Column references of an expression that must be grouped: not inside an aggregate, a window
/// function or a nested query.
fn ungrouped_refs(expr: &SyntaxNode) -> Vec<SyntaxNode> {
    let mut out = Vec::new();
    let mut stack = vec![expr.clone()];
    while let Some(n) = stack.pop() {
        match n.kind() {
            SyntaxKind::SELECT_STMT => continue,
            SyntaxKind::FUNC_CALL => {
                let windowed = n.children().any(|c| c.kind() == SyntaxKind::OVER_CLAUSE);
                let aggregate =
                    call_name(&n).is_some_and(|name| AGGREGATES.contains(&name.as_str()));
                if windowed || aggregate {
                    continue;
                }
            }
            SyntaxKind::COLUMN_REF => {
                out.push(n);
                continue;
            }
            _ => {}
        }
        stack.extend(n.children());
    }
    out.sort_by_key(|n| range(n).start);
    out
}

fn contains_aggregate(expr: &SyntaxNode) -> bool {
    let mut stack = vec![expr.clone()];
    while let Some(n) = stack.pop() {
        if n.kind() == SyntaxKind::SELECT_STMT {
            continue;
        }
        if n.kind() == SyntaxKind::FUNC_CALL
            && !n.children().any(|c| c.kind() == SyntaxKind::OVER_CLAUSE)
            && call_name(&n).is_some_and(|name| AGGREGATES.contains(&name.as_str()))
        {
            return true;
        }
        stack.extend(n.children());
    }
    false
}

/// Calls `found(text, range)` for each column of a select list that is neither grouped nor inside
/// an aggregate: the columns a server that enforces `GROUP BY` rejects. `single_source` skips
/// queries with a join, for the engines that deduce more than a primary key (MySQL).
pub(super) fn ungrouped_columns(
    c: &Check<'_>,
    single_source: bool,
    mut found: impl FnMut(&str, std::ops::Range<usize>),
) {
    for core in c
        .node
        .descendants()
        .filter(|n| n.kind() == SyntaxKind::SELECT_CORE)
    {
        let Some(select) = core
            .children()
            .find(|n| n.kind() == SyntaxKind::SELECT_CLAUSE)
        else {
            continue;
        };
        if single_source
            && core
                .children()
                .find(|n| n.kind() == SyntaxKind::FROM_CLAUSE)
                .is_some_and(|f| {
                    f.children().count() > 1
                        || f.descendants().any(|n| n.kind() == SyntaxKind::JOIN_CLAUSE)
                })
        {
            continue;
        }
        let items: Vec<SyntaxNode> = select
            .children()
            .filter(|n| n.kind() == SyntaxKind::SELECT_ITEM)
            .collect();
        let group = core
            .children()
            .find(|n| n.kind() == SyntaxKind::GROUP_BY_CLAUSE);
        if group.as_ref().is_some_and(|g| {
            g.descendants()
                .any(|n| n.kind() == SyntaxKind::GROUPING_SETS)
                || g.text().to_string().to_ascii_lowercase().contains("rollup")
                || g.text().to_string().to_ascii_lowercase().contains("cube")
        }) {
            continue;
        }
        let has_aggregate = items.iter().any(contains_aggregate)
            || core
                .children()
                .any(|n| n.kind() == SyntaxKind::HAVING_CLAUSE);
        if group.is_none() && !has_aggregate {
            continue;
        }
        let exprs: Vec<SyntaxNode> = group
            .as_ref()
            .map(|g| g.children().collect())
            .unwrap_or_default();
        // `GROUP BY 1` and `GROUP BY alias` group a whole select item.
        let mut grouped_items = BTreeSet::new();
        let mut group_texts = BTreeSet::new();
        let alias_of = |item: &SyntaxNode| {
            item.children()
                .find(|n| n.kind() == SyntaxKind::ALIAS)
                .and_then(|a| {
                    a.children_with_tokens()
                        .filter_map(|e| e.into_token())
                        .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
                        .last()
                })
                .map(|t| ident_text(&t).to_lowercase())
        };
        for e in &exprs {
            let text = normalized(e);
            if e.kind() == SyntaxKind::LITERAL
                && let Ok(n) = text.parse::<usize>()
            {
                grouped_items.insert(n.wrapping_sub(1));
                continue;
            }
            if let Some(i) = items
                .iter()
                .position(|it| alias_of(it).is_some_and(|a| a == text))
            {
                grouped_items.insert(i);
            }
            group_texts.insert(text);
        }
        // Columns of a table whose whole primary key is grouped.
        let mut grouped_columns: BTreeMap<ObjectId, BTreeSet<String>> = BTreeMap::new();
        let resolve = |col: &SyntaxNode| -> Option<(ObjectId, String)> {
            let r = c.analysis.reference_at(range(col).end)?;
            if r.range != range(col) {
                return None;
            }
            match &r.resolved {
                Resolved::Column {
                    owner: ColumnOwner::Object(id),
                    name,
                    ..
                } => Some((id.clone(), name.to_lowercase())),
                _ => None,
            }
        };
        for e in &exprs {
            for col in std::iter::once(e.clone())
                .chain(e.descendants())
                .filter(|n| n.kind() == SyntaxKind::COLUMN_REF)
            {
                if let Some((id, name)) = resolve(&col) {
                    grouped_columns.entry(id).or_default().insert(name);
                }
            }
        }
        let key_grouped = |id: &ObjectId| -> bool {
            let snap = c.analysis.snapshot();
            let Some(Body::Table(t)) = snap.index().get(snap.database(), id).map(|o| &o.body)
            else {
                return false;
            };
            let Some(pk) = t
                .constraints
                .iter()
                .find(|k| k.kind == ConstraintKind::PrimaryKey)
            else {
                return false;
            };
            let have = grouped_columns.get(id);
            !pk.columns.is_empty()
                && pk
                    .columns
                    .iter()
                    .all(|k| have.is_some_and(|h| h.contains(&k.to_lowercase())))
        };
        for (i, item) in items.iter().enumerate() {
            if grouped_items.contains(&i) {
                continue;
            }
            let Some(expr) = child_nodes(item)
                .into_iter()
                .find(|n| n.kind() != SyntaxKind::ALIAS)
            else {
                continue;
            };
            if group_texts.contains(&normalized(&expr)) {
                continue;
            }
            for col in ungrouped_refs(&expr) {
                // Inside a grouped expression such as `date_trunc('day', x)`.
                if col
                    .ancestors()
                    .take_while(|a| range(a) != range(item))
                    .any(|a| group_texts.contains(&normalized(&a)))
                {
                    continue;
                }
                let Some(cr) = ColumnRef::cast(col.clone()) else {
                    continue;
                };
                if cr.is_star() {
                    continue;
                }
                let Some((id, name)) = resolve(&col) else {
                    continue;
                };
                if grouped_columns.get(&id).is_some_and(|g| g.contains(&name)) || key_grouped(&id) {
                    continue;
                }
                found(&col.text().to_string(), range(&col));
            }
        }
    }
}

impl Inspection for GroupByMissing {
    fn id(&self) -> &'static str {
        "group-by-missing"
    }
    fn title(&self) -> &'static str {
        "Column missing from GROUP BY"
    }
    fn description(&self) -> &'static str {
        "A column in the select list that is neither grouped nor inside an aggregate makes the server reject the query. A table's columns count as grouped when its whole primary key is."
    }
    fn default_severity(&self) -> Severity {
        Severity::Error
    }
    fn applies_to(&self, dialect: Dialect) -> bool {
        // SQLite accepts bare columns next to aggregates; MySQL has `non-aggregated-column`.
        !matches!(dialect, Dialect::Sqlite | Dialect::MySql(_))
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        // MySQL sees through joins and equalities this check does not (functional dependence),
        // so there the question is `non-aggregated-column`, and only where it is not an error.
        if matches!(c.dialect(), Dialect::MySql(_)) {
            return;
        }
        ungrouped_columns(c, false, |text, at| {
            out.push(
                Finding::new(
                    self.id(),
                    at,
                    format!(
                        "{text} must appear in the GROUP BY clause or be used in an aggregate function."
                    ),
                    Severity::Error,
                )
                .fix(FixId::AddToGroupBy),
            );
        });
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT user_id, status, count(*) FROM orders GROUP BY user_id",
            "SELECT status, count(*) FROM orders",
            "SELECT o.user_id, o.status FROM orders o GROUP BY o.user_id",
            "SELECT email, count(*) FROM users GROUP BY name",
            "SELECT user_id, sum(total), placed_at FROM orders GROUP BY 1",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT user_id, count(*) FROM orders GROUP BY user_id",
            "SELECT count(*) FROM orders",
            "SELECT status, count(*) FROM orders GROUP BY 1",
            "SELECT u.id, u.email, count(*) FROM users u GROUP BY u.id",
            "SELECT date_trunc('day', placed_at), count(*) FROM orders GROUP BY date_trunc('day', placed_at)",
            "SELECT user_id AS u, count(*) FROM orders GROUP BY u",
            "SELECT * FROM orders",
        ]
    }
}
