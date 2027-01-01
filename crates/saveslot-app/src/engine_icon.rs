//! The database engines' own icons: a small creature for each, in its brand's colours (ADR-088).
//!
//! Every icon is drawn twice, in pixels for the pixel themes and in lines for the others; the icon
//! resolver picks one by the live theme, as it does for every icon. An SVG is painted in one
//! colour, so a second brand colour is a second drawing laid over the first.

use gpui_kit::component::Icon;
use gpui_kit::{
    App, Hsla, IntoElement, Length, ParentElement as _, RenderOnce, SharedString, Styled as _,
    Window, div,
};
use saveslot_core::EngineKind;

/// One single-colour drawing. The colours start from the brand's own, moved lighter or darker
/// until they read on every built-in theme (a palette test holds them to 3:1).
pub struct Layer {
    /// File stem, in `icons/engine/` (lines) and `icons/pixel/`.
    pub stem: &'static str,
    pub line_svg: &'static [u8],
    pub on_dark: u32,
    pub on_light: u32,
}

macro_rules! layer {
    ($stem:literal, $on_dark:literal, $on_light:literal) => {
        Layer {
            stem: $stem,
            line_svg: include_bytes!(concat!("../assets/icons/engine/", $stem, ".svg")),
            on_dark: $on_dark,
            on_light: $on_light,
        }
    };
}

/// The drawings of all engines. An engine's own are those named `engine-<product>`, followed by
/// its overlays (`engine-<product>-…`), so a new engine needs entries here and no code.
pub const LAYERS: &[Layer] = &[
    layer!("engine-cockroachdb", 0xa58cff, 0x6933ff),
    layer!("engine-duckdb", 0xf0b90b, 0x8a6800),
    layer!("engine-mariadb", 0xd3917a, 0xa3583f),
    layer!("engine-mysql", 0x2ba9c4, 0x00758f),
    layer!("engine-mysql-wave", 0xf29111, 0xad5c00),
    layer!("engine-postgresql", 0x6fa6d6, 0x336791),
    layer!("engine-sqlite", 0x4db8f0, 0x0b74b8),
];

pub fn layers(engine: EngineKind) -> impl Iterator<Item = &'static Layer> {
    let own = format!("engine-{}", engine.display_name().to_ascii_lowercase());
    LAYERS.iter().filter(move |l| {
        l.stem
            .strip_prefix(own.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
}

/// The line drawing called `stem`, for the asset source.
pub fn line_svg(stem: &str) -> Option<&'static [u8]> {
    LAYERS.iter().find(|l| l.stem == stem).map(|l| l.line_svg)
}

impl Layer {
    /// The asset path, which the icon resolver turns into the pixel one under a pixel theme.
    pub fn path(&self) -> SharedString {
        format!("icons/{}.svg", self.stem).into()
    }

    pub fn color(&self, dark: bool) -> Hsla {
        gpui_kit::rgb(if dark { self.on_dark } else { self.on_light }).into()
    }
}

/// The main colour of an engine's brand: its first drawing's, the rest being accents.
pub fn brand_color(engine: EngineKind, dark: bool) -> Option<Hsla> {
    layers(engine).next().map(|l| l.color(dark))
}

/// The status bar in a database's colour: the `bar` background tinted with `brand`, and the bar's
/// quiet text to go with it.
///
/// A tint takes contrast away from the text on it, so the text moves from `muted` towards
/// `foreground` to win it back. Light themes get less of the brand: its shades for them are dark,
/// so the same share costs the text (and the coloured status icons) more.
pub fn brand_bar(
    brand: Hsla,
    bar: Hsla,
    muted: Hsla,
    foreground: Hsla,
    dark: bool,
) -> (Hsla, Hsla) {
    let tint = if dark { 0.16 } else { 0.12 };
    (
        bar.blend(brand.opacity(tint)),
        muted.blend(foreground.opacity(0.75)),
    )
}

/// The icon of a database engine, `size` wide and high.
#[derive(IntoElement)]
pub struct EngineIcon {
    engine: EngineKind,
    size: Length,
}

impl EngineIcon {
    pub fn new(engine: EngineKind, size: impl Into<Length>) -> Self {
        Self {
            engine,
            size: size.into(),
        }
    }
}

impl RenderOnce for EngineIcon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (size, dark) = (self.size, crate::theme::is_dark(cx));
        div()
            .relative()
            .flex_shrink_0()
            .size(size)
            .children(layers(self.engine).map(|l| {
                Icon::default()
                    .path(l.path())
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(size)
                    .text_color(l.color(dark))
            }))
    }
}
