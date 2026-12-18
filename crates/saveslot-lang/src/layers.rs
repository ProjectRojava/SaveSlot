//! Settings read from an ordered list of layers (ADR-073, CU-7): each layer overrides the ones
//! before it, key by key. v0.8 has one layer, the user's config folder; Phase 17 adds the
//! workspace by appending a layer, so no caller changes.

/// A setting file that can be read from text and laid over another of its kind.
pub trait Layer: Default {
    fn parse(text: &str) -> Result<Self, String>;
    /// Put `upper` over `self`: what `upper` sets wins, the rest stays.
    fn overlay(&mut self, upper: Self);
}

/// The value of reading `texts` in order (lowest first), and what was wrong with the layers that
/// could not be read: a bad layer is left out, the others still apply.
pub fn load_layers<T: Layer>(texts: &[&str]) -> (T, Vec<String>) {
    let mut value = T::default();
    let mut problems = Vec::new();
    for text in texts {
        match T::parse(text) {
            Ok(layer) => value.overlay(layer),
            Err(e) => problems.push(e),
        }
    }
    (value, problems)
}

/// Named files (extractors) from several layers: a later layer's file replaces an earlier one
/// of the same name, the rest of both stay, sorted by name.
pub fn merge_named(layers: &[Vec<(String, String)>]) -> Vec<(String, String)> {
    let mut map = std::collections::BTreeMap::new();
    for layer in layers {
        for (name, text) in layer {
            map.insert(name.clone(), text.clone());
        }
    }
    map.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default, Debug, PartialEq)]
    struct Pairs(Vec<(String, String)>);

    impl Layer for Pairs {
        fn parse(text: &str) -> Result<Self, String> {
            text.lines()
                .map(|l| {
                    l.split_once('=')
                        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                        .ok_or_else(|| format!("not a pair: {l}"))
                })
                .collect::<Result<_, _>>()
                .map(Pairs)
        }
        fn overlay(&mut self, upper: Self) {
            for (k, v) in upper.0 {
                self.0.retain(|(key, _)| *key != k);
                self.0.push((k, v));
            }
        }
    }

    #[test]
    fn named_files_merge_by_name_with_the_later_layer_winning() {
        let user = vec![
            ("a".to_owned(), "user a".to_owned()),
            ("b".to_owned(), "user b".to_owned()),
        ];
        let workspace = vec![
            ("b".to_owned(), "workspace b".to_owned()),
            ("c".to_owned(), "workspace c".to_owned()),
        ];
        let merged = merge_named(&[user, workspace]);
        assert_eq!(
            merged,
            [
                ("a".into(), "user a".into()),
                ("b".into(), "workspace b".into()),
                ("c".into(), "workspace c".into())
            ]
        );
    }

    #[test]
    fn later_layers_win_per_key_and_a_bad_layer_is_skipped() {
        let (p, problems) = load_layers::<Pairs>(&["a = 1\nb = 2", "oops", "b = 3"]);
        assert_eq!(p.0, [("a".into(), "1".into()), ("b".into(), "3".into())]);
        assert_eq!(problems, ["not a pair: oops"]);
    }
}
