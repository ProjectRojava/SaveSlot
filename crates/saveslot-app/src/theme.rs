//! Theming: the theme catalogue (built-in pastel and pixel themes plus the user's theme files),
//! light/dark selection, the app-wide control-radius rule (square for the pixel family, the one
//! exception to ADR-032 decision 3), and environment-tag colours (none/dev/staging/prod).
//!
//! Themes are gpui-component theme sets (JSON). SaveSlot keeps its own catalogue instead of the
//! component library's `ThemeRegistry`, whose directory reload drops themes loaded from code (ADR-014).

use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::theme::{ActiveTheme as _, Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use gpui_kit::{App, Global, Hsla, SharedString, Window, hsla, px};
use saveslot_core::EnvTag;
use saveslot_store::{
    DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME, DEFAULT_PASTEL_HUE, EditorColors,
    HIGH_CONTRAST_DARK_THEME, HIGH_CONTRAST_LIGHT_THEME, PIXEL_DARK_THEME, PIXEL_LIGHT_THEME,
};
#[cfg(test)]
use saveslot_store::{PASTEL_DARK_THEME, PASTEL_LIGHT_THEME};

use crate::i18n::t;

mod files;
mod own_colors;
mod palette;
use files::{Fault, ThemeFiles};
pub(crate) use files::{ReadFiles, check_file};
pub(crate) use own_colors::{applied, editor_background, over, part_color, part_style};
pub use palette::CONTROL_RADIUS;
pub(crate) use palette::contrast;
#[cfg(test)]
pub(crate) use palette::tests::high as high_contrast_for_test;

/// Contrast of text that reads well (WCAG AA).
pub(crate) const READABLE: f64 = 4.5;

/// Every theme the user can pick, and the theme files that could not be used.
pub struct ThemeCatalog {
    themes: Vec<Rc<ThemeConfig>>,
    /// How many of them, at the front, are SaveSlot's own; the rest are the user's.
    built_in: usize,
    files: ThemeFiles,
    /// Hue the two pastel themes (the first two entries) were generated from.
    pastel_hue: u16,
    plain: Plain,
    /// One line per unusable file or theme, naming the file and why.
    pub problems: Vec<String>,
}

/// What a theme gets that does not set it: the library would keep what the theme before set.
struct Plain {
    font: SharedString,
    mono_font: SharedString,
    shadow: bool,
}

impl Plain {
    /// As the library starts with; it has looked for an installed font by then.
    fn of(theme: &Theme) -> Self {
        Self {
            font: theme.font_family.clone(),
            mono_font: theme.mono_font_family.clone(),
            shadow: theme.shadow,
        }
    }
}

impl Global for ThemeCatalog {}

impl ThemeCatalog {
    /// The SaveSlot pastel themes (generated from `pastel_hue`), the pixel themes, the classic schemes,
    /// gpui-component's defaults, then the user's files in order. A name that is already taken is
    /// skipped (so a file cannot replace a built-in by reusing its name).
    pub(crate) fn build(files: ThemeFiles, pastel_hue: u16, cx: &App) -> Self {
        let registry = ThemeRegistry::global(cx);
        let (base_light, base_dark) = (
            registry.default_light_theme().clone(),
            registry.default_dark_theme().clone(),
        );
        let mut c = Self {
            themes: Vec::new(),
            built_in: 0,
            files,
            pastel_hue,
            // Built before the first theme is applied.
            plain: cx
                .try_global::<Theme>()
                .map_or_else(|| Plain::of(&Theme::default()), Plain::of),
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
        let fixed = [
            palette::pixel(false),
            palette::pixel(true),
            palette::high_contrast(false),
            palette::high_contrast(true),
        ];
        for p in pastels
            .iter()
            .chain(fixed.iter())
            .chain(palette::classics().iter())
        {
            c.add(built(p));
        }
        for t in [base_light, base_dark] {
            c.add(t);
        }
        c.built_in = c.themes.len();
        c.add_files();
        c
    }

    /// Puts the themes of the user's files after the built-in ones, in place of those before.
    fn add_files(&mut self) {
        self.themes.truncate(self.built_in);
        self.problems = self
            .files
            .faults()
            .map(|f| {
                let (file, why) = (file_name(&f.path), f.why.as_str());
                if f.kept {
                    t!("theme-file-kept", file = file, why = why).to_string()
                } else {
                    t!("theme-file-unused", file = file, why = why).to_string()
                }
            })
            .collect();
        let files = std::mem::take(&mut self.files);
        for (path, theme) in files.themes() {
            if !self.add(theme.clone()) {
                let why = format!(
                    "a theme named \"{}\" already exists, this one is ignored",
                    theme.name
                );
                self.problems
                    .push(t!("theme-file-unused", file = file_name(path), why = why).to_string());
            }
        }
        self.files = files;
    }

    /// The theme files that cannot be used as they are now.
    pub(crate) fn faults(&self) -> impl Iterator<Item = &Fault> {
        self.files.faults()
    }

    /// Whether a theme file has to be looked at again, also if nothing reports a change.
    pub(crate) fn in_doubt(&self) -> bool {
        self.files.in_doubt()
    }

    /// Whether there is no theme called `name` for the mode, so that [`Self::resolve`] falls back.
    pub(crate) fn missing(&self, name: &str, dark: bool) -> bool {
        self.resolve(name, dark).name != name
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

    /// False when the name is taken.
    fn add(&mut self, theme: Rc<ThemeConfig>) -> bool {
        let free = self.themes.iter().all(|t| t.name != theme.name);
        if free {
            self.themes.push(theme);
        }
        free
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

/// A theme file as it is named to the user: the folder is known.
pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Reads the user's theme files for the first time.
fn load_catalog(cx: &mut App) {
    let state = cx.try_global::<crate::state::AppState>();
    let (read, hue) = state.map_or((Vec::new(), DEFAULT_PASTEL_HUE), |s| {
        let hue = s.settings.user.general.pastel_hue;
        (s.store.read_theme_files(), hue)
    });
    let mut files = ThemeFiles::default();
    files.take(read, true);
    let catalog = ThemeCatalog::build(files, hue, cx);
    cx.set_global(catalog);
}

/// The name of the theme chosen for a mode.
pub(crate) fn chosen(dark: bool, cx: &App) -> String {
    let user = cx.try_global::<crate::state::AppState>();
    let general = user.map(|s| &s.settings.user.general);
    match (general, dark) {
        (Some(g), true) => g.dark_theme.clone(),
        (Some(g), false) => g.light_theme.clone(),
        (None, true) => DEFAULT_DARK_THEME.into(),
        (None, false) => DEFAULT_LIGHT_THEME.into(),
    }
}

/// Takes in what is in the themes folder now, and applies the theme in use again if it is another
/// one now. A file that is broken or gone counts only if it still is at the next look, unless
/// `at_once`.
pub(crate) fn take_files(read: ReadFiles, at_once: bool, cx: &mut App) {
    let dark = is_dark(cx);
    let name = chosen(dark, cx);
    let before = catalog(cx).resolve(&name, dark);
    let catalog = cx.global_mut::<ThemeCatalog>();
    if !catalog.files.take(read, at_once) {
        return;
    }
    catalog.add_files();
    if !Rc::ptr_eq(&before, &catalog.resolve(&name, dark)) {
        set_dark(dark, cx);
    }
}

fn catalog(cx: &mut App) -> &ThemeCatalog {
    if !cx.has_global::<ThemeCatalog>() {
        load_catalog(cx);
    }
    cx.global::<ThemeCatalog>()
}

/// The mode a choice stands for; `None` is the operating system's.
pub fn initial_dark(choice: saveslot_store::ThemeChoice) -> Option<bool> {
    match choice {
        saveslot_store::ThemeChoice::Light => Some(false),
        saveslot_store::ThemeChoice::Dark => Some(true),
        saveslot_store::ThemeChoice::System => None,
    }
}

/// The system's mode when it was last looked at.
struct SystemDark(bool);

impl Global for SystemDark {}

fn system_dark(window: &Window) -> bool {
    matches!(
        window.appearance(),
        gpui_kit::WindowAppearance::Dark | gpui_kit::WindowAppearance::VibrantDark
    )
}

/// The window reports another appearance: take the system's mode if the user chose to follow it.
pub fn follow_system(window: &Window, cx: &mut App) {
    system_changed(system_dark(window), cx);
}

/// A report without a change of mode (there are kinds of light) leaves a switch by the user alone.
pub(crate) fn system_changed(dark: bool, cx: &mut App) {
    let same = cx.try_global::<SystemDark>().is_some_and(|d| d.0 == dark);
    cx.set_global(SystemDark(dark));
    let follows = cx
        .try_global::<crate::state::AppState>()
        .is_some_and(|s| s.settings.user.general.theme == saveslot_store::ThemeChoice::System);
    if follows && !same {
        set_dark(dark, cx);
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

/// Start in the chosen mode, or in the system's when there is none. GPUI exposes that one via
/// `Window::appearance` (ADR-002).
pub fn init_theme(window: &mut Window, chosen: Option<bool>, cx: &mut App) {
    let system = system_dark(window);
    cx.set_global(SystemDark(system));
    set_dark(chosen.unwrap_or(system), cx);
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

/// Whether the live theme is a high-contrast one. By name, as [`is_pixel_name`].
pub fn is_high_contrast(cx: &App) -> bool {
    let name = Theme::global(cx).theme_name();
    name == HIGH_CONTRAST_LIGHT_THEME || name == HIGH_CONTRAST_DARK_THEME
}

/// Which shade of a colour the app chooses itself reads on the live theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shade {
    Light,
    Dark,
    HighLight,
    HighDark,
}

impl Shade {
    pub(crate) fn of(cx: &App) -> Self {
        match (is_dark(cx), is_high_contrast(cx)) {
            (false, false) => Shade::Light,
            (true, false) => Shade::Dark,
            (false, true) => Shade::HighLight,
            (true, true) => Shade::HighDark,
        }
    }
}

/// A background tinted with `color`, for something with text on it. Every such tint comes from
/// here: on the high-contrast themes it is weak enough for all text to read at 7:1 (ADR-103).
pub fn tint(color: Hsla, strength: f32, cx: &App) -> Hsla {
    tint_on(cx.theme().background, color, strength, Shade::of(cx))
}

/// Opaque on high contrast: tints lie on each other (a badge on a selected row), and together they
/// would be too strong.
pub(crate) fn tint_on(background: Hsla, color: Hsla, strength: f32, shade: Shade) -> Hsla {
    let most = match shade {
        Shade::Light | Shade::Dark => return color.opacity(strength),
        Shade::HighLight => 0.12,
        Shade::HighDark => 0.15,
    };
    background.blend(color.opacity(strength.min(most)))
}

/// The colour of a border or line that is fainter than `color`. In full on high contrast, where a
/// faint one would be hard to see.
pub fn edge(color: Hsla, strength: f32, cx: &App) -> Hsla {
    edge_on(color, strength, Shade::of(cx))
}

fn edge_on(color: Hsla, strength: f32, shade: Shade) -> Hsla {
    match shade {
        Shade::Light | Shade::Dark => color.opacity(strength),
        Shade::HighLight | Shade::HighDark => color,
    }
}

/// Black or white, whichever reads better on `color`.
pub(crate) fn black_or_white_on(color: Hsla) -> Hsla {
    let on = |text: Hsla| {
        palette::contrast(
            own_colors::over(text, color),
            own_colors::over(color, color),
        )
    };
    let (black, white) = (gpui_kit::black(), gpui_kit::white());
    if on(black) >= on(white) { black } else { white }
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

/// The theme called `name` with the user's own colours for its mode. The catalogue must be there.
pub(crate) fn theme_for(name: &str, dark: bool, own: &EditorColors, cx: &App) -> Rc<ThemeConfig> {
    let registry = ThemeRegistry::global(cx);
    let library = if dark {
        registry.default_dark_theme()
    } else {
        registry.default_light_theme()
    };
    let catalog = cx.global::<ThemeCatalog>();
    let mut theme =
        own_colors::with_own_colors(&catalog.resolve(name, dark), library, own.of(dark));
    let t = Rc::make_mut(&mut theme);
    let plain = &catalog.plain;
    t.font_family.get_or_insert_with(|| plain.font.clone());
    t.mono_font_family
        .get_or_insert_with(|| plain.mono_font.clone());
    t.shadow.get_or_insert(plain.shadow);
    theme
}

/// Switch to light or dark, using the themes named in the settings for each mode.
pub fn set_dark(dark: bool, cx: &mut App) {
    let (light_name, dark_name, own, hue, pct) = cx
        .try_global::<crate::state::AppState>()
        .map(|s| {
            let user = &s.settings.user;
            let g = &user.general;
            (
                g.light_theme.clone(),
                g.dark_theme.clone(),
                user.editor.colors.clone(),
                g.pastel_hue,
                g.ui_font_percent,
            )
        })
        .unwrap_or_else(|| {
            (
                DEFAULT_LIGHT_THEME.into(),
                DEFAULT_DARK_THEME.into(),
                EditorColors::default(),
                DEFAULT_PASTEL_HUE,
                100,
            )
        });
    if catalog(cx).pastel_hue != hue {
        let mut c = cx.remove_global::<ThemeCatalog>();
        c.set_pastel_hue(hue, cx);
        cx.set_global(c);
    }
    let (light, dark_theme) = (
        theme_for(&light_name, false, &own, cx),
        theme_for(&dark_name, true, &own, cx),
    );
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
        // Room for the status bar under the notices, which stand in the lower right corner.
        t.notification.margins.bottom = px(44.);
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
pub fn env_color(tag: EnvTag, cx: &App) -> Option<Hsla> {
    env_shade(tag, Shade::of(cx))
}

fn env_shade(tag: EnvTag, shade: Shade) -> Option<Hsla> {
    if let EnvTag::Custom([r, g, b]) = tag {
        return Some(gpui_kit::rgb(u32::from_be_bytes([0, r, g, b])).into());
    }
    // Hue, saturation, and the lightness for each shade in the order of `Shade`.
    let (h, s, l) = match tag {
        EnvTag::None | EnvTag::Custom(_) => return None,
        // Pastel, to match the built-in themes; still clearly green / amber / red.
        EnvTag::Dev => (0.40, 0.45, [0.55, 0.76, 0.18, 0.76]),
        EnvTag::Staging => (0.10, 0.75, [0.60, 0.78, 0.18, 0.78]),
        EnvTag::Prod => (0.98, 0.70, [0.62, 0.78, 0.28, 0.80]),
    };
    Some(hsla(h, s, l[shade as usize], 1.0))
}

/// The colour of a folder without an environment tag, by its place among all folders, so
/// neighbours differ. Cool hues only: red, amber and green mean prod, staging and dev.
pub fn folder_color(index: usize, cx: &App) -> Hsla {
    folder_shade(index, Shade::of(cx))
}

fn folder_shade(index: usize, shade: Shade) -> Hsla {
    const HUES: [f32; 5] = [0.58, 0.76, 0.49, 0.88, 0.66];
    hsla(
        HUES[index % HUES.len()],
        0.65,
        [0.48, 0.72, 0.18, 0.82][shade as usize],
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
    use std::path::PathBuf;

    fn catalog(read: files::ReadFiles) -> ThemeCatalog {
        let cx = gpui_kit::TestAppContext::single();
        let mut files = ThemeFiles::default();
        files.take(read, true);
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
            let mut c = ThemeCatalog::build(ThemeFiles::default(), DEFAULT_PASTEL_HUE, cx);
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
                ThemeCatalog::build(ThemeFiles::default(), 120, cx)
                    .names(true)
                    .len()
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
    fn a_user_file_cannot_claim_a_name_with_a_look_of_its_own() {
        for name in [PIXEL_DARK_THEME, HIGH_CONTRAST_DARK_THEME] {
            let clash = format!(
                r##"{{"name":"X","themes":[{{"name":"{name}","mode":"dark","colors":{{"background":"#123456"}}}}]}}"##
            );
            let c = catalog(vec![(PathBuf::from("clash.json"), Ok(clash))]);
            assert_eq!(c.problems.len(), 1, "{:?}", c.problems);
            let bg = c.resolve(name, true).colors.background.clone();
            assert_ne!(bg.map(|b| b.to_lowercase()).as_deref(), Some("#123456"));
        }
    }

    #[test]
    fn the_high_contrast_themes_follow_the_pixel_ones_and_have_the_control_radius() {
        let c = catalog(Vec::new());
        for (name, dark) in [
            (HIGH_CONTRAST_LIGHT_THEME, false),
            (HIGH_CONTRAST_DARK_THEME, true),
        ] {
            assert_eq!(c.names(dark)[2].as_ref(), name);
            let t = c.resolve(name, dark);
            assert_eq!(t.radius, Some(CONTROL_RADIUS.into()));
            assert!(!is_pixel_name(name));
        }
    }

    #[test]
    fn text_on_an_environment_block_is_the_one_that_reads() {
        assert_eq!(
            black_or_white_on(hsla(0.1, 0.75, 0.78, 1.0)),
            gpui_kit::black()
        );
        assert_eq!(
            black_or_white_on(hsla(0.1, 0.75, 0.18, 1.0)),
            gpui_kit::white()
        );
    }

    #[test]
    fn an_edge_is_full_only_on_high_contrast() {
        let c = hsla(0.1, 0.5, 0.5, 1.0);
        for shade in [Shade::Light, Shade::Dark] {
            assert_eq!(edge_on(c, 0.25, shade), c.opacity(0.25));
        }
        for shade in [Shade::HighLight, Shade::HighDark] {
            assert_eq!(edge_on(c, 0.25, shade), c);
        }
    }

    /// High contrast needs full borders, so a faded one has to come from [`edge`].
    #[test]
    fn no_border_is_faded_by_hand() {
        fn look(dir: &std::path::Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    look(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let faded = |l: &&str| {
                        l.trim().starts_with(".border_color(") && l.contains(".opacity(")
                    };
                    found.extend(
                        text.lines()
                            .filter(faded)
                            .map(|l| format!("{}: {}", path.display(), l.trim())),
                    );
                }
            }
        }
        let mut found = Vec::new();
        look(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(found.is_empty(), "{found:#?}");
    }

    #[test]
    fn a_tint_is_weaker_only_on_high_contrast() {
        let c = hsla(0.1, 0.5, 0.5, 1.0);
        let bg = gpui_kit::black();
        for shade in [Shade::Light, Shade::Dark] {
            assert_eq!(tint_on(bg, c, 0.35, shade), c.opacity(0.35));
        }
        let high = tint_on(bg, c, 0.35, Shade::HighDark);
        assert_eq!(high, bg.blend(c.opacity(0.15)));
        assert_eq!(high.a, 1.0);
        assert_eq!(
            tint_on(bg, c, 0.08, Shade::HighDark),
            bg.blend(c.opacity(0.08))
        );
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
        assert!(
            c.problems
                .iter()
                .any(|p| p.starts_with("Not used: broken.json"))
        );
        assert!(
            c.problems
                .iter()
                .any(|p| p.starts_with("Not used: clash.json") && p.contains("already exists"))
        );
        assert!(
            c.problems
                .iter()
                .any(|p| p.starts_with("Not used: unreadable.json") && p.contains("denied"))
        );
        // The built-in keeps its name: the file did not replace it.
        assert!(c.resolve(DEFAULT_DARK_THEME, true).highlight.is_some());
    }

    #[test]
    fn only_system_asks_the_system() {
        use saveslot_store::ThemeChoice::*;
        assert_eq!(initial_dark(Dark), Some(true));
        assert_eq!(initial_dark(Light), Some(false));
        assert_eq!(initial_dark(System), None);
    }

    /// Settings reads the folder again when it opens: that must not lose what is in use.
    #[gpui_kit::test]
    fn reloading_keeps_what_was_good(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::ui_tests::setup(cx);
        std::fs::create_dir_all(store.themes_dir()).unwrap();
        let file = store.themes_dir().join("mine.json");
        let good = r##"{"name":"M","themes":[{"name":"Mine","mode":"dark","colors":{}}]}"##;
        let names = |cx: &mut gpui_kit::TestAppContext| {
            cx.update(|cx| {
                let read = cx
                    .global::<crate::state::AppState>()
                    .store
                    .read_theme_files();
                take_files(read, true, cx);
                let catalog = cx.global::<ThemeCatalog>();
                let problems = catalog.problems.clone();
                let there = catalog.names(true).iter().any(|n| n.as_ref() == "Mine");
                (there, problems)
            })
        };
        std::fs::write(&file, good).unwrap();
        assert_eq!(names(cx), (true, vec![]));
        std::fs::write(&file, "{}").unwrap();
        let (there, problems) = names(cx);
        assert!(there);
        assert!(
            problems[0].contains("Last good version in use"),
            "{problems:?}"
        );
        assert!(problems[0].contains("mine.json"), "{problems:?}");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(names(cx), (false, vec![]));
    }

    #[test]
    fn none_has_no_colour_others_do() {
        assert!(env_shade(EnvTag::None, Shade::Light).is_none());
        for t in [EnvTag::Dev, EnvTag::Staging, EnvTag::Prod] {
            assert!(env_shade(t, Shade::Light).is_some());
            assert_ne!(env_shade(t, Shade::Light), env_shade(t, Shade::Dark));
        }
    }
}
