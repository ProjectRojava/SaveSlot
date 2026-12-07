//! Typed accessors over the syntax tree, written by hand in the style of rust-analyzer. Each type
//! wraps a node of one kind; the accessors return `None` or empty for parts that are missing, which
//! is normal in half-typed text. To add a construct: add a kind to [`SyntaxKind`], a wrapper here,
//! and accessors for the children the analysis needs.

use crate::syntax_kind::SyntaxKind;
use crate::{SyntaxNode, SyntaxToken};

pub trait AstNode: Sized {
    fn cast(node: SyntaxNode) -> Option<Self>;
    fn syntax(&self) -> &SyntaxNode;
}

macro_rules! ast_node {
    ($(#[$doc:meta])* $name:ident, $kind:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name(SyntaxNode);

        impl AstNode for $name {
            fn cast(node: SyntaxNode) -> Option<Self> {
                (node.kind() == SyntaxKind::$kind).then_some(Self(node))
            }
            fn syntax(&self) -> &SyntaxNode {
                &self.0
            }
        }
    };
}

fn child<T: AstNode>(node: &SyntaxNode) -> Option<T> {
    node.children().find_map(T::cast)
}

fn children<T: AstNode>(node: &SyntaxNode) -> impl Iterator<Item = T> {
    node.children().filter_map(T::cast)
}

fn token(node: &SyntaxNode, kind: SyntaxKind) -> Option<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .find(|t| t.kind() == kind)
}

/// The value of an identifier token: quotes removed and doubled quotes collapsed for a quoted
/// identifier, the text unchanged otherwise. Case folding is the caller's, since it depends on the
/// dialect and on whether the name was quoted.
pub fn ident_text(token: &SyntaxToken) -> String {
    let text = token.text();
    match token.kind() {
        SyntaxKind::QUOTED_IDENT => {
            let inner = text.strip_prefix("U&").unwrap_or(text);
            let inner = inner.strip_prefix('"').unwrap_or(inner);
            let inner = inner.strip_suffix('"').unwrap_or(inner);
            inner.replace("\"\"", "\"")
        }
        _ => text.to_owned(),
    }
}

ast_node!(
    /// A complete query: the statement, a subquery, or a CTE body.
    SelectStmt,
    SELECT_STMT
);
ast_node!(WithClause, WITH_CLAUSE);
ast_node!(Cte, CTE);
ast_node!(
    /// One `SELECT … FROM … WHERE …` block.
    SelectCore,
    SELECT_CORE
);
ast_node!(SelectItem, SELECT_ITEM);
ast_node!(Alias, ALIAS);
ast_node!(FromClause, FROM_CLAUSE);
ast_node!(
    /// A named table or view in `FROM`.
    TableRef,
    TABLE_REF
);
ast_node!(SubqueryRef, SUBQUERY_REF);
ast_node!(FuncTableRef, FUNC_TABLE_REF);
ast_node!(JoinClause, JOIN_CLAUSE);
ast_node!(SetOp, SET_OP);
ast_node!(ColumnList, COLUMN_LIST);
ast_node!(
    /// A possibly qualified name: `a`, `t.a`, `s.t.a`, `t.*`.
    ColumnRef,
    COLUMN_REF
);
ast_node!(FuncCall, FUNC_CALL);
ast_node!(OrderByClause, ORDER_BY_CLAUSE);
ast_node!(WhereClause, WHERE_CLAUSE);

/// The body of a query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryBody {
    Select(SelectCore),
    SetOp(SetOp),
    Values(SyntaxNode),
    Table(SyntaxNode),
    Paren(SyntaxNode),
}

impl SelectStmt {
    pub fn with_clause(&self) -> Option<WithClause> {
        child(&self.0)
    }

    pub fn body(&self) -> Option<QueryBody> {
        self.0.children().find_map(|n| match n.kind() {
            SyntaxKind::SELECT_CORE => SelectCore::cast(n).map(QueryBody::Select),
            SyntaxKind::SET_OP => SetOp::cast(n).map(QueryBody::SetOp),
            SyntaxKind::VALUES_CLAUSE => Some(QueryBody::Values(n)),
            SyntaxKind::TABLE_CLAUSE => Some(QueryBody::Table(n)),
            SyntaxKind::PAREN_QUERY => Some(QueryBody::Paren(n)),
            _ => None,
        })
    }

    pub fn order_by(&self) -> Option<OrderByClause> {
        child(&self.0)
    }
}

impl WithClause {
    pub fn ctes(&self) -> impl Iterator<Item = Cte> {
        children(&self.0)
    }

    pub fn is_recursive(&self) -> bool {
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .any(|t| t.kind() == SyntaxKind::WORD && t.text().eq_ignore_ascii_case("recursive"))
    }
}

