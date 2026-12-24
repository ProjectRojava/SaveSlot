//! The analysis of one script: what every name resolves to, what each statement does, and which
//! names are visible at a position.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use saveslot_core::NameRules;
use saveslot_sql::ast::Statement;
use saveslot_sql::{Dialect, Parse, SyntaxError, SyntaxKind, SyntaxNode, parse};

use crate::classify::{RelationName, StatementClass, classify, node_range};
use crate::names::{Folding, Name};
use crate::scope::{CteDef, Reference, Scope, Source};
use crate::snapshot::ModelSnapshot;
use crate::ty::Ty;
use crate::walk::Walker;

/// What the host knows about the place the script runs in.
#[derive(Debug, Clone, Default)]
pub struct FileContext {
    /// The session's `search_path` when the script starts. Empty means the engine's default
    /// (`public`, or `temp` then `main` for SQLite).
    pub search_path: Vec<String>,
    pub default_database: Option<String>,
    /// The version of the text (the editor's edit counter). Results carry it so that a result for
    /// an older text can be dropped; the caller coalesces requests at 100 ms.
    pub version: u64,
    /// The server's version as (major, minor), when known. Inspections that depend on the
    /// version stay silent without it (ADR-073).
    pub server_version: Option<(u32, u32)>,
    /// The connection is tagged production: the inspections that guard against unbounded writes
    /// report them as errors.
    pub production: bool,
    /// MySQL and MariaDB: how the server compares table names and which database is current.
    /// `None` while unknown, which resolves names leniently.
    pub name_rules: Option<NameRules>,
    /// MySQL and MariaDB: the session's `sql_mode`. Inspections that depend on a mode stay silent
    /// while it is unknown.
    pub sql_mode: Option<String>,
}

/// One statement of the script.
#[derive(Debug, Clone, PartialEq)]
pub struct StatementAnalysis {
    pub range: Range<usize>,
    pub class: StatementClass,
    /// The relations the statement acts on, as written (see [`StatementClass`]).
    pub targets: Vec<RelationName>,
    /// The search path in force when the statement starts.
    pub search_path: Vec<String>,
}

/// A source visible at some position, and how far out its scope is (0 is the innermost query).
#[derive(Debug, Clone, Copy)]
pub struct VisibleSource<'a> {
    pub source: &'a Source,
    pub depth: usize,
}

/// The result of analysing one script against one model snapshot. Built once per edit; every query
/// on it is a lookup.
pub struct Analysis {
    parse: Parse,
    statements: Vec<StatementAnalysis>,
    scopes: Vec<Scope>,
    refs: Vec<Reference>,
    types: std::collections::HashMap<(usize, usize), Ty>,
    variables: BTreeSet<String>,
    snapshot: Arc<ModelSnapshot>,
    dialect: Dialect,
    text: String,
    version: u64,
    server_version: Option<(u32, u32)>,
    production: bool,
    sql_mode: Option<String>,
    folding: Folding,
}

impl std::fmt::Debug for Analysis {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Analysis")
            .field("statements", &self.statements.len())
            .field("references", &self.refs.len())
            .finish()
    }
}

impl Analysis {
    pub fn new(
        text: &str,
        dialect: Dialect,
        snapshot: Arc<ModelSnapshot>,
        context: FileContext,
    ) -> Analysis {
        let parse = parse(text, dialect);
        let root = parse.syntax();
        let mut walker = Walker::new(
            &snapshot,
            dialect,
            &context.search_path,
            context.name_rules.as_ref(),
        );
        let mut statements = Vec::new();
        for node in root.children() {
            let Some(stmt) = Statement::cast(node.clone()) else {
                if node.kind() == SyntaxKind::ERROR {
                    statements.push(StatementAnalysis {
                        range: node_range(&node),
                        class: StatementClass::Unknown,
                        targets: Vec::new(),
                        search_path: path_names(&walker),
                    });
                }
                continue;
            };
            let (class, targets) = classify(&stmt, dialect);
            statements.push(StatementAnalysis {
                range: node_range(&node),
                class,
                targets,
                search_path: path_names(&walker),
            });
            walker.statement(&stmt);
        }
        let mut refs = std::mem::take(&mut walker.refs);
        refs.sort_by_key(|r| (r.range.start, r.range.end));
        Analysis {
            parse,
            statements,
            scopes: std::mem::take(&mut walker.scopes),
            refs,
            types: std::mem::take(&mut walker.types),
            variables: std::mem::take(&mut walker.state.variables),
            snapshot,
            dialect,
            text: text.to_owned(),
            version: context.version,
            server_version: context.server_version,
            production: context.production,
            sql_mode: context.sql_mode,
            folding: Folding::with_rules(dialect, context.name_rules.as_ref()),
        }
    }

