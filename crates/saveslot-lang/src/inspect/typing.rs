//! Inspections that need types, nullability, indexes or the search path from the model.

use saveslot_model::Body;
use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode};

use super::util::{has_word, is_null_literal, is_string_literal, normalized, operands, range};
use super::{Check, Finding, FixId, Inspection};
use crate::Severity;
use crate::classify::operator_of;
use crate::scope::{ColumnOwner, RefKind, Resolved};
use crate::ty::Ty;

/// What can be compared with what: the server has an `=` between the members of one group, and
/// none across groups.
#[derive(PartialEq, Eq)]
enum Group {
    Number,
    Text,
    Bool,
    DateTime,
    Time,
    Interval,
    Uuid,
    Json,
    Bytes,
}

fn group(ty: &Ty) -> Option<Group> {
    Some(match ty {
        Ty::Int | Ty::Float | Ty::Numeric => Group::Number,
        Ty::Text => Group::Text,
        Ty::Bool => Group::Bool,
        Ty::Date | Ty::Timestamp | Ty::TimestampTz => Group::DateTime,
        Ty::Time => Group::Time,
        Ty::Interval => Group::Interval,
        Ty::Uuid => Group::Uuid,
        Ty::Json => Group::Json,
        Ty::Bytes => Group::Bytes,
        Ty::Unknown | Ty::Array(_) | Ty::Other(_) => return None,
    })
}

pub(crate) fn cast_name(ty: &Ty) -> Option<&'static str> {
    Some(match ty {
        Ty::Int => "bigint",
        Ty::Float => "double precision",
        Ty::Numeric => "numeric",
        Ty::Text => "text",
        Ty::Bool => "boolean",
        Ty::Date => "date",
        Ty::Time => "time",
        Ty::Timestamp => "timestamp",
        Ty::TimestampTz => "timestamptz",
        Ty::Interval => "interval",
        Ty::Uuid => "uuid",
        Ty::Json => "jsonb",
        Ty::Bytes => "bytea",
        Ty::Unknown | Ty::Array(_) | Ty::Other(_) => return None,
    })
}

pub(super) struct TypeMismatch;

pub(crate) const COMPARISONS: &[&str] = &["=", "<>", "!=", "<", ">", "<=", ">="];

/// The two sides of a comparison, when both have a type the server cannot compare.
pub(crate) fn mismatch(
    a: &crate::Analysis,
    n: &SyntaxNode,
) -> Option<(SyntaxNode, SyntaxNode, Ty, Ty)> {
    let op = operator_of(n)?;
    if !COMPARISONS.contains(&op.as_str()) {
        return None;
    }
    let (l, r) = operands(n)?;
    // A quoted literal has no type of its own until the other side gives it one.
    let untyped = |x: &SyntaxNode| {
        is_string_literal(x) || is_null_literal(x) || x.kind() == SyntaxKind::PARAM_REF
    };
    if untyped(&l) || untyped(&r) {
        return None;
    }
    // Only operands whose type is certain: a column, a number or boolean literal, or a cast. The
    // result type of a function or an operator is a guess the analysis makes for completion.
    let certain = |x: &SyntaxNode| {
        matches!(
            x.kind(),
            SyntaxKind::COLUMN_REF | SyntaxKind::LITERAL | SyntaxKind::TYPE_CAST
        )
    };
    if !(certain(&l) && certain(&r)) {
        return None;
    }
    let (tl, tr) = (a.type_of(range(&l)), a.type_of(range(&r)));
    match (group(&tl), group(&tr)) {
        (Some(a), Some(b)) if a != b => Some((l, r, tl, tr)),
        _ => None,
    }
}