impl Cte {
    /// The CTE's name token (a word or quoted identifier).
    pub fn name(&self) -> Option<SyntaxToken> {
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
    }

    /// The explicit column names, `cte(a, b) AS (…)`.
    pub fn columns(&self) -> Option<ColumnList> {
        child(&self.0)
    }

    pub fn query(&self) -> Option<SelectStmt> {
        child(&self.0)
    }
}

impl ColumnList {
    pub fn names(&self) -> impl Iterator<Item = SyntaxToken> {
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
    }
}

impl SelectCore {
    pub fn items(&self) -> impl Iterator<Item = SelectItem> {
        self.0
            .children()
            .find(|n| n.kind() == SyntaxKind::SELECT_CLAUSE)
            .into_iter()
            .flat_map(|c| children::<SelectItem>(&c).collect::<Vec<_>>())
    }

    pub fn from_clause(&self) -> Option<FromClause> {
        child(&self.0)
    }

    pub fn where_clause(&self) -> Option<WhereClause> {
        child(&self.0)
    }
}

impl SelectItem {
    pub fn expr(&self) -> Option<SyntaxNode> {
        self.0.children().find(|n| n.kind() != SyntaxKind::ALIAS)
    }

    pub fn alias(&self) -> Option<Alias> {
        child(&self.0)
    }
}

impl Alias {
    /// The alias name token (after `AS` if present).
    pub fn name(&self) -> Option<SyntaxToken> {
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
            .last()
    }

    pub fn columns(&self) -> Option<ColumnList> {
        // The column list follows the alias node, as its sibling.
        self.0.next_sibling().and_then(ColumnList::cast)
    }
}

impl FromClause {
    /// The comma-separated items; each is a table, subquery, function table or join.
    pub fn items(&self) -> impl Iterator<Item = SyntaxNode> {
        self.0.children().filter(|n| {
            matches!(
                n.kind(),
                SyntaxKind::TABLE_REF
                    | SyntaxKind::SUBQUERY_REF
                    | SyntaxKind::FUNC_TABLE_REF
                    | SyntaxKind::PAREN_TABLE_REF
                    | SyntaxKind::JOIN_CLAUSE
            )
        })
    }
}

impl TableRef {
    /// The name parts, `schema.table` → two tokens.
    pub fn name_parts(&self) -> Vec<SyntaxToken> {
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .take_while(|t| t.text() != "*")
            .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
            .filter(|t| !t.text().eq_ignore_ascii_case("only"))
            .collect()
    }

    pub fn alias(&self) -> Option<Alias> {
        child(&self.0)
    }
}

impl JoinClause {
    /// The two sides in source order. The left side is itself a join in a chain.
    pub fn sides(&self) -> (Option<SyntaxNode>, Option<SyntaxNode>) {
        let mut sides = self.0.children().filter(|n| {
            matches!(
                n.kind(),
                SyntaxKind::TABLE_REF
                    | SyntaxKind::SUBQUERY_REF
                    | SyntaxKind::FUNC_TABLE_REF
                    | SyntaxKind::PAREN_TABLE_REF
                    | SyntaxKind::JOIN_CLAUSE
            )
        });
        (sides.next(), sides.next())
    }

    /// The `ON` condition expression.
    pub fn on_expr(&self) -> Option<SyntaxNode> {
        self.0
            .children()
            .find(|n| n.kind() == SyntaxKind::JOIN_ON)
            .and_then(|on| on.children().next())
    }

    /// The `USING (…)` columns.
    pub fn using_columns(&self) -> Option<ColumnList> {
        self.0
            .children()
            .find(|n| n.kind() == SyntaxKind::JOIN_USING)
            .and_then(|u| child(&u))
    }
}

impl ColumnRef {
    /// The name parts in order (`s.t.c` → `s`, `t`, `c`); a trailing `*` is not a part.
    pub fn parts(&self) -> Vec<SyntaxToken> {
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
            .collect()
    }

    /// `t.*` and `*` selectors.
    pub fn is_star(&self) -> bool {
        token(&self.0, SyntaxKind::OPERATOR).is_some_and(|t| t.text() == "*")
    }

    /// The last part: the column (or table, for `t.*`).
    pub fn name(&self) -> Option<SyntaxToken> {
        self.parts().pop()
    }

    /// Everything before the last part.
    pub fn qualifier(&self) -> Vec<SyntaxToken> {
        let mut parts = self.parts();
        parts.pop();
        parts
    }

    /// Is the last token a `.` with no name after it (text being typed)?
    pub fn ends_with_dot(&self) -> bool {
        self.0
            .last_token()
            .is_some_and(|t| t.kind() == SyntaxKind::PUNCT && t.text() == ".")
    }
}

impl FuncCall {
    pub fn name(&self) -> Option<ColumnRef> {
        child(&self.0)
    }

