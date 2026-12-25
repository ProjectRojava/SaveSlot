//! Theming: the theme catalogue (built-in pastel and pixel themes plus the user's theme files),
//! light/dark selection, the app-wide control-radius rule (square for the pixel family, the one
//! exception to ADR-032 decision 3), and environment-tag colours (none/dev/staging/prod).
//!
//! Themes are gpui-component theme sets (JSON). SaveSlot keeps its own catalogue instead of the
//! component library's `ThemeRegistry`, whose directory reload drops themes loaded from code (ADR-014).

use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::theme::{Theme, ThemeConfig, ThemeMode, ThemeRegistry, ThemeSet};
use gpui_kit::{App, Global, Hsla, SharedString, Window, hsla, px};
use saveslot_core::EnvTag;
use saveslot_store::{
    DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, DEFAULT_PASTEL_HUE, PIXEL_DARK_THEME,
    PIXEL_LIGHT_THEME,
};
#[cfg(test)]
use saveslot_store::{PASTEL_DARK_THEME, PASTEL_LIGHT_THEME};

mod palette;
pub use palette::CONTROL_RADIUS;

/// Every theme the user can pick, and the theme files that could not be used.
pub struct ThemeCatalog {
    themes: Vec<Rc<ThemeConfig>>,
    /// Hue the two pastel themes (the first two entries) were generated from.
    pastel_hue: u16,
    /// One line per unusable file or theme, naming the file and why.
    pub problems: Vec<String>,
}

impl Global for ThemeCatalog {}

impl ThemeCatalog {
    /// The SaveSlot pastel themes (generated from `pastel_hue`), the pixel themes, the classic schemes,
    /// gpui-component's defaults, then the user's files in order. A name that is already taken is
    /// skipped (so a file cannot replace a built-in by reusing its name).
    pub fn build(
        files: Vec<(PathBuf, std::io::Result<String>)>,
        pastel_hue: u16,
        cx: &App,
    ) -> Self {
        let registry = ThemeRegistry::global(cx);
        let (base_light, base_dark) = (
            registry.default_light_theme().clone(),
            registry.default_dark_theme().clone(),
        );
        let mut c = Self {
            themes: Vec::new(),
            pastel_hue,
            problems: Vec::new(),
        };
        let built = |p: &palette::Palette| {
            let base = if p.dark { &base_dark } else { &base_light };
            p.to_config(base)
                .expect("a palette of valid hex colours maps onto the default theme (unit-tested)")
        };
        let pastels = [
            palette::pastel(pastel_hue, false),
            palette::pastel(pastel_hue, true),
        ];
        // After the pastel pair: `set_pastel_hue` rewrites slots 0 and 1 by index.
        let pixels = [palette::pixel(false), palette::pixel(true)];
        for p in pastels
            .iter()
            .chain(pixels.iter())
            .chain(palette::classics().iter())
        {
            c.add(built(p), None);
        }
        for t in [base_light, base_dark] {
            c.add(t, None);
        }
        for (path, read) in files {
            let shown = path.display();
            match read
                .map_err(|e| e.to_string())
                .and_then(|text| serde_json::from_str::<ThemeSet>(&text).map_err(|e| e.to_string()))
            {
                Ok(set) => {
                    for t in set.themes {
                        c.add(Rc::new(t), Some(&path));
                    }
                }
                Err(e) => c.problems.push(format!("{shown}: {e}")),
            }
        }
        c
    }

    /// Regenerate the pastel themes for another hue, keeping everything else.
    fn set_pastel_hue(&mut self, hue: u16, cx: &App) {
        let registry = ThemeRegistry::global(cx);
        for (i, dark) in [false, true].into_iter().enumerate() {
            let base = if dark {
                registry.default_dark_theme()
            } else {
                registry.default_light_theme()
            };
            if let (Some(slot), Some(theme)) = (
                self.themes.get_mut(i),
                palette::pastel(hue, dark).to_config(base),
            ) {
                *slot = theme;
            }
        }
        self.pastel_hue = hue;
    }