impl Inspection for TypeMismatch {
    fn id(&self) -> &'static str {
        "type-mismatch"
    }
    fn title(&self) -> &'static str {
        "Comparison between types the server cannot compare"
    }
    fn description(&self) -> &'static str {
        "PostgreSQL and CockroachDB have no `=` between, for example, text and a number or uuid and text. The statement fails with `operator does not exist`. Cast one side. Quoted literals are not reported: they take the type of the other side."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn applies_to(&self, dialect: Dialect) -> bool {
        // PostgreSQL's strict types and `search_path`: MySQL converts, and has no path.
        matches!(dialect, Dialect::Postgres | Dialect::CockroachDb)
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        for n in c
            .node
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::BIN_EXPR)
        {
            if let Some((_, _, tl, tr)) = mismatch(c.analysis, &n) {
                let mut f = Finding::new(
                    self.id(),
                    range(&n),
                    format!(
                        "Comparing {} with {}: the server has no such operator. Cast one side.",
                        tl.name(),
                        tr.name()
                    ),
                    Severity::Warning,
                );
                if cast_name(&tl).is_some() {
                    f = f.fix(FixId::AddCast);
                }
                out.push(f);
            }
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users WHERE email = 1",
            "SELECT * FROM users WHERE id = email",
            "SELECT * FROM orders WHERE status = total",
            "SELECT * FROM users u JOIN orders o ON o.status = u.id",
            "SELECT * FROM orders WHERE placed_at = total",
            "SELECT * FROM users WHERE name <> id",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users WHERE email = 'a'",
            "SELECT * FROM users WHERE id = '1'",
            "SELECT * FROM orders WHERE total = 1",
            "SELECT * FROM users u JOIN orders o ON o.user_id = u.id",
            "SELECT * FROM users WHERE id::text = email",
            "SELECT * FROM users WHERE created_at > now()",
            "SELECT * FROM users WHERE email = name",
        ]
    }
}

pub(super) struct NotInNullable;

/// Is the column a reference resolved to nullable? `None` when the model cannot say.
fn nullable(c: &Check<'_>, col: &SyntaxNode) -> Option<(bool, String)> {
    let r = c.analysis.reference_at(range(col).end)?;
    if r.range != range(col) {
        return None;
    }
    let Resolved::Column {
        owner: ColumnOwner::Object(id),
        name,
        ..
    } = &r.resolved
    else {
        return None;
    };
    let snap = c.analysis.snapshot();
    let object = snap.index().get(snap.database(), id)?;
    let Body::Table(t) = &object.body else {
        return None;
    };
    let column = t
        .columns
        .iter()
        .find(|k| k.name.eq_ignore_ascii_case(name))?;
    Some((t.takes_null(column), object.meta.name.clone()))
}

/// The one column a `NOT IN` subquery selects, when it is that simple.
pub(crate) fn subquery_column(select: &SyntaxNode) -> Option<SyntaxNode> {
    let core = select
        .children()
        .find(|n| n.kind() == SyntaxKind::SELECT_CORE)?;
    let clause = core
        .children()
        .find(|n| n.kind() == SyntaxKind::SELECT_CLAUSE)?;
    let mut items = clause
        .children()
        .filter(|n| n.kind() == SyntaxKind::SELECT_ITEM);
    let item = items.next()?;
    if items.next().is_some() {
        return None;
    }
    item.children().find(|n| n.kind() == SyntaxKind::COLUMN_REF)
}

pub(crate) fn not_in_parts(n: &SyntaxNode) -> Option<(SyntaxNode, SyntaxNode)> {
    if n.kind() != SyntaxKind::IN_EXPR || !has_word(n, "not") {
        return None;
    }
    let mut it = n.children();
    let lhs = it.next()?;
    let sub = it.next()?;
    if sub.kind() != SyntaxKind::SUBQUERY_EXPR {
        return None;
    }
    let select = sub
        .children()
        .find(|c| c.kind() == SyntaxKind::SELECT_STMT)?;
    Some((lhs, select))
}

impl Inspection for NotInNullable {
    fn id(&self) -> &'static str {
        "not-in-nullable"
    }
    fn title(&self) -> &'static str {
        "NOT IN over a column that can be NULL"
    }
    fn description(&self) -> &'static str {
        "`x NOT IN (subquery)` is never true for any row when the subquery returns a NULL, which is a common cause of queries that silently return nothing. Use NOT EXISTS, or exclude the NULLs."
    }
    fn default_severity(&self) -> Severity {
        Severity::Warning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        for n in c.node.descendants() {
            let Some((_, select)) = not_in_parts(&n) else {
                continue;
            };
            let Some(col) = subquery_column(&select) else {
                continue;
            };
            let Some((true, table)) = nullable(c, &col) else {
                continue;
            };
            let col_name = normalized(&col);
            let excluded = select
                .descendants()
                .filter(|e| e.kind() == SyntaxKind::IS_EXPR)
                .any(|e| normalized(&e) == format!("{col_name}isnotnull"));
            if excluded {
                continue;
            }
            out.push(
                Finding::new(
                    self.id(),
                    range(&n),
                    format!("NOT IN returns no rows if {table}.{col_name} is ever NULL. Use NOT EXISTS or exclude the NULLs."),
                    Severity::Warning,
                )
                .fix(FixId::NotInToNotExists),
            );
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users WHERE id NOT IN (SELECT user_id FROM orders)",
            "SELECT * FROM users u WHERE u.id NOT IN (SELECT o.user_id FROM orders o)",
            "SELECT * FROM users WHERE email NOT IN (SELECT name FROM users)",
            "DELETE FROM users WHERE id NOT IN (SELECT user_id FROM orders WHERE total > 0)",
            "SELECT * FROM orders WHERE id NOT IN (SELECT order_id FROM order_items)",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM orders WHERE user_id NOT IN (SELECT id FROM users)",
            "SELECT * FROM users WHERE id NOT IN (SELECT user_id FROM orders WHERE user_id IS NOT NULL)",
            "SELECT * FROM users WHERE id IN (SELECT user_id FROM orders)",
            "SELECT * FROM users WHERE id NOT IN (1, 2, 3)",
            "SELECT * FROM users WHERE NOT EXISTS (SELECT 1 FROM orders o WHERE o.user_id = users.id)",
            "SELECT * FROM orders WHERE id NOT IN (SELECT id FROM users)",
        ]
    }
}

