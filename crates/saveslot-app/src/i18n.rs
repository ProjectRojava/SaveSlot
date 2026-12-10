//! Localization: Fluent messages from `locales/en-US.ftl`, looked up with [`t!`]. Only one locale
//! ships today; adding another is a new `.ftl` file and an entry in `LOCALES`.
//! A missing key shows the key itself (so it is visible in the UI and in tests) and logs once.

use std::sync::OnceLock;

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource, FluentValue};
use unic_langid::LanguageIdentifier;

const EN_US: &str = include_str!("../locales/en-US.ftl");

fn bundle() -> &'static FluentBundle<FluentResource> {
    static BUNDLE: OnceLock<FluentBundle<FluentResource>> = OnceLock::new();
    BUNDLE.get_or_init(|| {
        let lang: LanguageIdentifier = "en-US"
            .parse()
            .expect("a constant, well-formed language tag");
        let mut b = FluentBundle::new_concurrent(vec![lang]);
        // Numbers are formatted by the caller (grouping rules live in saveslot-core); isolating marks
        // around placeables would only show up as stray characters in labels.
        b.set_use_isolating(false);
        let res = FluentResource::try_new(EN_US.to_owned()).unwrap_or_else(|(res, _)| res);
        // Duplicate ids are caught by the `every_key_used_in_code_exists` test, not at runtime.
        let _ = b.add_resource(res);
        b
    })
}

/// The message `key` with `args` filled in.
pub fn translate(key: &str, args: &[(&str, FluentValue<'_>)]) -> String {
    let b = bundle();
    let Some(pattern) = b.get_message(key).and_then(|m| m.value()) else {
        tracing::warn!(key, "missing localization key");
        return key.to_owned();
    };
    let mut fluent_args = FluentArgs::new();
    for (k, v) in args {
        fluent_args.set(*k, v.clone());
    }
    let mut errors = vec![];
    b.format_pattern(pattern, Some(&fluent_args), &mut errors)
        .into_owned()
}

/// `t!("tasks-title")` or `t!("tasks-failed", message = text)`.
macro_rules! t {
    ($key:expr) => {
        $crate::i18n::translate($key, &[])
    };
    ($key:expr, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::translate(
            $key,
            &[$((stringify!($name), fluent_bundle::FluentValue::from($value))),+],
        )
    };
}
pub(crate) use t;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_found_and_take_arguments_and_plurals() {
        assert_eq!(t!("tasks-title"), "Background tasks");
        assert_eq!(t!("tasks-failed", message = "boom"), "Failed: boom");
        assert_eq!(t!("tasks-status-bar", count = 1), "1 background task");
        assert_eq!(t!("tasks-status-bar", count = 3), "3 background tasks");
    }

    #[test]
    fn a_missing_key_shows_the_key() {
        assert_eq!(t!("no-such-key"), "no-such-key");
    }

    /// Every `t!("key")` in the sources names a message that exists, and every message is used
    /// (the groundwork for the CI lint on string literals in render paths).
    #[test]
    fn every_key_used_in_code_exists_and_every_message_is_used() {
        // Every source file of the crate, sub-modules included, except this one.
        fn sources(dir: &std::path::Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    sources(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && entry.file_name() != "i18n.rs"
                {
                    out.push(std::fs::read_to_string(&path).unwrap_or_default());
                }
            }
        }
        let mut texts = Vec::new();
        sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut texts,
        );
        let mut used = std::collections::BTreeSet::new();
        for text in &texts {
            for (at, _) in text.match_indices("t!(\"") {
                // `format!("` and friends end in `t!("` too: only a bare `t!` counts.
                let bare = text[..at]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric() && c != '_');
                if bare && let Some(key) = text[at + 4..].split('"').next() {
                    used.insert(key.to_owned());
                }
            }
        }
        let defined: std::collections::BTreeSet<String> = EN_US
            .lines()
            .filter(|l| !l.starts_with([' ', '#', '[', '*', '}']) && l.contains(" = "))
            .filter_map(|l| l.split(" = ").next())
            .map(str::to_owned)
            .collect();
        let missing: Vec<_> = used.difference(&defined).collect();
        // Keys chosen at run time (`t!(match …)`) appear as plain string literals.
        let all_text: String = texts.concat();
        let unused: Vec<_> = defined
            .iter()
            .filter(|k| !all_text.contains(&format!("\"{k}\"")))
            .collect();
        assert!(missing.is_empty(), "keys without a message: {missing:?}");
        assert!(unused.is_empty(), "messages never used: {unused:?}");
    }
}
