//! SQL semantic analysis (Phase 11e): scopes, name resolution against the object model, basic
//! types and statement classification, over the syntax tree of `saveslot-sql`.
//!
//! Everything here is a pure function of the text, the dialect, a [`ModelSnapshot`] and a
//! [`FileContext`]; there is no I/O and no UI. Anything the model has not loaded resolves to
//! [`Resolved::Unknown`], never to an error: only [`Resolved::NotFound`] means a name is missing.

mod allowed;
mod analysis;
#[cfg(any(test, feature = "testing"))]
pub mod bench_inputs;
mod classify;
mod completion;
mod cursor;
mod data;
mod editing;
mod filter;
#[cfg(any(test, feature = "testing"))]
pub mod fixtures;
mod format;
mod guard;
mod insight;
mod inspect;
#[cfg(any(test, feature = "testing"))]
pub mod invariants;
mod json;
mod jsonpath;
mod layers;
mod literal;
mod names;
mod params;
mod plpgsql;
mod recording;
mod refactor;
mod result_shape;
mod routines;
mod scope;
mod snapshot;
mod symbols;
mod templates;
mod ty;
mod usages;
mod walk;

pub use allowed::{AllowedValues, allowed_values};
pub use analysis::{Analysis, FileContext, StatementAnalysis, VisibleSource};
pub use classify::{RelationName, StatementClass, classify};
pub use completion::{
    CompletionItem, CompletionKind, CompletionOptions, Signature, SignatureHelp, ValueHint,
    completions, completions_with, signature_help, value_hints,
};
pub use editing::{
    CaseMode, OutlineItem, OutlineKind, convert_case, duplicate_lines, extend_selection,
    fold_ranges, inner_query_at, join_lines, move_statement, outline, plpgsql_folds,
    toggle_block_comment, toggle_line_comment,
};
pub use filter::{Clause, FilterContext, filter_example};
pub use format::{
    Case, CommaPosition, FormatStyle, OperatorPosition, StyleError, StyleLayer, TextEdit, Wrap,
    format_range, format_text,
};
pub use guard::{Guarded, ddl_schemas, guard_statement};
pub use insight::{
    Declaration, Diagnostic, Hover, MODIFIER_AMBIGUOUS, MODIFIER_DEFINITION, MODIFIER_LEGEND,
    Navigation, SemanticKind, SemanticToken, Severity, TOKEN_LEGEND, declaration, diagnostics,
    hover, semantic_tokens,
};
pub use inspect::{
    ActionKind, CodeAction, Finding, FixId, Inspection, InspectionProfile, Request, Setting,
    UNUSED_SUPPRESSION, code_actions, inspect, parse_server_version, plpgsql_findings, registry,
    user_docs,
};
pub use layers::{Layer, load_layers, merge_named};
pub use names::Name;
pub use params::{
    BoundStatement, Param, ParamError, ParamKind, ParamPatterns, bind, find_params, infer_types,
    mask_params, param_ranges,
};
pub use recording::{NotRecordable, Recordable, reached, recordable};
pub use refactor::{
    Entry as RefactorEntry, Outcome as RefactorOutcome, Refusal, RenameKind, RenameTarget,
    available as refactorings, collapse_to_star, expand_star, extract_to_cte, inline_cte,
    introduce_alias, rename, rename_target, render_ident,
};
pub use result_shape::query_shape;
pub use saveslot_core::workspace::{is_secret_name, is_secret_parameter};
pub use saveslot_sql::Dialect as SqlDialect;
pub use scope::{ColumnOwner, CteDef, RefKind, Reference, Resolved, Scope, Source, SourceKind};
pub use snapshot::{ColumnInfo, ModelSnapshot};
pub use symbols::{Symbol, SymbolKind, symbols};
pub use templates::{
    Expansion, Template, TemplateContext, TemplateSet, Variable, context_at,
    expand as expand_template, postfix_completions, template_completions,
};
pub use ty::Ty;
pub use usages::{
    Access, SearchSource, SourceHits, Usage, UsageTarget, apply_edits, locate, rename_edits,
    rename_plan, rename_statement, search, target_at, usages,
};

/// The SQL dialect a connection of `engine` speaks (MySQL-family servers in their default mode).
pub fn sql_dialect(engine: saveslot_core::EngineKind) -> SqlDialect {
    saveslot_core::script::sql_dialect(engine)
}

/// The dialect of a connected server, with a MySQL-family server's `sql_mode` and version.
pub fn sql_dialect_for(
    engine: saveslot_core::EngineKind,
    server: Option<&saveslot_core::MySqlServerInfo>,
    version: Option<u32>,
) -> SqlDialect {
    saveslot_core::script::sql_dialect_for(engine, server, version)
}

#[cfg(test)]
mod completion_tests;
#[cfg(test)]
mod corpus_tests;
#[cfg(test)]
mod editing_tests;
#[cfg(test)]
mod format_tests;
#[cfg(test)]
mod insight_tests;
#[cfg(test)]
mod mysql_names_tests;
#[cfg(test)]
mod params_tests;
#[cfg(all(test, not(debug_assertions)))]
mod perf_gates;
#[cfg(test)]
mod plpgsql_tests;
#[cfg(test)]
mod recording_tests;
#[cfg(test)]
mod refactor_tests;
#[cfg(test)]
mod templates_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod usages_tests;

#[cfg(test)]
mod send_check {
    fn is_send_sync<T: Send + Sync>() {}
    #[test]
    fn analysis_can_be_built_off_the_main_thread_and_shared() {
        is_send_sync::<crate::Analysis>();
        is_send_sync::<crate::ModelSnapshot>();
    }
}