pub(super) struct NonSargable;

impl Inspection for NonSargable {
    fn id(&self) -> &'static str {
        "non-sargable"
    }
    fn title(&self) -> &'static str {
        "Function on an indexed column in a condition"
    }
    fn description(&self) -> &'static str {
        "Applying a function or a cast to a column that starts an index stops the server from using that index for the condition. Compare the bare column, or create an index on the expression."
    }
    fn default_severity(&self) -> Severity {
        Severity::WeakWarning
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        let snap = c.analysis.snapshot();
        for n in c
            .node
            .descendants()
            .filter(|n| n.kind() == SyntaxKind::BIN_EXPR)
        {
            let Some(op) = operator_of(&n) else { continue };
            if !COMPARISONS.contains(&op.as_str()) {
                continue;
            }
            let in_condition = n
                .ancestors()
                .any(|a| matches!(a.kind(), SyntaxKind::WHERE_CLAUSE | SyntaxKind::JOIN_ON));
            if !in_condition {
                continue;
            }
            let Some((l, r)) = operands(&n) else { continue };
            for (wrapped, other) in [(&l, &r), (&r, &l)] {
                if !matches!(
                    wrapped.kind(),
                    SyntaxKind::FUNC_CALL | SyntaxKind::TYPE_CAST
                ) {
                    continue;
                }
                // The name of a call is a COLUMN_REF too; the arguments are what matters.
                let cols: Vec<SyntaxNode> = wrapped
                    .descendants()
                    .filter(|d| {
                        d.kind() == SyntaxKind::COLUMN_REF
                            && d.parent()
                                .is_some_and(|p| p.kind() != SyntaxKind::FUNC_CALL)
                    })
                    .collect();
                // Exactly one column, and the function is not a call that merely names a column.
                let [col] = cols.as_slice() else { continue };
                if wrapped
                    .descendants()
                    .any(|d| d.kind() == SyntaxKind::SELECT_STMT)
                {
                    continue;
                }
                if other.descendants().any(|d| {
                    d.kind() == SyntaxKind::COLUMN_REF && normalized(&d) == normalized(col)
                }) {
                    continue;
                }
                let Some(r) = c
                    .analysis
                    .reference_at(range(col).end)
                    .filter(|r| r.range == range(col))
                else {
                    continue;
                };
                let Resolved::Column {
                    owner: ColumnOwner::Object(id),
                    name,
                    ty,
                } = &r.resolved
                else {
                    continue;
                };
                if wrapped.kind() == SyntaxKind::TYPE_CAST {
                    let target = c.analysis.type_of(range(wrapped));
                    if group(&target) == group(ty) {
                        continue;
                    }
                }
                let Some(object) = snap.index().get(snap.database(), id) else {
                    continue;
                };
                let Body::Table(t) = &object.body else {
                    continue;
                };
                let key_name = |expr: &str| expr.trim().trim_matches('"').to_lowercase();
                let leads = t.indexes.iter().any(|i| {
                    i.keys
                        .first()
                        .is_some_and(|k| key_name(&k.expr) == name.to_lowercase())
                });
                let text = normalized(wrapped);
                let on_expression = t.indexes.iter().any(|i| {
                    i.keys.iter().any(|k| {
                        let key = k
                            .expr
                            .to_lowercase()
                            .replace([' ', '"'], "")
                            .replace("::text", "");
                        key.replace(['(', ')'], "") == text.replace(['(', ')'], "")
                    })
                });
                if leads && !on_expression {
                    out.push(Finding::new(
                        self.id(),
                        range(wrapped),
                        format!(
                            "{} cannot use the index on {}({name}). Compare the bare column, or index the expression.",
                            wrapped.text(),
                            object.meta.name
                        ),
                        Severity::WeakWarning,
                    ));
                }
            }
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users WHERE lower(email) = 'a'",
            "SELECT * FROM users u WHERE upper(u.email) = 'A'",
            "SELECT * FROM orders WHERE date_trunc('day', placed_at) = now()",
            "SELECT * FROM orders WHERE user_id::text = '5'",
            "DELETE FROM users WHERE upper(email) = 'A'",
            "SELECT * FROM users u JOIN orders o ON lower(u.email) = o.status AND o.id = 1",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM users WHERE email = lower('A')",
            "SELECT * FROM orders WHERE lower(status) = 'paid'",
            "SELECT * FROM users WHERE lower(name) = 'a'",
            "SELECT * FROM users WHERE id::bigint = 5",
            "SELECT lower(email) FROM users",
            "SELECT * FROM users WHERE coalesce(email, name) = 'a'",
        ]
    }
}

