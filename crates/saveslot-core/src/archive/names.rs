//! The names a file in an archive can have: the ones SaveSlot reads from its config folder, and
//! nothing that leaves it or that one system would take for something else.

use super::Section;

const SINGLE: [(&str, Section); 3] = [
    ("keymap.toml", Section::Keymap),
    ("code-style.toml", Section::CodeStyle),
    ("inspections.toml", Section::Inspections),
];
const FOLDERS: [(&str, &str, Section); 3] = [
    ("templates", ".toml", Section::Templates),
    ("extractors", ".jinja", Section::Extractors),
    ("themes", ".json", Section::Themes),
];

/// A file of the config folder that goes into an archive: `keymap.toml`, `code-style.toml`,
/// `inspections.toml`, or a plain name in `templates/`, `extractors/` or `themes/`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConfigFile {
    path: String,
    section: Section,
}

impl ConfigFile {
    /// `Err` is the reason, to go into a sentence.
    pub fn parse(path: &str) -> Result<Self, String> {
        let single = SINGLE.iter().find(|(name, _)| *name == path);
        if let Some((_, section)) = single {
            return Ok(Self {
                path: path.to_string(),
                section: *section,
            });
        }
        let Some((folder, name)) = path.split_once('/') else {
            return Err("it is not a file SaveSlot imports".into());
        };
        let Some((_, ending, section)) = FOLDERS.iter().find(|(f, ..)| *f == folder) else {
            return Err("it is not a file SaveSlot imports".into());
        };
        let Some(stem) = name.strip_suffix(ending) else {
            return Err(format!("its name does not end in {ending}"));
        };
        if !is_plain(stem) || name.len() > 200 {
            return Err("its name cannot be a file name on every system".into());
        }
        Ok(Self {
            path: path.to_string(),
            section: *section,
        })
    }

    pub fn section(&self) -> Section {
        self.section
    }

    /// Inside the config folder, with `/`.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Whether some systems take the two for one file.
    pub fn is_same(&self, other: &Self) -> bool {
        self.path.to_lowercase() == other.path.to_lowercase()
    }
}

/// Whether every system takes `stem` for the name of a file, and of the same one.
fn is_plain(stem: &str) -> bool {
    let bad = |c: char| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    };
    if stem.is_empty() || stem.trim() != stem || stem.starts_with('.') || stem.contains(bad) {
        return false;
    }
    // Windows looks at the name up to the first dot, and does not see spaces at its end.
    let first = stem.split('.').next().unwrap_or_default();
    let first = first.trim_end().to_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|port| {
        first
            .strip_prefix(port)
            .is_some_and(|n| n.chars().count() == 1 && !n.starts_with(char::is_alphabetic))
    });
    !numbered && !matches!(first.as_str(), "CON" | "PRN" | "AUX" | "NUL")
}
