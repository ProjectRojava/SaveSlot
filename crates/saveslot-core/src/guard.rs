//! Guard-rail rules: what the run pipeline does with a statement of a given kind on a connection
//! of a given environment tag (ADR-026). Pure data and decisions; the kinds themselves come from
//! `saveslot-lang`'s classification.

use std::collections::BTreeMap;

use crate::EnvTag;

/// What a statement is, for the purpose of deciding whether to ask first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GuardClass {
    Read,
    Transaction,
    /// `SET`, `PRAGMA`, `ATTACH`, psql settings.
    Session,
    /// `INSERT`, `MERGE`, and `UPDATE` / `DELETE` with a real `WHERE`.
    WriteBounded,
    /// `UPDATE` / `DELETE` without a `WHERE`, or with one that is always true.
    WriteUnbounded,
    Ddl,
    Truncate,
    Drop,
    /// A statement SaveSlot does not understand. Treated as a write.
    Unknown,
}

impl GuardClass {
    /// Every class a rule can be set for (reads and transaction control are always allowed).
    pub const CONFIGURABLE: [GuardClass; 7] = [
        GuardClass::Session,
        GuardClass::WriteBounded,
        GuardClass::WriteUnbounded,
        GuardClass::Ddl,
        GuardClass::Truncate,
        GuardClass::Drop,
        GuardClass::Unknown,
    ];

    /// The name used in `settings.toml` and in messages.
    pub fn key(self) -> &'static str {
        match self {
            GuardClass::Read => "read",
            GuardClass::Transaction => "transaction",
            GuardClass::Session => "session",
            GuardClass::WriteBounded => "write-bounded",
            GuardClass::WriteUnbounded => "write-unbounded",
            GuardClass::Ddl => "ddl",
            GuardClass::Truncate => "truncate",
            GuardClass::Drop => "drop",
            GuardClass::Unknown => "unknown",
        }
    }

    /// A short phrase for dialogs: what the statement does.
    pub fn describe(self) -> &'static str {
        match self {
            GuardClass::Read => "reads data",
            GuardClass::Transaction => "controls the transaction",
            GuardClass::Session => "changes the session",
            GuardClass::WriteBounded => "changes rows",
            GuardClass::WriteUnbounded => {
                "changes every row (no WHERE, or one that is always true)"
            }
            GuardClass::Ddl => "changes the schema",
            GuardClass::Truncate => "removes every row",
            GuardClass::Drop => "drops objects",
            GuardClass::Unknown => "is not understood, so it is treated as a write",
        }
    }

    fn from_key(key: &str) -> Option<GuardClass> {
        Self::CONFIGURABLE.into_iter().find(|c| c.key() == key)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardAction {
    Allow,
    Confirm,
    Block,
}

impl GuardAction {
    fn from_key(key: &str) -> Option<GuardAction> {
        match key {
            "allow" => Some(GuardAction::Allow),
            "confirm" => Some(GuardAction::Confirm),
            "block" => Some(GuardAction::Block),
            _ => None,
        }
    }
}

/// The tags rules are kept for: untagged and custom-coloured connections share `other`.
const TAGS: [&str; 4] = ["prod", "staging", "dev", "other"];

fn tag_key(tag: EnvTag) -> &'static str {
    match tag {
        EnvTag::Prod => "prod",
        EnvTag::Staging => "staging",
        EnvTag::Dev => "dev",
        EnvTag::None | EnvTag::Custom(_) => "other",
    }
}

/// The built-in rule: production asks before anything that changes every row, the schema, or that
/// is not understood; everything else is allowed.
fn default_action(tag: EnvTag, class: GuardClass) -> GuardAction {
    match (tag, class) {
        (
            EnvTag::Prod,
            GuardClass::WriteUnbounded
            | GuardClass::Ddl
            | GuardClass::Truncate
            | GuardClass::Drop
            | GuardClass::Unknown,
        ) => GuardAction::Confirm,
        _ => GuardAction::Allow,
    }
}

/// The user's overrides of the built-in rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuardRules {
    overrides: BTreeMap<(&'static str, GuardClass), GuardAction>,
}

