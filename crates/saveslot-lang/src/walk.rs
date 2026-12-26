//! The walk over one script: scopes, name resolution and types, statement by statement. State a
//! statement leaves behind (`SET search_path`, `CREATE TEMP TABLE`, `\set`) is visible to the
//! statements after it.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;

use saveslot_core::NameRules;
use saveslot_model::{Object, ObjectKind};
use saveslot_sql::ast::{
    Alias, AstNode, ColumnList, ColumnRef, CreateStmt, FuncCall, FuncTableRef, JoinClause,
    QueryBody, SelectCore, SelectStmt, SetOp, SetStmt, Statement, SubqueryRef, TableRef, TargetRef,
    WithClause,
};
use saveslot_sql::{Dialect, SyntaxKind, SyntaxNode, SyntaxToken};

use crate::classify::{first_token, node_range, operator_of, tokens_range};
use crate::names::{Folding, Name};
use crate::routines::{Returns, accepts, parse_arguments, parse_returns};
use crate::scope::{ColumnOwner, CteDef, RefKind, Reference, Resolved, Scope, Source, SourceKind};
use crate::snapshot::{ColumnInfo, ModelSnapshot, columns_of};
use crate::ty::{Ty, binary_operator, builtin_function};

/// Deepest nesting the walk follows. The parser stops at 96 levels, so only hostile trees get here.
const MAX_DEPTH: u32 = 300;

/// The columns a query produces. `complete` is false when a `*` met a table whose columns the
/// model has not loaded.
#[derive(Debug, Clone, Default)]
pub(crate) struct Cols {
    pub list: Vec<ColumnInfo>,
    pub complete: bool,
}

impl Cols {
    fn known(list: Vec<ColumnInfo>) -> Self {
        Self {
            list,
            complete: true,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Local {
    schema: Option<Name>,
    name: Name,
    columns: Vec<ColumnInfo>,
    complete: bool,
}

/// What earlier statements of the script changed.
#[derive(Debug, Clone)]
pub(crate) struct ScriptState {
    pub search_path: Vec<Name>,
    pub locals: Vec<Local>,
    pub variables: BTreeSet<String>,
}

enum Rel<'m> {
    Cte(CteDef),
    Local(usize),
    Model(&'m Object, String),
    NotFound,
    Unknown,
}

pub(crate) struct Walker<'a> {
    snapshot: &'a ModelSnapshot,
    folding: Folding,
    dialect: Dialect,
    default_path: Vec<Name>,
    pub state: ScriptState,
    pub scopes: Vec<Scope>,
    pub refs: Vec<Reference>,
    pub types: HashMap<(usize, usize), Ty>,
    depth: u32,
}

fn out_name(name: &Name) -> String {
    if name.quoted {
        name.text.clone()
    } else {
        name.text.to_lowercase()
    }
}

fn words(node: &SyntaxNode) -> Vec<SyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !SyntaxKind::is_trivia(t.kind()))
        .collect()
}

fn has_word(node: &SyntaxNode, word: &str) -> bool {
    words(node)
        .iter()
        .any(|t| t.kind() == SyntaxKind::WORD && t.text().eq_ignore_ascii_case(word))
}

fn is_from_item(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::TABLE_REF
            | SyntaxKind::SUBQUERY_REF
            | SyntaxKind::FUNC_TABLE_REF
            | SyntaxKind::PAREN_TABLE_REF
            | SyntaxKind::JOIN_CLAUSE
    )
}

fn names_of(list: Option<ColumnList>) -> Vec<Name> {
    list.map(|l| l.names().map(|t| Name::from_token(&t)).collect())
        .unwrap_or_default()
}

fn rename_columns(columns: &mut [ColumnInfo], names: &[Name]) {
    for (column, name) in columns.iter_mut().zip(names) {
        column.name = out_name(name);
    }
}

/// Names that look like columns but are keywords of the expression grammar.
const NILADIC: [&str; 9] = [
    "current_user",
    "session_user",
    "user",
    "current_role",
    "current_schema",
    "current_catalog",
    "current_date",
    "current_timestamp",
    "localtimestamp",
];

impl<'a> Walker<'a> {
    pub(crate) fn new(
        snapshot: &'a ModelSnapshot,
        dialect: Dialect,
        search_path: &[String],
        rules: Option<&NameRules>,
    ) -> Self {
        let default_path: Vec<Name> = if search_path.is_empty() {
            if dialect == Dialect::Sqlite {
                vec![Name::exact("temp"), Name::exact("main")]
            } else if matches!(dialect, Dialect::MySql(_)) {
                // The session's current database; none when it has not been told.
                rules
                    .and_then(|r| r.default_schema.as_deref())
                    .map(Name::exact)
                    .into_iter()
                    .collect()
            } else {
                vec![Name::exact(snapshot.dialect().default_schema())]
            }
        } else {
            search_path.iter().map(Name::exact).collect()
        };
        Self {
            snapshot,
            folding: Folding::with_rules(dialect, rules),
            dialect,
            state: ScriptState {
                search_path: default_path.clone(),
                locals: Vec::new(),
                variables: BTreeSet::new(),
            },
            default_path,
            scopes: Vec::new(),
            refs: Vec::new(),
            types: HashMap::new(),
            depth: 0,
        }
    }

    // ---- statements -------------------------------------------------------------------------

    pub(crate) fn statement(&mut self, stmt: &Statement) {
        match stmt {
            Statement::Select(q) => {
                self.query(q, None);
            }
            Statement::Insert(i) => self.insert(i),
            Statement::Update(u) => self.update(u),
            Statement::Delete(d) => self.delete(d),
            Statement::Merge(m) => {
                if let Some(t) = m.target() {
                    let sid = self.new_scope(node_range(m.syntax()), None);
                    self.dml_target(&t, None, sid);
                }
            }
            Statement::Create(c) => self.create(c),
            Statement::Alter(a) => {
                for t in a.targets() {
                    let names = self.target_names(&t);
                    if let Some(i) = self.find_local(&names) {
                        self.state.locals[i].complete = false;
                    }
                }
            }
            Statement::Drop(d) => {
                if matches!(
                    d.object_kind().as_deref(),
                    Some("table" | "view" | "materialized")
                ) {
                    for t in d.targets() {
                        let names = self.target_names(&t);
                        if let Some(i) = self.find_local(&names) {
                            self.state.locals.remove(i);
                        }
                    }
                }
            }
            Statement::Set(s) => self.set(s),
            Statement::Meta(node) => self.meta(node),
            Statement::Opaque(node) if matches!(self.dialect, Dialect::MySql(_)) => {
                self.use_database(node)
            }
            _ => {}
        }
    }

    /// `USE db`: later statements look unqualified names up in `db` (MySQL's one-name path).
    fn use_database(&mut self, node: &SyntaxNode) {
        if first_token(node).is_none_or(|t| !t.text().eq_ignore_ascii_case("use")) {
            return;
        }
        let database = node
            .children()
            .find_map(TargetRef::cast)
            .and_then(|t| t.parts().last().map(Name::from_token));
        if let Some(database) = database {
            self.state.search_path = vec![database];
        }
    }

    fn meta(&mut self, node: &SyntaxNode) {
        let text = node.text().to_string();
        let mut parts = text.split_whitespace();
        match (parts.next(), parts.next()) {
            (Some("\\set"), Some(name)) => {
                self.state.variables.insert(name.to_owned());
            }
            (Some("\\unset"), Some(name)) => {
                self.state.variables.remove(name);
            }
            _ => {}
        }
    }

