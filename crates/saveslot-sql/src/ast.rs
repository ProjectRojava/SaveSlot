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
            let (open, close) = match inner.chars().next() {
                Some('[') => ('[', ']'),
                Some(q) => (q, q),
                None => return String::new(),
            };
            let inner = inner.strip_prefix(open).unwrap_or(inner);
            let inner = inner.strip_suffix(close).unwrap_or(inner);
            if open == '[' {
                inner.to_owned()
            } else {
                inner.replace(&format!("{open}{open}"), &open.to_string())
            }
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

ast_node!(InsertStmt, INSERT_STMT);
ast_node!(UpdateStmt, UPDATE_STMT);
ast_node!(DeleteStmt, DELETE_STMT);
ast_node!(MergeStmt, MERGE_STMT);
ast_node!(CreateStmt, CREATE_STMT);
ast_node!(AlterStmt, ALTER_STMT);
ast_node!(DropStmt, DROP_STMT);
ast_node!(TruncateStmt, TRUNCATE_STMT);
ast_node!(CommentStmt, COMMENT_STMT);
ast_node!(GrantStmt, GRANT_STMT);
ast_node!(TxStmt, TX_STMT);
ast_node!(SetStmt, SET_STMT);
ast_node!(ShowStmt, SHOW_STMT);
ast_node!(PragmaStmt, PRAGMA_STMT);
ast_node!(AttachStmt, ATTACH_STMT);
ast_node!(BackupStmt, BACKUP_STMT);
ast_node!(RestoreStmt, RESTORE_STMT);
ast_node!(
    /// A relation or object a statement acts on: `[schema.]name`, optionally `t *` or `t@index`.
    TargetRef,
    TARGET_REF
);
ast_node!(ColumnDef, COLUMN_DEF);
ast_node!(SetItem, SET_ITEM);
ast_node!(OnConflictClause, ON_CONFLICT_CLAUSE);
ast_node!(ReturningClause, RETURNING_CLAUSE);

/// Any statement of a script, by kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Statement {
    Select(SelectStmt),
    Insert(InsertStmt),
    Update(UpdateStmt),
    Delete(DeleteStmt),
    Merge(MergeStmt),
    Create(CreateStmt),
    Alter(AlterStmt),
    Drop(DropStmt),
    Truncate(TruncateStmt),
    Comment(CommentStmt),
    Grant(GrantStmt),
    Tx(TxStmt),
    Set(SetStmt),
    Show(ShowStmt),
    Pragma(PragmaStmt),
    Attach(AttachStmt),
    Backup(BackupStmt),
    Restore(RestoreStmt),
    /// A psql meta-command line.
    Meta(SyntaxNode),
    /// A statement without a grammar.
    Opaque(SyntaxNode),
}

impl Statement {
    pub fn cast(node: SyntaxNode) -> Option<Self> {
        use SyntaxKind as K;
        Some(match node.kind() {
            K::SELECT_STMT => Self::Select(SelectStmt(node)),
            K::INSERT_STMT => Self::Insert(InsertStmt(node)),
            K::UPDATE_STMT => Self::Update(UpdateStmt(node)),
            K::DELETE_STMT => Self::Delete(DeleteStmt(node)),
            K::MERGE_STMT => Self::Merge(MergeStmt(node)),
            K::CREATE_STMT => Self::Create(CreateStmt(node)),
            K::ALTER_STMT => Self::Alter(AlterStmt(node)),
            K::DROP_STMT => Self::Drop(DropStmt(node)),
            K::TRUNCATE_STMT => Self::Truncate(TruncateStmt(node)),
            K::COMMENT_STMT => Self::Comment(CommentStmt(node)),
            K::GRANT_STMT => Self::Grant(GrantStmt(node)),
            K::TX_STMT => Self::Tx(TxStmt(node)),
            K::SET_STMT => Self::Set(SetStmt(node)),
            K::SHOW_STMT => Self::Show(ShowStmt(node)),
            K::PRAGMA_STMT => Self::Pragma(PragmaStmt(node)),
            K::ATTACH_STMT => Self::Attach(AttachStmt(node)),
            K::BACKUP_STMT => Self::Backup(BackupStmt(node)),
            K::RESTORE_STMT => Self::Restore(RestoreStmt(node)),
            K::META_STMT | K::DELIMITER_STMT => Self::Meta(node),
            K::OPAQUE_STMT => Self::Opaque(node),
            _ => return None,
        })
    }