    fn add(&mut self, theme: Rc<ThemeConfig>, from: Option<&PathBuf>) {
        if self.themes.iter().any(|t| t.name == theme.name) {
            if let Some(path) = from {
                self.problems.push(format!(
                    "{}: a theme named \"{}\" already exists, this one is ignored",
                    path.display(),
                    theme.name
                ));
            }
            return;
        }
        self.themes.push(theme);
    }

    /// Names of the themes for one mode, in catalogue order.
    pub fn names(&self, dark: bool) -> Vec<SharedString> {
        self.themes
            .iter()
            .filter(|t| t.mode.is_dark() == dark)
            .map(|t| t.name.clone())
            .collect()
    }

    /// The theme called `name` for the mode, else the built-in default for that mode.
    pub fn resolve(&self, name: &str, dark: bool) -> Rc<ThemeConfig> {
        let fallback = if dark {
            DEFAULT_DARK_THEME
        } else {
            DEFAULT_LIGHT_THEME
        };
        [name, fallback]
            .into_iter()
            .find_map(|n| {
                self.themes
                    .iter()
                    .find(|t| t.name.as_ref() == n && t.mode.is_dark() == dark)
            })
            .cloned()
            .expect("the built-in themes include both defaults (checked by a unit test)")
    }
}

/// (Re)read the user's theme files into the catalogue. Returns the problems found.
pub fn reload_catalog(cx: &mut App) -> Vec<String> {
    let (files, hue) = cx
        .try_global::<crate::state::AppState>()
        .map(|s| {
            (
                s.store.read_theme_files(),
                s.settings.user.general.pastel_hue,
            )
        })
        .unwrap_or_else(|| (Vec::new(), DEFAULT_PASTEL_HUE));
    let catalog = ThemeCatalog::build(files, hue, cx);
    let problems = catalog.problems.clone();
    cx.set_global(catalog);
    problems
}

fn catalog(cx: &mut App) -> &ThemeCatalog {
    if !cx.has_global::<ThemeCatalog>() {
        reload_catalog(cx);
    }
    cx.global::<ThemeCatalog>()
}

/// The mode to start in: an explicit choice wins, otherwise the remembered toggle, otherwise (None)
/// the operating system's appearance.
pub fn initial_dark(choice: saveslot_store::ThemeChoice, remembered: Option<bool>) -> Option<bool> {
    match choice {
        saveslot_store::ThemeChoice::Light => Some(false),
        saveslot_store::ThemeChoice::Dark => Some(true),
        saveslot_store::ThemeChoice::System => remembered,
    }
}

/// Interface font size at 100 %: a desktop tool's density (ADR-032); the rem every component and
/// the `ui::text` scale are sized in.
pub const BASE_FONT_PX: f32 = 14.0;

/// Scale the interface (`percent` of the default size) through the theme's base font size, which
/// the window root turns into the rem size every frame. Components sized in rems follow; the few
/// fixed-pixel labels do not.
pub fn apply_ui_scale(cx: &mut App, percent: u32) {
    let k = percent.clamp(100, 200) as f32 / 100.0;
    let t = Theme::global_mut(cx);
    t.font_size = gpui_kit::px(BASE_FONT_PX * k);
    t.mono_font_size = gpui_kit::px(13.0 * k);
    cx.refresh_windows();
}

/// Start in the saved mode, or follow the OS appearance when there is none (`System` without a
/// remembered toggle). GPUI exposes the appearance via `Window::appearance` (ADR-002).
pub fn init_theme(window: &mut Window, saved_dark: Option<bool>, cx: &mut App) {
    let dark = saved_dark.unwrap_or_else(|| {
        matches!(
            window.appearance(),
            gpui_kit::WindowAppearance::Dark | gpui_kit::WindowAppearance::VibrantDark
        )
    });
    set_dark(dark, cx);
}

/// Whether `name` is one of the two built-in pixel themes. A user file cannot take these names
/// (the catalogue refuses taken names), so the name alone identifies the built-in.
pub fn is_pixel_name(name: &str) -> bool {
    name == PIXEL_LIGHT_THEME || name == PIXEL_DARK_THEME
}

/// Whether the live theme is a pixel theme.
pub fn is_pixel(cx: &App) -> bool {
    is_pixel_name(Theme::global(cx).theme_name())
}

