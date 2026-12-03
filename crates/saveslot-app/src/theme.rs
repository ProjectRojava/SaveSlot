//! Theme helpers: light/dark selection and environment-tag colours (none/dev/staging/prod).

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Window, hsla};
use saveslot_core::EnvironmentTag;

/// Follow the OS appearance when the platform exposes it; GPUI does, via
/// `Window::appearance`, so the app starts in the system's mode (ADR-002).
pub fn init_theme(window: &mut Window, saved_dark: Option<bool>, cx: &mut App) {
    match saved_dark {
        Some(dark) => set_dark(dark, cx),
        None => Theme::sync_system_appearance(Some(window), cx),
    }
}

pub fn is_dark(cx: &App) -> bool {
    Theme::global(cx).mode.is_dark()
}

pub fn set_dark(dark: bool, cx: &mut App) {
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
}

pub fn toggle(cx: &mut App) -> bool {
    let dark = !is_dark(cx);
    set_dark(dark, cx);
    dark
}

/// Environment-tag colour. `None` has no colour.
pub fn env_color(tag: EnvironmentTag, dark: bool) -> Option<Hsla> {
    // (hue, saturation, lightness light, lightness dark)
    let (h, s, l_light, l_dark) = match tag {
        EnvironmentTag::None => return None,
        EnvironmentTag::Dev => (0.38, 0.55, 0.38, 0.55),
        EnvironmentTag::Staging => (0.11, 0.85, 0.45, 0.58),
        EnvironmentTag::Prod => (0.0, 0.72, 0.46, 0.60),
    };
    Some(hsla(h, s, if dark { l_dark } else { l_light }, 1.0))
}

pub fn env_label(tag: EnvironmentTag) -> &'static str {
    match tag {
        EnvironmentTag::None => "none",
        EnvironmentTag::Dev => "dev",
        EnvironmentTag::Staging => "staging",
        EnvironmentTag::Prod => "prod",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_has_no_colour_others_do() {
        assert!(env_color(EnvironmentTag::None, false).is_none());
        for t in [
            EnvironmentTag::Dev,
            EnvironmentTag::Staging,
            EnvironmentTag::Prod,
        ] {
            assert!(env_color(t, false).is_some());
            assert_ne!(env_color(t, false), env_color(t, true));
        }
    }
}
