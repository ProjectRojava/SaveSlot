//! What is in the user's theme files, with the last good version of each: a file is read while an
//! editor is still writing it, and a slip must not take the look away (ADR-103). No file access and
//! no UI here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::theme::{Theme, ThemeConfig, ThemeConfigColors, ThemeSet};
use gpui_kit::{Hsla, SharedString};

use super::{READABLE, applied, black_or_white_on, contrast, over};
use crate::i18n::t;

/// What `Store::read_theme_files` gives: each file with its contents or why it could not be read.
pub(crate) type ReadFiles = Vec<(PathBuf, std::io::Result<String>)>;

/// A theme file that cannot be used as it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fault {
    pub path: PathBuf,
    pub why: String,
    /// The themes of its last good version are still in use.
    pub kept: bool,
}

#[derive(Default)]
struct File {
    /// The last good version, as text and as themes.
    good: Option<(String, Vec<Rc<ThemeConfig>>)>,
    fault: Option<Fault>,
    /// Broken or gone at the last look, which an editor that is just saving looks like, too.
    in_doubt: bool,
}

#[derive(Default)]
pub(crate) struct ThemeFiles(BTreeMap<PathBuf, File>);

impl ThemeFiles {
    /// Takes in what is in the folder now. A file that is broken or gone for the first time is only
    /// in doubt, unless `at_once`. True when the themes or the faults changed.
    pub fn take(&mut self, read: ReadFiles, at_once: bool) -> bool {
        let mut changed = false;
        let mut read: BTreeMap<_, _> = read.into_iter().collect();
        self.0.retain(|path, file| {
            if read.contains_key(path) {
                return true;
            }
            if at_once || file.in_doubt {
                changed |= file.good.is_some() || file.fault.is_some();
                return false;
            }
            file.in_doubt = true;
            true
        });
        while let Some((path, text)) = read.pop_first() {
            let file = self.0.entry(path.clone()).or_default();
            let was_in_doubt = std::mem::take(&mut file.in_doubt);
            let good = text
                .map_err(|e| e.to_string())
                .and_then(|text| match &file.good {
                    Some((same, _)) if *same == text => Ok(None),
                    _ => parse(&text).map(|themes| Some((text, themes))),
                });
            match good {
                Ok(new) => {
                    changed |= new.is_some() || file.fault.is_some();
                    file.fault = None;
                    if new.is_some() {
                        file.good = new;
                    }
                }
                Err(why) => {
                    let known = file.fault.as_ref().is_some_and(|f| f.why == why);
                    if known {
                        continue;
                    }
                    if at_once || was_in_doubt {
                        changed = true;
                        let kept = file.good.is_some();
                        file.fault = Some(Fault { path, why, kept });
                    } else {
                        file.in_doubt = true;
                    }
                }
            }
        }
        changed
    }

    /// Some file has to be looked at again, also without a report of a change.
    pub fn in_doubt(&self) -> bool {
        self.0.values().any(|f| f.in_doubt)
    }

    pub fn faults(&self) -> impl Iterator<Item = &Fault> {
        self.0.values().filter_map(|f| f.fault.as_ref())
    }

    /// The themes to use, by file.
    pub fn themes(&self) -> impl Iterator<Item = (&Path, &Rc<ThemeConfig>)> {
        self.0.iter().flat_map(|(path, f)| {
            let themes = f.good.iter().flat_map(|(_, themes)| themes);
            themes.map(move |t| (path.as_path(), t))
        })
    }
}

/// Why a file with this text could not be used.
pub(crate) fn check_file(text: &str) -> Result<(), String> {
    parse(text).map(|_| ())
}

/// The themes of a file. One without any is a mistake, or half written: `{}` reads as an empty set.
fn parse(text: &str) -> Result<Vec<Rc<ThemeConfig>>, String> {
    let set: ThemeSet = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if set.themes.is_empty() {
        return Err(t!("theme-file-empty").to_string());
    }
    if set.themes.iter().any(|t| t.name.trim().is_empty()) {
        return Err(t!("theme-file-nameless").to_string());
    }
    Ok(set.themes.into_iter().map(with_button_text).collect())
}