    fn set(&mut self, stmt: &SetStmt) {
        if self.dialect == Dialect::Sqlite {
            return;
        }
        let name: Vec<String> = stmt
            .name_parts()
            .iter()
            .map(|t| t.text().to_ascii_lowercase())
            .collect();
        if name != ["search_path"] {
            return;
        }
        let value = stmt.value_tokens();
        let reset = stmt.is_reset()
            || value.is_empty()
            || value
                .first()
                .is_some_and(|t| t.text().eq_ignore_ascii_case("default"));
        if reset {
            self.state.search_path = self.default_path.clone();
            return;
        }
        let mut path = Vec::new();
        for t in value {
            match t.kind() {
                SyntaxKind::WORD if !t.text().starts_with('$') => path.push(Name::plain(t.text())),
                SyntaxKind::QUOTED_IDENT => path.push(Name::from_token(&t)),
                SyntaxKind::STRING => {
                    let raw = t.text().trim_matches('\'');
                    path.extend(
                        raw.split(',')
                            .map(|s| s.trim().trim_matches('"'))
                            .filter(|s| !s.is_empty() && !s.starts_with('$'))
                            .map(Name::plain),
                    );
                }
                _ => {}
            }
        }
        self.state.search_path = path;
    }

    fn create(&mut self, c: &CreateStmt) {
        let kind = c.object_kind();
        let is_relation = matches!(kind.as_deref(), Some("table" | "view" | "materialized"));
        let query_cols = c.query().map(|q| self.query(&q, None));
        if !is_relation {
            return;
        }
        let targets = c.targets();
        let Some(first) = targets.first() else {
            return;
        };
        let names = self.target_names(first);
        let Some(name) = names.last().cloned() else {
            return;
        };
        let schema = names
            .len()
            .checked_sub(2)
            .and_then(|i| names.get(i))
            .cloned();
        let defs = c.columns();
        let (columns, complete) = match query_cols {
            Some(cols) if defs.is_empty() => (cols.list, cols.complete),
            _ => (
                defs.iter()
                    .filter_map(|d| {
                        let n = Name::from_token(&d.name()?);
                        let ty = d
                            .type_text()
                            .map_or(Ty::Unknown, |t| Ty::from_type_name(&t));
                        Some(ColumnInfo::new(out_name(&n), ty))
                    })
                    .collect::<Vec<_>>(),
                // `LIKE other` or inherited columns are not in the list.
                !c.syntax()
                    .descendants()
                    .any(|n| n.kind() == SyntaxKind::TABLE_CONSTRAINT && has_word(&n, "like")),
            ),
        };
        let local = Local {
            schema,
            name,
            columns,
            complete,
        };
        match self.find_local_exact(&local) {
            Some(i) => self.state.locals[i] = local,
            None => self.state.locals.push(local),
        }
    }

    fn target_names(&self, t: &TargetRef) -> Vec<Name> {
        t.parts().iter().map(Name::from_token).collect()
    }

    fn find_local(&self, names: &[Name]) -> Option<usize> {
        let name = names.last()?;
        let schema = names.len().checked_sub(2).and_then(|i| names.get(i));
        self.state
            .locals
            .iter()
            .rposition(|l| self.local_matches(l, schema, name))
    }

    fn find_local_exact(&self, local: &Local) -> Option<usize> {
        self.find_local(&match &local.schema {
            Some(s) => vec![s.clone(), local.name.clone()],
            None => vec![local.name.clone()],
        })
    }

    fn local_matches(&self, l: &Local, schema: Option<&Name>, name: &Name) -> bool {
        if self.folding.key(&l.name) != self.folding.key(name) {
            return false;
        }
        match (schema, &l.schema) {
            (None, None) => true,
            (None, Some(s)) => self
                .effective_path()
                .iter()
                .any(|p| self.folding.key(p) == self.folding.key(s)),
            (Some(want), Some(have)) => self.folding.key(want) == self.folding.key(have),
            (Some(want), None) => matches!(self.folding.key(want).as_str(), "pg_temp" | "temp"),
        }
    }

    fn insert(&mut self, ins: &saveslot_sql::ast::InsertStmt) {
        let sid = self.new_scope(node_range(ins.syntax()), None);
        if let Some(t) = ins.target() {
            self.dml_target(&t, ins.alias(), sid);
        }
        if let Some(list) = ins.columns() {
            self.column_list_refs(&list, sid);
        }
        if let Some(q) = ins.source() {
            self.query(&q, None);
        }
        let excluded = ins
            .on_conflict()
            .and_then(|oc| self.on_conflict(oc.syntax(), sid));
        if let Some(r) = ins.returning() {
            self.walk_children(r.syntax(), sid);
        }
        // Last, so that `RETURNING` does not see it and completion does.
        self.scopes[sid].sources.extend(excluded);
    }

    /// Walks `ON CONFLICT` and returns `excluded` if there is a `DO UPDATE` that has it. The
    /// server knows that name only in the new values and in the condition after them, so it is
    /// not in the scope before or after.
    fn on_conflict(&mut self, clause: &SyntaxNode, sid: usize) -> Option<Source> {
        let mut excluded = None;
        for child in clause.children() {
            if child.kind() != SyntaxKind::SET_CLAUSE {
                self.expr(&child, sid);
                continue;
            }
            let items: Vec<_> = child.children().collect();
            for target in items.iter().filter_map(|item| item.children().next()) {
                self.expr(&target, sid);
            }
            excluded = self.excluded(sid);
            self.scopes[sid].sources.extend(excluded.clone());
            for item in &items {
                for value in item.children().skip(1) {
                    self.expr(&value, sid);
                }
            }
        }
        if excluded.is_some() {
            self.scopes[sid].sources.pop();
        }
        excluded
    }

    /// The row an `INSERT` could not add, with the columns of its table.
    fn excluded(&self, sid: usize) -> Option<Source> {
        if matches!(self.dialect, Dialect::MySql(_)) {
            return None;
        }
        let mut row = self.scopes[sid].sources.last()?.clone();
        row.name = Some("excluded".to_owned());
        row.name_key = row.name.clone();
        row.schema_key = None;
        row.decl = None;
        // SQLite takes a bare name as the table's column; the others call it ambiguous.
        if self.dialect == Dialect::Sqlite {
            row.merged = row
                .columns
                .iter()
                .map(|c| self.folding.model_key(&c.name))
                .collect();
        }
        Some(row)
    }

    fn update(&mut self, upd: &saveslot_sql::ast::UpdateStmt) {
        let sid = self.new_scope(node_range(upd.syntax()), None);
        if let Some(t) = upd.target() {
            self.dml_target(&t, upd.alias(), sid);
        }
        if let Some(from) = upd.from_clause() {
            self.visit_from(from.syntax(), sid, None);
        }
        for child in upd.syntax().children() {
            match child.kind() {
                SyntaxKind::SET_CLAUSE
                | SyntaxKind::WHERE_CLAUSE
                | SyntaxKind::RETURNING_CLAUSE => {
                    self.walk_children(&child, sid);
                }
                _ => {}
            }
        }
    }

    fn delete(&mut self, del: &saveslot_sql::ast::DeleteStmt) {
        let sid = self.new_scope(node_range(del.syntax()), None);
        if let Some(t) = del.target() {
            self.dml_target(&t, del.alias(), sid);
        }
        for node in del.using_tables() {
            if is_from_item(node.kind()) {
                self.visit_from_item(&node, sid, None);
            }
        }
        for child in del.syntax().children() {
            if matches!(
                child.kind(),
                SyntaxKind::WHERE_CLAUSE | SyntaxKind::RETURNING_CLAUSE
            ) {
                self.walk_children(&child, sid);
            }
        }
    }

