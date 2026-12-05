//! When a stored schema model can be kept (phase 10.6): pure decisions, no I/O.

use crate::levels::choose_level;
use crate::types::{Level, SchemaModel};

/// What the pipeline should do for one schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshAction {
    /// The stored model still describes the schema at the wanted level or deeper.
    Keep,
    /// Introspect again.
    Refresh,
}

/// The level to introspect `prior`'s schema at next: its known object count drives CN-14, and an
/// unknown schema starts at `Structure` (a first look has no count yet).
pub fn wanted_level(
    prior: Option<&SchemaModel>,
    pinned: bool,
    override_level: Option<Level>,
) -> Level {
    match prior {
        Some(p) => choose_level(p.objects.len(), pinned, override_level),
        None => choose_level(0, pinned, override_level),
    }
}

/// Keep the stored model only when the server's fingerprint equals the stored one and the stored
/// level is at least the wanted one (a deeper model is a superset). A missing fingerprint on
/// either side always refreshes: without a change detector the model cannot be trusted.
pub fn decide(
    prior: Option<&SchemaModel>,
    fingerprint: Option<&str>,
    wanted: Level,
) -> RefreshAction {
    let Some(p) = prior else {
        return RefreshAction::Refresh;
    };
    match (p.fingerprint.as_deref(), fingerprint) {
        (Some(stored), Some(now)) if stored == now && p.level >= wanted => RefreshAction::Keep,
        _ => RefreshAction::Refresh,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(level: Level, fp: Option<&str>) -> SchemaModel {
        let mut s = SchemaModel::new("public", level);
        s.fingerprint = fp.map(str::to_owned);
        s
    }

    #[test]
    fn an_unchanged_schema_at_a_sufficient_level_is_kept() {
        let s = stored(Level::Structure, Some("a"));
        assert_eq!(
            decide(Some(&s), Some("a"), Level::Structure),
            RefreshAction::Keep
        );
        assert_eq!(
            decide(Some(&s), Some("a"), Level::Names),
            RefreshAction::Keep
        );
    }

    #[test]
    fn a_changed_fingerprint_or_a_deeper_level_refreshes() {
        let s = stored(Level::Structure, Some("a"));
        assert_eq!(
            decide(Some(&s), Some("b"), Level::Structure),
            RefreshAction::Refresh
        );
        assert_eq!(
            decide(Some(&s), Some("a"), Level::Sources),
            RefreshAction::Refresh
        );
    }

    #[test]
    fn without_a_fingerprint_or_a_stored_model_it_always_refreshes() {
        let s = stored(Level::Sources, None);
        assert_eq!(
            decide(Some(&s), Some("a"), Level::Names),
            RefreshAction::Refresh
        );
        assert_eq!(
            decide(Some(&stored(Level::Names, Some("a"))), None, Level::Names),
            RefreshAction::Refresh
        );
        assert_eq!(
            decide(None, Some("a"), Level::Names),
            RefreshAction::Refresh
        );
    }

    #[test]
    fn the_wanted_level_follows_the_stored_object_count() {
        assert_eq!(wanted_level(None, false, None), Level::Structure);
        assert_eq!(wanted_level(None, true, None), Level::Sources);
        assert_eq!(wanted_level(None, false, Some(Level::Names)), Level::Names);
    }
}
