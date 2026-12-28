//! Query parameters of a script (ADR-029): find them, ask for their values, bind them.
//!
//! Values are bound by the driver and never become part of the statement text; `${var}` is the
//! one textual substitution, and the dialog shows the final statement for it. The guard rails
//! classify what is actually sent (see `QueryTab::gate`).

use std::sync::Arc;

use saveslot_lang::{
    BoundStatement, FileContext, ModelSnapshot, Param, ParamError, ParamKind, ParamPatterns,
    SqlDialect, bind, find_params, infer_types, is_secret_parameter,
};
use saveslot_store::ParamStore;

use super::configured::Given;
use super::*;

/// One parameter of the script, as the dialog shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamEntry {
    pub name: String,
    /// As written: `:id`, `?1`, `$2`, `${var}`.
    pub notation: String,
    pub kind: ParamKind,
    /// The inferred type, or `text` when the context does not say.
    pub type_name: String,
    /// The value offered first: the last one used.
    pub value: String,
    pub null: bool,
    /// Never remembered, and typed masked.
    pub secret: bool,
    /// Earlier values, most recent first (`None` is NULL).
    pub recent: Vec<Option<String>>,
}

/// A script waiting for the user's values.
pub struct PendingParams {
    statements: Vec<(String, usize)>,
    dry_run: bool,
    dialect: SqlDialect,
    patterns: ParamPatterns,
    per_statement: Vec<Vec<Param>>,
    pub entries: Vec<ParamEntry>,
}

fn dialect_key(d: SqlDialect) -> &'static str {
    match d {
        SqlDialect::Sqlite => "sqlite",
        SqlDialect::CockroachDb => "cockroachdb",
        _ => "postgres",
    }
}

/// The notations a dialect recognises: the defaults and the `[parameters]` overrides.
pub(crate) fn patterns_for(
    d: SqlDialect,
    overrides: &std::collections::BTreeMap<String, bool>,
) -> ParamPatterns {
    let mut p = ParamPatterns::defaults(d);
    let get = |what: &str| {
        overrides
            .get(&format!("{}-{what}", dialect_key(d)))
            .copied()
    };
    p.colon_named = get("colon-named").unwrap_or(p.colon_named);
    p.question = get("question-mark").unwrap_or(p.question);
    p.dollar_brace = get("dollar-brace").unwrap_or(p.dollar_brace);
    p
}

impl PendingParams {
    /// The statements with `values` (one per entry, in order) applied.
    pub fn bind(
        &self,
        values: &[Option<String>],
    ) -> Result<Vec<Option<BoundStatement>>, ParamError> {
        let lookup = |name: &str, kind: ParamKind| {
            self.entries
                .iter()
                .position(|e| e.name == name && e.kind == kind)
                .and_then(|i| values.get(i).cloned())
        };
        self.statements
            .iter()
            .zip(&self.per_statement)
            .map(|((sql, _), params)| {
                if params.is_empty() {
                    return Ok(None);
                }
                // `bind` asks by name only; bound and text names never collide in one statement.
                let kinds: std::collections::HashMap<&str, ParamKind> =
                    params.iter().map(|p| (p.name.as_str(), p.kind)).collect();
                bind(sql, self.dialect, self.patterns, params, &|n| {
                    lookup(n, kinds.get(n).copied().unwrap_or(ParamKind::Bound))
                })
                .map(Some)
            })
            .collect()
    }

    /// The statements as they will be sent, for the dialog's preview.
    pub fn preview(&self, values: &[Option<String>]) -> Result<Vec<String>, ParamError> {
        Ok(self
            .bind(values)?
            .into_iter()
            .zip(&self.statements)
            .map(|(b, (orig, _))| b.map_or_else(|| orig.clone(), |b| b.sql))
            .collect())
    }

    pub fn has_text_substitution(&self) -> bool {
        self.entries.iter().any(|e| e.kind == ParamKind::Text)
    }
}

impl Given {
    /// A value for every entry, when there is nothing left to ask or to show.
    fn answers(&self, entries: &[ParamEntry]) -> Option<Vec<Option<String>>> {
        if self.show_text && entries.iter().any(|e| e.kind == ParamKind::Text) {
            return None;
        }
        entries
            .iter()
            .map(|e| match e.secret {
                true => None,
                false => self.values.get(&e.name).cloned(),
            })
            .collect()
    }
}

impl QueryTab {
    /// What the dialog shows, while one is pending.
    pub fn pending_params(&self) -> Option<&PendingParams> {
        self.pending_params.as_ref()
    }