impl GuardRules {
    /// Build from the `[guard]` table of `settings.toml`: `prod-ddl = "block"`. Keys that name no
    /// tag, class or action are ignored.
    pub fn from_settings(table: &BTreeMap<String, String>) -> GuardRules {
        let mut overrides = BTreeMap::new();
        for (key, value) in table {
            let Some(action) = GuardAction::from_key(value.trim()) else {
                continue;
            };
            for tag in TAGS {
                if let Some(class) = key
                    .strip_prefix(tag)
                    .and_then(|rest| rest.strip_prefix('-'))
                    .and_then(GuardClass::from_key)
                {
                    overrides.insert((tag, class), action);
                }
            }
        }
        GuardRules { overrides }
    }

    /// Keep only the entries `from_settings` understands.
    pub fn sanitize_table(table: &mut BTreeMap<String, String>) {
        table.retain(|k, v| {
            GuardAction::from_key(v.trim()).is_some()
                && TAGS.iter().any(|t| {
                    k.strip_prefix(t)
                        .and_then(|r| r.strip_prefix('-'))
                        .and_then(GuardClass::from_key)
                        .is_some()
                })
        });
    }

    pub fn action(&self, tag: EnvTag, class: GuardClass) -> GuardAction {
        if matches!(class, GuardClass::Read | GuardClass::Transaction) {
            return GuardAction::Allow;
        }
        self.overrides
            .get(&(tag_key(tag), class))
            .copied()
            .unwrap_or_else(|| default_action(tag, class))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn the_default_matrix() {
        let rules = GuardRules::default();
        let tags = [
            EnvTag::None,
            EnvTag::Dev,
            EnvTag::Staging,
            EnvTag::Prod,
            EnvTag::Custom([1, 2, 3]),
        ];
        let risky = [
            GuardClass::WriteUnbounded,
            GuardClass::Ddl,
            GuardClass::Truncate,
            GuardClass::Drop,
            GuardClass::Unknown,
        ];
        for tag in tags {
            for class in [GuardClass::Read, GuardClass::Transaction]
                .into_iter()
                .chain(GuardClass::CONFIGURABLE)
            {
                let want = if tag == EnvTag::Prod && risky.contains(&class) {
                    GuardAction::Confirm
                } else {
                    GuardAction::Allow
                };
                assert_eq!(rules.action(tag, class), want, "{tag:?} {class:?}");
            }
        }
    }

    #[test]
    fn settings_override_one_cell_of_the_matrix() {
        let rules = GuardRules::from_settings(&table(&[
            ("prod-ddl", "block"),
            ("prod-write-unbounded", "allow"),
            ("staging-drop", "confirm"),
            ("other-unknown", "confirm"),
            ("dev-read", "block"),
            ("prod-nonsense", "block"),
            ("qa-ddl", "block"),
            ("prod-truncate", "maybe"),
        ]));
        assert_eq!(
            rules.action(EnvTag::Prod, GuardClass::Ddl),
            GuardAction::Block
        );
        assert_eq!(
            rules.action(EnvTag::Prod, GuardClass::WriteUnbounded),
            GuardAction::Allow
        );
        assert_eq!(
            rules.action(EnvTag::Prod, GuardClass::Truncate),
            GuardAction::Confirm
        );
        assert_eq!(
            rules.action(EnvTag::Staging, GuardClass::Drop),
            GuardAction::Confirm
        );
        assert_eq!(
            rules.action(EnvTag::None, GuardClass::Unknown),
            GuardAction::Confirm
        );
        assert_eq!(
            rules.action(EnvTag::Custom([9, 9, 9]), GuardClass::Unknown),
            GuardAction::Confirm
        );
        // Reads cannot be blocked, and untouched cells keep the default.
        assert_eq!(
            rules.action(EnvTag::Dev, GuardClass::Read),
            GuardAction::Allow
        );
        assert_eq!(
            rules.action(EnvTag::Dev, GuardClass::Ddl),
            GuardAction::Allow
        );
    }

    #[test]
    fn sanitizing_drops_what_is_not_understood() {
        let mut t = table(&[
            ("prod-ddl", "block"),
            ("prod-ddl-x", "block"),
            ("qa-ddl", "block"),
            ("dev-drop", "perhaps"),
            ("other-session", " confirm "),
        ]);
        GuardRules::sanitize_table(&mut t);
        assert_eq!(
            t.keys().map(String::as_str).collect::<Vec<_>>(),
            ["other-session", "prod-ddl"]
        );
    }
}