pub(super) struct SearchPathShadowing;

impl Inspection for SearchPathShadowing {
    fn id(&self) -> &'static str {
        "search-path-shadowing"
    }
    fn title(&self) -> &'static str {
        "Name found in a later schema of the search path"
    }
    fn description(&self) -> &'static str {
        "An unqualified table that is found in the second or a later schema of the search path would silently change meaning if a table of the same name were created in an earlier schema. Off by default: it is noisy in databases that use several schemas on purpose."
    }
    fn default_severity(&self) -> Severity {
        Severity::WeakWarning
    }
    fn default_enabled(&self) -> bool {
        false
    }
    fn applies_to(&self, dialect: Dialect) -> bool {
        // PostgreSQL's strict types and `search_path`: MySQL converts, and has no path.
        matches!(dialect, Dialect::Postgres | Dialect::CockroachDb)
    }
    fn check(&self, c: &Check<'_>, out: &mut Vec<Finding>) {
        let snap = c.analysis.snapshot();
        let path: Vec<String> = if c.statement.search_path.is_empty() {
            vec!["public".into()]
        } else {
            c.statement.search_path.clone()
        };
        // The schemas of the path the model knows, in order: the first is where a new table lands.
        let known: Vec<&String> = path
            .iter()
            .filter(|p| {
                snap.database()
                    .schemas
                    .iter()
                    .any(|s| s.name.eq_ignore_ascii_case(p))
            })
            .collect();
        let Some(first) = known.first() else { return };
        for r in c.analysis.references() {
            if r.kind != RefKind::Relation
                || r.range.start < c.statement.range.start
                || r.range.end > c.statement.range.end
            {
                continue;
            }
            let Resolved::Object(id) = &r.resolved else {
                continue;
            };
            let written = c.analysis.text().get(r.range.clone()).unwrap_or("");
            if written.contains('.') {
                continue;
            }
            let Some((schema, object)) = snap.index().locate(snap.database(), id) else {
                continue;
            };
            if !schema.eq_ignore_ascii_case(first)
                && known.iter().any(|k| k.eq_ignore_ascii_case(schema))
            {
                out.push(Finding::new(
                    self.id(),
                    r.range.clone(),
                    format!(
                        "{} is found in schema {schema}, not in {first}, the first schema of the search path. Qualify it.",
                        object.meta.name
                    ),
                    Severity::WeakWarning,
                ));
            }
        }
    }
    fn positives(&self) -> &'static [&'static str] {
        &[
            "SET search_path TO public, audit; SELECT * FROM log",
            "SET search_path TO public, audit; SELECT id FROM log WHERE id = 1",
            "SET search_path TO public, audit; DELETE FROM log WHERE id = 1",
            "SET search_path TO public, audit; SELECT * FROM log l JOIN users u ON u.id = l.id",
            "SET search_path TO public, audit; INSERT INTO log (id) VALUES (1)",
        ]
    }
    fn negatives(&self) -> &'static [&'static str] {
        &[
            "SELECT * FROM audit.log",
            "SELECT * FROM users",
            "SET search_path TO public, audit; SELECT * FROM public.users",
            "SELECT 1",
            "SET search_path TO audit, public; SELECT * FROM log",
            "SET search_path TO public, audit; SELECT * FROM orders o JOIN order_items i ON i.order_id = o.id",
        ]
    }
}