    pub fn syntax(&self) -> &SyntaxNode {
        match self {
            Self::Select(n) => &n.0,
            Self::Insert(n) => &n.0,
            Self::Update(n) => &n.0,
            Self::Delete(n) => &n.0,
            Self::Merge(n) => &n.0,
            Self::Create(n) => &n.0,
            Self::Alter(n) => &n.0,
            Self::Drop(n) => &n.0,
            Self::Truncate(n) => &n.0,
            Self::Comment(n) => &n.0,
            Self::Grant(n) => &n.0,
            Self::Tx(n) => &n.0,
            Self::Set(n) => &n.0,
            Self::Show(n) => &n.0,
            Self::Pragma(n) => &n.0,
            Self::Attach(n) => &n.0,
            Self::Backup(n) => &n.0,
            Self::Restore(n) => &n.0,
            Self::Meta(n) | Self::Opaque(n) => n,
        }
    }

    /// The relations and objects the statement itself acts on (not the ones a query or a CTE
    /// inside it reads): the table of an `INSERT`, every name of a `DROP`, the table of a
    /// `CREATE INDEX` and the index itself. Empty for queries, transactions and session statements.
    pub fn targets(&self) -> Vec<TargetRef> {
        children(self.syntax()).collect()
    }
}

/// The object kind of a `CREATE`, `ALTER`, `DROP` or `COMMENT` (`table`, `view`, `index`, …):
/// the last word before the first target, ignoring `IF [NOT] EXISTS`, `CONCURRENTLY`, `ONLY`.
fn object_kind(node: &SyntaxNode) -> Option<String> {
    node.children_with_tokens()
        .take_while(|e| e.kind() != SyntaxKind::TARGET_REF)
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() == SyntaxKind::WORD)
        .map(|t| t.text().to_ascii_lowercase())
        .filter(|w| {
            !matches!(
                w.as_str(),
                "if" | "not" | "exists" | "concurrently" | "only"
            )
        })
        .last()
}

macro_rules! ddl_accessors {
    ($($name:ident),*) => {$(
        impl $name {
            pub fn object_kind(&self) -> Option<String> {
                object_kind(&self.0)
            }

            pub fn targets(&self) -> Vec<TargetRef> {
                children(&self.0).collect()
            }
        }
    )*};
}
ddl_accessors!(CreateStmt, AlterStmt, DropStmt, CommentStmt);

impl TargetRef {
    /// The name parts: `s.t` → two tokens.
    pub fn parts(&self) -> Vec<SyntaxToken> {
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .take_while(|t| t.text() != "@")
            .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
            .collect()
    }

    /// CockroachDB's `t@index`.
    pub fn index_hint(&self) -> Option<SyntaxToken> {
        let mut after_at = false;
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| {
                let found =
                    after_at && matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT);
                after_at |= t.text() == "@";
                found
            })
    }
}

impl InsertStmt {
    pub fn target(&self) -> Option<TargetRef> {
        child(&self.0)
    }

    pub fn alias(&self) -> Option<Alias> {
        child(&self.0)
    }

    /// The explicit column list.
    pub fn columns(&self) -> Option<ColumnList> {
        child(&self.0)
    }

    /// The `SELECT`, `VALUES` or `TABLE` that supplies the rows (none for `DEFAULT VALUES`).
    pub fn source(&self) -> Option<SelectStmt> {
        child(&self.0)
    }