/// Gives buttons black or white text where the theme names none and what the library would take, the
/// theme's text colour, cannot be read on them.
fn with_button_text(theme: ThemeConfig) -> Rc<ThemeConfig> {
    type Slot = fn(&mut ThemeConfigColors) -> &mut Option<SharedString>;
    type TextOnGround = fn(&Theme) -> (Hsla, Hsla);
    // The first one stands in for the others, so it is settled first.
    let buttons: [(Slot, TextOnGround); 6] = [
        (
            |c| &mut c.primary_foreground,
            |t| (t.primary_foreground, t.primary),
        ),
        (
            |c| &mut c.button_primary_foreground,
            |t| (t.button_primary_foreground, t.button_primary),
        ),
        (
            |c| &mut c.danger_foreground,
            |t| (t.danger_foreground, t.danger),
        ),
        (
            |c| &mut c.warning_foreground,
            |t| (t.warning_foreground, t.warning),
        ),
        (
            |c| &mut c.success_foreground,
            |t| (t.success_foreground, t.success),
        ),
        (|c| &mut c.info_foreground, |t| (t.info_foreground, t.info)),
    ];
    let mut theme = Rc::new(theme);
    for (slot, look) in buttons {
        let applied = applied(&theme);
        let (text, ground) = look(&applied);
        let ground = applied.background.blend(ground);
        if contrast(over(text, ground), over(ground, ground)) >= READABLE {
            continue;
        }
        let text = over(black_or_white_on(ground), ground).to_string();
        slot(&mut Rc::make_mut(&mut theme).colors).get_or_insert(text.into());
    }
    theme
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theme(names: &[&str]) -> String {
        let themes: Vec<String> = names
            .iter()
            .map(|n| {
                format!(r##"{{"name":"{n}","mode":"dark","colors":{{"background":"#101010"}}}}"##)
            })
            .collect();
        format!(r#"{{"name":"set","themes":[{}]}}"#, themes.join(","))
    }

    fn read(files: &[(&str, &str)]) -> ReadFiles {
        files
            .iter()
            .map(|(p, text)| (PathBuf::from(p), Ok((*text).to_owned())))
            .collect()
    }

    fn names(files: &ThemeFiles) -> Vec<String> {
        files.themes().map(|(_, t)| t.name.to_string()).collect()
    }

    fn faults(files: &ThemeFiles) -> Vec<(String, bool)> {
        files
            .faults()
            .map(|f| (f.path.display().to_string(), f.kept))
            .collect()
    }

    /// `a.json` with two themes, taken in.
    fn two() -> ThemeFiles {
        let mut f = ThemeFiles::default();
        assert!(f.take(read(&[("a.json", &theme(&["One", "Two"]))]), false));
        assert_eq!(names(&f), ["One", "Two"]);
        f
    }

    const BROKEN: &[(&str, &str)] = &[("a.json", "{ not json")];

    #[test]
    fn a_broken_file_keeps_its_last_good_themes() {
        let mut f = two();
        f.take(read(BROKEN), true);
        assert_eq!(names(&f), ["One", "Two"]);
        assert_eq!(faults(&f), [("a.json".into(), true)]);
    }

    #[test]
    fn a_file_that_was_never_good_has_no_themes() {
        let mut f = ThemeFiles::default();
        assert!(f.take(read(BROKEN), true));
        assert_eq!(names(&f), Vec::<String>::new());
        assert_eq!(faults(&f), [("a.json".into(), false)]);
    }

    #[test]
    fn broken_or_gone_counts_only_at_the_second_look() {
        let mut f = two();
        assert!(!f.take(read(BROKEN), false) && f.in_doubt());
        assert_eq!(faults(&f), []);
        assert!(f.take(read(BROKEN), false) && !f.in_doubt());
        assert_eq!(faults(&f), [("a.json".into(), true)]);

        let mut f = two();
        assert!(!f.take(read(&[]), false) && f.in_doubt());
        assert_eq!(names(&f), ["One", "Two"]);
        assert!(f.take(read(&[]), false) && !f.in_doubt());
        assert_eq!(names(&f), Vec::<String>::new());
    }

    #[test]
    fn gone_and_back_changes_nothing() {
        let mut f = two();
        let same = theme(&["One", "Two"]);
        f.take(read(&[]), false);
        assert!(!f.take(read(&[("a.json", &same)]), false) && !f.in_doubt());
        f.take(read(BROKEN), false);
        assert!(!f.take(read(&[("a.json", &same)]), false) && !f.in_doubt());
    }

    /// Deleted and written again, but the second look finds only half of it.
    #[test]
    fn a_doubt_is_settled_by_the_next_look_whatever_it_finds() {
        let mut f = two();
        f.take(read(&[]), false);
        assert!(f.take(read(BROKEN), false));
        assert_eq!(names(&f), ["One", "Two"]);
        assert_eq!(faults(&f), [("a.json".into(), true)]);
    }

    #[test]
    fn a_fixed_file_has_no_fault() {
        let mut f = two();
        f.take(read(BROKEN), true);
        assert!(f.take(read(&[("a.json", &theme(&["Three"]))]), false));
        assert_eq!((names(&f), faults(&f)), (vec!["Three".into()], vec![]));
        f.take(read(BROKEN), true);
        // Back to the very text that was good before.
        assert!(f.take(read(&[("a.json", &theme(&["Three"]))]), false));
        assert_eq!(faults(&f), []);
    }

    #[test]
    fn the_same_fault_again_is_no_change() {
        let mut f = two();
        f.take(read(BROKEN), true);
        assert!(!f.take(read(BROKEN), false) && !f.in_doubt());
        assert!(!f.take(read(BROKEN), true));
        // Another one is, at the second look.
        let other = read(&[("a.json", "[")]);
        assert!(!f.take(other, false) && f.in_doubt());
        assert!(f.take(read(&[("a.json", "[")]), false));
    }

    #[test]
    fn an_empty_file_a_cut_one_and_one_without_themes_are_broken() {
        let whole = theme(&["One"]);
        for text in ["", "{}", r#"{"themes":[]}"#, &whole[..whole.len() / 2]] {
            let mut f = two();
            f.take(read(&[("a.json", text)]), true);
            assert_eq!(names(&f), ["One", "Two"], "{text}");
            assert_eq!(faults(&f), [("a.json".into(), true)], "{text}");
        }
        let mut f = two();
        let denied = std::io::Error::other("denied");
        f.take(vec![("a.json".into(), Err(denied))], true);
        assert_eq!(f.faults().next().unwrap().why, "denied");
    }

    #[test]
    fn a_half_typed_colour_is_not() {
        let mut f = two();
        let half = theme(&["One"]).replace("#101010", "#ff");
        assert!(f.take(read(&[("a.json", &half)]), false));
        assert_eq!((names(&f), faults(&f)), (vec!["One".into()], vec![]));
        let config = f.themes().next().unwrap().1.clone();
        super::super::own_colors::applied(&config);
    }

    #[test]
    fn a_theme_without_a_name_is_a_mistake() {
        for text in [r#"{"themes":[{}]}"#, &theme(&["One", " "])] {
            let mut f = two();
            f.take(read(&[("a.json", text)]), true);
            assert_eq!(names(&f), ["One", "Two"], "{text}");
            let why = &f.faults().next().unwrap().why;
            assert_eq!(why, "a theme in it has no name", "{text}");
        }
    }

    proptest::proptest! {
        /// A file being typed, or from someone else, holds anything at all.
        #[test]
        fn any_file_is_refused_or_can_be_shown(
            colors in proptest::collection::vec(
                (
                    proptest::sample::select(vec![
                        "background", "foreground", "primary.background", "danger.background",
                        "border", "table.head.background", "nonsense",
                    ]),
                    "#?[0-9a-fA-Fé]{0,9}|[a-z]{1,8}(-[0-9]{1,5})?(/[0-9]{0,4})?|.{0,6}",
                ),
                0..6,
            ),
            cut in proptest::option::weighted(0.2, 0usize..400),
        ) {
            let colors: serde_json::Map<_, _> = colors
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.into()))
                .collect();
            let text = serde_json::json!({
                "themes": [{"name": "M", "mode": "dark", "colors": colors}]
            })
            .to_string();
            let text: String = text.chars().take(cut.unwrap_or(usize::MAX)).collect();
            if let Ok(themes) = parse(&text) {
                for theme in &themes {
                    super::super::own_colors::applied(theme);
                }
            }
        }
    }

    /// The only theme of a file with these colours.
    fn colored(colors: &str) -> gpui_kit::component::theme::Theme {
        let text = format!(r##"{{"themes":[{{"name":"M","mode":"dark","colors":{colors}}}]}}"##);
        let mut f = ThemeFiles::default();
        f.take(read(&[("a.json", &text)]), true);
        let config = f.themes().next().unwrap().1.clone();
        super::super::own_colors::applied(&config)
    }

    /// The library takes the text colour, which is white on white with its own light button.
    #[test]
    fn a_theme_without_button_text_gets_one_that_can_be_read() {
        use super::super::{contrast, over};
        for colors in [
            r##"{"background":"#102030","foreground":"#f0f0f0"}"##,
            r##"{"background":"#102030","foreground":"#f0f0f0","primary.background":"#ffe066"}"##,
            r##"{"background":"#102030","foreground":"#f0f0f0","primary.background":"#203080","danger.background":"#ffb0b0"}"##,
            r##"{"foreground":"#f0f0f0","button.primary.background":"#ffffff"}"##,
        ] {
            let t = colored(colors);
            for (name, text, ground) in [
                ("primary", t.primary_foreground, t.primary),
                ("button", t.button_primary_foreground, t.button_primary),
                ("danger", t.danger_foreground, t.danger),
                ("warning", t.warning_foreground, t.warning),
                ("success", t.success_foreground, t.success),
                ("info", t.info_foreground, t.info),
            ] {
                let ground = t.background.blend(ground);
                let r = contrast(over(text, ground), over(ground, ground));
                assert!(r >= 4.5, "{name} in {colors}: {r:.2}");
            }
        }
    }

    #[test]
    fn button_text_a_theme_names_or_that_can_be_read_stays() {
        use super::super::over;
        let t = colored(r##"{"primary.background":"#ffffff","primary.foreground":"#eeeeee"}"##);
        assert_eq!(over(t.primary_foreground, t.primary).0, [0xee; 3]);
        let t = colored(r##"{"foreground":"#e0e0e0","primary.background":"#203080"}"##);
        assert_eq!(over(t.primary_foreground, t.primary).0, [0xe0; 3]);
    }

    #[test]
    fn a_theme_renamed_in_its_file_is_gone_under_its_old_name() {
        let mut f = two();
        assert!(f.take(read(&[("a.json", &theme(&["One", "Zwei"]))]), false));
        assert_eq!(names(&f), ["One", "Zwei"]);
    }

    /// The app tells by this whether a theme in use has to be drawn again.
    #[test]
    fn a_file_that_did_not_change_keeps_its_very_themes() {
        let mut f = two();
        let before = f.themes().next().unwrap().1.clone();
        let (a, b) = (theme(&["One", "Two"]), theme(&["Three"]));
        assert!(f.take(read(&[("a.json", &a), ("b.json", &b)]), false));
        assert!(Rc::ptr_eq(&before, f.themes().next().unwrap().1));
        assert!(!f.take(read(&[("a.json", &a), ("b.json", &b)]), true));
    }
}
