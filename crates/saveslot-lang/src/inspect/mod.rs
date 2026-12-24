//! Inspections (Phase 15, ADR-073): checks over an analysed statement that find likely mistakes
//! the server would accept, each with a stable id, a severity the user can change, and fixes.
//!
//! Everything here is pure: a function of the [`Analysis`], the profile and the context. An
//! inspection says nothing next to a syntax error, and nothing about a name or type the model
//! could not decide; it is better to miss a mistake than to raise a false alarm.

use std::ops::Range;

use saveslot_sql::{Dialect, SyntaxNode};

use crate::Severity;
use crate::analysis::{Analysis, StatementAnalysis};
use crate::classify::node_range;

mod dml;
mod docs;
mod fixes;
mod json;
mod mysql;
mod plpgsql;
mod profile;
mod query;
mod suppress;
mod typing;
mod util;

pub use docs::user_docs;
pub use fixes::{ActionKind, CodeAction, FixId, Request, code_actions};
pub use json::SpanKind;
pub(crate) use json::spans as json_spans;
pub use profile::{InspectionProfile, Setting};

/// One thing an inspection found.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    /// The id of the inspection that reported it.
    pub inspection: &'static str,
    pub range: Range<usize>,
    pub message: String,
    pub severity: Severity,
    pub fixes: Vec<FixId>,
}

impl Finding {
    pub(crate) fn new(
        inspection: &'static str,
        range: Range<usize>,
        message: impl Into<String>,
        severity: Severity,
    ) -> Self {
        Finding {
            inspection,
            range,
            message: message.into(),
            severity,
            fixes: Vec::new(),
        }
    }

    /// The finding as the editor lists it, next to the Phase 11 diagnostics.
    pub fn to_diagnostic(&self) -> crate::Diagnostic {
        crate::Diagnostic {
            range: self.range.clone(),
            severity: self.severity,
            code: self.inspection,
            message: self.message.clone(),
        }
    }

    #[must_use]
    pub(crate) fn fix(mut self, fix: FixId) -> Self {
        self.fixes.push(fix);
        self
    }
}

/// What an inspection sees of one statement.
pub struct Check<'a> {
    pub analysis: &'a Analysis,
    pub statement: &'a StatementAnalysis,
    /// The statement's node in the syntax tree.
    pub node: SyntaxNode,
}

impl Check<'_> {
    pub fn production(&self) -> bool {
        self.analysis.production()
    }

    pub fn dialect(&self) -> Dialect {
        self.analysis.dialect()
    }
}

pub trait Inspection: Sync {
    /// Stable, kebab-case; what profiles and suppression comments name.
    fn id(&self) -> &'static str;
    fn title(&self) -> &'static str;
    /// Why it matters and what to do, for the generated page. One or two sentences.
    fn description(&self) -> &'static str;
    fn default_severity(&self) -> Severity;
    /// False for the inspections that are noisy by nature: the user turns them on.
    fn default_enabled(&self) -> bool {
        true
    }
    fn applies_to(&self, _dialect: Dialect) -> bool {
        true
    }
    fn check(&self, check: &Check<'_>, out: &mut Vec<Finding>);
    /// The statements the fixtures below are analysed with, and the server version they assume.
    fn fixture_version(&self) -> Option<(u32, u32)> {
        None
    }
    /// The dialect the fixtures below are parsed with.
    fn fixture_dialect(&self) -> Dialect {
        Dialect::Postgres
    }
    /// What else the fixtures assume about the session (`sql_mode`, name rules).
    fn fixture_context(&self) -> crate::FileContext {
        crate::FileContext::default()
    }
    /// Statements that must each produce a finding of this inspection (at least five).
    fn positives(&self) -> &'static [&'static str];
    /// Statements that must produce none (at least five).
    fn negatives(&self) -> &'static [&'static str];
}