    /// The argument expressions (named arguments yield their value).
    pub fn args(&self) -> Vec<SyntaxNode> {
        self.0
            .children()
            .find(|n| n.kind() == SyntaxKind::ARG_LIST)
            .map(|list| {
                list.children()
                    .filter(|n| n.kind() == SyntaxKind::ARG)
                    .filter_map(|a| a.children().next())
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Dialect, parse};

    fn stmt(sql: &str) -> SelectStmt {
        let p = parse(sql, Dialect::Postgres);
        assert!(p.errors().is_empty(), "{:?}", p.errors());
        p.syntax()
            .children()
            .find_map(SelectStmt::cast)
            .expect("a query")
    }

    fn core(s: &SelectStmt) -> SelectCore {
        match s.body() {
            Some(QueryBody::Select(c)) => c,
            other => panic!("not a select block: {other:?}"),
        }
    }

    #[test]
    fn select_items_aliases_and_tables() {
        let s = stmt("select a, t.b as \"B\", count(*) n from public.users u where a = 1");
        let c = core(&s);
        let items: Vec<_> = c.items().collect();
        assert_eq!(items.len(), 3);
        let b = ColumnRef::cast(items[1].expr().unwrap()).unwrap();
        assert_eq!(b.qualifier().len(), 1);
        assert_eq!(ident_text(&b.name().unwrap()), "b");
        assert_eq!(ident_text(&items[1].alias().unwrap().name().unwrap()), "B");
        let f = FuncCall::cast(items[2].expr().unwrap()).unwrap();
        assert_eq!(f.name().unwrap().name().unwrap().text(), "count");
        assert_eq!(f.args().len(), 1);
        assert_eq!(items[2].alias().unwrap().name().unwrap().text(), "n");
        let table = c
            .from_clause()
            .unwrap()
            .items()
            .find_map(TableRef::cast)
            .unwrap();
        let parts: Vec<_> = table.name_parts().iter().map(ident_text).collect();
        assert_eq!(parts, ["public", "users"]);
        assert_eq!(table.alias().unwrap().name().unwrap().text(), "u");
        assert!(c.where_clause().is_some());
    }

    #[test]
    fn joins_expose_both_sides_and_the_condition() {
        let s = stmt("select 1 from a x join b y on x.id = y.id join c using (id, k)");
        let from = core(&s).from_clause().unwrap();
        let outer = from.items().find_map(JoinClause::cast).unwrap();
        let (left, right) = outer.sides();
        assert_eq!(left.unwrap().kind(), SyntaxKind::JOIN_CLAUSE);
        assert_eq!(right.unwrap().kind(), SyntaxKind::TABLE_REF);
        let names: Vec<_> = outer
            .using_columns()
            .unwrap()
            .names()
            .map(|t| t.text().to_owned())
            .collect();
        assert_eq!(names, ["id", "k"]);
        let inner = JoinClause::cast(outer.sides().0.unwrap()).unwrap();
        assert_eq!(inner.on_expr().unwrap().kind(), SyntaxKind::BIN_EXPR);
    }

    #[test]
    fn ctes_expose_name_columns_and_query() {
        let s = stmt("with recursive c(n, \"M\") as (select 1, 2) select * from c");
        let w = s.with_clause().unwrap();
        assert!(w.is_recursive());
        let cte = w.ctes().next().unwrap();
        assert_eq!(cte.name().unwrap().text(), "c");
        let cols: Vec<_> = cte
            .columns()
            .unwrap()
            .names()
            .map(|t| ident_text(&t))
            .collect();
        assert_eq!(cols, ["n", "M"]);
        assert!(matches!(
            cte.query().unwrap().body(),
            Some(QueryBody::Select(_))
        ));
    }

    #[test]
    fn a_dangling_dot_is_visible_to_completion() {
        let p = parse("select u. from users u", Dialect::Postgres);
        let r = p.syntax().descendants().find_map(ColumnRef::cast).unwrap();
        assert!(r.ends_with_dot());
        assert_eq!(r.qualifier().len(), 0);
        assert_eq!(r.name().unwrap().text(), "u");
    }

    #[test]
    fn set_operations_and_star() {
        let s = stmt("select t.* from t union select * from u");
        assert!(matches!(s.body(), Some(QueryBody::SetOp(_))));
        let p = parse("select t.* from t", Dialect::Postgres);
        let r = p.syntax().descendants().find_map(ColumnRef::cast).unwrap();
        assert!(r.is_star());
        assert_eq!(r.name().unwrap().text(), "t");
    }

    #[test]
    fn identifier_text_unquotes() {
        let p = parse("select \"we\"\"ird\"", Dialect::Postgres);
        let t = p
            .syntax()
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| t.kind() == SyntaxKind::QUOTED_IDENT)
            .unwrap();
        assert_eq!(ident_text(&t), "we\"ird");
    }
}
