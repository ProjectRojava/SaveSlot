//! The user's own SQL colours on top of a theme (ADR-103). The catalogue never holds them: they are
//! laid over a theme's config just before it is used, by the app and by the preview in Settings.

use std::rc::Rc;

use gpui_kit::component::highlighter::HighlightThemeStyle;
use gpui_kit::component::theme::{Theme, ThemeConfig};
use gpui_kit::{HighlightStyle, Hsla, Rgba, rgb};
use saveslot_store::{PartColors, Rgb, SqlPart};
use serde_json::{Map, Value, json};

/// What the theme calls the colours of a part. `error` is none of them: it stands beside `syntax`.
fn names(part: SqlPart) -> &'static [&'static str] {
    match part {
        SqlPart::Keyword => &["keyword"],
        SqlPart::Table => &["type", "enum", "constructor"],
        SqlPart::Column => &["property"],
        SqlPart::Alias => &["variable"],
        SqlPart::Function => &["function"],
        SqlPart::String => &["string"],
        SqlPart::Number => &["number"],
        SqlPart::Comment => &["comment", "comment_doc"],
        SqlPart::Parameter => &["variable.special"],
        SqlPart::Error => &[],
    }
}

/// `theme` with the user's colours. `library` is the UI library's default theme of the same mode: a
/// theme without editor colours gets its, since the library would keep the ones of the theme before.
pub(crate) fn with_own_colors(
    theme: &Rc<ThemeConfig>,
    library: &ThemeConfig,
    own: &PartColors,
) -> Rc<ThemeConfig> {
    if theme.highlight.is_some() && own.is_empty() {
        return theme.clone();
    }
    let mut out = ThemeConfig::clone(theme);
    let style = theme.highlight.as_ref().or(library.highlight.as_ref());
    out.highlight = style.map(|s| colored(s, own).unwrap_or_else(|| s.clone()));
    Rc::new(out)
}

/// Through JSON, as a palette becomes a theme: the library keeps these fields to itself.
fn colored(style: &HighlightThemeStyle, own: &PartColors) -> Option<HighlightThemeStyle> {
    if own.is_empty() {
        return Some(style.clone());
    }
    let mut v = serde_json::to_value(style).ok()?;
    let all = v.as_object_mut()?;
    if let Some(color) = own.get(&SqlPart::Error) {
        all.insert("error".into(), json!(color.to_string()));
        // The library makes the box of a message from the colour if the theme has none for it.
        all.remove("error.background");
        all.remove("error.border");
    }
    let syntax = all
        .entry("syntax")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()?;
    // The library takes `variable` for a missing `variable.special`. Written out first, a colour for
    // the one does not reach the other, and a name that gets a colour keeps its weight and slant.
    for name in SqlPart::ALL.into_iter().flat_map(names) {
        if syntax.get(*name).is_none_or(Value::is_null)
            && let Some((parent, _)) = name.split_once(['.', '_'])
            && let Some(inherited) = syntax.get(parent).cloned()
        {
            syntax.insert((*name).into(), inherited);
        }
    }
    for (part, color) in own {
        for name in names(*part) {
            let entry = syntax.entry(*name).or_insert(Value::Null);
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            entry
                .as_object_mut()?
                .insert("color".into(), json!(color.to_string()));
        }
    }
    serde_json::from_value(v).ok()
}

/// The library's theme for a config, with everything the config leaves out filled in.
pub(crate) fn applied(config: &Rc<ThemeConfig>) -> Theme {
    let mut theme = Theme::default();
    theme.apply_config(config);
    theme
}

/// The colour a part of SQL has in a theme.
pub(crate) fn part_color(theme: &Theme, part: SqlPart) -> Rgb {
    let style = &theme.highlight_theme.style;
    let color = match names(part) {
        // The library shows only the live theme's.
        [] => serde_json::to_value(&style.status)
            .ok()
            .and_then(|v| serde_json::from_value(v.get("error")?.clone()).ok())
            .unwrap_or(theme.red),
        [name, ..] => style
            .syntax
            .style(name)
            .and_then(|s| s.color)
            .unwrap_or(theme.foreground),
    };
    over(color, theme.background)
}

/// How a part of SQL is drawn in a theme: its colour, weight and slant.
pub(crate) fn part_style(theme: &Theme, part: SqlPart) -> HighlightStyle {
    let Rgb([r, g, b]) = part_color(theme, part);
    let own = names(part).first();
    HighlightStyle {
        color: Some(rgb(u32::from_be_bytes([0, r, g, b])).into()),
        ..own
            .and_then(|name| theme.highlight_theme.style.syntax.style(name))
            .unwrap_or_default()
    }
}

/// What the SQL editor is drawn on. The library keeps its own function for it to itself.
pub(crate) fn editor_background(theme: &Theme) -> Hsla {
    let color = theme.highlight_theme.style.editor_background;
    theme
        .background
        .blend(color.unwrap_or_else(|| theme.input_background()))
}