/// Every inspection, in the order the page lists them.
pub fn registry() -> &'static [&'static dyn Inspection] {
    &[
        &dml::DeleteWithoutWhere,
        &dml::NullComparison,
        &typing::TypeMismatch,
        &typing::NotInNullable,
        &query::UnusedCte,
        &query::UnusedAlias,
        &query::OrderByInSubquery,
        &query::ImplicitCrossJoin,
        &query::GroupByMissing,
        &typing::NonSargable,
        &dml::SelectStarInView,
        &dml::UnsupportedSyntax,
        &typing::SearchPathShadowing,
        &json::JsonSyntax,
        &json::JsonPathSyntax,
        &plpgsql::Syntax,
        &plpgsql::Unresolved,
        &plpgsql::Ambiguous,
        &plpgsql::UnusedVariable,
        &plpgsql::CockroachUnsupported,
        &mysql::ImplicitCommitInTransaction,
        &mysql::NonAggregatedColumn,
        &mysql::UnsupportedSyntaxForVersion,
    ]
}

/// Only the findings about PL/pgSQL bodies, at their default severity: what the routine editor
/// shows, where the other inspections would be noise.
pub fn plpgsql_findings(a: &Analysis) -> Vec<Finding> {
    let mut profile = InspectionProfile::default();
    for i in registry()
        .iter()
        .filter(|i| !i.id().starts_with("plpgsql-"))
    {
        profile = profile.with(i.id(), Setting::Off);
    }
    inspect(a, &profile)
        .into_iter()
        .filter(|f| f.inspection.starts_with("plpgsql-"))
        .collect()
}

/// `(major, minor)` from what a server reports: `18.7 (Debian 18.7-1)`, `v26.4.0`, `3.46.0`.
pub fn parse_server_version(text: &str) -> Option<(u32, u32)> {
    let text = text.trim().trim_start_matches(['v', 'V']);
    let mut numbers = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<u32>());
    let major = numbers.next()?.ok()?;
    // `18.7` and `v26.4.0` have the minor second; a bare `18` has none.
    let rest = text.get(major.to_string().len()..).unwrap_or("");
    let minor = if rest.starts_with('.') {
        numbers.next().and_then(Result::ok).unwrap_or(0)
    } else {
        0
    };
    Some((major, minor))
}

/// The id of the finding for a suppression that hides nothing.
pub const UNUSED_SUPPRESSION: &str = "unused-suppression";

fn enabled(profile: &InspectionProfile, inspection: &dyn Inspection) -> bool {
    match profile.setting(inspection.id()) {
        Some(Setting::Off) => false,
        Some(Setting::Level(_)) => true,
        None => inspection.default_enabled(),
    }
}

/// Run the inspections the profile leaves on over every statement of the analysis, drop what a
/// suppression comment hides, apply the profile's severities, and report suppressions that hide
/// nothing. Sorted by position.
pub fn inspect(a: &Analysis, profile: &InspectionProfile) -> Vec<Finding> {
    let broken: Vec<Range<usize>> = a.syntax_errors().iter().map(|e| e.range.clone()).collect();
    let root = a.syntax();
    let mut suppressions = suppress::scan(a);
    let mut out = Vec::new();
    for statement in a.statements() {
        let touches =
            |r: &Range<usize>| r.start <= statement.range.end && r.end >= statement.range.start;
        if broken.iter().any(touches) {
            continue;
        }
        let Some(node) = root.children().find(|n| node_range(n) == statement.range) else {
            continue;
        };
        let check = Check {
            analysis: a,
            statement,
            node,
        };
        for inspection in registry() {
            if !inspection.applies_to(a.dialect()) || !enabled(profile, *inspection) {
                continue;
            }
            let mut found = Vec::new();
            inspection.check(&check, &mut found);
            for mut finding in found {
                if suppressions.hides(inspection.id(), &statement.range) {
                    continue;
                }
                if let Some(Setting::Level(level)) = profile.setting(inspection.id()) {
                    finding.severity = level;
                }
                out.push(finding);
            }
        }
    }
    out.extend(suppressions.unused(a));
    out.sort_by_key(|f| (f.range.start, f.range.end));
    out
}

#[cfg(test)]
mod gate;
#[cfg(test)]
pub(crate) mod tests;
