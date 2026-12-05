//! Introspection level choice (CN-14): the default follows the object count, a per-schema override
//! (from the explorer's context menu) wins.

use crate::types::Level;

/// Schemas with more objects than this default to [`Level::Names`] (roadmap §6.4).
pub const NAMES_ONLY_ABOVE: usize = 2_000;

/// The level for a schema of `object_count` objects. `pinned` schemas (opened or pinned by the
/// user) get everything; an explicit `override_level` beats both.
pub fn choose_level(object_count: usize, pinned: bool, override_level: Option<Level>) -> Level {
    if let Some(l) = override_level {
        return l;
    }
    if pinned {
        Level::Sources
    } else if object_count > NAMES_ONLY_ABOVE {
        Level::Names
    } else {
        Level::Structure
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_level_follows_the_object_count_unless_overridden() {
        assert_eq!(choose_level(10, false, None), Level::Structure);
        assert_eq!(choose_level(2_000, false, None), Level::Structure);
        assert_eq!(choose_level(2_001, false, None), Level::Names);
        assert_eq!(choose_level(5_000, true, None), Level::Sources);
        assert_eq!(
            choose_level(5_000, true, Some(Level::Names)),
            Level::Names,
            "an override beats pinning"
        );
        assert!(Level::Names < Level::Structure && Level::Structure < Level::Sources);
    }
}