    /// How this script's names compare, given the server's rules.
    pub(crate) fn folding(&self) -> Folding {
        self.folding
    }

    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    /// The version the host gave with the text.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn server_version(&self) -> Option<(u32, u32)> {
        self.server_version
    }

    pub fn production(&self) -> bool {
        self.production
    }

    /// Whether the session's `sql_mode` makes the server reject a select list that is not
    /// grouped (`ONLY_FULL_GROUP_BY`, which `ANSI` includes). `None` while the mode is unknown.
    pub fn only_full_group_by(&self) -> Option<bool> {
        let mode = self.sql_mode.as_deref()?.to_ascii_uppercase();
        Some(
            mode.split(',')
                .map(str::trim)
                .any(|m| m == "ONLY_FULL_GROUP_BY" || m == "ANSI"),
        )
    }

    pub fn syntax(&self) -> SyntaxNode {
        self.parse.syntax()
    }

    pub fn syntax_errors(&self) -> &[SyntaxError] {
        self.parse.errors()
    }

    pub fn snapshot(&self) -> &Arc<ModelSnapshot> {
        &self.snapshot
    }

    pub fn statements(&self) -> &[StatementAnalysis] {
        &self.statements
    }

    /// The statement containing `offset`; between statements, the one before.
    pub fn statement_at(&self, offset: usize) -> Option<&StatementAnalysis> {
        let after = self.statements.partition_point(|s| s.range.start <= offset);
        self.statements.get(after.checked_sub(1)?)
    }

    /// Every name the walk resolved, in text order.
    pub fn references(&self) -> &[Reference] {
        &self.refs
    }

    /// The reference at `offset`; the end of a name counts, where the caret sits after typing it.
    pub fn reference_at(&self, offset: usize) -> Option<&Reference> {
        let i = self.refs.partition_point(|r| r.range.end < offset);
        self.refs[i..]
            .iter()
            .take_while(|r| r.range.start <= offset)
            .find(|r| r.range.end >= offset)
    }

    /// The type of the expression that spans exactly `range`.
    pub fn type_of(&self, range: Range<usize>) -> Ty {
        self.types
            .get(&(range.start, range.end))
            .cloned()
            .unwrap_or(Ty::Unknown)
    }

    /// Variables the script defines with `\set` (psql), by name.
    pub fn variables(&self) -> &BTreeSet<String> {
        &self.variables
    }

    /// The ranges where aliases (false) and `WITH` names (true) are introduced. A table's own name
    /// in `FROM` is a reference, not a definition.
    pub(crate) fn definitions(&self) -> Vec<(Range<usize>, bool)> {
        let is_reference = |r: &Range<usize>| {
            let i = self.refs.partition_point(|x| x.range.start < r.start);
            self.refs.get(i).is_some_and(|x| x.range == *r)
        };
        let mut out = Vec::new();
        for scope in &self.scopes {
            for cte in &scope.ctes {
                out.push((cte.decl.clone(), true));
            }
            for decl in scope.sources.iter().filter_map(|s| s.decl.as_ref()) {
                if !is_reference(decl) {
                    out.push((decl.clone(), false));
                }
            }
        }
        out.sort_by_key(|(r, _)| (r.start, r.end));
        out.dedup();
        out
    }

    pub(crate) fn scopes(&self) -> &[Scope] {
        &self.scopes
    }

    /// The sources that carry a name introduced in the text of the `FROM` item: an alias, or a
    /// table's own name (which is a reference, not a definition, and is left out).
    pub(crate) fn aliased_sources(&self) -> Vec<(&Source, Range<usize>)> {
        let is_reference = |r: &Range<usize>| {
            let i = self.refs.partition_point(|x| x.range.start < r.start);
            self.refs.get(i).is_some_and(|x| x.range == *r)
        };
        let mut out = Vec::new();
        for scope in &self.scopes {
            for source in &scope.sources {
                if let Some(decl) = source.decl.as_ref().filter(|d| !is_reference(d)) {
                    out.push((source, decl.clone()));
                }
            }
        }
        out
    }

    fn scope_id_at(&self, offset: usize) -> Option<usize> {
        self.scopes
            .iter()
            .enumerate()
            .filter(|(_, s)| s.range.start <= offset && offset <= s.range.end)
            // The smallest range is the innermost; among equals the later one nests inside.
            .min_by_key(|(i, s)| (s.range.end - s.range.start, usize::MAX - i))
            .map(|(i, _)| i)
    }

    /// The sources a name at `offset` can refer to, innermost query first.
    pub fn sources_at(&self, offset: usize) -> Vec<VisibleSource<'_>> {
        let mut out = Vec::new();
        let (mut cur, mut depth) = (self.scope_id_at(offset), 0);
        while let Some(id) = cur {
            let scope = &self.scopes[id];
            out.extend(
                scope
                    .sources
                    .iter()
                    .map(|source| VisibleSource { source, depth }),
            );
            if !scope.sources.is_empty() {
                depth += 1;
            }
            cur = scope.parent;
        }
        out
    }

    /// The `WITH` queries a table name at `offset` can refer to, innermost first.
    pub fn ctes_at(&self, offset: usize) -> Vec<&CteDef> {
        let mut out = Vec::new();
        let mut cur = self.scope_id_at(offset);
        while let Some(id) = cur {
            let scope = &self.scopes[id];
            out.extend(scope.ctes.iter().rev());
            cur = scope.parent;
        }
        out
    }
}

fn path_names(walker: &Walker<'_>) -> Vec<String> {
    walker
        .state
        .search_path
        .iter()
        .map(|n: &Name| n.text.clone())
        .collect()
}