    pub fn on_conflict(&self) -> Option<OnConflictClause> {
        child(&self.0)
    }

    pub fn returning(&self) -> Option<ReturningClause> {
        child(&self.0)
    }

    /// `UPSERT` (CockroachDB) or `REPLACE` (SQLite) instead of `INSERT`.
    pub fn is_upsert(&self) -> bool {
        self.0
            .first_token()
            .is_some_and(|t| !t.text().eq_ignore_ascii_case("insert"))
    }
}

impl OnConflictClause {
    /// The assignments of `DO UPDATE SET …`.
    pub fn set_items(&self) -> Vec<SetItem> {
        set_items(&self.0)
    }
}

fn set_items(node: &SyntaxNode) -> Vec<SetItem> {
    node.children()
        .find(|n| n.kind() == SyntaxKind::SET_CLAUSE)
        .map(|c| children(&c).collect())
        .unwrap_or_default()
}

impl SetItem {
    /// The assigned column, or the parenthesised column list.
    pub fn target(&self) -> Option<SyntaxNode> {
        self.0.children().next()
    }

    pub fn value(&self) -> Option<SyntaxNode> {
        self.0.children().nth(1)
    }
}

impl UpdateStmt {
    pub fn target(&self) -> Option<TargetRef> {
        child(&self.0)
    }

    pub fn alias(&self) -> Option<Alias> {
        child(&self.0)
    }

    pub fn set_items(&self) -> Vec<SetItem> {
        set_items(&self.0)
    }

    pub fn from_clause(&self) -> Option<FromClause> {
        child(&self.0)
    }

    pub fn where_clause(&self) -> Option<WhereClause> {
        child(&self.0)
    }

    pub fn returning(&self) -> Option<ReturningClause> {
        child(&self.0)
    }
}

impl DeleteStmt {
    pub fn target(&self) -> Option<TargetRef> {
        child(&self.0)
    }

    pub fn alias(&self) -> Option<Alias> {
        child(&self.0)
    }

    /// The tables of `USING`.
    pub fn using_tables(&self) -> Vec<SyntaxNode> {
        self.0
            .children()
            .find(|n| n.kind() == SyntaxKind::USING_CLAUSE)
            .map(|u| u.children().collect())
            .unwrap_or_default()
    }

    pub fn where_clause(&self) -> Option<WhereClause> {
        child(&self.0)
    }

    pub fn returning(&self) -> Option<ReturningClause> {
        child(&self.0)
    }
}

impl MergeStmt {
    pub fn target(&self) -> Option<TargetRef> {
        child(&self.0)
    }
}

impl WhereClause {
    /// The condition. `WHERE CURRENT OF c` has none.
    pub fn condition(&self) -> Option<SyntaxNode> {
        self.0.children().next()
    }
}

impl CreateStmt {
    /// The column definitions of `CREATE TABLE`.
    pub fn columns(&self) -> Vec<ColumnDef> {
        children(&self.0).collect()
    }

    /// The query of `CREATE VIEW … AS` and `CREATE TABLE … AS`.
    pub fn query(&self) -> Option<SelectStmt> {
        child(&self.0)
    }
}

impl ColumnDef {
    pub fn name(&self) -> Option<SyntaxToken> {
        self.0
            .children_with_tokens()
            .filter_map(|e| e.into_token())
            .find(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
    }

    /// The declared type as written, `None` where it is omitted (SQLite).
    pub fn type_text(&self) -> Option<String> {
        self.0
            .children()
            .find(|n| n.kind() == SyntaxKind::TYPE_NAME)
            .map(|n| n.text().to_string())
    }
}

fn words_of(node: &SyntaxNode) -> Vec<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| t.kind() != SyntaxKind::WHITESPACE && !SyntaxKind::is_trivia(t.kind()))
        .collect()
}

