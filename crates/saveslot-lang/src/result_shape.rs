//! The shape of a query for editable results (Phase 12j, ADR-044): whether its rows come one for
//! one from a single table. Only the outer query counts: subqueries in `WHERE` or the select list
//! do not change what a result row is.

use saveslot_core::result_edit::QueryShape;
use saveslot_sql::ast::Statement;
use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode};

use crate::classify::{StatementClass, classify};

/// The shape of the first statement of `sql`.
pub fn query_shape(sql: &str, dialect: Dialect) -> QueryShape {
    let parse = saveslot_sql::parse(sql, dialect);
    let Some(stmt) = parse.syntax().children().find_map(Statement::cast) else {
        return QueryShape::NotSelect;
    };
    if !matches!(stmt, Statement::Select(_)) || classify(&stmt, dialect).0 != StatementClass::Read {
        return QueryShape::NotSelect;
    }
    select_shape(stmt.syntax())
}

fn select_shape(select: &SyntaxNode) -> QueryShape {
    let mut core = None;
    for child in select.children() {
        match child.kind() {
            SyntaxKind::WITH_CLAUSE => return QueryShape::Derived,
            SyntaxKind::SET_OP => return QueryShape::SetOperation,
            SyntaxKind::SELECT_CORE => core = Some(child),
            _ => {}
        }
    }
    let Some(core) = core else {
        return QueryShape::Derived;
    };
    let distinct = core
        .children_with_tokens()
        .filter_map(|e| e.into_token())
        .any(|t| t.text().eq_ignore_ascii_case("distinct"));
    if distinct
        || core.children().any(|c| {
            matches!(
                c.kind(),
                SyntaxKind::GROUP_BY_CLAUSE | SyntaxKind::HAVING_CLAUSE
            )
        })
    {
        return QueryShape::Grouped;
    }
    let Some(from) = core
        .children()
        .find(|c| c.kind() == SyntaxKind::FROM_CLAUSE)
    else {
        return QueryShape::Derived;
    };
    let mut tables = 0;
    for item in from.children() {
        match item.kind() {
            SyntaxKind::TABLE_REF => tables += 1,
            SyntaxKind::JOIN_CLAUSE => return QueryShape::Join,
            _ => return QueryShape::Derived,
        }
    }
    match tables {
        0 => QueryShape::Derived,
        1 => QueryShape::SingleTable,
        _ => QueryShape::Join,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_of_queries() {
        let cases = [
            (
                "SELECT id, email FROM users WHERE id > 3",
                QueryShape::SingleTable,
            ),
            (
                "select u.id, lower(email) e from public.users as u where exists (select 1 from orders o where o.uid = u.id group by 1) order by 1 limit 5 for update",
                QueryShape::SingleTable,
            ),
            (
                "SELECT id FROM users WHERE id IN (SELECT 1 UNION SELECT 2)",
                QueryShape::SingleTable,
            ),
            (
                "SELECT * FROM users u JOIN orders o ON o.uid = u.id",
                QueryShape::Join,
            ),
            ("SELECT * FROM users, orders", QueryShape::Join),
            (
                "SELECT * FROM users u LEFT JOIN orders o USING (id)",
                QueryShape::Join,
            ),
            ("SELECT DISTINCT email FROM users", QueryShape::Grouped),
            (
                "SELECT email, count(*) FROM users GROUP BY email",
                QueryShape::Grouped,
            ),
            ("SELECT 1 FROM users HAVING true", QueryShape::Grouped),
            (
                "SELECT id FROM users UNION SELECT id FROM admins",
                QueryShape::SetOperation,
            ),
            ("SELECT * FROM (SELECT * FROM users) q", QueryShape::Derived),
            ("SELECT * FROM generate_series(1, 3)", QueryShape::Derived),
            (
                "WITH x AS (SELECT 1) SELECT * FROM users",
                QueryShape::Derived,
            ),
            ("SELECT 1", QueryShape::Derived),
            ("UPDATE users SET a = 1 WHERE id = 2", QueryShape::NotSelect),
            ("SELECT * INTO copy FROM users", QueryShape::NotSelect),
            ("SHOW search_path", QueryShape::NotSelect),
            ("", QueryShape::NotSelect),
        ];
        for (sql, want) in cases {
            assert_eq!(query_shape(sql, Dialect::Postgres), want, "{sql}");
        }
        assert_eq!(
            query_shape("SELECT rowid, * FROM t WHERE x = 1", Dialect::Sqlite),
            QueryShape::SingleTable
        );
        assert_eq!(
            query_shape("SELECT id FROM t WHERE id = 1", Dialect::CockroachDb),
            QueryShape::SingleTable
        );
    }
}