    fn dml_target(&mut self, target: &TargetRef, alias: Option<Alias>, sid: usize) {
        let parts = target.parts();
        let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
            return;
        };
        let range = tokens_range(first, last);
        let names: Vec<Name> = parts.iter().map(Name::from_token).collect();
        let alias_name = alias.and_then(|a| a.name()).map(|t| Name::from_token(&t));
        let source = self.relation_source(&names, sid, range, alias_name, &[]);
        self.scopes[sid].sources.push(source);
    }

    fn column_list_refs(&mut self, list: &ColumnList, sid: usize) {
        for token in list.names() {
            let name = Name::from_token(&token);
            let range = tokens_range(&token, &token);
            let resolved = self.resolve_name(std::slice::from_ref(&name), sid);
            self.refs.push(Reference {
                range,
                kind: RefKind::Column,
                resolved,
            });
        }
    }

    // ---- queries ----------------------------------------------------------------------------

    fn new_scope(&mut self, range: Range<usize>, parent: Option<usize>) -> usize {
        self.scopes.push(Scope {
            range,
            parent,
            sources: Vec::new(),
            ctes: Vec::new(),
        });
        self.scopes.len() - 1
    }

    pub(crate) fn query(&mut self, q: &SelectStmt, parent: Option<usize>) -> Cols {
        if self.depth >= MAX_DEPTH {
            return Cols::default();
        }
        self.depth += 1;
        let cols = self.query_inner(q, parent);
        self.depth -= 1;
        cols
    }

    fn query_inner(&mut self, q: &SelectStmt, mut parent: Option<usize>) -> Cols {
        if let Some(with) = q.with_clause() {
            let sid = self.new_scope(node_range(q.syntax()), parent);
            self.ctes(&with, sid);
            parent = Some(sid);
        }
        let (cols, order_scope) = match q.body() {
            Some(QueryBody::Select(core)) => {
                let (cols, sid) = self.core(&core, parent);
                // ORDER BY and LIMIT sit outside the core but see its names.
                self.scopes[sid].range = node_range(q.syntax());
                (cols, Some(sid))
            }
            Some(QueryBody::SetOp(op)) => (self.set_op(&op, parent), None),
            Some(QueryBody::Values(n)) => (self.values(&n, parent), None),
            Some(QueryBody::Table(n)) => (self.table_clause(&n, parent), None),
            Some(QueryBody::Paren(n)) => (
                n.children()
                    .find_map(SelectStmt::cast)
                    .map(|s| self.query(&s, parent))
                    .unwrap_or_default(),
                None,
            ),
            None => (Cols::default(), None),
        };
        let tail_scope = order_scope.unwrap_or_else(|| {
            // Without a single block to look into, ORDER BY sees only the output names.
            let sid = self.new_scope(node_range(q.syntax()), parent);
            self.scopes[sid].sources.push(Source {
                name: None,
                kind: SourceKind::Derived,
                columns: cols.list.clone(),
                complete: cols.complete,
                name_key: None,
                schema_key: None,
                merged: BTreeSet::new(),
                decl: None,
            });
            sid
        });
        for child in q.syntax().children() {
            match child.kind() {
                SyntaxKind::ORDER_BY_CLAUSE => self.order_by(&child, tail_scope, &cols),
                SyntaxKind::LIMIT_CLAUSE
                | SyntaxKind::OFFSET_CLAUSE
                | SyntaxKind::FETCH_CLAUSE
                | SyntaxKind::LOCKING_CLAUSE => self.walk_children(&child, tail_scope),
                _ => {}
            }
        }
        cols
    }

    fn ctes(&mut self, with: &WithClause, sid: usize) {
        let recursive = with.is_recursive();
        for cte in with.ctes() {
            let Some(name_token) = cte.name() else {
                continue;
            };
            let name = Name::from_token(&name_token);
            let declared = names_of(cte.columns());
            let body = cte.query();
            let is_union = body
                .as_ref()
                .is_some_and(|b| matches!(b.body(), Some(QueryBody::SetOp(_))));
            let register = |this: &mut Self, mut cols: Cols| {
                rename_columns(&mut cols.list, &declared);
                let key = this.folding.key(&name);
                // A column list names columns the body may not have produced (a `*` the model
                // could not expand): the extra names are known, their types are not.
                for extra in declared.iter().skip(cols.list.len()) {
                    cols.list
                        .push(ColumnInfo::new(out_name(extra), Ty::Unknown));
                }
                let def = CteDef {
                    name: out_name(&name),
                    columns: cols.list,
                    complete: cols.complete || !declared.is_empty(),
                    key,
                    decl: tokens_range(&name_token, &name_token),
                };
                let scope = &mut this.scopes[sid];
                scope.ctes.retain(|c| c.key != def.key);
                scope.ctes.push(def);
            };
            let Some(body) = body else {
                // A data-modifying CTE: analyse the statement; its `RETURNING` columns are not
                // modelled.
                if let Some(stmt) = cte.syntax().children().find_map(Statement::cast) {
                    self.statement(&stmt);
                }
                register(self, Cols::default());
                continue;
            };
            if recursive && is_union {
                // The anchor decides the columns; the recursive term then sees them. Analyse once
                // to learn them, throw that away, and analyse again with the CTE in scope.
                let (scopes, refs) = (self.scopes.len(), self.refs.len());
                let anchor = self.query(&body, Some(sid));
                self.scopes.truncate(scopes);
                self.refs.truncate(refs);
                register(self, anchor);
                self.query(&body, Some(sid));
            } else {
                let cols = self.query(&body, Some(sid));
                register(self, cols);
            }
        }
    }

    fn set_op(&mut self, op: &SetOp, parent: Option<usize>) -> Cols {
        // A chain of `UNION`s nests to the left; walk it as a loop.
        let mut spine = vec![op.syntax().clone()];
        let mut base = None;
        while let Some(last) = spine.last() {
            match last.children().next() {
                Some(n) if n.kind() == SyntaxKind::SET_OP => spine.push(n),
                other => {
                    base = other;
                    break;
                }
            }
        }
        let cols = match base {
            Some(n) => self.set_op_branch(&n, parent),
            None => Cols::default(),
        };
        for node in spine.iter().rev() {
            for branch in node.children().skip(1) {
                self.set_op_branch(&branch, parent);
            }
        }
        // Names come from the first branch; a later branch cannot rename them.
        cols
    }

    fn set_op_branch(&mut self, node: &SyntaxNode, parent: Option<usize>) -> Cols {
        match node.kind() {
            SyntaxKind::SELECT_CORE => SelectCore::cast(node.clone())
                .map(|c| self.core(&c, parent).0)
                .unwrap_or_default(),
            SyntaxKind::SELECT_STMT => SelectStmt::cast(node.clone())
                .map(|s| self.query(&s, parent))
                .unwrap_or_default(),
            SyntaxKind::PAREN_QUERY => node
                .children()
                .find_map(SelectStmt::cast)
                .map(|s| self.query(&s, parent))
                .unwrap_or_default(),
            SyntaxKind::VALUES_CLAUSE => self.values(node, parent),
            SyntaxKind::TABLE_CLAUSE => self.table_clause(node, parent),
            _ => Cols::default(),
        }
    }

    fn values(&mut self, node: &SyntaxNode, parent: Option<usize>) -> Cols {
        let sid = self.new_scope(node_range(node), parent);
        let mut first: Option<Vec<Ty>> = None;
        for row in node
            .children()
            .filter(|n| n.kind() == SyntaxKind::VALUES_ROW)
        {
            let tys: Vec<Ty> = row.children().map(|e| self.expr(&e, sid)).collect();
            first.get_or_insert(tys);
        }
        Cols::known(
            first
                .unwrap_or_default()
                .into_iter()
                .enumerate()
                .map(|(i, ty)| ColumnInfo::new(format!("column{}", i + 1), ty))
                .collect(),
        )
    }

    fn table_clause(&mut self, node: &SyntaxNode, parent: Option<usize>) -> Cols {
        let toks: Vec<SyntaxToken> = words(node)
            .into_iter()
            .filter(|t| matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT))
            .skip(1)
            .collect();
        let (Some(first), Some(last)) = (toks.first(), toks.last()) else {
            return Cols::default();
        };
        let sid = self.new_scope(node_range(node), parent);
        let names: Vec<Name> = toks.iter().map(Name::from_token).collect();
        let source = self.relation_source(&names, sid, tokens_range(first, last), None, &[]);
        Cols {
            list: source.columns,
            complete: source.complete,
        }
    }

    fn core(&mut self, core: &SelectCore, parent: Option<usize>) -> (Cols, usize) {
        let sid = self.new_scope(node_range(core.syntax()), parent);
        if let Some(from) = core.from_clause() {
            self.visit_from(from.syntax(), sid, parent);
        }
        let mut cols = Cols::known(Vec::new());
        for child in core.syntax().children() {
            match child.kind() {
                SyntaxKind::SELECT_CLAUSE => {
                    for item in child.children() {
                        if item.kind() == SyntaxKind::SELECT_ITEM {
                            self.select_item(&item, sid, &mut cols);
                        } else {
                            // `DISTINCT ON (…)` expressions.
                            self.expr(&item, sid);
                        }
                    }
                }
                SyntaxKind::GROUP_BY_CLAUSE => self.group_by(&child, sid, &cols),
                SyntaxKind::WHERE_CLAUSE
                | SyntaxKind::HAVING_CLAUSE
                | SyntaxKind::WINDOW_CLAUSE => self.walk_children(&child, sid),
                _ => {}
            }
        }
        (cols, sid)
    }

    fn select_item(&mut self, item: &SyntaxNode, sid: usize, out: &mut Cols) {
        let alias = item
            .children()
            .find(|n| n.kind() == SyntaxKind::ALIAS)
            .and_then(Alias::cast)
            .and_then(|a| a.name())
            .map(|t| Name::from_token(&t));
        let Some(expr) = item.children().find(|n| n.kind() != SyntaxKind::ALIAS) else {
            return;
        };
        match expr.kind() {
            SyntaxKind::STAR_EXPR => self.expand_star(sid, None, out),
            SyntaxKind::COLUMN_REF
                if ColumnRef::cast(expr.clone()).is_some_and(|c| c.is_star()) =>
            {
                let qualifier = ColumnRef::cast(expr.clone())
                    .map(|c| c.parts().iter().map(Name::from_token).collect::<Vec<_>>());
                self.expand_star(sid, qualifier, out);
            }
            _ => {
                let ty = self.expr(&expr, sid);
                let name = match &alias {
                    Some(a) => out_name(a),
                    None => self.implied_name(&expr),
                };
                out.list.push(ColumnInfo::new(name, ty));
            }
        }
    }

    fn implied_name(&self, expr: &SyntaxNode) -> String {
        match expr.kind() {
            SyntaxKind::COLUMN_REF => ColumnRef::cast(expr.clone())
                .and_then(|c| c.name())
                .map(|t| out_name(&Name::from_token(&t)))
                .unwrap_or_else(|| "?column?".into()),
            SyntaxKind::FUNC_CALL => FuncCall::cast(expr.clone())
                .and_then(|f| f.name())
                .and_then(|c| c.name())
                .map(|t| out_name(&Name::from_token(&t)))
                .unwrap_or_else(|| "?column?".into()),
            SyntaxKind::TYPE_CAST | SyntaxKind::PAREN_EXPR | SyntaxKind::COLLATE_EXPR => expr
                .children()
                .next()
                .map_or_else(|| "?column?".into(), |c| self.implied_name(&c)),
            SyntaxKind::CASE_EXPR => "case".into(),
            _ => "?column?".into(),
        }
    }

    fn expand_star(&mut self, sid: usize, qualifier: Option<Vec<Name>>, out: &mut Cols) {
        let qkey = qualifier
            .as_ref()
            .and_then(|q| q.last())
            .map(|n| self.folding.key(n));
        let mut matched = false;
        for source in &self.scopes[sid].sources {
            if let Some(k) = &qkey
                && source.name_key.as_ref() != Some(k)
            {
                continue;
            }
            matched = true;
            out.complete &= source.complete;
            for column in &source.columns {
                let merged = source
                    .merged
                    .contains(&self.folding.model_key(&column.name));
                if !column.hidden && !merged {
                    out.list
                        .push(ColumnInfo::new(column.name.clone(), column.ty.clone()));
                }
            }
        }
        if !matched {
            out.complete = false;
        }
    }

    fn order_by(&mut self, clause: &SyntaxNode, sid: usize, out: &Cols) {
        for item in clause.children() {
            self.sort_item(&item, sid, out);
        }
    }

    fn sort_item(&mut self, item: &SyntaxNode, sid: usize, out: &Cols) {
        match item.children().next() {
            Some(expr) if !self.alias_ref(&expr, out) => {
                self.expr(&expr, sid);
                for rest in item.children().skip(1) {
                    self.expr(&rest, sid);
                }
            }
            _ => {}
        }
    }

    /// A bare name that is an output name: `ORDER BY total`. Records it and says so.
    fn alias_ref(&mut self, expr: &SyntaxNode, out: &Cols) -> bool {
        let Some(c) = ColumnRef::cast(expr.clone()) else {
            return false;
        };
        let parts = c.parts();
        let [token] = parts.as_slice() else {
            return false;
        };
        if c.is_star() || c.ends_with_dot() {
            return false;
        }
        let key = self.folding.key(&Name::from_token(token));
        let Some(col) = out
            .list
            .iter()
            .find(|col| self.folding.model_key(&col.name) == key)
        else {
            return false;
        };
        self.refs.push(Reference {
            range: tokens_range(token, token),
            kind: RefKind::Column,
            resolved: Resolved::Alias {
                name: col.name.clone(),
                ty: col.ty.clone(),
            },
        });
        true
    }

    fn group_by(&mut self, clause: &SyntaxNode, sid: usize, out: &Cols) {
        for item in clause.children() {
            // Input columns win over output names in GROUP BY.
            let before = self.refs.len();
            self.expr(&item, sid);
            if let Some(Reference { resolved, .. }) = self.refs.last()
                && self.refs.len() == before + 1
                && *resolved == Resolved::NotFound
                && let Some(r) = self.refs.pop()
                && !self.alias_ref(&item, out)
            {
                self.refs.push(r);
            }
        }
    }

    // ---- FROM -------------------------------------------------------------------------------

    fn visit_from(&mut self, from: &SyntaxNode, sid: usize, outer: Option<usize>) {
        for item in from.children().filter(|n| is_from_item(n.kind())) {
            self.visit_from_item(&item, sid, outer);
        }
    }

    fn visit_from_item(&mut self, node: &SyntaxNode, sid: usize, outer: Option<usize>) {
        if self.depth >= MAX_DEPTH {
            return;
        }
        self.depth += 1;
        match node.kind() {
            SyntaxKind::TABLE_REF => self.table_ref(node, sid),
            SyntaxKind::SUBQUERY_REF => self.subquery_ref(node, sid, outer),
            SyntaxKind::FUNC_TABLE_REF => self.func_table_ref(node, sid),
            SyntaxKind::PAREN_TABLE_REF => {
                for inner in node.children().filter(|n| is_from_item(n.kind())) {
                    self.visit_from_item(&inner, sid, outer);
                }
            }
            SyntaxKind::JOIN_CLAUSE => self.join(node, sid, outer),
            _ => {}
        }
        self.depth -= 1;
    }

    fn join(&mut self, node: &SyntaxNode, sid: usize, outer: Option<usize>) {
        // `a JOIN b JOIN c …` nests to the left; walk the chain as a loop.
        let mut spine = vec![node.clone()];
        let mut base = None;
        while let Some(last) = spine.last() {
            match JoinClause::cast(last.clone()).and_then(|j| j.sides().0) {
                Some(n) if n.kind() == SyntaxKind::JOIN_CLAUSE => spine.push(n),
                other => {
                    base = other;
                    break;
                }
            }
        }
        let left_start = self.scopes[sid].sources.len();
        if let Some(b) = base {
            self.visit_from_item(&b, sid, outer);
        }
        for join in spine.iter().rev() {
            let Some(j) = JoinClause::cast(join.clone()) else {
                continue;
            };
            let right_start = self.scopes[sid].sources.len();
            if let Some(right) = j.sides().1 {
                self.visit_from_item(&right, sid, outer);
            }
            let right_end = self.scopes[sid].sources.len();
            if has_word(join, "natural") {
                self.merge_common(sid, left_start..right_start, right_start..right_end);
            }
            if let Some(using) = j.using_columns() {
                for token in using.names() {
                    self.merge_using(sid, &token, left_start..right_start, right_start..right_end);
                }
            }
            if let Some(on) = j.on_expr() {
                self.expr(&on, sid);
            }
        }
    }

    fn merge_common(&mut self, sid: usize, left: Range<usize>, right: Range<usize>) {
        let sources = &self.scopes[sid].sources;
        if sources[left.clone()].iter().any(|s| !s.complete)
            || sources[right.clone()].iter().any(|s| !s.complete)
        {
            return;
        }
        let left_keys: BTreeSet<String> = sources[left]
            .iter()
            .flat_map(|s| s.columns.iter())
            .map(|c| self.folding.model_key(&c.name))
            .collect();
        for source in &mut self.scopes[sid].sources[right] {
            for c in &source.columns {
                let key = self.folding.model_key(&c.name);
                if left_keys.contains(&key) {
                    source.merged.insert(key);
                }
            }
        }
    }

    fn merge_using(
        &mut self,
        sid: usize,
        token: &SyntaxToken,
        left: Range<usize>,
        right: Range<usize>,
    ) {
        let name = Name::from_token(token);
        let key = self.folding.key(&name);
        let found = self.scopes[sid].sources[left].iter().find_map(|s| {
            s.columns
                .iter()
                .find(|c| self.folding.model_key(&c.name) == key)
                .map(|c| (s.kind.clone(), s.name.clone(), c.clone()))
        });
        let resolved = match found {
            Some((kind, source_name, c)) => column_resolved(&kind, source_name, &c),
            None => Resolved::Unknown,
        };
        self.refs.push(Reference {
            range: tokens_range(token, token),
            kind: RefKind::Column,
            resolved,
        });
        for source in &mut self.scopes[sid].sources[right] {
            source.merged.insert(key.clone());
        }
    }

    fn table_ref(&mut self, node: &SyntaxNode, sid: usize) {
        let Some(t) = TableRef::cast(node.clone()) else {
            return;
        };
        let parts = t.name_parts();
        let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
            return;
        };
        let names: Vec<Name> = parts.iter().map(Name::from_token).collect();
        let alias = t.alias();
        let alias_token = alias.as_ref().and_then(|a| a.name());
        let alias_name = alias_token.as_ref().map(Name::from_token);
        let alias_cols = names_of(alias.and_then(|a| a.columns()));
        let mut source = self.relation_source(
            &names,
            sid,
            tokens_range(first, last),
            alias_name,
            &alias_cols,
        );
        if let Some(t) = &alias_token {
            source.decl = Some(tokens_range(t, t));
        }
        self.scopes[sid].sources.push(source);
    }

    fn subquery_ref(&mut self, node: &SyntaxNode, sid: usize, outer: Option<usize>) {
        let lateral = has_word(node, "lateral");
        let Some(q) = SubqueryRef::cast(node.clone())
            .and_then(|_| node.children().find_map(SelectStmt::cast))
        else {
            return;
        };
        let parent = if lateral { Some(sid) } else { outer };
        let cols = self.query(&q, parent);
        let alias = node.children().find_map(Alias::cast);
        let alias_token = alias.as_ref().and_then(|a| a.name());
        let alias_name = alias_token.as_ref().map(Name::from_token);
        let alias_cols = names_of(alias.and_then(|a| a.columns()));
        let mut list = cols.list;
        rename_columns(&mut list, &alias_cols);
        let mut source = self.derived_source(
            alias_name.as_ref(),
            SourceKind::Derived,
            list,
            cols.complete,
        );
        source.decl = alias_token.as_ref().map(|t| tokens_range(t, t));
        self.scopes[sid].sources.push(source);
    }

    fn derived_source(
        &self,
        alias: Option<&Name>,
        kind: SourceKind,
        columns: Vec<ColumnInfo>,
        complete: bool,
    ) -> Source {
        Source {
            name: alias.map(|a| a.text.clone()),
            name_key: alias.map(|a| self.folding.key(a)),
            schema_key: None,
            kind,
            columns,
            complete,
            merged: BTreeSet::new(),
            decl: None,
        }
    }

    fn func_table_ref(&mut self, node: &SyntaxNode, sid: usize) {
        let Some(_) = FuncTableRef::cast(node.clone()) else {
            return;
        };
        let direct = words(node);
        let mut names = Vec::new();
        let mut name_tokens = Vec::new();
        for t in &direct {
            if t.text() == "(" {
                break;
            }
            if matches!(t.kind(), SyntaxKind::WORD | SyntaxKind::QUOTED_IDENT)
                && !t.text().eq_ignore_ascii_case("lateral")
            {
                names.push(Name::from_token(t));
                name_tokens.push(t.clone());
            }
        }
        let args: Vec<Ty> = node
            .children()
            .filter(|n| !matches!(n.kind(), SyntaxKind::ALIAS | SyntaxKind::COLUMN_LIST))
            .map(|n| self.expr(&n, sid))
            .collect();
        let alias = node.children().find_map(Alias::cast);
        let alias_range = alias
            .as_ref()
            .and_then(|a| a.name())
            .map(|t| tokens_range(&t, &t));
        let alias_name = alias
            .as_ref()
            .and_then(|a| a.name())
            .map(|t| Name::from_token(&t));
        let alias_cols = names_of(alias.and_then(|a| a.columns()));
        let ordinality = has_word(node, "ordinality");
        let (Some(first), Some(last)) = (name_tokens.first(), name_tokens.last()) else {
            return;
        };
        let fname = names.last().map(out_name).unwrap_or_default();
        let (resolved, _, object) = self.resolve_function(&names, &args);
        let call_range = tokens_range(first, last);
        self.refs.push(Reference {
            range: call_range.clone(),
            kind: RefKind::Function,
            resolved,
        });
        let own = alias_name.as_ref().map_or_else(|| fname.clone(), out_name);
        let (mut columns, mut complete) = match object {
            Some(o) => self.function_columns(o, &own),
            None => match fname.as_str() {
                "generate_series" => (
                    vec![ColumnInfo::new(
                        own.clone(),
                        args.first().cloned().unwrap_or(Ty::Int),
                    )],
                    true,
                ),
                "unnest" => (
                    vec![ColumnInfo::new(
                        own.clone(),
                        match args.first() {
                            Some(Ty::Array(e)) => (**e).clone(),
                            _ => Ty::Unknown,
                        },
                    )],
                    args.len() == 1,
                ),
                _ => (Vec::new(), false),
            },
        };
        if ordinality {
            columns.push(ColumnInfo::new("ordinality", Ty::Int));
        }
        if !alias_cols.is_empty() {
            rename_columns(&mut columns, &alias_cols);
            complete = true;
        }
        let name = alias_name.unwrap_or_else(|| Name::plain(fname.clone()));
        let mut source =
            self.derived_source(Some(&name), SourceKind::Function(fname), columns, complete);
        source.decl = alias_range.or(Some(call_range));
        self.scopes[sid].sources.push(source);
    }

    fn function_columns(&self, object: &Object, own: &str) -> (Vec<ColumnInfo>, bool) {
        let raw = match &object.body {
            saveslot_model::Body::Routine(r) => r.returns.as_deref().map(str::trim),
            _ => None,
        };
        let returns = raw.map(parse_returns);
        // A table type (`SETOF t`, or a function returning the row type `t`) expands to its columns.
        let relation = match (&returns, raw) {
            (Some(Returns::Set(ty)), _) => Some(ty.as_str()),
            (Some(Returns::Scalar(Ty::Other(_))), Some(raw)) => Some(raw),
            _ => None,
        };
        if let Some(name) = relation {
            let parts: Vec<Name> = name
                .split('.')
                .map(|p| Name::plain(p.trim().trim_matches('"')))
                .collect();
            match self.lookup_relation(&parts, None) {
                Rel::Model(o, _) => {
                    return match columns_of(o) {
                        Some(c) => (c, true),
                        None => (Vec::new(), false),
                    };
                }
                Rel::Local(i) => {
                    return (
                        self.state.locals[i].columns.clone(),
                        self.state.locals[i].complete,
                    );
                }
                _ => {}
            }
        }
        match returns {
            Some(Returns::Table(cols)) => (
                cols.into_iter()
                    .map(|(n, t)| ColumnInfo::new(n, t))
                    .collect(),
                true,
            ),
            Some(Returns::Set(ty)) => (vec![ColumnInfo::new(own, Ty::from_type_name(&ty))], true),
            Some(Returns::Scalar(ty)) => (vec![ColumnInfo::new(own, ty)], true),
            _ => (Vec::new(), false),
        }
    }

    // ---- relations --------------------------------------------------------------------------

    fn effective_path(&self) -> Vec<Name> {
        let mut path = Vec::new();
        if !matches!(self.dialect, Dialect::Sqlite | Dialect::MySql(_))
            && !self
                .state
                .search_path
                .iter()
                .any(|n| self.folding.key(n) == "pg_catalog")
        {
            path.push(Name::exact("pg_catalog"));
        }
        path.extend(self.state.search_path.iter().cloned());
        path
    }

    fn lookup_relation(&self, parts: &[Name], scope: Option<usize>) -> Rel<'a> {
        let snap: &'a ModelSnapshot = self.snapshot;
        let Some(name) = parts.last() else {
            return Rel::Unknown;
        };
        let schema = parts.len().checked_sub(2).and_then(|i| parts.get(i));
        if schema.is_none() {
            let key = self.folding.key(name);
            let mut cur = scope;
            while let Some(id) = cur {
                let s = &self.scopes[id];
                if let Some(c) = s.ctes.iter().rev().find(|c| c.key == key) {
                    return Rel::Cte(c.clone());
                }
                cur = s.parent;
            }
        }
        if let Some(i) = self.find_local(parts) {
            return Rel::Local(i);
        }
        if snap.is_empty() {
            return Rel::Unknown;
        }
        let is_relation = |k: ObjectKind| k.is_relation();
        match schema {
            Some(s) => match snap.schema_name(&self.folding, s) {
                Some(schema_name) => snap
                    .find(&self.folding, schema_name, name, is_relation)
                    .first()
                    .map_or(Rel::NotFound, |o| Rel::Model(o, schema_name.to_owned())),
                None => Rel::Unknown,
            },
            None => {
                let mut known_schema = false;
                for s in self.effective_path() {
                    let Some(schema_name) = snap.schema_name(&self.folding, &s) else {
                        continue;
                    };
                    known_schema = true;
                    if let Some(o) = snap
                        .find(&self.folding, schema_name, name, is_relation)
                        .first()
                    {
                        return Rel::Model(o, schema_name.to_owned());
                    }
                }
                if known_schema {
                    Rel::NotFound
                } else {
                    Rel::Unknown
                }
            }
        }
    }

    /// The source for a table name, with its reference recorded. `alias_cols` rename the columns.
    fn relation_source(
        &mut self,
        parts: &[Name],
        sid: usize,
        range: Range<usize>,
        alias: Option<Name>,
        alias_cols: &[Name],
    ) -> Source {
        let rel = self.lookup_relation(parts, Some(sid));
        let own = parts.last();
        let (resolved, mut source) = match rel {
            Rel::Cte(def) => (
                Resolved::Cte {
                    name: def.name.clone(),
                },
                Source {
                    name: Some(def.name.clone()),
                    name_key: Some(def.key.clone()),
                    schema_key: None,
                    kind: SourceKind::Cte(def.name),
                    columns: def.columns,
                    complete: def.complete,
                    merged: BTreeSet::new(),
                    decl: None,
                },
            ),
            Rel::Local(i) => {
                let l = &self.state.locals[i];
                (
                    Resolved::Local {
                        name: l.name.text.clone(),
                    },
                    Source {
                        name: Some(l.name.text.clone()),
                        name_key: Some(self.folding.key(&l.name)),
                        schema_key: l.schema.as_ref().map(|s| self.folding.key(s)),
                        kind: SourceKind::Local(l.name.text.clone()),
                        columns: l.columns.clone(),
                        complete: l.complete,
                        merged: BTreeSet::new(),
                        decl: None,
                    },
                )
            }
            Rel::Model(obj, schema) => {
                let columns = columns_of(obj);
                (
                    Resolved::Object(obj.meta.id.clone()),
                    Source {
                        name: Some(obj.meta.name.clone()),
                        name_key: Some(self.folding.model_key(&obj.meta.name)),
                        schema_key: Some(self.folding.model_key(&schema)),
                        kind: SourceKind::Object(obj.meta.id.clone()),
                        complete: columns.is_some(),
                        columns: columns.unwrap_or_default(),
                        merged: BTreeSet::new(),
                        decl: None,
                    },
                )
            }
            rel @ (Rel::NotFound | Rel::Unknown) => (
                if matches!(rel, Rel::NotFound) {
                    Resolved::NotFound
                } else {
                    Resolved::Unknown
                },
                Source {
                    name: own.map(|n| n.text.clone()),
                    name_key: own.map(|n| self.folding.key(n)),
                    schema_key: None,
                    kind: SourceKind::Unknown,
                    columns: Vec::new(),
                    complete: false,
                    merged: BTreeSet::new(),
                    decl: None,
                },
            ),
        };
        source.decl = Some(range.clone());
        if let Some(a) = &alias {
            source.name = Some(a.text.clone());
            source.name_key = Some(self.folding.key(a));
            // With an alias the table's own name and schema are no longer visible.
            source.schema_key = None;
        }
        if !alias_cols.is_empty() {
            rename_columns(&mut source.columns, alias_cols);
        }
        self.refs.push(Reference {
            range,
            kind: RefKind::Relation,
            resolved,
        });
        source
    }

    // ---- names ------------------------------------------------------------------------------

    /// Resolve `[[schema.]qualifier.]column` against the sources visible from scope `sid`.
    pub(crate) fn resolve_name(&self, parts: &[Name], sid: usize) -> Resolved {
        let Some(column) = parts.last() else {
            return Resolved::Unknown;
        };
        let qualifier = parts.len().checked_sub(2).and_then(|i| parts.get(i));
        let schema = parts.len().checked_sub(3).and_then(|i| parts.get(i));
        let ckey = self.folding.key(column);
        let qkey = qualifier.map(|q| self.folding.key(q));
        let skey = schema.map(|s| self.folding.key(s));
        let mut cur = Some(sid);
        while let Some(id) = cur {
            let scope = &self.scopes[id];
            let mut hits = Vec::new();
            let mut visited = false;
            let mut incomplete = false;
            for source in &scope.sources {
                if let Some(q) = &qkey {
                    if source.name_key.as_ref() != Some(q)
                        || skey
                            .as_ref()
                            .is_some_and(|s| source.schema_key.as_ref() != Some(s))
                    {
                        continue;
                    }
                    visited = true;
                } else if source.merged.contains(&ckey) {
                    incomplete |= !source.complete;
                    continue;
                }
                incomplete |= !source.complete;
                for c in &source.columns {
                    if self.folding.model_key(&c.name) == ckey {
                        hits.push(column_resolved(&source.kind, source.name.clone(), c));
                    }
                }
            }
            match hits.len() {
                0 if qkey.is_some() && visited => {
                    return match system_column(&ckey, self.dialect) {
                        Some(ty) => Resolved::Column {
                            owner: ColumnOwner::Derived(None),
                            name: column.text.clone(),
                            ty,
                        },
                        None if incomplete => Resolved::Unknown,
                        None => Resolved::NotFound,
                    };
                }
                0 if qkey.is_none()
                    && (incomplete
                        // `select u from users u`, `(u).email`: the whole row.
                        || scope.sources.iter().any(|s| s.name_key.as_ref() == Some(&ckey))) =>
                {
                    return Resolved::Unknown;
                }
                0 => {}
                1 => return hits.pop().unwrap_or(Resolved::Unknown),
                _ => return Resolved::Ambiguous(hits),
            }
            cur = scope.parent;
        }
        if qkey.is_none()
            && let Some(ty) = system_column(&ckey, self.dialect)
        {
            return Resolved::Column {
                owner: ColumnOwner::Derived(None),
                name: column.text.clone(),
                ty,
            };
        }
        if let Some(q) = qualifier {
            // `col.field` of a composite column, or a schema or table the model has not loaded.
            let outer = self.resolve_name(std::slice::from_ref(q), sid);
            return match outer {
                Resolved::Column { .. } | Resolved::CteColumn { .. } | Resolved::Unknown => {
                    Resolved::Unknown
                }
                _ if self.snapshot.is_empty() => Resolved::Unknown,
                _ => Resolved::NotFound,
            };
        }
        if self.snapshot.is_empty() {
            Resolved::Unknown
        } else {
            Resolved::NotFound
        }
    }

    // ---- expressions ------------------------------------------------------------------------

    fn walk_children(&mut self, node: &SyntaxNode, sid: usize) {
        for child in node.children() {
            if !matches!(child.kind(), SyntaxKind::TYPE_NAME | SyntaxKind::ALIAS) {
                self.expr(&child, sid);
            }
        }
    }

    pub(crate) fn expr(&mut self, node: &SyntaxNode, sid: usize) -> Ty {
        if self.depth >= MAX_DEPTH {
            return Ty::Unknown;
        }
        self.depth += 1;
        let ty = self.expr_inner(node, sid);
        self.depth -= 1;
        self.types.insert(
            (
                usize::from(node.text_range().start()),
                usize::from(node.text_range().end()),
            ),
            ty.clone(),
        );
        ty
    }

    fn expr_inner(&mut self, node: &SyntaxNode, sid: usize) -> Ty {
        use SyntaxKind as K;
        match node.kind() {
            K::BIN_EXPR => self.bin_chain(node, sid),
            K::COLUMN_REF => self.column_ref(node, sid),
            K::FUNC_CALL => self.func_call(node, sid),
            K::LITERAL => literal_type(node),
            K::TYPED_LITERAL => {
                first_token(node).map_or(Ty::Unknown, |t| Ty::from_type_name(t.text()))
            }
            K::PARAM_REF | K::STAR_EXPR => Ty::Unknown,
            K::PAREN_EXPR | K::COLLATE_EXPR => self.first_child_type(node, sid),
            K::TYPE_CAST | K::CAST_EXPR => {
                for c in node.children().filter(|c| c.kind() != K::TYPE_NAME) {
                    self.expr(&c, sid);
                }
                node.children()
                    .find(|c| c.kind() == K::TYPE_NAME)
                    .map_or(Ty::Unknown, |t| Ty::from_type_name(&t.text().to_string()))
            }
            K::SELECT_STMT => SelectStmt::cast(node.clone())
                .map(|q| self.query(&q, Some(sid)))
                .and_then(|c| c.list.into_iter().next())
                .map_or(Ty::Unknown, |c| c.ty),
            K::SUBQUERY_EXPR => self.first_child_type(node, sid),
            K::EXISTS_EXPR => {
                self.walk_children(node, sid);
                Ty::Bool
            }
            K::IS_EXPR | K::BETWEEN_EXPR | K::IN_EXPR | K::LIKE_EXPR => {
                self.walk_children(node, sid);
                Ty::Bool
            }
            K::PREFIX_EXPR => {
                let op = first_token(node).map(|t| t.text().to_ascii_lowercase());
                let inner = self.first_child_type(node, sid);
                match op.as_deref() {
                    Some("not") => Ty::Bool,
                    Some("-" | "+") => inner,
                    _ => Ty::Unknown,
                }
            }
            K::POSTFIX_EXPR => {
                self.walk_children(node, sid);
                let op = words(node).last().map(|t| t.text().to_ascii_lowercase());
                match op.as_deref() {
                    Some("isnull" | "notnull") => Ty::Bool,
                    _ => Ty::Unknown,
                }
            }
            K::AT_TIME_ZONE_EXPR => {
                let inner = self.first_child_type(node, sid);
                match inner {
                    Ty::TimestampTz => Ty::Timestamp,
                    Ty::Timestamp => Ty::TimestampTz,
                    _ => Ty::Unknown,
                }
            }
            K::INDEX_EXPR => {
                let mut kids = node.children();
                let base = kids.next().map_or(Ty::Unknown, |b| self.expr(&b, sid));
                for k in kids {
                    self.expr(&k, sid);
                }
                let slice = words(node).iter().any(|t| t.text() == ":");
                match base {
                    Ty::Array(e) if !slice => *e,
                    Ty::Array(_) => base,
                    Ty::Json => Ty::Json,
                    _ => Ty::Unknown,
                }
            }
            K::CASE_EXPR => self.case_expr(node, sid),
            K::ARRAY_EXPR => {
                let mut elem = Ty::Unknown;
                for (i, c) in node.children().enumerate() {
                    let t = self.expr(&c, sid);
                    if i == 0 {
                        elem = t;
                    }
                }
                Ty::Array(Box::new(elem))
            }
            K::ROW_EXPR => {
                self.walk_children(node, sid);
                Ty::Other("record".into())
            }
            _ => {
                self.walk_children(node, sid);
                Ty::Unknown
            }
        }
    }

    fn first_child_type(&mut self, node: &SyntaxNode, sid: usize) -> Ty {
        let mut ty = Ty::Unknown;
        for (i, c) in node.children().enumerate() {
            let t = self.expr(&c, sid);
            if i == 0 {
                ty = t;
            }
        }
        ty
    }

    fn bin_chain(&mut self, node: &SyntaxNode, sid: usize) -> Ty {
        // `a + b + c + …` nests to the left; walk the chain as a loop.
        let mut spine = vec![node.clone()];
        while let Some(next) = spine
            .last()
            .and_then(|n| n.children().next())
            .filter(|n| n.kind() == SyntaxKind::BIN_EXPR)
        {
            spine.push(next);
        }
        let mut left: Option<Ty> = None;
        for n in spine.iter().rev() {
            let mut kids = n.children();
            let first = kids.next();
            let l = match left.take() {
                Some(t) => t,
                None => first.map_or(Ty::Unknown, |f| self.expr(&f, sid)),
            };
            let r = kids.next().map_or(Ty::Unknown, |k| self.expr(&k, sid));
            for extra in kids {
                self.expr(&extra, sid);
            }
            let ty = operator_of(n).map_or(Ty::Unknown, |op| binary_operator(&op, &l, &r));
            self.types.insert(
                (
                    usize::from(n.text_range().start()),
                    usize::from(n.text_range().end()),
                ),
                ty.clone(),
            );
            left = Some(ty);
        }
        left.unwrap_or(Ty::Unknown)
    }

    fn case_expr(&mut self, node: &SyntaxNode, sid: usize) -> Ty {
        let mut result = Ty::Unknown;
        for child in node.children() {
            match child.kind() {
                SyntaxKind::WHEN_CLAUSE => {
                    for (i, c) in child.children().enumerate() {
                        let t = self.expr(&c, sid);
                        if i == 1 && result == Ty::Unknown {
                            result = t;
                        }
                    }
                }
                SyntaxKind::ELSE_CLAUSE => {
                    for c in child.children() {
                        let t = self.expr(&c, sid);
                        if result == Ty::Unknown {
                            result = t;
                        }
                    }
                }
                _ => {
                    self.expr(&child, sid);
                }
            }
        }
        result
    }

    fn column_ref(&mut self, node: &SyntaxNode, sid: usize) -> Ty {
        let Some(c) = ColumnRef::cast(node.clone()) else {
            return Ty::Unknown;
        };
        let parts = c.parts();
        let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
            return Ty::Unknown;
        };
        if c.is_star() || c.ends_with_dot() {
            return Ty::Unknown;
        }
        let names: Vec<Name> = parts.iter().map(Name::from_token).collect();
        let mut resolved = self.resolve_name(&names, sid);
        if resolved == Resolved::NotFound
            && let [only] = names.as_slice()
            && !only.quoted
            && NILADIC.contains(&only.text.to_ascii_lowercase().as_str())
        {
            resolved = Resolved::Unknown;
        }
        let ty = match &resolved {
            Resolved::Column { ty, .. }
            | Resolved::CteColumn { ty, .. }
            | Resolved::Alias { ty, .. } => ty.clone(),
            _ if names.len() == 1 => match names[0].text.to_ascii_lowercase().as_str() {
                "current_date" => Ty::Date,
                "current_timestamp" => Ty::TimestampTz,
                "localtimestamp" => Ty::Timestamp,
                "current_user" | "session_user" | "user" | "current_role" | "current_schema"
                | "current_catalog" => Ty::Text,
                _ => Ty::Unknown,
            },
            _ => Ty::Unknown,
        };
        self.refs.push(Reference {
            range: tokens_range(first, last),
            kind: RefKind::Column,
            resolved,
        });
        ty
    }

    fn func_call(&mut self, node: &SyntaxNode, sid: usize) -> Ty {
        let Some(call) = FuncCall::cast(node.clone()) else {
            return Ty::Unknown;
        };
        let name_ref = call.name();
        let mut args = Vec::new();
        for child in node.children() {
            match child.kind() {
                SyntaxKind::COLUMN_REF if Some(&child) == name_ref.as_ref().map(|c| c.syntax()) => {
                }
                SyntaxKind::ARG_LIST => {
                    for arg in child.children() {
                        let mut ty = Ty::Unknown;
                        for (i, c) in arg.children().enumerate() {
                            let t = self.expr(&c, sid);
                            if i == 0 {
                                ty = t;
                            }
                        }
                        args.push(ty);
                    }
                }
                _ => self.walk_children(&child, sid),
            }
        }
        let Some(name_ref) = name_ref else {
            return Ty::Unknown;
        };
        let parts = name_ref.parts();
        let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
            return Ty::Unknown;
        };
        let names: Vec<Name> = parts.iter().map(Name::from_token).collect();
        let (resolved, ty, _) = self.resolve_function(&names, &args);
        self.refs.push(Reference {
            range: tokens_range(first, last),
            kind: RefKind::Function,
            resolved,
        });
        ty
    }

    /// The routine a call names and what it returns. A name with no match is `Unknown`, never
    /// `NotFound`: the catalogs hold hundreds of built-ins the model does not list.
    fn resolve_function(&self, names: &[Name], args: &[Ty]) -> (Resolved, Ty, Option<&'a Object>) {
        let snap: &'a ModelSnapshot = self.snapshot;
        let Some(name) = names.last() else {
            return (Resolved::Unknown, Ty::Unknown, None);
        };
        let schemas: Vec<Name> = match names.len().checked_sub(2).and_then(|i| names.get(i)) {
            Some(s) => vec![s.clone()],
            None => self.effective_path(),
        };
        let is_function = |k: ObjectKind| matches!(k, ObjectKind::Function | ObjectKind::Aggregate);
        for s in schemas {
            let Some(schema_name) = snap.schema_name(&self.folding, &s) else {
                continue;
            };
            let found: Vec<&'a Object> = snap
                .find(&self.folding, schema_name, name, is_function)
                .into_iter()
                .filter(|o| match &o.body {
                    saveslot_model::Body::Routine(r) => {
                        accepts(&parse_arguments(&r.arguments), args)
                    }
                    _ => true,
                })
                .collect();
            let return_of = |o: &Object| match &o.body {
                saveslot_model::Body::Routine(r) => match r.returns.as_deref().map(parse_returns) {
                    Some(Returns::Scalar(t)) => t,
                    Some(Returns::Set(t)) => Ty::from_type_name(&t),
                    _ => Ty::Unknown,
                },
                _ => Ty::Unknown,
            };
            // Several overloads fit; an exact type match for every known argument decides.
            let found = if found.len() > 1 {
                let exact: Vec<&'a Object> = found
                    .iter()
                    .copied()
                    .filter(|o| match &o.body {
                        saveslot_model::Body::Routine(r) => {
                            let sigs = parse_arguments(&r.arguments);
                            args.iter().enumerate().all(|(i, a)| {
                                *a == Ty::Unknown || sigs.get(i).is_some_and(|s| s.ty == *a)
                            })
                        }
                        _ => false,
                    })
                    .collect();
                if exact.len() == 1 { exact } else { found }
            } else {
                found
            };
            match found.as_slice() {
                [] => continue,
                [one] => {
                    return (
                        Resolved::Object(one.meta.id.clone()),
                        return_of(one),
                        Some(one),
                    );
                }
                many => {
                    let tys: Vec<Ty> = many.iter().map(|o| return_of(o)).collect();
                    let ty = if tys.windows(2).all(|w| w[0] == w[1]) {
                        tys[0].clone()
                    } else {
                        Ty::Unknown
                    };
                    let resolved = if args.contains(&Ty::Unknown) {
                        Resolved::Unknown
                    } else {
                        Resolved::Ambiguous(
                            many.iter()
                                .map(|o| Resolved::Object(o.meta.id.clone()))
                                .collect(),
                        )
                    };
                    return (resolved, ty, None);
                }
            }
        }
        let ty = if names.len() == 1 {
            builtin_function(&self.folding.key(name), args).unwrap_or(Ty::Unknown)
        } else {
            Ty::Unknown
        };
        (Resolved::Unknown, ty, None)
    }
}

