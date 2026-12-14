//! Inspection profiles (`inspections.toml`, ADR-073): severity or off, per inspection id.
//!
//! ```toml
//! [inspections]
//! null-comparison = "error"
//! unused-alias = "off"
//! ```

use std::collections::BTreeMap;

use crate::Severity;
use crate::layers::Layer;

/// What a profile says about one inspection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Off,
    Level(Severity),
}

impl Setting {
    pub fn parse(value: &str) -> Option<Setting> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "off" => Setting::Off,
            "error" => Setting::Level(Severity::Error),
            "warning" => Setting::Level(Severity::Warning),
            "weak-warning" => Setting::Level(Severity::WeakWarning),
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Setting::Off => "off",
            Setting::Level(Severity::Error) => "error",
            Setting::Level(Severity::Warning) => "warning",
            Setting::Level(Severity::WeakWarning) => "weak-warning",
        }
    }
}

/// The user's choices. An inspection the profile does not mention keeps its defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InspectionProfile {
    settings: BTreeMap<String, Setting>,
}

impl InspectionProfile {
    pub fn setting(&self, id: &str) -> Option<Setting> {
        self.settings.get(id).copied()
    }

    /// A profile with one inspection set, for tests and for the settings page.
    #[must_use]
    pub fn with(mut self, id: &str, setting: Setting) -> Self {
        self.settings.insert(id.to_owned(), setting);
        self
    }

    pub fn without(mut self, id: &str) -> Self {
        self.settings.remove(id);
        self
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, Setting)> {
        self.settings.iter().map(|(k, v)| (k.as_str(), *v))
    }

    /// The file's text for this profile.
    pub fn to_toml(&self) -> String {
        let mut out = String::from("[inspections]\n");
        for (id, setting) in &self.settings {
            out.push_str(&format!("{id} = \"{}\"\n", setting.as_str()));
        }
        out
    }
}

impl Layer for InspectionProfile {
    /// Entries with an unknown id or value are left out ([`InspectionProfile::read`] says which);
    /// a file that is not TOML at all is an error and counts for nothing.
    fn parse(text: &str) -> Result<Self, String> {
        let table: toml::Table = text
            .parse()
            .map_err(|e| format!("inspections.toml was not used: {e}"))?;
        let mut profile = InspectionProfile::default();
        for (id, value) in entries(&table) {
            if known(id)
                && let Some(setting) = value.as_str().and_then(Setting::parse)
            {
                profile.settings.insert(id.clone(), setting);
            }
        }
        Ok(profile)
    }

    fn overlay(&mut self, upper: Self) {
        self.settings.extend(upper.settings);
    }
}

fn entries(table: &toml::Table) -> impl Iterator<Item = (&String, &toml::Value)> {
    table
        .get("inspections")
        .and_then(|v| v.as_table())
        .into_iter()
        .flatten()
}

fn known(id: &str) -> bool {
    super::registry().iter().any(|i| i.id() == id)
}

impl InspectionProfile {
    /// One file's text: the profile, and what was wrong with it.
    pub fn read(text: &str) -> (Self, Vec<String>) {
        let profile = match Self::parse(text) {
            Ok(p) => p,
            Err(e) => return (Self::default(), vec![e]),
        };
        let mut problems = Vec::new();
        if let Ok(table) = text.parse::<toml::Table>() {
            for (id, value) in entries(&table) {
                if !known(id) {
                    problems.push(format!("unknown inspection `{id}`"));
                } else if value.as_str().and_then(Setting::parse).is_none() {
                    problems.push(format!(
                        "`{id}` must be \"error\", \"warning\", \"weak-warning\" or \"off\""
                    ));
                }
            }
        }
        (profile, problems)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers::load_layers;

    #[test]
    fn a_profile_sets_severity_or_turns_an_inspection_off() {
        let (p, problems) = InspectionProfile::read(
            "[inspections]\nnull-comparison = \"error\"\nunused-alias = \"off\"\n",
        );
        assert!(problems.is_empty());
        assert_eq!(
            p.setting("null-comparison"),
            Some(Setting::Level(Severity::Error))
        );
        assert_eq!(p.setting("unused-alias"), Some(Setting::Off));
        assert_eq!(p.setting("unused-cte"), None);
    }

    #[test]
    fn unknown_ids_and_values_are_reported_and_the_rest_applies() {
        let (p, problems) = InspectionProfile::read(
            "[inspections]\nnope = \"off\"\nunused-alias = \"loud\"\nnull-comparison = \"warning\"\n",
        );
        assert_eq!(
            p.setting("null-comparison"),
            Some(Setting::Level(Severity::Warning))
        );
        assert_eq!(p.setting("unused-alias"), None);
        assert_eq!(problems.len(), 2);
        assert!(problems[0].contains("nope") || problems[1].contains("nope"));
    }

    #[test]
    fn text_that_is_not_toml_counts_for_nothing_and_says_so() {
        let (p, problems) = InspectionProfile::read("[inspections\n");
        assert_eq!(p, InspectionProfile::default());
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("inspections.toml was not used"));
    }

    #[test]
    fn layers_override_per_inspection() {
        let (p, problems) = load_layers::<InspectionProfile>(&[
            "[inspections]\nunused-alias = \"off\"\nnull-comparison = \"warning\"\n",
            "[inspections]\nnull-comparison = \"error\"\n",
        ]);
        assert!(problems.is_empty());
        assert_eq!(p.setting("unused-alias"), Some(Setting::Off));
        assert_eq!(
            p.setting("null-comparison"),
            Some(Setting::Level(Severity::Error))
        );
    }

    #[test]
    fn a_profile_round_trips_through_its_text() {
        let p = InspectionProfile::default()
            .with("unused-alias", Setting::Off)
            .with("null-comparison", Setting::Level(Severity::Error));
        assert_eq!(InspectionProfile::read(&p.to_toml()).0, p);
    }
}