impl TxStmt {
    /// The command, upper-cased: `BEGIN`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`, `RELEASE`, …
    pub fn command(&self) -> String {
        words_of(&self.0)
            .first()
            .map(|t| t.text().to_ascii_uppercase())
            .unwrap_or_default()
    }

    /// The savepoint of `SAVEPOINT x`, `RELEASE [SAVEPOINT] x` and `ROLLBACK [WORK] TO [SAVEPOINT] x`.
    pub fn savepoint_name(&self) -> Option<SyntaxToken> {
        let toks = words_of(&self.0);
        let is_name =
            |t: &SyntaxToken| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT);
        match self.command().as_str() {
            "SAVEPOINT" => toks.get(1).filter(|t| is_name(t)).cloned(),
            "RELEASE" => toks
                .iter()
                .skip(1)
                .find(|t| {
                    !(t.kind() == SyntaxKind::WORD && t.text().eq_ignore_ascii_case("savepoint"))
                })
                .filter(|t| is_name(t))
                .cloned(),
            "ROLLBACK" | "ABORT" => {
                let to = toks.iter().position(|t| {
                    t.kind() == SyntaxKind::WORD && t.text().eq_ignore_ascii_case("to")
                })?;
                toks.iter()
                    .skip(to + 1)
                    .find(|t| {
                        !(t.kind() == SyntaxKind::WORD
                            && t.text().eq_ignore_ascii_case("savepoint"))
                    })
                    .filter(|t| is_name(t))
                    .cloned()
            }
            _ => None,
        }
    }
}

impl SetStmt {
    /// `RESET` rather than `SET`.
    pub fn is_reset(&self) -> bool {
        words_of(&self.0)
            .first()
            .is_some_and(|t| t.text().eq_ignore_ascii_case("reset"))
    }

    /// `SET LOCAL …`.
    pub fn is_local(&self) -> bool {
        words_of(&self.0)
            .get(1)
            .is_some_and(|t| t.text().eq_ignore_ascii_case("local"))
    }

    /// The setting name: the tokens after `SET [SESSION | LOCAL]` up to `=` or `TO`
    /// (`search_path`; `TIME`, `ZONE` for `SET TIME ZONE …`).
    pub fn name_parts(&self) -> Vec<SyntaxToken> {
        self.head_and_value().0
    }

    /// The value tokens after `=` or `TO`, separators included (`a`, `,`, `"b c"`).
    pub fn value_tokens(&self) -> Vec<SyntaxToken> {
        self.head_and_value().1
    }

    fn head_and_value(&self) -> (Vec<SyntaxToken>, Vec<SyntaxToken>) {
        let toks = words_of(&self.0);
        let mut it = toks.into_iter().skip(1).peekable();
        if it
            .peek()
            .is_some_and(|t| matches!(t.text().to_ascii_lowercase().as_str(), "session" | "local"))
        {
            it.next();
        }
        let mut name = Vec::new();
        let mut value = Vec::new();
        let mut in_value = false;
        for t in it {
            if !in_value && (t.text() == "=" || t.text().eq_ignore_ascii_case("to")) {
                in_value = true;
            } else if in_value {
                value.push(t);
            } else {
                name.push(t);
            }
        }
        // `SET TIME ZONE 'utc'` has no separator: the value is the last token.
        if !in_value && name.len() > 2 && name[0].text().eq_ignore_ascii_case("time") {
            value = name.split_off(2);
        }
        (name, value)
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

    fn statements(sql: &str, d: Dialect) -> Vec<Statement> {
        let p = parse(sql, d);
        assert!(p.errors().is_empty(), "{sql}: {:?}", p.errors());
        p.syntax().children().filter_map(Statement::cast).collect()
    }

    fn target_names(s: &Statement) -> Vec<Vec<String>> {
        s.targets()
            .iter()
            .map(|t| t.parts().iter().map(ident_text).collect())
            .collect()
    }

    #[test]
    fn dml_targets_columns_and_clauses() {
        let st = statements(
            "insert into app.t as x (a, b) select 1, 2 on conflict (a) do update set b = excluded.b returning a",
            Dialect::Postgres,
        );
        let Statement::Insert(i) = &st[0] else {
            panic!("{st:?}")
        };
        assert_eq!(target_names(&st[0]), [["app", "t"]]);
        assert_eq!(i.alias().unwrap().name().unwrap().text(), "x");
        assert_eq!(i.columns().unwrap().names().count(), 2);
        assert!(i.source().is_some() && i.returning().is_some() && !i.is_upsert());
        let items = i.on_conflict().unwrap().set_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].target().unwrap().text(), "b");