/// Draw the pixel icon set while a pixel theme is live, for SaveSlot's icons and the library's.
/// The answer follows the live theme on every draw; `set_dark` refreshes the windows after a theme
/// change, so icons switch without a restart.
pub fn install_icon_resolver(cx: &mut App) {
    gpui_kit::component::set_icon_resolver(cx, |path, cx| {
        if is_pixel(cx) {
            crate::assets::pixel_icon_path(path)
        } else {
            None
        }
    });
}

/// Whether SaveSlot's own labels use the pixel font: a pixel theme, unless the user asked for the
/// regular font. Without `AppState` it is the setting's default, as in [`set_dark`].
pub fn pixel_labels(cx: &App) -> bool {
    is_pixel(cx)
        && cx
            .try_global::<crate::state::AppState>()
            .is_none_or(|s| !s.settings.user.general.regular_label_font)
}

pub fn is_dark(cx: &App) -> bool {
    Theme::global(cx).mode.is_dark()
}

/// Switch to light or dark, using the themes named in the settings for each mode.
pub fn set_dark(dark: bool, cx: &mut App) {
    let (light_name, dark_name, hue, pct) = cx
        .try_global::<crate::state::AppState>()
        .map(|s| {
            let g = &s.settings.user.general;
            (
                g.light_theme.clone(),
                g.dark_theme.clone(),
                g.pastel_hue,
                g.ui_font_percent,
            )
        })
        .unwrap_or_else(|| {
            (
                DEFAULT_LIGHT_THEME.into(),
                DEFAULT_DARK_THEME.into(),
                DEFAULT_PASTEL_HUE,
                100,
            )
        });
    if catalog(cx).pastel_hue != hue {
        let mut c = cx.remove_global::<ThemeCatalog>();
        c.set_pastel_hue(hue, cx);
        cx.set_global(c);
    }
    let c = catalog(cx);
    let (light, dark_theme) = (c.resolve(&light_name, false), c.resolve(&dark_name, true));
    if !cx.has_global::<Theme>() {
        // `Theme::change` creates the global on first use.
        Theme::change(ThemeMode::Light, None, cx);
    }
    {
        let t = Theme::global_mut(cx);
        t.light_theme = light;
        t.dark_theme = dark_theme;
    }
    // Loads the chosen mode's theme (colours, fonts, radius) even when the mode is unchanged.
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    // One corner radius for every control, whatever a theme file says (ADR-032): small rounding on
    // buttons, inputs and popovers; `radius_full` follows `radius`. The pixel themes are square.
    // The window stays square.
    let r = if is_pixel(cx) {
        px(0.)
    } else {
        px(f32::from(CONTROL_RADIUS))
    };
    Theme::update(cx, |t| {
        t.radius = r;
        t.radius_lg = r;
        t.window_radius = px(0.);
    });
    // Loading a theme resets the base font size: put the user's scale back.
    apply_ui_scale(cx, pct);
}

/// Flip light/dark. Returns the new mode.
pub fn toggle(cx: &mut App) -> bool {
    let dark = !is_dark(cx);
    set_dark(dark, cx);
    dark
}

/// Environment-tag colour. `None` has no colour.
pub fn env_color(tag: EnvTag, dark: bool) -> Option<Hsla> {
    if let EnvTag::Custom([r, g, b]) = tag {
        return Some(gpui_kit::rgb(u32::from_be_bytes([0, r, g, b])).into());
    }
    // (hue, saturation, lightness light, lightness dark)
    let (h, s, l_light, l_dark) = match tag {
        EnvTag::None | EnvTag::Custom(_) => return None,
        // Pastel, to match the built-in themes; still clearly green / amber / red.
        EnvTag::Dev => (0.40, 0.45, 0.55, 0.76),
        EnvTag::Staging => (0.10, 0.75, 0.60, 0.78),
        EnvTag::Prod => (0.98, 0.70, 0.62, 0.78),
    };
    Some(hsla(h, s, if dark { l_dark } else { l_light }, 1.0))
}