    /// Ask for the script's parameters first, when it has any, then hand it to the guard rails.
    pub(super) fn begin_run(
        &mut self,
        statements: Vec<(String, usize)>,
        dry_run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let given = self.given.take();
        if self.run.is_some() || statements.is_empty() || self.refuse_elsewhere(window, cx) {
            return;
        }
        self.pending_params = None;
        let (engine, model) = {
            let c = self.conns.read(cx);
            (
                c.session.info().engine,
                c.models.get(&self.database).and_then(|m| m.model.clone()),
            )
        };
        let dialect = saveslot_lang::sql_dialect(engine);
        let patterns = patterns_for(dialect, &cx.global::<AppState>().settings.user.parameters);
        let mut snapshot: Option<Arc<ModelSnapshot>> = None;
        let mut per_statement = Vec::with_capacity(statements.len());
        for (sql, _) in &statements {
            let mut found = find_params(sql, dialect, patterns);
            if found.iter().any(|p| p.kind == ParamKind::Bound) {
                let snap = snapshot.get_or_insert_with(|| {
                    Arc::new(match &model {
                        Some(m) => ModelSnapshot::new(engine, m.clone()),
                        None => ModelSnapshot::empty(engine),
                    })
                });
                infer_types(
                    sql,
                    dialect,
                    patterns,
                    &mut found,
                    snap,
                    &FileContext::default(),
                );
            }
            per_statement.push(found);
        }
        if per_statement.iter().all(Vec::is_empty) {
            let none = vec![None; statements.len()];
            self.guarded_run(statements, none, dry_run, window, cx);
            return;
        }
        let entries = self.entries_for(&per_statement, given.as_ref(), cx);
        let shown = entries.clone();
        let answers = given.and_then(|g| g.answers(&entries));
        self.pending_params = Some(PendingParams {
            statements,
            dry_run,
            dialect,
            patterns,
            per_statement,
            entries,
        });
        if let Some(answers) = answers {
            return self.confirm_params(answers, window, cx);
        }
        crate::param_dialog::open(cx.entity(), &shown, window, cx);
        cx.notify();
    }

    /// What was used last for each parameter the script has now, without secrets.
    pub(super) fn last_values(
        &self,
        cx: &gpui_kit::App,
    ) -> std::collections::BTreeMap<String, Option<String>> {
        let dialect = self.conns.read(cx).session.info().sql_dialect();
        let patterns = patterns_for(dialect, &cx.global::<AppState>().settings.user.parameters);
        let statements = self.all_statements(cx);
        let found: Vec<Vec<Param>> = statements
            .iter()
            .map(|(sql, _)| find_params(sql, dialect, patterns))
            .collect();
        let entries = self.entries_for(&found, None, cx).into_iter();
        entries
            .filter(|e| !e.secret)
            .filter_map(|e| Some((e.name, e.recent.into_iter().next()?)))
            // An empty text cannot be kept: in a configuration that means to ask.
            .filter(|(_, value)| value.as_deref() != Some(""))
            .collect()
    }

    /// One entry per distinct parameter of the script, prefilled with what the run brings along,
    /// else with what was used last.
    fn entries_for(
        &self,
        per_statement: &[Vec<Param>],
        given: Option<&Given>,
        cx: &gpui_kit::App,
    ) -> Vec<ParamEntry> {
        let store = ParamStore::new(cx.global::<AppState>().db.clone());
        let profile = self.conns.read(cx).profile.id.to_string();
        let mut entries: Vec<ParamEntry> = Vec::new();
        for p in per_statement.iter().flatten() {
            if let Some(e) = entries
                .iter_mut()
                .find(|e| e.name == p.name && e.kind == p.kind)
            {
                if e.type_name == "text" && p.ty != saveslot_lang::Ty::Unknown {
                    e.type_name = p.ty.name();
                }
                continue;
            }
            let secret = is_secret_parameter(&p.name);
            let mut recent = match (secret, self.param_slot) {
                (false, Some(slot)) => store.recent(&profile, slot, &p.name),
                _ => Vec::new(),
            };
            if !secret
                && let Some(last) = self.param_last.get(&p.name)
                && !recent.contains(last)
            {
                recent.insert(0, last.clone());
            }
            if !secret && let Some(value) = given.and_then(|g| g.values.get(&p.name)) {
                recent.retain(|r| r != value);
                recent.insert(0, value.clone());
            }
            let first = recent.first().cloned();
            entries.push(ParamEntry {
                name: p.name.clone(),
                notation: p.notation(),
                kind: p.kind,
                type_name: match p.ty.name() {
                    n if n.is_empty() => "text".to_owned(),
                    n => n,
                },
                value: first.clone().flatten().unwrap_or_default(),
                null: matches!(first, Some(None)),
                secret,
                recent,
            });
        }
        entries
    }

    /// The user's values (one per entry, `None` is NULL): remember them, bind, and carry on to the
    /// guard rails.
    pub fn confirm_params(
        &mut self,
        values: Vec<Option<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_params.take() else {
            return;
        };
        let bound = match pending.bind(&values) {
            Ok(b) => b,
            Err(e) => {
                self.refuse(e.to_string(), window, cx);
                return;
            }
        };
        let store = ParamStore::new(cx.global::<AppState>().db.clone());
        let profile = self.conns.read(cx).profile.id.to_string();
        for (e, v) in pending.entries.iter().zip(&values) {
            if e.secret {
                continue;
            }
            self.param_last.insert(e.name.clone(), v.clone());
            if let Some(slot) = self.param_slot {
                // A failed write only costs the convenience of remembering.
                store.remember(&profile, slot, &e.name, v.as_deref()).ok();
            }
        }
        self.guarded_run(pending.statements, bound, pending.dry_run, window, cx);
    }

    pub fn cancel_params(&mut self, cx: &mut Context<Self>) {
        if self.pending_params.take().is_some() {
            cx.notify();
        }
    }
}