        let st = statements(
            "update t set a = 1, (b, c) = (2, 3) from u where t.id = u.id",
            Dialect::Postgres,
        );
        let Statement::Update(u) = &st[0] else {
            panic!()
        };
        assert_eq!(u.set_items().len(), 2);
        assert!(u.from_clause().is_some());
        assert_eq!(
            u.where_clause().unwrap().condition().unwrap().kind(),
            SyntaxKind::BIN_EXPR
        );
        // The tables read by FROM are not targets.
        assert_eq!(target_names(&st[0]), [["t"]]);

        let st = statements("delete from t using a, b where true", Dialect::Postgres);
        let Statement::Delete(d) = &st[0] else {
            panic!()
        };
        assert_eq!(d.using_tables().len(), 2);
        let st = statements("delete from t", Dialect::Postgres);
        let Statement::Delete(d) = &st[0] else {
            panic!()
        };
        assert!(
            d.where_clause().is_none(),
            "an unbounded delete has no WHERE"
        );

        let st = statements("upsert into t values (1)", Dialect::CockroachDb);
        let Statement::Insert(i) = &st[0] else {
            panic!()
        };
        assert!(i.is_upsert());
    }

    #[test]
    fn ddl_targets_and_object_kinds() {
        let cases: [(&str, &str, &[&[&str]]); 9] = [
            (
                "create table if not exists s.t (a int)",
                "table",
                &[&["s", "t"]],
            ),
            ("create or replace view v as select 1", "view", &[&["v"]]),
            (
                "create unique index concurrently i on s.t (a)",
                "index",
                &[&["i"], &["s", "t"]],
            ),
            (
                "create trigger tr after insert on t execute function f()",
                "trigger",
                &[&["tr"], &["t"]],
            ),
            ("alter table only t add column c int", "table", &[&["t"]]),
            (
                "drop table if exists a, \"B\".c cascade",
                "table",
                &[&["a"], &["B", "c"]],
            ),
            ("drop function f(int), g()", "function", &[&["f"], &["g"]]),
            ("comment on column t.c is 'x'", "column", &[&["t", "c"]]),
            ("create schema s", "schema", &[&["s"]]),
        ];
        for (sql, kind, want) in cases {
            let st = statements(sql, Dialect::Postgres);
            let got = match &st[0] {
                Statement::Create(s) => s.object_kind(),
                Statement::Alter(s) => s.object_kind(),
                Statement::Drop(s) => s.object_kind(),
                Statement::Comment(s) => s.object_kind(),
                other => panic!("{other:?}"),
            };
            assert_eq!(got.as_deref(), Some(kind), "{sql}");
            let names = target_names(&st[0]);
            let want: Vec<Vec<String>> = want
                .iter()
                .map(|w| w.iter().map(|s| (*s).to_owned()).collect())
                .collect();
            assert_eq!(names, want, "{sql}");
        }
        let st = statements("truncate table a, b restart identity", Dialect::Postgres);
        assert_eq!(target_names(&st[0]), vec![vec!["a"], vec!["b"]]);
        let st = statements("grant select on table a, s.b to u", Dialect::Postgres);
        assert_eq!(target_names(&st[0]), vec![vec!["a"], vec!["s", "b"]]);
        let st = statements("grant r to u", Dialect::Postgres);
        assert!(st[0].targets().is_empty());
        let st = statements("drop index t@idx", Dialect::CockroachDb);
        assert_eq!(st[0].targets()[0].index_hint().unwrap().text(), "idx");
    }

    #[test]
    fn create_table_exposes_its_columns() {
        let st = statements(
            "create table t (id int primary key, \"Name\" varchar(10) not null, tags text[], unique (id))",
            Dialect::Postgres,
        );
        let Statement::Create(c) = &st[0] else {
            panic!()
        };
        let cols: Vec<_> = c
            .columns()
            .iter()
            .map(|d| (ident_text(&d.name().unwrap()), d.type_text()))
            .collect();
        assert_eq!(
            cols,
            [
                ("id".to_owned(), Some("int".to_owned())),
                ("Name".to_owned(), Some("varchar(10)".to_owned())),
                ("tags".to_owned(), Some("text[]".to_owned())),
            ]
        );
        let st = statements("create table t (a, b integer primary key)", Dialect::Sqlite);
        let Statement::Create(c) = &st[0] else {
            panic!()
        };
        assert_eq!(c.columns()[0].type_text(), None);
        let st = statements("create view v as select 1", Dialect::Postgres);
        let Statement::Create(c) = &st[0] else {
            panic!()
        };
        assert!(c.query().is_some());
    }

    #[test]
    fn transaction_and_set_statements_expose_their_operands() {
        let st = statements(
            "savepoint a; release savepoint a; rollback to savepoint \"B\"; rollback to c; commit",
            Dialect::Postgres,
        );
        let names: Vec<_> = st
            .iter()
            .map(|s| match s {
                Statement::Tx(t) => (t.command(), t.savepoint_name().map(|n| ident_text(&n))),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            names,
            [
                ("SAVEPOINT".to_owned(), Some("a".to_owned())),
                ("RELEASE".to_owned(), Some("a".to_owned())),
                ("ROLLBACK".to_owned(), Some("B".to_owned())),
                ("ROLLBACK".to_owned(), Some("c".to_owned())),
                ("COMMIT".to_owned(), None),
            ]
        );
        let text = |v: Vec<SyntaxToken>| v.iter().map(|t| t.text().to_owned()).collect::<Vec<_>>();
        let st = statements(
            "set local search_path to app, \"$user\", public",
            Dialect::Postgres,
        );
        let Statement::Set(s) = &st[0] else { panic!() };
        assert!(s.is_local() && !s.is_reset());
        assert_eq!(text(s.name_parts()), ["search_path"]);
        assert_eq!(
            text(s.value_tokens()),
            ["app", ",", "\"$user\"", ",", "public"]
        );
        let st = statements("set search_path = a", Dialect::Postgres);
        let Statement::Set(s) = &st[0] else { panic!() };
        assert_eq!(text(s.value_tokens()), ["a"]);
        let st = statements("set time zone 'utc'", Dialect::Postgres);
        let Statement::Set(s) = &st[0] else { panic!() };
        assert_eq!(text(s.name_parts()), ["time", "zone"]);
        assert_eq!(text(s.value_tokens()), ["'utc'"]);
        let st = statements("reset all", Dialect::Postgres);
        let Statement::Set(s) = &st[0] else { panic!() };
        assert!(s.is_reset());
    }

    #[test]
    fn backtick_and_bracket_identifiers_unquote() {
        let p = parse("select `a``b`, [c d] from t", Dialect::Sqlite);
        let idents: Vec<_> = p
            .syntax()
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .filter(|t| t.kind() == SyntaxKind::QUOTED_IDENT)
            .map(|t| ident_text(&t))
            .collect();
        assert_eq!(idents, ["a`b", "c d"]);
    }
}