/// The colour of a folder without an environment tag, by its place among all folders, so
/// neighbours differ. Cool hues only: red, amber and green mean prod, staging and dev.
pub fn folder_color(index: usize, dark: bool) -> Hsla {
    const HUES: [f32; 5] = [0.58, 0.76, 0.49, 0.88, 0.66];
    hsla(
        HUES[index % HUES.len()],
        0.65,
        if dark { 0.72 } else { 0.48 },
        1.0,
    )
}

pub fn env_label(tag: EnvTag) -> &'static str {
    match tag {
        EnvTag::None => "none",
        EnvTag::Custom(_) => "custom",
        EnvTag::Dev => "dev",
        EnvTag::Staging => "staging",
        EnvTag::Prod => "prod",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog(files: Vec<(PathBuf, std::io::Result<String>)>) -> ThemeCatalog {
        let cx = gpui_kit::TestAppContext::single();
        cx.update(|cx| {
            gpui_kit::component::init(cx);
            ThemeCatalog::build(files, DEFAULT_PASTEL_HUE, cx)
        })
    }

    #[test]
    fn the_classic_themes_are_in_the_catalogue_for_their_mode() {
        let c = catalog(Vec::new());
        for (name, dark) in [
            ("Nord", true),
            ("Solarized Light", false),
            ("Catppuccin Mocha", true),
        ] {
            assert!(c.names(dark).iter().any(|n| n.as_ref() == name), "{name}");
            assert_eq!(c.resolve(name, dark).name.as_ref(), name);
        }
    }

    #[test]
    fn changing_the_pastel_hue_regenerates_only_the_pastel_themes() {
        let cx = gpui_kit::TestAppContext::single();
        cx.update(|cx| {
            gpui_kit::component::init(cx);
            let mut c = ThemeCatalog::build(Vec::new(), DEFAULT_PASTEL_HUE, cx);
            let primary = |c: &ThemeCatalog, name: &str, dark: bool| {
                c.resolve(name, dark).colors.primary.clone()
            };
            let before = primary(&c, PASTEL_DARK_THEME, true);
            let nord = primary(&c, "Nord", true);
            let pixel_primary = primary(&c, PIXEL_DARK_THEME, true);
            c.set_pastel_hue(120, cx);
            assert_ne!(primary(&c, PASTEL_DARK_THEME, true), before);
            assert_eq!(primary(&c, "Nord", true), nord);
            assert_eq!(
                c.names(true).len(),
                ThemeCatalog::build(Vec::new(), 120, cx).names(true).len()
            );
            assert_eq!(primary(&c, PIXEL_DARK_THEME, true), pixel_primary);
        });
    }

    #[test]
    fn the_default_themes_are_pixel_the_pastel_ones_keep_the_control_radius_and_both_cover_both_modes()
     {
        let c = catalog(Vec::new());
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        assert_eq!(
            (DEFAULT_LIGHT_THEME, DEFAULT_DARK_THEME),
            (PIXEL_LIGHT_THEME, PIXEL_DARK_THEME)
        );
        for (name, dark) in [
            (DEFAULT_LIGHT_THEME, false),
            (DEFAULT_DARK_THEME, true),
            (PASTEL_LIGHT_THEME, false),
            (PASTEL_DARK_THEME, true),
        ] {
            let t = c.resolve(name, dark);
            assert_eq!(t.name.as_ref(), name);
            assert_eq!(t.mode.is_dark(), dark);
            let radius = if is_pixel_name(name) {
                0
            } else {
                CONTROL_RADIUS
            };
            assert_eq!(
                (t.radius, t.radius_lg, t.window_radius),
                (Some(radius.into()), Some(radius.into()), Some(0))
            );
            // Each built-in brings its own syntax colours, so switching modes never keeps the
            // other mode's highlighting.
            assert!(t.highlight.is_some());
        }
    }

    #[test]
    fn the_pixel_themes_are_square_and_the_rest_keep_the_control_radius() {
        let c = catalog(Vec::new());
        let radii = |name: &str, dark: bool| {
            let t = c.resolve(name, dark);
            (t.radius, t.radius_lg, t.window_radius)
        };
        let square = (Some(0), Some(0), Some(0));
        let round = (
            Some(CONTROL_RADIUS.into()),
            Some(CONTROL_RADIUS.into()),
            Some(0),
        );
        assert_eq!(radii(PIXEL_DARK_THEME, true), square);
        assert_eq!(radii(PIXEL_LIGHT_THEME, false), square);
        assert_eq!(radii("Nord", true), round);
        assert_eq!(radii(PASTEL_DARK_THEME, true), round);
        assert_eq!(radii(PASTEL_LIGHT_THEME, false), round);
    }

    #[test]
    fn a_user_file_cannot_claim_a_pixel_name() {
        let clash = format!(
            r##"{{"name":"X","themes":[{{"name":"{PIXEL_DARK_THEME}","mode":"dark","colors":{{"background":"#123456"}}}}]}}"##
        );
        let c = catalog(vec![(PathBuf::from("clash.json"), Ok(clash))]);
        assert_eq!(c.problems.len(), 1, "{:?}", c.problems);
        let bg = c.resolve(PIXEL_DARK_THEME, true).colors.background.clone();
        assert_ne!(bg.map(|b| b.to_lowercase()).as_deref(), Some("#123456"));
    }

    #[test]
    fn is_pixel_name_matches_only_the_two_built_ins() {
        assert!(is_pixel_name(PIXEL_DARK_THEME) && is_pixel_name(PIXEL_LIGHT_THEME));
        for n in [
            PASTEL_DARK_THEME,
            PASTEL_LIGHT_THEME,
            "Nord",
            "SaveSlot Pixel Dark (copy)",
            "",
        ] {
            assert!(!is_pixel_name(n), "{n:?}");
        }
    }

    #[test]
    fn an_unknown_or_wrong_mode_name_falls_back_to_the_built_in_default() {
        let c = catalog(Vec::new());
        assert_eq!(
            c.resolve("No such theme", true).name.as_ref(),
            DEFAULT_DARK_THEME
        );
        assert_eq!(
            c.resolve(DEFAULT_DARK_THEME, false).name.as_ref(),
            DEFAULT_LIGHT_THEME
        );
    }

    #[test]
    fn user_theme_files_are_added_and_bad_ones_are_reported_not_fatal() {
        let ok = r##"{"name":"Mine","themes":[{"name":"Mine Dark","mode":"dark","colors":{"background":"#101010"}}]}"##;
        let clash = format!(
            r##"{{"name":"X","themes":[{{"name":"{DEFAULT_DARK_THEME}","mode":"dark","colors":{{}}}}]}}"##
        );
        let c = catalog(vec![
            (PathBuf::from("mine.json"), Ok(ok.into())),
            (PathBuf::from("broken.json"), Ok("{ not json".into())),
            (PathBuf::from("clash.json"), Ok(clash)),
            (
                PathBuf::from("unreadable.json"),
                Err(std::io::Error::other("denied")),
            ),
        ]);
        assert!(c.names(true).iter().any(|n| n.as_ref() == "Mine Dark"));
        assert!(!c.names(false).iter().any(|n| n.as_ref() == "Mine Dark"));
        assert_eq!(c.problems.len(), 3, "{:?}", c.problems);
        assert!(c.problems.iter().any(|p| p.starts_with("broken.json")));
        assert!(
            c.problems
                .iter()
                .any(|p| p.starts_with("clash.json") && p.contains("already exists"))
        );
        assert!(
            c.problems
                .iter()
                .any(|p| p.starts_with("unreadable.json") && p.contains("denied"))
        );
        // The built-in keeps its name: the file did not replace it.
        assert!(c.resolve(DEFAULT_DARK_THEME, true).highlight.is_some());
    }

    #[test]
    fn an_explicit_theme_choice_beats_the_remembered_toggle() {
        use saveslot_store::ThemeChoice::*;
        assert_eq!(initial_dark(Dark, Some(false)), Some(true));
        assert_eq!(initial_dark(Light, Some(true)), Some(false));
        assert_eq!(initial_dark(System, Some(true)), Some(true));
        assert_eq!(initial_dark(System, None), None);
    }

    #[test]
    fn none_has_no_colour_others_do() {
        assert!(env_color(EnvTag::None, false).is_none());
        for t in [EnvTag::Dev, EnvTag::Staging, EnvTag::Prod] {
            assert!(env_color(t, false).is_some());
            assert_ne!(env_color(t, false), env_color(t, true));
        }
    }
}