/// A colour as it looks on an opaque background.
pub(crate) fn over(color: Hsla, background: Hsla) -> Rgb {
    let c = Rgba::from(background.blend(color));
    Rgb([c.r, c.g, c.b].map(|v| (v * 255.0).round() as u8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query_tab::language::THEME_NAMES;
    use gpui_kit::component::theme::ThemeRegistry;
    use saveslot_store::DEFAULT_PASTEL_HUE;

    const OWN: Rgb = Rgb([1, 2, 3]);

    /// A theme of the catalogue and the library's default of its mode.
    fn theme(name: &str, dark: bool) -> (Rc<ThemeConfig>, Rc<ThemeConfig>) {
        let cx = gpui_kit::TestAppContext::single();
        cx.update(|cx| {
            gpui_kit::component::init(cx);
            let library = ThemeRegistry::global(cx).default_dark_theme().clone();
            let c = super::super::ThemeCatalog::build(Default::default(), DEFAULT_PASTEL_HUE, cx);
            (c.resolve(name, dark), library)
        })
    }

    fn file_theme(highlight: &str) -> Rc<ThemeConfig> {
        let text = format!(
            r##"{{"name":"Mine","mode":"dark","colors":{{"background":"#101010"}}{highlight}}}"##
        );
        Rc::new(serde_json::from_str(&text).unwrap())
    }

    fn own(parts: &[SqlPart]) -> PartColors {
        parts.iter().map(|p| (*p, OWN)).collect()
    }

    /// Every syntax colour by its name, as it is drawn.
    fn styles(theme: &Theme) -> Vec<(String, Option<gpui_kit::HighlightStyle>)> {
        let all = serde_json::to_value(&theme.highlight_theme.style.syntax).unwrap();
        let mut names: Vec<String> = all.as_object().unwrap().keys().cloned().collect();
        names.sort();
        names
            .into_iter()
            .map(|n| (n.clone(), theme.highlight_theme.style.syntax.style(&n)))
            .collect()
    }

    #[test]
    fn an_own_colour_changes_only_its_part() {
        let (nord, library) = theme("Nord", true);
        let before = applied(&nord);
        for part in SqlPart::ALL {
            let after = applied(&with_own_colors(&nord, &library, &own(&[part])));
            for other in SqlPart::ALL {
                let want = if other == part {
                    OWN
                } else {
                    part_color(&before, other)
                };
                assert_eq!(part_color(&after, other), want, "{part:?} on {other:?}");
            }
            for ((name, a), (_, b)) in styles(&before).into_iter().zip(styles(&after)) {
                let (a, b) = (a.unwrap_or_default(), b.unwrap_or_default());
                if names(part).contains(&name.as_str()) {
                    assert_eq!(
                        (a.font_weight, a.font_style),
                        (b.font_weight, b.font_style),
                        "{name}"
                    );
                } else {
                    let hex = |c: Option<Hsla>| c.map(|c| over(c, before.background));
                    assert_eq!(hex(a.color), hex(b.color), "{part:?} on {name}");
                }
            }
        }
    }

    /// A theme file seldom has every name; the library then takes `variable` for `variable.special`.
    #[test]
    fn a_name_the_theme_leaves_out_does_not_take_the_colour_of_another_part() {
        let mine = file_theme(
            r##","highlight":{"syntax":{"variable":{"color":"#aabbcc","font_weight":700},"comment":{"color":"#112233","font_style":"italic"}}}"##,
        );
        let (_, library) = theme("Nord", true);
        let alias = applied(&with_own_colors(&mine, &library, &own(&[SqlPart::Alias])));
        assert_eq!(part_color(&alias, SqlPart::Alias), OWN);
        assert_eq!(
            part_color(&alias, SqlPart::Parameter),
            Rgb([0xaa, 0xbb, 0xcc])
        );
        let all = applied(&with_own_colors(&mine, &library, &own(&SqlPart::ALL)));
        let style = |n: &str| all.highlight_theme.style.syntax.style(n).unwrap();
        assert_eq!(
            style("variable.special").font_weight,
            Some(gpui_kit::FontWeight(700.))
        );
        assert_eq!(
            style("comment.doc").font_style,
            Some(gpui_kit::FontStyle::Italic)
        );
        for part in SqlPart::ALL {
            assert_eq!(part_color(&all, part), OWN, "{part:?}");
        }
    }

    #[test]
    fn an_own_comment_colour_reaches_documentation_comments() {
        let mine = file_theme(
            r##","highlight":{"syntax":{"comment":{"color":"#111111"},"comment_doc":{"color":"#222222","font_weight":700}}}"##,
        );
        let (_, library) = theme("Nord", true);
        let t = applied(&with_own_colors(&mine, &library, &own(&[SqlPart::Comment])));
        let doc = t.highlight_theme.style.syntax.style("comment.doc").unwrap();
        assert_eq!(over(doc.color.unwrap(), t.background), OWN);
        assert_eq!(doc.font_weight, Some(gpui_kit::FontWeight(700.)));
    }

    /// The box of a message has the theme's error colours too; they would not go with the user's.
    #[test]
    fn an_own_error_colour_makes_the_box_of_its_messages() {
        let mine = file_theme(
            r##","highlight":{"error":"#ff0000","error.background":"#00ff00","error.border":"#0000ff","syntax":{}}"##,
        );
        let (_, library) = theme("Nord", true);
        let t = applied(&with_own_colors(&mine, &library, &own(&[SqlPart::Error])));
        let status = serde_json::to_value(&t.highlight_theme.style.status).unwrap();
        assert!(status["error.background"].is_null() && status["error.border"].is_null());
        assert_eq!(part_color(&t, SqlPart::Error), OWN);
    }

    #[test]
    fn the_table_covers_every_kind_the_analysis_knows() {
        for name in THEME_NAMES.into_iter().filter(|n| *n != "hint") {
            let parts: Vec<SqlPart> = SqlPart::ALL
                .into_iter()
                .filter(|p| names(*p).contains(&name))
                .collect();
            assert_eq!(parts.len(), 1, "{name}: {parts:?}");
        }
    }

    #[test]
    fn a_theme_without_editor_colours_gets_the_librarys() {
        let (_, library) = theme("Nord", true);
        let plain = applied(&with_own_colors(
            &file_theme(""),
            &library,
            &PartColors::new(),
        ));
        assert_eq!(
            plain.highlight_theme.style,
            *library.highlight.as_ref().unwrap()
        );
        assert_eq!(over(plain.background, plain.background), Rgb([16; 3]));
    }
}