pub(crate) fn column_resolved(
    kind: &SourceKind,
    source: Option<String>,
    c: &ColumnInfo,
) -> Resolved {
    match kind {
        SourceKind::Object(id) => Resolved::Column {
            owner: ColumnOwner::Object(id.clone()),
            name: c.name.clone(),
            ty: c.ty.clone(),
        },
        SourceKind::Local(name) => Resolved::Column {
            owner: ColumnOwner::Local(name.clone()),
            name: c.name.clone(),
            ty: c.ty.clone(),
        },
        SourceKind::Cte(name) => Resolved::CteColumn {
            cte: name.clone(),
            name: c.name.clone(),
            ty: c.ty.clone(),
        },
        _ => Resolved::Column {
            owner: ColumnOwner::Derived(source),
            name: c.name.clone(),
            ty: c.ty.clone(),
        },
    }
}

/// Columns every table has without declaring them.
fn system_column(key: &str, dialect: Dialect) -> Option<Ty> {
    match (dialect, key) {
        (Dialect::Sqlite, "rowid" | "_rowid_" | "oid") => Some(Ty::Int),
        (Dialect::Postgres | Dialect::CockroachDb, "ctid") => Some(Ty::Other("tid".into())),
        (Dialect::Postgres | Dialect::CockroachDb, "tableoid") => Some(Ty::Int),
        (Dialect::Postgres, "xmin" | "xmax" | "cmin" | "cmax") => Some(Ty::Other("xid".into())),
        (Dialect::CockroachDb, "crdb_internal_mvcc_timestamp") => Some(Ty::Numeric),
        _ => None,
    }
}

fn literal_type(node: &SyntaxNode) -> Ty {
    let Some(t) = first_token(node) else {
        return Ty::Unknown;
    };
    match t.kind() {
        SyntaxKind::NUMBER => {
            let text = t.text().to_ascii_lowercase();
            let hex = text.starts_with("0x") || text.starts_with("0b") || text.starts_with("0o");
            if !hex && (text.contains('.') || text.contains('e')) {
                Ty::Numeric
            } else {
                Ty::Int
            }
        }
        SyntaxKind::STRING | SyntaxKind::DOLLAR_STRING => Ty::Text,
        SyntaxKind::WORD => match t.text().to_ascii_lowercase().as_str() {
            "true" | "false" => Ty::Bool,
            _ => Ty::Unknown,
        },
        _ => Ty::Unknown,
    }
}
